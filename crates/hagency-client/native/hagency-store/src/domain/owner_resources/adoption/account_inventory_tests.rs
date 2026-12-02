use super::*;
use crate::management::{AccountInventoryQuery, HostContext, Permission, Session};

#[tokio::test]
async fn account_inventory_canonical_scope_pagination_and_revoked_visibility() {
    let f = fixture().await;
    let backing = resource_name_tests::active(&f).await;
    let ctx = HostContext::new(
        f.profile.account.clone(),
        1,
        "a".repeat(64),
        1,
        "account_device".into(),
        1,
    )
    .unwrap();
    let session = Session::new_current(
        backing.clone(),
        ctx.clone(),
        [Permission::ReadAccounts],
        Instant::now() + Duration::from_secs(60),
    )
    .unwrap();
    let first = session
        .account_inventory(&ctx, AccountInventoryQuery::default())
        .await
        .unwrap();
    assert_eq!(first.accounts.len(), 1);
    let account = &first.accounts[0];
    assert_eq!(account.kind, "resource_binding");
    assert_eq!(account.state, "linked");
    assert_eq!(account.readiness, "unknown");
    assert_eq!(account.resource_count, 1);
    assert!(account.revision.is_none());
    let id = account.id.clone();
    let profile = f.profile.digest.clone();
    let original = f.resource.id();
    let secret = f
        .registry
        .0
        .store
        .call(1024, move |db| {
            let mut resource = db.resource_configuration(&original)?;
            let secret = resource.seat_id.clone();
            for n in 0..18 {
                resource.preset_id = format!("account_visible_{n:02}");
                db.put_resource(&resource)?;
                db.db.execute(
                    "INSERT INTO owner_resource_grants VALUES(?1,?2,1,1)",
                    params![profile, resource.id()],
                )?;
            }
            resource.preset_id = "account_hidden".into();
            db.put_resource(&resource)?;
            db.db.execute(
                "INSERT INTO owner_resource_grants VALUES(?1,?2,1,1)",
                params!["d".repeat(64), resource.id()],
            )?;
            Ok(secret)
        })
        .await
        .unwrap();
    let a = session
        .account_inventory(
            &ctx,
            AccountInventoryQuery {
                id: Some(id.clone()),
                after: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(a.account.as_ref().unwrap().resource_count, 19);
    assert_eq!(a.resources.len(), 16);
    let encoded = serde_json::to_string(&a).unwrap();
    assert!(!encoded.contains(&secret));
    assert!(!encoded.contains("account_hidden"));
    assert!(!encoded.contains("provider_digest"));
    let b = session
        .account_inventory(
            &ctx,
            AccountInventoryQuery {
                id: Some(id.clone()),
                after: a.next_after,
            },
        )
        .await
        .unwrap();
    assert_eq!(b.resources.len(), 3);
    assert!(b.next_after.is_none());
    let mut ids = a
        .resources
        .iter()
        .chain(&b.resources)
        .map(|r| r.id.clone())
        .collect::<Vec<_>>();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 19);
    let wrong = HostContext::new(
        "@other:a.test".into(),
        1,
        "a".repeat(64),
        1,
        "account_device".into(),
        1,
    )
    .unwrap();
    assert!(
        session
            .account_inventory(&wrong, AccountInventoryQuery::default())
            .await
            .is_err()
    );
    let denied = Session::new_current(
        backing,
        ctx.clone(),
        [Permission::ReadProviders],
        Instant::now() + Duration::from_secs(60),
    )
    .unwrap();
    assert!(
        denied
            .account_inventory(&ctx, AccountInventoryQuery::default())
            .await
            .is_err()
    );
    let profile = f.profile.digest.clone();
    f.registry
        .0
        .store
        .call(1024, move |db| {
            db.db.execute(
                "UPDATE owner_resource_grants SET active=0 WHERE profile=?1",
                [profile],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    assert!(
        session
            .account_inventory(&ctx, AccountInventoryQuery::default())
            .await
            .unwrap()
            .accounts
            .is_empty()
    );
    assert!(matches!(
        session
            .account_inventory(
                &ctx,
                AccountInventoryQuery {
                    id: Some(id),
                    after: None
                }
            )
            .await,
        Err(Error::NotFound)
    ));
    f.registry.shutdown().await.unwrap();
}

#[tokio::test]
async fn account_inventory_leaves_out_retired_folder_pools_and_scopes_recorded_identity() {
    let f = fixture().await;
    let _backing = resource_name_tests::active(&f).await;
    let profile = f.profile.digest.clone();
    let resource_id = f.resource.id();
    f.registry.0.store.call(4096, move |db| {
        let initial = db.management_account_inventory(Some(&profile), Default::default())?;
        let binding = initial.accounts[0].id.clone();
        let identity = initial.accounts[0].identity_key.clone().expect("verified fixture identity");
        // A pool bound to a retired sign-in folder is neither listed nor counted.
        db.db.execute("INSERT INTO managed_accounts(id,ordinal,generation,state) VALUES('account_folder',1,1,'uncertain')", [])?;
        db.db.execute("INSERT INTO management_account_profiles VALUES('account_folder',?1)", [&profile])?;
        db.db.execute("INSERT INTO owner_resource_namespaces VALUES(?1,'account_folder',1,?2)", params![resource_id, profile])?;
        let before = db.db.total_changes();
        let page = db.management_account_inventory(Some(&profile), Default::default())?;
        assert!(page.accounts.is_empty(), "a retired folder is no account and its pool counts nowhere");
        let old = db.management_account_inventory(Some(&profile), AccountInventoryQuery { id: Some(binding.clone()), after: None })?;
        assert!(old.resources.is_empty());
        assert_eq!(old.account.unwrap().resource_count, 0);
        assert_eq!(before, db.db.total_changes());

        // Another resource on the same provider account is listed once.
        let mut resource = db.resource_configuration(&resource_id)?;
        resource.preset_id = "additional_legacy".into();
        db.put_resource(&resource)?;
        db.db.execute("INSERT INTO owner_resource_grants VALUES(?1,?2,1,1)", params![profile, resource.id()])?;
        let page = db.management_account_inventory(Some(&profile), Default::default())?;
        assert_eq!(page.accounts.len(), 1);
        assert_eq!(page.accounts[0].id, binding);
        assert_eq!(page.accounts[0].identity_key.as_ref(), Some(&identity));
        assert_eq!(page.accounts[0].resource_count, 1);
        let old = db.management_account_inventory(Some(&profile), AccountInventoryQuery { id: Some(binding), after: None })?;
        assert_eq!(old.resources.len(), 1);
        assert_eq!(old.resources[0].id, resource.id());

        // A grant to another profile shows neither the folder nor its pool.
        let other = "d".repeat(64);
        db.db.execute("INSERT INTO owner_resource_grants VALUES(?1,?2,1,1)", params![other, resource_id])?;
        assert!(db.management_account_inventory(Some(&other), Default::default())?.accounts.is_empty());
        assert!(matches!(
            db.management_account_inventory(Some(&other), AccountInventoryQuery { id: Some("account_folder".into()), after: None }),
            Err(Error::NotFound)
        ));
        let encoded = serde_json::to_string(&page)?;
        let private: String = db.db.query_row("SELECT provider_digest FROM owner_resource_accounts LIMIT 1", [], |r| r.get(0))?;
        assert!(!encoded.contains(&private));
        assert!(!encoded.contains(&resource.seat_id));
        Ok(())
    }).await.unwrap();
    f.registry.shutdown().await.unwrap();
}
