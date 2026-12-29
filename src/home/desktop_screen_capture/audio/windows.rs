//! WASAPI process loopback only. An unsupported Windows build or format must
//! never turn into endpoint loopback (which includes our own speaker playout).
use super::super::TargetKind;
use super::{AudioStreamBasicDescription, FLOAT, Generation, MediaBridge, Pcm, SIGNED};
use std::{
    ffi::c_void,
    mem::{self, size_of},
    ptr::{null, null_mut},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU32, Ordering},
    },
};

type Ptr = *mut c_void;
type Hr = i32;
type Handle = isize;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcessId() -> u32;
    fn GetLastError() -> u32;
    fn GetSystemDirectoryW(buffer: *mut u16, size: u32) -> u32;
    fn LoadLibraryW(name: *const u16) -> Handle;
    fn FreeLibrary(module: Handle) -> i32;
    fn GetProcAddress(module: Handle, name: *const u8) -> Ptr;
    fn CreateEventW(attrs: Ptr, manual: i32, initial: i32, name: *const u16) -> Handle;
    fn SetEvent(event: Handle) -> i32;
    fn WaitForMultipleObjects(n: u32, events: *const Handle, all: i32, ms: u32) -> u32;
    fn CloseHandle(handle: Handle) -> i32;
    fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> Handle;
    fn Process32FirstW(snapshot: Handle, info: *mut ProcessEntry) -> i32;
    fn Process32NextW(snapshot: Handle, info: *mut ProcessEntry) -> i32;
}
#[link(name = "ole32")]
unsafe extern "system" {
    fn CoInitializeEx(reserved: Ptr, flags: u32) -> Hr;
    fn CoUninitialize();
    fn CoTaskMemFree(mem: Ptr);
}
#[link(name = "user32")]
unsafe extern "system" {
    fn GetWindowThreadProcessId(window: Handle, pid: *mut u32) -> u32;
}

#[repr(C)]
struct ProcessEntry {
    _size: u32,
    _usage: u32,
    pid: u32,
    _heap: usize,
    _module: u32,
    _threads: u32,
    parent: u32,
    _priority: i32,
    _flags: u32,
    _exe: [u16; 260],
}

// Including an ancestor (e.g. the shell that launched Hagency) would include
// our audio as well. Refuse ambiguous or cyclic trees.
fn foreign_tree(pid: u32, me: u32) -> bool {
    if pid == 0 || pid == me {
        return false;
    }
    unsafe {
        let handle = CreateToolhelp32Snapshot(2, 0); // TH32CS_SNAPPROCESS
        if handle == -1 {
            return false;
        }
        let mut entry: ProcessEntry = mem::zeroed();
        entry._size = size_of::<ProcessEntry>() as u32;
        let mut parents = std::collections::HashMap::new();
        let mut ok = Process32FirstW(handle, &mut entry);
        while ok != 0 {
            parents.insert(entry.pid, entry.parent);
            ok = Process32NextW(handle, &mut entry);
        }
        let complete = GetLastError() == 18; // ERROR_NO_MORE_FILES
        CloseHandle(handle);
        complete && super::excludes_self(&parents, pid, me)
    }
}

