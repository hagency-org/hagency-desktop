//! Taking over this computer's hosting from a daemon that should no longer
//! run it.
//!
//! A running owner daemon records which executable file it started from in
//! its home, so Desktop can tell that an app replaced in place (same path, new
//! build) still runs its earlier daemon. Installing the service as this
//! computer's own hosting also stops leftover headless `daemon run`
//! processes of this user that still hold the shared owner resources, which
//! a service restart alone does not reach.
use std::{
    io::Read,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// In the daemon home, next to `daemon.lock`. Not in an owner-client root,
/// whose entries are a closed set.
pub const DAEMON_EXECUTABLE: &str = "daemon-executable.json";
const RECORD_LIMIT: u64 = 4 * 1024;
/// The root registry's own record limit (`owner_roots`).
const ROOT_RECORD_LIMIT: u64 = 8 * 1024;
/// How long leftover daemons get to finish and release the shared locks.
const DRAIN: Duration = Duration::from_secs(5);

/// The identity of an executable file: its device, inode, size and
/// modification time. Replacing the file, or rewriting it in place, changes it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Fingerprint {
    pub dev: u64,
    pub ino: u64,
    pub len: u64,
    pub mtime_sec: i64,
    pub mtime_nsec: i64,
}

impl Fingerprint {
    pub fn of(path: &Path) -> Option<Self> {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::metadata(path).ok()?;
        Some(Self { dev: meta.dev(), ino: meta.ino(), len: meta.len(), mtime_sec: meta.mtime(), mtime_nsec: meta.mtime_nsec() })
    }
}

/// Record the executable of this process in `home`. The daemon calls it once
/// it holds the home's lock, before any later update can replace the file.
pub fn record_daemon_executable(home: &Path) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("this binary's path: {e}"))?;
    let fingerprint = Fingerprint::of(&exe).ok_or("this binary's metadata")?;
    let bytes = serde_json::to_vec(&fingerprint).map_err(|e| e.to_string())?;
    hagency_store::private::replace(&home.join(DAEMON_EXECUTABLE), &bytes).map_err(|e| e.to_string())
}

