//! One libpulse mainloop per share. The server must support direct recording
//! from a particular sink input. Never fall back to recording the whole sink.
use super::super::{TargetKind, dynamic::Library, os};
use super::{Generation, MediaBridge, mixer};
use std::{
    collections::{HashMap, HashSet},
    ffi::{CStr, CString, c_char, c_void},
    ptr::{null, null_mut},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub(in crate::home::desktop_screen_capture) struct Capture {
    generation: Arc<Generation>,
    stop: Arc<AtomicBool>,
}

impl Capture {
    pub(in crate::home::desktop_screen_capture) fn start(
        target: TargetKind,
        bridge: Arc<MediaBridge>,
    ) -> Option<Self> {
        if target == TargetKind::AppWindow {
            return None;
        }
        let generation = Generation::new(bridge);
        let stop = Arc::new(AtomicBool::new(false));
        let capture = Self {
            generation: generation.clone(),
            stop: stop.clone(),
        };
        std::thread::Builder::new()
            .name("meeting-pulse".into())
            .spawn(move || {
                let _ = run(target, &generation, &stop);
                generation.stop();
            })
            .ok()?;
        Some(capture)
    }

    pub(in crate::home::desktop_screen_capture) fn active(&self) -> bool {
        self.generation.active()
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.generation.stop();
    }
}

type Ptr = *mut c_void;
type Name = *const c_char;

#[repr(C)]
struct SampleSpec {
    _format: i32,
    _rate: u32,
    _channels: u8,
}

// Prefixes of pa_sink_info and pa_sink_input_info in pulse/introspect.h.
// pa_channel_map and pa_cvolume both begin with the channel count,
// followed by an aligned array of 32 channel positions or volume values.
#[repr(C)]
struct Channels {
    _count: u8,
    _values: [u32; 32],
}

#[repr(C)]
struct Sink {
    _name: Name,
    index: u32,
    _description: Name,
    _spec: SampleSpec,
    _map: Channels,
    _owner: u32,
    _volume: Channels,
    _mute: i32,
    _source: u32,
    monitor: Name,
}

#[repr(C)]
struct SinkInput {
    index: u32,
    _name: Name,
    _owner: u32,
    client: u32,
    sink: u32,
    _spec: SampleSpec,
    _map: Channels,
    _volume: Channels,
    _buffer_us: u64,
    _sink_us: u64,
    _resample: Name,
    _driver: Name,
    mute: i32,
    properties: Ptr,
    corked: i32,
}

#[repr(C)]
struct BufferAttr {
    _maxlength: u32,
    _tlength: u32,
    _prebuf: u32,
    _minreq: u32,
    _fragsize: u32,
}

// Keep ABI declarations and required symbol names in one place.
macro_rules! pulse_api {
    ($($name:ident($($arg:ty),*) $(-> $result:ty)?;)+) => {
        struct Api {
            $($name: unsafe extern "C" fn($($arg),*) $(-> $result)?,)+
            _lib: Library,
        }
        impl Api {
            fn load() -> Option<Self> {
                let lib = Library::open(c"libpulse.so.0")?;
                Some(Self {
                    $($name: unsafe {lib.symbol(CStr::from_bytes_with_nul(concat!(stringify!($name), "\0").as_bytes()).ok()?)?},)+
                    _lib: lib,
                })
            }
        }
    }
}

pulse_api! {
    pa_mainloop_new() -> Ptr;
    pa_mainloop_get_api(Ptr) -> Ptr;
    pa_mainloop_iterate(Ptr,i32,*mut i32) -> i32;
    pa_mainloop_free(Ptr);
    pa_context_new(Ptr,Name) -> Ptr;
    pa_context_connect(Ptr,Name,u32,Ptr) -> i32;
    pa_context_get_state(Ptr) -> i32;
    pa_context_get_index(Ptr) -> u32;
    pa_context_get_server_protocol_version(Ptr) -> u32;
    pa_context_set_subscribe_callback(Ptr,extern "C" fn(Ptr,u32,u32,Ptr),Ptr);
    pa_context_subscribe(Ptr,u32,extern "C" fn(Ptr,i32,Ptr),Ptr) -> Ptr;
    pa_context_get_sink_info_list(Ptr,extern "C" fn(Ptr,*const Sink,i32,Ptr),Ptr) -> Ptr;
    pa_context_get_sink_input_info_list(Ptr,extern "C" fn(Ptr,*const SinkInput,i32,Ptr),Ptr) -> Ptr;
    pa_context_disconnect(Ptr);
    pa_context_unref(Ptr);
    pa_operation_unref(Ptr);
    pa_proplist_gets(Ptr,Name) -> Name;
    pa_stream_new(Ptr,Name,*const SampleSpec,Ptr) -> Ptr;
    pa_stream_set_monitor_stream(Ptr,u32) -> i32;
    pa_stream_get_monitor_stream(Ptr) -> u32;
    pa_stream_connect_record(Ptr,Name,*const BufferAttr,u32) -> i32;
    pa_stream_get_state(Ptr) -> i32;
    pa_stream_peek(Ptr,*mut *const c_void,*mut usize) -> i32;
    pa_stream_drop(Ptr) -> i32;
    pa_stream_disconnect(Ptr) -> i32;
    pa_stream_unref(Ptr);
}

// Check the two critical libpulse ABI offsets on both 64-bit CI targets.
#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(std::mem::offset_of!(Sink, monitor) == 312);
    assert!(std::mem::offset_of!(SinkInput, properties) == 344);
};

