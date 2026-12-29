//! An audio-only SCStream. The video session never waits for authorization,
//! shareable-content enumeration or the stream's asynchronous start/stop.
use super::{AudioStreamBasicDescription, Pcm};
use super::super::TargetKind;
use hagency_rtc::media::MediaBridge;
use makepad_apple_sys::_NSConcreteStackBlock;
use makepad_widgets::makepad_platform::makepad_objc_sys::{
    class,
    declare::ClassDecl,
    msg_send, objc_block,
    rc::StrongPtr,
    runtime::{BOOL, Class, ObjcId, Object, Protocol, Sel, YES, nil, objc_getClass},
    sel, sel_impl,
};
use std::{
    collections::HashMap,
    ffi::c_void,
    mem, ptr,
    sync::{
        Arc, Mutex, MutexGuard, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

const AUDIO: isize = 1;
const MAX_PLANES: usize = 32;
type Ref = *const c_void;

#[repr(C)]
#[derive(Clone, Copy)]
struct AudioBuffer {
    channels: u32,
    size: u32,
    data: *const u8,
}
#[repr(C)]
struct BufferList {
    count: u32,
    buffers: [AudioBuffer; MAX_PLANES],
}

#[link(name = "CoreMedia", kind = "framework")]
unsafe extern "C" {
    fn CMSampleBufferGetFormatDescription(sample: Ref) -> Ref;
    fn CMAudioFormatDescriptionGetStreamBasicDescription(
        desc: Ref,
    ) -> *const AudioStreamBasicDescription;
    fn CMSampleBufferGetNumSamples(sample: Ref) -> isize;
    fn CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer(
        sample: Ref,
        needed: *mut usize,
        list: *mut BufferList,
        capacity: usize,
        allocator: Ref,
        memory: Ref,
        flags: u32,
        retained: *mut Ref,
    ) -> i32;
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(obj: Ref);
}
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGMainDisplayID() -> u32;
}

// A delegate carries only an immutable generation number. Removing its entry
// is the stop barrier: delayed callbacks cannot reach a new share's queue.
static NEXT: AtomicUsize = AtomicUsize::new(1);
static OUTPUTS: OnceLock<Mutex<HashMap<usize, Output>>> = OnceLock::new();
static DELEGATE: OnceLock<Option<&'static Class>> = OnceLock::new();

struct Output {
    bridge: Arc<MediaBridge>,
    active: Arc<AtomicBool>,
    pcm: Pcm,
    _native: Option<Native>,
}

struct Native {
    stream: StrongPtr,
    _delegate: StrongPtr,
}

// SAFETY: SCStream supports asynchronous stop from any queue. The delegate
// has only a read-only integer ivar. Both retained references travel together.
unsafe impl Send for Native {}

impl Drop for Native {
    fn drop(&mut self) {
        unsafe {
            let () = msg_send![*self.stream, stopCaptureWithCompletionHandler: nil];
        }
    }
}

fn outputs() -> MutexGuard<'static, HashMap<usize, Output>> {
    OUTPUTS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn stop(id: usize) {
    let output = {
        let mut all = outputs();
        let Some(out) = all.remove(&id) else { return };
        out.active.store(false, Ordering::Release);
        out.bridge.set_screen_audio_enabled(false);
        out
    };
    // Never call the framework under the callback lock.
    drop(output);
}

pub(in crate::home::desktop_screen_capture) struct Capture {
    id: usize,
    active: Arc<AtomicBool>,
}

impl Drop for Capture {
    fn drop(&mut self) {
        stop(self.id);
    }
}

impl Capture {
    fn pending(bridge: Arc<MediaBridge>) -> Self {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let active = Arc::new(AtomicBool::new(false));
        outputs().insert(
            id,
            Output {
                bridge,
                active: active.clone(),
                pcm: Pcm::default(),
                _native: None,
            },
        );
        Self { id, active }
    }

    pub(in crate::home::desktop_screen_capture) fn active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }

    pub(in crate::home::desktop_screen_capture) fn start(
        target: TargetKind,
        bridge: Arc<MediaBridge>,
    ) -> Option<Self> {
        if target == TargetKind::AppWindow {
            return None;
        }
        let class = (*DELEGATE.get_or_init(register))?;
        let capture = Self::pending(bridge);
        let id = capture.id;
        let completion = objc_block!(move |content: ObjcId, error: ObjcId| {
            if !error.is_null() || content.is_null() || !outputs().contains_key(&id) {
                stop(id);
                return;
            }
            if let Some(native) = unsafe { configure(content, target, class, id) } {
                start_stream(id, native);
            } else {
                stop(id);
            }
        });
        unsafe {
            let () = msg_send![class!(SCShareableContent),
                getShareableContentExcludingDesktopWindows: YES onScreenWindowsOnly: YES completionHandler: &completion];
        }
        Some(capture)
    }
}

