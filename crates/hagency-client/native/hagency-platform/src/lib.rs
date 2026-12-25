//! Host-only process scope primitives. Not runner authorization or a sandbox.
use std::{collections::BTreeMap, ffi::OsString, io, path::PathBuf, time::Duration};

pub mod legacy_writer;
#[cfg(target_os = "macos")]
#[allow(unsafe_code)] // Narrow PDFKit ownership/selector boundary, used by the disposable parser.
pub mod pdf_text;
#[allow(unsafe_code)] // Narrow getpwuid_r boundary; never inherits HOME for ownership.
mod owner_home;
pub mod private_state;
mod codex_inspection;
pub use codex_inspection::{codex_inspection_directory, CodexInspectionDirectory};
#[cfg(windows)]
pub use owner_home::current_user_profile_dir;
pub use owner_home::{owner_home, codex_process_home};

mod child_identity;
pub use child_identity::{ChildIdentity, OwnedChildIdentity, SignalOutcome};
#[allow(unsafe_code)]
mod directory_identity;
pub use directory_identity::{
    DirectoryIdentity, directory_identity, registry_directory_identity, same_directory,
};
#[allow(unsafe_code)]
mod file_identity;
pub use file_identity::{same_file, file_identity, FileIdentity};
mod supervisor;
#[cfg(unix)]
pub use supervisor::run_guardian;

/// File name of the standalone minimal guardian binary located alongside the
/// main executable when packaged separately.
pub const GUARDIAN_BINARY_NAME: &str = if cfg!(windows) {
    "hagency-guardian.exe"
} else {
    "hagency-guardian"
};

/// The executable that implements this program's private helper roles (the
/// `guardian` of every provider process, the document reader): prefers a
/// validated sibling `hagency-guardian` binary when installed alongside the
/// main executable (on macOS, where `hagency-guardian` also implements the
/// PDFKit document worker), falling back to this program itself.
///
/// A developer's run under the Makepad JIT runner is the one exception. There
/// the running executable is the runner, and a helper started through it is
/// another JIT instance: it cannot start in the guardian's sealed environment
/// (no HOME, an empty PATH, a 15 s limit; measured 2026-11-13: 39 s and a
/// failed start). A build with `development-native-helper` therefore takes
/// the helper from HAGENCY_NATIVE_HELPER, a native build of this same program.
/// Without that feature the variable is never read, so no distributed build
/// can be pointed at another helper.
pub fn helper_executable() -> std::io::Result<std::path::PathBuf> {
    #[cfg(feature = "development-native-helper")]
    if let Some(named) = std::env::var_os("HAGENCY_NATIVE_HELPER") {
        return named_helper(named.into());
    }
    #[cfg(target_os = "macos")]
    {
        guardian_executable()
    }
    #[cfg(not(target_os = "macos"))]
    {
        std::env::current_exe()
    }
}

/// The executable that implements the `guardian` supervisor entry point.
///
/// Priority order:
/// 1. `HAGENCY_NATIVE_HELPER` when built with `development-native-helper`.
/// 2. On Unix, a validated sibling `hagency-guardian` binary in the same
///    directory as `current_exe()` (checked via `file_identity`, non-symlink
///    regular file, trusted owner and non-group/world-writable permissions).
/// 3. Fallback to `std::env::current_exe()`.
pub fn guardian_executable() -> std::io::Result<std::path::PathBuf> {
    #[cfg(feature = "development-native-helper")]
    if let Some(named) = std::env::var_os("HAGENCY_NATIVE_HELPER") {
        return named_helper(named.into());
    }
    let current = std::env::current_exe()?;
    #[cfg(unix)]
    if let Some(sibling) = trusted_sibling_executable(&current, GUARDIAN_BINARY_NAME) {
        return Ok(sibling);
    }
    Ok(current)
}

