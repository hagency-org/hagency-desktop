//! Desktop share sources. Native producers are paced independently of the UI.
//! The application-only source retains its last frame between presentations.
#![deny(unsafe_op_in_unsafe_fn)]

use crate::i18n::tr;
use hagency_rtc::DecodedVideoFrame;
use makepad_widgets::makepad_platform::{
    screen_capture::{ScreenCaptureOptions, add_screen_capture, remove_screen_capture},
    video_file::VideoColor,
};
use std::{
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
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
}

/// No permission prompt during discovery. The default is always the primary
/// display where supported. Window IDs are valid only for the current desktop.
pub fn screen_share_sources() -> Vec<NativeCaptureTarget> {
    let mut sources = Vec::new();
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    for (i, id) in os::displays().into_iter().enumerate() {
        let primary = if i == 0 { tr(" (primary)") } else { "" };
        sources.push(NativeCaptureTarget {
            id: format!("display:{id}"),
            title: format!("{} {}{primary}", tr("Desktop"), i + 1),
            kind: TargetKind::Display(id),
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
    });
    sources
}

pub(super) fn default_target() -> TargetKind {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    if let Some(id) = os::displays().first() {
        return TargetKind::Display(*id);
    }
    TargetKind::AppWindow
}

const PERIOD: Duration = Duration::from_millis(33);
const KEEPALIVE: Duration = Duration::from_millis(500);
const MAX_W: usize = 1280;
const MAX_H: usize = 720;

fn canvas(w: usize, h: usize) -> (usize, usize, usize, usize) {
    if w <= MAX_W && h <= MAX_H {
        return (w, h, w, h);
    }
    // Preserve the full desktop, including menu bars on 16:10 displays.
    let (scaled_w, scaled_h) = if w * MAX_H > h * MAX_W {
        (MAX_W, (h * MAX_W / w) & !1)
    } else {
        ((w * MAX_H / h) & !1, MAX_H)
    };
    (MAX_W, MAX_H, scaled_w, scaled_h)
}

/// Input is top-down, four bytes per pixel. Channel offsets describe the
/// actual memory order, independently of the platform's integer endianness.
pub(super) fn to_nv12(
    bytes: &[u8],
    width: usize,
    height: usize,
    stride: usize,
    rgb: [usize; 3],
    pts_us: u64,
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
    let (ow, oh, dw, dh) = canvas(w, h);
    if dw == 0 || dh == 0 {
        return None;
    }
    // Keep both the letterbox and the scaled image aligned to chroma pairs.
    let (left, top) = (((ow - dw) / 2) & !1, ((oh - dh) / 2) & !1);
    let k = VideoColor::BT709.rgb_to_yuv_fixed();
    let mut y_plane = vec![k.y_offset as u8; ow * oh];
    let mut uv_plane = vec![128; ow * oh / 2];

    // Sample a 2x2 box around each output pixel's centre when shrinking.
    // Fuse sampling and BT.709 conversion to avoid a full-size RGBA scratch
    // plane. Source offsets always use the original pitch, even for odd edges.
    let dx = if w > dw { 4 } else { 0 };
    let dy = if h > dh { stride } else { 0 };
    let columns: Vec<usize> = (0..dw)
        .map(|x| ((2 * x + 1) * w / (2 * dw)).saturating_sub(dx / 4) * 4)
        .collect();
    let row = |y: usize| (((2 * y + 1) * h / (2 * dh)) * stride).saturating_sub(dy);
    let sample = |i: usize| -> i32 {
        if dx == 0 && dy == 0 {
            return bytes[i] as i32;
        }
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
                    let (r, g, b) = (sample(p + rgb[0]), sample(p + rgb[1]), sample(p + rgb[2]));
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
struct Readback {
    frame: Mutex<Option<AppFrame>>,
    ready: Condvar,
}

pub(super) struct Stream {
    readback: Arc<Readback>,
    sink: Option<u64>,
    waiting_for_redraw: Arc<AtomicBool>,
    failed: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
}

impl Drop for Stream {
    fn drop(&mut self) {
        {
            let _guard = self
                .readback
                .frame
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            self.running.store(false, Ordering::Release);
            self.readback.ready.notify_one();
        }
        if let Some(handle) = self.sink.take() {
            remove_screen_capture(handle);
        }
    }
}

impl Stream {
    pub(super) fn needs_redraw(&self) -> bool {
        self.waiting_for_redraw.swap(false, Ordering::AcqRel)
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
                max_fps: 30.,
            };
            stream.sink = Some(add_screen_capture(opts, move |frame| {
                if frame.window_id == Some(id) {
                    let next = AppFrame {
                        width: frame.width,
                        height: frame.height,
                        rgba: frame.rgba.to_vec(),
                    };
                    *slot.frame.lock().unwrap_or_else(|e| e.into_inner()) = Some(next);
                    slot.ready.notify_one();
                }
            }));
        }
        std::thread::Builder::new()
            .name("meeting-screen".into())
            .spawn(move || {
                let clock = Instant::now();
                let mut cached = None;
                let mut misses = 0;
                while running.load(Ordering::Acquire) {
                    let tick = Instant::now();
                    let pts = clock.elapsed().as_micros() as u64;
                    let frame = match target {
                        TargetKind::AppWindow => {
                            let guard = latest.frame.lock().unwrap_or_else(|e| e.into_inner());
                            let wait = if cached.is_some() {
                                KEEPALIVE
                            } else {
                                Duration::from_millis(100)
                            };
                            let (mut slot, _) = latest
                                .ready
                                .wait_timeout_while(guard, wait, |slot| {
                                    slot.is_none() && running.load(Ordering::Acquire)
                                })
                                .unwrap_or_else(|e| e.into_inner());
                            if !running.load(Ordering::Acquire) {
                                break;
                            }
                            let new = slot.take();
                            drop(slot);
                            if let Some(frame) = new {
                                cached = to_nv12(
                                    &frame.rgba,
                                    frame.width as usize,
                                    frame.height as usize,
                                    (frame.width as usize).saturating_mul(4),
                                    [0, 1, 2],
                                    pts,
                                );
                            }
                            cached.clone()
                        }
                        #[cfg(any(target_os = "macos", target_os = "windows"))]
                        _ => os::capture(target, pts),
                        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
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
                    // AppWindow is already throttled by Makepad's 30 fps readback.
                    if target != TargetKind::AppWindow {
                        std::thread::sleep(PERIOD.saturating_sub(tick.elapsed()));
                    }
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
    struct Rect {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGMainDisplayID() -> u32;
        fn CGGetActiveDisplayList(max: u32, displays: *mut u32, count: *mut u32) -> i32;
        fn CGPreflightScreenCaptureAccess() -> bool;
        fn CGRequestScreenCaptureAccess() -> bool;
        fn CGWindowListCopyWindowInfo(options: u32, relative: u32) -> Ref;
        static kCGWindowNumber: Ref;
        static kCGWindowLayer: Ref;
        static kCGWindowOwnerName: Ref;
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
        fn CGImageGetBitsPerPixel(image: Ref) -> usize;
        fn CGImageGetBitsPerComponent(image: Ref) -> usize;
        fn CGImageGetBytesPerRow(image: Ref) -> usize;
        fn CGImageGetBitmapInfo(image: Ref) -> u32;
        fn CGImageGetDataProvider(image: Ref) -> Ref;
        fn CGDataProviderCopyData(provider: Ref) -> Ref;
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
        fn CFDataGetLength(data: Ref) -> isize;
        fn CFDataGetBytePtr(data: Ref) -> *const u8;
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
        const ON_SCREEN: u32 = 1;
        const EXCLUDE_DESKTOP: u32 = 1 << 4;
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
                });
            }
        }
    }

    fn channels(info: u32) -> Option<[usize; 3]> {
        // The alpha position describes the integer, not its order in memory.
        let first = match info & 0x1f {
            2 | 4 | 6 => true,
            1 | 3 | 5 => false,
            _ => return None,
        };
        match (info & 0x7000, first) {
            (0x2000, true) => Some([2, 1, 0]),      // BGRA
            (0x2000, false) => Some([3, 2, 1]),     // ABGR
            (0 | 0x4000, true) => Some([1, 2, 3]),  // ARGB
            (0 | 0x4000, false) => Some([0, 1, 2]), // RGBA
            _ => None,
        }
    }

    pub(super) fn capture(target: TargetKind, pts: u64) -> Option<DecodedVideoFrame> {
        // SAFETY: the provider is borrowed from image. The data copy owns
        // the read-only bytes through conversion, even on early returns.
        unsafe {
            let raw = match target {
                TargetKind::Display(id) => CGDisplayCreateImage(id),
                TargetKind::OsWindow(id) => CGWindowListCreateImage(CGRectNull, 1 << 3, id, 1),
                TargetKind::AppWindow => return None,
            };
            if raw.is_null() {
                return None;
            }
            let image = Image(raw);
            if CGImageGetBitsPerPixel(image.0) != 32 || CGImageGetBitsPerComponent(image.0) != 8 {
                return None;
            }
            let (w, h, stride) = (
                CGImageGetWidth(image.0),
                CGImageGetHeight(image.0),
                CGImageGetBytesPerRow(image.0),
            );
            let rgb = channels(CGImageGetBitmapInfo(image.0))?;
            let provider = CGImageGetDataProvider(image.0);
            if provider.is_null() {
                return None;
            }
            let copy = CGDataProviderCopyData(provider);
            if copy.is_null() {
                return None;
            }
            let data = Owned(copy);
            let len = usize::try_from(CFDataGetLength(data.0)).ok()?;
            let ptr = CFDataGetBytePtr(data.0);
            if ptr.is_null() || len == 0 || len < stride.checked_mul(h)? {
                return None;
            }
            to_nv12(std::slice::from_raw_parts(ptr, len), w, h, stride, rgb, pts)
        }
    }
}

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
    pub(super) fn capture(target: TargetKind, pts: u64) -> Option<DecodedVideoFrame> {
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
            let (ow, oh, dw, dh) = canvas(w as usize & !1, h as usize & !1);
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
            to_nv12(
                std::slice::from_raw_parts(bits.cast::<u8>(), ow * oh * 4),
                ow,
                oh,
                ow * 4,
                [2, 1, 0],
                pts,
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            VideoColor::BT709,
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
    fn retina_fits_padded_rows_in_720p_without_stretching() {
        let stride = 2880 * 4 + 16;
        let mut buf = vec![0; stride * 1800];
        for y in 900..1800 {
            buf[y * stride..y * stride + 2880 * 4].fill(255);
        }
        let f = to_nv12(&buf, 2880, 1800, stride, [2, 1, 0], 1).unwrap();
        assert_eq!((f.width, f.height), (1280, 720));
        assert!(f.valid_nv12());
        for y in [0, 359, 360, 719] {
            let row = &f.y_plane[y * 1280..(y + 1) * 1280];
            assert!(row[..64].iter().chain(&row[1216..]).all(|&v| v < 20));
            assert!(
                row[64..1216]
                    .iter()
                    .all(|&v| if y < 360 { v < 20 } else { v > 230 })
            );
        }
    }

    #[test]
    fn idle_application_republishes_last_frame_until_stopped() {
        use makepad_widgets::makepad_platform::screen_capture::deliver_capture_frame;
        let id = Some(789123);
        let running = Arc::new(AtomicBool::new(true));
        let (send, recv) = std::sync::mpsc::channel();
        let stream = Stream::start(TargetKind::AppWindow, id, running.clone(), move |frame| {
            let _ = send.send(frame);
        })
        .unwrap();
        deliver_capture_frame(id, 2, 2, &[255; 16]);
        let first = recv.recv_timeout(Duration::from_secs(3)).unwrap();
        let second = recv.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(second.pts_us >= first.pts_us + 490_000);
        assert_eq!(first.y_plane, second.y_plane);
        assert!(second.valid_nv12() && second.is_screen_share);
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
        assert!(sources.iter().any(|s| s.kind == first));
        assert_eq!(sources.last().unwrap().kind, TargetKind::AppWindow);
    }
}
