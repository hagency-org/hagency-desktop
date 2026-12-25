use super::*;
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[cfg(all(any(target_os = "macos", all(target_os = "linux", not(target_env = "ohos"))), feature = "resource-adoption"))]
#[path = "daemon_handoff_tests.rs"]
mod daemon_handoff_tests;

// The real desktop registration/retirement code and real native owner are used,
// without touching the process-wide SDK account, CURRENT or any saved profile.
struct Directory(PathBuf);
impl Directory {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "hagency-retirement-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        Self(path)
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
// Hosting set-up exists on unix only; see the tests that use this.
#[cfg(unix)]
fn current_profile_process(name: &str) -> Option<Directory> {
    const CASE: &str = "HAGENCY_RETIREMENT_CURRENT_PROFILE_CASE";
    if std::env::var(CASE).as_deref() != Ok(name) {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([name, "--exact", "--nocapture", "--test-threads=1"])
            .env(CASE, name).output().unwrap();
        assert!(output.status.success(), "{} {}",
            String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        return None;
    }
    // Select both the canonical registry and writer authority before opening
    // any owner. This child can never fall back to the installed registry.
    let installation = Directory::new();
    ::hagency::native_owner::initialize_resource_activation_fixture(
        &installation.0.join("installation"),
    ).unwrap();
    Some(installation)
}
struct RevokeBarrier {
    entered: tokio::sync::Notify,
    release: tokio::sync::Notify,
}
struct Fixture {
    _directory: Directory,
    service: Service,
    requests: Arc<AtomicUsize>,
    authorizations: Arc<AtomicUsize>,
    revocations: Arc<AtomicUsize>,
    revoke_barrier: Arc<Mutex<Option<Arc<RevokeBarrier>>>>,
    task: tokio::task::JoinHandle<()>,
}
impl Fixture {
    async fn new() -> Self {
        if ::hagency::native_owner::resource_activation_fixture_root().is_none() {
            ::hagency::test_support::initialize_resource_authority().unwrap();
        }
        let directory = Directory::new();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}/", listener.local_addr().unwrap());
        let owner = "@owner:test".to_string();
        let identity: Arc<str> = serde_json::to_string(&(1u64, 0u64, &origin, &owner))
            .unwrap_or_default()
            .into();
        let service = Service(Arc::new(Inner {
            admission_poll: Default::default(),
            approvals_poll: Default::default(),
            encrypted_approvals: None,
            shared_approvals_unconfigured: Default::default(),
            origin: origin.clone(),
            owner,
            device_id: None,
            epoch: 1,
            client_revision: 0,
            identity,
            explicit_reenrollment: std::sync::atomic::AtomicBool::new(false),
            // A private registry and daemon home: never the user's own.
            locations: crate::hagency::hosting::Locations::at(&directory.0),
            state: Ok(directory.0.join("owner")),
            native: tokio::sync::Mutex::new(None),
            remote: Mutex::new(None),
            local: Default::default(),
            native_retirement: Mutex::new(None),
            current_initialization: Mutex::new(None),
            setup_pending: std::sync::atomic::AtomicBool::new(false),
            activation: Default::default(),
            allocations: Default::default(),
            #[cfg(feature = "shared-execution")]
            shared: Default::default(),
            retired: std::sync::atomic::AtomicBool::new(false),
            logout_requested: std::sync::atomic::AtomicBool::new(false),
            matrix_checked: tokio::sync::Mutex::new(None),
            token_whoami: Mutex::new(None),
            token_whoami_seq: std::sync::atomic::AtomicU64::new(0),
        }));
        let requests = Arc::new(AtomicUsize::new(0));
        let authorizations = Arc::new(AtomicUsize::new(0));
        let count = requests.clone();
        let auth = authorizations.clone();
        let revocations = Arc::new(AtomicUsize::new(0));
        let revoked = revocations.clone();
        let revoke_barrier = Arc::new(Mutex::new(None::<Arc<RevokeBarrier>>));
        let revocation_wait = revoke_barrier.clone();
        let task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let count = count.clone();
                let auth = auth.clone();
                let revoked = revoked.clone();
                let revocation_wait = revocation_wait.clone();
                let origin = origin.clone();
                tokio::spawn(async move {
                    let mut raw = Vec::new();
                    let mut part = [0_u8; 4096];
                    let split = loop {
                        let n = stream.read(&mut part).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        raw.extend_from_slice(&part[..n]);
                        assert!(raw.len() < 32768);
                        if let Some(i) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            break i + 4;
                        }
                    };
                    let head = String::from_utf8_lossy(&raw[..split]).to_string();
                    let len = head
                        .lines()
                        .find_map(|line| {
                            line.split_once(':')
                                .filter(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                                .map(|(_, v)| v.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    while raw.len() < split + len {
                        let n = stream.read(&mut part).await.unwrap();
                        if n == 0 {
                            return;
                        }
                        raw.extend_from_slice(&part[..n]);
                        assert!(raw.len() < 32768);
                    }
                    let path = head
                        .lines()
                        .next()
                        .unwrap()
                        .split_whitespace()
                        .nth(1)
                        .unwrap();
                    count.fetch_add(1, Ordering::AcqRel);
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap()
                        .as_millis() as u64;
                    let value = match path {
                        "/hagency/api/v1/discovery" => {
                            json!({"product":"hagency-server","version":"0.1.0","protocolVersion":3,"capabilities":["pasion-oauth","owner-agent-appservice-v1","global-agent-identity-v2","execution-device-v1","owner-direct-v1"],"homeserver":origin,"issuer":format!("{origin}auth/")})
                        }
                        "/hagency/api/v1/sessions/pasion" => {
                            auth.fetch_add(1, Ordering::AcqRel);
                            json!({"token":"a".repeat(64),"userId":"uid","mxid":"@owner:test","validUntilMs":now+30000})
                        }
                        "/hagency/api/v1/identity" => {
                            json!({"userId":"uid","mxid":"@owner:test","issuer":format!("{origin}auth/"),"subject":"subject","clientId":"sdk-client","validUntilMs":now+30000})
                        }
                        "/hagency/api/v1/devices" => {
                            json!({"deviceId":"fixture-device","token":"b".repeat(64),"generation":1,"validUntilMs":now+30000})
                        }
                        "/hagency/api/v1/devices/current" => {
                            json!({"userId":"uid","mxid":"@owner:test","subject":"subject","clientId":"sdk-client","issuer":format!("{origin}auth/"),"deviceId":"fixture-device","generation":1,"validUntilMs":now+30000})
                        }
                        "/hagency/api/v1/sessions/current/renew" => {
                            json!({"validUntilMs":now+30000})
                        }
                        "/hagency/api/v1/sessions/current" => {
                            if head.starts_with("DELETE ") {
                                revoked.fetch_add(1, Ordering::AcqRel);
                                let barrier = revocation_wait.lock().unwrap().take();
                                if let Some(barrier) = barrier {
                                    barrier.entered.notify_one();
                                    barrier.release.notified().await;
                                }
                            }
                            json!({})
                        }
                        _ => panic!("unexpected native initialization route"),
                    };
                    let body = value.to_string();
                    let _=stream.write_all(format!("HTTP/1.1 200 Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await;
                });
            }
        });
        Self {
            _directory: directory,
            service,
            requests,
            authorizations,
            revocations,
            revoke_barrier,
            task,
        }
    }
    async fn open(&self, source: Arc<dyn MatrixTokenSource>) -> Result<NativeOwner, NativeError> {
        let service = &self.service;
        NativeOwner::open_with_matrix_guarded(
            service.root().unwrap(),
            &service.0.origin,
            &service.0.owner,
            source,
            |owner| {
                service
                    .register_native_owner(owner)
                    .map_err(|code| source_error(&code))
            },
        )
        .await
    }
    #[cfg(unix)]
    async fn open_current_profile(&self) -> NativeOwner {
        use ::hagency::native_owner::{ManagementPackage, ManagementPermission};
        let source = Source::normal(&self.service);
        let owner = self.open(source.clone()).await.unwrap();
        let package = || ManagementPackage {
            digest: "f".repeat(64), instance: 1, account_epoch: 1,
            permissions: vec![ManagementPermission::ReadResources, ManagementPermission::PrepareSourceQuiescence],
        };
        // Explicit setup of this isolated profile creates no provider or quota.
        let review = owner.review_device_setup(package(), None).await.unwrap();
        let selection = owner.confirm_device_setup(review, package(), || true).await.unwrap();
        owner.suspend().await.unwrap();
        self.service.0.native_retirement.lock().unwrap().take();
        drop(owner);
        let service = &self.service;
        selection.open_with_matrix_guarded(
            service.root().unwrap(), &service.0.origin, &service.0.owner, source,
            |owner| service.register_native_owner(owner).map_err(|code| source_error(&code)),
        ).await.unwrap()
    }
    async fn stop(self) {
        self.service.shutdown().await;
        let owner = self.service.0.native_retirement.lock().unwrap().take();
        if let Some(owner) = owner {
            owner.shutdown().await;
        }
        self.task.abort();
    }
}
struct Source {
    service: Weak<Inner>,
    calls: AtomicUsize,
    entered: Option<Arc<tokio::sync::Notify>>,
    release: Option<Arc<tokio::sync::Notify>>,
    unavailable: bool,
}
impl Source {
    fn normal(service: &Service) -> Arc<Self> {
        Arc::new(Self {
            service: Arc::downgrade(&service.0),
            calls: AtomicUsize::new(0),
            entered: None,
            release: None,
            unavailable: false,
        })
    }
}
impl MatrixTokenSource for Source {
    fn access_token(
        &self,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<MatrixAccessToken, NativeError>> + Send + '_>,
    > {
        Box::pin(async {
            if self.calls.fetch_add(1, Ordering::AcqRel) == 0 {
                if let Some(entered) = &self.entered {
                    entered.notify_one();
                }
                if let Some(release) = &self.release {
                    release.notified().await;
                }
            }
            if self
                .service
                .upgrade()
                .is_none_or(|s| s.retired.load(Ordering::Acquire))
            {
                return Err(source_error("matrix_account_changed"));
            }
            if self.unavailable {
                return Err(source_error("matrix_authorization_unavailable"));
            }
            Ok(MatrixAccessToken {
                access_token: "synthetic-sdk-token".into(),
                client_id: "sdk-client".into(),
            })
        })
    }
}

#[tokio::test]
async fn retired_desktop_cannot_reuse_explicit_signin_permission() {
    let f = Fixture::new().await;
    f.service
        .0
        .explicit_reenrollment
        .store(true, Ordering::Release);
    let source = SdkTokens(Arc::downgrade(&f.service.0), Mutex::new(None));
    f.service.retire();
    assert!(!source.permits_explicit_reenrollment());
    assert!(!source.consume_explicit_reenrollment());
    assert_eq!(f.authorizations.load(Ordering::Acquire), 0);
    f.stop().await;
}

#[test]
fn dropped_desktop_cannot_authorize_native_reenrollment() {
    let source = SdkTokens(Weak::new(), Mutex::new(None));
    assert!(!source.permits_explicit_reenrollment());
    assert!(!source.consume_explicit_reenrollment());
}

#[tokio::test]
async fn desktop_retirement_before_initialization_rejects_without_sdk_or_http() {
    let f = Fixture::new().await;
    let source = Source::normal(&f.service);
    f.service.retire();
    assert_eq!(
        f.open(source.clone()).await.err().unwrap().code,
        "matrix_account_changed"
    );
    assert_eq!(source.calls.load(Ordering::Acquire), 0);
    assert_eq!(f.requests.load(Ordering::Acquire), 0);
    assert!(f.service.0.native_retirement.lock().unwrap().is_none());
    f.stop().await;
}

#[tokio::test]
async fn desktop_retirement_during_initialization_does_not_wait_for_async_native_lock() {
    let f = Fixture::new().await;
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let source = Arc::new(Source {
        service: Arc::downgrade(&f.service.0),
        calls: AtomicUsize::new(0),
        entered: Some(entered.clone()),
        release: Some(release.clone()),
        unavailable: false,
    });
    let async_lock = f.service.0.native.lock().await;
    let mut opening = Box::pin(f.open(source));
    tokio::select! {biased; result=&mut opening=>panic!("initializer unexpectedly completed: {:?}",result.err()), _=entered.notified()=>{}}
    assert!(f.service.0.native_retirement.lock().unwrap().is_some());
    f.service.retire();
    release.notify_one();
    assert_eq!(opening.await.err().unwrap().code, "matrix_account_changed");
    assert_eq!(f.authorizations.load(Ordering::Acquire), 0);
    let retained = f
        .service
        .0
        .native_retirement
        .lock()
        .unwrap()
        .clone()
        .unwrap();
    assert!(retained.identity().await.is_err());
    drop(async_lock);
    f.stop().await;
}

#[cfg(unix)]
#[tokio::test]
async fn desktop_retirement_revokes_already_issued_native_management_before_cleanup() {
    let Some(_installation) = current_profile_process(
        "hagency::backend::retirement_tests::desktop_retirement_revokes_already_issued_native_management_before_cleanup",
    ) else { return; };
    let f = Fixture::new().await;
    let owner = f.open_current_profile().await;
    let manager = owner
        .management(::hagency::native_owner::ManagementPackage {
            digest: "c".repeat(64),
            instance: 1,
            account_epoch: 1,
            permissions: vec![::hagency::native_owner::ManagementPermission::ReadResources],
        })
        .await
        .unwrap();
    manager.resources(Default::default()).await.unwrap();
    let async_lock = f.service.0.native.lock().await;
    f.service.retire();
    assert!(owner.identity().await.is_err());
    assert!(manager.resources(Default::default()).await.is_err());
    assert!(f.service.register_native_owner(&owner).is_err());
    drop(async_lock);
    owner.shutdown().await;
    f.stop().await;
}

// The owner resource ledger is not qualified on Windows in this release, so
// management opens there for server administration only and hosting set-up is
// refused. Retirement must still revoke that manager and the owner it came
// from: neither may stay authorized or registered after logout.
#[cfg(not(unix))]
#[tokio::test]
async fn desktop_retirement_revokes_server_management_where_resources_are_unavailable() {
    let f = Fixture::new().await;
    let owner = f.open(Source::normal(&f.service)).await.unwrap();
    let manager = owner
        .management(::hagency::native_owner::ManagementPackage {
            digest: "c".repeat(64),
            instance: 1,
            account_epoch: 1,
            permissions: vec![::hagency::native_owner::ManagementPermission::ReadResources],
        })
        .await
        .unwrap();
    assert!(!manager.is_retired());
    let async_lock = f.service.0.native.lock().await;
    f.service.retire();
    assert!(owner.identity().await.is_err());
    assert!(manager.is_retired());
    assert!(manager.resources(Default::default()).await.is_err());
    assert!(f.service.register_native_owner(&owner).is_err());
    drop(async_lock);
    owner.shutdown().await;
    f.stop().await;
}

#[tokio::test]
async fn desktop_failed_initialization_cannot_reuse_its_retired_owner_on_retry() {
    let f = Fixture::new().await;
    let source = Arc::new(Source {
        service: Arc::downgrade(&f.service.0),
        calls: AtomicUsize::new(0),
        entered: None,
        release: None,
        unavailable: true,
    });
    assert!(f.open(source).await.is_err());
    let failed = f
        .service
        .0
        .native_retirement
        .lock()
        .unwrap()
        .clone()
        .unwrap();
    assert!(failed.identity().await.is_err());
    // The failed constructor has already shut down. Desktop must discard its
    // registration before a retry can reacquire the exclusive owner state.
    drop(failed);
    let native_lock = f.service.0.native.lock().await;
    f.service.cleanup_unpublished_native_owner().await.unwrap();
    assert!(f.service.0.native_retirement.lock().unwrap().is_none());
    let good = f.open(Source::normal(&f.service)).await.unwrap();
    drop(native_lock);
    assert!(good.identity().await.is_ok());
    f.service.retire();
    assert!(good.identity().await.is_err());
    good.shutdown().await;
    f.stop().await;
}

#[tokio::test]
async fn desktop_retirement_cleans_up_cancelled_registered_but_unpublished_owner() {
    let f = Fixture::new().await;
    let ready = Arc::new(tokio::sync::Notify::new());
    let signal = ready.clone();
    let mut initializing = Box::pin(async {
        let mut slot = f.service.0.native.lock().await;
        let owner = f.open(Source::normal(&f.service)).await.unwrap();
        // Same interval as runtime restoration: constructor has registered and
        // authorized the owner, but the async slot has not published it yet.
        signal.notify_one();
        std::future::pending::<()>().await;
        *slot = Some(owner);
    });
    tokio::select! {biased; _=&mut initializing=>panic!("initializer unexpectedly returned"), _=ready.notified()=>{}}
    drop(initializing);
    assert!(f.service.0.native.lock().await.is_none());
    let retained = f
        .service
        .0
        .native_retirement
        .lock()
        .unwrap()
        .clone()
        .unwrap();
    assert!(retained.identity().await.is_ok());
    assert_eq!(f.authorizations.load(Ordering::Acquire), 1);
    assert_eq!(f.revocations.load(Ordering::Acquire), 0);
    f.service.shutdown().await;
    assert!(f.service.0.native_retirement.lock().unwrap().is_none());
    assert!(retained.identity().await.is_err());
    assert_eq!(f.revocations.load(Ordering::Acquire), 1);
    f.stop().await;
}

#[tokio::test]
async fn desktop_cancelled_initialization_can_retry_in_same_service() {
    let f = Fixture::new().await;
    let ready = Arc::new(tokio::sync::Notify::new());
    let signal = ready.clone();
    let mut initializing = Box::pin(async {
        let mut slot = f.service.0.native.lock().await;
        let owner = f.open(Source::normal(&f.service)).await.unwrap();
        signal.notify_one();
        std::future::pending::<()>().await;
        *slot = Some(owner);
    });
    tokio::select! {biased; _=&mut initializing=>panic!("initializer unexpectedly returned"), _=ready.notified()=>{}}
    drop(initializing);
    let native_lock = f.service.0.native.lock().await;
    assert!(native_lock.is_none());
    assert_eq!(f.authorizations.load(Ordering::Acquire), 1);
    f.service.cleanup_unpublished_native_owner().await.unwrap();
    assert!(f.service.0.native_retirement.lock().unwrap().is_none());
    assert_eq!(f.revocations.load(Ordering::Acquire), 0);
    assert!(!f.service.0.retired.load(Ordering::Acquire));
    let good = f.open(Source::normal(&f.service)).await.unwrap();
    assert!(good.identity().await.is_ok());
    assert_eq!(f.authorizations.load(Ordering::Acquire), 1);
    drop(native_lock);
    good.shutdown().await;
    f.stop().await;
}

#[tokio::test]
async fn desktop_concurrent_shutdown_keeps_cleanup_custody_after_first_is_cancelled() {
    let f = Fixture::new().await;
    let owner = f.open(Source::normal(&f.service)).await.unwrap();
    *f.service.0.native.lock().await = Some(owner.clone());
    let barrier = Arc::new(RevokeBarrier {
        entered: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
    });
    *f.revoke_barrier.lock().unwrap() = Some(barrier.clone());
    let mut first = Box::pin(f.service.shutdown());
    tokio::select! {biased; _=&mut first=>panic!("first shutdown returned before revoke"), _=barrier.entered.notified()=>{}}
    assert!(owner.identity().await.is_err());
    let mut second = Box::pin(f.service.shutdown());
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(50), &mut second)
            .await
            .is_err(),
        "concurrent shutdown returned while the first still owned cleanup"
    );
    drop(first);
    barrier.release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(3), second)
        .await
        .unwrap();
    assert!(f.service.0.native.lock().await.is_none());
    assert!(f.service.0.native_retirement.lock().unwrap().is_none());
    assert!(
        f.revocations.load(Ordering::Acquire) >= 2,
        "canceled revocation must be retried from retained native custody"
    );
    let pending: serde_json::Value = serde_json::from_slice(
        &std::fs::read(f.service.root().unwrap().join("server-login-revocations.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(pending, json!([]));
    f.stop().await;
}

/// Synthetic owner for native host-cache tests; it uses the same real HTTP
/// authorization fixture but intentionally never enters Service's owner slots.
/// Shut down and drop all detached owners/managers before calling stop().
pub(crate) struct NativeFixture(Fixture);

// Cache eviction releases local ownership; it does not reverse an explicit
// logout. Model a separate successful SDK sign-in with a one-use permission.
struct FreshFixtureSignIn {
    source: Arc<Source>,
    available: std::sync::atomic::AtomicBool,
}
impl MatrixTokenSource for FreshFixtureSignIn {
    fn permits_explicit_reenrollment(&self) -> bool {
        self.source.service.upgrade().is_some_and(|service| {
            !service.retired.load(Ordering::Acquire) && self.available.load(Ordering::Acquire)
        })
    }
    fn consume_explicit_reenrollment(&self) -> bool {
        self.source.service.upgrade().is_some_and(|service| {
            !service.retired.load(Ordering::Acquire) && self.available.swap(false, Ordering::AcqRel)
        })
    }
    fn access_token(
        &self,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<MatrixAccessToken, NativeError>> + Send + '_>,
    > {
        self.source.access_token()
    }
}
impl NativeFixture {
    pub(crate) async fn new() -> Self {
        Self(Fixture::new().await)
    }
    pub(crate) async fn open_detached(&self) -> Result<NativeOwner, NativeError> {
        NativeOwner::open_with_matrix(
            self.0.service.root().unwrap(),
            &self.0.service.0.origin,
            &self.0.service.0.owner,
            Source::normal(&self.0.service),
        )
        .await
    }
    pub(crate) async fn open_after_explicit_signin(&self) -> Result<NativeOwner, NativeError> {
        let source = Arc::new(FreshFixtureSignIn {
            source: Source::normal(&self.0.service),
            available: std::sync::atomic::AtomicBool::new(true),
        });
        let owner = NativeOwner::open_with_matrix(
            self.0.service.root().unwrap(),
            &self.0.service.0.origin,
            &self.0.service.0.owner,
            source.clone(),
        )
        .await?;
        assert!(!source.permits_explicit_reenrollment());
        assert!(!source.consume_explicit_reenrollment());
        Ok(owner)
    }
    pub(crate) async fn stop(self) {
        self.0.stop().await;
    }
}

#[tokio::test]
async fn sdk_replacement_callback_retires_real_native_manager_before_slot_publication() {
    // Hosting set-up, and with it a manager that can read resources, exists on
    // unix only. Elsewhere the same retirement order is checked on the
    // server-administration manager.
    #[cfg(unix)]
    let Some(_installation) = current_profile_process(
        "hagency::backend::retirement_tests::sdk_replacement_callback_retires_real_native_manager_before_slot_publication",
    ) else { return; };
    let f = Fixture::new().await;
    #[cfg(unix)]
    let owner = f.open_current_profile().await;
    #[cfg(not(unix))]
    let owner = f.open(Source::normal(&f.service)).await.unwrap();
    let manager = owner
        .management(::hagency::native_owner::ManagementPackage {
            digest: "e".repeat(64),
            instance: 1,
            account_epoch: 1,
            permissions: vec![::hagency::native_owner::ManagementPermission::ReadResources],
        })
        .await
        .unwrap();
    #[cfg(unix)]
    manager.resources(Default::default()).await.unwrap();
    assert!(!manager.is_retired());
    let slot = crate::sliding_sync::client_slot::ClientSlot::new();
    slot.replace(Some("same SDK account"), || {});
    let async_lock = f.service.0.native.lock().await;
    let previous = slot.replace(Some("same SDK account"), || {
        assert_eq!(slot.revision(), 2);
        f.service.retire();
        assert!(f.service.0.retired.load(Ordering::Acquire));
    });
    assert_eq!(previous, Some("same SDK account"));
    assert!(owner.identity().await.is_err());
    assert!(manager.is_retired());
    assert!(manager.resources(Default::default()).await.is_err());
    drop(async_lock);
    owner.shutdown().await;
    f.stop().await;
}

#[cfg(feature = "resource-adoption")]
#[tokio::test]
async fn desktop_adoption_drain_retains_pending_transition_across_cancelled_logout() {
    let f = Fixture::new().await;
    let owner = f.open(Source::normal(&f.service)).await.unwrap();
    *f.service.0.native.lock().await = Some(owner.clone());
    f.service.0.setup_pending.store(true, Ordering::Release);
    let barrier = Arc::new(RevokeBarrier {
        entered: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
    });
    *f.revoke_barrier.lock().unwrap() = Some(barrier.clone());
    // Explicit logout races with an adoption transition. It owns revocation;
    // ordinary source suspension below must never undo that durable intent.
    f.service.revoke_resumption().unwrap();
    let mut first = Box::pin(async {
        let mut slot = f.service.0.native.lock().await;
        f.service.drain_setup_owner(&mut slot).await
    });
    tokio::select! {biased; _=&mut first=>panic!("transition returned before revoke"), _=barrier.entered.notified()=>{}}
    assert!(owner.identity().await.is_err());
    assert!(f.service.0.setup_pending.load(Ordering::Acquire));
    assert!(f.service.0.native_retirement.lock().unwrap().is_some());
    drop(first);
    assert!(f.service.0.native.lock().await.is_some());
    barrier.release.notify_one();
    let mut slot = f.service.0.native.lock().await;
    // This fixture intentionally has no global SDK. Its final account check
    // fails, after the real retained revocation/drain has completed.
    assert!(f.service.drain_setup_owner(&mut slot).await.is_err());
    assert!(slot.is_none());
    assert!(f.service.0.native_retirement.lock().unwrap().is_none());
    assert!(!f.service.0.setup_pending.load(Ordering::Acquire));
    assert!(f.service.0.retired.load(Ordering::Acquire));
    assert!(f.revocations.load(Ordering::Acquire) >= 2);
    drop(slot);
    f.stop().await;
}

#[cfg(feature = "resource-adoption")]
#[tokio::test]
async fn desktop_activation_waiter_cancellation_and_logout_keep_original_drain() {
    let f = Fixture::new().await;
    let owner = f.open(Source::normal(&f.service)).await.unwrap();
    *f.service.0.native.lock().await = Some(owner.clone());
    let barrier = Arc::new(RevokeBarrier {
        entered: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
    });
    *f.revoke_barrier.lock().unwrap() = Some(barrier.clone());
    f.service.revoke_resumption().unwrap();
    let service = f.service.clone();
    // Enter the actual confirmed task's cleanup stage. Migration itself is
    // covered by the isolated multi-process source/admission fixture.
    *f.service.0.activation.lock().await =
        adoption::ActivationTask::Running(tokio::spawn(async move {
            let mut slot = service.0.native.lock().await;
            let owner = slot.as_ref().unwrap().clone();
            service
                .finish_activation(
                    &mut slot,
                    owner,
                    Err("current_profile_outcome_unknown".into()),
                )
                .await
        }));
    let mut ui_waiter = Box::pin(async {
        let mut task = f.service.0.activation.lock().await;
        Service::await_activation(&mut task).await
    });
    tokio::select! {
        biased;
        _ = &mut ui_waiter => panic!("activation completed before native revoke"),
        _ = barrier.entered.notified() => {}
    }
    drop(ui_waiter);
    assert!(matches!(
        *f.service.0.activation.lock().await,
        adoption::ActivationTask::Running(_)
    ));
    assert!(f.service.0.native_retirement.lock().unwrap().is_some());
    f.service.retire();
    assert!(owner.identity().await.is_err());
    let mut logout = Box::pin(f.service.shutdown());
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(50), &mut logout)
            .await
            .is_err(),
        "logout must wait for the retained original drain"
    );
    barrier.release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(3), logout)
        .await
        .unwrap();
    let mut task = f.service.0.activation.lock().await;
    assert_eq!(
        Service::await_activation(&mut task).await.err().unwrap(),
        "management_outcome_unknown"
    );
    assert_eq!(f.revocations.load(Ordering::Acquire), 1);
    assert!(f.service.0.native.lock().await.is_none());
    assert!(f.service.0.native_retirement.lock().unwrap().is_none());
    drop(task);
    let pending: serde_json::Value = serde_json::from_slice(
        &std::fs::read(f.service.root().unwrap().join("server-login-revocations.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(pending, json!([]));
    f.stop().await;
}

#[cfg(unix)]
#[tokio::test]
async fn owner_confirmed_device_reauthorization_rebinds_descriptor_and_restores_publishing() {
    use ::hagency::native_owner::{CurrentProfileSelection, ManagementPackage, ManagementPermission};
    let Some(_installation) = current_profile_process(
        "hagency::backend::retirement_tests::owner_confirmed_device_reauthorization_rebinds_descriptor_and_restores_publishing",
    ) else {
        return;
    };
    let f = Fixture::new().await;
    let package = || ManagementPackage {
        digest: "e".repeat(64),
        instance: 1,
        account_epoch: 1,
        permissions: vec![
            ManagementPermission::ReadResources,
            ManagementPermission::PrepareSourceQuiescence,
        ],
    };

    // First initialize the profile normally on the current device.
    let owner = f.open_current_profile().await;
    let root = f.service.root().unwrap().to_path_buf();
    let descriptor_path = root.join("adopted-management-initializer-v1.json");
    let before: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&descriptor_path).unwrap()).unwrap();
    let current_device = before["originalDevice"].as_str().unwrap().to_owned();
    let initial_id = before["migrationId"].as_str().unwrap().to_owned();
    owner.suspend().await.unwrap();
    f.service.0.native_retirement.lock().unwrap().take();
    drop(owner);

    // Simulate a previous device session recorded on disk for the same owner.
    let mut stale_raw = before.clone();
    stale_raw["originalDevice"] = json!("dev_previous_session");
    std::fs::write(&descriptor_path, serde_json::to_vec(&stale_raw).unwrap()).unwrap();

    let stale = CurrentProfileSelection::load_for_host(&root, &f.service.0.origin, &f.service.0.owner)
        .await
        .unwrap()
        .unwrap();
    let source = Source::normal(&f.service);
    let owner = stale
        .open_with_matrix_guarded(
            &root,
            &f.service.0.origin,
            &f.service.0.owner,
            source,
            |owner| {
                f.service
                    .register_native_owner(owner)
                    .map_err(|code| source_error(&code))
            },
        )
        .await
        .unwrap();

    assert_eq!(
        stale.device_setup_phase(&owner).await.unwrap(),
        "reauthorization_required"
    );
    assert_eq!(
        stale
            .grant_access(&owner, package())
            .await
            .err()
            .unwrap()
            .code,
        "current_grant_device_reauthorization_required"
    );
    assert_eq!(
        stale
            .allocation_executor(&owner, package(), Arc::new(|| true))
            .await
            .err()
            .unwrap()
            .code,
        "current_executor_device_reauthorization_required"
    );

    // Cancelled confirmation must leave the previous device binding intact.
    let review = owner
        .review_device_setup(package(), Some(stale.clone()))
        .await
        .unwrap();
    assert_eq!(
        review.context().replacing_device.as_deref(),
        Some("dev_previous_session")
    );
    assert_eq!(
        review.context().current_device.as_deref(),
        Some(current_device.as_str())
    );
    assert!(
        owner
            .confirm_device_setup(review, package(), || false)
            .await
            .is_err()
    );
    let still_stale: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&descriptor_path).unwrap()).unwrap();
    assert_eq!(
        still_stale["originalDevice"].as_str(),
        Some("dev_previous_session")
    );

    // Confirmed re-authorization atomically rebinds only originalDevice and
    // restores both grant publishing and allocation execution.
    let review = owner
        .review_device_setup(package(), Some(stale.clone()))
        .await
        .unwrap();
    let updated = owner
        .confirm_device_setup(review, package(), || true)
        .await
        .unwrap();
    let after: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&descriptor_path).unwrap()).unwrap();
    assert_eq!(after["originalDevice"].as_str(), Some(current_device.as_str()));
    assert_eq!(after["migrationId"].as_str(), Some(initial_id.as_str()));
    assert_eq!(after["profile"], before["profile"]);
    assert_eq!(updated.device_setup_phase(&owner).await.unwrap(), "active");
    assert_eq!(
        owner
            .review_device_setup(package(), Some(updated.clone()))
            .await
            .err()
            .unwrap()
            .code,
        "current_profile_already_active"
    );
    let access = updated.grant_access(&owner, package()).await.unwrap();
    access.retire();
    drop(access);
    let executor = updated
        .allocation_executor(&owner, package(), Arc::new(|| true))
        .await
        .unwrap();
    executor.retire();
    drop(executor);

    owner.suspend().await.unwrap();
    f.service.0.native_retirement.lock().unwrap().take();
    drop(owner);
    f.stop().await;
}

