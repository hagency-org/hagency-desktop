//! Select custody from durable state (ADR-192), never socket liveness. On
//! macOS only the owner daemon executes: without its enrollment of the
//! account's registered root nothing runs, and setup is required.
use super::*;
use crate::hagency::hosting::{self, Execution};
use ::hagency::daemon::bridge::ControllerClient;
#[cfg(any(target_os = "macos", all(target_os = "linux", not(target_env = "ohos"))))]
use std::time::Duration;

/// Whether this computer runs an account's local Agents, and if not, why.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalAgentHost {
    Here,
    /// The selected enrollment has a different identity.
    OtherAccount,
    /// Hosting is not set up for anyone here (or must be set up again).
    HostingNotSetUp,
}

impl LocalAgentHost {
    pub fn of(execution: &Execution) -> Self {
        match execution {
            Execution::InProcess | Execution::Daemon { .. } => Self::Here,
            Execution::Setup(hosting::SetupReason::OtherOwner) => Self::OtherAccount,
            Execution::Setup(_) => Self::HostingNotSetUp,
        }
    }

    pub(crate) fn require(self) -> Result<(), String> {
        match self {
            Self::Here => Ok(()),
            Self::OtherAccount | Self::HostingNotSetUp => Err("owner_daemon_hosting_required".into()),
        }
    }

    /// The word the mini app receives when no local Agent runs here.
    pub fn need(self) -> Option<&'static str> {
        match self {
            Self::Here => None,
            Self::OtherAccount => Some("other_account"),
            Self::HostingNotSetUp => Some("hosting_setup"),
        }
    }
}

/// An attempt returns true when the owner was released or the account left.
#[cfg(any(target_os = "macos", all(target_os = "linux", not(target_env = "ohos"))))]
pub(super) async fn retry_daemon_handoff<F, Fut>(mut attempt: F)
where
    F: FnMut() -> Fut + Send,
    Fut: std::future::Future<Output = Result<bool, String>> + Send,
{
    let mut warned = false;
    let result = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            match attempt().await {
                Ok(true) => return,
                Err(code) if !warned => {
                    makepad_widgets::warning!("Desktop owner handoff could not complete ({code}). Retrying.");
                    warned = true;
                }
                _ => {}
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }).await;
    if result.is_err() && !warned {
        makepad_widgets::warning!("Desktop owner handoff did not complete within the registration window");
    }
}

struct Draining<'a>(&'a std::sync::atomic::AtomicUsize);
impl Drop for Draining<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

impl Service {
    fn holds_local(&self) -> bool {
        self.0
            .local
            .owners
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .any(|w| w.alive())
            || self.root().is_ok_and(::hagency::owner_host::held_in_this_process)
            || self.0.locations.registry_held()
    }

    #[cfg(any(target_os = "macos", all(target_os = "linux", not(target_env = "ohos"))))]
    pub(in crate::hagency) fn current_holds_or_drains_local(account: &hosting::Account) -> bool {
        let service = super::CURRENT.lock().ok().and_then(|slot|slot.clone());
        service.is_some_and(|s|s.0.origin == account.origin && s.0.owner == account.owner
            && (s.0.local.drains.load(std::sync::atomic::Ordering::Acquire) > 0 || s.holds_local()))
    }

    /// The enrollment helper calls this when native registration begins.
    /// A progress message alone grants nothing: wait for the durable
    /// assignment of this exact account before draining its Desktop owner.
    #[cfg(any(target_os = "macos", all(target_os = "linux", not(target_env = "ohos"))))]
    pub(in crate::hagency) fn request_current_daemon_handoff(account: &hosting::Account) {
        let service = super::CURRENT.lock().ok().and_then(|slot| {
            slot.as_ref().filter(|service| service.0.origin == account.origin && service.0.owner == account.owner).cloned()
        });
        let Some(service) = service else { return };
        if service
            .0
            .local
            .requesting
            .swap(true, std::sync::atomic::Ordering::AcqRel)
        {
            return;
        }
        crate::sliding_sync::backend_runtime().spawn(async move {
            let current = service.clone();
            retry_daemon_handoff(move || {
                let service = service.clone();
                async move {
                    if service.check().is_err() {
                        return Ok(true);
                    }
                    if service.daemon_home()?.is_none() {
                        return Ok(false);
                    }
                    service.remote_client().await.map(|remote| remote.is_some())
                }
            }).await;
            current.0.local.requesting.store(false, std::sync::atomic::Ordering::Release);
        });
    }
    pub(super) fn execution(&self) -> Result<Execution, String> {
        hosting::execution(&self.0.locations, &self.0.origin, &self.0.owner)
    }