fn register() -> Option<&'static Class> {
    unsafe {
        // Keep the image loaded for the lifetime of the registered class.
        if libc::dlopen(
            c"/System/Library/Frameworks/ScreenCaptureKit.framework/ScreenCaptureKit".as_ptr(),
            libc::RTLD_LAZY,
        )
        .is_null()
            || objc_getClass(c"SCShareableContent".as_ptr()).is_null()
        {
            return None;
        }
        let config = StrongPtr::new(msg_send![Class::get("SCStreamConfiguration")?, new]);
        if config.is_null() {
            return None;
        }
        let audio: BOOL = msg_send![*config, respondsToSelector: sel!(setCapturesAudio:)];
        let exclude: BOOL =
            msg_send![*config, respondsToSelector: sel!(setExcludesCurrentProcessAudio:)];
        if audio != YES || exclude != YES {
            return None;
        }
        let mut decl = ClassDecl::new("HagencyShareSoundOutput", class!(NSObject))?;
        decl.add_protocol(Protocol::get("SCStreamOutput")?);
        decl.add_protocol(Protocol::get("SCStreamDelegate")?);
        decl.add_ivar::<usize>("generation");
        decl.add_method(
            sel!(stream:didOutputSampleBuffer:ofType:),
            sample_ready as extern "C" fn(&Object, Sel, ObjcId, ObjcId, isize),
        );
        decl.add_method(
            sel!(stream:didStopWithError:),
            stopped as extern "C" fn(&Object, Sel, ObjcId, ObjcId),
        );
        Some(decl.register())
    }
}

unsafe fn find(items: ObjcId, matches: impl Fn(ObjcId) -> bool) -> Option<ObjcId> {
    let count: usize = unsafe { msg_send![items, count] };
    (0..count)
        .map(|index| unsafe { msg_send![items, objectAtIndex: index] })
        .find(|item| matches(*item))
}

unsafe fn configure(
    content: ObjcId,
    target: TargetKind,
    class: &Class,
    id: usize,
) -> Option<Native> {
    unsafe {
        let displays: ObjcId = msg_send![content, displays];
        let primary = CGMainDisplayID();
        let requested = match target {
            TargetKind::Display(display) => display,
            TargetKind::OsWindow(_) => primary,
            TargetKind::AppWindow => return None,
        };
        let display_by_id = |wanted| {
            find(displays, |display| {
                let actual: u32 = msg_send![display, displayID];
                actual == wanted
            })
        };
        let display = display_by_id(requested).or_else(|| display_by_id(primary))?;
        let empty: ObjcId = msg_send![class!(NSArray), array];
        let filter = if let TargetKind::OsWindow(window_id) = target {
            let windows: ObjcId = msg_send![content, windows];
            let window = find(windows, |window| {
                let actual: u32 = msg_send![window, windowID];
                actual == window_id
            })?;
            let app: ObjcId = msg_send![window, owningApplication];
            if app.is_null() {
                return None;
            }
            let pid: i32 = msg_send![app, processID];
            if pid <= 0 || pid == std::process::id() as i32 {
                return None;
            }
            // Never widen a missing or in-process window to system sound.
            let apps: ObjcId = msg_send![class!(NSArray), arrayWithObject: app];
            if apps.is_null() {
                return None;
            }
            let filter: ObjcId = msg_send![class!(SCContentFilter), alloc];
            StrongPtr::new(
                msg_send![filter, initWithDisplay: display includingApplications: apps exceptingWindows: empty],
            )
        } else {
            let filter: ObjcId = msg_send![class!(SCContentFilter), alloc];
            StrongPtr::new(msg_send![filter, initWithDisplay: display excludingWindows: empty])
        };
        if filter.is_null() {
            return None;
        }
        let config = StrongPtr::new(msg_send![class!(SCStreamConfiguration), new]);
        if config.is_null() {
            return None;
        }
        let () = msg_send![*config, setWidth: 2usize];
        let () = msg_send![*config, setHeight: 2usize];
        let () = msg_send![*config, setSampleRate: 48000isize];
        let () = msg_send![*config, setChannelCount: 1isize];
        let () = msg_send![*config, setExcludesCurrentProcessAudio: YES];
        let () = msg_send![*config, setCapturesAudio: YES];
        let excluded: BOOL = msg_send![*config, excludesCurrentProcessAudio];
        if excluded != YES {
            return None;
        }
        let delegate = StrongPtr::new(msg_send![class, new]);
        (*delegate).as_mut()?.set_ivar("generation", id);
        let alloc: ObjcId = msg_send![class!(SCStream), alloc];
        let stream = StrongPtr::new(
            msg_send![alloc, initWithFilter: *filter configuration: *config delegate: *delegate],
        );
        if stream.is_null() {
            return None;
        }
        let added: BOOL = msg_send![*stream, addStreamOutput: *delegate type: AUDIO sampleHandlerQueue: nil error: ptr::null_mut::<ObjcId>()];
        if added != YES {
            return None;
        }
        Some(Native {
            stream,
            _delegate: delegate,
        })
    }
}

