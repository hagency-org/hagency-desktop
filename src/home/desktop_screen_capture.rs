//! Desktop share sources. Native producers are paced independently of the UI.
//! The application-only source retains its last frame between presentations.
#![deny(unsafe_op_in_unsafe_fn)]

#[cfg(any(
    target_os = "macos",
    target_os = "windows",
    all(target_os = "linux", not(target_env = "ohos")),
    test,
))]
mod audio;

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

/// No permission prompt during discovery. The default is always the primary
/// display where supported. Window IDs are valid only for the current desktop.
pub fn screen_share_sources() -> Vec<NativeCaptureTarget> {
    let mut sources = Vec::new();
    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos")),
    ))]
    for (i, id) in os::displays().into_iter().enumerate() {
        let primary = if i == 0 { tr(" (primary)") } else { "" };
        sources.push(NativeCaptureTarget {
            id: format!("display:{id}"),
            title: format!("{} {}{primary}", tr("Desktop"), i + 1),
            kind: TargetKind::Display(id),
            thumbnail_rgba: None,
            thumbnail_width: 0,
            thumbnail_height: 0,
        });
    }
    #[cfg(target_os = "macos")]
    if os::has_access() {
        os::add_windows(&mut sources);
    }
    sources.push(NativeCaptureTarget {
        id: "app".into(),
        title: tr("Hagency main window").into(),
        kind: TargetKind::AppWindow,
        thumbnail_rgba: None,
        thumbnail_width: 0,
        thumbnail_height: 0,
    });
    sources
}

/// Picker-only snapshot. Call on a background thread, never for counts.
/// Missing permission leaves the thumbnails empty without a prompt.
pub fn screen_share_sources_with_thumbnails() -> Vec<NativeCaptureTarget> {
    picker_sources(|| false)
}

pub(super) fn picker_sources(cancelled: impl Fn() -> bool) -> Vec<NativeCaptureTarget> {
    if cancelled() {
        return Vec::new();
    }
    let sources = screen_share_sources();
    #[cfg(target_os = "macos")]
    if !cancelled() && os::has_access() {
        let mut sources = sources;
        os::add_thumbnails(&mut sources, cancelled);
        return sources;
    }
    sources
}

pub(super) fn default_target() -> TargetKind {
    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos")),
    ))]
    if let Some(id) = os::displays().first() {
        return TargetKind::Display(*id);
    }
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
#[cfg(target_os = "macos")]
const THUMB_W: usize = 320;
#[cfg(target_os = "macos")]
const THUMB_H: usize = 180;
#[cfg(target_os = "macos")]
const ON_SCREEN: u32 = 1;
#[cfg(target_os = "macos")]
const EXCLUDE_DESKTOP: u32 = 1 << 4;
// Match the stage's limited-range NV12 shader, including cursor pixels.
const SCREEN_COLOR: VideoColor = VideoColor {
    matrix: VideoMatrix::Bt601,
    ..VideoColor::BT709
};

