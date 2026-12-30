//! Lock evidence is read on the blocking worker. Process inspection is only
//! for explaining contention. A process name never authorizes a signal.
use super::{Account, Execution, Locations, Service, execution};
use owner_dashboard::{HandoffHolder, dto::HostingState};
use std::path::{Path, PathBuf};
use ::hagency::{owner_host, service::lock_held};

fn registered(locations: &Locations, account: &Account) -> Option<PathBuf> {
    locations
        .roots
        .lookup(&account.origin, &account.owner)
        .ok()
        .flatten()
}

fn local(locations: &Locations, account: &Account, root: Option<&Path>) -> bool {
    super::super::backend::Service::current_holds_or_drains_local(account)
        || root.is_some_and(owner_host::held_in_this_process)
        || locations.registry_held()
}

#[cfg(any(target_os = "macos", test))]
fn classify(program: &str, args: &str) -> HandoffHolder {
    let name = Path::new(program)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let is_daemon_bin = matches!(name.as_str(), "hagency-daemon" | "hagency-daemon.exe");
    if !is_daemon_bin
        && !matches!(
            name.as_str(),
            "hagency" | "hagency-desktop" | "hagency desktop" | "rinx" | "hagency hosting"
        )
    {
        return HandoffHolder::Unknown;
    }
    let Some(arguments) = args
        .strip_prefix(program)
        .filter(|tail| tail.is_empty() || tail.starts_with(char::is_whitespace))
    else {
        return HandoffHolder::Unknown;
    };
    if arguments.contains("--hagency-isolated-installation-root") {
        return HandoffHolder::Unknown;
    }
    let mut words = arguments.split_whitespace();
    match (words.next(), words.next()) {
        (Some("daemon"), Some("run")) => HandoffHolder::LeftoverDaemon,
        (Some("run"), _) if is_daemon_bin => HandoffHolder::LeftoverDaemon,
        _ if is_daemon_bin => HandoffHolder::Unknown,
        (Some("daemon"), _) => HandoffHolder::Unknown,
        _ => HandoffHolder::OtherWindow,
    }
}

// On macOS, inspect process open vnodes directly via libproc/sysctl instead of
// spawning external `/usr/sbin/lsof` and `/bin/ps` subprocesses. Matches the
// file's vnode `(st_dev, st_ino)`, including aliases, filtered by real UID and
// excluding this process. Ambiguous evidence stays Unknown.
#[cfg(target_os = "macos")]
mod macos_proc {
    use super::classify;
    use owner_dashboard::HandoffHolder;
    use std::{
        mem::{MaybeUninit, size_of},
        os::unix::fs::MetadataExt,
        path::Path,
        sync::atomic::{AtomicU32, Ordering},
    };

    const PROC_RUID_ONLY: u32 = 5;
    const PROC_PIDFDVNODEINFO: libc::c_int = 1;

    #[repr(C)]
    struct ProcFileInfo {
        fi_openflags: u32,
        fi_status: u32,
        fi_offset: libc::off_t,
        fi_type: i32,
        fi_guardflags: u32,
    }

    #[repr(C)]
    struct VnodeFdInfo {
        pfi: ProcFileInfo,
        pvi: libc::vnode_info,
    }

    static LAST_CONFIRMED_PID: AtomicU32 = AtomicU32::new(0);

    fn file_identity(path: &Path) -> Option<(u64, u64)> {
        let meta = std::fs::metadata(path).ok()?;
        Some((meta.dev(), meta.ino()))
    }

    fn real_uid() -> u32 {
        // SAFETY: `getuid` has no preconditions and always succeeds.
        unsafe { libc::getuid() }
    }

    fn ruid_pids(uid: u32, self_pid: u32) -> Vec<u32> {
        // SAFETY: Querying buffer size with NULL buffer is documented by libproc.
        let bytes = unsafe { libc::proc_listpids(PROC_RUID_ONLY, uid, std::ptr::null_mut(), 0) };
        if bytes <= 0 {
            return Vec::new();
        }
        let count = (bytes as usize) / size_of::<libc::c_int>() + 64;
        let mut raw = vec![0 as libc::c_int; count.max(64)];
        let buf_bytes = (raw.len() * size_of::<libc::c_int>()) as libc::c_int;
        // SAFETY: `raw` is a valid writable buffer of `buf_bytes` bytes.
        let got = unsafe {
            libc::proc_listpids(PROC_RUID_ONLY, uid, raw.as_mut_ptr().cast(), buf_bytes)
        };
        if got <= 0 {
            return Vec::new();
        }
        let n = (got as usize) / size_of::<libc::c_int>();
        let mut pids: Vec<u32> = raw[..n.min(raw.len())]
            .iter()
            .filter_map(|&p| (p > 0).then_some(p as u32))
            .filter(|&p| p != self_pid)
            .collect();
        pids.sort_unstable();
        pids.dedup();
        pids
    }

