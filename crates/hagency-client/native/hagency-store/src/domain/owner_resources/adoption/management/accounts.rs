use super::*;
use crate::management::{AccountInventory, AccountInventoryQuery};

impl CurrentManagementStore {
    pub(crate) async fn account_inventory(
        &self,
        profile: &ProfileAuthority,
        query: AccountInventoryQuery,
    ) -> Result<AccountInventory, Error> {
        self.check(profile)?;
        let authority = profile.clone();
        let backing = self.clone();
        let result = self
            .registry
            .0
            .store
            .call(4096, move |db| {
                backing.check(&authority)?;
                let mut result = db.management_account_inventory(Some(&authority.digest), query)?;
                for resource in &mut result.resources {
                    authorize_resource(&db.db, &authority, &resource.id)?;
                    resource.local_name = Some(backing.name_for(&db.db, &resource.id)?);
                }
                backing.check(&authority)?;
                Ok(result)
            })
            .await?;
        self.check(profile)?;
        Ok(result)
    }
}