fn canvas_for(w: usize, h: usize, max_w: usize, max_h: usize) -> (usize, usize, usize, usize) {
    if w <= max_w && h <= max_h {
        return (w, h, w, h);
    }
    // Preserve the full desktop, including menu bars on 16:10 displays.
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
    // Keep both the letterbox and the scaled image aligned to chroma pairs.
    let (left, top) = (((ow - dw) / 2) & !1, ((oh - dh) / 2) & !1);
    let k = SCREEN_COLOR.rgb_to_yuv_fixed();
    let mut y_plane = vec![k.y_offset as u8; ow * oh];
    let mut uv_plane = vec![128; ow * oh / 2];

    if (w, h) == (ow, oh) {
        // Already at output size. Read adjacent row pairs without an offset
        // table. Preserve Makepad's signed truncation for negative chroma.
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
        // Sample a 2x2 box around each output pixel's centre when shrinking.
        // Fuse sampling and BT.601 conversion to avoid a full-size RGBA scratch
        // plane. Source offsets always use the original pitch, even for odd edges.
        let dx = if w > dw { 4 } else { 0 };
        let dy = if h > dh { stride } else { 0 };
        // A two-pixel box is centered on a pixel boundary. Round the
        // mapped center to the nearest boundary before selecting its pair.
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

// Store the hotspot relative to the native point bounds. Drawing in the
// scaled image keeps the arrow crisp without modifying a CFData buffer.
#[cfg(any(target_os = "macos", test))]
#[derive(Clone, Copy, Debug, PartialEq)]
struct Cursor {
    x: f64,
    y: f64,
    down: bool,
}

#[cfg(any(target_os = "macos", test))]
// One-pixel white keyline around the arrow, including its stem.
const ARROW: [&[u8]; 20] = [
    b"W",
    b"WW",
    b"WBW",
    b"WBBW",
    b"WBBBW",
    b"WBBBBW",
    b"WBBBBBW",
    b"WBBBBBBW",
    b"WBBBBBBBW",
    b"WBBBBBBBBW",
    b"WBBBBBBBBBW",
    b"WBBBBBBBBBBW",
    b"WBBBBBBBWWWWW",
    b"WBBBWBBBW",
    b"WBBW WBBW",
    b"WBW  WBBBW",
    b"WW    WBBW",
    b"W     WBBBW",
    b"       WWW",
    b"       W",
];

#[cfg(any(target_os = "macos", test))]
impl Cursor {
    fn at(point: [f64; 2], [left, top, w, h]: [f64; 4], down: bool) -> Option<Self> {
        let x = (point[0] - left) / w;
        let y = (point[1] - top) / h;
        (w > 0. && h > 0. && (0.0..1.0).contains(&x) && (0.0..1.0).contains(&y)).then_some(Self {
            x,
            y,
            down,
        })
    }

    fn pixels(self, width: usize, height: usize) -> (f64, f64) {
        (self.x * width as f64, self.y * height as f64)
    }

    fn draw(self, frame: &mut DecodedVideoFrame, width: usize, height: usize) {
        let (px, py) = self.pixels(width, height);
        let (w, h) = (width & !1, height & !1);
        let (ow, oh, dw, dh) = canvas_for(w, h, frame.width as usize, frame.height as usize);
        if px >= w as f64 || py >= h as f64 || dw == 0 || dh == 0 {
            return;
        }
        let (left, top) = (((ow - dw) / 2) & !1, ((oh - dh) / 2) & !1);
        let x = left + (px * dw as f64 / w as f64) as usize;
        let y = top + (py * dh as f64 / h as f64) as usize;
        let scale = (dh as f64 / 720.).clamp(0.75, 2.);
        let k = SCREEN_COLOR.rgb_to_yuv_fixed();
        let color = |i: usize, j: usize| -> Option<[i32; 3]> {
            let dx = (i as f64 - x as f64) / scale;
            let dy = (j as f64 - y as f64) / scale;
            if dx >= 0. && dy >= 0. {
                match ARROW.get(dy as usize).and_then(|row| row.get(dx as usize)) {
                    Some(b'W') => return Some([255; 3]),
                    Some(b'B') => return Some([17, 24, 39]),
                    _ => {}
                }
            }
            (self.down && (100.0..144.0).contains(&(dx * dx + dy * dy))).then_some([9, 97, 111])
        };
        // Clip chroma blocks to the image, excluding letterbox padding.
        for j in (y.saturating_sub(14).max(top) & !1..(y + 22).min(top + dh)).step_by(2) {
            for i in (x.saturating_sub(14).max(left) & !1..(x + 16).min(left + dw)).step_by(2) {
                let uv = (j / 2) * ow + i;
                let mut chroma = [0; 2];
                let mut covered = 0;
                for (a, b) in [(i, j), (i + 1, j), (i, j + 1), (i + 1, j + 1)] {
                    if let Some([r, g, bv]) = color(a, b) {
                        let dot = |c: [i32; 3]| (c[0] * r + c[1] * g + c[2] * bv) >> 8;
                        frame.y_plane[b * ow + a] = (dot(k.ky) + k.y_offset).clamp(0, 255) as u8;
                        chroma[0] += dot(k.ku) + 128;
                        chroma[1] += dot(k.kv) + 128;
                        covered += 1;
                    }
                }
                for (dst, value) in frame.uv_plane[uv..uv + 2].iter_mut().zip(chroma) {
                    *dst = ((value + (4 - covered) * i32::from(*dst) + 2) / 4).clamp(0, 255) as u8;
                }
            }
        }
    }
}

struct AppFrame {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

#[derive(Default)]
struct AppSlot {
    frame: Option<AppFrame>,
    cursor_changed: bool,
    #[cfg(target_os = "macos")]
    cursor: Option<Cursor>,
}

#[derive(Default)]
struct Readback {
    slot: Mutex<AppSlot>,
    ready: Condvar,
}

pub(super) struct Stream {
    pub(super) target: TargetKind,
    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos")),
    ))]
    audio: Option<audio::Capture>,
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
        #[cfg(any(
            target_os = "macos",
            target_os = "windows",
            all(target_os = "linux", not(target_env = "ohos")),
        ))]
        drop(self.audio.take());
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
        enabled: bool,
        bridge: &Arc<hagency_rtc::media::MediaBridge>,
    ) {
        if !enabled {
            self.audio = None;
        } else if self.audio.is_none() {
            self.audio = audio::Capture::start(self.target, bridge.clone());
        }
    }

    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos")),
    ))]
    pub(super) fn audio_active(&self) -> bool {
        self.audio.as_ref().is_some_and(audio::Capture::active)
    }

    #[cfg(target_os = "macos")]
    pub(super) fn is_app_window(&self) -> bool {
        self.sink.is_some()
    }

    #[cfg(target_os = "macos")]
    pub(super) fn update_app_cursor(&self, bounds: [f64; 4]) {
        let cursor = os::cursor(bounds);
        let mut slot = self.readback.slot.lock().unwrap_or_else(|e| e.into_inner());
        if slot.cursor != cursor {
            slot.cursor = cursor;
            slot.cursor_changed = true;
            self.readback.ready.notify_one();
        }
    }

    pub(super) fn needs_redraw(&mut self) -> bool {
        let requested = self.waiting_for_redraw.swap(false, Ordering::AcqRel);
        // A still application has no next frame until we invalidate the
        // main window. Do not wait for the 500 ms cached-frame heartbeat.
        let tier = self.profile.tier();
        let changed = self.readback_tier != tier;
        self.readback_tier = tier;
        requested || (self.sink.is_some() && changed)
    }

    pub(super) fn failed(&self) -> bool {
        self.failed.load(Ordering::Acquire)
    }

    /// Called only in response to the user's share action. Closing a selected
    /// OS window stops its stream and can never switch to the full display.
    pub(super) fn start(
        target: TargetKind,
        window_id: Option<usize>,
        running: Arc<AtomicBool>,
        profile: ScreenCaptureProfile,
        mut publish: impl FnMut(DecodedVideoFrame) + Send + 'static,
    ) -> Option<Self> {
        #[cfg(target_os = "macos")]
        let target = if target != TargetKind::AppWindow && !os::request_screen_capture_access() {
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
            #[cfg(any(
                target_os = "macos",
                target_os = "windows",
                all(target_os = "linux", not(target_env = "ohos")),
            ))]
            audio: None,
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
                #[cfg(any(
                    target_os = "macos",
                    all(target_os = "linux", not(target_env = "ohos"))
                ))]
                let mut scaler = os::Scaler::default();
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
                                    slot.frame.is_none()
                                        && !slot.cursor_changed
                                        && running.load(Ordering::Acquire)
                                })
                                .unwrap_or_else(|e| e.into_inner());
                            if !running.load(Ordering::Acquire) {
                                break;
                            }
                            let new = slot.frame.take();
                            slot.cursor_changed = false;
                            #[cfg(target_os = "macos")]
                            let cursor = slot.cursor;
                            drop(slot);
                            // The tier can change while waiting for a redraw.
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
                                )
                                .map(|image| (image, frame.width as usize, frame.height as usize));
                            }
                            // Never paint into the cached image: moving the
                            // cursor must restore the pixels under its old tip.
                            cached.as_ref().map(|(image, _w, _h)| {
                                #[cfg(target_os = "macos")]
                                if let Some(cursor) = cursor {
                                    let mut copy = image.clone();
                                    cursor.draw(&mut copy, *_w, *_h);
                                    return copy;
                                }
                                image.clone()
                            })
                        }
                        #[cfg(any(
                            target_os = "macos",
                            all(target_os = "linux", not(target_env = "ohos"))
                        ))]
                        _ => scaler.capture(target, pts, tier),
                        #[cfg(target_os = "windows")]
                        _ => os::capture(target, pts, tier),
                        #[cfg(not(any(
                            target_os = "macos",
                            target_os = "windows",
                            all(target_os = "linux", not(target_env = "ohos")),
                        )))]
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
                        // Retry readback if the initial presentation was skipped.
                        if target == TargetKind::AppWindow {
                            waiting_for_redraw.store(true, Ordering::Release);
                        }
                        if misses >= 20 {
                            failed.store(true, Ordering::Release);
                            break;
                        }
                    }
                    // Never queue excess 60 Hz AppWindow readbacks in the 30 Hz tier.
                    std::thread::sleep(tier.period().saturating_sub(tick.elapsed()));
                }
            })
            .ok()?;
        Some(stream)
    }
}