const MAX_STREAMS: usize = 32;
const READY: i32 = 4;
const STREAM_READY: i32 = 2;
const SINK_INPUT: u32 = 1 << 2;
const DONT_MOVE: u32 = 0x200;
const ADJUST_LATENCY: u32 = 0x2000;

#[derive(PartialEq, Eq, Clone, Copy)]
struct Identity {
    client: u32,
    pid: u32,
    sink: u32,
}

// Only touched from pa_mainloop_iterate on this worker. Discard a snapshot
// raced by a change and detach the affected index before reading more PCM.
struct Snapshot {
    gets: unsafe extern "C" fn(Ptr, Name) -> Name,
    own_client: u32,
    target: Option<u32>,
    dirty: bool,
    pending: u8,
    failed: bool,
    revoked: HashSet<u32>,
    sinks: HashMap<u32, CString>,
    inputs: HashMap<u32, Identity>,
}

extern "C" fn changed(_: Ptr, _: u32, index: u32, data: Ptr) {
    let s = unsafe { &mut *data.cast::<Snapshot>() };
    s.dirty = true;
    s.revoked.insert(index);
}

extern "C" fn subscribed(_: Ptr, success: i32, data: Ptr) {
    if success == 0 {
        unsafe {
            (*data.cast::<Snapshot>()).failed = true;
        }
    }
}

extern "C" fn sink_info(_: Ptr, info: *const Sink, end: i32, data: Ptr) {
    let s = unsafe { &mut *data.cast::<Snapshot>() };
    if end != 0 {
        s.failed |= end < 0;
        s.pending &= !1;
    } else if let Some(i) = unsafe { info.as_ref() }
        && !i.monitor.is_null()
    {
        s.sinks
            .insert(i.index, unsafe { CStr::from_ptr(i.monitor) }.to_owned());
    }
}

extern "C" fn input_info(_: Ptr, info: *const SinkInput, end: i32, data: Ptr) {
    let s = unsafe { &mut *data.cast::<Snapshot>() };
    if end != 0 {
        s.failed |= end < 0;
        s.pending &= !2;
        return;
    }
    let Some(i) = (unsafe { info.as_ref() }) else {
        return;
    };
    if i.index == u32::MAX
        || i.properties.is_null()
        || i.mute != 0
        || i.corked != 0
        || s.inputs.len() >= MAX_STREAMS
    {
        return;
    }
    let value = unsafe { (s.gets)(i.properties, c"application.process.id".as_ptr()) };
    if value.is_null() {
        return;
    }
    let pid = unsafe { CStr::from_ptr(value) }.to_str().ok();
    if mixer::eligible(pid, i.client, std::process::id(), s.own_client, s.target)
        && let Some(pid) = pid.and_then(|v| v.parse().ok())
    {
        s.inputs.insert(
            i.index,
            Identity {
                client: i.client,
                pid,
                sink: i.sink,
            },
        );
    }
}

