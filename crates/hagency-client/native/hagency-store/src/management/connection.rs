//! A fresh native observation of the provider bound to an enrolled resource.
//! This read grants no execution, publication, reservation or allocation rights.
use super::*;

impl Session {
    /// Explicit reconnect/verify against the adopted canonical resource. The
    /// original central command still performs owner/device/generation/CAS
    /// checks; this read never changes a grant, capacity or the legacy fence.
    pub async fn verify_canonical_connection(
        &self,
        context: &HostContext,
        id: String,
        expected_revision: String,
        provider: crate::owner_resources::VerifiedProviderAccount,
        resume: bool,
    ) -> Result<ResourceSummary, Error> {
        let permission = if resume {
            Permission::ResumeConnections
        } else {
            Permission::VerifyConnections
        };
        self.check(context, Permission::ReadResources)?;
        self.check(context, permission)?;
        identifier(&id, 128)?;
        let SessionStore::Current(store) = self.local_store()?;
        let result = store
            .verify_connection(
                &self.current_profile(store)?,
                id,
                expected_revision,
                provider,
            )
            .await?;
        self.check(context, Permission::ReadResources)?;
        self.check(context, permission)?;
        Ok(result)
    }
}

impl Session {
    /// Before the explicit connection operation: refuses a pool bound to a
    /// retired sign-in folder. A resource ID never selects a filesystem path.
    pub async fn check_connection_sign_in(
        &self, context: &HostContext, resource: &ResourceSummary, resume: bool,
    ) -> Result<(), Error> {
        let permission=if resume {Permission::ResumeConnections} else {Permission::VerifyConnections};
        self.check(context, Permission::ReadResources)?;
        self.check(context, permission)?;
        let SessionStore::Current(store) = self.local_store()?;
        store.check_sign_in(&self.current_profile(store)?,resource.id.clone(),resource.revision.clone()).await?;
        self.check(context, permission)
    }
}