#[cfg(target_os = "macos")]
mod os {
    use super::*;
    use std::ffi::{c_char, c_void, CStr};

    type Ref = *const c_void;
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Point {
        x: f64,
        y: f64,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Rect {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventCreate(source: Ref) -> Ref;
        fn CGEventGetLocation(event: Ref) -> Point;
        fn CGEventSourceButtonState(state: i32, button: u32) -> bool;
        fn CGDisplayBounds(display: u32) -> Rect;
        static kCGWindowBounds: Ref;
        fn CGRectMakeWithDictionaryRepresentation(dict: Ref, out: *mut Rect) -> bool;
        fn CGMainDisplayID() -> u32;
        fn CGGetActiveDisplayList(max: u32, displays: *mut u32, count: *mut u32) -> i32;
        fn CGPreflightScreenCaptureAccess() -> bool;
        fn CGRequestScreenCaptureAccess() -> bool;
        fn CGWindowListCopyWindowInfo(options: u32, relative: u32) -> Ref;
        static kCGWindowNumber: Ref;
        static kCGWindowLayer: Ref;
        static kCGWindowOwnerName: Ref;
        static kCGWindowOwnerPID: Ref;
        static kCGWindowName: Ref;
        static CGRectNull: Rect;
        fn CGDisplayCreateImage(display: u32) -> Ref;
        fn CGWindowListCreateImage(
            bounds: Rect,
            options: u32,
            window: u32,
            image_options: u32,
        ) -> Ref;
        fn CGImageRelease(image: Ref);
        fn CGImageGetWidth(image: Ref) -> usize;
        fn CGImageGetHeight(image: Ref) -> usize;
        fn CGColorSpaceCreateDeviceRGB() -> Ref;
        fn CGColorSpaceRelease(space: Ref);
        fn CGBitmapContextCreate(
            data: *mut u8,
            width: usize,
            height: usize,
            bits: usize,
            stride: usize,
            space: Ref,
            info: u32,
        ) -> Ref;
        fn CGBitmapContextGetData(context: Ref) -> *mut u8;
        fn CGContextRelease(context: Ref);
        fn CGContextSetInterpolationQuality(context: Ref, quality: i32);
        fn CGContextSetBlendMode(context: Ref, mode: i32);
        fn CGContextClearRect(context: Ref, rect: Rect);
        fn CGContextDrawImage(context: Ref, rect: Rect, image: Ref);
        #[cfg(test)]
        fn CGBitmapContextCreateImage(context: Ref) -> Ref;
        fn CGContextSetRGBFillColor(context: Ref, r: f64, g: f64, b: f64, a: f64);
        fn CGContextFillRect(context: Ref, rect: Rect);
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(value: Ref);
        fn CFGetTypeID(value: Ref) -> usize;
        fn CFArrayGetCount(array: Ref) -> isize;
        fn CFArrayGetValueAtIndex(array: Ref, index: isize) -> Ref;
        fn CFDictionaryGetValue(dict: Ref, key: Ref) -> Ref;
        fn CFStringGetTypeID() -> usize;
        fn CFStringGetCString(string: Ref, buffer: *mut c_char, len: isize, encoding: u32) -> u8;
        fn CFNumberGetTypeID() -> usize;
        fn CFNumberGetValue(number: Ref, kind: isize, out: *mut i64) -> u8;
    }

    // Construct these guards only for non-null Create/Copy results. All
    // Get results below are borrowed for the lifetime of their owning guard.
    struct Owned(Ref);
    impl Drop for Owned {
        fn drop(&mut self) {
            unsafe { CFRelease(self.0) }
        }
    }
    struct Image(Ref);
    impl Drop for Image {
        fn drop(&mut self) {
            unsafe { CGImageRelease(self.0) }
        }
    }

    pub(super) fn has_access() -> bool {
        unsafe { CGPreflightScreenCaptureAccess() }
    }
    pub(super) fn request_screen_capture_access() -> bool {
        static REQUESTED: AtomicBool = AtomicBool::new(false);
        has_access()
            || (!REQUESTED.swap(true, Ordering::AcqRel)
                && unsafe { CGRequestScreenCaptureAccess() })
    }
    pub(super) fn displays() -> Vec<u32> {
        let mut ids = [0u32; 64];
        let mut count = 0;
        // SAFETY: the declared capacity matches the array on this stack.
        unsafe {
            if CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) != 0 {
                return Vec::new();
            }
            let mut out = ids[..(count as usize).min(ids.len())].to_vec();
            let main = CGMainDisplayID();
            out.retain(|&id| id != 0);
            out.sort_by_key(|id| *id != main);
            out
        }
    }

