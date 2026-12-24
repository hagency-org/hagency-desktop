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
    if !matches!(
        name.as_str(),
        "hagency" | "hagency-desktop" | "hagency desktop" | "rinx" | "hagency hosting"
    ) {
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
        (Some("daemon"), _) => HandoffHolder::Unknown,
        _ => HandoffHolder::OtherWindow,
    }
}

// On macOS lsof matches the file's vnode, including aliases. Filter by
// real UID and exclude this process. Ambiguous evidence stays Unknown.
#[cfg(target_os = "macos")]
fn holders(path: &Path) -> Vec<u32> {
    use std::process::Command;
    static UID: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    let Some(uid) = UID.get_or_init(|| {
        let out = Command::new("/usr/bin/id").arg("-u").output().ok()?;
        Some(
            String::from_utf8(out.stdout)
                .ok()?
                .trim()
                .parse::<u32>()
                .ok()?
                .to_string(),
        )
    }) else {
        return vec![];
    };
    let Ok(out) = Command::new("/usr/sbin/lsof")
        .args(["-nP", "-t", "-a", "-u", uid, "--"])
        .arg(path)
        .output()
    else {
        return vec![];
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|s| s.parse::<u32>().ok())
        .filter(|p| *p != std::process::id())
        .collect()
}

#[cfg(target_os = "macos")]
fn external(path: &Path, current_daemon: &[u32]) -> HandoffHolder {
    let pids = holders(path);
    let [pid] = pids.as_slice() else {
        return HandoffHolder::Unknown;
    };
    // A healthy daemon can own one of the two locks while a different
    // process holds the other. Do not offer to take over the current service.
    if current_daemon.contains(pid) {
        return HandoffHolder::Unknown;
    }
    let field = |key: &str| {
        std::process::Command::new("/bin/ps")
            .args(["-ww", "-p", &pid.to_string(), "-o", key])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
    };
    match (field("comm="), field("args=")) {
        (Some(program), Some(args)) => classify(&program, &args),
        _ => HandoffHolder::Unknown,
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
        let current_daemon = if service == Service::ThisApp {
            holders(&locations.daemon_home().join(::hagency::daemon::LOCK))
        } else {
            Vec::new()
        };
        for path in root
            .map(|p| p.join(".owner-client.lock"))
            .into_iter()
            .chain([locations.roots.base().join("domain.lock")])
        {
            if lock_held(&path) {
                let result = external(&path, &current_daemon);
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
        let pids = holders(&daemon);
        return holders(&lock).iter().any(|pid| pids.contains(pid));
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
    }
}