struct Event(Handle);
impl Event {
    fn create(manual: bool) -> Option<Self> {
        let h = unsafe { CreateEventW(null_mut(), manual as i32, 0, null()) };
        (h != 0).then(|| Self(h))
    }
    fn signal(&self) {
        unsafe {
            SetEvent(self.0);
        }
    }
    fn wait(&self, stop: &Event, timeout: u32) -> bool {
        // Lowest signalled index wins, so stop has priority over a ready packet.
        unsafe { WaitForMultipleObjects(2, [stop.0, self.0].as_ptr(), 0, timeout) == 1 }
    }
}
impl Drop for Event {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

#[repr(C)]
#[derive(PartialEq, Eq)]
struct Guid(u32, u16, u16, [u8; 8]);
impl Guid {
    const fn from(value: u128) -> Self {
        Self(
            (value >> 96) as u32,
            (value >> 80) as u16,
            (value >> 64) as u16,
            (value as u64).to_be_bytes(),
        )
    }
}
const UNKNOWN: Guid = Guid::from(0x00000000_0000_0000_c000_000000000046);
const COMPLETION: Guid = Guid::from(0x41d949ab_9862_444a_80f6_c261334da5eb);
const AGILE: Guid = Guid::from(0x94ea2b94_e9cc_49e0_c0ff_ee64ca8f5b90);
const AUDIO: Guid = Guid::from(0x1cb9ad4c_dbfa_4c32_b178_c2f568a703b2);
const CAPTURE: Guid = Guid::from(0xc8adbd64_e71e_48a0_a4de_185c395cd317);

#[repr(C)]
struct Unknown {
    query: unsafe extern "system" fn(Ptr, *const Guid, *mut Ptr) -> Hr,
    _add_ref: unsafe extern "system" fn(Ptr) -> u32,
    release: unsafe extern "system" fn(Ptr) -> u32,
}
#[repr(C)]
struct Callback {
    _base: Unknown,
    _complete: unsafe extern "system" fn(Ptr, Ptr) -> Hr,
}
#[repr(C)]
struct Operation {
    _base: Unknown,
    result: unsafe extern "system" fn(Ptr, *mut Hr, *mut Ptr) -> Hr,
}
#[repr(C)]
struct AudioClient {
    _base: Unknown,
    initialize: unsafe extern "system" fn(Ptr, i32, u32, i64, i64, *const Wave, *const Guid) -> Hr,
    _buffer_latency_padding_supported: [usize; 4],
    mix_format: unsafe extern "system" fn(Ptr, *mut WavePtr) -> Hr,
    _period: usize,
    start: unsafe extern "system" fn(Ptr) -> Hr,
    stop: unsafe extern "system" fn(Ptr) -> Hr,
    _reset: usize,
    set_event: unsafe extern "system" fn(Ptr, Handle) -> Hr,
    service: unsafe extern "system" fn(Ptr, *const Guid, *mut Ptr) -> Hr,
}
#[repr(C)]
struct CaptureClient {
    _base: Unknown,
    buffer: unsafe extern "system" fn(
        Ptr,
        *mut *const u8,
        *mut u32,
        *mut u32,
        *mut u64,
        *mut u64,
    ) -> Hr,
    release: unsafe extern "system" fn(Ptr, u32) -> Hr,
    next: unsafe extern "system" fn(Ptr, *mut u32) -> Hr,
}

// SAFETY: the COM object owns a vtable for its entire lifetime. The caller
// chooses the exact interface requested from Activate/GetService.
unsafe fn vtable<'a, T>(p: Ptr) -> &'a T {
    unsafe { &**p.cast::<*const T>() }
}
struct Com(Ptr);
impl Drop for Com {
    fn drop(&mut self) {
        unsafe {
            (vtable::<Unknown>(self.0).release)(self.0);
        }
    }
}
struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
}

// IAgileObject: ActivateCompleted may run on any MTA thread. The operation
// retains its own reference if the capture stops during asynchronous activation.
#[repr(C)]
struct Handler {
    _table: &'static Callback,
    refs: AtomicU32,
    ready: Event,
    result: Mutex<Option<Com>>,
}
static CALLBACK: Callback = Callback {
    _base: Unknown {
        query,
        _add_ref: add_ref,
        release,
    },
    _complete: complete,
};
unsafe extern "system" fn query(this: Ptr, iid: *const Guid, out: *mut Ptr) -> Hr {
    unsafe {
        if out.is_null() || iid.is_null() {
            return 0x80004003u32 as Hr;
        }
        *out = null_mut();
        if *iid != UNKNOWN && *iid != COMPLETION && *iid != AGILE {
            return 0x80004002u32 as Hr;
        }
        add_ref(this);
        *out = this;
        0
    }
}
unsafe extern "system" fn add_ref(this: Ptr) -> u32 {
    unsafe {
        (*this.cast::<Handler>())
            .refs
            .fetch_add(1, Ordering::Relaxed)
            + 1
    }
}
unsafe extern "system" fn release(this: Ptr) -> u32 {
    unsafe {
        let count = (*this.cast::<Handler>())
            .refs
            .fetch_sub(1, Ordering::AcqRel)
            - 1;
        if count == 0 {
            drop(Box::from_raw(this.cast::<Handler>()));
        }
        count
    }
}
unsafe extern "system" fn complete(this: Ptr, op: Ptr) -> Hr {
    unsafe {
        let handler = &*this.cast::<Handler>();
        let (mut hr, mut p) = (-1, null_mut());
        if !op.is_null()
            && (vtable::<Operation>(op).result)(op, &mut hr, &mut p) >= 0
            && hr >= 0
            && !p.is_null()
        {
            let unknown = Com(p);
            let mut client = null_mut();
            if (vtable::<Unknown>(unknown.0).query)(unknown.0, &AUDIO, &mut client) >= 0
                && !client.is_null()
            {
                *handler.result.lock().unwrap_or_else(|e| e.into_inner()) = Some(Com(client));
            }
        }
        handler.ready.signal();
        0
    }
}

#[repr(C)]
struct Params {
    _kind: u32,
    _pid: u32,
    _mode: u32,
}
#[repr(C)]
struct Variant {
    _vt: u16,
    _reserved: [u16; 3],
    _size: u32,
    _blob: *mut Params,
}
type Activate =
    unsafe extern "system" fn(*const u16, *const Guid, *mut Variant, Ptr, *mut Ptr) -> Hr;
