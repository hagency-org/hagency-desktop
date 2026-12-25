//! OpenHarmony picker bridge for an ArkTS ability.
//!
//! Supply the app's private temp directory at startup. Poll [take_picker] from
//! the ability and return the selected read-only descriptor via [finish_picker].
//! No URI or path from the picker is opened by this backend.

use crate::{DialogCallback, DialogOptions, Error, MediaKind, PickedFile, Result};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::{
        fd::{AsRawFd, FromRawFd, RawFd},
        unix::fs::{DirBuilderExt, FileExt, OpenOptionsExt},
    },
    path::{Component, Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc, Mutex,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const PICKER_TIMEOUT: Duration = Duration::from_secs(5 * 60);
static NEXT_ID: AtomicU64 = AtomicU64::new(1);
static TEMP_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);
static PENDING: Mutex<Option<Pending>> = Mutex::new(None);

/// Set this to the ability's trusted, application-private temporary directory.
pub fn set_temp_dir(dir: PathBuf) {
    *TEMP_DIR.lock().unwrap() = Some(dir);
}

pub(crate) fn app_temp_dir() -> Result<PathBuf> {
    TEMP_DIR
        .lock()
        .unwrap()
        .clone()
        .filter(|path| {
            path.is_absolute()
                && path.parent().is_some()
                && !path.components().any(|part| part == Component::ParentDir)
        })
        .ok_or_else(|| io::Error::other("missing private picker directory").into())
}

/// A request for the ability's native document or media picker.
pub struct PickerRequest {
    /// Opaque, process-local request identifier.
    pub id: String,
    /// One of "file", "image", "video" and "image_or_video".
    pub kind: &'static str,
}

struct Pending {
    id: String,
    kind: Option<&'static str>,
    deadline: Instant,
    reply: mpsc::Sender<Result<Option<Selection>>>,
}

struct Selection {
    source: File,
    name: String,
    mime: String,
}

pub(crate) fn pick_file(_: DialogOptions, done: DialogCallback) -> Result<()> {
    launch("file", done, PICKER_TIMEOUT)
}

pub(crate) fn pick_media(_: DialogOptions, kind: MediaKind, done: DialogCallback) -> Result<()> {
    let kind = match kind {
        MediaKind::Image => "image",
        MediaKind::Video => "video",
        MediaKind::ImageOrVideo => "image_or_video",
    };
    launch(kind, done, PICKER_TIMEOUT)
}

fn launch(kind: &'static str, done: DialogCallback, timeout: Duration) -> Result<()> {
    let root = app_temp_dir()?;
    let mut slot = PENDING.lock().unwrap();
    if slot.as_ref().is_some_and(|p| p.deadline > Instant::now()) {
        return Err(Error::AlreadyOpen);
    }
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed).to_string();
    let deadline = Instant::now() + timeout;
    let (reply, responses) = mpsc::channel::<Result<Option<Selection>>>();
    let worker_id = id.clone();
    // The initiating thread starts the worker so the callback keeps the app's
    // execution context. A failed spawn never publishes a request.
    std::thread::Builder::new()
        .name("ohos-picker".into())
        .spawn(move || {
            let response = responses
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .or_else(|_| {
                    // Remove only our own slot, dropping its sole sender. If finish_picker
                    // already claimed it before the deadline, honor that in-flight reply.
                    PENDING.lock().unwrap().take_if(|p| p.id == worker_id);
                    responses.recv()
                });
            let result = match response {
                Ok(Ok(Some(selection))) => selection.stage(&root).map(Some),
                Ok(Ok(None)) => Ok(None),
                Ok(Err(error)) => Err(error),
                Err(_) => Err(io::Error::new(io::ErrorKind::TimedOut, "picker timed out").into()),
            };
            done(result);
        })?;
    *slot = Some(Pending {
        id,
        kind: Some(kind),
        deadline,
        reply,
    });
    Ok(())
}

/// Dequeue the current request exactly once. It remains active until the
/// ability replies or the worker times out, including while the app is paused.
pub fn take_picker() -> Option<PickerRequest> {
    let mut slot = PENDING.lock().unwrap();
    let pending = slot.as_mut().filter(|p| p.deadline > Instant::now())?;
    let kind = pending.kind.take()?;
    Some(PickerRequest {
        id: pending.id.clone(),
        kind,
    })
}