struct Session<'a> {
    api: &'a Api,
    main: Ptr,
    context: Ptr,
}
impl Drop for Session<'_> {
    fn drop(&mut self) {
        unsafe {
            if !self.context.is_null() {
                (self.api.pa_context_disconnect)(self.context);
                (self.api.pa_context_unref)(self.context);
            }
            (self.api.pa_mainloop_free)(self.main);
        }
    }
}

struct Monitor<'a> {
    api: &'a Api,
    stream: Ptr,
    id: Identity,
    input: mixer::Input,
}
impl Drop for Monitor<'_> {
    fn drop(&mut self) {
        unsafe {
            (self.api.pa_stream_disconnect)(self.stream);
            (self.api.pa_stream_unref)(self.stream);
        }
    }
}

impl<'a> Monitor<'a> {
    fn attach(session: &Session<'a>, index: u32, id: Identity, name: &CStr) -> Option<Self> {
        if name.to_bytes().is_empty() {
            return None;
        }
        let api = session.api;
        let spec = SampleSpec {
            _format: 5,
            _rate: 48000,
            _channels: 1,
        }; // PA_SAMPLE_FLOAT32LE
        let attr = BufferAttr {
            _maxlength: 4 * 3840,
            _tlength: u32::MAX,
            _prebuf: u32::MAX,
            _minreq: u32::MAX,
            _fragsize: 1920,
        };
        unsafe {
            let stream = (api.pa_stream_new)(
                session.context,
                c"Hagency shared audio".as_ptr(),
                &spec,
                null_mut(),
            );
            if stream.is_null() {
                return None;
            }
            let monitor = Self {
                api,
                stream,
                id,
                input: mixer::Input::default(),
            };
            if (api.pa_stream_set_monitor_stream)(stream, index) < 0
                || (api.pa_stream_get_monitor_stream)(stream) != index
                || (api.pa_stream_connect_record)(
                    stream,
                    name.as_ptr(),
                    &attr,
                    DONT_MOVE | ADJUST_LATENCY,
                ) < 0
            {
                return None;
            }
            Some(monitor)
        }
    }

    fn read(&mut self, index: u32) -> bool {
        let api = self.api;
        unsafe {
            match (api.pa_stream_get_state)(self.stream) {
                0 | 1 => return true,
                STREAM_READY if (api.pa_stream_get_monitor_stream)(self.stream) == index => (),
                _ => return false,
            }
            for _ in 0..16 {
                let (mut bytes, mut len) = (null(), 0);
                if (api.pa_stream_peek)(self.stream, &mut bytes, &mut len) < 0 {
                    return false;
                }
                if len == 0 {
                    break;
                }
                if len % 4 != 0 || len > 1024 * 1024 {
                    return false;
                }
                // A nonempty hole advances just this input's clock.
                let data =
                    (!bytes.is_null()).then(|| std::slice::from_raw_parts(bytes.cast::<u8>(), len));
                self.input.append(data, len / 4);
                if (api.pa_stream_drop)(self.stream) < 0 {
                    return false;
                }
            }
        }
        true
    }
}

