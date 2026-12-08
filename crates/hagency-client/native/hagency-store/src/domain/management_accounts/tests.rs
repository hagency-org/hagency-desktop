use super::*;

#[test]
fn account_inventory_old_bindings_are_private_stable_and_leave_out_retired_folder_pools(){
    let root=tempfile::tempdir().unwrap();let path=root.path().join("first");let profile="a".repeat(64);
    let mut db=DomainRepository::open_managed(&path,&profile).unwrap();
    let seat=Seat{id:"old-private-seat".into(),declaration:None};db.put_seat(&seat).unwrap();
    let resource=|preset:&str|serde_json::from_value::<Resource>(json!({"presetId":preset,"seatId":seat.id,"framework":"codex","model":"gpt-5.6-sol","reasoning":"medium","published":false})).unwrap();
    let old=resource("old");let managed=resource("managed");db.put_resource(&old).unwrap();db.put_resource(&managed).unwrap();
    // A pool bound to a retired sign-in folder: neither listed nor counted.
    let folder=format!("account_{}","0".repeat(32));
    db.db.execute("INSERT INTO managed_accounts(id,ordinal,generation,state) VALUES(?1,1,1,'uncertain')",[&folder]).unwrap();
    db.db.execute("INSERT INTO resource_accounts VALUES(?1,?2,1)",params![managed.preset_id,folder]).unwrap();
    let before=db.db.total_changes();
    let page=db.management_account_inventory(None,Default::default()).unwrap();assert_eq!(page.accounts.len(),1);
    let bound=&page.accounts[0];assert_eq!(bound.kind,"resource_binding");let id=bound.id.clone();assert_eq!(bound.resource_count,1);assert_eq!(bound.readiness,"unknown");
    assert!(!serde_json::to_string(&page).unwrap().contains(&seat.id));
    let members=db.management_account_inventory(None,AccountInventoryQuery{id:Some(id.clone()),after:None}).unwrap();assert_eq!(members.resources.len(),1);assert_eq!(members.resources[0].id,old.id());
    assert_eq!(db.db.total_changes(),before);
    drop(db);let db=DomainRepository::open_managed(&path,&profile).unwrap();assert!(db.management_account_inventory(None,AccountInventoryQuery{id:Some(id.clone()),after:None}).is_ok());
    let mut other=DomainRepository::open_managed(&root.path().join("second"),&"b".repeat(64)).unwrap();other.put_seat(&seat).unwrap();other.put_resource(&old).unwrap();
    assert!(matches!(other.management_account_inventory(None,AccountInventoryQuery{id:Some(id),after:None}),Err(Error::NotFound)));
}
