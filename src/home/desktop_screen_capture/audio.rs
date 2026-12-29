//! Audio belongs to exactly one share generation. Native producers can outlive
//! a stop request, but can never re-arm or drain a later share's bridge.
use hagency_rtc::media::MediaBridge;
use std::sync::{
    Arc, Mutex, Once,
    atomic::{AtomicBool, Ordering},
};

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub(super) use windows::Capture;
#[cfg(all(target_os = "linux", not(target_env = "ohos")))]
mod linux;
#[cfg(all(target_os = "linux", not(target_env = "ohos")))]
pub(super) use linux::Capture;
#[cfg(any(test, all(target_os = "linux", not(target_env = "ohos"))))]
mod mixer;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub(super) use macos::Capture;

const FRAME: usize = 960;

// Including an ancestor's process tree would capture our meeting playout.
// Reject incomplete or cyclic ancestry rather than assuming it is safe.
#[cfg(any(test, target_os = "windows"))]
fn excludes_self(parents: &std::collections::HashMap<u32, u32>, pid: u32, me: u32) -> bool {
    if pid == 0 || pid == me || !parents.contains_key(&pid) {
        return false;
    }
    let mut current = me;
    for _ in 0..parents.len() {
        let Some(&parent) = parents.get(&current) else {
            return false;
        };
        if parent == pid {
            return false;
        }
        if parent == 0 {
            return true;
        }
        current = parent;
    }
    false
}

struct Generation {
    bridge: Arc<MediaBridge>,
    closed: Mutex<bool>,
    active: AtomicBool,
    stop_once: Once,
}

impl Generation {
    fn new(bridge: Arc<MediaBridge>) -> Arc<Self> {
        Arc::new(Self {
            bridge,
            closed: Mutex::new(false),
            active: AtomicBool::new(false),
            stop_once: Once::new(),
        })
    }

    fn push(&self, block: &[f32; FRAME]) {
        let closed = self.closed.lock().unwrap_or_else(|e| e.into_inner());
        if *closed {
            return;
        }
        if !self.active.load(Ordering::Relaxed) {
            self.bridge.set_screen_audio_enabled(true);
            self.active.store(true, Ordering::Release);
        }
        self.bridge.push_screen_audio_frame(block);
    }

    fn active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }

    fn stop(&self) {
        // A concurrent worker failure and UI Drop must BOTH wait for the queue
        // reset. A losing stop must never reset the next generation's queue.
        self.stop_once.call_once(|| {
            *self.closed.lock().unwrap_or_else(|e| e.into_inner()) = true;
            self.active.store(false, Ordering::Release);
            self.bridge.set_screen_audio_enabled(false);
        });
    }
}

#[cfg(any(test, target_os = "windows", target_os = "macos"))]
const FLOAT: u32 = 1;
#[cfg(any(test, target_os = "windows", target_os = "macos"))]
const BIG_ENDIAN: u32 = 2;
#[cfg(any(test, target_os = "windows", target_os = "macos"))]
const SIGNED: u32 = 4;
#[cfg(any(test, target_os = "windows", target_os = "macos"))]
const PLANAR: u32 = 32;

#[cfg(any(test, target_os = "windows", target_os = "macos"))]
#[repr(C)]
#[derive(Default)]
struct AudioStreamBasicDescription {
    rate: f64,
    format: u32,
    flags: u32,
    _bytes_per_packet: u32,
    _frames_per_packet: u32,
    stride: u32,
    channels: u32,
    bits: u32,
    _reserved: u32,
}

#[cfg(any(test, target_os = "windows", target_os = "macos"))]
struct Pcm {
    samples: [f32; FRAME],
    used: usize,
    rate: u32,
    phase: u32,
    sum: f32,
    previous: Option<f32>,
}

#[cfg(any(test, target_os = "windows", target_os = "macos"))]
impl Default for Pcm {
    fn default() -> Self {
        Self {
            samples: [0.; FRAME],
            used: 0,
            rate: 0,
            phase: 0,
            sum: 0.,
            previous: None,
        }
    }
}

#[cfg(any(test, target_os = "windows", target_os = "macos"))]
impl Pcm {
    // Use a rational clock, carrying fractional input and filter state across
    // packet boundaries. Average the covered sample intervals when decimating.
    fn sample(&mut self, x: f32, rate: u32, emit: &mut impl FnMut(&[f32; FRAME])) {
        if self.rate != rate {
            self.rate = rate;
            self.phase = 0;
            self.sum = 0.;
            self.previous = None;
        }
        if rate == 48000 {
            self.output(x, emit);
        } else if rate > 48000 {
            let weight = (rate - self.phase).min(48000);
            self.sum += x * weight as f32;
            self.phase += weight;
            if self.phase == rate {
                self.output((self.sum / rate as f32).clamp(-1., 1.), emit);
                self.phase = 48000 - weight;
                self.sum = x * self.phase as f32;
            }
        } else {
            let prev = self.previous.replace(x).unwrap_or(x);
            self.phase += 48000;
            while self.phase >= rate {
                self.phase -= rate;
                let t = self.phase as f32 / 48000.;
                self.output((x + (prev - x) * t).clamp(-1., 1.), emit);
            }
        }
    }

