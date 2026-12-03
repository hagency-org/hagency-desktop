//! Native confirmation-sheet host for first-party Hagency inside Rinx.
//!
//! All general pool-first management now runs directly through
//! `crate::hagency::workspace::WorkspaceClient`. This module retains only the
//! session-scoped consent backends for Rinx's trusted native confirmation sheets
//! (grants, ceiling amendment, resource creation/edit, account enrollment,
//! re-authentication, device adoption, and execution review).
use ::hagency::daemon::bridge::ManagementClient as NativeManagement;
use ::hagency::native_owner::{ManagementPackage, ManagementPermission};
use crate::miniapps::{InstanceId, Lease};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

#[cfg(feature = "resource-adoption")]
pub(crate) mod adoption;
pub(crate) mod containers;
pub(crate) mod enrollment;
pub(crate) mod errors;
pub(crate) mod execution;
pub(crate) mod grant_people;
pub(crate) mod grants;
pub(crate) mod local_zone;
pub(crate) mod reauthentication;
pub(crate) mod resource_create;
pub(crate) mod resource_edit;
pub(crate) mod tool_approvals;

struct Inner {
    digest: String,
    identity: InstanceId,
    epoch: u64,
    retired: AtomicBool,
    reauthentication_required: AtomicBool,
    initialising: tokio::sync::Mutex<()>,
    manager: Mutex<Option<Arc<NativeManagement>>>,
    grant_access: Mutex<Option<::hagency::daemon::bridge::OwnerGrantAccess>>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        if let Ok(access) = self.grant_access.get_mut()
            && let Some(access) = access.take()
        {
            access.retire();
        }
        if let Ok(manager) = self.manager.get_mut()
            && let Some(manager) = manager.take()
        {
            manager.retire();
        }
    }
}

#[derive(Clone)]
pub(crate) struct Host(Arc<Inner>);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

fn parse<T: for<'de> Deserialize<'de>>(args: Value) -> Result<T, String> {
    if !args.is_object() || args.to_string().len() > 16 * 1024 {
        return Err("invalid_management_arguments".into());
    }
    serde_json::from_value(args).map_err(|_| "invalid_management_arguments".into())
}

fn value(input: impl serde::Serialize) -> Result<Value, String> {
    serde_json::to_value(input).map_err(|_| "management_response_invalid".into())
}

fn permissions(lease: &Lease) -> Vec<ManagementPermission> {
    use ManagementPermission::*;
    let mut grants = Vec::new();
    for cap in lease.services() {
        grants.extend(match cap.as_str() {
            enrollment::ENROLL => vec![EnrollResources],
            resource_edit::EDIT | resource_create::CREATE => vec![ReadResources, ConfigureResources],
            "hagency.resources.list" | "hagency.resources.get" => vec![ReadResources],
            "hagency.resources.publish" => vec![PublishResources],
            "hagency.connections.list" | "hagency.connections.get" => vec![ReadConnections],
            "hagency.accounts.list" | "hagency.accounts.get" => vec![ReadAccounts],
            "hagency.accounts.models" => vec![ReadAccountModels],
            tool_approvals::LIST | tool_approvals::GET | tool_approvals::OPEN => {
                vec![ReadToolApprovals]
            }
            tool_approvals::GRANTS => vec![InspectToolGrants],
            tool_approvals::REVOKE => vec![RevokeToolGrants],
            _ => Vec::new(),
        });
    }
    grants.sort();
    grants.dedup();
    grants
}