static ACTIVATE: OnceLock<Option<Activate>> = OnceLock::new();

fn load() -> Option<Activate> {
    // Pin the system DLL once, even if the last activation completes after
    // the worker exits. Do not search the current working directory.
    unsafe {
        let mut dir = [0u16; 260];
        let len = GetSystemDirectoryW(dir.as_mut_ptr(), dir.len() as u32) as usize;
        if len == 0 || len >= dir.len() {
            return None;
        }
        let mut path = dir[..len].to_vec();
        path.extend("\\mmdevapi.dll\0".encode_utf16());
        let dll = LoadLibraryW(path.as_ptr());
        if dll == 0 {
            return None;
        }
        let p = GetProcAddress(dll, c"ActivateAudioInterfaceAsync".as_ptr().cast());
        if p.is_null() {
            FreeLibrary(dll);
            return None;
        }
        Some(mem::transmute::<Ptr, Activate>(p))
    }
}

fn activate(params: &mut Params, stop: &Event) -> Option<Com> {
    let call = (*ACTIVATE.get_or_init(load))?;
    let mut variant = Variant {
        _vt: 65,
        _reserved: [0; 3],
        _size: size_of::<Params>() as u32,
        _blob: params,
    }; // VT_BLOB
    let device: Vec<_> = "VAD\\Process_Loopback\0".encode_utf16().collect();
    let cb = Com(Box::into_raw(Box::new(Handler {
        _table: &CALLBACK,
        refs: AtomicU32::new(1),
        ready: Event::create(false)?,
        result: Mutex::new(None),
    }))
    .cast());
    unsafe {
        let mut op = null_mut();
        if call(device.as_ptr(), &AUDIO, &mut variant, cb.0, &mut op) < 0 || op.is_null() {
            return None;
        }
        let _operation = Com(op);
        let handler = &*cb.0.cast::<Handler>();
        if !handler.ready.wait(stop, 10000) {
            return None;
        }
        handler
            .result
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }
}

type WavePtr = *mut Wave;
#[repr(C, packed)]
struct Wave {
    tag: u16,
    channels: u16,
    rate: u32,
    _byte_rate: u32,
    align: u16,
    bits: u16,
    extra: u16,
}

// SAFETY: the full cbSize extension follows this WAVEFORMATEX allocation.
unsafe fn description(ptr: *const Wave) -> Option<AudioStreamBasicDescription> {
    let w = unsafe { &*ptr };
    let mut tag = w.tag;
    if tag == 0xfffe && w.extra >= 22 {
        // WAVEFORMATEXTENSIBLE.SubFormat is at offset 24.
        let sub = unsafe { ptr.cast::<u8>().add(24).cast::<Guid>().read_unaligned() };
        if sub == Guid::from(0x00000001_0000_0010_8000_00aa00389b71) {
            tag = 1;
        }
        if sub == Guid::from(0x00000003_0000_0010_8000_00aa00389b71) {
            tag = 3;
        }
    }
    let rate = w.rate;
    let channels = w.channels;
    let bits = w.bits;
    let flags = match (tag, bits) {
        (1, 16 | 24 | 32) => SIGNED,
        (3, 32) => FLOAT,
        _ => return None,
    };
    if !(8000..=384000).contains(&rate)
        || !(1..=32).contains(&channels)
        || w.align != channels * (bits / 8)
    {
        return None;
    }
    Some(AudioStreamBasicDescription {
        rate: rate as f64,
        format: u32::from_be_bytes(*b"lpcm"),
        flags,
        stride: w.align.into(),
        channels: channels.into(),
        bits: bits.into(),
        ..Default::default()
    })
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(size_of::<Guid>() == 16);
    assert!(size_of::<Wave>() == 18);
    assert!(size_of::<Variant>() == 24);
    assert!(size_of::<Params>() == 12);
    assert!(std::mem::offset_of!(AudioClient, service) == 14 * size_of::<usize>());
};

const LOOPBACK_EVENT: u32 = 0x20000 | 0x40000;
const AUTO_SRC: u32 = 0x80000000 | 0x08000000;
const SILENT: u32 = 2;