    fn pid_has_ruid(pid: u32, uid: u32) -> bool {
        let mut info = MaybeUninit::<libc::proc_bsdinfo>::zeroed();
        let size = size_of::<libc::proc_bsdinfo>() as libc::c_int;
        // SAFETY: `info` is a valid writable buffer of `size` bytes.
        let ret = unsafe {
            libc::proc_pidinfo(
                pid as libc::c_int,
                libc::PROC_PIDTBSDINFO,
                0,
                info.as_mut_ptr().cast(),
                size,
            )
        };
        if (ret as usize) < size_of::<libc::proc_bsdinfo>() {
            return false;
        }
        // SAFETY: `proc_pidinfo` initialized the full `proc_bsdinfo` struct.
        let info = unsafe { info.assume_init() };
        info.pbi_ruid == uid
    }

    fn list_fds<'a>(
        pid: u32,
        fd_buf: &'a mut Vec<libc::proc_fdinfo>,
    ) -> &'a [libc::proc_fdinfo] {
        if fd_buf.len() < 256 {
            // SAFETY: `proc_fdinfo` is a plain C struct of integers; zeroing is valid.
            let zero = unsafe { MaybeUninit::<libc::proc_fdinfo>::zeroed().assume_init() };
            fd_buf.resize(256, zero);
        }
        let entry_size = size_of::<libc::proc_fdinfo>();
        let cap_bytes = (fd_buf.len() * entry_size) as libc::c_int;
        // SAFETY: `fd_buf` is a valid writable buffer of `cap_bytes` bytes.
        let mut got = unsafe {
            libc::proc_pidinfo(
                pid as libc::c_int,
                libc::PROC_PIDLISTFDS,
                0,
                fd_buf.as_mut_ptr().cast(),
                cap_bytes,
            )
        };
        if got <= 0 {
            return &[];
        }
        if got >= cap_bytes {
            // SAFETY: Querying exact FD list size with NULL buffer is documented by libproc.
            let needed = unsafe {
                libc::proc_pidinfo(
                    pid as libc::c_int,
                    libc::PROC_PIDLISTFDS,
                    0,
                    std::ptr::null_mut(),
                    0,
                )
            };
            if needed > got {
                let target_len = (needed as usize) / entry_size + 64;
                // SAFETY: `proc_fdinfo` is a plain C struct of integers; zeroing is valid.
                let zero = unsafe { MaybeUninit::<libc::proc_fdinfo>::zeroed().assume_init() };
                fd_buf.resize(target_len, zero);
                let new_cap = (fd_buf.len() * entry_size) as libc::c_int;
                // SAFETY: `fd_buf` is a valid writable buffer of `new_cap` bytes.
                got = unsafe {
                    libc::proc_pidinfo(
                        pid as libc::c_int,
                        libc::PROC_PIDLISTFDS,
                        0,
                        fd_buf.as_mut_ptr().cast(),
                        new_cap,
                    )
                };
                if got <= 0 {
                    return &[];
                }
            }
        }
        let count = ((got as usize) / entry_size).min(fd_buf.len());
        &fd_buf[..count]
    }

    /// Returns a bitmask of which `targets` (`(st_dev, st_ino)`) `pid` holds open.
    fn pid_vnode_matches(
        pid: u32,
        targets: &[Option<(u64, u64)>],
        all_bits: u64,
        fd_buf: &mut Vec<libc::proc_fdinfo>,
    ) -> u64 {
        debug_assert!(targets.len() <= 64);
        if all_bits == 0 {
            return 0;
        }
        let fds = list_fds(pid, fd_buf);
        let mut matched = 0u64;
        let vnode_size = size_of::<VnodeFdInfo>() as libc::c_int;
        for fd in fds {
            if fd.proc_fdtype != libc::PROX_FDTYPE_VNODE as u32 {
                continue;
            }
            let mut info = MaybeUninit::<VnodeFdInfo>::zeroed();
            // SAFETY: `info` is a valid writable buffer of `vnode_size` bytes.
            let ret = unsafe {
                libc::proc_pidfdinfo(
                    pid as libc::c_int,
                    fd.proc_fd,
                    PROC_PIDFDVNODEINFO,
                    info.as_mut_ptr().cast(),
                    vnode_size,
                )
            };
            if (ret as usize) < size_of::<VnodeFdInfo>() {
                continue;
            }
            // SAFETY: `proc_pidfdinfo` initialized the full `VnodeFdInfo` struct.
            let info = unsafe { info.assume_init() };
            let dev = info.pvi.vi_stat.vst_dev as u64;
            let ino = info.pvi.vi_stat.vst_ino;
            for (idx, target) in targets.iter().enumerate() {
                if let Some((t_dev, t_ino)) = target
                    && dev == *t_dev
                    && ino == *t_ino
                {
                    matched |= 1u64 << idx;
                }
            }
            if matched == all_bits {
                break;
            }
        }
        matched
    }

    pub(super) fn holders_for_paths(paths: &[&Path]) -> Vec<Vec<u32>> {
        let mut result = vec![Vec::new(); paths.len()];
        if paths.is_empty() {
            return result;
        }
        let targets: Vec<Option<(u64, u64)>> = paths.iter().map(|p| file_identity(p)).collect();
        let mut all_bits = 0u64;
        for (idx, target) in targets.iter().enumerate() {
            if target.is_some() {
                all_bits |= 1u64 << idx;
            }
        }
        if all_bits == 0 {
            return result;
        }
        let uid = real_uid();
        let self_pid = std::process::id();
        let pids = ruid_pids(uid, self_pid);
        let mut fd_buf = Vec::new();
        for pid in pids {
            let matched = pid_vnode_matches(pid, &targets, all_bits, &mut fd_buf);
            if matched == 0 {
                continue;
            }
            for (idx, bucket) in result.iter_mut().enumerate() {
                if matched & (1u64 << idx) != 0 {
                    bucket.push(pid);
                }
            }
        }
        result
    }

    #[cfg(test)]
    pub(super) fn holders(path: &Path) -> Vec<u32> {
        holders_for_paths(&[path]).pop().unwrap_or_default()
    }

    /// Existential check: does any other process with our real UID hold both
    /// `path_a` and `path_b` open? Checks the previously confirmed PID first
    /// (< 1 ms) before falling back to a single-pass `proc_listpids` scan.
    pub(super) fn any_shared_holder(path_a: &Path, path_b: &Path) -> bool {
        let (Some(id_a), Some(id_b)) = (file_identity(path_a), file_identity(path_b)) else {
            return false;
        };
        let uid = real_uid();
        let self_pid = std::process::id();
        let targets = [Some(id_a), Some(id_b)];
        let mut fd_buf = Vec::new();
        let cached = LAST_CONFIRMED_PID.load(Ordering::Relaxed);
        if cached != 0
            && cached != self_pid
            && pid_has_ruid(cached, uid)
            && pid_vnode_matches(cached, &targets, 0b11, &mut fd_buf) == 0b11
        {
            return true;
        }
        for pid in ruid_pids(uid, self_pid) {
            if pid_vnode_matches(pid, &targets, 0b11, &mut fd_buf) == 0b11 {
                LAST_CONFIRMED_PID.store(pid, Ordering::Relaxed);
                return true;
            }
        }
        false
    }

    pub(super) fn parse_procargs2(raw: &[u8]) -> Option<(String, Vec<String>)> {
        if raw.len() < 4 {
            return None;
        }
        let argc = i32::from_ne_bytes(raw[..4].try_into().ok()?);
        if argc <= 0 {
            return None;
        }
        let mut pos = 4;
        let nul = raw[pos..].iter().position(|&b| b == 0)?;
        let exec_path = String::from_utf8_lossy(&raw[pos..pos + nul]).into_owned();
        pos += nul;
        while pos < raw.len() && raw[pos] == 0 {
            pos += 1;
        }
        let mut argv = Vec::with_capacity((argc as usize).min(64));
        for _ in 0..argc {
            if pos >= raw.len() {
                break;
            }
            let end = raw[pos..].iter().position(|&b| b == 0)?;
            argv.push(String::from_utf8_lossy(&raw[pos..pos + end]).into_owned());
            pos += end + 1;
        }
        if argv.is_empty() {
            return None;
        }
        Some((exec_path, argv))
    }

    fn process_command(pid: u32) -> Option<(String, String)> {
        let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid as libc::c_int];
        let mut size: libc::size_t = 0;
        // SAFETY: Querying required buffer size with NULL output pointer.
        if unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                mib.len() as libc::c_uint,
                std::ptr::null_mut(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        } != 0
            || size < 4
        {
            return None;
        }
        let mut buf = vec![0u8; size];
        // SAFETY: `buf` is a valid writable buffer of `size` bytes.
        let mut rc = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                mib.len() as libc::c_uint,
                buf.as_mut_ptr().cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc != 0 {
            // Buffer may have grown between size probe and read; retry once.
            size = buf.len().saturating_mul(2).min(4 * 1024 * 1024);
            buf.resize(size, 0);
            // SAFETY: `buf` is a valid writable buffer of `size` bytes.
            rc = unsafe {
                libc::sysctl(
                    mib.as_mut_ptr(),
                    mib.len() as libc::c_uint,
                    buf.as_mut_ptr().cast(),
                    &mut size,
                    std::ptr::null_mut(),
                    0,
                )
            };
            if rc != 0 {
                return None;
            }
        }
        buf.truncate(size);
        let (exec_path, argv) = parse_procargs2(&buf)?;
        let mut args = exec_path.clone();
        for arg in &argv[1..] {
            args.push(' ');
            args.push_str(arg);
        }
        Some((exec_path, args))
    }

    pub(super) fn external_from_pids(pids: &[u32], current_daemon: &[u32]) -> HandoffHolder {
        let [pid] = pids else {
            return HandoffHolder::Unknown;
        };
        // A healthy daemon can own one of the two locks while a different
        // process holds the other. Do not offer to take over the current service.
        if current_daemon.contains(pid) {
            return HandoffHolder::Unknown;
        }
        match process_command(*pid) {
            Some((program, args)) => classify(&program, &args),
            None => HandoffHolder::Unknown,
        }
    }
}

