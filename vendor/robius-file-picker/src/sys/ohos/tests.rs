// These tests use the same request and descriptor bridge on any Unix host.
// Never launch a host-native picker or require a connected device.
use super::*;
use std::{
    io::{Seek, SeekFrom},
    os::unix::fs::{symlink, PermissionsExt},
    thread::{self, ThreadId},
};

static SERIAL: Mutex<()> = Mutex::new(());
const WAIT: Duration = Duration::from_secs(5);

struct Sandbox(PathBuf);

impl Sandbox {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "picker-test-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        set_temp_dir(path.join("temp"));
        Self(path)
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        *TEMP_DIR.lock().unwrap() = None;
        fs::remove_dir_all(&self.0).unwrap();
    }
}

type Completion = mpsc::Receiver<(ThreadId, Result<Option<PickedFile>>)>;

fn callback() -> (DialogCallback, Completion) {
    let (tx, rx) = mpsc::channel();
    (
        Box::new(move |r| tx.send((thread::current().id(), r)).unwrap()),
        rx,
    )
}

fn completed(rx: Completion) -> Result<Option<PickedFile>> {
    let (worker, result) = rx.recv_timeout(WAIT).unwrap();
    assert_ne!(worker, thread::current().id());
    assert!(matches!(
        rx.recv_timeout(WAIT),
        Err(mpsc::RecvTimeoutError::Disconnected)
    ));
    result
}

fn request() -> (String, Completion) {
    let (done, rx) = callback();
    pick_file(DialogOptions::default(), done).unwrap();
    (take_picker().unwrap().id, rx)
}

fn respond(id: &str, status: i32) -> bool {
    finish_picker(id, status, -1, String::new(), String::new())
}

#[test]
fn native_requests_dequeue_once_and_allow_retry_after_cancel_or_error() {
    let _lock = SERIAL.lock().unwrap();
    let sandbox = Sandbox::new();
    for (kind, expected) in [
        (None, "file"),
        (Some(MediaKind::Image), "image"),
        (Some(MediaKind::Video), "video"),
        (Some(MediaKind::ImageOrVideo), "image_or_video"),
    ] {
        let (done, rx) = callback();
        match kind {
            None => pick_file(DialogOptions::default(), done),
            Some(kind) => pick_media(DialogOptions::default(), kind, done),
        }
        .unwrap();
        let premature = PENDING.lock().unwrap().as_ref().unwrap().id.clone();
        assert!(!respond(&premature, 1));
        let req = take_picker().unwrap();
        assert_eq!(req.kind, expected);
        assert!(!req.id.is_empty());
        assert!(take_picker().is_none());
        let (other, rejected) = callback();
        assert!(matches!(
            pick_file(DialogOptions::default(), other),
            Err(Error::AlreadyOpen)
        ));
        assert!(matches!(
            rejected.try_recv(),
            Err(mpsc::TryRecvError::Disconnected)
        ));
        assert!(!respond("stale", 1));
        assert!(respond(&req.id, 1));
        assert!(!respond(&req.id, 2));
        assert!(completed(rx).unwrap().is_none());
    }
    for status in [2, 0] {
        // provider failure, then an invalid descriptor
        let (id, rx) = request();
        assert!(respond(&id, status));
        assert!(completed(rx).is_err());
    }
    assert!(!sandbox.0.join("temp").exists());
}

#[test]
fn timeout_cannot_clear_or_complete_the_replacement() {
    let _lock = SERIAL.lock().unwrap();
    let _sandbox = Sandbox::new();
    let (done, expired) = callback();
    launch("file", done, Duration::ZERO).unwrap();
    assert!(take_picker().is_none());
    let (id, rx) = request();
    assert!(matches!(completed(expired), Err(Error::Io(e)) if e.kind()==io::ErrorKind::TimedOut));
    assert!(respond(&id, 1));
    assert!(completed(rx).unwrap().is_none());
}