fn initialize(params: &mut Params, stop: &Event) -> Option<(Com, AudioStreamBasicDescription)> {
    let requested = Wave {
        tag: 3,
        channels: 2,
        rate: 48000,
        _byte_rate: 384000,
        align: 8,
        bits: 32,
        extra: 0,
    };
    let client = activate(params, stop)?;
    unsafe {
        if (vtable::<AudioClient>(client.0).initialize)(
            client.0,
            0,
            LOOPBACK_EVENT | AUTO_SRC,
            200000,
            0,
            &requested,
            null(),
        ) >= 0
        {
            return Some((client, description(&requested)?));
        }
        drop(client);
        // An unsuccessful Initialize may poison the client. Re-activate with
        // identical process filtering before asking for its native mix format.
        let client = activate(params, stop)?;
        let api = vtable::<AudioClient>(client.0);
        let mut mix = null_mut();
        if (api.mix_format)(client.0, &mut mix) < 0 || mix.is_null() {
            // Some process-loopback implementations have no physical
            // GetMixFormat. Try standard stereo PCM on the filtered client.
            let pcm = Wave {
                tag: 1,
                channels: 2,
                rate: 48000,
                _byte_rate: 192000,
                align: 4,
                bits: 16,
                extra: 0,
            };
            if (api.initialize)(client.0, 0, LOOPBACK_EVENT, 200000, 0, &pcm, null()) < 0 {
                return None;
            }
            return Some((client, description(&pcm)?));
        }
        let fmt = description(mix);
        let ok = fmt.is_some()
            && (api.initialize)(client.0, 0, LOOPBACK_EVENT, 200000, 0, mix, null()) >= 0;
        CoTaskMemFree(mix.cast());
        if ok { Some((client, fmt?)) } else { None }
    }
}

fn pump(
    capture: &Com,
    fmt: &AudioStreamBasicDescription,
    generation: &Generation,
    ready: &Event,
    stop: &Event,
) -> Option<()> {
    let mut pcm = Pcm::default();
    unsafe {
        let api = vtable::<CaptureClient>(capture.0);
        while ready.wait(stop, u32::MAX) {
            // Drain queued packets, but don't starve a stop event.
            for _ in 0..64 {
                let mut n = 0;
                if (api.next)(capture.0, &mut n) < 0 {
                    return None;
                }
                if n == 0 {
                    break;
                }
                let (mut data, mut frames, mut flags) = (null(), 0, 0);
                let hr = (api.buffer)(
                    capture.0,
                    &mut data,
                    &mut frames,
                    &mut flags,
                    null_mut(),
                    null_mut(),
                );
                if hr < 0 {
                    return None;
                }
                if hr != 0 {
                    break;
                }
                let count = frames as usize;
                let ok = if frames == 0 || frames > fmt.rate as u32 {
                    false
                } else if flags & SILENT != 0 {
                    pcm.silence(fmt.rate as u32, count, |b| generation.push(b));
                    true
                } else if !data.is_null() {
                    let bytes = std::slice::from_raw_parts(data, count * fmt.stride as usize);
                    pcm.append(fmt, &[bytes], count, |b| generation.push(b))
                } else {
                    false
                };
                if (api.release)(capture.0, frames) < 0 || !ok {
                    return None;
                }
            }
        }
        Some(())
    }
}

fn run(mut params: Params, generation: &Generation, stop: &Event) -> Option<()> {
    unsafe {
        if CoInitializeEx(null_mut(), 0) < 0 {
            return None;
        }
        let _apartment = Apartment;
        let ready = Event::create(false)?;
        let (client, fmt) = initialize(&mut params, stop)?;
        let api = vtable::<AudioClient>(client.0);
        let mut p = null_mut();
        if (api.set_event)(client.0, ready.0) < 0
            || (api.service)(client.0, &CAPTURE, &mut p) < 0
            || p.is_null()
        {
            return None;
        }
        let capture = Com(p);
        if (api.start)(client.0) < 0 {
            return None;
        }
        let result = pump(&capture, &fmt, generation, &ready, stop);
        (api.stop)(client.0);
        result
    }
}

pub(in crate::home::desktop_screen_capture) struct Capture {
    stop: Arc<Event>,
    generation: Arc<Generation>,
}

impl Capture {
    pub(in crate::home::desktop_screen_capture) fn start(
        target: TargetKind,
        bridge: Arc<MediaBridge>,
    ) -> Option<Self> {
        let me = unsafe { GetCurrentProcessId() };
        let (pid, mode) = match target {
            TargetKind::Display(_) => (me, 1), // EXCLUDE_TARGET_PROCESS_TREE
            TargetKind::OsWindow(window) => {
                let mut pid = 0;
                if unsafe { GetWindowThreadProcessId(window as Handle, &mut pid) } == 0
                    || !foreign_tree(pid, me)
                {
                    return None;
                }
                (pid, 0) // INCLUDE_TARGET_PROCESS_TREE
            }
            TargetKind::AppWindow => return None,
        };
        let stop = Arc::new(Event::create(true)?);
        let generation = Generation::new(bridge);
        let capture = Self {
            stop: stop.clone(),
            generation: generation.clone(),
        };
        std::thread::Builder::new()
            .name("meeting-wasapi".into())
            .spawn(move || {
                let _ = run(
                    Params {
                        _kind: 1,
                        _pid: pid,
                        _mode: mode,
                    },
                    &generation,
                    &stop,
                );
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
        self.stop.signal();
        self.generation.stop();
    }
}