    pub(super) fn add_windows(out: &mut Vec<NativeCaptureTarget>) {
        // SAFETY: CoreGraphics returns a CFArray of window dictionaries.
        // The array owns each dictionary and all borrowed field values.
        unsafe {
            let raw = CGWindowListCopyWindowInfo(ON_SCREEN | EXCLUDE_DESKTOP, 0);
            if raw.is_null() {
                return;
            }
            let list = Owned(raw);
            for i in 0..CFArrayGetCount(list.0) {
                let dict = CFArrayGetValueAtIndex(list.0, i);
                if dict.is_null() {
                    continue;
                }
                let number = |key: Ref| -> Option<i64> {
                    let value = CFDictionaryGetValue(dict, key);
                    let mut n = 0;
                    // kCFNumberSInt64Type writes one signed 64-bit integer.
                    (!value.is_null()
                        && CFGetTypeID(value) == CFNumberGetTypeID()
                        && CFNumberGetValue(value, 4, &mut n) != 0)
                        .then_some(n)
                };
                if number(kCGWindowLayer) != Some(0) {
                    continue;
                }
                let bounds = CFDictionaryGetValue(dict, kCGWindowBounds);
                let mut rect = CGRectNull;
                if bounds.is_null()
                    || !CGRectMakeWithDictionaryRepresentation(bounds, &mut rect)
                    || rect.w < 48.
                    || rect.h < 48.
                    || (number(kCGWindowOwnerPID) == Some(i64::from(std::process::id()))
                        && (rect.w - 320.).abs() < 1.
                        && (rect.h - 180.).abs() < 1.)
                {
                    continue;
                }
                let Some(id) = number(kCGWindowNumber)
                    .and_then(|v| u32::try_from(v).ok())
                    .filter(|&id| id != 0)
                else {
                    continue;
                };
                let text = |key: Ref| -> Option<String> {
                    let value = CFDictionaryGetValue(dict, key);
                    let mut bytes = [0u8; 4096];
                    if value.is_null()
                        || CFGetTypeID(value) != CFStringGetTypeID()
                        || CFStringGetCString(
                            value,
                            bytes.as_mut_ptr().cast(),
                            bytes.len() as isize,
                            0x08000100,
                        ) == 0
                    {
                        return None;
                    }
                    let name = CStr::from_bytes_until_nul(&bytes)
                        .ok()?
                        .to_str()
                        .ok()?
                        .trim();
                    (!name.is_empty()).then(|| name.to_owned())
                };
                let Some(owner) = text(kCGWindowOwnerName) else {
                    continue;
                };
                let title = match text(kCGWindowName) {
                    Some(title) if title != owner => format!("{owner} — {title}"),
                    _ => owner,
                };
                out.push(NativeCaptureTarget {
                    id: format!("window:{id}"),
                    title: format!("{} · {title}", tr("Window")),
                    kind: TargetKind::OsWindow(id),
                    thumbnail_rgba: None,
                    thumbnail_width: 0,
                    thumbnail_height: 0,
                });
            }
        }
    }

    pub(super) fn cursor(bounds: [f64; 4]) -> Option<Cursor> {
        // SAFETY: CGEventCreate accepts a null source for the current state.
        // Owned releases the event after the point has been copied.
        unsafe {
            let event = CGEventCreate(std::ptr::null());
            if event.is_null() {
                return None;
            }
            let event = Owned(event);
            let p = CGEventGetLocation(event.0);
            Cursor::at([p.x, p.y], bounds, CGEventSourceButtonState(1, 0))
        }
    }

    fn bounds(target: TargetKind) -> Option<[f64; 4]> {
        // SAFETY: the array owns the window and bounds dictionaries until
        // CGRectMakeWithDictionaryRepresentation has copied all four values.
        unsafe {
            let r = match target {
                TargetKind::Display(id) => CGDisplayBounds(id),
                TargetKind::OsWindow(id) => {
                    let raw = CGWindowListCopyWindowInfo(1 << 3, id);
                    if raw.is_null() {
                        return None;
                    }
                    let windows = Owned(raw);
                    if CFArrayGetCount(windows.0) < 1 {
                        return None;
                    }
                    let info = CFArrayGetValueAtIndex(windows.0, 0);
                    if info.is_null() {
                        return None;
                    }
                    let dict = CFDictionaryGetValue(info, kCGWindowBounds);
                    let mut rect = CGRectNull;
                    if dict.is_null() || !CGRectMakeWithDictionaryRepresentation(dict, &mut rect) {
                        return None;
                    }
                    rect
                }
                TargetKind::AppWindow => return None,
            };
            Some([r.x, r.y, r.w, r.h])
        }
    }

    // Accelerate's vImage_Buffer and opaque vImage_ARGBToYpCbCr.
    #[repr(C)]
    struct Plane {
        data: *mut u8,
        height: usize,
        width: usize,
        row_bytes: usize,
    }

    #[repr(C, align(16))]
    struct Conversion([u8; 128]);

    #[link(name = "Accelerate", kind = "framework")]
    unsafe extern "C" {
        static kvImage_ARGBToYpCbCrMatrix_ITU_R_601_4: Ref;
        fn vImageConvert_ARGBToYpCbCr_GenerateConversion(
            matrix: Ref,
            range: *const i32,
            info: *mut Conversion,
            input: u32,
            output: u32,
            flags: u32,
        ) -> isize;
        fn vImageConvert_ARGB8888To420Yp8_CbCr8(
            source: *const Plane,
            y: *const Plane,
            uv: *const Plane,
            info: *const Conversion,
            permutation: *const u8,
            flags: u32,
        ) -> isize;
    }

    struct Thumbnail(Ref);

    impl Drop for Thumbnail {
        fn drop(&mut self) {
            unsafe { CGContextRelease(self.0) }
        }
    }

    impl Thumbnail {
        fn new() -> Option<Self> {
            // SAFETY: Quartz owns the 8-bit premultiplied-last RGBA raster.
            unsafe {
                let space = CGColorSpaceCreateDeviceRGB();
                if space.is_null() {
                    return None;
                }
                let ctx = CGBitmapContextCreate(
                    std::ptr::null_mut(),
                    THUMB_W,
                    THUMB_H,
                    8,
                    THUMB_W * 4,
                    space,
                    0x4000 | 1,
                );
                CGColorSpaceRelease(space);
                if ctx.is_null() {
                    return None;
                }
                CGContextSetInterpolationQuality(ctx, 4);
                Some(Self(ctx))
            }
        }