    /// Where this account's local Agents can run on this computer. The
    /// daemon hosts the account here or, where no daemon ships, this process
    /// does. An account that only manages from this computer has nothing
    /// here to run a local Agent.
    pub fn local_agent_host(&self) -> Result<LocalAgentHost, String> {
        if !crate::hagency::ui::SUPPORTS_LOCAL_HOSTING {
            return Ok(LocalAgentHost::HostingNotSetUp);
        }
        let execution = self.execution()?;
        // Per-account daemon homes make a different owner's enrollment
        // look like NotEnrolled. Distinguish it only in the UI hint.
        #[cfg(any(target_os = "macos", all(target_os = "linux", not(target_env = "ohos"))))]
        if matches!(execution, Execution::Setup(hosting::SetupReason::NotEnrolled))
            && ::hagency::daemon::accounts::has_other_enrollment(
                self.0.locations.daemon_home(), &self.0.origin, &self.0.owner,
            )
        {
            return Ok(LocalAgentHost::OtherAccount);
        }
        Ok(LocalAgentHost::of(&execution))
    }

    pub(crate) fn require_local_agent_host(&self) -> Result<(), String> {
        self.check()?;
        if !crate::hagency::ui::SUPPORTS_LOCAL_HOSTING {
            return LocalAgentHost::HostingNotSetUp.require();
        }
        LocalAgentHost::of(&self.execution()?).require()
    }

    pub(super) fn local_management_only(&self) -> Result<bool, String> {
        if !crate::hagency::ui::SUPPORTS_LOCAL_HOSTING {
            return Ok(true);
        }
        match self.execution()? {
            Execution::InProcess => Ok(false),
            Execution::Setup(_) => Ok(true),
            Execution::Daemon { .. } => Err("owner_daemon_management_required".into()),
        }
    }

    /// The daemon home when the daemon hosts this owner.
    pub(super) fn daemon_home(&self) -> Result<Option<PathBuf>, String> {
        Ok(match self.execution()? {
            Execution::Daemon { home } => Some(home),
            Execution::InProcess | Execution::Setup(_) => None,
        })
    }

    /// [`Self::daemon_home`] for an account without a current service.
    pub(super) fn daemon_home_for(origin: &str, owner: &str) -> Result<Option<PathBuf>, String> {
        let locations = hosting::Locations::system()?;
        Ok(match hosting::execution(&locations, origin, owner)? {
            Execution::Daemon { home } => Some(home),
            Execution::InProcess | Execution::Setup(_) => None,
        })
    }

    /// Stop any in-process executor before attaching to the daemon. Repeated
    /// calls retain a failed drain. `Ok(None)` means this process serves the
    /// account: it executes only where no daemon ships; on macOS an account
    /// the daemon does not host gets a management-only owner (see
    /// `native_owner`), so permission and Agent requests keep working.
    pub(super) async fn remote_client(&self) -> Result<Option<Arc<ControllerClient>>, String> {
        self.check()?;
        let home = match self.execution()? {
            Execution::Daemon { home } => home,
            _ => {
                if self
                    .0
                    .remote
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .is_some()
                {
                    self.retire();
                    return Err("native_owner_restart_required".into());
                }
                return Ok(None);
            }
        };
        {
            let mut slot = self.0.remote.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(remote) = slot.as_ref() {
                if remote.home() == home && !self.holds_local() {
                    return Ok(Some(remote.clone()));
                }
                remote.retire();
                slot.take();
            }
        }
        self.release_local_for_daemon().await?;
        self.check()?;
        if self.daemon_home()?.as_ref() != Some(&home) {
            return Err("daemon_owner_assignment_changed".into());
        }
        let mut slot = self.0.remote.lock().unwrap_or_else(|p| p.into_inner());
        Ok(Some(
            slot.get_or_insert_with(|| {
                ControllerClient::new(
                    home,
                    self.0.owner.clone(),
                    self.0.origin.clone(),
                    self.0.epoch + 1,
                )
            })
            .clone(),
        ))
    }