impl Host {
    pub fn new(digest: String, lease: &Lease) -> Result<Self, String> {
        if lease.identity().app != octosense_app_contract::hagency::APP_ID
            || digest.len() != 64
            || !digest
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err("management_package_required".into());
        }
        let host = Self(Arc::new(Inner {
            digest,
            identity: lease.identity().clone(),
            epoch: crate::account_session::epoch(),
            retired: AtomicBool::new(false),
            reauthentication_required: AtomicBool::new(false),
            initialising: Default::default(),
            manager: Default::default(),
            grant_access: Default::default(),
        }));
        host.check(lease)?;
        Ok(host)
    }

    fn check(&self, lease: &Lease) -> Result<String, String> {
        if self.0.retired.load(Ordering::Acquire)
            || self.0.identity != *lease.identity()
            || self.0.epoch != crate::account_session::epoch()
            || crate::sliding_sync::account_changing()
            || crate::sliding_sync::token_expired()
            || crate::logout::logout_state_machine::is_logout_in_progress()
            || crate::account_session::is_closing()
        {
            return Err("management_scope_changed".into());
        }
        let account = crate::sliding_sync::current_user_id()
            .ok_or("matrix_sign_in_required")?
            .to_string();
        lease.check(&account)?;
        Ok(account)
    }

    pub fn retire(&self) {
        self.0.retired.store(true, Ordering::Release);
        if let Ok(mut access) = self.0.grant_access.lock()
            && let Some(access) = access.take()
        {
            access.retire();
        }
        if let Ok(mut manager) = self.0.manager.lock()
            && let Some(manager) = manager.take()
        {
            manager.retire();
        }
    }

    fn cached_manager(&self) -> Result<Option<Arc<NativeManagement>>, String> {
        let mut current = self
            .0
            .manager
            .lock()
            .map_err(|_| "management_unavailable")?;
        if current.as_ref().is_some_and(|manager| manager.is_retired()) {
            drop(current.take());
        }
        Ok(current.clone())
    }

    async fn manager(&self, lease: &Lease) -> Result<Arc<NativeManagement>, String> {
        self.check(lease)?;
        let _initialising = self.0.initialising.lock().await;
        self.check(lease)?;
        if let Some(manager) = self.cached_manager()? {
            return Ok(manager);
        }
        let service = crate::hagency::backend::Service::for_current()?;
        let manager = service
            .management_until(
                ManagementPackage {
                    digest: self.0.digest.clone(),
                    instance: self.0.identity.generation,
                    account_epoch: self.0.epoch + 1,
                    permissions: permissions(lease),
                },
                lease.expires(),
            )
            .await
            .map_err(|error| {
                self.note_reauthentication_error(&error);
                error
            })?;
        self.0
            .reauthentication_required
            .store(false, Ordering::Release);
        #[cfg(feature = "resource-adoption")]
        let grant_access = if lease
            .authorize(&self.0.identity.account, grants::REVIEW_GRANT, None)
            .is_ok()
        {
            match service
                .current_grant_access_until(
                    ManagementPackage {
                        digest: self.0.digest.clone(),
                        instance: self.0.identity.generation,
                        account_epoch: self.0.epoch + 1,
                        permissions: Vec::new(),
                    },
                    lease.expires(),
                )
                .await
            {
                Ok(access) => {
                    if let Err(error) = manager.resources(Default::default()).await {
                        access.retire();
                        manager.retire();
                        return Err(error.code);
                    }
                    Some(access)
                }
                Err(error)
                    if matches!(
                        error.as_str(),
                        "current_profile_required" | "adopted_grant_device_reauthorization_required"
                    ) =>
                {
                    None
                }
                Err(error) => {
                    manager.retire();
                    return Err(error);
                }
            }
        } else {
            None
        };
        let mut current = self
            .0
            .manager
            .lock()
            .map_err(|_| "management_unavailable")?;
        if let Err(error) = self.check(lease) {
            #[cfg(feature = "resource-adoption")]
            if let Some(access) = &grant_access {
                access.retire();
            }
            manager.retire();
            return Err(error);
        }
        if manager.is_retired() {
            #[cfg(feature = "resource-adoption")]
            if let Some(access) = &grant_access {
                access.retire();
            }
            return Err("management_scope_changed".into());
        }
        #[cfg(feature = "resource-adoption")]
        if let Some(access) = grant_access {
            let mut cached = self
                .0
                .grant_access
                .lock()
                .map_err(|_| "management_unavailable")?;
            if let Some(old) = cached.replace(access) {
                old.retire();
            }
        }
        *current = Some(manager.clone());
        Ok(manager)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn removed_resource_services_are_not_dispatchable_or_capabilities() {
        for service in [
            "hagency.providers.list",
            "hagency.providers.connect",
            "hagency.resources.enroll",
            "hagency.resources.configure",
            "hagency.accounts.prepare",
            "hagency.accounts.login",
            "hagency.accounts.retire",
        ] {
            assert!(!octosense_app_contract::hagency::SERVICES.contains(&service));
            assert!(!octosense_app_contract::KNOWN_CAPABILITIES.contains(&service));
        }
    }
}