        fn render(&mut self, image: &Image) -> Option<Arc<[u8]>> {
            // SAFETY: the context has a fixed stride, is used serially and
            // is copied before the next source can overwrite its pixels.
            unsafe {
                let (w, h) = (
                    CGImageGetWidth(image.0) as f64,
                    CGImageGetHeight(image.0) as f64,
                );
                if w == 0. || h == 0. {
                    return None;
                }
                let (tw, th) = (THUMB_W as f64, THUMB_H as f64);
                let scale = (tw / w).min(th / h);
                CGContextSetRGBFillColor(self.0, 7. / 255., 11. / 255., 20. / 255., 1.);
                CGContextFillRect(
                    self.0,
                    Rect {
                        x: 0.,
                        y: 0.,
                        w: tw,
                        h: th,
                    },
                );
                let rect = Rect {
                    x: (tw - w * scale) * 0.5,
                    y: (th - h * scale) * 0.5,
                    w: w * scale,
                    h: h * scale,
                };
                CGContextDrawImage(self.0, rect, image.0);
                let data = CGBitmapContextGetData(self.0);
                if data.is_null() {
                    return None;
                }
                Some(Arc::from(std::slice::from_raw_parts(
                    data,
                    THUMB_W * THUMB_H * 4,
                )))
            }
        }
    }

    pub(super) fn add_thumbnails(
        sources: &mut [NativeCaptureTarget],
        cancelled: impl Fn() -> bool,
    ) {
        let Some(mut thumbnail) = Thumbnail::new() else {
            return;
        };
        for source in sources {
            if cancelled() {
                break;
            }
            // SAFETY: image creation may fail when a window disappears.
            // Never substitute a whole display for a missing window.
            let raw = unsafe {
                match source.kind {
                    TargetKind::Display(id) => CGDisplayCreateImage(id),
                    TargetKind::OsWindow(id) => {
                        CGWindowListCreateImage(CGRectNull, 1 << 3, id, 1 | (1 << 4))
                    }
                    TargetKind::AppWindow => continue,
                }
            };
            if !raw.is_null()
                && let Some(bytes) = thumbnail.render(&Image(raw))
            {
                source.thumbnail_rgba = Some(bytes);
                source.thumbnail_width = THUMB_W as u16;
                source.thumbnail_height = THUMB_H as u16;
            }
        }
    }

    #[test]
    fn thumbnail_reuses_rgba_context_and_fits_retina_and_portrait_windows() {
        let mut thumb = Thumbnail::new().unwrap();
        for (w, h, left) in [(3456, 2234, 21), (600, 900, 100)] {
            let source = Bitmap::new(w, h).unwrap();
            let image = unsafe {
                CGContextSetRGBFillColor(source.context, 1., 0., 0., 1.);
                CGContextFillRect(
                    source.context,
                    Rect {
                        x: 0.,
                        y: 0.,
                        w: w as f64,
                        h: h as f64,
                    },
                );
                let raw = CGBitmapContextCreateImage(source.context);
                assert!(!raw.is_null());
                Image(raw)
            };
            let bytes = thumb.render(&image).unwrap();
            assert_eq!(bytes.len(), 230_400);
            for y in [1, 90, 178] {
                for x in [left - 2, left + 2, 160, 319 - left - 2, 319 - left + 2] {
                    let at = (y * THUMB_W + x) * 4;
                    let expected = if x < left || x >= THUMB_W - left {
                        [7, 11, 20, 255]
                    } else {
                        [255, 0, 0, 255]
                    };
                    assert_eq!(&bytes[at..at + 4], &expected);
                }
            }
        }
    }

    struct Bitmap {
        context: Ref,
        size: (usize, usize),
        content: (usize, usize),
        conversion: Option<Conversion>,
    }

    impl Drop for Bitmap {
        fn drop(&mut self) {
            unsafe { CGContextRelease(self.context) }
        }
    }

    impl Bitmap {
        fn new(width: usize, height: usize) -> Option<Self> {
            // SAFETY: dimensions are bounded by canvas. A null data pointer
            // makes CoreGraphics own the reusable little-endian BGRA storage.
            unsafe {
                let space = CGColorSpaceCreateDeviceRGB();
                if space.is_null() {
                    return None;
                }
                let context = CGBitmapContextCreate(
                    std::ptr::null_mut(),
                    width,
                    height,
                    8,
                    width * 4,
                    space,
                    0x2000 | 2,
                );
                CGColorSpaceRelease(space);
                if context.is_null() {
                    return None;
                }
                CGContextSetInterpolationQuality(context, 2); // kCGInterpolationLow
                CGContextSetBlendMode(context, 17); // kCGBlendModeCopy, including alpha
                let mut info = Conversion([0; 128]);
                // BT.601 video range, ARGB8888 (0) to bi-planar 420 (4).
                let range = [16, 128, 235, 240, 235, 16, 240, 16];
                let status = vImageConvert_ARGBToYpCbCr_GenerateConversion(
                    kvImage_ARGBToYpCbCrMatrix_ITU_R_601_4,
                    range.as_ptr(),
                    &mut info,
                    0,
                    4,
                    0,
                );
                Some(Self {
                    context,
                    size: (width, height),
                    content: (0, 0),
                    conversion: (status == 0).then_some(info),
                })
            }
        }

        fn draw(
            &mut self,
            image: &Image,
            dw: usize,
            dh: usize,
            pts: u64,
        ) -> Option<DecodedVideoFrame> {
            let (w, h) = self.size;
            let left = ((w - dw) / 2) & !1;
            let top = ((h - dh) / 2) & !1;
            // Quartz draws from the bottom left. The output raster and
            // Cursor::draw use the same even top-left chroma origin.
            let rect = Rect {
                x: left as f64,
                y: (h - top - dh) as f64,
                w: dw as f64,
                h: dh as f64,
            };
            // SAFETY: this thread exclusively owns the context. No pointer
            // into its storage survives this synchronous conversion.
            unsafe {
                if self.content != (dw, dh) {
                    CGContextClearRect(
                        self.context,
                        Rect {
                            x: 0.,
                            y: 0.,
                            w: w as f64,
                            h: h as f64,
                        },
                    );
                    self.content = (dw, dh);
                }
                CGContextDrawImage(self.context, rect, image.0);
                let data = CGBitmapContextGetData(self.context);
                if data.is_null() {
                    return None;
                }
                if let Some(info) = &self.conversion {
                    // Only the output planes leave the capture thread. vImage
                    // writes directly into them, avoiding a scalar JIT pass.
                    let mut y_plane = vec![0u8; w * h];
                    let mut uv_plane = vec![0u8; w * h / 2];
                    let source = Plane {
                        data,
                        height: h,
                        width: w,
                        row_bytes: w * 4,
                    };
                    let y = Plane {
                        data: y_plane.as_mut_ptr(),
                        height: h,
                        width: w,
                        row_bytes: w,
                    };
                    let uv = Plane {
                        data: uv_plane.as_mut_ptr(),
                        height: h / 2,
                        width: w / 2,
                        row_bytes: w,
                    };
                    if vImageConvert_ARGB8888To420Yp8_CbCr8(
                        &source,
                        &y,
                        &uv,
                        info,
                        [3, 2, 1, 0].as_ptr(),
                        0,
                    ) == 0
                    {
                        return Some(DecodedVideoFrame {
                            width: w as u32,
                            height: h as u32,
                            pts_us: pts,
                            peer_id: String::new(),
                            is_screen_share: true,
                            y_plane,
                            uv_plane,
                            rotation_deg: 0,
                        });
                    }
                    self.conversion = None;
                }
                convert_nv12(
                    std::slice::from_raw_parts(data, w * h * 4),
                    w,
                    h,
                    w * 4,
                    [2, 1, 0],
                    pts,
                    (w, h),
                )
            }
        }
    }