/// Complete the presented request. Status 0 selects a file, 1 cancels, and
/// other statuses signal failure. The caller always retains its original fd.
/// Returns whether the reply was accepted, independently of later I/O errors.
pub fn finish_picker(id: &str, status: i32, fd: RawFd, name: String, mime: String) -> bool {
    let pending = PENDING
        .lock()
        .unwrap()
        .take_if(|p| p.id == id && p.kind.is_none() && p.deadline > Instant::now());
    let Some(pending) = pending else { return false };
    let response = match status {
        0 => duplicate(fd).map(|source| Some(Selection { source, name, mime })),
        1 => Ok(None),
        _ => Err(Error::Unknown),
    };
    pending.reply.send(response).is_ok()
}

fn duplicate(fd: RawFd) -> Result<File> {
    // SAFETY: An invalid integer is rejected by fcntl. Only a newly allocated
    // descriptor is converted to File; the original is never owned by Rust.
    let owned = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0) };
    if owned < 0 {
        return Err(io::Error::last_os_error().into());
    }
    // SAFETY: F_DUPFD_CLOEXEC returned a unique descriptor.
    Ok(unsafe { File::from_raw_fd(owned) })
}

impl Selection {
    fn stage(self, root: &Path) -> Result<PickedFile> {
        // SAFETY: F_GETFL only queries flags on our live descriptor.
        let flags = unsafe { libc::fcntl(self.source.as_raw_fd(), libc::F_GETFL) };
        if flags < 0
            || flags & libc::O_ACCMODE != libc::O_RDONLY
            || !self.source.metadata()?.is_file()
        {
            return Err(
                io::Error::new(io::ErrorKind::InvalidInput, "expected a read-only file").into(),
            );
        }
        let mime = self
            .mime
            .trim()
            .parse::<mime_guess::Mime>()
            .ok()
            .filter(|m| m.type_() != "*" && m.subtype() != "*");
        let name = safe_name(&self.name, mime.as_ref());
        let (mut picked, mut output) = create_private_file(root, &name)?;
        // Explicit bounded I/O: OHOS app seccomp rejects copy_file_range.
        // Positioned reads also leave the ability's shared file offset alone.
        let mut buf = [0u8; 64 * 1024];
        let mut size = 0;
        loop {
            match self.source.read_at(&mut buf, size) {
                Ok(0) => break,
                Ok(n) => {
                    output.write_all(&buf[..n])?;
                    size += n as u64;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e.into()),
            }
        }
        output.flush()?;
        picked.size = Some(size);
        picked.display_name = Some(name);
        picked.mime_type = mime.map(|m| m.to_string());
        Ok(picked)
    }
}

fn safe_name(raw: &str, mime: Option<&mime_guess::Mime>) -> String {
    // Never pass a provider path, a dot component or a control character to join.
    let leaf = raw.rsplit(['/', '\\']).next().unwrap_or_default().trim();
    if !matches!(leaf, "" | "." | "..")
        && leaf.len() <= 255
        && !leaf.chars().any(char::is_control)
    {
        return leaf.to_owned();
    }
    if let Some(ext) = Path::new(leaf)
        .extension()
        .and_then(|ext| ext.to_str())
        .filter(|ext| {
            !ext.is_empty() && ext.len() <= 16 && ext.bytes().all(|b| b.is_ascii_alphanumeric())
        })
    {
        return format!("attachment.{ext}");
    }
    match mime
        .and_then(mime_guess::get_mime_extensions)
        .and_then(|exts| exts.first())
    {
        Some(ext) => format!("attachment.{ext}"),
        None => "attachment".into(),
    }
}

fn create_private_file(root: &Path, name: &str) -> Result<(PickedFile, File)> {
    fs::create_dir_all(root)?;
    if !root.symlink_metadata()?.is_dir() {
        return Err(Error::InvalidFileName);
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let serial = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let dir = root.join(format!(
        "robius-file-picker-{}-{now}-{serial}",
        std::process::id()
    ));
    fs::DirBuilder::new().mode(0o700).create(&dir)?;
    let path = dir.join(name);
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
    {
        // Acquire the cleanup guard before the first read or write.
        Ok(file) => Ok((PickedFile::from_owned_temp_path(path), file)),
        Err(error) => {
            let _ = fs::remove_dir(dir);
            Err(error.into())
        }
    }
}

#[cfg(test)]
#[path = "ohos/tests.rs"]
mod tests;
