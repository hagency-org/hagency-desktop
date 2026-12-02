//! Native provider observation for a local edit.
use super::*;

/// This proof cannot be constructed from serialized data.
pub struct ResourceEditBinding {
    binding: VerifiedOwnerResourceBinding,
}
impl ResourceEditBinding {
    pub fn new(binding: VerifiedOwnerResourceBinding) -> Result<Self, Error> {
        binding.check()?;
        Ok(Self { binding })
    }
    pub(super) fn expires(&self) -> Instant {
        self.binding.expires
    }
    pub(super) fn check_on(
        &self,
        db: &Connection,
        registry: &str,
        profile: &ProfileAuthority,
        id: &str,
        revision: &str,
    ) -> Result<(), Error> {
        if self.binding.profile.digest != profile.digest
            || self.binding.profile.account != profile.account
            || self.binding.resource_id != id
            || self.binding.resource_revision != revision
        {
            return Err(Error::LocalAuthority);
        }
        self.binding.check_canonical(db, registry)?;
        crate::domain::accounts::check_resource(db, &read_resource(db, id)?)
    }
    // The immediate transaction already pins DB identity. After changing the
    // resource revision, check live authority.
    pub(super) fn check_live(&self) -> Result<(), Error> {
        self.binding.check()
    }
}
