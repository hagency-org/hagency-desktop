//! ScreenCaptureKit supplies variable-sized buffers. Keep the partial frame
//! per capture so changing windows or disabling audio discards every sample.
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub(super) use macos::Capture;

const FLOAT: u32 = 1;
const BIG_ENDIAN: u32 = 2;
const SIGNED: u32 = 4;
const PLANAR: u32 = 32;
const FRAME: usize = 960;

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

struct Pcm {
    samples: [f32; FRAME],
    used: usize,
}

impl Default for Pcm {
    fn default() -> Self {
        Self {
            samples: [0.; FRAME],
            used: 0,
        }
    }
}

impl Pcm {
    fn append(
        &mut self,
        fmt: &AudioStreamBasicDescription,
        planes: &[&[u8]],
        frames: usize,
        mut emit: impl FnMut(&[f32]),
    ) -> bool {
        let planar = fmt.flags & PLANAR != 0;
        let channels = fmt.channels as usize;
        let stride = fmt.stride as usize;
        let bytes = (fmt.bits / 8) as usize;
        if fmt.rate != 48000.
            || fmt.format != u32::from_be_bytes(*b"lpcm")
            || fmt.flags & BIG_ENDIAN != 0
            || !(1..=32).contains(&channels)
            || !matches!(
                (fmt.flags & (FLOAT | SIGNED), fmt.bits),
                (FLOAT, 32) | (SIGNED, 16 | 32)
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
                } else {
                    let word = [sample[0], sample[1], sample[2], sample[3]];
                    if fmt.flags & FLOAT != 0 {
                        f32::from_le_bytes(word)
                    } else {
                        i32::from_le_bytes(word) as f32 / 2147483648.
                    }
                };
            }
            self.samples[self.used] = if sum.is_finite() {
                (sum / channels as f32).clamp(-1., 1.)
            } else {
                0.
            };
            self.used += 1;
            if self.used == FRAME {
                emit(&self.samples);
                self.used = 0;
            }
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
        let mut check = |block: &[f32]| {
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
        fmt.rate = 44100.;
        assert!(!pcm.append(&fmt, &[&[0; 4]], 1, |_| panic!()));
        assert!(!pcm.append(&format(FLOAT | PLANAR, 32, 2), &[&[0; 4]], 1, |_| panic!()));
        assert_eq!(pcm.used, 0);
    }
}
