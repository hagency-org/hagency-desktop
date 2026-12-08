use super::*;
use crate::management::{
    HostContext, Permission, RenameResource, ResourceLocalName, ResourceNameResult, Session,
};

fn context(f: &Fixture) -> HostContext {
    HostContext::new(
        f.profile.account.clone(),
        1,
        "a".repeat(64),
        1,
        "name_device".into(),
        1,
    )
    .unwrap()
}
fn session(store: CurrentManagementStore, context: HostContext) -> Session {
    Session::new_current(
        store,
        context,
        [Permission::ReadResources, Permission::RenameResources],
        Instant::now() + Duration::from_secs(60),
    )
    .unwrap()
}
pub(super) async fn active(f:&Fixture)->CurrentManagementStore { current_backing(f).await }

fn input(f: &Fixture, command: &str, revision: u64, name: &str) -> RenameResource {
    RenameResource {
        command_id: command.into(),
        resource_id: f.resource.id(),
        expected_name_revision: revision,
        name: name.into(),
        avatar: None,
    }
}
fn with_face(mut input: RenameResource, avatar: &str) -> RenameResource {
    input.avatar = Some(avatar.into());
    input
}
async fn faces(f: &Fixture) -> u64 {
    f.registry.0.store.call(1,|db|Ok(
        db.db.query_row("SELECT count(*) FROM owner_resource_display_avatars",[],|r|r.get(0))?
    )).await.unwrap()
}
async fn counts(f: &Fixture) -> (u64, u64) {
    f.registry.0.store.call(1,|db|Ok((
        db.db.query_row("SELECT count(*) FROM owner_resource_display_names",[],|r|r.get(0))?,
        db.db.query_row("SELECT count(*) FROM management_commands WHERE operation='resource.local_name'",[],|r|r.get(0))?
    ))).await.unwrap()
}
#[tokio::test]
async fn local_resource_name_original_receipt_and_effective_identity_are_separate() {
    let mut f = fixture().await;
    let backing = active(&f).await;
    let ctx = context(&f);
    let s = session(backing.clone(), ctx.clone());
    let canonical = serde_json::to_value(
        f.registry
            .resource(&f.profile, f.resource.id())
            .await
            .unwrap(),
    )
    .unwrap();
    assert!(canonical.get("localName").is_none());
    let first = input(&f, "name_first", 0, "写作资源");
    let result = s.rename_resource(&ctx, first.clone()).await.unwrap();
    assert_eq!(result.local_name.revision, 1);
    let detail = s
        .resource_detail(
            &ctx,
            crate::management::ResourceDetailQuery {
                id: f.resource.id(),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        detail.resource.local_name.as_ref().unwrap().name,
        "写作资源"
    );
    assert!(!detail.editing.allowed);
    let mut projected = serde_json::to_value(detail.resource).unwrap();
    projected.as_object_mut().unwrap().remove("localName");
    assert_eq!(projected, canonical);
    assert_eq!(
        serde_json::to_value(
            f.registry
                .resource(&f.profile, f.resource.id())
                .await
                .unwrap()
        )
        .unwrap(),
        canonical
    );
    let query = crate::management::ResourceQuery {
        after: String::new(),
        limit: 16,
        framework: None,
        capability: None,
        published: None,
    };
    assert_eq!(
        s.resources(&ctx, query).await.unwrap().resources[0]
            .local_name
            .as_ref()
            .unwrap()
            .name,
        "写作资源"
    );
    assert_eq!(
        s.rename_resource(&ctx, input(&f, "name_second", 1, "Research"))
            .await
            .unwrap()
            .local_name
            .revision,
        2
    );
    // A lost reply/original request recovers its exact original result, never
    // overwrites a newer name or fabricates the current projection.
    assert_eq!(
        s.rename_resource(&ctx, first.clone()).await.unwrap(),
        result
    );
    assert_eq!(
        s.resource(&ctx, f.resource.id())
            .await
            .unwrap()
            .local_name
            .unwrap()
            .name,
        "Research"
    );
    let mut changed = first;
    changed.name = "different".into();
    assert!(matches!(
        s.rename_resource(&ctx, changed).await,
        Err(Error::Conflict)
    ));
    assert!(matches!(
        s.rename_resource(&ctx, input(&f, "stale", 1, "Other"))
            .await,
        Err(Error::ResourceNameRevisionChanged)
    ));
    assert_eq!(counts(&f).await, (1, 2));
    assert_eq!(
        s.rename_resource(&ctx, input(&f, "clear", 2, ""))
            .await
            .unwrap()
            .local_name
            .revision,
        3
    );
    assert_eq!(
        s.resource(&ctx, f.resource.id())
            .await
            .unwrap()
            .local_name
            .unwrap()
            .name,
        ""
    );
    s.retire();
    drop(s);
    let fresh = session(backing.clone(), ctx.clone());
    assert_eq!(
        fresh
            .rename_resource(&ctx, input(&f, "name_first", 0, "写作资源"))
            .await
            .unwrap(),
        result
    );
    assert_eq!(
        fresh
            .resource(&ctx, f.resource.id())
            .await
            .unwrap()
            .local_name
            .unwrap()
            .revision,
        3
    );
    fresh.retire();
    drop(fresh);
    backing.shutdown().await.unwrap();
    drop(backing);
    f.registry.shutdown().await.unwrap();
    f.registry = OwnerResourceRegistry::open_root(&f._root.path().join("owner")).unwrap();
    let reopened = current_backing(&f).await;
    let s = session(reopened.clone(), ctx.clone());
    assert_eq!(
        s.rename_resource(&ctx, input(&f, "name_first", 0, "写作资源"))
            .await
            .unwrap(),
        result
    );
    assert_eq!(
        s.resource(&ctx, f.resource.id())
            .await
            .unwrap()
            .local_name
            .unwrap()
            .revision,
        3
    );
    reopened.shutdown().await.unwrap();
    f.registry.shutdown().await.unwrap();
}
#[tokio::test]
async fn local_resource_name_cas_concurrency_rollback_and_scope_checks() {
    let f = fixture().await;
    let backing = active(&f).await;
    let ctx = context(&f);
    let a = session(backing.clone(), ctx.clone());
    let b = session(backing.clone(), ctx.clone());
    let (a_result, b_result) = tokio::join!(
        a.rename_resource(&ctx, input(&f, "concurrent_a", 0, "A")),
        b.rename_resource(&ctx, input(&f, "concurrent_b", 0, "B"))
    );
    assert_eq!(
        usize::from(a_result.is_ok()) + usize::from(b_result.is_ok()),
        1
    );
    assert_eq!(counts(&f).await, (1, 1));
    let badctx = HostContext::new(
        f.profile.account.clone(),
        2,
        "a".repeat(64),
        1,
        "name_device".into(),
        1,
    )
    .unwrap();
    assert!(matches!(
        a.rename_resource(&badctx, input(&f, "wrong_scope", 1, "X"))
            .await,
        Err(Error::LocalAuthority)
    ));
    let readonly = Session::new_current(
        backing.clone(),
        ctx.clone(),
        [Permission::ReadResources],
        Instant::now() + Duration::from_secs(60),
    )
    .unwrap();
    assert!(matches!(
        readonly
            .rename_resource(&ctx, input(&f, "no_permission", 1, "X"))
            .await,
        Err(Error::LocalAuthority)
    ));
    f.registry.0.store.call(1,|db| {db.db.execute_batch("CREATE TRIGGER fail_name_receipt BEFORE INSERT ON management_commands WHEN NEW.operation='resource.local_name' BEGIN SELECT RAISE(ABORT,'fixture rollback'); END;")?;Ok(())}).await.unwrap();
    assert!(
        a.rename_resource(&ctx, input(&f, "rollback", 1, "Rollback"))
            .await
            .is_err()
    );
    assert_eq!(counts(&f).await, (1, 1));
    assert_eq!(
        a.resource(&ctx, f.resource.id())
            .await
            .unwrap()
            .local_name
            .unwrap()
            .revision,
        1
    );
    f.registry
        .0
        .store
        .call(1, |db| {
            db.db.execute_batch("DROP TRIGGER fail_name_receipt")?;
            Ok(())
        })
        .await
        .unwrap();
    let result = a
        .rename_resource(&ctx, input(&f, "rollback", 1, "Recovered"))
        .await
        .unwrap();
    assert_eq!(result.local_name.revision, 2);
    a.retire();
    assert!(matches!(
        a.rename_resource(&ctx, input(&f, "rollback", 1, "Recovered"))
            .await,
        Err(Error::LocalAuthority)
    ));
    backing.shutdown().await.unwrap();
    f.registry.shutdown().await.unwrap();
}
#[tokio::test]
async fn local_resource_name_queued_retirement_has_no_effect() {
    let f = fixture().await;
    let backing = active(&f).await;
    let ctx = context(&f);
    let s = session(backing.clone(), ctx.clone());
    let (started_rx_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let store = f.registry.0.store.clone();
    let blocker = tokio::spawn(async move {
        store
            .call(1, move |_| {
                started_rx_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                Ok(())
            })
            .await
    });
    started_rx.await.unwrap();
    let request = s.rename_resource(&ctx, input(&f, "queued", 0, "No write"));
    tokio::pin!(request);
    tokio::select! {biased; r=&mut request=>panic!("writer unexpectedly finished: {r:?}"), _=tokio::task::yield_now()=>{}}
    s.retire();
    release_tx.send(()).unwrap();
    blocker.await.unwrap().unwrap();
    assert!(request.await.is_err());
    assert_eq!(counts(&f).await, (0, 0));
    backing.shutdown().await.unwrap();
    f.registry.shutdown().await.unwrap();
}
#[test]
fn local_resource_name_input_is_closed_and_bounded() {
    let base = RenameResource {
        command_id: "original".into(),
        resource_id: "resource".into(),
        expected_name_revision: 0,
        name: "中文😀".repeat(20),
        avatar: None,
    };
    assert!(base.validate().is_ok());
    for name in [
        "x".repeat(81),
        " x".into(),
        "x\nvalue".into(),
        "x\u{2028}y".into(),
    ] {
        let mut input = base.clone();
        input.name = name;
        assert!(input.validate().is_err());
    }
    let mut v = serde_json::to_value(base).unwrap();
    v["profile"] = json!("forged");
    assert!(serde_json::from_value::<RenameResource>(v).is_err());
}

#[tokio::test]
async fn local_resource_avatar_is_saved_with_the_name_and_kept_by_a_rename_without_one() {
    let f = fixture().await;
    let backing = active(&f).await;
    let ctx = context(&f);
    let s = session(backing.clone(), ctx.clone());
    // A new pool saves its face with the name it starts with, even an empty one.
    let first = with_face(input(&f, "face_first", 0, ""), "fox");
    let result = s.rename_resource(&ctx, first.clone()).await.unwrap();
    assert_eq!(
        result.local_name,
        ResourceLocalName { name: String::new(), revision: 1, avatar: Some("fox".into()) }
    );
    let saved = s.resource(&ctx, f.resource.id()).await.unwrap().local_name.unwrap();
    assert_eq!(saved.avatar.as_deref(), Some("fox"));
    let query = crate::management::ResourceQuery {
        after: String::new(),
        limit: 16,
        framework: None,
        capability: None,
        published: None,
    };
    let listed = s.resources(&ctx, query).await.unwrap().resources.remove(0);
    assert_eq!(listed.local_name.unwrap().avatar.as_deref(), Some("fox"));
    // A rename without a face keeps it; a new face replaces it.
    let renamed = s
        .rename_resource(&ctx, input(&f, "face_rename", 1, "Research"))
        .await
        .unwrap();
    assert_eq!(renamed.local_name.avatar.as_deref(), Some("fox"));
    s.rename_resource(&ctx, with_face(input(&f, "face_owl", 2, "Research"), "owl"))
        .await
        .unwrap();
    let detail = s
        .resource_detail(
            &ctx,
            crate::management::ResourceDetailQuery {
                id: f.resource.id(),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(detail.resource).unwrap()["localName"],
        json!({"name":"Research","revision":3,"avatar":"owl"})
    );
    // A face needs the current revision too, and a lost reply still recovers
    // its original result without undoing the newer face.
    assert!(matches!(
        s.rename_resource(&ctx, with_face(input(&f, "face_stale", 1, "Research"), "cat"))
            .await,
        Err(Error::ResourceNameRevisionChanged)
    ));
    assert_eq!(s.rename_resource(&ctx, first.clone()).await.unwrap(), result);
    let mut other = first;
    other.avatar = Some("cat".into());
    assert!(matches!(
        s.rename_resource(&ctx, other).await,
        Err(Error::Conflict)
    ));
    let saved = s.resource(&ctx, f.resource.id()).await.unwrap().local_name.unwrap();
    assert_eq!(
        saved,
        ResourceLocalName { name: "Research".into(), revision: 3, avatar: Some("owl".into()) }
    );
    assert_eq!(faces(&f).await, 1);
    s.retire();
    drop(s);
    backing.shutdown().await.unwrap();
    f.registry.shutdown().await.unwrap();
}
#[test]
fn local_resource_avatar_is_a_short_key_and_requests_without_one_are_unchanged() {
    let base = RenameResource {
        command_id: "original".into(),
        resource_id: "resource".into(),
        expected_name_revision: 0,
        name: "Research".into(),
        avatar: Some("t-rex2".into()),
    };
    assert!(base.validate().is_ok());
    let long = "x".repeat(33);
    for avatar in ["", "Fox", "fox face", "fox_1", "狐狸", long.as_str()] {
        let mut input = base.clone();
        input.avatar = Some(avatar.into());
        assert!(input.validate().is_err(), "{avatar:?}");
    }
    // Without a face, a request and its saved result read and write exactly
    // as they did before faces existed.
    let mut plain = base;
    plain.avatar = None;
    assert_eq!(
        serde_json::to_value(&plain).unwrap(),
        json!({"commandId":"original","resourceId":"resource","expectedNameRevision":0,"name":"Research"})
    );
    let before = json!({"resourceId":"resource","localName":{"name":"Research","revision":1}});
    let result: ResourceNameResult = serde_json::from_value(before.clone()).unwrap();
    assert_eq!(result.local_name.avatar, None);
    assert_eq!(serde_json::to_value(&result).unwrap(), before);
}
#[tokio::test]
async fn local_resource_avatars_schema118_keeps_the_names_saved_before_it() {
    let mut f = fixture().await;
    let backing = active(&f).await;
    let ctx = context(&f);
    let s = session(backing.clone(), ctx.clone());
    s.rename_resource(&ctx, input(&f, "before_faces", 0, "写作资源"))
        .await
        .unwrap();
    s.retire();
    drop(s);
    backing.shutdown().await.unwrap();
    drop(backing);
    f.registry.shutdown().await.unwrap();
    // The store as schema 117 left it: a saved name and no faces.
    let path = f._root.path().join("owner/domain.sqlite3");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("DROP TABLE owner_resource_display_avatars;PRAGMA user_version=117;")
        .unwrap();
    drop(db);
    f.registry = OwnerResourceRegistry::open_root(&f._root.path().join("owner")).unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    assert_eq!(
        db.pragma_query_value::<u64, _>(None, "user_version", |r| r.get(0))
            .unwrap(),
        119
    );
    let record: (String, String) = db
        .query_row(
            "SELECT name,sql_sha256 FROM hagency_store_migrations WHERE version=118",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    let sql = include_str!("../../../migrations/120-owner-resource-display-avatars.sql");
    assert_eq!(
        record,
        (
            "120-owner-resource-display-avatars.sql".to_owned(),
            format!("{:x}", <sha2::Sha256 as sha2::Digest>::digest(sql.as_bytes()))
        )
    );
    drop(db);
    let reopened = current_backing(&f).await;
    let s = session(reopened.clone(), ctx.clone());
    assert_eq!(
        s.resource(&ctx, f.resource.id()).await.unwrap().local_name.unwrap(),
        ResourceLocalName { name: "写作资源".into(), revision: 1, avatar: None }
    );
    let faced = s
        .rename_resource(&ctx, with_face(input(&f, "first_face", 1, "写作资源"), "panda"))
        .await
        .unwrap();
    assert_eq!(
        faced.local_name,
        ResourceLocalName { name: "写作资源".into(), revision: 2, avatar: Some("panda".into()) }
    );
    s.retire();
    drop(s);
    reopened.shutdown().await.unwrap();
    f.registry.shutdown().await.unwrap();
}



#[path="operator_task_command_tests.rs"]
mod operator_task_command_tests;