    #[derive(Default)]
    pub(super) struct Scaler(Option<Bitmap>);

    impl Scaler {
        fn scale(
            &mut self,
            image: &Image,
            pts: u64,
            tier: ScreenShareQualityTier,
        ) -> Option<DecodedVideoFrame> {
            let (w, h) = unsafe { (CGImageGetWidth(image.0), CGImageGetHeight(image.0)) };
            if !(2..=32768).contains(&w) || !(2..=32768).contains(&h) {
                return None;
            }
            let (max_w, max_h) = tier.limits();
            let (ow, oh, dw, dh) = canvas_for(w & !1, h & !1, max_w, max_h);
            if dw == 0 || dh == 0 {
                return None;
            }
            if self.0.as_ref().map(|b| b.size) != Some((ow, oh)) {
                self.0 = Bitmap::new(ow, oh);
            }
            self.0.as_mut()?.draw(image, dw, dh, pts)
        }

        pub(super) fn capture(
            &mut self,
            target: TargetKind,
            pts: u64,
            tier: ScreenShareQualityTier,
        ) -> Option<DecodedVideoFrame> {
            let raw = unsafe {
                match target {
                    TargetKind::Display(id) => CGDisplayCreateImage(id),
                    TargetKind::OsWindow(id) => CGWindowListCreateImage(CGRectNull, 1 << 3, id, 1),
                    TargetKind::AppWindow => return None,
                }
            };
            if raw.is_null() {
                return None;
            }
            let image = Image(raw);
            let pointer = bounds(target).and_then(cursor);
            let mut frame = self.scale(&image, pts, tier)?;
            if let Some(pointer) = pointer {
                let (w, h) = unsafe { (CGImageGetWidth(image.0), CGImageGetHeight(image.0)) };
                pointer.draw(&mut frame, w, h);
            }
            Some(frame)
        }
    }

    #[test]
    fn quartz_scales_and_reuses_bgra_without_screen_permission() {
        let source = Bitmap::new(1920, 1200).unwrap();
        let mut scaler = Scaler::default();
        // Opaque red on top, black below. This also checks Quartz orientation
        // and channel order independently of capture authorization.
        let image = unsafe {
            CGContextClearRect(
                source.context,
                Rect {
                    x: 0.,
                    y: 0.,
                    w: 1920.,
                    h: 1200.,
                },
            );
            CGContextSetRGBFillColor(source.context, 1., 0., 0., 1.);
            CGContextFillRect(
                source.context,
                Rect {
                    x: 0.,
                    y: 600.,
                    w: 1920.,
                    h: 600.,
                },
            );
            let raw = CGBitmapContextCreateImage(source.context);
            assert!(!raw.is_null());
            Image(raw)
        };
        let frame = scaler
            .scale(&image, 3, ScreenShareQualityTier::Fhd1080p60)
            .unwrap();
        assert!(frame.valid_nv12());
        assert_eq!((frame.width, frame.height), (1920, 1080));
        assert_eq!(frame.y_plane[0], 16);
        assert!((80..=83).contains(&frame.y_plane[960]));
        assert!(frame.uv_plane[961] > 230 && frame.y_plane[1079 * 1920 + 960] == 16);
        let bitmap = scaler.0.as_ref().unwrap();
        assert!(bitmap.conversion.is_some());
        let context = bitmap.context;
        assert_eq!(
            scaler
                .scale(&image, 4, ScreenShareQualityTier::Fhd1080p60)
                .unwrap()
                .pts_us,
            4
        );
        assert_eq!(scaler.0.as_ref().unwrap().context, context);
        // Reuse the same live scaler across tier changes, including a
        // smaller-than-2K source which should stay at its native size.
        for (tier, expected) in [
            (ScreenShareQualityTier::Hd720p30, (1280, 720)),
            (ScreenShareQualityTier::Ultra2K, (1920, 1200)),
            (ScreenShareQualityTier::Fhd1080p60, (1920, 1080)),
        ] {
            let frame = scaler.scale(&image, 5, tier).unwrap();
            assert_eq!((frame.width, frame.height), expected);
            assert!(frame.valid_nv12());
        }
    }
}

#[cfg(all(target_os = "linux", not(target_env = "ohos")))]
mod dynamic;
#[cfg(all(target_os = "linux", not(target_env = "ohos")))]
mod x11;
#[cfg(all(target_os = "linux", not(target_env = "ohos")))]
use x11 as os;