    /// Drain accepted activation before taking the native lock: its task needs
    /// that lock to finish. Keep both task and owner in their slots across a
    /// cancelled waiter or failed drain. Completed selections also own the
    /// canonical registry writer, even after the native owner has suspended.
    pub(super) async fn release_local_for_daemon(&self) -> Result<(), String> {
        self.0
            .local
            .drains
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        let _draining = Draining(&self.0.local.drains);
        let mut activation = self.0.activation.lock().await;
        if matches!(*activation, super::adoption::ActivationTask::Running(_)) {
            let _ = Self::await_activation(&mut activation).await;
        }
        let mut native = self.0.native.lock().await;
        let registered = self
            .0
            .native_retirement
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let owner = native.as_ref().cloned().or(registered);
        if let Some(owner) = &owner {
            owner.retire();
        }
        self.retire_poll_clients();
        self.0.allocations.retire();
        self.0.allocations.drain().await;
        #[cfg(feature = "shared-execution")]
        {
            self.0.shared.retire();
            self.0.shared.drain().await;
        }
        if let Some(owner) = owner {
            self.close_native_owner(&owner).await?;
            native.take();
            self.0
                .native_retirement
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .take();
        }
        // Retain the selection across cancellation until the writer has
        // acknowledged shutdown, even when no owner was published.
        let selection = self
            .0
            .current_initialization
            .lock()
            .map_err(|_| "management_unavailable")?
            .clone();
        if let Some(selection) = selection {
            selection.shutdown_registry().await.map_err(|e| e.code)?;
        }
        self.0
            .current_initialization
            .lock()
            .map_err(|_| "management_unavailable")?
            .take();
        *activation = super::adoption::ActivationTask::Empty;
        self.0
            .setup_pending
            .store(false, std::sync::atomic::Ordering::Release);
        // Calls already admitted retain their handles. Do not advertise a
        // remote client until the last one releases actual kernel custody.
        for _ in 0..10 {
            if !self.holds_local() {
                return Ok(());
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        if self.holds_local() {
            return Err("desktop_owner_releasing".into());
        }
        Ok(())
    }

    /// The signed-in account (server origin and owner) this service pins.
    pub fn account(&self) -> Result<hosting::Account, String> {
        self.check()?;
        Ok(hosting::Account {
            origin: self.0.origin.clone(),
            owner: self.0.owner.clone(),
        })
    }

    pub(super) fn watch_daemon_assignment(&self) {
        #[cfg(not(any(target_os = "macos", all(target_os = "linux", not(target_env = "ohos")))))]
        {
            let _ = self;
        }
        #[cfg(any(target_os = "macos", all(target_os = "linux", not(target_env = "ohos"))))]
        {
            let weak = Arc::downgrade(&self.0);
            crate::sliding_sync::backend_runtime().spawn(async move {
                loop {
                    let already_attached = weak.upgrade().is_some_and(|inner| {
                        inner.remote.lock().ok().is_some_and(|slot| slot.is_some())
                    });
                    let delay = if already_attached {
                        std::time::Duration::from_secs(15)
                    } else {
                        std::time::Duration::from_secs(1)
                    };
                    tokio::time::sleep(delay).await;
                    let Some(inner) = weak.upgrade() else { break };
                    let service = Service(inner);
                    if service.check().is_err() {
                        break;
                    }
                    // Once attached to the daemon with no local fallback pending, avoid
                    // repeating 1 Hz disk/JSON reads + canonicalize on Tokio workers.
                    if already_attached {
                        continue;
                    }
                    if service.daemon_home().ok().flatten().is_some() {
                        let _ = service.remote_client().await;
                    }
                }
            });
        }
    }
}

#[cfg(all(test, any(target_os = "macos", all(target_os = "linux", not(target_env = "ohos")))))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn daemon_handoff_retries_a_failed_release_and_stops_after_success() {
        let mut attempts = 0;
        retry_daemon_handoff(|| {
            attempts += 1;
            std::future::ready(match attempts {
                1 => Ok(false),
                2 => Err("native_owner_drain_required".into()),
                3 => Ok(true),
                _ => panic!("successful handoff should end the loop"),
            })
        }).await;
        assert_eq!(attempts, 3);
    }
}
