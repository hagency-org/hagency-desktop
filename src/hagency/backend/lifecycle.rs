//! Ordinary closure preserves the original native enrollment; explicit logout
//! durably revokes it before any asynchronous drain or SDK state removal.
use super::*;
use crate::matrix_context::SessionPin;
use std::sync::atomic::Ordering;

impl Service {
    /// No new owner may be published while the process drains its last owner.
    /// Unlike logout, this fence intentionally has no persistent credentials effect.
    pub fn begin_process_shutdown() {
        PROCESS_CLOSING.store(true, Ordering::Release);
        Self::retire_current();
    }
    pub(super) fn revoke_resumption(&self) -> Result<(), String> {
        self.0.logout_requested.store(true, Ordering::Release);
        self.retire();
        if let Some(home)=self.daemon_home()? {
            return ::hagency::daemon::revocation::request(&home,&self.0.origin,&self.0.owner).map_err(str::to_owned);
        }
        if self.0.remote.lock().unwrap_or_else(|p|p.into_inner()).is_some() {return Ok(());}
        let registered = self
            .0
            .native_retirement
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(owner) = registered.as_ref() {
            owner.retire_and_revoke_resumption().map_err(|e| e.code)?;
        } else {
            NativeOwner::revoke_saved_matrix_resumption(self.root()?, &self.0.origin, &self.0.owner)
                .map_err(|e| e.code)?;
        }
        Ok(())
    }

    fn check_logout(pin: &SessionPin) -> Result<(), String> {
        if !pin.matches_session() || !crate::logout::logout_state_machine::is_logout_in_progress() {
            return Err("matrix_account_changed".into());
        }
        Ok(())
    }

    pub(crate) fn revoke_for_logout(pin: &SessionPin) -> Result<(), String> {
        let service = CURRENT.lock().map_err(|_| "native_owner_unavailable")?.clone();
        Self::check_logout(pin)?;
        if let Some(service) = service {
            service.check_owner_session()?;
            service.revoke_resumption()?;
        } else {
            // Even an unopened profile must be addressed by the original
            // confirmation, never by looking up a replacement global client.
            let owner = pin.owner().as_str();
            let origin = pin.origin();
            if let Some(home) = Self::daemon_home_for(origin, owner)? {
                ::hagency::daemon::revocation::request(&home, origin, owner).map_err(str::to_owned)?;
            } else {
                let locations = crate::hagency::hosting::Locations::system()?;
                let state = Self::state_for(&locations, origin, owner)?;
                NativeOwner::revoke_saved_matrix_resumption(&state, origin, owner).map_err(|e| e.code)?;
            }
        }
        Ok(())
    }

    pub(super) async fn close_native_owner(&self, owner: &NativeOwner) -> Result<(), String> {
        // An idle poll manager also owns the local profile. Release it for
        // daemon handoff and setup within the same signed-in Service.
        owner.retire();
        self.retire_poll_clients();
        if self.0.logout_requested.load(Ordering::Acquire) {
            owner.shutdown_checked().await.map_err(|e| e.code)
        } else {
            owner.suspend().await.map_err(|e| e.code)?;
            // A logout that raced with suspension owns the final disposition.
            if self.0.logout_requested.load(Ordering::Acquire) {
                owner.shutdown_checked().await.map_err(|e| e.code)?;
            }
            Ok(())
        }
    }

    async fn finish_close(&self) -> Result<(), String> {
        self.retire();
        if self.0.logout_requested.load(Ordering::Acquire) {
            if let Some(home)=self.daemon_home()? {
                let remote=::hagency::daemon::bridge::ControllerClient::new(home,self.0.owner.clone(),self.0.origin.clone(),self.0.epoch+1);
                // The client persists the owner-scoped revocation fence before
                // socket IO. Offline delivery may finish later; a persistence
                // or scope error still prevents unsafe local sign-out.
                remote.sign_out().await.map_err(|e|e.code)?;
                remote.retire();
            }
        }
        #[cfg(feature = "shared-execution")]
        self.0.shared.drain().await;
                self.0.allocations.drain().await;
        // Keep both handles until the original drain succeeds. Cancellation or
        // an unknown process outcome must not turn the next call into success.
        let mut native = self.0.native.lock().await;
        let registered = self
            .0
            .native_retirement
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if let Some(owner) = native.as_ref().cloned().or(registered) {
            self.close_native_owner(&owner).await?;
        }
        native.take();
        self.0
            .native_retirement
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        Ok(())
    }

    pub(super) async fn suspend(&self) -> Result<(), String> {
        self.finish_close().await
    }

    pub(super) async fn shutdown_checked(&self) -> Result<(), String> {
        let durable = self.revoke_resumption();
        let cleanup = self.finish_close().await;
        durable.and(cleanup)
    }

    #[cfg(test)]
    pub(super) async fn shutdown(&self) {
        if self.shutdown_checked().await.is_err() {
            makepad_widgets::warning!("Native owner logout requires recovery");
        }
    }

    async fn close_current(logout: Option<&SessionPin>) -> Result<(), String> {
        let service = CURRENT
            .lock()
            .map_err(|_| "native_owner_unavailable")?
            .clone();
        if let Some(service) = service {
            if let Some(pin) = logout {
                Self::check_logout(pin)?;
                service.check_owner_session()?;
                service.shutdown_checked().await?;
            } else {
                service.suspend().await?;
            }
            let mut current = CURRENT.lock().map_err(|_| "native_owner_unavailable")?;
            if current
                .as_ref()
                .is_some_and(|other| Arc::ptr_eq(&service.0, &other.0))
            {
                current.take();
            }
        } else if let Some(pin) = logout {
            Self::revoke_for_logout(pin)?;
            if let Some(home) = Self::daemon_home_for(pin.origin(), pin.owner().as_str())? {
                let remote = ::hagency::daemon::bridge::ControllerClient::new(
                    home, pin.owner().to_string(), pin.origin().to_owned(), pin.epoch() + 1,
                );
                remote.sign_out().await.map_err(|e| e.code)?;
                remote.retire();
            }
        }
        Ok(())
    }

    pub async fn suspend_current() -> Result<(), String> {
        Self::close_current(None).await
    }
    pub(crate) async fn stop_for_logout(pin: &SessionPin) -> Result<(), String> {
        Self::close_current(Some(pin)).await
    }
}