#[cfg(target_os = "windows")]
mod os {
    use super::*;
    use std::ffi::c_void;
    type Handle = *mut c_void;
    #[repr(C)]
    #[derive(Default)]
    struct BitmapInfo {
        size: u32,
        width: i32,
        height: i32,
        planes: u16,
        bits: u16,
        compression: u32,
        image_size: u32,
        x_ppm: i32,
        y_ppm: i32,
        colors: u32,
        important: u32,
        palette: u32,
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetDC(window: Handle) -> Handle;
        fn ReleaseDC(window: Handle, dc: Handle) -> i32;
        fn GetSystemMetrics(index: i32) -> i32;
    }
    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn CreateCompatibleDC(dc: Handle) -> Handle;
        fn DeleteDC(dc: Handle) -> i32;
        fn CreateDIBSection(
            dc: Handle,
            info: *const BitmapInfo,
            usage: u32,
            bits: *mut Handle,
            section: Handle,
            offset: u32,
        ) -> Handle;
        fn SelectObject(dc: Handle, object: Handle) -> Handle;
        fn DeleteObject(object: Handle) -> i32;
        fn SetStretchBltMode(dc: Handle, mode: i32) -> i32;
        fn StretchBlt(
            dst: Handle,
            x: i32,
            y: i32,
            w: i32,
            h: i32,
            src: Handle,
            sx: i32,
            sy: i32,
            sw: i32,
            sh: i32,
            op: u32,
        ) -> i32;
        fn GdiFlush() -> i32;
    }

    #[derive(Default)]
    struct Gdi {
        screen: Handle,
        memory: Handle,
        dib: Handle,
        previous: Handle,
    }
    impl Drop for Gdi {
        fn drop(&mut self) {
            // SAFETY: release on the creating thread, after deselecting the bitmap.
            unsafe {
                if !self.previous.is_null() && self.previous as isize != -1 {
                    SelectObject(self.memory, self.previous);
                }
                if !self.memory.is_null() {
                    DeleteDC(self.memory);
                }
                if !self.dib.is_null() {
                    DeleteObject(self.dib);
                }
                if !self.screen.is_null() {
                    ReleaseDC(std::ptr::null_mut(), self.screen);
                }
            }
        }
    }

    pub(super) fn displays() -> Vec<u32> {
        vec![0]
    }
    pub(super) fn capture(
        target: TargetKind,
        pts: u64,
        tier: ScreenShareQualityTier,
    ) -> Option<DecodedVideoFrame> {
        use std::ptr::null_mut;
        if target != TargetKind::Display(0) {
            return None;
        }
        // SAFETY: top-down 32-bit BI_RGB with DWORD-aligned rows. The DIB
        // stays selected and owned until the final byte slice is consumed.
        unsafe {
            let (w, h) = (GetSystemMetrics(0), GetSystemMetrics(1));
            if !(2..=32768).contains(&w) || !(2..=32768).contains(&h) {
                return None;
            }
            let (max_w, max_h) = tier.limits();
            let (ow, oh, dw, dh) = canvas_for(w as usize & !1, h as usize & !1, max_w, max_h);
            if dw == 0 || dh == 0 {
                return None;
            }
            let mut dc = Gdi {
                screen: GetDC(null_mut()),
                ..Default::default()
            };
            if dc.screen.is_null() {
                return None;
            }
            dc.memory = CreateCompatibleDC(dc.screen);
            if dc.memory.is_null() {
                return None;
            }
            let info = BitmapInfo {
                size: 40,
                width: ow as i32,
                height: -(oh as i32),
                planes: 1,
                bits: 32,
                ..Default::default()
            };
            let mut bits = null_mut();
            dc.dib = CreateDIBSection(dc.screen, &info, 0, &mut bits, null_mut(), 0);
            if dc.dib.is_null() || bits.is_null() {
                return None;
            }
            dc.previous = SelectObject(dc.memory, dc.dib);
            if dc.previous.is_null() || dc.previous as isize == -1 {
                return None;
            }
            std::ptr::write_bytes(bits.cast::<u8>(), 0, ow * oh * 4);
            SetStretchBltMode(dc.memory, 4); // HALFTONE
            if StretchBlt(
                dc.memory,
                ((ow - dw) / 2) as i32,
                ((oh - dh) / 2) as i32,
                dw as i32,
                dh as i32,
                dc.screen,
                0,
                0,
                w,
                h,
                0x00CC0020,
            ) == 0
                || GdiFlush() == 0
            {
                return None;
            }
            convert_nv12(
                std::slice::from_raw_parts(bits.cast::<u8>(), ow * oh * 4),
                ow,
                oh,
                ow * 4,
                [2, 1, 0],
                pts,
                (ow, oh),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_maps_negative_origins_and_retina_to_letterboxed_pixels() {
        let cursor = Cursor::at([-1080., 225.], [-1440., 0., 1440., 900.], false).unwrap();
        assert_eq!(cursor.pixels(2880, 1800), (720., 450.));
        let mut image =
            to_nv12(&vec![128; 1920 * 1080 * 4], 1920, 1080, 7680, [0, 1, 2], 0).unwrap();
        cursor.draw(&mut image, 2880, 1800);
        let tip = 270 * 1920 + 96 + 432;
        assert!(image.y_plane[tip] > 230);
        assert!(image.y_plane[tip + 1920 * 6 + 2] < 50);
        assert_eq!(image.y_plane[tip - 1], image.y_plane[0]);
    }

    #[test]
    fn cursor_click_ring_and_arrow_clip_at_all_four_corners() {
        let base = to_nv12(&[128; 64 * 64 * 4], 64, 64, 256, [0, 1, 2], 0).unwrap();
        for x in [0., 63.] {
            for y in [0., 63.] {
                let mut image = base.clone();
                let cursor = Cursor::at([x, y], [0., 0., 64., 64.], true).unwrap();
                cursor.draw(&mut image, 64, 64);
                assert!(image.valid_nv12());
                assert!(image.y_plane[y as usize * 64 + x as usize] > 230);
                assert_ne!(image.uv_plane, base.uv_plane);
                let mut up = base.clone();
                Cursor {
                    down: false,
                    ..cursor
                }
                .draw(&mut up, 64, 64);
                assert_ne!(up.y_plane, image.y_plane);
            }
        }
    }

    #[test]
    fn cursor_outside_window_never_paints_or_clamps_to_an_edge() {
        let mut image = to_nv12(&[128; 64 * 64 * 4], 64, 64, 256, [0, 1, 2], 0).unwrap();
        let base = image.clone();
        for point in [
            [99., 240.],
            [164., 220.],
            [110., 199.],
            [120., 264.],
            [f64::NAN, 220.],
        ] {
            assert!(Cursor::at(point, [100., 200., 64., 64.], true).is_none());
        }
        // An odd final column is cropped from the NV12 source.
        Cursor::at([64., 10.], [0., 0., 65., 64.], true)
            .unwrap()
            .draw(&mut image, 65, 64);
        assert_eq!(image.y_plane, base.y_plane);
        assert_eq!(image.uv_plane, base.uv_plane);
    }

    #[test]
    fn padded_bgra_crops_odd_edges_and_preserves_chroma() {
        let mut buf = [255; 48];
        let mut tight = Vec::new();
        for y in 0..2 {
            for x in 0..2 {
                let p = y * 16 + x * 4;
                buf[p..p + 4].copy_from_slice(&[0, 50 * y as u8, 255, 255]);
                tight.extend_from_slice(&[255, 50 * y as u8, 0, 255]);
            }
        }
        let frame = to_nv12(&buf, 3, 3, 16, [2, 1, 0], 123).unwrap();
        let mut expected = Vec::new();
        makepad_widgets::makepad_platform::video_file::nv12::rgba8_to_nv12(
            &tight,
            2,
            2,
            SCREEN_COLOR,
            &mut expected,
        );
        assert!(frame.is_screen_share && frame.valid_nv12());
        assert_eq!((frame.width, frame.height, frame.pts_us), (2, 2, 123));
        assert_eq!(frame.y_plane, expected[..4]);
        assert_eq!(frame.uv_plane, expected[4..]);
        assert_ne!(frame.y_plane[0], frame.y_plane[2]);
        assert!(frame.uv_plane[0] < frame.uv_plane[1]);
    }

    #[test]
    fn unscaled_1080p_uses_the_original_stride_and_last_chroma_pair() {
        let stride = 1920 * 4 + 32;
        let mut bytes = vec![0; stride * 1080];
        for row in bytes.chunks_exact_mut(stride) {
            row[1920 * 4 - 8..].fill(255);
        }
        let frame = to_nv12(&bytes, 1920, 1080, stride, [2, 1, 0], 42).unwrap();
        assert_eq!((frame.width, frame.height, frame.pts_us), (1920, 1080, 42));
        assert!(frame.valid_nv12());
        for row in frame.y_plane.chunks_exact(1920) {
            assert!(row[0] < 20 && row[1917] < 20 && row[1918] > 230 && row[1919] > 230);
        }
        assert_eq!(&frame.uv_plane[1920 * 540 - 2..], &[128, 128]);
    }

    #[test]
    fn rejects_truncated_and_invalid_bitmaps() {
        for (w, h, pitch) in [
            (2, 2, 7),
            (1, 4, 4),
            (2, 3, 8),
            (2, 2, usize::MAX),
            (usize::MAX, 4, 8),
        ] {
            assert!(to_nv12(&[0; 16], w, h, pitch, [2, 1, 0], 0).is_none());
        }
        assert!(to_nv12(&[0; 16], 2, 2, 8, [4, 1, 0], 0).is_none());
    }

    #[test]
    fn retina_fits_padded_rows_in_1080p_without_stretching() {
        let stride = 2880 * 4 + 16;
        let mut buf = vec![0; stride * 1800];
        for y in 900..1800 {
            buf[y * stride..y * stride + 2880 * 4].fill(255);
        }
        let f = to_nv12(&buf, 2880, 1800, stride, [2, 1, 0], 1).unwrap();
        assert_eq!((f.width, f.height), (1920, 1080));
        assert!(f.valid_nv12());
        for y in [0, 539, 540, 1079] {
            let row = &f.y_plane[y * 1920..(y + 1) * 1920];
            assert!(row[..96].iter().chain(&row[1824..]).all(|&v| v < 20));
            assert!(
                row[96..1824]
                    .iter()
                    .all(|&v| if y < 540 { v < 20 } else { v > 230 })
            );
        }
    }

    #[test]
    fn tiers_preserve_aspect_and_never_upscale_small_sources() {
        use ScreenShareQualityTier::*;
        assert_eq!(canvas_for(3456, 2234, 2560, 1440), (2560, 1440, 2226, 1440));
        assert_eq!(canvas_for(1440, 900, 2560, 1440), (1440, 900, 1440, 900));
        let handle = ScreenCaptureProfile::default();
        let reader = handle.clone();
        assert_eq!(reader.tier(), Fhd1080p60);
        for (tier, w, h, fps, kbps, ns) in [
            (Ultra2K, 2560, 1440, 60, 12_000, 16_666_667),
            (Fhd1080p60, 1920, 1080, 60, 6_000, 16_666_667),
            (Hd720p30, 1280, 720, 30, 2_200, 33_333_333),
        ] {
            handle.set(tier);
            let active = reader.tier();
            assert_eq!(active.limits(), (w, h));
            assert_eq!((active.fps(), active.bitrate_kbps()), (fps, kbps));
            assert_eq!(active.period(), Duration::from_nanos(ns));
        }
    }

    #[test]
    fn idle_application_republishes_last_frame_until_stopped() {
        use makepad_widgets::makepad_platform::screen_capture::deliver_capture_frame;
        let id = Some(789123);
        let running = Arc::new(AtomicBool::new(true));
        let (send, recv) = std::sync::mpsc::channel();
        let profile = ScreenCaptureProfile::default();
        let mut stream = Stream::start(
            TargetKind::AppWindow,
            id,
            running.clone(),
            profile.clone(),
            move |frame| {
                let _ = send.send(frame);
            },
        )
        .unwrap();
        deliver_capture_frame(id, 2, 2, &[255; 16]);
        let first = recv.recv_timeout(Duration::from_secs(3)).unwrap();
        let second = recv.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(second.pts_us >= first.pts_us + 490_000);
        assert_eq!(first.y_plane, second.y_plane);
        assert!(second.valid_nv12() && second.is_screen_share);
        profile.set(ScreenShareQualityTier::Hd720p30);
        assert!(stream.needs_redraw());
        deliver_capture_frame(id, 1440, 900, &vec![128; 1440 * 900 * 4]);
        let resized = recv.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!((resized.width, resized.height), (1280, 720));
        drop(stream);
        assert!(!running.load(Ordering::Acquire));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn active_displays_are_addressable_without_requesting_access() {
        let displays = os::displays();
        assert!(displays.iter().all(|&id| id != 0));
        let first = displays
            .first()
            .copied()
            .map(TargetKind::Display)
            .unwrap_or(TargetKind::AppWindow);
        assert_eq!(default_target(), first);
        let sources = screen_share_sources();
        assert!(sources.iter().all(|s| s.thumbnail_rgba.is_none()));
        assert!(sources.iter().any(|s| s.kind == first));
        assert_eq!(sources.last().unwrap().kind, TargetKind::AppWindow);
    }
}
