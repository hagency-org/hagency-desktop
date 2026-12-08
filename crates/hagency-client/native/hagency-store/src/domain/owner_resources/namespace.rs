//! The owner's choice of account, model, reasoning and monthly amount for a new pool.
use super::*;
use crate::management::AccountModelQuery;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NamespaceEnrollment {
    pub command_id: String,
    pub account: AccountModelQuery,
    pub model: String,
    pub reasoning: Option<String>,
    pub monthly_tokens: u64,
}
impl NamespaceEnrollment {
    pub fn validate(&self) -> Result<(), Error> {
        hagency_core::project::identifier(&self.command_id, 128)?;
        self.account.validate()?;
        if self.model.is_empty()
            || self.model.len() > 256
            || self.model.chars().any(char::is_control)
            || self
                .reasoning
                .as_ref()
                .is_some_and(|v| v.is_empty() || v.len() > 64 || v.chars().any(char::is_control))
            || self.monthly_tokens == 0
            || self.monthly_tokens > JSON_SAFE_MAX
        {
            return Err(InvalidInput("invalid namespace resource selection").into());
        }
        Ok(())
    }
}
impl OwnerResourceRegistry {
    /// Refuses a pool bound to a retired sign-in folder; every other pool runs on
    /// its owner's own sign-in. Rechecks the caller's access and the revision.
    pub async fn check_sign_in(
        &self,
        profile: ProfileAuthority,
        resource: String,
        revision: String,
    ) -> Result<(), Error> {
        profile.check()?;
        hash(&revision)?;
        hagency_core::project::identifier(&resource, 128)?;
        if self.0.closed.load(Ordering::Acquire) {
            return Err(Error::LocalAuthority);
        }
        let registry = self.clone();
        let caller = profile.clone();
        self.0
            .store
            .call(4096, move |db| {
                profile.check()?;
                authorize_resource(&db.db, &profile, &resource)?;
                let definition = read_resource(&db.db, &resource)?;
                if crate::resource_publication_revision(&definition)? != revision {
                    return Err(Error::Conflict);
                }
                crate::domain::accounts::check_resource(&db.db, &definition)?;
                profile.check()?;
                if registry.0.closed.load(Ordering::Acquire) {
                    return Err(Error::LocalAuthority);
                }
                Ok(())
            })
            .await?;
        caller.check()?;
        if self.0.closed.load(Ordering::Acquire) {
            return Err(Error::LocalAuthority);
        }
        Ok(())
    }
}
