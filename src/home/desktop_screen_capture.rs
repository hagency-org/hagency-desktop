//! In-application window share producer and BT.601 NV12 scaler.
//! Native OS display/window producers and zero-echo screen audio land in the capture layer.
#![forbid(unsafe_code)]

use crate::i18n::tr;
use hagency_meet_ui::ScreenShareQualityTier;
use hagency_rtc::DecodedVideoFrame;
use makepad_widgets::makepad_platform::{
    screen_capture::{ScreenCaptureOptions, add_screen_capture, remove_screen_capture},
    video_file::{VideoColor, VideoMatrix},
};
use std::{
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetKind {
    Display(u32),
    OsWindow(u32),
    AppWindow,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeCaptureTarget {
    pub id: String,
    pub title: String,
    pub kind: TargetKind,
    pub thumbnail_rgba: Option<Arc<[u8]>>,
    pub thumbnail_width: u16,
    pub thumbnail_height: u16,
}

/// No permission prompt during discovery. Exposes the Hagency main window until
/// OS display and window capture backends are attached.
pub fn screen_share_sources() -> Vec<NativeCaptureTarget> {
    vec![NativeCaptureTarget {
        id: "app".into(),
        title: tr("Hagency main window").into(),
        kind: TargetKind::AppWindow,
        thumbnail_rgba: None,
        thumbnail_width: 0,
        thumbnail_height: 0,
    }]
}

/// Picker-only snapshot. Call on a background thread, never for counts.
pub fn screen_share_sources_with_thumbnails() -> Vec<NativeCaptureTarget> {
    picker_sources(|| false)
}

pub(super) fn picker_sources(cancelled: impl Fn() -> bool) -> Vec<NativeCaptureTarget> {
    if cancelled() {
        return Vec::new();
    }
    screen_share_sources()
}

pub(super) fn default_target() -> TargetKind {
    TargetKind::AppWindow
}

pub(super) trait CaptureTier {
    fn limits(self) -> (usize, usize);
    fn fps(self) -> u32;
    fn bitrate_kbps(self) -> u32;
    fn period(self) -> Duration;
}

impl CaptureTier for ScreenShareQualityTier {
    fn limits(self) -> (usize, usize) {
        match self {
            Self::Ultra2K => (2560, 1440),
            Self::Fhd1080p60 => (1920, 1080),
            Self::Hd720p30 => (1280, 720),
        }
    }

    fn fps(self) -> u32 {
        if self == Self::Hd720p30 { 30 } else { 60 }
    }

    fn bitrate_kbps(self) -> u32 {
        match self {
            Self::Ultra2K => 12_000,
            Self::Fhd1080p60 => 6_000,
            Self::Hd720p30 => 2_200,
        }
    }

    fn period(self) -> Duration {
        Duration::from_nanos(if self.fps() == 30 {
            33_333_333
        } else {
            16_666_667
        })
    }
}

#[derive(Clone, Default)]
pub(super) struct ScreenCaptureProfile(Arc<ProfileState>);

struct ProfileState {
    requested: AtomicU8,
    // Only the encoder writes this for the lifetime of a single share.
    // A concurrent network upgrade cannot override a rejected hardware tier.
    fallback_steps: AtomicU8,
}

impl Default for ProfileState {
    fn default() -> Self {
        Self {
            requested: AtomicU8::new(ScreenShareQualityTier::Fhd1080p60 as u8),
            fallback_steps: AtomicU8::new(0),
        }
    }
}

impl ScreenCaptureProfile {
    pub(super) fn set(&self, tier: ScreenShareQualityTier) {
        self.0.requested.store(tier as u8, Ordering::Release);
    }

    pub(super) fn tier(&self) -> ScreenShareQualityTier {
        use ScreenShareQualityTier::*;
        let requested = self.0.requested.load(Ordering::Acquire);
        let steps = self.0.fallback_steps.load(Ordering::Acquire);
        if steps >= 2 || requested == Hd720p30 as u8 {
            Hd720p30
        } else if steps == 0 && requested == Ultra2K as u8 {
            Ultra2K
        } else {
            Fhd1080p60
        }
    }

    pub(super) fn reject(&self, tier: ScreenShareQualityTier) -> bool {
        let steps = match tier {
            ScreenShareQualityTier::Ultra2K => 1,
            ScreenShareQualityTier::Fhd1080p60 => 2,
            ScreenShareQualityTier::Hd720p30 => return false,
        };
        self.0.fallback_steps.fetch_max(steps, Ordering::AcqRel);
        true
    }
}

const KEEPALIVE: Duration = Duration::from_millis(500);
// Match the stage's limited-range NV12 shader.
const SCREEN_COLOR: VideoColor = VideoColor {
    matrix: VideoMatrix::Bt601,
    ..VideoColor::BT709
};

fn canvas_for(w: usize, h: usize, max_w: usize, max_h: usize) -> (usize, usize, usize, usize) {
    if w <= max_w && h <= max_h {
        return (w, h, w, h);
    }
    let (scaled_w, scaled_h) = if w * max_h > h * max_w {
        (max_w, (h * max_w / w) & !1)
    } else {
        ((w * max_h / h) & !1, max_h)
    };
    (max_w, max_h, scaled_w, scaled_h)
}

/// Input is top-down, four bytes per pixel. Channel offsets describe the
/// actual memory order, independently of the platform's integer endianness.
#[cfg(test)]
pub(super) fn to_nv12(
    bytes: &[u8],
    width: usize,
    height: usize,
    stride: usize,
    rgb: [usize; 3],
    pts_us: u64,
) -> Option<DecodedVideoFrame> {
    convert_nv12(bytes, width, height, stride, rgb, pts_us, (1920, 1080))
}

fn convert_nv12(
    bytes: &[u8],
    width: usize,
    height: usize,
    stride: usize,
    rgb: [usize; 3],
    pts_us: u64,
    limits: (usize, usize),
) -> Option<DecodedVideoFrame> {
    if !(2..=32768).contains(&width)
        || !(2..=32768).contains(&height)
        || stride < width * 4
        || stride.checked_mul(height)? > bytes.len()
        || rgb.iter().any(|&c| c >= 4)
    {
        return None;
    }
    let (w, h) = (width & !1, height & !1);
    let (ow, oh, dw, dh) = canvas_for(w, h, limits.0, limits.1);
    if dw == 0 || dh == 0 {
        return None;
    }
    let (left, top) = (((ow - dw) / 2) & !1, ((oh - dh) / 2) & !1);
    let k = SCREEN_COLOR.rgb_to_yuv_fixed();
    let mut y_plane = vec![k.y_offset as u8; ow * oh];
    let mut uv_plane = vec![128; ow * oh / 2];

    if (w, h) == (ow, oh) {
        let [r, g, b] = rgb;
        let chroma = |sum: i32| {
            let n = sum + 2;
            (128 + ((n + ((n >> 31) & 3)) >> 2)).clamp(0, 255) as u8
        };
        for y in (0..h).step_by(2) {
            let row0 = &bytes[y * stride..y * stride + w * 4];
            let row1 = &bytes[(y + 1) * stride..(y + 1) * stride + w * 4];
            let (y0, y1) = y_plane[y * w..(y + 2) * w].split_at_mut(w);
            let uv = &mut uv_plane[(y >> 1) * w..((y >> 1) + 1) * w];
            for x in (0..w).step_by(2) {
                let (mut u, mut v) = (0, 0);
                let mut pixel = |row: &[u8], p: usize| {
                    let (r, g, b) = (row[p + r] as i32, row[p + g] as i32, row[p + b] as i32);
                    let dot = |c: [i32; 3]| (c[0] * r + c[1] * g + c[2] * b) >> 8;
                    u += dot(k.ku);
                    v += dot(k.kv);
                    (dot(k.ky) + k.y_offset).clamp(0, 255) as u8
                };
                let p = x * 4;
                y0[x] = pixel(row0, p);
                y0[x + 1] = pixel(row0, p + 4);
                y1[x] = pixel(row1, p);
                y1[x + 1] = pixel(row1, p + 4);
                uv[x] = chroma(u);
                uv[x + 1] = chroma(v);
            }
        }
    } else {
        let dx = if w > dw { 4 } else { 0 };
        let dy = if h > dh { stride } else { 0 };
        let start = |i: usize, src: usize, dst: usize| {
            if src == dst {
                i
            } else {
                ((2 * i + 1) * src + dst) / (2 * dst) - 1
            }
        };
        let columns: Vec<usize> = (0..dw).map(|x| start(x, w, dw) * 4).collect();
        let row = |y: usize| start(y, h, dh) * stride;
        let sample = |i: usize| -> i32 {
            (bytes[i] as i32
                + bytes[i + dx] as i32
                + bytes[i + dy] as i32
                + bytes[i + dx + dy] as i32
                + 2)
                / 4
        };
        for y in (0..dh).step_by(2) {
            let rows = [row(y), row(y + 1)];
            let uv = ((y + top) / 2) * ow + left;
            for x in (0..dw).step_by(2) {
                let (mut u, mut v) = (0, 0);
                for (j, &src) in rows.iter().enumerate() {
                    let dst = (y + j + top) * ow + left;
                    for i in x..x + 2 {
                        let p = src + columns[i];
                        let (r, g, b) =
                            (sample(p + rgb[0]), sample(p + rgb[1]), sample(p + rgb[2]));
                        let dot = |c: [i32; 3]| (c[0] * r + c[1] * g + c[2] * b) >> 8;
                        y_plane[dst + i] = (dot(k.ky) + k.y_offset).clamp(0, 255) as u8;
                        u += dot(k.ku);
                        v += dot(k.kv);
                    }
                }
                uv_plane[uv + x] = ((u + 2) / 4 + 128).clamp(0, 255) as u8;
                uv_plane[uv + x + 1] = ((v + 2) / 4 + 128).clamp(0, 255) as u8;
            }
        }
    }
    Some(DecodedVideoFrame {
        width: ow as u32,
        height: oh as u32,
        pts_us,
        peer_id: String::new(),
        is_screen_share: true,
        y_plane,
        uv_plane,
        rotation_deg: 0,
    })
}

struct AppFrame {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

#[derive(Default)]
struct AppSlot {
    frame: Option<AppFrame>,
}

#[derive(Default)]
struct Readback {
    slot: Mutex<AppSlot>,
    ready: Condvar,
}

pub(super) struct Stream {
    pub(super) target: TargetKind,
    profile: ScreenCaptureProfile,
    readback_tier: ScreenShareQualityTier,
    readback: Arc<Readback>,
    sink: Option<u64>,
    waiting_for_redraw: Arc<AtomicBool>,
    failed: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
}

impl Drop for Stream {
    fn drop(&mut self) {
        {
            let _guard = self.readback.slot.lock().unwrap_or_else(|e| e.into_inner());
            self.running.store(false, Ordering::Release);
            self.readback.ready.notify_one();
        }
        if let Some(handle) = self.sink.take() {
            remove_screen_capture(handle);
        }
    }
}

impl Stream {
    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos")),
    ))]
    pub(super) fn set_audio_enabled(
        &mut self,
        _enabled: bool,
        _bridge: &Arc<hagency_rtc::media::MediaBridge>,
    ) {
    }

    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos")),
    ))]
    pub(super) fn audio_active(&self) -> bool {
        false
    }

    #[cfg(target_os = "macos")]
    pub(super) fn is_app_window(&self) -> bool {
        self.sink.is_some()
    }

    #[cfg(target_os = "macos")]
    pub(super) fn update_app_cursor(&self, _bounds: [f64; 4]) {}

    pub(super) fn needs_redraw(&mut self) -> bool {
        let requested = self.waiting_for_redraw.swap(false, Ordering::AcqRel);
        let tier = self.profile.tier();
        let changed = self.readback_tier != tier;
        self.readback_tier = tier;
        requested || (self.sink.is_some() && changed)
    }

    pub(super) fn failed(&self) -> bool {
        self.failed.load(Ordering::Acquire)
    }

    pub(super) fn start(
        target: TargetKind,
        window_id: Option<usize>,
        running: Arc<AtomicBool>,
        profile: ScreenCaptureProfile,
        mut publish: impl FnMut(DecodedVideoFrame) + Send + 'static,
    ) -> Option<Self> {
        #[cfg(target_os = "macos")]
        let target = if target != TargetKind::AppWindow {
            window_id?;
            super::meetings_integration::screen_permission_notice();
            TargetKind::AppWindow
        } else {
            target
        };
        let latest = Arc::new(Readback::default());
        let failed = Arc::new(AtomicBool::new(false));
        let waiting_for_redraw = Arc::new(AtomicBool::new(false));
        let mut stream = Self {
            target,
            profile: profile.clone(),
            readback_tier: profile.tier(),
            readback: latest.clone(),
            waiting_for_redraw: waiting_for_redraw.clone(),
            sink: None,
            running: running.clone(),
            failed: failed.clone(),
        };
        if target == TargetKind::AppWindow {
            let id = window_id?;
            let slot = latest.clone();
            let opts = ScreenCaptureOptions {
                window_id: Some(id),
                max_fps: 60.,
            };
            stream.sink = Some(add_screen_capture(opts, move |frame| {
                if frame.window_id == Some(id) {
                    let next = AppFrame {
                        width: frame.width,
                        height: frame.height,
                        rgba: frame.rgba.to_vec(),
                    };
                    slot.slot.lock().unwrap_or_else(|e| e.into_inner()).frame = Some(next);
                    slot.ready.notify_one();
                }
            }));
        }
        std::thread::Builder::new()
            .name("meeting-screen".into())
            .spawn(move || {
                let clock = Instant::now();
                let mut cached = None;
                let mut cached_tier = profile.tier();
                let mut misses = 0;
                while running.load(Ordering::Acquire) {
                    let tick = Instant::now();
                    let mut tier = profile.tier();
                    let pts = clock.elapsed().as_micros() as u64;
                    let frame = match target {
                        TargetKind::AppWindow => {
                            let guard = latest.slot.lock().unwrap_or_else(|e| e.into_inner());
                            let wait = if cached.is_some() {
                                KEEPALIVE
                            } else {
                                Duration::from_millis(100)
                            };
                            let (mut slot, _) = latest
                                .ready
                                .wait_timeout_while(guard, wait, |slot| {
                                    slot.frame.is_none() && running.load(Ordering::Acquire)
                                })
                                .unwrap_or_else(|e| e.into_inner());
                            if !running.load(Ordering::Acquire) {
                                break;
                            }
                            let new = slot.frame.take();
                            drop(slot);
                            tier = profile.tier();
                            if cached_tier != tier {
                                cached = None;
                                cached_tier = tier;
                            }
                            if let Some(frame) = new {
                                cached = convert_nv12(
                                    &frame.rgba,
                                    frame.width as usize,
                                    frame.height as usize,
                                    (frame.width as usize).saturating_mul(4),
                                    [0, 1, 2],
                                    pts,
                                    tier.limits(),
                                );
                            }
                            cached.clone()
                        }
                        _ => None,
                    };
                    if let Some(mut frame) = frame {
                        misses = 0;
                        frame.pts_us = clock.elapsed().as_micros() as u64;
                        if running.load(Ordering::Acquire) {
                            publish(frame);
                        }
                    } else {
                        misses += 1;
                        if target == TargetKind::AppWindow {
                            waiting_for_redraw.store(true, Ordering::Release);
                        }
                        if misses >= 20 {
                            failed.store(true, Ordering::Release);
                            break;
                        }
                    }
                    std::thread::sleep(tier.period().saturating_sub(tick.elapsed()));
                }
            })
            .ok()?;
        Some(stream)
    }
}