/// Validates a sibling executable next to `host` without following symlinks.
/// Rejects symlinks, non-regular files, untrusted owners, or group/world-writable
/// permissions, and confirms the resolved path matches the opened `FileIdentity`.
fn trusted_sibling_executable(host: &std::path::Path, binary_name: &str) -> Option<PathBuf> {
    use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt};
    if !host.is_absolute()
        || binary_name.is_empty()
        || binary_name.contains(['/', '\\'])
    {
        return None;
    }
    let parent = host.parent()?;
    let candidate = parent.join(binary_name);
    let dir = cap_std::fs::Dir::open_ambient_dir(parent, cap_std::ambient_authority()).ok()?;
    let mut options = cap_std::fs::OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    let file = dir.open_with(binary_name, &options).ok()?.into_std();
    let candidate_identity = file_identity(&file).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let meta = file.metadata().ok()?;
        let mode = meta.permissions().mode();
        if !meta.is_file() || mode & 0o111 == 0 || mode & 0o022 != 0 {
            return None;
        }
        let host_uid = std::fs::metadata(host).ok()?.uid();
        let effective_uid = rustix::process::geteuid().as_raw();
        if meta.uid() != host_uid && meta.uid() != effective_uid {
            return None;
        }
        let link_meta = std::fs::symlink_metadata(&candidate).ok()?;
        if link_meta.file_type().is_symlink() {
            return None;
        }
    }
    #[cfg(windows)]
    {
        let link_meta = std::fs::symlink_metadata(&candidate).ok()?;
        if !link_meta.is_file() || link_meta.file_type().is_symlink() {
            return None;
        }
    }
    let reopened = std::fs::File::open(&candidate).ok()?;
    if file_identity(&reopened).ok()? != candidate_identity {
        return None;
    }
    Some(candidate)
}

/// A named helper is used as given or refused: never searched for on PATH,
/// never resolved against the working folder.
#[cfg(any(feature = "development-native-helper", test))]
fn named_helper(path: std::path::PathBuf) -> std::io::Result<std::path::PathBuf> {
    if !path.is_absolute() || !path.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "HAGENCY_NATIVE_HELPER is not an absolute path to a file",
        ));
    }
    Ok(path)
}

#[cfg(test)]
mod helper_tests {
    use super::{GUARDIAN_BINARY_NAME, named_helper, trusted_sibling_executable};