mod management_whoami {
    use super::*;
    use crate::persistence::credential_state::tests::isolated_case;
    use wiremock::{Mock, MockServer, ResponseTemplate, matchers::{method, path, path_regex}};

    const WHOAMI: &str = "/_matrix/client/v3/account/whoami";

    async fn setup() -> (Fixture, MockServer, matrix_sdk::Client, SdkTokens) {
        let server = MockServer::start().await;
        let origin = server.uri();
        Mock::given(path("/_matrix/client/versions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"versions":["v1.15"]})))
            .mount(&server).await;
        Mock::given(path_regex("/auth_metadata$"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "issuer":format!("{origin}/auth/"),
                "authorization_endpoint":format!("{origin}/auth/authorize"),
                "token_endpoint":format!("{origin}/auth/token"),
                "revocation_endpoint":format!("{origin}/auth/revoke"),
                "response_types_supported":["code"],
                "grant_types_supported":["authorization_code","refresh_token"],
                "code_challenge_methods_supported":["S256"],
                "token_endpoint_auth_methods_supported":["none"]
            }))).mount(&server).await;
        // Returning the same token on a second refresh tests forced revalidation.
        Mock::given(method("POST")).and(path("/auth/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token":"rotated","refresh_token":"replacement","token_type":"Bearer","expires_in":3600
            }))).mount(&server).await;
        Mock::given(path_regex("/account_data/"))
            .respond_with(ResponseTemplate::new(404).set_body_json(json!({"errcode":"M_NOT_FOUND","error":"missing"})))
            .mount(&server).await;
        Mock::given(method("GET")).and(path(WHOAMI))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "user_id":"@owner:test","device_id":"SYNTHETIC"
            }))).with_priority(5).mount(&server).await;

        let client = matrix_sdk::Client::builder().homeserver_url(&origin)
            .handle_refresh_tokens().build().await.unwrap();
        let saved: crate::persistence::PersistedUserSession = serde_json::from_value(json!({
            "user_id":"@owner:test","device_id":"SYNTHETIC","access_token":"original",
            "refresh_token":"refresh","oauth_client_id":"synthetic-client"
        })).unwrap();
        client.restore_session(saved.into_sdk()).await.unwrap();
        crate::sliding_sync::test_set_current_client(Some(client.clone()));
        let mut fixture = Fixture::new().await;
        let inner = Arc::get_mut(&mut fixture.service.0).unwrap();
        inner.origin = client.homeserver().to_string();
        inner.epoch = crate::account_session::epoch();
        inner.client_revision = crate::sliding_sync::client_revision();
        inner.device_id = client.device_id().map(ToOwned::to_owned);
        let tokens = SdkTokens(Arc::downgrade(&fixture.service.0), Mutex::new(None));
        (fixture, server, client, tokens)
    }

    async fn bearers(server: &MockServer) -> Vec<String> {
        server.received_requests().await.unwrap().into_iter()
            .filter(|r| r.url.path() == WHOAMI)
            .map(|r| r.headers["authorization"].to_str().unwrap().to_owned()).collect()
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn quick_create_agent_and_approvals_only_use_the_current_enrollment() {
        use std::os::unix::fs::DirBuilderExt;
        use ::hagency::daemon::{accounts, enrollment::Enrollment};
        use crate::hagency::quick_setup;
        const NAME: &str = "hagency::backend::retirement_tests::management_whoami::quick_create_agent_and_approvals_only_use_the_current_enrollment";
        if isolated_case(NAME, "HAGENCY_QUICK_CREATE_CHILD") { return; }
        let (f, server, _client, _tokens) = setup().await;
        let service = &f.service;
        let base = service.0.locations.daemon_home();
        let origin = &service.0.origin;
        let owner = &service.0.owner;
        let private = |dir: &std::path::Path| {
            std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir).unwrap();
        };
        private(base);
        // Both the legacy location and scoped homes may belong to somebody
        // else, including the same Matrix ID on another server.
        for case in 0..3 {
            if case == 1 {
                Enrollment::enroll(base, origin, "@other:test", None, &f._directory.0.join("b")).unwrap();
            } else if case == 2 {
                Enrollment::withdraw(base).unwrap();
                let foreign = accounts::home(base, "https://other.test/", owner).unwrap();
                private(&foreign);
                Enrollment::enroll(&foreign, "https://other.test/", owner, None, &f._directory.0.join("c")).unwrap();
            }
            let host = if case == 0 { LocalAgentHost::HostingNotSetUp } else { LocalAgentHost::OtherAccount };
            assert_eq!(service.local_agent_host().unwrap(), host);
            assert!(service.local_management_only().unwrap());
            assert_eq!(service.local_approvals().await.unwrap(), None);
            for action in [LocalAction::RuntimeStart, LocalAction::StartAgentService] {
                let cmd = Command::Local { agent_id: "a".into(), action, input: Some(json!({})),
                    binding_id: None, requester: None };
                assert_eq!(service.execute(cmd).await.unwrap_err(), "owner_daemon_hosting_required");
            }
            let spec = quick_setup::default_spec("agent".into(), ::hagency::simple_agent::Runtime::Codex);
            assert_eq!(quick_setup::create_spec(service.clone(), spec, Default::default()).await.unwrap_err(),
                "owner_daemon_hosting_required");
            assert!(bearers(&server).await.is_empty());
            assert!(service.0.native.lock().await.is_none());
            assert!(service.0.remote.lock().unwrap().is_none());
        }
        let registered = ::hagency::owner_host::initialize(service.root().unwrap()).unwrap();
        ::hagency::owner_roots::OwnerRoots::at(f._directory.0.join("resources")).unwrap()
            .resolve(origin, owner, Some(&registered)).unwrap();
        let here = accounts::home(base, origin, owner).unwrap();
        private(&here);
        Enrollment::enroll(&here, origin, owner, None, &registered).unwrap();
        assert_eq!(service.local_agent_host().unwrap(), LocalAgentHost::Here);
        assert_eq!(service.daemon_home().unwrap(), Some(here));
        service.require_local_agent_host().unwrap();
        // A disconnected daemon must not fall back to an in-process owner.
        assert!(service.local_approvals().await.is_err());
        assert!(service.0.native.lock().await.is_none());
        crate::sliding_sync::test_set_current_client(None);
        assert!(service.require_local_agent_host().is_err());
        f.task.abort();
    }

    #[tokio::test]
    async fn device_consent_is_one_shot_and_bound_to_the_current_sdk() {
        const NAME: &str = "hagency::backend::retirement_tests::management_whoami::device_consent_is_one_shot_and_bound_to_the_current_sdk";
        if isolated_case(NAME, "HAGENCY_DEVICE_CONSENT_CHILD") { return; }
        let (fixture, _server, client, background) = setup().await;
        let attempt = |seconds| SdkTokens(Arc::downgrade(&fixture.service.0), Mutex::new(Some(
            std::time::Instant::now() + std::time::Duration::from_secs(seconds),
        )));
        let confirmed = attempt(60);
        assert!(!background.permits_explicit_reenrollment());
        assert!(!background.consume_explicit_reenrollment());
        assert!(!attempt(0).consume_explicit_reenrollment());
        assert!(confirmed.permits_explicit_reenrollment());
        assert!(confirmed.consume_explicit_reenrollment());
        assert!(!confirmed.consume_explicit_reenrollment());
        let stale = attempt(60);
        crate::sliding_sync::test_set_current_client(Some(client));
        assert!(!stale.permits_explicit_reenrollment());
        assert!(!stale.consume_explicit_reenrollment());
        fixture.task.abort();
        crate::sliding_sync::test_set_current_client(None);
    }

    #[tokio::test]
    async fn failed_matrix_proof_retires_access_without_device_logout() {
        const NAME: &str = "hagency::backend::retirement_tests::management_whoami::failed_matrix_proof_retires_access_without_device_logout";
        if isolated_case(NAME, "HAGENCY_WHOAMI_RETIRE_CHILD") { return; }
        for (status, body, code) in [
            (200, json!({"user_id":"@other:test"}), "matrix_account_mismatch"),
            (401, json!({"errcode":"M_UNKNOWN_TOKEN","error":"expired"}), "matrix_authorization_required"),
        ] {
            let (fixture, server, _client, _tokens) = setup().await;
            Mock::given(method("GET")).and(path(WHOAMI))
                .respond_with(ResponseTemplate::new(status).set_body_json(body))
                .with_priority(1).mount(&server).await;
            assert_eq!(fixture.service.verify_matrix(true).await.unwrap_err(), code);
            assert!(fixture.service.0.retired.load(Ordering::Acquire));
            assert!(!fixture.service.0.logout_requested.load(Ordering::Acquire));
            assert_eq!(fixture.revocations.load(Ordering::Acquire), 0);
            fixture.task.abort();
        }
        crate::sliding_sync::test_set_current_client(None);
    }

    #[tokio::test]
    async fn phone_management_and_sdk_authorization_share_one_bearer_proof() {
        const NAME: &str = "hagency::backend::retirement_tests::management_whoami::phone_management_and_sdk_authorization_share_one_bearer_proof";
        if isolated_case(NAME, "HAGENCY_PHONE_WHOAMI_CHILD") { return; }
        let (fixture, server, _client, tokens) = setup().await;
        let service = &fixture.service;
        let (connect, poll) = tokio::join!(service.verify_mobile_owner(), service.verify_mobile_owner());
        connect.unwrap();
        poll.unwrap();
        assert_eq!(tokens.access_token().await.unwrap().access_token, "original");
        service.verify_matrix(false).await.unwrap();
        assert_eq!(bearers(&server).await, ["Bearer original"]);

        // A fresh account-only timestamp must never authorize a new bearer.
        service.invalidate_token_proof();
        Mock::given(path(WHOAMI))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "user_id":"@owner:test","device_id":"WRONG"
            }))).with_priority(1).up_to_n_times(1).mount(&server).await;
        assert_eq!(service.verify_mobile_owner().await.unwrap_err(), "matrix_account_mismatch");
        assert!(service.0.token_whoami.lock().unwrap().is_none());
        assert!(!service.0.logout_requested.load(Ordering::Acquire));
        service.verify_mobile_owner().await.unwrap();
        assert_eq!(bearers(&server).await.len(), 4);
        fixture.stop().await;
    }

    #[tokio::test]
    async fn sequential_concurrent_expiry_and_retirement() {
        const NAME: &str = "hagency::backend::retirement_tests::management_whoami::sequential_concurrent_expiry_and_retirement";
        if isolated_case(NAME, "HAGENCY_WHOAMI_CACHE_CHILD") { return; }
        let (fixture, server, _client, tokens) = setup().await;
        // A recent account-only check cannot stand in for the first bearer proof.
        *fixture.service.0.matrix_checked.lock().await = Some(std::time::Instant::now());
        for _ in 0..3 {
            let proved = tokens.access_token().await.unwrap();
            assert_eq!(proved.access_token, "original");
            assert_eq!(proved.client_id, "synthetic-client");
        }
        assert_eq!(bearers(&server).await, ["Bearer original"]);
        {
            let mut slot = fixture.service.0.token_whoami.lock().unwrap();
            let Some(TokenWhoami::Verified { expires_at, .. }) = slot.as_mut() else { panic!() };
            assert!(*expires_at <= std::time::Instant::now() + std::time::Duration::from_secs(30));
            *expires_at = std::time::Instant::now();
        }
        let (a, b, c) = tokio::join!(tokens.access_token(), tokens.access_token(), tokens.access_token());
        for result in [a, b, c] {
            assert_eq!(result.unwrap().access_token, "original");
        }
        assert_eq!(bearers(&server).await, ["Bearer original"; 2]);

        // An automatic SDK retry changes the token during the proof. Require
        // a stable request with the replacement before allowing cache hits.
        fixture.service.invalidate_token_proof();
        Mock::given(path(WHOAMI))
            .respond_with(ResponseTemplate::new(401).set_body_json(json!({
                "errcode":"M_UNKNOWN_TOKEN","error":"expired"
            }))).with_priority(1).up_to_n_times(1).mount(&server).await;
        assert_eq!(tokens.access_token().await.unwrap().access_token, "rotated");
        tokens.access_token().await.unwrap();
        assert_eq!(bearers(&server).await, ["Bearer original", "Bearer original", "Bearer original",
            "Bearer rotated", "Bearer rotated"]);
        fixture.service.retire();
        assert!(fixture.service.0.token_whoami.lock().unwrap().is_none());
        assert_eq!(tokens.access_token().await.unwrap_err().code, "matrix_account_changed");
        assert_eq!(bearers(&server).await.len(), 5);
        fixture.stop().await;
    }

    #[tokio::test]
    async fn rotation_forced_refresh_failure_and_client_replacement() {
        const NAME: &str = "hagency::backend::retirement_tests::management_whoami::rotation_forced_refresh_failure_and_client_replacement";
        if isolated_case(NAME, "HAGENCY_WHOAMI_ROTATION_CHILD") { return; }
        let (fixture, server, client, tokens) = setup().await;
        tokens.access_token().await.unwrap();
        client.oauth().refresh_access_token().await.unwrap();
        assert_eq!(tokens.access_token().await.unwrap().access_token, "rotated");
        tokens.access_token().await.unwrap();
        assert_eq!(bearers(&server).await, ["Bearer original", "Bearer rotated"]);

        Mock::given(path(WHOAMI))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "user_id":"@owner:test","device_id":"WRONG"
            }))).with_priority(1).up_to_n_times(1).mount(&server).await;
        assert_eq!(tokens.refresh_access_token().await.unwrap_err().code, "matrix_account_mismatch");
        assert_eq!(bearers(&server).await.len(), 3);
        assert!(fixture.service.0.token_whoami.lock().unwrap().is_none());
        tokens.access_token().await.unwrap();
        assert_eq!(tokens.refresh_access_token().await.unwrap().access_token, "rotated");
        tokens.access_token().await.unwrap();
        assert_eq!(bearers(&server).await, ["Bearer original", "Bearer rotated", "Bearer rotated",
            "Bearer rotated", "Bearer rotated"]);

        // Even reinstalling the identical SDK client advances the revision.
        crate::sliding_sync::test_set_current_client(Some(client));
        assert_eq!(tokens.access_token().await.unwrap_err().code, "matrix_account_changed");
        assert_eq!(bearers(&server).await.len(), 5);
        fixture.stop().await;
    }
}