/// The executable the daemon of `home` recorded, if it recorded one.
pub fn recorded_daemon_executable(home: &Path) -> Option<Fingerprint> {
    let file = std::fs::File::open(home.join(DAEMON_EXECUTABLE)).ok()?;
    let mut bytes = Vec::new();
    file.take(RECORD_LIMIT + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > RECORD_LIMIT {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

/// Whether another process holds an exclusive lock on the existing file at
/// `path`. Never creates the file; a probe that wins releases it at once.
pub fn lock_held(path: &Path) -> bool {
    let Ok(file) = std::fs::File::open(path) else { return false };
    matches!(file.try_lock(), Err(std::fs::TryLockError::WouldBlock))
}

/// Whether a daemon runs in `home` from another executable file than `exe`
/// (resolving any validated sibling `hagency-daemon` installed alongside `exe`):
/// the app at the service's path was replaced while its daemon kept running.
/// A daemon that recorded nothing predates the record and counts as earlier.
pub fn runs_earlier_build(home: &Path, exe: &Path) -> bool {
    let expected = super::daemon_executable_for(exe);
    let Some(current) = Fingerprint::of(&expected) else { return false };
    if recorded_daemon_executable(home).as_ref() == Some(&current) {
        return false;
    }
    lock_held(&home.join(crate::daemon::LOCK))
}

const ISOLATED: &str = "--hagency-isolated-installation-root";
const STANDALONE_DAEMON_PROGRAM: &str = "hagency-daemon";
/// The file names of the programs that run the owner daemon: Desktop's
/// bundle executable, the standalone headless daemon binary, and the
/// command-line build.
const DAEMON_PROGRAMS: [&str; 3] = ["hagency", "hagency-desktop", STANDALONE_DAEMON_PROGRAM];

fn is_single_absolute_program_path(program: &str) -> bool {
    // The program is one absolute path, which may hold spaces
    // (`/Applications/Hagency Desktop.app/…`), never options or shell syntax.
    program.starts_with('/')
        && !program.contains(" -")
        && !program.contains(" /")
        && !program.contains(|c| {
            matches!(
                c,
                '"' | '\'' | ';' | '|' | '&' | '<' | '>' | '$' | '`' | '(' | ')' | '\n'
            )
        })
}

/// If `args` is a headless Hagency owner daemon command line that takeover may
/// stop, returns its trimmed trailing arguments (either `""` or `--home …`).
///
/// Recognizes both `<abs hagency program> daemon run` (for `hagency`,
/// `hagency-desktop`, and `hagency-daemon`) and standalone
/// `<abs>/hagency-daemon run`.
fn stray_daemon_trailing_args(args: &str) -> Option<&str> {
    if args
        .split_whitespace()
        .any(|word| word == ISOLATED || word.starts_with(&format!("{ISOLATED}=")))
    {
        return None;
    }
    for (marker, standalone_only) in [(" daemon run", false), (" run", true)] {
        let Some((program, rest)) = args.split_once(marker) else {
            continue;
        };
        if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
            continue;
        }
        let rest = rest.trim();
        let valid_arguments =
            rest.is_empty() || rest.starts_with("--home ") || rest.starts_with("--home=");
        if !valid_arguments || !is_single_absolute_program_path(program) {
            continue;
        }
        let Some(name) = Path::new(program)
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::to_ascii_lowercase)
        else {
            continue;
        };
        let matched_program = if standalone_only {
            name == STANDALONE_DAEMON_PROGRAM
        } else {
            DAEMON_PROGRAMS.contains(&name.as_str())
        };
        if matched_program {
            return Some(rest);
        }
    }
    None
}

fn parse_ps_line(line: &str) -> Option<(i32, u32, &str)> {
    let line = line.trim_start();
    let (pid, rest) = line.split_once(char::is_whitespace)?;
    let rest = rest.trim_start();
    let (owner, args) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    let pid: i32 = pid.parse().ok()?;
    let owner: u32 = owner.parse().ok()?;
    Some((pid, owner, args.trim_start()))
}

/// Whether one `ps` command line is a headless Hagency owner daemon this
/// takeover may stop: `<absolute hagency program> daemon run` or standalone
/// `<absolute>/hagency-daemon run` with no argument or `--home …`. Not an
/// isolated test installation, never a Desktop window (which has no `daemon
/// run` arguments), and never a shell or agent whose own arguments only
/// mention such a command.
#[cfg(test)]
pub(crate) fn is_stray_daemon(args: &str) -> bool {
    stray_daemon_trailing_args(args).is_some()
}

/// Process IDs of stray daemons in `ps -A -ww -o pid=,uid=,args=` output
/// that belong to `uid`, other than `own`.
#[cfg(test)]
pub(crate) fn stray_daemons(ps: &str, uid: u32, own: u32) -> Vec<i32> {
    ps.lines()
        .filter_map(|line| {
            let (pid, owner, args) = parse_ps_line(line)?;
            (pid > 0 && owner == uid && pid as u32 != own && is_stray_daemon(args)).then_some(pid)
        })
        .collect()
}

/// A custom installation can only stop a positively identified daemon
/// with an explicit matching absolute home. Never infer its working directory.
fn stray_daemons_for_home(ps: &str, uid: u32, own: u32, home: &Path) -> Vec<i32> {
    let Ok(expected) = crate::owner_roots::real_path(home) else {
        return vec![];
    };
    ps.lines()
        .filter_map(|line| {
            let (pid, owner, args) = parse_ps_line(line)?;
            if pid <= 0 || owner != uid || pid as u32 == own {
                return None;
            }
            let trailing = stray_daemon_trailing_args(args)?;
            let path = trailing
                .strip_prefix("--home ")
                .or_else(|| trailing.strip_prefix("--home="))?;
            let actual = crate::owner_roots::real_path(Path::new(path)).ok()?;
            (actual == expected).then_some(pid)
        })
        .collect()
}

/// Stray daemons running without an explicit `--home` argument (legacy system
/// services or direct `hagency-daemon run` invocations). Never matches a
/// daemon with an explicit `--home`.
fn unscoped_stray_daemons(ps: &str, uid: u32, own: u32) -> Vec<i32> {
    ps.lines()
        .filter_map(|line| {
            let (pid, owner, args) = parse_ps_line(line)?;
            if pid <= 0 || owner != uid || pid as u32 == own {
                return None;
            }
            stray_daemon_trailing_args(args)
                .is_some_and(str::is_empty)
                .then_some(pid)
        })
        .collect()
}

const OWNER_LOCK: &str = ".owner-client.lock";

/// The shared owner-resource locks: the resource ledger's `domain.lock`, each
/// owner root's `.owner-client.lock` under `base/owners`, and that of every
/// root registered in place elsewhere (`base/owner-roots/*.json`).
fn shared_locks(base: &Path) -> Vec<PathBuf> {
    let mut locks = vec![base.join("domain.lock")];
    if let Ok(owners) = std::fs::read_dir(base.join("owners")) {
        locks.extend(owners.flatten().map(|owner| owner.path().join(OWNER_LOCK)));
    }
    if let Ok(records) = std::fs::read_dir(base.join(crate::owner_roots::RECORDS)) {
        for record in records.flatten() {
            let path = record.path();
            if path.extension().is_some_and(|ext| ext == "json")
                && let Some(root) = registered_root(&path)
                && !locks.contains(&root.join(OWNER_LOCK))
            {
                locks.push(root.join(OWNER_LOCK));
            }
        }
    }
    locks
}

/// The absolute `root` a root registry record names, from a record of at
/// most [`ROOT_RECORD_LIMIT`].
fn registered_root(record: &Path) -> Option<PathBuf> {
    let file = std::fs::File::open(record).ok()?;
    let mut bytes = Vec::new();
    file.take(ROOT_RECORD_LIMIT + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > ROOT_RECORD_LIMIT {
        return None;
    }
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let root = PathBuf::from(value.get("root")?.as_str()?);
    root.is_absolute().then_some(root)
}

fn shared_locks_held(base: &Path) -> bool {
    shared_locks(base).iter().any(|lock| lock_held(lock))
}

/// Whether installing into `home_dir` takes over this computer's own hosting:
/// the default daemon home, no override and no isolated installation.
pub(crate) fn takes_over(home_dir: &Path, installation: Option<&Path>, override_home: Option<&std::ffi::OsStr>, default_home: Option<&Path>) -> bool {
    installation.is_none()
        && override_home.is_none_or(|home| home.is_empty())
        && default_home.is_some_and(|default| default == home_dir
            || default.canonicalize().ok().zip(home_dir.canonicalize().ok()).is_some_and(|(a, b)| a == b))
}

/// [`takes_over`] for this process's environment.
pub(super) fn applies(home_dir: &Path, installation: Option<&Path>) -> bool {
    let override_home = std::env::var_os("HAGENCY_OWNER_DAEMON_HOME");
    let default_home = super::default_daemon_dir().ok();
    takes_over(home_dir, installation, override_home.as_deref(), default_home.as_deref())
}

/// After the service has stopped: ask leftover headless daemons of this user
/// that still hold the shared owner resources to stop (SIGTERM, which ends a
/// daemon the way a service stop does and keeps its sign-in), and wait up to
/// five seconds for the locks. Only for this computer's own hosting service.
pub(super) fn drain_stray_daemons(home_dir: &Path, installation: Option<&Path>) {
    if installation.is_some() {
        return;
    }
    let unscoped = applies(home_dir, installation);
    let Ok(roots) = crate::owner_roots::OwnerRoots::system() else { return };
    let base = roots.base();
    if !shared_locks_held(base) && !lock_held(&home_dir.join(crate::daemon::LOCK)) {
        return;
    }
    let Ok(out) = std::process::Command::new("ps").args(["-A", "-ww", "-o", "pid=,uid=,args="]).output() else { return };
    let uid = rustix::process::getuid().as_raw();
    let ps = String::from_utf8_lossy(&out.stdout);
    let own = std::process::id();
    let mut strays = stray_daemons_for_home(&ps, uid, own, home_dir);
    if unscoped {
        // Legacy system services and direct `hagency-daemon run` invocations
        // may omit `--home`. Never stop a different explicitly scoped
        // installation, even from the default.
        strays.extend(unscoped_stray_daemons(&ps, uid, own));
    }
    for pid in &strays {
        if let Some(pid) = rustix::process::Pid::from_raw(*pid) {
            let _ = rustix::process::kill_process(pid, rustix::process::Signal::TERM);
        }
    }
    if strays.is_empty() {
        return;
    }
    let deadline = Instant::now() + DRAIN;
    let daemon_lock = home_dir.join(crate::daemon::LOCK);
    while (shared_locks_held(base) || lock_held(&daemon_lock)) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_headless_hagency_daemon_run_is_a_stray_daemon() {
        for args in [
            "/Applications/Hagency Desktop.app/Contents/MacOS/hagency daemon run --home /Users/a/Library/Application Support/Hagency/owner-daemon",
            "/Applications/Hagency Desktop.app/Contents/MacOS/hagency-desktop daemon run --home /Users/a/Library/Application Support/Hagency/owner-daemon",
            "/Applications/Hagency Desktop.app/Contents/MacOS/hagency-daemon daemon run --home /Users/a/Library/Application Support/Hagency/owner-daemon",
            "/Applications/Hagency Desktop.app/Contents/MacOS/hagency-daemon run --home /Users/a/Library/Application Support/Hagency/owner-daemon",
            "/Applications/Hagency Hosting.app/Contents/Helpers/hagency daemon run --home /Users/a/h",
            "/Users/a/.local/bin/hagency daemon run --home /tmp/other",
            "/Users/a/.local/bin/hagency-daemon daemon run --home /tmp/other",
            "/Users/a/.local/bin/hagency-daemon run --home /tmp/other",
            "/Users/a/.local/bin/hagency-daemon run --home=/tmp/other",
            "/usr/local/bin/hagency daemon run",
            "/usr/local/bin/hagency-daemon daemon run",
            "/usr/local/bin/hagency-daemon run",
            "/Applications/Hagency.app/Contents/MacOS/Hagency daemon run --home=/x",
            "/Applications/Hagency.app/Contents/MacOS/Hagency-Daemon run --home=/x",
        ] {
            assert!(is_stray_daemon(args), "{args}");
        }
        for args in [
            // A Desktop window or bare standalone binary without `run`.
            "/Applications/Hagency Desktop.app/Contents/MacOS/hagency-desktop",
            "/Applications/Hagency Desktop.app/Contents/MacOS/hagency-desktop -psn_0_12345",
            "/Applications/Hagency Desktop.app/Contents/MacOS/hagency-daemon",
            // Direct `run` is only valid for standalone `hagency-daemon`.
            "/Applications/Hagency Desktop.app/Contents/MacOS/hagency run --home /tmp/h",
            "/Applications/Hagency Desktop.app/Contents/MacOS/hagency-desktop run --home /tmp/h",
            "/usr/local/bin/hagency run",
            // An isolated test installation, before or after the subcommand.
            "/Applications/Hagency Desktop.app/Contents/MacOS/hagency-desktop --hagency-isolated-installation-root /tmp/i daemon run --home /tmp/h",
            "/x/hagency-daemon --hagency-isolated-installation-root /tmp/i run --home /tmp/h",
            "/x/hagency-daemon run --home /tmp/h --hagency-isolated-installation-root /tmp/i",
            "/x/hagency daemon run --home /tmp/h --hagency-isolated-installation-root /tmp/i",
            "/x/hagency --hagency-isolated-installation-root=/tmp/i daemon run --home /tmp/h",
            "/x/hagency daemon run --home /tmp/h --hagency-isolated-installation-root=/tmp/i",
            // A shell or an agent whose arguments only mention the command.
            "/bin/zsh -c \"/x/hagency daemon run --home /tmp/h\"",
            "/bin/zsh -c /x/hagency daemon run --home /tmp/h",
            "/bin/zsh -c /x/hagency-daemon run --home /tmp/h",
            "claude -p \"hagency daemon run --home /tmp/h\"",
            "/usr/local/bin/claude -p hagency daemon run --home /tmp/h",
            "/usr/bin/python3 /x/hagency daemon run --home /tmp/h",
            "/bin/sh -c cd /tmp; /x/hagency daemon run --home /tmp/h",
            "/x/hagency-helper daemon run --home /tmp/h",
            "x/hagency daemon run --home /tmp/h",
            "x/hagency-daemon run --home /tmp/h",
            // Other Hagency subcommands.
            "/x/hagency enroll --home /tmp/h --server https://s --owner @o:s",
            "/x/hagency daemon status --home /tmp/h",
            "/x/hagency-daemon status --home /tmp/h",
            "/x/hagency install --home /tmp/h",
            // Another program's daemon, and a path that only mentions it.
            "/usr/bin/dockerd daemon run --home /tmp/h",
            "daemon run --home /tmp/hagency",
            "/x/hagency daemon run-once",
            "/x/hagency-daemon run-once",
            "/x/hagency daemon run--home=/x",
            "/x/hagency-daemon run--home=/x",
            "/x/hagency daemon run extra",
            "/x/hagency-daemon run extra",
            "",
        ] {
            assert!(!is_stray_daemon(args), "{args}");
        }
    }

    #[test]
    fn stray_daemons_are_this_users_other_processes() {
        let ps = "\
              1     0 /sbin/launchd
            100   501 /Applications/Hagency Desktop.app/Contents/MacOS/hagency-desktop
            101   501 /Applications/Hagency Desktop.app/Contents/MacOS/hagency-desktop daemon run --home /Users/a/h1
            102   502 /Applications/Hagency Desktop.app/Contents/MacOS/hagency-desktop daemon run --home /Users/b/h
            103   501 /x/hagency --hagency-isolated-installation-root /tmp/i daemon run --home /tmp/h
            104   501 /x/hagency daemon run --home /Users/a/h2
            not-a-pid 501 /x/hagency daemon run
            105
        ";
        assert_eq!(stray_daemons(ps, 501, 104), vec![101]);
        assert_eq!(stray_daemons(ps, 501, 1), vec![101, 104]);
        assert_eq!(stray_daemons(ps, 502, 1), vec![102]);
        assert!(stray_daemons(ps, 0, 1).is_empty());
    }

    #[test]
    fn takeover_custom_home_excludes_other_daemons_desktop_and_isolated_installations() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("custom home");
        std::fs::create_dir(&home).unwrap();
        let alias = temp.path().join("alias");
        std::os::unix::fs::symlink(&home, &alias).unwrap();
        let ps = format!(
            "1 501 /bin/hagency daemon run --home {0}
2 501 /bin/hagency daemon run --home={1}
3 501 /bin/hagency daemon run --home {0}-other
4 501 /bin/hagency daemon run
5 501 /bin/hagency
6 502 /bin/hagency daemon run --home {0}
7 501 /bin/hagency --hagency-isolated-installation-root /test daemon run --home {0}
8 501 /bin/hagency daemon run --home {0}",
            home.display(),
            alias.display()
        );
        assert_eq!(stray_daemons_for_home(&ps, 501, 8, &home), vec![1, 2]);
    }

    #[test]
    fn standalone_hagency_daemon_run_is_matched_for_scoped_and_unscoped_takeover() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("custom home");
        let other = temp.path().join("other home");
        std::fs::create_dir(&home).unwrap();
        std::fs::create_dir(&other).unwrap();
        let alias = temp.path().join("alias");
        std::os::unix::fs::symlink(&home, &alias).unwrap();
        let ps = format!(
            "11 501 /Applications/Hagency Desktop.app/Contents/MacOS/hagency-daemon run --home {0}
12 501 /Applications/Hagency Desktop.app/Contents/MacOS/hagency-daemon run --home={1}
13 501 /Applications/Hagency Desktop.app/Contents/MacOS/hagency-daemon run --home {2}
14 501 /Applications/Hagency Desktop.app/Contents/MacOS/hagency-daemon run
15 501 /Applications/Hagency Desktop.app/Contents/MacOS/hagency-daemon daemon run
16 501 /Applications/Hagency Desktop.app/Contents/MacOS/hagency-daemon daemon run --home {0}
17 501 /Applications/Hagency Desktop.app/Contents/MacOS/hagency-daemon status --home {0}
18 501 /Applications/Hagency Desktop.app/Contents/MacOS/hagency run --home {0}
19 501 /Applications/Hagency Desktop.app/Contents/MacOS/hagency-daemon --hagency-isolated-installation-root /test run --home {0}
20 502 /Applications/Hagency Desktop.app/Contents/MacOS/hagency-daemon run --home {0}
21 501 /Applications/Hagency Desktop.app/Contents/MacOS/hagency-daemon run --home {0}",
            home.display(),
            alias.display(),
            other.display(),
        );
        assert_eq!(stray_daemons_for_home(&ps, 501, 21, &home), vec![11, 12, 16]);
        assert_eq!(unscoped_stray_daemons(&ps, 501, 21), vec![14, 15]);
        assert_eq!(stray_daemons(&ps, 501, 21), vec![11, 12, 13, 14, 15, 16]);
    }

    #[test]
    fn only_this_computers_own_service_takes_over() {
        let temp = tempfile::tempdir().unwrap();
        let default = temp.path().join("owner-daemon");
        std::fs::create_dir(&default).unwrap();
        let other = temp.path().join("other");
        assert!(takes_over(&default, None, None, Some(&default)));
        assert!(takes_over(&default, None, Some(std::ffi::OsStr::new("")), Some(&default)));
        assert!(!takes_over(&other, None, None, Some(&default)));
        assert!(!takes_over(&default, Some(Path::new("/tmp/i")), None, Some(&default)));
        assert!(!takes_over(&default, None, Some(default.as_os_str()), Some(&default)));
        assert!(!takes_over(&default, None, None, None));
    }

    #[test]
    fn a_running_daemon_from_another_file_is_an_earlier_build() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        std::fs::create_dir(&home).unwrap();
        let exe = temp.path().join("app");
        std::fs::write(&exe, b"build 1").unwrap();
        // No daemon runs: nothing to replace, whatever was recorded.
        assert!(!runs_earlier_build(&home, &exe));
        let lock = std::fs::File::create(home.join(crate::daemon::LOCK)).unwrap();
        assert!(!runs_earlier_build(&home, &exe));
        lock.lock().unwrap();
        assert!(lock_held(&home.join(crate::daemon::LOCK)));
        // A running daemon that recorded nothing predates the record.
        assert!(runs_earlier_build(&home, &exe));
        let write = |fingerprint: &Fingerprint| {
            std::fs::write(home.join(DAEMON_EXECUTABLE), serde_json::to_vec(fingerprint).unwrap()).unwrap();
        };
        write(&Fingerprint::of(&exe).unwrap());
        assert!(!runs_earlier_build(&home, &exe));
        // The app was replaced at the same path.
        std::fs::remove_file(&exe).unwrap();
        std::fs::write(&exe, b"build 2, longer").unwrap();
        assert!(runs_earlier_build(&home, &exe));
        write(&Fingerprint::of(&exe).unwrap());
        assert!(!runs_earlier_build(&home, &exe));
        // Unreadable or oversized records count as none.
        std::fs::write(home.join(DAEMON_EXECUTABLE), b"{").unwrap();
        assert!(runs_earlier_build(&home, &exe));
        std::fs::write(home.join(DAEMON_EXECUTABLE), vec![b' '; RECORD_LIMIT as usize + 1]).unwrap();
        assert!(recorded_daemon_executable(&home).is_none());
        drop(lock);
        assert!(!lock_held(&home.join(crate::daemon::LOCK)));
        assert!(!runs_earlier_build(&home, &exe));
        // The probe never creates a lock file.
        assert!(!lock_held(&temp.path().join("missing.lock")));
        assert!(!temp.path().join("missing.lock").exists());
    }

    #[test]
    fn the_daemon_records_its_own_executable() {
        let temp = tempfile::tempdir().unwrap();
        record_daemon_executable(temp.path()).unwrap();
        let exe = std::env::current_exe().unwrap();
        assert_eq!(recorded_daemon_executable(temp.path()), Fingerprint::of(&exe));
        assert!(!runs_earlier_build(temp.path(), &exe));
    }

    #[test]
    fn shared_locks_cover_the_ledger_and_every_owner_root() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path();
        assert!(!shared_locks_held(base));
        std::fs::create_dir_all(base.join("owners/k1")).unwrap();
        std::fs::create_dir_all(base.join("owners/k2")).unwrap();
        std::fs::write(base.join("domain.lock"), b"").unwrap();
        std::fs::write(base.join("owners/k2/.owner-client.lock"), b"").unwrap();
        assert!(!shared_locks_held(base));
        let held = std::fs::File::open(base.join("owners/k2/.owner-client.lock")).unwrap();
        held.lock().unwrap();
        assert!(shared_locks_held(base));
        drop(held);
        // A Desktop root registered in place, outside `owners`.
        let outside = temp.path().join("desktop-data/owner-client");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join(".owner-client.lock"), b"").unwrap();
        std::fs::create_dir_all(base.join("owner-roots")).unwrap();
        let record = serde_json::json!({"version": 1, "origin": "https://s", "owner": "@o:s", "root": outside});
        std::fs::write(base.join("owner-roots/r1.json"), record.to_string()).unwrap();
        std::fs::write(base.join("owner-roots/r2.json"), r#"{"root":"relative/root"}"#).unwrap();
        std::fs::write(base.join("owner-roots/r3.json"), vec![b' '; 9 * 1024]).unwrap();
        assert!(shared_locks(base).contains(&outside.join(".owner-client.lock")));
        assert!(!shared_locks(base).iter().any(|lock| lock.is_relative()));
        assert!(!shared_locks_held(base));
        let registered = std::fs::File::open(outside.join(".owner-client.lock")).unwrap();
        registered.lock().unwrap();
        assert!(shared_locks_held(base));
        drop(registered);
        let ledger = std::fs::File::open(base.join("domain.lock")).unwrap();
        ledger.lock().unwrap();
        assert!(shared_locks_held(base));
        drop(ledger);
        assert!(!shared_locks_held(base));
    }
}