    fn output(&mut self, sample: f32, emit: &mut impl FnMut(&[f32; FRAME])) {
        self.samples[self.used] = sample;
        self.used += 1;
        if self.used == FRAME {
            emit(&self.samples);
            self.used = 0;
        }
    }

    #[cfg(any(test, target_os = "windows"))]
    fn silence(&mut self, rate: u32, frames: usize, mut emit: impl FnMut(&[f32; FRAME])) {
        if !(8000..=384000).contains(&rate) {
            return;
        }
        self.previous = None;
        self.sum = 0.;
        for _ in 0..frames {
            self.sample(0., rate, &mut emit);
        }
    }

    fn append(
        &mut self,
        fmt: &AudioStreamBasicDescription,
        planes: &[&[u8]],
        frames: usize,
        mut emit: impl FnMut(&[f32; FRAME]),
    ) -> bool {
        let planar = fmt.flags & PLANAR != 0;
        let channels = fmt.channels as usize;
        let stride = fmt.stride as usize;
        let bytes = (fmt.bits / 8) as usize;
        if !(8000.0..=384000.0).contains(&fmt.rate)
            || fmt.rate.fract() != 0.
            || fmt.format != u32::from_be_bytes(*b"lpcm")
            || fmt.flags & BIG_ENDIAN != 0
            || !(1..=32).contains(&channels)
            || !matches!(
                (fmt.flags & (FLOAT | SIGNED), fmt.bits),
                (FLOAT, 32) | (SIGNED, 16 | 24 | 32)
            )
            || stride != bytes * if planar { 1 } else { channels }
            || frames == 0
            || planes.len() != if planar { channels } else { 1 }
            || planes.iter().any(|p| p.len() / stride < frames)
        {
            return false;
        }
        for i in 0..frames {
            let mut sum = 0.;
            for ch in 0..channels {
                let (plane, offset) = if planar {
                    (planes[ch], i * stride)
                } else {
                    (planes[0], i * stride + ch * bytes)
                };
                let sample = &plane[offset..offset + bytes];
                sum += if bytes == 2 {
                    i16::from_le_bytes([sample[0], sample[1]]) as f32 / 32768.
                } else if bytes == 3 {
                    i32::from_le_bytes([0, sample[0], sample[1], sample[2]]) as f32 / 2147483648.
                } else {
                    let word = [sample[0], sample[1], sample[2], sample[3]];
                    if fmt.flags & FLOAT != 0 {
                        f32::from_le_bytes(word)
                    } else {
                        i32::from_le_bytes(word) as f32 / 2147483648.
                    }
                };
            }
            let x = if sum.is_finite() {
                (sum / channels as f32).clamp(-1., 1.)
            } else {
                0.
            };
            self.sample(x, fmt.rate as u32, &mut emit);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn format(flags: u32, bits: u32, channels: u32) -> AudioStreamBasicDescription {
        AudioStreamBasicDescription {
            rate: 48000.,
            format: u32::from_be_bytes(*b"lpcm"),
            flags,
            bits,
            channels,
            stride: (bits / 8) * if flags & PLANAR != 0 { 1 } else { channels },
            ..Default::default()
        }
    }

    #[test]
    fn mono_preserves_partial_frames_and_emits_twenty_ms() {
        let mut pcm = Pcm::default();
        let mut got = Vec::new();
        for (value, n) in [(0.25f32, 127), (-0.75, 1800)] {
            let buf = value.to_le_bytes().repeat(n);
            assert!(pcm.append(&format(FLOAT, 32, 1), &[&buf], n, |block| {
                assert_eq!(block.len(), 960);
                got.extend_from_slice(block);
            }));
        }
        assert_eq!(got.len(), 1920);
        assert_eq!(got[..127], [0.25; 127]);
        assert!(got[127..].iter().all(|&x| x == -0.75));
        assert_eq!(pcm.used, 7);
    }

    #[test]
    fn planar_float_and_interleaved_signed_stereo_downmix() {
        let left = 0.75f32.to_le_bytes().repeat(FRAME);
        let right = (-0.25f32).to_le_bytes().repeat(FRAME);
        let mut pcm = Pcm::default();
        let mut count = 0;
        let mut check = |block: &[f32; FRAME]| {
            assert_eq!(block, &[0.25; FRAME]);
            count += 1;
        };
        assert!(pcm.append(
            &format(FLOAT | PLANAR, 32, 2),
            &[&left, &right],
            FRAME,
            &mut check
        ));
        let stereo = [0u8, 96, 0, 224].repeat(FRAME);
        assert!(pcm.append(&format(SIGNED, 16, 2), &[&stereo], FRAME, &mut check));
        let mono = (1i32 << 29).to_le_bytes().repeat(FRAME);
        assert!(pcm.append(&format(SIGNED, 32, 1), &[&mono], FRAME, &mut check));
        assert_eq!(count, 3);
    }

    #[test]
    fn malformed_buffers_never_reach_bridge() {
        let mut pcm = Pcm::default();
        let mut fmt = format(FLOAT, 32, 1);
        assert!(!pcm.append(&fmt, &[&[0; 3]], 1, |_| panic!()));
        fmt.rate = 44100.5;
        assert!(!pcm.append(&fmt, &[&[0; 4]], 1, |_| panic!()));
        assert!(!pcm.append(&format(FLOAT | PLANAR, 32, 2), &[&[0; 4]], 1, |_| panic!()));
        assert_eq!(pcm.used, 0);
    }

    #[test]
    fn clock_is_packet_size_independent_and_silence_keeps_time() {
        for rate in [44100u32, 48000, 88200, 96000] {
            let mut pcm = Pcm::default();
            let mut fmt = format(SIGNED, 24, 2);
            fmt.rate = rate as f64;
            let n = rate as usize / 50;
            let mut blocks = Vec::new();
            for count in [55, n - 55] {
                let bytes = [0, 0, 64, 0, 0, 32].repeat(count);
                assert!(pcm.append(&fmt, &[&bytes], count, |b| blocks.push(*b)));
            }
            pcm.silence(rate, n, |b| blocks.push(*b));
            assert_eq!(blocks.len(), 2);
            assert!(blocks[0].iter().all(|v| (*v - 0.375).abs() < 0.00001));
            assert_eq!(blocks[1], [0.; FRAME]);
            assert_eq!((pcm.used, pcm.phase), (0, 0));
        }
    }

    #[test]
    fn decimation_averages_instead_of_discarding_every_other_sample() {
        let mut pcm = Pcm::default();
        let mut fmt = format(FLOAT, 32, 1);
        fmt.rate = 96000.;
        let mut bytes = Vec::new();
        for v in [1.0f32, -0.5] {
            bytes.extend(v.to_le_bytes());
        }
        assert!(
            pcm.append(&fmt, &[&bytes.repeat(FRAME)], FRAME * 2, |b| assert_eq!(
                *b,
                [0.25; FRAME]
            ))
        );
        assert_eq!(pcm.used, 0);
    }

    #[test]
    fn stopped_generation_and_delayed_worker_cannot_rearm() {
        let bridge = Arc::new(MediaBridge::default());
        let old = Generation::new(bridge.clone());
        assert!(!old.active());
        old.push(&[0.; FRAME]);
        assert!(old.active());
        old.stop();
        let current = Generation::new(bridge);
        current.push(&[0.25; FRAME]);
        old.push(&[1.; FRAME]);
        old.stop();
        assert!(!old.active());
        assert!(current.active());
        current.stop();
        assert!(!current.active());
    }

    #[test]
    fn simultaneous_callback_failure_and_ui_stop_fence_future_frames() {
        let generation = Generation::new(Arc::new(MediaBridge::default()));
        let callback = generation.clone();
        let (ready, wait) = std::sync::mpsc::channel();
        let (resume, stopped) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            callback.push(&[0.25; FRAME]);
            ready.send(()).unwrap();
            callback.stop();
            stopped.recv().unwrap();
            callback.push(&[1.; FRAME]);
        });
        wait.recv().unwrap();
        generation.stop();
        assert!(!generation.active());
        resume.send(()).unwrap();
        worker.join().unwrap();
        assert!(!generation.active());
    }

