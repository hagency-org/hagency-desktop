//! Native port of the TS guardian's continuous descendant observation/stop path.
//! This is observed ancestry, not kernel crash containment or a runner sandbox.
use crate::{Launch, LiveRow, StopDetail, StopRefusal, StopReport, stdio::ChildPipes};
use std::{
    io,
    os::fd::RawFd,
    time::{Duration, Instant},
};
#[path = "macos/native.rs"]
mod native;
#[path = "macos/tracking.rs"]
mod tracking;
use native::{ProcEvents, ProcWatcher, Root, Snapshot};
use tracking::{ObserveOutcome, Refusal, Tracking};

/// Low-frequency safety heartbeat for idle `kevent` waits. While the supervised
/// tree produces no `fork`/`exec`/`exit` events, the guardian blocks in the
/// kernel with zero whole-system `proc_listallpids` polling.
pub(super) const IDLE_WAIT_TIMEOUT: Duration = Duration::from_secs(3);

/// Outcome of one event-driven wait cycle in [`Scope::wait_and_observe`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct WaitOutcome {
    pub control_ready: bool,
    pub leader_exited: bool,
}

/// At most this many still-live rows travel in a `Stopped` frame.
const LIVE_ROWS: usize = 8;

/// What a stop learned beside its `StopReport`. Diagnostic only: nothing here
/// authorizes anything and nothing here strengthens the report (ADR-029).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Evidence {
    /// Why an unproven stop stayed unproven, when a fixed category names it.
    pub refusal: Option<StopRefusal>,
    /// The owned rows still live in the last census, at most `LIVE_ROWS`.
    pub live: Vec<LiveRow>,
    /// The leader's raw wait status, once its root was reaped.
    pub leader_status: Option<i32>,
}
fn is_gap(error: &io::Error) -> bool {
    error
        .get_ref()
        .and_then(|e| e.downcast_ref::<Refusal>())
        .is_some_and(|refusal| *refusal == Refusal::Gap)
}
/// Rows for the frame: pid, parent pid and the executable's file name only.
fn live_rows(live: &[Snapshot]) -> Vec<LiveRow> {
    live.iter()
        .take(LIVE_ROWS)
        .map(|row| LiveRow {
            pid: u32::try_from(row.pid).unwrap_or(0),
            ppid: u32::try_from(row.parent_pid).unwrap_or(0),
            exe: native::executable_name(row.pid),
        })
        .collect()
}

/// Name the fixed category the guardian reports to its host. A census that could
/// not be completed is a different fact from a census the tracker refused, and
/// the difference is exactly what the next live occurrence needs to explain
/// itself. Read from the error payload; never from its message.
pub(super) fn observation_detail(error: &std::io::Error) -> StopDetail {
    match error.get_ref().and_then(|e| e.downcast_ref::<Refusal>()) {
        Some(Refusal::Gap) => StopDetail::TrackingGap,
        None => StopDetail::CensusFailed,
    }
}

