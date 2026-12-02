//! Additional configurations share their source's actual account and seat. A
//! source bound to a retired sign-in folder is refused, as everywhere.
//! Published/offered sources remain valid: no source amendment is performed.
use super::*;
use crate::{CeilingChange, ProfileChange, ResourceConfigurationResult, resource_publication_revision};
use crate::management::{CommandReceipt, CreateResourceConfiguration};

impl CurrentManagementStore {
    pub(crate) async fn recover_resource_configuration(
        &self,
        profile: &ProfileAuthority,
        source: String,
        receipt: CommandReceipt,
    ) -> Result<Option<ResourceConfigurationResult>, Error> {
        self.check(profile)?;
        let backing = self.clone();
        let authority = profile.clone();
        let result = self
            .registry
            .0
            .store
            .call(4096, move |db| {
                backing.check(&authority)?;
                let tx = db.db.unchecked_transaction()?;
                authorize_resource(&tx, &authority, &source)?;
                let result = receipt.lookup(&tx)?;
                backing.check(&authority)?;
                tx.commit()?;
                Ok(result)
            })
            .await?;
        self.check(profile)?;
        Ok(result)
    }

    pub(crate) async fn create_resource_configuration(
        &self,
        profile: &ProfileAuthority,
        input: CreateResourceConfiguration,
        receipt: CommandReceipt,
        confirmed_until: Instant,
    ) -> Result<ResourceConfigurationResult, Error> {
        self.check(profile)?;
        input.validate()?;
        let backing = self.clone();
        let authority = profile.clone();
        let (result, replayed) = self.registry.0.store.call(16 * 1024, move |db| {
            backing.check(&authority)?;
            let tx = db.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            backing.check(&authority)?;
            authorize_resource(&tx, &authority, &input.source_resource_id)?;
            if let Some(result) = receipt.lookup(&tx)? {
                backing.check(&authority)?;
                return Ok((result, true));
            }
            let occupied: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM owner_resource_receipts WHERE command_id=?1)",
                [&input.command_id], |r| r.get(0),
            )?;
            if occupied { return Err(Error::Conflict); }
            if Instant::now() >= confirmed_until { return Err(Error::LocalAuthority); }
            let source = read_resource(&tx, &input.source_resource_id)?;
            if resource_publication_revision(&source)? != input.expected_revision { return Err(Error::ResourceConfigurationSourceChanged); }
            crate::domain::accounts::check_resource(&tx, &source)?;
            let mut resource = source.clone();
            if let Some(policy) = input.execution_policy {
                policy.validate_for(&resource.framework)?;
                resource.execution_policy = Some(policy);
            }
            if let ProfileChange::Select { model, reasoning } = &input.profile {
                resource.model = model.clone();
                resource.reasoning = reasoning.clone();
            }
            if !hagency_core::qualification::configuration_choices(&source.profile())?.iter()
                .any(|choice| choice.model == resource.model && choice.reasoning == resource.reasoning)
            { return Err(Error::Unqualified); }
            match input.ceiling {
                // A copy starts from the maximum in force, including an amendment.
                CeilingChange::Preserve {} => {
                    resource.ceiling = crate::domain::resource_ceiling::effective_ceiling(&tx, &source)?
                }
                CeilingChange::Clear {} => resource.ceiling = None,
                CeilingChange::Monthly { tokens } => resource.ceiling = Some(serde_json::from_value(
                    json!({"tokens":tokens,"period":"monthly"}),
                )?),
            }
            let mut bytes = [0u8; 16];
            getrandom::fill(&mut bytes).map_err(|_| Error::Unavailable)?;
            resource.preset_id = format!("preset_{}", bytes.iter().map(|b| format!("{b:02x}")).collect::<String>());
            // Original POST /api/resources publishes the local configuration;
            // this flag is not server admission, delegation or remote capacity.
            let resource = prepare_resource_write(&tx, &resource, Some(true), true)?;
            crate::domain::accounts::check_resource(&tx, &resource)?;
            write_resource_configuration(&tx, &resource, true)?;
            // Only the current profile gains the new resource. Source access,
            // provider identity, account quota and existing grants stay intact.
            tx.execute("INSERT INTO owner_resource_grants(profile,resource_id,revision,active) VALUES(?1,?2,1,1)",
                params![authority.digest, resource.id()])?;
            tx.execute("UPDATE owner_resource_identity SET revision=revision+1 WHERE singleton=1", [])?;
            let ledger_revision = tx.query_row("SELECT revision FROM owner_resource_identity WHERE singleton=1", [], |r| r.get(0))?;
            let owner_receipt = OwnerResourceReceipt {
                command_id: input.command_id.clone(), registry_id: backing.registry.id().into(),
                resource_id: resource.id(), grant_revision: 1, ledger_revision, active: true,
            };
            let digest = canonical::digest(&json!({"operation":"resource.create_configuration","registry":backing.registry.id(),"profile":authority.digest,"input":input}))?;
            bounded_row(&tx, "owner_resource_receipts", "command_id", &input.command_id, 100_000)?;
            tx.execute("INSERT INTO owner_resource_receipts(command_id,digest,result) VALUES(?1,?2,?3)",
                params![input.command_id, digest, serde_json::to_string(&owner_receipt)?])?;
            provenance::created(&tx, &owner_receipt, &digest, &authority.digest)?;
            let result = ResourceConfigurationResult {
                resource_id: resource.id(), revision: resource_publication_revision(&resource)?, published: true,
                ceiling_amendment: None,
            };
            receipt.record(&tx, &result)?;
            crate::domain::accounts::check_resource(&tx, &source)?;
            crate::domain::accounts::check_resource(&tx, &resource)?;
            backing.check(&authority)?;
            if Instant::now() >= confirmed_until { return Err(Error::LocalAuthority); }
            tx.commit()?;
            Ok((result, false))
        }).await?;
        self.check(profile).map_err(|_| Error::OutcomeUnknown)?;
        if !replayed && Instant::now() >= confirmed_until {
            return Err(Error::OutcomeUnknown);
        }
        Ok(result)
    }
}