    #[test]
    fn fractional_clock_preserves_signal_across_arbitrary_packet_splits() {
        for rate in [44100u32, 48000, 88200, 96000] {
            let mut fmt = format(FLOAT, 32, 1);
            fmt.rate = rate as f64;
            let mut data = Vec::new();
            for n in 0..(rate / 10) {
                let x = ((n as f32 / rate as f32) * 440. * std::f32::consts::TAU).sin();
                data.extend_from_slice(&x.to_le_bytes());
            }
            let mut pcm = Pcm::default();
            let mut samples = Vec::new();
            for bytes in data.chunks(127 * 4) {
                assert!(pcm.append(&fmt, &[bytes], bytes.len() / 4, |b| {
                    samples.extend_from_slice(b)
                }));
            }
            assert_eq!(samples.len(), 5 * FRAME);
            // 44 cycles per 100 ms. Accept either initial phase at the boundary.
            let rises = samples
                .windows(2)
                .filter(|pair| pair[0] <= 0. && pair[1] > 0.)
                .count();
            assert!((43..=44).contains(&rises));
        }
    }

    #[test]
    fn process_tree_capture_rejects_own_ancestors_and_incomplete_snapshots() {
        let mut parents = std::collections::HashMap::from([(99, 7), (7, 3), (3, 0), (5, 3)]);
        for pid in [0, 99, 7, 3, 13] {
            assert!(!excludes_self(&parents, pid, 99));
        }
        assert!(excludes_self(&parents, 5, 99));
        parents.insert(3, 7);
        assert!(!excludes_self(&parents, 5, 99));
        parents.remove(&7);
        assert!(!excludes_self(&parents, 5, 99));
    }
}