fn run(target: TargetKind, generation: &Generation, stop: &AtomicBool) -> Option<()> {
    let target = match target {
        TargetKind::Display(0) => None,
        TargetKind::OsWindow(window) => Some(os::window_pid(window)?),
        _ => return None,
    };
    let api = Api::load()?;
    // Stable callback storage must outlive disconnect, including early returns.
    let snapshot = std::cell::UnsafeCell::new(Snapshot {
        gets: api.pa_proplist_gets,
        own_client: u32::MAX,
        target,
        dirty: true,
        pending: 0,
        failed: false,
        revoked: HashSet::new(),
        sinks: HashMap::new(),
        inputs: HashMap::new(),
    });
    let data = snapshot.get().cast::<c_void>();
    unsafe {
        let main = (api.pa_mainloop_new)();
        if main.is_null() {
            return None;
        }
        let mut session = Session {
            api: &api,
            main,
            context: null_mut(),
        };
        let ctx = (api.pa_context_new)((api.pa_mainloop_get_api)(main), c"Hagency".as_ptr());
        if ctx.is_null() {
            return None;
        }
        session.context = ctx;
        if (api.pa_context_connect)(ctx, null(), 1, null_mut()) < 0 {
            return None;
        } // NOAUTOSPAWN
        let mut monitors: HashMap<u32, Monitor<'_>> = HashMap::new();
        let mut next = Instant::now();
        let mut refresh = next;
        let mut subscribed_ok = false;
        let mut waiting_snapshot = false;
        while !stop.load(Ordering::Acquire) {
            if (api.pa_mainloop_iterate)(main, 0, null_mut()) < 0 {
                return None;
            }
            // No reference is held across callback dispatch.
            let snapshot = &mut *snapshot.get();
            if snapshot.failed {
                return None;
            }
            match (api.pa_context_get_state)(ctx) {
                0..=3 => {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                }
                READY => (),
                _ => return None,
            }
            if !subscribed_ok {
                // Older native protocols cannot carry the direct-on-input index.
                if !(13..u32::MAX).contains(&(api.pa_context_get_server_protocol_version)(ctx)) {
                    return None;
                }
                snapshot.own_client = (api.pa_context_get_index)(ctx);
                if snapshot.own_client == u32::MAX {
                    return None;
                }
                (api.pa_context_set_subscribe_callback)(ctx, changed, data);
                let op = (api.pa_context_subscribe)(ctx, SINK_INPUT, subscribed, data);
                if op.is_null() {
                    return None;
                }
                (api.pa_operation_unref)(op);
                subscribed_ok = true;
            }
            for index in snapshot.revoked.drain() {
                monitors.remove(&index);
            }
            let now = Instant::now();
            if snapshot.pending == 0 {
                if waiting_snapshot && !snapshot.dirty {
                    waiting_snapshot = false;
                    monitors.retain(|i, m| snapshot.inputs.get(i) == Some(&m.id));
                    for (&index, &id) in &snapshot.inputs {
                        if let std::collections::hash_map::Entry::Vacant(entry) =
                            monitors.entry(index)
                            && let Some(name) = snapshot.sinks.get(&id.sink)
                            && let Some(monitor) = Monitor::attach(&session, index, id, name)
                        {
                            entry.insert(monitor);
                        }
                    }
                }
                if snapshot.dirty || now >= refresh {
                    snapshot.dirty = false;
                    snapshot.pending = 3;
                    waiting_snapshot = true;
                    snapshot.inputs.clear();
                    snapshot.sinks.clear();
                    let op = (api.pa_context_get_sink_info_list)(ctx, sink_info, data);
                    if op.is_null() {
                        return None;
                    }
                    (api.pa_operation_unref)(op);
                    let op = (api.pa_context_get_sink_input_info_list)(ctx, input_info, data);
                    if op.is_null() {
                        return None;
                    }
                    (api.pa_operation_unref)(op);
                    refresh = now + Duration::from_secs(2);
                }
            }
            monitors.retain(|&i, m| m.read(i));
            if now >= next {
                if let Some(frame) = mixer::mix(monitors.values_mut().map(|m| &mut m.input)) {
                    generation.push(&frame);
                }
                next += Duration::from_millis(20);
                if next <= now {
                    next = now + Duration::from_millis(20);
                }
            }
            // With no attached streams, only subscription work remains.
            let idle = monitors.is_empty() && !waiting_snapshot;
            std::thread::sleep(Duration::from_millis(if idle { 20 } else { 3 }));
        }
    }
    Some(())
}