#[test]
fn duplicate_survives_caller_close_and_file_survives_until_last_owner() {
    let _lock = SERIAL.lock().unwrap();
    let sandbox = Sandbox::new();
    let input = sandbox.0.join("input");
    let bytes: Vec<u8> = (0..150_123).map(|n| (n % 251) as u8).collect();
    fs::write(&input, &bytes).unwrap();
    let pick = || {
        let mut source = File::open(&input).unwrap();
        source.seek(SeekFrom::Start(37)).unwrap();
        let (id, rx) = request();
        assert!(finish_picker(
            &id,
            0,
            source.as_raw_fd(),
            "../../folder\\旅行.MP4".into(),
            "video/mp4".into()
        ));
        assert_eq!(source.stream_position().unwrap(), 37);
        drop(source);
        completed(rx).unwrap().unwrap()
    };
    let picked = pick();
    let path = picked.path().unwrap().to_owned();
    let dir = path.parent().unwrap();
    assert_eq!(dir.parent().unwrap(), sandbox.0.join("temp"));
    assert_eq!(path.file_name().unwrap(), "旅行.MP4");
    assert_eq!(picked.display_name(), Some("旅行.MP4"));
    assert_eq!(picked.mime_type(), Some("video/mp4"));
    assert_eq!(picked.size(), Some(bytes.len() as u64));
    assert_eq!(fs::read(&path).unwrap(), bytes);
    assert_eq!(dir.metadata().unwrap().permissions().mode() & 0o777, 0o700);
    assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    let unconsumed = pick();
    let other = unconsumed.path().unwrap().to_owned();
    assert_ne!(other, path);
    drop(unconsumed);
    assert!(!other.parent().unwrap().exists());

    let local = picked.clone().into_local_file().unwrap();
    assert!(local.is_temporary());
    assert_eq!(local.display_name(), picked.display_name());
    assert_eq!(local.mime_type(), picked.mime_type());
    assert_eq!(local.size(), picked.size());
    let last = local.clone();
    drop(picked.into_local_file().unwrap());
    drop(local);
    assert_eq!(fs::read(last.path()).unwrap(), bytes);
    drop(last);
    assert!(!dir.exists());
    assert!(input.exists());
}

#[test]
fn unsafe_names_roots_and_descriptors_cannot_escape_the_sandbox() {
    let _lock = SERIAL.lock().unwrap();
    let sandbox = Sandbox::new();
    for invalid in ["", "  ..  ", "..", "/a/.", "x/../", "a\0b", "x\ny", &"x".repeat(256)] {
        assert_eq!(safe_name(invalid, None), "attachment");
    }
    assert_eq!(safe_name("  photo.jpg  ", None), "photo.jpg");
    assert_eq!(safe_name(&format!("{}.mp4", "中".repeat(90)), None), "attachment.mp4");
    assert_eq!(
        safe_name("..", Some(&"image/png".parse().unwrap())),
        "attachment.png"
    );
    let file = sandbox.0.join("doc");
    for source in [
        File::create(&file).unwrap(),
        File::open(&sandbox.0).unwrap(),
    ] {
        let (id, rx) = request();
        assert!(finish_picker(
            &id,
            0,
            source.as_raw_fd(),
            "a".into(),
            String::new()
        ));
        assert!(completed(rx).is_err());
    }
    let root = app_temp_dir().unwrap();
    symlink(&sandbox.0, &root).unwrap();
    let source = File::open(file).unwrap();
    let (id, rx) = request();
    assert!(finish_picker(
        &id,
        0,
        source.as_raw_fd(),
        "b".into(),
        String::new()
    ));
    assert!(completed(rx).is_err());
    assert_eq!(fs::read_dir(&sandbox.0).unwrap().count(), 2);
    for path in ["relative", "/x/../y", "/"] {
        set_temp_dir(path.into());
        assert!(app_temp_dir().is_err());
    }
}

#[test]
fn interrupted_staging_drops_partial_file_but_explicit_path_transfer_keeps_it() {
    let _lock = SERIAL.lock().unwrap();
    let _sandbox = Sandbox::new();
    let root = app_temp_dir().unwrap();
    let (partial, mut file) = create_private_file(&root, "partial").unwrap();
    file.write_all(b"partial data").unwrap();
    drop(file);
    drop(partial);
    assert_eq!(fs::read_dir(&root).unwrap().count(), 0);

    let (picked, output) = create_private_file(&root, "keep").unwrap();
    drop(output);
    let local = picked.clone().into_local_file().unwrap();
    let owned = picked.into_path().unwrap();
    drop(local);
    assert!(owned.is_file());
}