    #[test]
    fn a_named_helper_is_an_absolute_path_to_an_existing_file() {
        let own = std::env::current_exe().unwrap();
        assert_eq!(named_helper(own.clone()).unwrap(), own);
        // A bare name would be looked up on PATH by the spawn; a folder or a
        // missing file would fail every Agent run with an unrelated error.
        for refused in ["rinx", "./rinx", "/", "/nonexistent/hagency/rinx"] {
            let error = named_helper(refused.into()).unwrap_err();
            assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput, "{refused}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn sibling_guardian_discovery_verifies_file_identity_permissions_and_rejects_symlinks() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = tempfile::tempdir().unwrap();
        let host = dir.path().join("hagency");
        std::fs::write(&host, b"#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&host, std::fs::Permissions::from_mode(0o755)).unwrap();

        // Missing sibling returns None (caller falls back to current_exe).
        assert_eq!(trusted_sibling_executable(&host, GUARDIAN_BINARY_NAME), None);

        // Valid executable sibling owned by same user with non-writable group/other bits.
        let sibling = dir.path().join(GUARDIAN_BINARY_NAME);
        std::fs::write(&sibling, b"#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&sibling, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            trusted_sibling_executable(&host, GUARDIAN_BINARY_NAME),
            Some(sibling.clone())
        );

        // Non-executable sibling is rejected.
        std::fs::set_permissions(&sibling, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(trusted_sibling_executable(&host, GUARDIAN_BINARY_NAME), None);

        // Group/world-writable sibling is rejected.
        std::fs::set_permissions(&sibling, std::fs::Permissions::from_mode(0o775)).unwrap();
        assert_eq!(trusted_sibling_executable(&host, GUARDIAN_BINARY_NAME), None);

        // Symlink in place of sibling is rejected.
        std::fs::remove_file(&sibling).unwrap();
        symlink(&host, &sibling).unwrap();
        assert_eq!(trusted_sibling_executable(&host, GUARDIAN_BINARY_NAME), None);
    }
}
pub use supervisor::{
    LiveRow, StopCause, StopDetail, StopRefusal, SupervisedProcess, SupervisedReport,
};
mod stdio;
pub use stdio::StdioPipes;
#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
mod cgroup;
#[cfg(any(target_os = "linux", test))]
mod cgroup_checks;
#[cfg(target_os = "linux")]
pub use cgroup::CgroupRecovery;
#[cfg(windows)]
pub use windows::stdio::Pipe as WindowsPipe;

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod unix;
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[allow(unsafe_code)]
mod unix_spawn;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use unix::Process;
#[cfg(windows)]
#[allow(unsafe_code)]
mod windows;
#[cfg(windows)]
use windows::Process;
#[cfg(any(test, not(any(target_os = "linux", target_os = "macos", windows))))]
mod unsupported_process {
    use crate::{Launch, StopReport};
    use std::{io, time::Duration};

    pub(crate) struct Process(pub(crate) ());

    fn unsupported() -> io::Error {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "owned process custody is unsupported on this platform",
        )
    }

    impl Process {
        pub(crate) fn spawn(_launch: &Launch) -> io::Result<Self> {
            Err(unsupported())
        }
        pub(crate) fn id(&self) -> u32 {
            0
        }
        pub(crate) fn is_leader_running(&self) -> io::Result<bool> {
            Err(unsupported())
        }
        pub(crate) fn stop(&mut self, _timeout: Duration) -> io::Result<StopReport> {
            Err(unsupported())
        }
    }
}
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
use unsupported_process::Process;

/// Explicit host configuration; no serde constructor and no environment inheritance.
pub struct Launch {
    pub executable: PathBuf,
    pub arguments: Vec<OsString>,
    pub directory: PathBuf,
    pub environment: BTreeMap<OsString, OsString>,
    pub require_crash_containment: bool,
}
impl Launch {
    /// Checks bounded host configuration, not physical directory or sandbox custody.
    pub fn validate(&self) -> io::Result<()> {
        if !self.executable.is_absolute()
            || !self.directory.is_absolute()
            || !self.directory.is_dir()
            || self.arguments.len() > 256
            || self.environment.len() > 256
        {
            return Err(invalid());
        }
        let values = [self.executable.as_os_str(), self.directory.as_os_str()]
            .into_iter()
            .chain(self.arguments.iter().map(|v| v.as_os_str()))
            .chain(
                self.environment
                    .iter()
                    .flat_map(|(k, v)| [k.as_os_str(), v.as_os_str()]),
            );
        let mut length = 0usize;
        for value in values {
            let bytes = value.as_encoded_bytes();
            length = length.checked_add(bytes.len() + 1).ok_or_else(invalid)?;
            if bytes.contains(&0) || length > 64 * 1024 {
                return Err(invalid());
            }
        }
        for key in self.environment.keys() {
            let bytes = key.as_encoded_bytes();
            if bytes.is_empty()
                || !bytes
                    .iter()
                    .all(|v| v.is_ascii_alphanumeric() || *v == b'_')
            {
                return Err(invalid());
            }
        }
        Ok(())
    }
}
fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "invalid native launch configuration",
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StopReport {
    pub leader_exited: bool,
    /// Every requested cancellation signal was accepted (or had no live target).
    /// False retains a signal failure even if the leader was subsequently reaped.
    pub signals_accepted: bool,
    /// POSIX group-only cancellation always leaves this false. Detached children
    /// and owner-crash cleanup require the later guardian/identity adapter.
    pub whole_tree_stopped: bool,
}
pub struct OwnedProcess {
    inner: Process,
}
impl OwnedProcess {
    pub fn spawn(launch: &Launch) -> io::Result<Self> {
        launch.validate()?;
        Ok(Self {
            inner: Process::spawn(launch)?,
        })
    }
    #[cfg(target_os = "linux")]
    pub(crate) fn spawn_piped(launch: &Launch, pipes: stdio::ChildPipes) -> io::Result<Self> {
        launch.validate()?;
        Ok(Self {
            inner: Process::spawn_piped(launch, pipes)?,
        })
    }
    #[cfg(windows)]
    pub(crate) fn spawn_piped(
        launch: &Launch,
        pipes: windows::stdio::ChildPipes,
    ) -> io::Result<Self> {
        launch.validate()?;
        Ok(Self {
            inner: Process::spawn_piped(launch, pipes)?,
        })
    }
    /// Informational only: ownership is the private child/job handle, never this PID.
    pub fn id(&self) -> u32 {
        self.inner.id()
    }
    /// Observe without reaping: the retained leader still anchors final signals.
    pub fn is_leader_running(&self) -> io::Result<bool> {
        self.inner.is_leader_running()
    }
    pub fn stop(&mut self, timeout: Duration) -> io::Result<StopReport> {
        if timeout.is_zero() || timeout > Duration::from_secs(5) {
            return Err(invalid());
        }
        self.inner.stop(timeout)
    }
}
impl Drop for OwnedProcess {
    fn drop(&mut self) {
        let _ = self.inner.stop(Duration::from_secs(2));
    }
}

#[cfg(test)]
mod mobile_custody_tests {
    use super::*;

    fn sample_launch(dir: &std::path::Path) -> Launch {
        Launch {
            executable: std::env::current_exe().unwrap(),
            arguments: Vec::new(),
            directory: dir.to_path_buf(),
            environment: BTreeMap::new(),
            require_crash_containment: false,
        }
    }

    #[test]
    fn mobile_custody_unsupported_primitives_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        let launch = sample_launch(dir.path());
        assert_eq!(
            unsupported_process::Process::spawn(&launch)
                .err()
                .map(|e| e.kind()),
            Some(io::ErrorKind::Unsupported)
        );
        let mut proc_stub = unsupported_process::Process(());
        assert_eq!(proc_stub.id(), 0);
        assert_eq!(
            proc_stub.is_leader_running().unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        assert_eq!(
            proc_stub.stop(Duration::from_secs(1)).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );

        let guardian = std::env::current_exe().unwrap();
        assert_eq!(
            supervisor::unsupported::run_guardian().unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        assert_eq!(
            supervisor::unsupported::Supervisor::spawn(&guardian, &launch)
                .err()
                .map(|e| e.kind()),
            Some(io::ErrorKind::Unsupported)
        );
        assert_eq!(
            supervisor::unsupported::Supervisor::spawn_piped(&guardian, &launch)
                .err()
                .map(|e| e.kind()),
            Some(io::ErrorKind::Unsupported)
        );
        let mut sup_stub = supervisor::unsupported::Supervisor(());
        assert_eq!(sup_stub.id(), 0);
        assert_eq!(
            sup_stub
                .observe_leader(Duration::from_secs(1))
                .unwrap_err()
                .kind(),
            io::ErrorKind::Unsupported
        );
        assert_eq!(
            sup_stub.wait(Duration::from_secs(1)).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        assert_eq!(
            sup_stub.stop(Duration::from_secs(1)).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        assert!(sup_stub.guardian_stderr_tail().is_empty());

        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("--version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        assert_eq!(
            child_identity::unsupported::Handle::capture(&child)
                .err()
                .map(|e| e.kind()),
            Some(io::ErrorKind::Unsupported)
        );
        let _ = child.wait();
        let id_stub = child_identity::unsupported::Handle;
        assert_eq!(
            id_stub.is_current().unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        assert_eq!(
            id_stub.terminate().unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
    }
}