#[cfg(test)]
pub(in crate::hagency) fn holder(
    locations: &Locations,
    account: &Account,
    service: Service,
) -> HandoffHolder {
    holder_with_external(locations, account, service, true)
}

pub(in crate::hagency) fn holder_with_external(
    locations: &Locations,
    account: &Account,
    service: Service,
    inspect_external: bool,
) -> HandoffHolder {
    let root = registered(locations, account);
    if local(locations, account, root.as_deref()) {
        return HandoffHolder::ThisWindow;
    }
    #[cfg(target_os = "macos")]
    if inspect_external {
        let held_locks: Vec<PathBuf> = root
            .map(|p| p.join(".owner-client.lock"))
            .into_iter()
            .chain([locations.roots.base().join("domain.lock")])
            .filter(|path| lock_held(path))
            .collect();
        if !held_locks.is_empty() {
            let daemon_lock = (service == Service::ThisApp)
                .then(|| locations.daemon_home().join(::hagency::daemon::LOCK));
            let mut scan_paths: Vec<&Path> = held_locks.iter().map(PathBuf::as_path).collect();
            if let Some(ref daemon_path) = daemon_lock {
                scan_paths.push(daemon_path.as_path());
            }
            let pid_lists = macos_proc::holders_for_paths(&scan_paths);
            let current_daemon: &[u32] = if daemon_lock.is_some() {
                pid_lists.last().map(Vec::as_slice).unwrap_or(&[])
            } else {
                &[]
            };
            for pids in &pid_lists[..held_locks.len()] {
                let result = macos_proc::external_from_pids(pids, current_daemon);
                if result != HandoffHolder::Unknown {
                    return result;
                }
            }
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = inspect_external;
    if service == Service::OtherProgram {
        HandoffHolder::LeftoverDaemon
    } else {
        HandoffHolder::Unknown
    }
}

pub(super) fn confirmed(
    locations: &Locations,
    account: &Account,
    home: &Path,
    owner: Option<&str>,
    status: HostingState,
) -> bool {
    if owner != Some(account.owner.as_str())
        || !matches!(
            status,
            HostingState::Running | HostingState::Paused | HostingState::Stopped
        )
        || !matches!(
            execution(locations, &account.origin, &account.owner),
            Ok(Execution::Daemon { home: assigned }) if assigned == home
        )
    {
        return false;
    }
    let Some(root) = registered(locations, account) else {
        return false;
    };
    if local(locations, account, Some(&root)) {
        return false;
    }
    if status == HostingState::Stopped {
        return true;
    }
    let lock = root.join(".owner-client.lock");
    if !lock_held(&lock) {
        return false;
    }
    #[cfg(target_os = "macos")]
    {
        // The multi-account host owns the installation lock and opens
        // the individual owner's root in the same daemon process.
        let daemon = locations.daemon_home().join(::hagency::daemon::LOCK);
        if !lock_held(&daemon) {
            return false;
        }
        return macos_proc::any_shared_holder(&daemon, &lock);
    }
    #[cfg(not(target_os = "macos"))]
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn classify_only_the_actual_hagency_program() {
        let exe = "/Applications/Hagency Desktop.app/Contents/MacOS/hagency";
        assert_eq!(classify(exe, exe), HandoffHolder::OtherWindow);
        assert_eq!(
            classify(exe, &format!("{exe} daemon run --home /custom")),
            HandoffHolder::LeftoverDaemon
        );
        assert_eq!(
            classify("/bin/sh", &format!("/bin/sh {exe} daemon run")),
            HandoffHolder::Unknown
        );
        assert_eq!(
            classify(exe, &format!("{exe} daemon install")),
            HandoffHolder::Unknown
        );
        let daemon_exe = "/Applications/Hagency Desktop.app/Contents/MacOS/hagency-daemon";
        assert_eq!(
            classify(daemon_exe, &format!("{daemon_exe} daemon run --home /custom")),
            HandoffHolder::LeftoverDaemon
        );
        assert_eq!(
            classify(daemon_exe, &format!("{daemon_exe} run --home /custom")),
            HandoffHolder::LeftoverDaemon
        );
        assert_eq!(
            classify(daemon_exe, daemon_exe),
            HandoffHolder::Unknown
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_proc_syscalls_find_vnode_holders_across_aliases_and_parse_procargs2() {
        use std::io::{BufRead, BufReader};
        use std::process::{Command, Stdio};

        // Verify KERN_PROCARGS2 binary layout parser.
        let mut raw = Vec::new();
        raw.extend_from_slice(&3i32.to_ne_bytes());
        raw.extend_from_slice(b"/Applications/Hagency Desktop.app/Contents/MacOS/hagency\0\0\0");
        raw.extend_from_slice(b"/Applications/Hagency Desktop.app/Contents/MacOS/hagency\0");
        raw.extend_from_slice(b"daemon\0run\0");
        let (exec, argv) = macos_proc::parse_procargs2(&raw).unwrap();
        assert_eq!(exec, "/Applications/Hagency Desktop.app/Contents/MacOS/hagency");
        assert_eq!(argv, vec![exec.clone(), "daemon".into(), "run".into()]);

        // Verify vnode holder inspection without spawning lsof.
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("lock");
        let link = dir.path().join("alias");
        std::fs::write(&real, b"").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();

        let mut child = Command::new("python3")
            .args([
                "-c",
                "import sys; f = open(sys.argv[1], 'r+'); print('ready', flush=True); sys.stdin.read()",
            ])
            .arg(&real)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut ready = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut ready)
            .unwrap();
        assert_eq!(ready.trim(), "ready");

        let pid = child.id();
        assert!(macos_proc::holders(&real).contains(&pid));
        assert!(macos_proc::holders(&link).contains(&pid));
        assert!(macos_proc::any_shared_holder(&real, &link));
        assert!(!macos_proc::holders(&real).contains(&std::process::id()));

        drop(child.stdin.take());
        assert!(child.wait().unwrap().success());
        assert!(!macos_proc::holders(&real).contains(&pid));
        assert!(!macos_proc::any_shared_holder(&real, &link));
    }
}
