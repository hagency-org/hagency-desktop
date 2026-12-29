//! One private X connection on the capture worker. No Xlib handle crosses
//! threads, and discovery never falls back from a window to a root capture.
use super::{
    CaptureTier, DecodedVideoFrame, ScreenShareQualityTier, TargetKind, convert_nv12,
    dynamic::Library,
};
use std::ffi::{c_char, c_ulong, c_void};
use std::ptr::{null, null_mut};

type Display = *mut c_void;
type Xid = c_ulong;

#[repr(C)]
#[derive(Default)]
struct Attributes {
    _x: i32,
    _y: i32,
    width: i32,
    height: i32,
    _border: i32,
    _depth: i32,
    _visual: *mut c_void,
    _root: Xid,
    _class: i32,
    _bit_gravity: i32,
    _win_gravity: i32,
    _backing_store: i32,
    _backing_planes: c_ulong,
    _backing_pixel: c_ulong,
    _save_under: i32,
    _colormap: Xid,
    _installed: i32,
    _map_state: i32,
    _masks: [std::ffi::c_long; 3],
    _override: i32,
    _screen: *mut c_void,
}

#[repr(C)]
struct Image {
    width: i32,
    height: i32,
    offset: i32,
    format: i32,
    data: *const u8,
    order: i32,
    _unit: i32,
    _bit_order: i32,
    _pad: i32,
    _depth: i32,
    pitch: i32,
    bits: i32,
    red: c_ulong,
    green: c_ulong,
    blue: c_ulong,
}

struct Connection {
    display: Display,
    root: Xid,
    close: unsafe extern "C" fn(Display) -> i32,
    attributes: unsafe extern "C" fn(Display, Xid, *mut Attributes) -> i32,
    get: unsafe extern "C" fn(Display, Xid, i32, i32, u32, u32, c_ulong, i32) -> *mut Image,
    destroy: unsafe extern "C" fn(*mut Image) -> i32,
    lib: Library,
}

impl Drop for Connection {
    fn drop(&mut self) {
        unsafe {
            (self.close)(self.display);
        }
    }
}

impl Connection {
    fn open() -> Option<Self> {
        let lib = Library::open(c"libX11.so.6")?;
        unsafe {
            let open: unsafe extern "C" fn(*const c_char) -> Display =
                lib.symbol(c"XOpenDisplay")?;
            let root: unsafe extern "C" fn(Display) -> Xid = lib.symbol(c"XDefaultRootWindow")?;
            let close = lib.symbol(c"XCloseDisplay")?;
            let attributes = lib.symbol(c"XGetWindowAttributes")?;
            let get = lib.symbol(c"XGetImage")?;
            let destroy = lib.symbol(c"XDestroyImage")?;
            let display = open(null());
            if display.is_null() {
                return None;
            }
            Some(Self {
                display,
                root: root(display),
                close,
                attributes,
                get,
                destroy,
                lib,
            })
        }
    }

    fn size(&self) -> Option<(u32, u32)> {
        let mut a = Attributes::default();
        if unsafe { (self.attributes)(self.display, self.root, &mut a) } == 0
            || !(2..=32768).contains(&a.width)
            || !(2..=32768).contains(&a.height)
            || i64::from(a.width) * i64::from(a.height) > 64 * 1024 * 1024
        {
            return None;
        }
        Some((a.width as u32, a.height as u32))
    }
}

pub(super) fn displays() -> Vec<u32> {
    if Connection::open().and_then(|c| c.size()).is_some() {
        vec![0]
    } else {
        Vec::new()
    }
}

pub(super) fn window_pid(window: u32) -> Option<u32> {
    if window == 0 {
        return None;
    }
    let c = Connection::open()?;
    unsafe {
        let intern: unsafe extern "C" fn(Display, *const c_char, i32) -> Xid =
            c.lib.symbol(c"XInternAtom")?;
        let property: unsafe extern "C" fn(
            Display,
            Xid,
            Xid,
            std::ffi::c_long,
            std::ffi::c_long,
            i32,
            Xid,
            *mut Xid,
            *mut i32,
            *mut c_ulong,
            *mut c_ulong,
            *mut *mut u8,
        ) -> i32 = c.lib.symbol(c"XGetWindowProperty")?;
        let free: unsafe extern "C" fn(*mut c_void) -> i32 = c.lib.symbol(c"XFree")?;
        let atom = intern(c.display, c"_NET_WM_PID".as_ptr(), 1);
        if atom == 0 {
            return None;
        }
        let (mut kind, mut bits, mut count, mut after, mut data) = (0, 0, 0, 0, null_mut());
        // XA_CARDINAL, one 32-bit item (returned as a native long by Xlib).
        let status = property(
            c.display,
            window.into(),
            atom,
            0,
            1,
            0,
            6,
            &mut kind,
            &mut bits,
            &mut count,
            &mut after,
            &mut data,
        );
        if data.is_null() {
            return None;
        }
        let result = (status == 0 && kind == 6 && bits == 32 && count == 1 && after == 0)
            .then(|| *data.cast::<c_ulong>() as u32);
        free(data.cast());
        result.filter(|&p| p != 0 && p != std::process::id())
    }
}

#[derive(Default)]
pub(super) struct Scaler(Option<Connection>);

impl Scaler {
    pub(super) fn capture(
        &mut self,
        target: TargetKind,
        pts: u64,
        tier: ScreenShareQualityTier,
    ) -> Option<DecodedVideoFrame> {
        if target != TargetKind::Display(0) {
            return None;
        }
        if self.0.is_none() {
            self.0 = Connection::open();
        }
        let c = self.0.as_ref()?;
        let (width, height) = c.size()?;
        unsafe {
            // ZPixmap, AllPlanes. Read only validated BGRX rows, before XDestroyImage.
            let raw = (c.get)(c.display, c.root, 0, 0, width, height, c_ulong::MAX, 2);
            let img = raw.as_ref()?;
            let frame = if img.width == width as i32
                && img.height == height as i32
                && img.bits == 32
                && img.offset == 0
                && img.format == 2
                && img.order == 0
                && !img.data.is_null()
                && (img.red, img.green, img.blue) == (0xff0000, 0xff00, 0xff)
                && (img.width * 4..=img.width * 4 + 4096).contains(&img.pitch)
            {
                let bytes =
                    std::slice::from_raw_parts(img.data, img.pitch as usize * height as usize);
                convert_nv12(
                    bytes,
                    width as usize,
                    height as usize,
                    img.pitch as usize,
                    [2, 1, 0],
                    pts,
                    tier.limits(),
                )
            } else {
                None
            };
            (c.destroy)(raw);
            frame
        }
    }
}