fn start_stream(id: usize, native: Native) {
    if !outputs().contains_key(&id) {
        return;
    }
    // Keep the stream in the capture generation, never in its own completion
    // block. Stop must work even when the start callback is delayed or lost.
    let completion = objc_block!(move |error: ObjcId| {
        if !error.is_null() {
            stop(id);
        }
    });
    unsafe {
        let () = msg_send![*native.stream, startCaptureWithCompletionHandler: &completion];
    }
    // Cancellation during start removes the entry. In that case Native drops
    // here, outside the registry lock, and immediately stops the stream.
    if let Some(out) = outputs().get_mut(&id) {
        out._native = Some(native);
    }
}

extern "C" fn stopped(this: &Object, _: Sel, _: ObjcId, _: ObjcId) {
    stop(unsafe { *this.get_ivar("generation") });
}

extern "C" fn sample_ready(this: &Object, _: Sel, _: ObjcId, sample: ObjcId, kind: isize) {
    if kind != AUDIO || sample.is_null() {
        return;
    }
    unsafe {
        let id: usize = *this.get_ivar("generation");
        let sample = sample.cast();
        let desc = CMSampleBufferGetFormatDescription(sample);
        if desc.is_null() {
            return;
        }
        let Some(fmt) = CMAudioFormatDescriptionGetStreamBasicDescription(desc).as_ref() else {
            return;
        };
        let frames = CMSampleBufferGetNumSamples(sample);
        if frames <= 0 {
            return;
        }
        let mut list: BufferList = mem::zeroed();
        let mut retained = ptr::null();
        let status = CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer(
            sample,
            ptr::null_mut(),
            &mut list,
            mem::size_of::<BufferList>(),
            ptr::null(),
            ptr::null(),
            0,
            &mut retained,
        );
        if !retained.is_null() {
            if status == 0 {
                consume(id, fmt, &list, frames as usize);
            }
            CFRelease(retained);
        }
    }
}

// SAFETY: buffer slices borrow the retained CMBlockBuffer only in this call.
unsafe fn consume(id: usize, fmt: &AudioStreamBasicDescription, list: &BufferList, frames: usize) {
    let Some(buffers) = list.buffers.get(..list.count as usize) else {
        return;
    };
    let mut planes: [&[u8]; MAX_PLANES] = [&[]; MAX_PLANES];
    for (plane, buffer) in planes.iter_mut().zip(buffers) {
        if buffer.data.is_null()
            || buffer.channels
                != if fmt.flags & super::PLANAR != 0 {
                    1
                } else {
                    fmt.channels
                }
        {
            return;
        }
        *plane = unsafe { std::slice::from_raw_parts(buffer.data, buffer.size as usize) };
    }
    if let Some(out) = outputs().get_mut(&id) {
        out.pcm
            .append(fmt, &planes[..buffers.len()], frames, |block| {
                // Arm only once, on the first full audio frame. Don't lose it
                // while waiting for the next UI pump, or rearm after revocation.
                if !out.active.load(Ordering::Relaxed) {
                    out.bridge.set_screen_audio_enabled(true);
                    out.active.store(true, Ordering::Release);
                }
                out.bridge.push_screen_audio_frame(block);
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delegate_registration_needs_no_capture_permission() {
        let class = *DELEGATE.get_or_init(register);
        // macOS 12 and earlier have no screen sound.
        if let Some(config) = Class::get("SCStreamConfiguration") {
            unsafe {
                let instance = StrongPtr::new(msg_send![config, new]);
                let supported: BOOL =
                    msg_send![*instance, respondsToSelector: sel!(setExcludesCurrentProcessAudio:)];
                if supported == YES {
                    let delegate = StrongPtr::new(msg_send![class.unwrap(), new]);
                    let ready: BOOL = msg_send![*delegate, respondsToSelector: sel!(stream:didOutputSampleBuffer:ofType:)];
                    assert_eq!(ready, YES);
                }
            }
        }
    }

    #[test]
    fn own_window_never_starts_and_old_callbacks_cannot_stop_new_capture() {
        let bridge = Arc::new(MediaBridge::default());
        assert!(Capture::start(TargetKind::AppWindow, bridge.clone()).is_none());
        let old = Capture::pending(bridge.clone());
        let id = old.id;
        assert!(!old.active());
        drop(old);
        let current = Capture::pending(bridge);
        let fmt = AudioStreamBasicDescription {
            rate: 48000.,
            format: u32::from_be_bytes(*b"lpcm"),
            flags: super::super::FLOAT,
            bits: 32,
            stride: 4,
            channels: 1,
            ..Default::default()
        };
        let block = [0.25f32; 960];
        let list = BufferList {
            count: 1,
            buffers: [AudioBuffer {
                channels: 1,
                size: 3840,
                data: block.as_ptr().cast(),
            }; MAX_PLANES],
        };
        unsafe {
            consume(id, &fmt, &list, 960);
        }
        assert!(!current.active());
        unsafe {
            consume(current.id, &fmt, &list, 960);
        }
        stop(id);
        assert!(current.active());
        stop(current.id);
        assert!(!current.active());
        assert!(!outputs().contains_key(&current.id));
    }
}