pub(super) struct Scope {
    root: Option<Root>,
    identity: Option<Snapshot>,
    tracking: Option<Tracking>,
    watcher: Option<ProcWatcher>,
    needs_reconcile: bool,
    #[cfg(test)]
    observe_census_count: u64,
    report: Option<StopReport>,
    evidence: Evidence,
}
impl Scope {
    pub(super) fn prepare() -> io::Result<Self> {
        crate::unix_spawn::retain_child_exits()?;
        Ok(Self {
            root: None,
            identity: None,
            tracking: None,
            watcher: None,
            needs_reconcile: false,
            #[cfg(test)]
            observe_census_count: 0,
            report: None,
            evidence: Evidence::default(),
        })
    }
    /// What the completed stop learned. Empty before `stop` and for a stop that
    /// proved the tree gone, except for the leader's status.
    pub(super) fn evidence(&self) -> Evidence {
        self.evidence.clone()
    }
    pub(super) fn start(&mut self, launch: &Launch, pipes: Option<ChildPipes>) -> io::Result<()> {
        if self.root.is_some() {
            return Err(io::Error::other("scope already started"));
        }
        self.root = Some(native::spawn(launch, pipes)?);
        let root = native::observe(self.root.as_ref().unwrap().pid)?
            .ok_or_else(|| io::Error::other("paused child missing"))?;
        self.identity = Some(root);
        if root.parent_pid != std::process::id() as i32 || root.status != 4 {
            return Err(io::Error::other("child was not suspended before work"));
        }
        let baseline = native::census()?;
        self.tracking = Some(Tracking::new(&baseline, root));
        // Attach EVFILT_PROC (NOTE_FORK | NOTE_EXEC | NOTE_EXIT | NOTE_TRACK)
        // BEFORE resuming the suspended root so no fork/exec/exit can race ahead.
        self.watcher = Some(ProcWatcher::new(root.pid)?);
        if !native::signal(root, libc::SIGCONT)? {
            return Err(io::Error::other("paused child could not resume"));
        }
        Ok(())
    }
    pub(super) fn id(&self) -> u32 {
        self.root.as_ref().map_or(0, |r| r.pid as u32)
    }
    pub(super) fn is_leader_running(&self) -> io::Result<bool> {
        let root = self
            .identity
            .ok_or_else(|| io::Error::other("scope has no leader"))?;
        Ok(native::observe(root.pid)?.is_some_and(|s| s.birth == root.birth && s.status != 5))
    }
    /// Event-driven wait combining host control-socket readability and kernel
    /// `EVFILT_PROC` process-tree events.
    ///
    /// - Zero `proc_listallpids` syscalls while the supervised tree is idle.
    /// - Targeted single-PID observation on `NOTE_CHILD` / `NOTE_EXEC`.
    /// - Automatic full-census fallback on `NOTE_TRACKERR`, unplaced child, or
    ///   watcher error, followed by re-arming `EVFILT_PROC` on live owned PIDs.
    pub(super) fn wait_and_observe(
        &mut self,
        control_fd: RawFd,
        timeout: Duration,
    ) -> io::Result<WaitOutcome> {
        if self.needs_reconcile {
            self.reconcile_full_census()?;
        }
        let events = match self.watcher.as_mut() {
            Some(watcher) => match watcher.wait(Some(control_fd), timeout) {
                Ok(events) => events,
                Err(_) => {
                    // Watcher failed: reconcile with full census and wake caller.
                    self.reconcile_full_census()?;
                    let leader_exited = !self.is_leader_running()?;
                    return Ok(WaitOutcome {
                        control_ready: true,
                        leader_exited,
                    });
                }
            },
            None => {
                self.reconcile_full_census()?;
                let leader_exited = !self.is_leader_running()?;
                return Ok(WaitOutcome {
                    control_ready: true,
                    leader_exited,
                });
            }
        };
        let control_ready = events.control_ready;
        let mut leader_exited = events.leader_exited;
        let timed_out = events.timed_out;
        self.apply_proc_events(events)?;
        if timed_out {
            // Low-frequency safety heartbeat: verify our tracked owned PIDs
            // (and leader liveness) without a whole-system `proc_listallpids`.
            if self.needs_reconcile {
                self.reconcile_full_census()?;
            } else {
                self.heartbeat_owned()?;
            }
            if !self.is_leader_running()? {
                leader_exited = true;
            }
        }
        Ok(WaitOutcome {
            control_ready,
            leader_exited,
        })
    }
    #[allow(dead_code)]
    pub(super) fn observe(&mut self) -> io::Result<()> {
        let events = match self.watcher.as_mut() {
            Some(watcher) => watcher.wait(None, Duration::ZERO),
            None => return self.reconcile_full_census(),
        };
        match events {
            Ok(events) => self.apply_proc_events(events),
            Err(_) => self.reconcile_full_census(),
        }
    }
    fn apply_proc_events(&mut self, events: ProcEvents) -> io::Result<()> {
        let mut need_census = events.needs_full_census;
        let note_track = self
            .watcher
            .as_ref()
            .is_some_and(ProcWatcher::supports_note_track);

        // 1. Incrementally adopt children reported directly via kernel `NOTE_CHILD`.
        for child_pid in events.children {
            match native::observe_settled(child_pid) {
                Ok(Some(snapshot)) => {
                    let outcome = {
                        let tracking = self
                            .tracking
                            .as_mut()
                            .ok_or_else(|| io::Error::other("no original process tracking"))?;
                        tracking.observe_descendant(snapshot)?
                    };
                    match outcome {
                        ObserveOutcome::NewlyAdopted | ObserveOutcome::AlreadyOwned => {
                            if let Some(watcher) = self.watcher.as_mut()
                                && !matches!(watcher.watch_pid(snapshot.pid), Ok(true))
                            {
                                need_census = true;
                            }
                        }
                        ObserveOutcome::ForeignOrUnplaced => {
                            // Parent birth wasn't in `known` yet (e.g., short-lived middle
                            // process): fall back to full census for session/group proof.
                            need_census = true;
                        }
                    }
                }
                Ok(None) => {
                    // Ultra-short-lived child already exited; any grandchild it spawned
                    // before exit receives its own `NOTE_CHILD` via `NOTE_TRACK`.
                }
                Err(_) => {
                    need_census = true;
                }
            }
        }

        // 2. When `NOTE_FORK` fires on modern macOS (where unprivileged `NOTE_TRACK`
        // returns `ENOTSUP`), discover and arm direct children via targeted
        // `proc_listchildpids(ppid)` BFS (O(children) instead of O(all system PIDs)),
        // falling back to a single full census whenever any fork cannot be matched
        // to a newly adopted child or a child exits before its knote is armed.
        if !events.forks.is_empty() && !note_track {
            let mut visited = std::collections::BTreeSet::new();
            let mut queue = std::collections::VecDeque::new();
            for parent_pid in events.forks {
                if visited.insert(parent_pid) {
                    queue.push_back((parent_pid, None));
                }
            }
            let mut discovered_any = false;
            while let Some((ppid, expected_birth)) = queue.pop_front() {
                let mut discovered_for_parent = false;
                match native::list_child_pids(ppid) {
                    Ok(Some(child_pids)) => {
                        for child_pid in child_pids {
                            if !visited.insert(child_pid) {
                                continue;
                            }
                            match native::observe_settled(child_pid) {
                                Ok(Some(snapshot)) => {
                                    let outcome = {
                                        let tracking = self
                                            .tracking
                                            .as_mut()
                                            .ok_or_else(|| {
                                                io::Error::other("no original process tracking")
                                            })?;
                                        tracking.observe_descendant(snapshot)?
                                    };
                                    match outcome {
                                        ObserveOutcome::NewlyAdopted => {
                                            discovered_any = true;
                                            discovered_for_parent = true;
                                            if snapshot.status == 5
                                                || self.watcher.as_mut().is_some_and(|watcher| {
                                                    !matches!(
                                                        watcher.watch_pid(snapshot.pid),
                                                        Ok(true)
                                                    )
                                                })
                                            {
                                                need_census = true;
                                            }
                                            // Also inspect this child's children in case it
                                            // forked before we armed its EVFILT_PROC knote.
                                            queue.push_back((snapshot.pid, Some(snapshot.birth)));
                                        }
                                        ObserveOutcome::AlreadyOwned => {}
                                        ObserveOutcome::ForeignOrUnplaced => {
                                            need_census = true;
                                        }
                                    }
                                }
                                // Child already exited (may have orphaned a grandchild) or could
                                // not be observed.
                                Ok(None) | Err(_) => {
                                    need_census = true;
                                }
                            }
                        }
                        if let Some(birth) = expected_birth {
                            // `proc_listchildpids` can return empty instead of ESRCH
                            // once a newly adopted child exits and reparents its children.
                            match native::observe_settled(ppid) {
                                Ok(Some(current))
                                    if current.birth == birth && current.status != 5 => {}
                                _ => {
                                    need_census = true;
                                }
                            }
                        }
                    }
                    Ok(None) | Err(_) => {
                        need_census = true;
                    }
                }
                if expected_birth.is_none() && !discovered_for_parent {
                    // Forked child vanished before `proc_listchildpids` saw it (classic
                    // short-lived helper or double-fork daemonize): reconcile once.
                    need_census = true;
                }
            }
            if !discovered_any {
                need_census = true;
            }
        }

        // 3. Refresh audit version / status on `NOTE_EXEC` for tracked PIDs.
        for exec_pid in events.execs {
            if let Ok(Some(snapshot)) = native::observe_settled(exec_pid) {
                let tracking = self
                    .tracking
                    .as_mut()
                    .ok_or_else(|| io::Error::other("no original process tracking"))?;
                tracking.refresh_owned_snapshot(snapshot)?;
            }
        }

        // 4. Mark exited owned PIDs so idle heartbeats stop re-probing dead
        // historical descendants while keeping `known[birth] = true` for
        // ancestry proof.
        for exit_pid in events.exits {
            match native::observe_settled(exit_pid) {
                Ok(None) => {
                    let tracking = self
                        .tracking
                        .as_mut()
                        .ok_or_else(|| io::Error::other("no original process tracking"))?;
                    tracking.mark_pid_exited(exit_pid, None);
                }
                Ok(Some(current)) => {
                    let tracking = self
                        .tracking
                        .as_mut()
                        .ok_or_else(|| io::Error::other("no original process tracking"))?;
                    if current.status == 5 {
                        tracking.refresh_owned_snapshot(current)?;
                        tracking.mark_pid_exited(exit_pid, None);
                    } else {
                        tracking.mark_pid_exited(exit_pid, Some(current.birth));
                    }
                }
                Err(_) => {}
            }
        }

        if need_census {
            self.reconcile_full_census()?;
        }
        Ok(())
    }
    fn heartbeat_owned(&mut self) -> io::Result<()> {
        let known = self
            .tracking
            .as_ref()
            .ok_or_else(|| io::Error::other("no original process tracking"))?
            .live_owned();
        let mut need_census = false;
        for row in known {
            match native::observe_settled(row.pid) {
                Ok(Some(current)) if current.birth == row.birth => {
                    if let Some(tracking) = self.tracking.as_mut() {
                        tracking.refresh_owned_snapshot(current)?;
                    }
                    if current.status != 5
                        && let Some(watcher) = self.watcher.as_mut()
                        && !matches!(watcher.watch_pid(current.pid), Ok(true))
                    {
                        need_census = true;
                    }
                }
                Ok(_) => {
                    // Owned process exited or PID was reused by a foreign process.
                    if let Some(tracking) = self.tracking.as_mut() {
                        tracking.mark_exited(row.birth);
                    }
                }
                Err(_) => {
                    need_census = true;
                }
            }
        }
        if need_census {
            self.reconcile_full_census()?;
        }
        Ok(())
    }
    fn reconcile_full_census(&mut self) -> io::Result<()> {
        #[cfg(test)]
        {
            self.observe_census_count += 1;
        }
        let live = self.refresh()?;
        self.needs_reconcile = false;
        if let Some(watcher) = self.watcher.as_mut() {
            for row in &live {
                if !matches!(watcher.watch_pid(row.pid), Ok(true)) {
                    self.needs_reconcile = true;
                }
            }
        }
        Ok(())
    }
    fn refresh(&mut self) -> io::Result<Vec<Snapshot>> {
        let tracking = self
            .tracking
            .as_mut()
            .ok_or_else(|| io::Error::other("no original process tracking"))?;
        match native::census() {
            Ok(rows) => tracking.update(&rows),
            Err(e) => {
                tracking.fail();
                Err(e)
            }
        }
    }
    pub(super) fn stop(&mut self, timeout: Duration) -> io::Result<StopReport> {
        if let Some(report) = self.report {
            return Ok(report);
        }
        if self.tracking.is_none() {
            // Admission never resumed the suspended child. Its exclusive Root
            // owns startup cleanup; do not burn the normal descendant deadline.
            let exited = match self.root.as_mut() {
                Some(root) => root.cancel_startup().unwrap_or(false),
                None => true,
            };
            let report = StopReport {
                leader_exited: exited,
                signals_accepted: false,
                whole_tree_stopped: false,
            };
            self.evidence.leader_status = self.root.as_ref().and_then(Root::status);
            self.report = Some(report);
            return Ok(report);
        }
        let until = Instant::now() + timeout;
        let kill_at = Instant::now() + Duration::from_millis(100).min(timeout / 2);
        let mut signals = true;
        let mut empty = 0;
        // Which fact kept this stop unproven, for the refusal category alone.
        // The tracker is marked failed on every one of them, so the category
        // is read from these and never back from the tracker.
        let mut census_failed = false;
        let mut tracker_gap = false;
        let mut signal_failed = false;
        loop {
            // Pause before discovering/killing parents, so the final census can
            // see their descendants. Original identities survive reparenting.
            let known = self
                .tracking
                .as_ref()
                .map_or_else(Vec::new, Tracking::owned);
            for row in known {
                if native::signal(row, libc::SIGSTOP).is_err() {
                    signals = false;
                    signal_failed = true;
                    if let Some(t) = &mut self.tracking {
                        t.fail();
                    }
                }
            }
            let live = match self.refresh() {
                Ok(live) => live,
                Err(error) => {
                    if is_gap(&error) {
                        tracker_gap = true;
                    } else {
                        census_failed = true;
                    }
                    self.tracking
                        .as_ref()
                        .map_or_else(Vec::new, Tracking::owned)
                }
            };
            let signal = if Instant::now() >= kill_at {
                libc::SIGKILL
            } else {
                libc::SIGTERM
            };
            for row in &live {
                if native::signal(*row, signal).is_err() {
                    signals = false;
                    signal_failed = true;
                    if let Some(t) = &mut self.tracking {
                        t.fail();
                    }
                }
                if signal == libc::SIGTERM && native::signal(*row, libc::SIGCONT).is_err() {
                    signals = false;
                    signal_failed = true;
                    if let Some(t) = &mut self.tracking {
                        t.fail();
                    }
                }
            }
            let exited = match self.root.as_mut() {
                Some(root) => root.reap()?,
                None => true,
            };
            let tracking_failed = self.tracking.as_ref().is_none_or(Tracking::failed);
            let clean = exited && live.is_empty() && !tracking_failed;
            empty = if clean { empty + 1 } else { 0 };
            // A second complete census starts after the leader is already dead,
            // covering children born between an earlier list and parent exit.
            if empty >= 2 || Instant::now() >= until {
                let report = StopReport {
                    leader_exited: exited,
                    signals_accepted: signals,
                    whole_tree_stopped: empty >= 2 && signals,
                };
                // Evidence only. Precedence names the first fact that made
                // proof impossible; a tracker that had already refused before
                // this stop (the observation's own failure) reads as a gap. A
                // budget that ran out one clean census short names nothing.
                let refusal = if report.whole_tree_stopped {
                    None
                } else if census_failed {
                    Some(StopRefusal::CensusError)
                } else if tracker_gap {
                    Some(StopRefusal::TrackerGap)
                } else if signal_failed {
                    Some(StopRefusal::SignalError)
                } else if !exited {
                    Some(StopRefusal::RootUnreaped)
                } else if tracking_failed {
                    Some(StopRefusal::TrackerGap)
                } else if !live.is_empty() {
                    Some(StopRefusal::LiveDescendants)
                } else {
                    None
                };
                self.evidence = Evidence {
                    refusal,
                    live: if report.whole_tree_stopped {
                        Vec::new()
                    } else {
                        live_rows(&live)
                    },
                    leader_status: self.root.as_ref().and_then(Root::status),
                };
                self.report = Some(report);
                return Ok(report);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
impl Drop for Scope {
    fn drop(&mut self) {
        if self.root.is_some() && self.report.is_none() {
            let _ = self.stop(Duration::from_secs(2));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_macos_descendant_unknown() {
        let mut scope = Scope::prepare().unwrap();
        let launch = Launch {
            executable: "/bin/sleep".into(),
            arguments: vec!["8".into()],
            directory: std::env::temp_dir(),
            environment: Default::default(),
            require_crash_containment: false,
        };
        scope.start(&launch, None).unwrap();
        assert_eq!(scope.evidence(), Evidence::default());
        // Test-only lost observation on the original owner, not a production bypass.
        scope.tracking.as_mut().unwrap().fail();
        let report = scope.stop(Duration::from_millis(200)).unwrap();
        assert!(report.leader_exited);
        assert!(!report.whole_tree_stopped);
        assert_eq!(scope.stop(Duration::from_millis(200)).unwrap(), report);
        // A tracker that had refused before the stop names a gap, and the
        // leader's raw status is kept once its root was reaped. Neither field
        // changed the report above.
        let evidence = scope.evidence();
        assert_eq!(evidence.refusal, Some(StopRefusal::TrackerGap));
        assert!(evidence.live.is_empty());
        assert!(evidence.leader_status.is_some());
    }
    #[test]
    fn native_macos_live_rows_name_file_only() {
        let own = native::observe(std::process::id() as i32).unwrap().unwrap();
        let mut rows = vec![own; LIVE_ROWS + 3];
        // A row whose process is gone renders an empty name, never an error.
        rows[1].pid = i32::MAX - 1;
        rows[1].parent_pid = -1;
        let rendered = live_rows(&rows);
        assert_eq!(rendered.len(), LIVE_ROWS);
        let expected = std::env::current_exe()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert_eq!(rendered[0].pid, std::process::id());
        assert_eq!(rendered[0].ppid, own.parent_pid as u32);
        assert_eq!(rendered[0].exe, expected);
        assert!(!rendered[0].exe.contains('/'));
        assert_eq!(rendered[1].exe, "");
        assert_eq!(rendered[1].ppid, 0);
        assert!(rendered.iter().all(|row| row.exe.len() <= 64));
    }
    #[test]
    fn native_macos_kqueue_zero_census_while_idle_and_fast_control_wakeup() {
        use std::{io::Write, os::fd::AsRawFd, os::unix::net::UnixStream};
        let mut scope = Scope::prepare().unwrap();
        let launch = Launch {
            executable: "/bin/sleep".into(),
            arguments: vec!["10".into()],
            directory: std::env::temp_dir(),
            environment: Default::default(),
            require_crash_containment: false,
        };
        scope.start(&launch, None).unwrap();
        let (control, mut peer) = UnixStream::pair().unwrap();

        // While idle, `kevent` sleeps in the kernel with ZERO whole-system censuses.
        let idle = scope
            .wait_and_observe(control.as_raw_fd(), Duration::from_millis(200))
            .unwrap();
        assert!(!idle.control_ready);
        assert!(!idle.leader_exited);
        assert_eq!(
            scope.observe_census_count, 0,
            "idle wait must perform zero whole-system censuses"
        );

        // Control socket activity wakes `kevent` immediately without waiting for timeout.
        let writer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            peer.write_all(b"x").unwrap();
            peer
        });
        let started = Instant::now();
        let woken = scope
            .wait_and_observe(control.as_raw_fd(), Duration::from_secs(5))
            .unwrap();
        let elapsed = started.elapsed();
        let _peer = writer.join().unwrap();
        assert!(woken.control_ready);
        assert!(!woken.leader_exited);
        assert!(
            elapsed < Duration::from_secs(1),
            "control wakeup took too long: {elapsed:?}"
        );
        assert_eq!(scope.observe_census_count, 0);

        let report = scope.stop(Duration::from_secs(2)).unwrap();
        assert!(report.leader_exited);
        assert!(report.whole_tree_stopped);
    }
    #[test]
    fn native_macos_kqueue_tracks_forked_grandchild_and_leader_exit() {
        use std::{os::fd::AsRawFd, os::unix::net::UnixStream};
        // 1. Leader forks a detached grandchild subshell and sleeps: kqueue tracks
        // descendants and stop() proves the whole tree stopped.
        let mut scope = Scope::prepare().unwrap();
        let launch = Launch {
            executable: "/bin/sh".into(),
            arguments: vec!["-c".into(), "(/bin/sleep 30 &) ; /bin/sleep 30".into()],
            directory: std::env::temp_dir(),
            environment: Default::default(),
            require_crash_containment: false,
        };
        scope.start(&launch, None).unwrap();
        let (control, _peer) = UnixStream::pair().unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            let outcome = scope
                .wait_and_observe(control.as_raw_fd(), Duration::from_millis(100))
                .unwrap();
            assert!(!outcome.leader_exited);
            if scope.tracking.as_ref().unwrap().owned().len() >= 2 {
                break;
            }
        }
        assert!(
            scope.tracking.as_ref().unwrap().owned().len() >= 2,
            "kqueue NOTE_TRACK should discover spawned descendants"
        );
        let report = scope.stop(Duration::from_secs(2)).unwrap();
        assert!(report.leader_exited);
        assert!(report.whole_tree_stopped);

        // 2. Short-lived leader delivers NOTE_EXIT promptly without polling.
        let mut quick = Scope::prepare().unwrap();
        let quick_launch = Launch {
            executable: "/usr/bin/true".into(),
            arguments: Vec::new(),
            directory: std::env::temp_dir(),
            environment: Default::default(),
            require_crash_containment: false,
        };
        quick.start(&quick_launch, None).unwrap();
        let (control2, _peer2) = UnixStream::pair().unwrap();
        let started = Instant::now();
        let mut exited = false;
        while started.elapsed() < Duration::from_secs(2) {
            let outcome = quick
                .wait_and_observe(control2.as_raw_fd(), Duration::from_secs(2))
                .unwrap();
            if outcome.leader_exited {
                exited = true;
                break;
            }
        }
        assert!(exited, "kqueue should report leader NOTE_EXIT promptly");
        assert!(started.elapsed() < Duration::from_secs(1));
        let report = quick.stop(Duration::from_secs(2)).unwrap();
        assert!(report.leader_exited);
        assert!(report.whole_tree_stopped);
    }
    #[test]
    fn native_macos_note_fork_already_owned_child_does_not_suppress_census_fallback() {
        use std::{os::fd::AsRawFd, os::unix::net::UnixStream};
        let mut scope = Scope::prepare().unwrap();
        let launch = Launch {
            executable: "/bin/sh".into(),
            arguments: vec!["-c".into(), "/bin/sleep 30 & wait".into()],
            directory: std::env::temp_dir(),
            environment: Default::default(),
            require_crash_containment: false,
        };
        scope.start(&launch, None).unwrap();
        scope.watcher.as_mut().unwrap().disable_note_track_for_test();
        let (control, _peer) = UnixStream::pair().unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            let _ = scope
                .wait_and_observe(control.as_raw_fd(), Duration::from_millis(50))
                .unwrap();
            if scope.tracking.as_ref().unwrap().live_owned().len() >= 2 {
                break;
            }
        }
        assert!(
            scope.tracking.as_ref().unwrap().live_owned().len() >= 2,
            "expected shell root plus already-owned sleep child"
        );

        // Simulate a subsequent NOTE_FORK on root whose newly forked child
        // vanished before `proc_listchildpids`, leaving only the AlreadyOwned
        // child visible: full census fallback must still fire.
        let before = scope.observe_census_count;
        let root_pid = scope.identity.unwrap().pid;
        scope
            .apply_proc_events(ProcEvents {
                control_ready: false,
                children: Vec::new(),
                forks: vec![root_pid],
                execs: Vec::new(),
                exits: Vec::new(),
                needs_full_census: false,
                leader_exited: false,
                timed_out: false,
            })
            .unwrap();
        assert_eq!(
            scope.observe_census_count,
            before + 1,
            "AlreadyOwned sibling must not suppress NOTE_FORK census fallback"
        );

        let report = scope.stop(Duration::from_secs(2)).unwrap();
        assert!(report.leader_exited);
        assert!(report.whole_tree_stopped);
    }
    #[test]
    fn native_macos_heartbeat_marks_dead_descendant_exited_and_preserves_ancestry() {
        let mut scope = Scope::prepare().unwrap();
        let launch = Launch {
            executable: "/bin/sleep".into(),
            arguments: vec!["10".into()],
            directory: std::env::temp_dir(),
            environment: Default::default(),
            require_crash_containment: false,
        };
        scope.start(&launch, None).unwrap();
        let root = scope.identity.unwrap();
        let dead_child = Snapshot {
            pid: i32::MAX - 1,
            parent_pid: root.pid,
            session: root.session,
            group: root.group,
            coalition: root.coalition,
            birth: root.birth.saturating_add(999_999),
            parent_birth: root.birth,
            version: 1,
            original_parent_version: root.version,
            status: 2,
        };
        assert_eq!(
            scope
                .tracking
                .as_mut()
                .unwrap()
                .observe_descendant(dead_child)
                .unwrap(),
            ObserveOutcome::NewlyAdopted
        );
        assert_eq!(scope.tracking.as_ref().unwrap().live_owned().len(), 2);

        scope.heartbeat_owned().unwrap();
        assert_eq!(scope.observe_census_count, 0);
        assert_eq!(
            scope
                .tracking
                .as_ref()
                .unwrap()
                .live_owned()
                .iter()
                .map(|s| s.birth)
                .collect::<Vec<_>>(),
            vec![root.birth]
        );

        // Ancestry through the exited descendant stays provable via `known`.
        let grandchild = Snapshot {
            pid: i32::MAX - 2,
            parent_pid: dead_child.pid,
            session: root.session,
            group: root.group,
            coalition: root.coalition,
            birth: dead_child.birth.saturating_add(1),
            parent_birth: dead_child.birth,
            version: 1,
            original_parent_version: dead_child.version,
            status: 2,
        };
        assert_eq!(
            scope
                .tracking
                .as_mut()
                .unwrap()
                .observe_descendant(grandchild)
                .unwrap(),
            ObserveOutcome::NewlyAdopted
        );

        let report = scope.stop(Duration::from_secs(2)).unwrap();
        assert!(report.leader_exited);
        assert!(report.whole_tree_stopped);
    }
}
