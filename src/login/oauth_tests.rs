//! Real loopback HTTP protocol fixture. No provider/model or personal secrets.
#[cfg(windows)]
#[path = "oauth_tests/windows_permissions.rs"]
mod windows_permissions;
use super::*;
use serde_json::{json, Value};
use std::{
    io::{Read, Write},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
struct Fixture {
    origin: String,
    requests: Arc<Mutex<Vec<(String, Value)>>>,
    stop: Arc<AtomicBool>,
    device: Arc<Mutex<Option<String>>>,
    registration: Arc<AtomicBool>,
    refresh_error: Arc<Mutex<Option<String>>>,
    hold_refresh: Arc<AtomicBool>,
    refresh_entered: Arc<AtomicBool>,
    release_refresh: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Fixture {
    fn new() -> Self {
        Self::with_registration(false)
    }
    fn with_registration(registration: bool) -> Self {
        Self::with_discovery_statuses(registration, vec![])
    }
    fn with_discovery_statuses(registration: bool, statuses: Vec<u16>) -> Self {
        Self::discovery_fixture(registration, statuses, false)
    }
    fn discovery_fixture(registration: bool, statuses: Vec<u16>, pair_probes: bool) -> Self {
        let registration = Arc::new(AtomicBool::new(registration));
        let registration_enabled = registration.clone();
        let refresh_error = Arc::new(Mutex::new(None::<String>));
        let token_error = refresh_error.clone();
        let hold_refresh = Arc::new(AtomicBool::new(false));
        let refresh_entered = Arc::new(AtomicBool::new(false));
        let release_refresh = Arc::new(AtomicBool::new(false));
        let held = hold_refresh.clone();
        let entered = refresh_entered.clone();
        let release = release_refresh.clone();
        let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", socket.local_addr().unwrap());
        socket.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let done = stop.clone();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = requests.clone();
        let root = origin.clone();
        let device = Arc::new(Mutex::new(None::<String>));
        let current_device = device.clone();
        let thread = std::thread::spawn(move || {
            let mut discovery_statuses = statuses.into_iter();
            let mut waiting: Option<(std::net::TcpStream, String)> = None;
            while !done.load(Ordering::Acquire) {
                let Ok((mut stream, _)) = socket.accept() else {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                    continue;
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(std::time::Duration::from_secs(3)))
                    .unwrap();
                let mut bytes = Vec::new();
                let mut block = [0; 4096];
                let (head, body) = loop {
                    let n = stream.read(&mut block).unwrap_or(0);
                    if n == 0 {
                        break (String::new(), Vec::new());
                    }
                    bytes.extend_from_slice(&block[..n]);
                    if let Some(i) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                        let h = String::from_utf8(bytes[..i].to_vec()).unwrap();
                        let length = h
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|x| x.trim().parse::<usize>().unwrap())
                            })
                            .unwrap_or(0);
                        if bytes.len() >= i + 4 + length {
                            break (h, bytes[i + 4..i + 4 + length].to_vec());
                        }
                    }
                };
                if head.is_empty() {
                    continue;
                };
                let route = head.lines().next().unwrap().to_owned();
                let payload = serde_json::from_slice(&body).unwrap_or_else(|_| {
                    Value::Object(
                        url::form_urlencoded::parse(&body)
                            .map(|(k, v)| (k.into_owned(), Value::String(v.into_owned())))
                            .collect(),
                    )
                });
                seen.lock().unwrap().push((route.clone(), payload.clone()));
                let until = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_millis() as u64
                    + 30_000;
                let response = if route.contains("/versions ") {
                    json!({"versions":["v1.15"],"unstable_features":{"org.matrix.simplified_msc3575":true}})
                } else if route.contains("/hagency/api/v1/discovery ") {
                    json!({"product":"hagency-server","version":"0.1.0","protocolVersion":3,
                        "homeserver":format!("{root}/"),"issuer":format!("{root}/auth/"),
                        "capabilities":["pasion-oauth","owner-agent-appservice-v1","global-agent-identity-v2","execution-device-v1","owner-direct-v1"]})
                } else if route.contains("/auth_metadata ") {
                    json!({"issuer":format!("{root}/auth/"),"authorization_endpoint":format!("{root}/auth/authorize"),"token_endpoint":format!("{root}/auth/token"),"registration_endpoint":format!("{root}/auth/register"),"revocation_endpoint":format!("{root}/auth/revoke"),"response_types_supported":["code"],"grant_types_supported":["authorization_code","refresh_token"],"code_challenge_methods_supported":["S256"],"token_endpoint_auth_methods_supported":["none"],"prompt_values_supported":if registration_enabled.load(Ordering::Acquire) {vec!["login", "create"]} else {vec!["login"]}})
                } else if route.contains("/register ") {
                    assert!(
                        payload["grant_types"]
                            .as_array()
                            .unwrap()
                            .contains(&json!("refresh_token"))
                    );
                    assert!(
                        payload["grant_types"]
                            .as_array()
                            .unwrap()
                            .contains(&json!("authorization_code"))
                    );
                    assert_eq!(payload["token_endpoint_auth_method"], "none");
                    json!({"client_id":"desktop-fixture","client_id_issued_at":1,"client_name":"Hagency Desktop","application_type":"native","token_endpoint_auth_method":"none","grant_types":payload["grant_types"],"response_types":["code"],"redirect_uris":payload["redirect_uris"]})
                } else if route.contains("/token ") {
                    if payload["grant_type"] == "authorization_code" {
                        assert!(payload["code_verifier"].as_str().unwrap().len() >= 43);
                        assert!(
                            payload["code"] == "fixture-code"
                                || payload["code"] == "wrong-account-code"
                                || payload["code"] == "wrong-device-code"
                        );
                        json!({"access_token":if payload["code"]=="fixture-code"{"oauth-access"}else if payload["code"]=="wrong-account-code"{"oauth-wrong"}else{"oauth-wrong-device"},"refresh_token":if payload["code"]=="fixture-code"{"oauth-refresh"}else if payload["code"]=="wrong-account-code"{"oauth-refresh-wrong"}else{"oauth-refresh-wrong-device"},"token_type":"Bearer","expires_in":1})
                    } else {
                        assert!(
                            payload["refresh_token"] == "oauth-refresh"
                                || payload["refresh_token"] == "oauth-refresh-2"
                                || payload["refresh_token"] == "oauth-refresh-3"
                        );
                        let next = if payload["refresh_token"] == "oauth-refresh" {
                            2
                        } else if payload["refresh_token"] == "oauth-refresh-2" {
                            3
                        } else {
                            4
                        };
                        json!({"access_token":format!("oauth-access-{next}"),"refresh_token":format!("oauth-refresh-{next}"),"token_type":"Bearer","expires_in":3600})
                    }
                } else if route.contains("/hagency/api/v1/sessions/pasion ") {
                    json!({"token":"a".repeat(64),"userId":"fixture-user","mxid":"@fixture:localhost","validUntilMs":until})
                } else if route.contains("/hagency/api/v1/identity ") {
                    json!({"userId":"fixture-user","mxid":"@fixture:localhost","subject":"fixture-subject","issuer":format!("{root}/auth/"),"clientId":"desktop-fixture","validUntilMs":until})
                } else if route.contains("/hagency/api/v1/devices ") {
                    json!({"deviceId":"fixture-runtime-device","token":"b".repeat(64),"generation":1,"validUntilMs":until})
                } else if route.contains("/hagency/api/v1/projects ") {
                    json!({"projects":[]})
                } else if route.contains("/hagency/api/v1/sessions/current/renew ") {
                    json!({"validUntilMs":until})
                } else if route.contains("/whoami ") {
                    json!({"user_id":if head.lines().any(|line| line.eq_ignore_ascii_case("authorization: Bearer oauth-wrong")){"@other:localhost"}else{"@fixture:localhost"},"device_id":if head.lines().any(|line| line.eq_ignore_ascii_case("authorization: Bearer oauth-wrong-device")){Some("different-device".to_owned())}else{current_device.lock().unwrap().clone()}})
                } else {
                    json!({})
                };
                if held.load(Ordering::Acquire)
                    && route.contains("/token ")
                    && payload["grant_type"] == "refresh_token"
                {
                    entered.store(true, Ordering::Release);
                    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
                    while !release.load(Ordering::Acquire) && !done.load(Ordering::Acquire) {
                        assert!(
                            std::time::Instant::now() < deadline,
                            "fixture refresh was never released"
                        );
                        std::thread::sleep(std::time::Duration::from_millis(2));
                    }
                }
                let failure = token_error.lock().unwrap().clone().filter(|_| {
                    route.contains("/token ") && payload["grant_type"] == "refresh_token"
                });
                let status = match failure.as_deref() {
                    Some("server_error") => 503,
                    Some(_) => 400,
                    None if route.contains("/hagency/api/v1/discovery ") => discovery_statuses.next().unwrap_or(200),
                    None => 200,
                };
                let response = failure.map(|code| json!({"error":code,"error_description":"fixture detail must never enter diagnostics"})).unwrap_or(response);
                let body = response.to_string();
                let reply = format!(
                    "HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                if pair_probes && (route.contains("/auth_metadata ") || route.contains("/hagency/api/v1/discovery ")) {
                    // Neither public request gets a response until both have arrived.
                    let Some((mut first, response)) = waiting.take() else {
                        waiting = Some((stream, reply));
                        continue;
                    };
                    first.write_all(response.as_bytes()).unwrap();
                }
                let _ = stream.write_all(reply.as_bytes());
            }
        });
        Self {
            origin,
            requests,
            stop,
            device,
            registration,
            refresh_error,
            hold_refresh,
            refresh_entered,
            release_refresh,
            thread: Some(thread),
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.thread.take().unwrap().join().unwrap();
    }
}

#[tokio::test]
async fn saved_account_public_probes_overlap_before_any_credentials() {
    let fixture = Fixture::discovery_fixture(false, vec![], true);
    let client = Client::builder().homeserver_url(&fixture.origin).build().await.unwrap();
    check_saved_account_server(&client).await.unwrap();
    let requests = fixture.requests.lock().unwrap();
    for endpoint in ["/auth_metadata ", "/hagency/api/v1/discovery "] {
        assert_eq!(requests.iter().filter(|(route, _)| route.contains(endpoint)).count(), 1);
    }
    assert!(requests.iter().all(|(route, _)| route.starts_with("GET ")));
}

#[tokio::test]
async fn login_methods_overlaps_hagency_and_oauth_public_probes() {
    let fixture = Fixture::discovery_fixture(true, vec![], true);
    let client = Client::builder()
        .homeserver_url(&fixture.origin)
        .http_client(crate::http::login_client().unwrap())
        .build()
        .await
        .unwrap();
    let methods = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        login_methods(&client),
    )
    .await
    .expect("public login_methods probes must overlap rather than block sequentially")
    .unwrap();
    assert!(methods.oauth && methods.browser_registration);
    let requests = fixture.requests.lock().unwrap();
    for endpoint in ["/auth_metadata ", "/hagency/api/v1/discovery "] {
        assert_eq!(
            requests
                .iter()
                .filter(|(route, _)| route.contains(endpoint))
                .count(),
            1
        );
    }
    assert!(requests.iter().all(|(route, _)| route.starts_with("GET ")));
}

#[tokio::test]
async fn discover_caches_server_versions_and_registration_activation_avoids_duplicate_discovery() {
    let fixture = Fixture::with_registration(true);
    let discovered = discover("", &fixture.origin).await.unwrap();
    assert!(discovered.oauth && discovered.browser_registration);
    let discovery_requests = fixture.requests.lock().unwrap().len();
    assert!(discovery_requests > 0);

    let builder = Client::builder()
        .homeserver_url(&fixture.origin)
        .http_client(crate::http::login_client().unwrap())
        .request_config(RequestConfig::new().timeout(std::time::Duration::from_secs(60)));
    let client = apply_cached_server_versions(builder, &fixture.origin)
        .build()
        .await
        .unwrap();
    let (methods, oauth_metadata) = login_methods_with_metadata(&client).await.unwrap();
    assert!(methods.oauth && methods.browser_registration);

    let device = fixture.device.clone();
    oauth_browser_login_with_metadata(
        &client,
        true,
        None,
        Some(oauth_metadata),
        move |authorization| async move {
            let url = Url::parse(&authorization).unwrap();
            let params: std::collections::HashMap<_, _> = url
                .query_pairs()
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect();
            assert_eq!(url.path(), "/auth/authorize");
            assert_eq!(params["prompt"], "create");
            assert_eq!(params["code_challenge_method"], "S256");
            assert!(!params["code_challenge"].is_empty());
            let redirect = Url::parse(&params["redirect_uri"]).unwrap();
            assert_eq!(redirect.host_str(), Some("127.0.0.1"));
            complete_authorization(authorization, device, "fixture-code").await
        },
    )
    .await
    .unwrap();

    assert_eq!(client.user_id().unwrap().as_str(), "@fixture:localhost");
    assert!(client.oauth().full_session().is_some());

    let requests = fixture.requests.lock().unwrap();
    let activation = &requests[discovery_requests..];
    assert_eq!(
        activation
            .iter()
            .filter(|(route, _)| route.contains("/versions "))
            .count(),
        0,
        "activation must reuse cached Matrix 1.15 server versions: {activation:#?}"
    );
    assert_eq!(
        activation
            .iter()
            .filter(|(route, _)| route.contains("/hagency/api/v1/discovery "))
            .count(),
        1,
        "activation must query Hagency discovery only once: {activation:#?}"
    );
    assert_eq!(
        activation
            .iter()
            .filter(|(route, _)| route.contains("/auth_metadata "))
            .count(),
        2,
        "activation must not fetch auth_metadata redundantly in oauth_browser_login_with_metadata: {activation:#?}"
    );
    assert!(
        activation
            .iter()
            .any(|(route, _)| route.contains("/auth/register "))
    );
    assert!(
        activation
            .iter()
            .any(|(route, _)| route.contains("/auth/token "))
    );
    assert!(
        activation
            .iter()
            .any(|(route, _)| route.contains("/whoami "))
    );
}

#[tokio::test]
async fn saved_account_deadline_bounds_even_the_first_attempt() {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(5);
    let failure = retry_saved_discovery("stalled", deadline, std::future::pending::<Result<()>>).await.unwrap_err();
    assert!(discovery_unavailable(&failure));
}

#[tokio::test]
async fn saved_account_retries_transient_discovery_but_stops_on_rejection() {
    for (statuses, attempts, succeeds) in [
        (vec![503, 503, 503], 4, true),
        (vec![503, 403], 2, false),
        (vec![403], 1, false),
        (vec![404], 1, false),
    ] {
        let fixture = Fixture::with_discovery_statuses(false, statuses);
        let client = Client::builder().homeserver_url(&fixture.origin).build().await.unwrap();
        let outcome = check_saved_account_server(&client).await;
        assert_eq!(outcome.is_ok(), succeeds);
        if let Err(error) = outcome { assert!(!discovery_unavailable(&error)); }
        let requests = fixture.requests.lock().unwrap();
        assert_eq!(requests.iter().filter(|(route, _)| route.contains("/hagency/api/v1/discovery ")).count(), attempts);
        assert!(requests.iter().all(|(route, _)| !route.starts_with("POST ")));
    }
}

#[tokio::test]
async fn sdk_oauth_registration_uses_create_prompt_and_completes_login() {
    let fixture = Fixture::with_registration(true);
    let client = Client::builder()
        .homeserver_url(&fixture.origin)
        .handle_refresh_tokens()
        .build()
        .await
        .unwrap();
    let methods = login_methods(&client).await.unwrap();
    assert!(methods.oauth && methods.browser_registration);
    assert!(!methods.password);
    let device = fixture.device.clone();
    oauth_browser_login(&client, true, move |authorization| async move {
        let url = Url::parse(&authorization).unwrap();
        let params: std::collections::HashMap<_, _> = url.query_pairs().collect();
        assert_eq!(url.path(), "/auth/authorize");
        assert_eq!(params["prompt"], "create");
        assert_eq!(params["code_challenge_method"], "S256");
        assert!(!params["code_challenge"].is_empty());
        *device.lock().unwrap() = Some(
            params["scope"]
                .split_whitespace()
                .find_map(|s| s.split_once("device:").map(|(_, d)| d.to_owned()))
                .unwrap(),
        );
        let mut redirect = Url::parse(&params["redirect_uri"]).unwrap();
        redirect
            .query_pairs_mut()
            .append_pair("code", "fixture-code")
            .append_pair("state", &params["state"]);
        crate::http::client_builder()
            .build()?
            .get(redirect)
            .send()
            .await?;
        Ok(())
    })
    .await
    .unwrap();
    assert_eq!(client.user_id().unwrap().as_str(), "@fixture:localhost");
    assert!(client.oauth().full_session().is_some());
    let requests = fixture.requests.lock().unwrap().clone();
    assert!(
        requests
            .iter()
            .any(|(route, _)| route.contains("/auth/register "))
    );
    assert!(
        requests
            .iter()
            .any(|(route, _)| route.contains("/auth/token "))
    );
    assert!(requests.iter().any(|(route, _)| route.contains("/whoami ")));
    assert!(
        !requests
            .iter()
            .any(|(route, _)| route.contains("/_matrix/client/v3/register ")
                || route.contains("/login "))
    );
}

#[tokio::test]
async fn sdk_oauth_registration_disabled_after_discovery_refuses_before_dcr_or_browser() {
    let fixture = Fixture::with_registration(true);
    let client = Client::builder()
        .homeserver_url(&fixture.origin)
        .build()
        .await
        .unwrap();
    assert!(login_methods(&client).await.unwrap().browser_registration);
    fixture.registration.store(false, Ordering::Release);
    let error = oauth_browser_login(&client, true, |_| async {
        panic!("Registration must not open a browser without server support");
    })
    .await
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("does not advertise browser account creation")
    );
    assert!(!login_methods(&client).await.unwrap().browser_registration);
    assert!(
        fixture
            .requests
            .lock()
            .unwrap()
            .iter()
            .all(|(route, _)| route.starts_with("GET "))
    );
    assert!(client.session().is_none());
}

#[cfg(not(any(target_os = "ios", target_os = "android", target_env = "ohos")))]
#[tokio::test]
async fn sdk_oauth_dcr_pkce_callback_whoami_refresh_and_session_roundtrip() {
    const NAME: &str = "login::homeserver::oauth_tests::sdk_oauth_dcr_pkce_callback_whoami_refresh_and_session_roundtrip";
    if crate::persistence::credential_state::tests::isolated_case(
        NAME,
        "HAGENCY_OAUTH_ROUNDTRIP_CHILD",
    ) {
        return;
    }
    let fixture = Fixture::new();
    let client = Client::builder()
        .homeserver_url(&fixture.origin)
        .handle_refresh_tokens()
        .build()
        .await
        .unwrap();
    let methods = login_methods(&client).await.unwrap();
    assert!(methods.oauth);
    assert!(!methods.browser_registration);
    assert!(!methods.password && !methods.sso && methods.providers.is_empty());
    let device = fixture.device.clone();
    oauth_browser_login(&client, false, move |authorization| async move {
        let url = Url::parse(&authorization).unwrap();
        let params: std::collections::HashMap<_, _> = url
            .query_pairs()
            .map(|(a, b)| (a.into_owned(), b.into_owned()))
            .collect();
        *device.lock().unwrap() = Some(
            params["scope"]
                .split_whitespace()
                .find_map(|s| s.split_once("device:").map(|(_, d)| d.to_owned()))
                .unwrap(),
        );
        assert_eq!(params["prompt"], "login");
        assert_eq!(params["code_challenge_method"], "S256");
        assert!(!params["code_challenge"].is_empty());
        assert!(
            params["scope"].contains("client:api:*")
                || params["scope"].contains("msc2967.client:api:*")
        );
        let mut redirect = Url::parse(&params["redirect_uri"]).unwrap();
        redirect
            .query_pairs_mut()
            .append_pair("code", "fixture-code")
            .append_pair("state", &params["state"]);
        crate::http::client_builder()
            .build()?
            .get(redirect)
            .send()
            .await?;
        Ok(())
    })
    .await
    .unwrap();
    assert_eq!(
        client.whoami().await.unwrap().user_id.as_str(),
        "@fixture:localhost"
    );
    let saved =
        crate::persistence::PersistedUserSession::from_sdk(client.session().unwrap()).unwrap();
    let json = serde_json::to_vec(&saved).unwrap();
    let restored: crate::persistence::PersistedUserSession = serde_json::from_slice(&json).unwrap();
    assert_eq!(saved.meta(), restored.meta());
    let restored_client = Client::builder()
        .homeserver_url(&fixture.origin)
        .handle_refresh_tokens()
        .build()
        .await
        .unwrap();
    restored_client
        .restore_session(restored.into_sdk())
        .await
        .unwrap();
    assert_eq!(
        restored_client.oauth().client_id().unwrap().as_str(),
        "desktop-fixture"
    );
    let state = std::env::temp_dir().join(format!(
        "hagency-sdk-oauth-native-{}",
        rand::random::<u64>()
    ));
    let native = ::hagency::native_owner::NativeOwner::open_with_matrix(
        &state,
        &fixture.origin,
        "@fixture:localhost",
        Arc::new(SdkSource(restored_client.clone())),
    )
    .await
    .unwrap();
    assert_eq!(
        native
            .execute(::hagency::native_owner::Command::Projects)
            .await
            .unwrap()["projects"],
        json!([])
    );
    let account = crate::accounts::account_dir(&state, restored_client.user_id().unwrap());
    hagency_store::private::directory(&account).unwrap();
    let parent = account.join("persistent_state");
    hagency_store::private::directory(&parent).unwrap();
    let stored_path = parent.join("session");
    let credentials = crate::persistence::credential_state::tests::fake_service(&state);
    let stored = crate::persistence::FullSessionPersisted {
        client_session: crate::persistence::ClientSessionPersisted {
            homeserver: fixture.origin.clone(),
            db_path: "fixture-db".into(),
            passphrase: "fixture-passphrase".into(),
        },
        user_session: saved.clone(),
        sync_token: None,
        sliding_sync_version: crate::persistence::SlidingSyncVersion::None,
    };
    crate::persistence::credential_state::test_save(
        credentials.clone(),
        &restored_client,
        stored.clone(),
        stored_path.clone(),
    )
    .await
    .unwrap();
    let mut changed = restored_client.subscribe_to_session_changes();
    crate::hagency::backend::refresh_sdk_oauth(&restored_client, || Ok(()))
        .await
        .unwrap();
    assert!(matches!(
        tokio::time::timeout(std::time::Duration::from_secs(2), changed.recv())
            .await
            .unwrap()
            .unwrap(),
        matrix_sdk::SessionChange::TokensRefreshed
    ));
    let persisted =
        crate::persistence::credential_state::test_load(credentials.clone(), stored_path.clone())
            .await
            .unwrap();
    assert!(
        matches!(&persisted.user_session,crate::persistence::PersistedUserSession::OAuth{user,..} if user.tokens.access_token=="oauth-access-2" && user.tokens.refresh_token.as_deref()==Some("oauth-refresh-2"))
    );
    assert_eq!(
        restored_client.access_token().as_deref(),
        Some("oauth-access-2")
    );
    assert_eq!(
        restored_client
            .oauth()
            .full_session()
            .unwrap()
            .user
            .tokens
            .refresh_token
            .as_deref(),
        Some("oauth-refresh-2")
    );
    let committed = std::fs::read(&stored_path).unwrap();
    assert!(
        crate::persistence::credential_state::test_save(
            credentials.clone(),
            &restored_client,
            stored.clone(),
            stored_path.clone()
        )
        .await
        .is_err()
    );
    assert_eq!(std::fs::read(&stored_path).unwrap(), committed); // Duplicate SDK callback registration fails before replacing credentials.
    // A fresh Hagency proof may be reused briefly; after its bounded cache,
    // the next request must use the SDK's rotated access snapshot.
    tokio::time::sleep(std::time::Duration::from_millis(5100)).await;
    assert_eq!(
        native
            .execute(::hagency::native_owner::Command::Projects)
            .await
            .unwrap()["projects"],
        json!([])
    );
    native.shutdown().await;
    assert!(crate::persistence::credential_state::test_shutdown(
        &credentials
    ));
    assert_eq!(
        restored_client.access_token().as_deref(),
        Some("oauth-access-2")
    );
    restored_client.whoami().await.unwrap();
    let prior_requests = fixture.requests.lock().unwrap().len();
    let rejected = crate::hagency::backend::refresh_sdk_oauth(&restored_client, || {
        Err(::hagency::native_owner::NativeError {
            status: 401,
            code: "matrix_account_changed".into(),
        })
    })
    .await
    .unwrap_err();
    assert_eq!(rejected.code, "matrix_account_changed");
    assert_eq!(
        fixture.requests.lock().unwrap().len(),
        prior_requests,
        "stale identity cannot trigger an SDK refresh"
    );
    let checks = std::sync::atomic::AtomicUsize::new(0);
    let late = crate::hagency::backend::refresh_sdk_oauth(&restored_client, || {
        if checks.fetch_add(1, Ordering::AcqRel) == 0 {
            Ok(())
        } else {
            Err(::hagency::native_owner::NativeError {
                status: 401,
                code: "matrix_account_changed".into(),
            })
        }
    })
    .await
    .unwrap_err();
    assert_eq!(
        late.code, "matrix_account_changed",
        "a refresh may finish but its old identity cannot be adopted"
    );
    assert_eq!(checks.load(Ordering::Acquire), 2);
    let requests = fixture.requests.lock().unwrap().clone();
    assert!(
        requests
            .iter()
            .any(|(p, b)| p.contains("/sessions/pasion ") && b["accessToken"] == "oauth-access")
    );
    assert!(requests.iter().any(
        |(p, b)| p.contains("/sessions/current/renew ") && b["accessToken"] == "oauth-access-2"
    ));
    assert!(
        !requests
            .iter()
            .any(|(p, _)| p.contains("/auth/revoke") || p.contains("oauth2/revoke"))
    );
    // A removed account cannot be recreated by a late refresh callback.
    {
        let _guard = crate::persistence::SESSION_IO.lock().unwrap();
        std::fs::remove_file(&stored_path).unwrap();
    }
    restored_client
        .oauth()
        .refresh_access_token()
        .await
        .unwrap();
    assert!(!stored_path.exists());
    let _ = std::fs::remove_dir_all(state);
    assert_eq!(
        fixture
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(p, b)| p.contains("/token ") && b["grant_type"] == "authorization_code")
            .count(),
        1
    );
}
#[test]
fn oauth_http_is_only_permitted_on_loopback() {
    for host in [
        "http://127.0.0.1:8089/",
        "http://[::1]:8089/",
        "https://matrix.example/",
    ] {
        validate_oauth_origin(&Url::parse(host).unwrap()).unwrap();
    }
    for host in [
        "http://192.168.1.1/",
        "http://example.org/",
        "https://user:pass@matrix.example/",
    ] {
        assert!(validate_oauth_origin(&Url::parse(host).unwrap()).is_err());
    }
}

struct SdkSource(Client);
impl ::hagency::native_owner::MatrixTokenSource for SdkSource {
    fn access_token(
        &self,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<
                        ::hagency::native_owner::MatrixAccessToken,
                        ::hagency::native_owner::NativeError,
                    >,
                > + Send
                + '_,
        >,
    > {
        Box::pin(async move {
            Ok(::hagency::native_owner::MatrixAccessToken {
                access_token: self.0.access_token().unwrap(),
                client_id: self.0.oauth().client_id().unwrap().as_str().into(),
            })
        })
    }
}


async fn authorize(
    client: &Client,
    device: Arc<Mutex<Option<String>>>,
    code: &'static str,
) -> anyhow::Result<()> {
    oauth_browser_login(client, false, move |url| complete_authorization(url, device, code)).await
}

async fn complete_authorization(
    authorization: String, device: Arc<Mutex<Option<String>>>, code: &'static str,
) -> anyhow::Result<()> {
    let url = Url::parse(&authorization)?;
    let params: std::collections::HashMap<_, _> = url
        .query_pairs()
        .map(|(a, b)| (a.into_owned(), b.into_owned()))
        .collect();
    *device.lock().unwrap() = Some(
        params["scope"]
            .split_whitespace()
            .find_map(|s| s.split_once("device:").map(|(_, d)| d.to_owned()))
            .unwrap(),
    );
    let mut redirect = Url::parse(&params["redirect_uri"])?;
    redirect
        .query_pairs_mut()
        .append_pair("code", code)
        .append_pair("state", &params["state"]);
    crate::http::client_builder()
        .build()?
        .get(redirect)
        .send()
        .await?;
    Ok(())
}

#[cfg(not(any(target_os = "ios", target_os = "android", target_env = "ohos")))]
#[tokio::test]
async fn oauth_signin_with_missing_history_keys_preserves_old_data_and_saves_new_session() {
    use crate::persistence::{self, credential_state as credentials};
    const NAME: &str = "login::homeserver::oauth_tests::oauth_signin_with_missing_history_keys_preserves_old_data_and_saves_new_session";
    if credentials::tests::isolated_case(NAME, "HAGENCY_MISSING_HISTORY_CHILD") {
        return;
    }

    let fixture = Fixture::new();
    let root = crate::app_data_dir();
    let user = matrix_sdk::ruma::user_id!("@fixture:localhost");
    let path = persistence::session_file_path(user);
    let state = path.parent().unwrap();
    hagency_store::private::directory(state.parent().unwrap()).unwrap();
    hagency_store::private::directory(state).unwrap();
    let mut old = credentials::tests::session_fixture();
    old.user_session = serde_json::from_value(json!({
        "user_id": user, "device_id": "OLD", "access_token": "old-token"
    }))
    .unwrap();
    old.client_session.homeserver = format!("{}/", fixture.origin);
    let retained = path.with_file_name("retained_db.json");
    hagency_store::private::write_new(
        &retained,
        &serde_json::to_vec(&[&old.client_session]).unwrap(),
    )
    .unwrap();
    hagency_store::private::write_new(&path, &serde_json::to_vec(&old).unwrap()).unwrap();
    let original = credentials::tests::fake_service(root);
    credentials::test_load(original.clone(), path.clone())
        .await
        .unwrap();
    assert!(credentials::test_shutdown(&original));
    drop(original);
    let old_session = std::fs::read(&path).unwrap();
    let old_list = std::fs::read(&retained).unwrap();
    let old_db = root.join(&old.client_session.db_path);
    std::fs::create_dir_all(&old_db).unwrap();
    std::fs::write(old_db.join("history"), b"preserved history").unwrap();

    // The same installation and files survive, but its native store lost the keys.
    let service = credentials::tests::install_empty_store(root);
    let candidate = Client::builder()
        .homeserver_url(&fixture.origin)
        .build()
        .await
        .unwrap();
    let fresh = persistence::ClientSessionPersisted {
        homeserver: format!("{}/", fixture.origin),
        db_path: "db_new".into(),
        passphrase: "new-database-secret".into(),
    };
    credentials::register_preauth(&candidate, fresh.clone())
        .await
        .unwrap();
    authorize(&candidate, fixture.device.clone(), "fixture-code")
        .await
        .unwrap();
    let (active, _) = crate::sliding_sync::finish_oauth_login(
        candidate,
        fresh.clone(),
        crate::account_session::epoch(),
    )
    .await
    .unwrap();

    assert_eq!(active.whoami().await.unwrap().user_id, user);
    let saved = credentials::test_load(service, path.clone()).await.unwrap();
    assert_eq!(saved.client_session.db_path, fresh.db_path);
    assert_eq!(saved.client_session.passphrase, fresh.passphrase);
    assert_eq!(
        saved.user_session.meta().device_id.as_str(),
        active.device_id().unwrap().as_str()
    );
    assert!(root.join(&fresh.db_path).is_dir());
    assert_eq!(
        std::fs::read(old_db.join("history")).unwrap(),
        b"preserved history"
    );
    assert_eq!(std::fs::read(retained).unwrap(), old_list);
    let archive = std::fs::read_dir(state)
        .unwrap()
        .flatten()
        .find(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("session.unavailable-")
        })
        .unwrap();
    assert_eq!(std::fs::read(archive.path()).unwrap(), old_session);
    let requests = fixture.requests.lock().unwrap();
    assert_eq!(
        requests
            .iter()
            .filter(|(_, b)| b["grant_type"] == "authorization_code")
            .count(),
        1
    );
    assert!(
        !requests
            .iter()
            .any(|(route, _)| route.contains("/auth/revoke "))
    );
}

#[cfg(not(any(target_os = "ios", target_os = "android", target_env = "ohos")))]
#[tokio::test]
async fn oauth_signin_reports_local_save_failure_and_allows_retry() {
    use crate::persistence::{self, credential_state as credentials};
    const NAME: &str = "login::homeserver::oauth_tests::oauth_signin_reports_local_save_failure_and_allows_retry";
    if credentials::tests::isolated_case(NAME, "HAGENCY_SIGNIN_RETRY_CHILD") {
        return;
    }
    let fixture = Fixture::new();
    credentials::tests::install_empty_store(crate::app_data_dir());
    let user = matrix_sdk::ruma::user_id!("@fixture:localhost");
    let path = persistence::session_file_path(user);
    let state = path.parent().unwrap();
    hagency_store::private::directory(state.parent().unwrap()).unwrap();
    hagency_store::private::directory(state).unwrap();
    let lock = hagency_store::credential_vault::document::Document::open(&path, 1024).unwrap();

    let signin = || async {
        let client = Client::builder().homeserver_url(&fixture.origin).build().await.unwrap();
        let fresh = persistence::ClientSessionPersisted {
            homeserver: format!("{}/", fixture.origin),
            db_path: format!("db_{:016x}", rand::random::<u64>()).into(),
            passphrase: "new-database-secret".into(),
        };
        credentials::register_preauth(&client, fresh.clone()).await.unwrap();
        authorize(&client, fixture.device.clone(), "fixture-code").await.unwrap();
        crate::sliding_sync::finish_oauth_login(client, fresh, crate::account_session::epoch()).await
    };
    let error = signin().await.unwrap_err();
    assert!(error.to_string().contains("could not save your sign-in"));
    assert!(!path.exists());
    drop(lock);
    let (client, _) = signin().await.unwrap();
    assert_eq!(client.whoami().await.unwrap().user_id, user);
    assert!(path.is_file());
}

#[tokio::test]
async fn oauth_reauthentication_mismatch_revokes_only_new_grant_and_retains_previous_session() {
    let fixture = Fixture::new();
    let initial = Client::builder()
        .homeserver_url(&fixture.origin)
        .handle_refresh_tokens()
        .build()
        .await
        .unwrap();
    authorize(&initial, fixture.device.clone(), "fixture-code")
        .await
        .unwrap();
    let saved =
        crate::persistence::PersistedUserSession::from_sdk(initial.session().unwrap()).unwrap();
    let bytes = serde_json::to_vec(&saved).unwrap();
    for code in ["wrong-account-code", "wrong-device-code"] {
        let client = Client::builder()
            .homeserver_url(&fixture.origin)
            .handle_refresh_tokens()
            .build()
            .await
            .unwrap();
        client
            .restore_session(saved.clone().into_sdk())
            .await
            .unwrap();
        let result = authorize(&client, fixture.device.clone(), code).await;
        assert!(result.is_err());
        assert_eq!(serde_json::to_vec(&saved).unwrap(), bytes); // Failed temporary client never replaces the saved session.
        let recovered = Client::builder()
            .homeserver_url(&fixture.origin)
            .build()
            .await
            .unwrap();
        recovered
            .restore_session(saved.clone().into_sdk())
            .await
            .unwrap();
        assert_eq!(recovered.user_id().unwrap().as_str(), "@fixture:localhost");
        assert_eq!(recovered.access_token().as_deref(), Some("oauth-access"));
        assert_eq!(recovered.device_id(), initial.device_id());
    }
    let requests = fixture.requests.lock().unwrap().clone();
    let revoked: Vec<_> = requests
        .iter()
        .filter(|(p, _)| p.contains("/auth/revoke "))
        .collect();
    assert_eq!(revoked.len(), 2);
    assert_eq!(revoked[0].1["token"], "oauth-refresh-wrong");
    assert_eq!(revoked[1].1["token"], "oauth-refresh-wrong-device");
    assert_eq!(
        requests
            .iter()
            .filter(|(p, _)| p.contains("/auth/register "))
            .count(),
        1
    );
    // Even a successful OAuth callback can arrive after account retirement.
    let stale_epoch = crate::account_session::epoch().wrapping_add(1);
    let result = crate::sliding_sync::finish_oauth_login(
        initial,
        crate::persistence::ClientSessionPersisted {
            homeserver: fixture.origin.clone(),
            db_path: "not-written".into(),
            passphrase: "not-written".into(),
        },
        stale_epoch,
    )
    .await;
    assert!(result.is_err());
    assert!(
        fixture
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|(p, b)| p.contains("/auth/revoke ") && b["token"] == "oauth-refresh")
    );
}

#[test]
fn corrupted_oauth_identity_never_falls_back_to_matrix_authentication() {
    for id in [Value::Null, json!(3), json!(""), json!("x".repeat(256))] {
        let value = json!({"oauth_client_id":id,"user_id":"@fixture:localhost","device_id":"DEVICE","access_token":"fixture"});
        assert!(serde_json::from_value::<crate::persistence::PersistedUserSession>(value).is_err());
    }
    assert!(matches!(
        serde_json::from_value::<crate::persistence::PersistedUserSession>(
            json!({"user_id":"@fixture:localhost","device_id":"DEVICE","access_token":"fixture"})
        )
        .unwrap(),
        crate::persistence::PersistedUserSession::Matrix(_)
    ));
}

#[tokio::test]
async fn sdk_refresh_transient_failure_recovers_and_terminal_errors_require_login() {
    let fixture = Fixture::new();
    let client = Client::builder()
        .homeserver_url(&fixture.origin)
        .handle_refresh_tokens()
        .build()
        .await
        .unwrap();
    let device = fixture.device.clone();
    oauth_browser_login(&client, false, move |authorization| async move {
        let url = Url::parse(&authorization).unwrap();
        let params: std::collections::HashMap<String, String> = url
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        *device.lock().unwrap() = params["scope"]
            .split_whitespace()
            .find_map(|s| s.split_once("device:").map(|(_, d)| d.to_owned()));
        let mut redirect = Url::parse(&params["redirect_uri"]).unwrap();
        redirect
            .query_pairs_mut()
            .append_pair("code", "fixture-code")
            .append_pair("state", &params["state"]);
        crate::http::client_builder()
            .build()?
            .get(redirect)
            .send()
            .await?;
        Ok(())
    })
    .await
    .unwrap();
    for (code, status, expected) in [
        ("server_error", 503, "matrix_authorization_unavailable"),
        ("invalid_client", 401, "matrix_authorization_required"),
        ("invalid_grant", 401, "matrix_authorization_required"),
    ] {
        let before = client.access_token().unwrap();
        *fixture.refresh_error.lock().unwrap() = Some(code.into());
        let error = crate::hagency::backend::refresh_sdk_oauth(&client, || Ok(()))
            .await
            .unwrap_err();
        assert_eq!(error.status, status);
        assert_eq!(error.code, expected);
        assert!(!error.code.contains("fixture detail"));
        assert_eq!(
            client.access_token().unwrap(),
            before,
            "failed refresh cannot install credentials"
        );
        *fixture.refresh_error.lock().unwrap() = None;
        crate::hagency::backend::refresh_sdk_oauth(&client, || Ok(()))
            .await
            .unwrap();
        assert_ne!(
            client.access_token().unwrap(),
            before,
            "SDK must retain enough state for an explicit valid recovery"
        );
    }
}

#[cfg(not(any(target_os = "ios", target_os = "android", target_env = "ohos")))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn credential_migration_held_oauth_refresh_after_logout_is_revoke_only() {
    const NAME: &str = "login::homeserver::oauth_tests::credential_migration_held_oauth_refresh_after_logout_is_revoke_only";
    if crate::persistence::credential_state::tests::isolated_case(
        NAME,
        "HAGENCY_HELD_REFRESH_CHILD",
    ) {
        return;
    }
    use crate::persistence::{self, credential_state as credentials};
    let fixture = Fixture::new();
    let client = Client::builder()
        .homeserver_url(&fixture.origin)
        .handle_refresh_tokens()
        .build()
        .await
        .unwrap();
    login_methods(&client).await.unwrap();
    let device = fixture.device.clone();
    oauth_browser_login(&client, false, move |authorization| async move {
        let url = Url::parse(&authorization).unwrap();
        let params: std::collections::HashMap<_, _> = url
            .query_pairs()
            .map(|(a, b)| (a.into_owned(), b.into_owned()))
            .collect();
        *device.lock().unwrap() = params["scope"]
            .split_whitespace()
            .find_map(|scope| scope.split_once("device:").map(|(_, id)| id.to_owned()));
        let mut redirect = Url::parse(&params["redirect_uri"]).unwrap();
        redirect
            .query_pairs_mut()
            .append_pair("code", "fixture-code")
            .append_pair("state", &params["state"]);
        crate::http::client_builder()
            .build()
            .unwrap()
            .get(redirect)
            .send()
            .await
            .unwrap();
        Ok(())
    })
    .await
    .unwrap();
    let root = tempfile::tempdir().unwrap();
    let service = credentials::tests::fake_service(root.path());
    fn path(root: &std::path::Path, user: &matrix_sdk::ruma::UserId) -> std::path::PathBuf {
        let account = crate::accounts::account_dir(root, user);
        hagency_store::private::directory(&account).unwrap();
        let state = account.join("persistent_state");
        hagency_store::private::directory(&state).unwrap();
        state.join("session")
    }
    let old_path = path(root.path(), client.user_id().unwrap());
    let old_session = persistence::FullSessionPersisted {
        client_session: persistence::ClientSessionPersisted {
            homeserver: fixture.origin.clone(),
            db_path: "old-db".into(),
            passphrase: "original-db-secret".into(),
        },
        user_session: persistence::PersistedUserSession::from_sdk(client.session().unwrap())
            .unwrap(),
        sync_token: None,
        sliding_sync_version: persistence::SlidingSyncVersion::None,
    };
    credentials::test_save(service.clone(), &client, old_session, old_path.clone())
        .await
        .unwrap();
    crate::sliding_sync::test_set_current_client(Some(client.clone()));
    let original_bytes = std::fs::read(&old_path).unwrap();
    let new_client = Client::builder()
        .homeserver_url(&fixture.origin)
        .build()
        .await
        .unwrap();
    let new_session: persistence::FullSessionPersisted = serde_json::from_value(json!({
        "client_session":{"homeserver":fixture.origin,"db_path":"new-db","passphrase":"new-original-secret"},
        "user_session":{"user_id":"@new:localhost","device_id":"NEW","access_token":"new-access","refresh_token":"new-refresh"},
        "sliding_sync_version":"None"
    })).unwrap();
    new_client
        .restore_session(new_session.user_session.clone().into_sdk())
        .await
        .unwrap();
    fixture.hold_refresh.store(true, Ordering::Release);
    let original = client.clone();
    let refresh = tokio::spawn(async move { original.oauth().refresh_access_token().await });
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
    while !fixture.refresh_entered.load(Ordering::Acquire) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "actual refresh HTTP never entered"
        );
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
    }
    let pending = credentials::begin_logout(&client).await.unwrap();
    crate::account_session::close().await;
    let new_path = path(root.path(), new_client.user_id().unwrap());
    credentials::test_save(service.clone(), &new_client, new_session, new_path.clone())
        .await
        .unwrap();
    crate::sliding_sync::test_set_current_client(Some(new_client));
    let new_bytes = std::fs::read(&new_path).unwrap();
    fixture.release_refresh.store(true, Ordering::Release);
    refresh.await.unwrap().unwrap();
    assert_eq!(client.access_token().as_deref(), Some("oauth-access-2"));
    let actual = credentials::test_revoke_snapshot(service.clone(), pending.clone())
        .await
        .unwrap();
    assert!(
        matches!(actual, persistence::PersistedUserSession::OAuth { user, .. } if user.tokens.access_token == "oauth-access-2" && user.tokens.refresh_token.as_deref() == Some("oauth-refresh-2"))
    );
    assert_eq!(std::fs::read(&old_path).unwrap(), original_bytes);
    assert_eq!(std::fs::read(&new_path).unwrap(), new_bytes);
    assert!(
        credentials::test_retry_revocation(service.clone(), pending)
            .await
            .unwrap()
    );
    let requests = fixture.requests.lock().unwrap().clone();
    let tokens: Vec<_> = requests
        .iter()
        .filter(|(route, _)| route.contains("/auth/revoke "))
        .map(|(_, body)| body["token"].as_str().unwrap())
        .collect();
    assert!(tokens.contains(&"oauth-access-2") && tokens.contains(&"oauth-refresh-2"));
    let original_weak = client.downgrade();
    drop(client);
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
    while original_weak.get().is_some() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "original SDK did not end"
        );
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
    }
    let error = credentials::test_load(service.clone(), old_path)
        .await
        .unwrap_err();
    assert_eq!(
        error.downcast_ref::<hagency_store::credential_vault::Error>(),
        Some(&hagency_store::credential_vault::Error::SessionRetired),
        "completed revoke tombstone is never an authentication source"
    );
    assert_eq!(std::fs::read(&new_path).unwrap(), new_bytes);
    crate::sliding_sync::test_set_current_client(None);
    assert!(credentials::test_shutdown(&service));
}

fn dispatch_app_open_url(raw_url: String) -> Vec<makepad_widgets::Action> {
    use makepad_widgets::{
        Cx,
        makepad_platform::event::{AppOpenEvent, AppOpenItem, AppOpenSource},
    };
    let event = AppOpenEvent {
        source: AppOpenSource::System,
        items: vec![AppOpenItem::Url(raw_url)],
    };
    let mut cx = Cx::new(Box::new(|_, _| {}));
    cx.capture_actions(|cx| crate::matrix_links::handle_app_open(cx, &event))
}

#[tokio::test]
async fn android_app_open_delivers_once_only_to_a_live_login() {
    use crate::login::android_callback::deliver;
    let _serial = MOBILE_OAUTH_TEST_LOCK.lock().await;
    let stale = "org.hagency.hagency:/oauth/callback?code=stale&state=old";
    deliver(stale, false);
    for uri in [
        MOBILE_OAUTH_REDIRECT_URI,
        MOBILE_OAUTH_REDIRECT_URI_DOUBLE_SLASH,
    ] {
        let (mut rx, _guard) = register_mobile_oauth_waiter();
        deliver(stale, true);
        deliver("https://example.org/", false);
        assert!(matches!(
            rx.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        ));
        let callback = format!("{uri}?code=fixture&state=test");
        deliver(&callback, false);
        deliver(stale, false);
        assert_eq!(rx.try_recv().unwrap().unwrap(), callback);
        assert!(!has_pending_mobile_oauth());
    }
}

#[tokio::test]
async fn mobile_oauth_app_open_callback_completes_dcr_pkce_token_exchange_and_whoami() {
    let _serial = MOBILE_OAUTH_TEST_LOCK.lock().await;
    let fixture = Fixture::with_registration(true);
    let client = Client::builder()
        .homeserver_url(&fixture.origin)
        .handle_refresh_tokens()
        .build()
        .await
        .unwrap();
    let device = fixture.device.clone();

    oauth_mobile_login_with_metadata(&client, true, None, None, move |launch| async move {
        assert!(has_pending_mobile_oauth());
        assert!(is_mobile_oauth_session_pending(launch.session_id));

        let url = Url::parse(&launch.url).unwrap();
        let params: std::collections::HashMap<String, String> = url
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        assert_eq!(url.path(), "/auth/authorize");
        assert_eq!(params["prompt"], "create");
        assert_eq!(params["code_challenge_method"], "S256");
        assert!(!params["code_challenge"].is_empty());
        assert_eq!(params["redirect_uri"], MOBILE_OAUTH_REDIRECT_URI);

        *device.lock().unwrap() = Some(
            params["scope"]
                .split_whitespace()
                .find_map(|s| s.split_once("device:").map(|(_, d)| d.to_owned()))
                .unwrap(),
        );

        let mut callback = Url::parse(MOBILE_OAUTH_REDIRECT_URI).unwrap();
        callback
            .query_pairs_mut()
            .append_pair("code", "fixture-code")
            .append_pair("state", &params["state"]);

        let actions = dispatch_app_open_url(callback.to_string());
        assert!(
            actions.is_empty(),
            "mobile OAuth AppOpen callback must be consumed without emitting Matrix link actions"
        );
        // Dual-insurance idempotency: a duplicate iOS AuthSession completion for the
        // same session after AppOpen already took the waiter must be a no-op.
        assert!(!complete_mobile_oauth_session(
            launch.session_id,
            Ok("org.hagency.hagency:/oauth/callback?code=wrong-account-code&state=stale".into()),
        ));
        Ok(())
    })
    .await
    .unwrap();

    assert!(!has_pending_mobile_oauth());
    assert_eq!(client.user_id().unwrap().as_str(), "@fixture:localhost");
    assert!(client.oauth().full_session().is_some());

    let requests = fixture.requests.lock().unwrap().clone();
    let (_, register_payload) = requests
        .iter()
        .find(|(route, _)| route.contains("/auth/register "))
        .expect("mobile OAuth must perform DCR against /auth/register");
    assert_eq!(register_payload["client_name"], "Hagency");
    assert_eq!(register_payload["application_type"], "native");
    assert_eq!(register_payload["client_uri"], "https://hagency.org/");
    assert_eq!(
        register_payload["redirect_uris"],
        json!([MOBILE_OAUTH_REDIRECT_URI])
    );
    let (_, token_payload) = requests
        .iter()
        .find(|(route, body)| {
            route.contains("/auth/token ") && body["grant_type"] == "authorization_code"
        })
        .expect("mobile OAuth must exchange authorization_code");
    assert_eq!(token_payload["redirect_uri"], MOBILE_OAUTH_REDIRECT_URI);
    assert!(requests.iter().any(|(route, _)| route.contains("/whoami ")));
}

#[tokio::test]
async fn mobile_oauth_rejects_invalid_callbacks_and_recovers_cleanly() {
    let _serial = MOBILE_OAUTH_TEST_LOCK.lock().await;
    for valid in [
        "org.hagency.hagency:/oauth/callback?code=fixture-code&state=s",
        "ORG.HAGENCY.HAGENCY:/oauth/callback?code=fixture-code&state=s",
        "org.hagency.hagency://oauth/callback?code=fixture-code&state=s",
        "ORG.HAGENCY.HAGENCY://oauth/callback?code=fixture-code&state=s",
    ] {
        assert!(
            is_mobile_oauth_callback_prefix(valid),
            "expected valid callback prefix to match: {valid}"
        );
        assert!(
            validate_mobile_oauth_callback_url(valid).is_ok(),
            "expected valid callback URL to be accepted: {valid}"
        );
    }
    for bad in [
        "not a url",
        "http://127.0.0.1:8080/?code=fixture-code&state=s",
        "https://oauth/callback?code=fixture-code&state=s",
        "rinx://oauth/callback?code=fixture-code&state=s",
        "org.hagency.hagency://evil/callback?code=fixture-code&state=s",
        "org.hagency.hagency://login?loginToken=abc",
        "org.hagency.hagency://oauth:8443/callback?code=fixture-code&state=s",
        "org.hagency.hagency://user@oauth/callback?code=fixture-code&state=s",
        "org.hagency.hagency://oauth/callback/extra?code=fixture-code&state=s",
        "org.hagency.hagency://oauth/callback",
        "org.hagency.hagency://oauth/callback?",
        "org.hagency.hagency:///oauth/callback?code=fixture-code&state=s",
        "org.hagency.hagency:/oauth/other?code=fixture-code&state=s",
        "org.hagency.hagency:/oauth/callback/extra?code=fixture-code&state=s",
        "org.hagency.hagency:/oauth/callback",
        "org.hagency.hagency:/oauth/callback?",
    ] {
        assert!(
            validate_mobile_oauth_callback_url(bad).is_err(),
            "expected invalid callback URL to be rejected: {bad}"
        );
    }
    let oversized = format!(
        "{MOBILE_OAUTH_REDIRECT_URI}?code={}&state=s",
        "a".repeat(9000)
    );
    assert!(validate_mobile_oauth_callback_url(&oversized).is_err());

    let fixture = Fixture::new();
    let client = Client::builder()
        .homeserver_url(&fixture.origin)
        .handle_refresh_tokens()
        .build()
        .await
        .unwrap();

    // 1) Invalid path delivered via AppOpen is intercepted, rejected, and cleans up PKCE state.
    let err = oauth_mobile_login_with_metadata(&client, false, None, None, |launch| async move {
        let actions = dispatch_app_open_url(
            "org.hagency.hagency:/oauth/callback/extra?code=fixture-code&state=bad".into(),
        );
        assert!(actions.is_empty());
        assert!(!is_mobile_oauth_session_pending(launch.session_id));
        Ok(())
    })
    .await
    .unwrap_err();
    assert!(err.to_string().contains("Unexpected OAuth callback destination"));
    assert!(!has_pending_mobile_oauth());
    assert!(client.session().is_none());

    // 2) Wrong host delivered via iOS AuthSession completion is rejected and cleans up PKCE state.
    let err = oauth_mobile_login_with_metadata(&client, false, None, None, |launch| async move {
        assert!(complete_mobile_oauth_session(
            launch.session_id,
            Ok("org.hagency.hagency://evil/callback?code=fixture-code&state=bad".into()),
        ));
        Ok(())
    })
    .await
    .unwrap_err();
    assert!(err.to_string().contains("Unexpected OAuth callback destination"));
    assert!(!has_pending_mobile_oauth());
    assert!(client.session().is_none());

    // 3) Tampered CSRF state is rejected by SDK and cleans up without token exchange.
    let err = oauth_mobile_login_with_metadata(&client, false, None, None, |_launch| async move {
        let actions = dispatch_app_open_url(
            "org.hagency.hagency:/oauth/callback?code=fixture-code&state=forged-state".into(),
        );
        assert!(actions.is_empty());
        Ok(())
    })
    .await
    .unwrap_err();
    assert!(!err.to_string().is_empty());
    assert!(!has_pending_mobile_oauth());
    assert!(client.session().is_none());
    assert!(
        !fixture
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|(route, _)| route.contains("/auth/token ")),
        "rejected callbacks must never exchange tokens"
    );

    // 4) Subsequent valid iOS AuthSession completion on the same client succeeds.
    let device = fixture.device.clone();
    oauth_mobile_login_with_metadata(&client, false, None, None, move |launch| async move {
        let url = Url::parse(&launch.url).unwrap();
        let params: std::collections::HashMap<String, String> = url
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        *device.lock().unwrap() = params["scope"]
            .split_whitespace()
            .find_map(|s| s.split_once("device:").map(|(_, d)| d.to_owned()));
        let mut callback = Url::parse(MOBILE_OAUTH_REDIRECT_URI).unwrap();
        callback
            .query_pairs_mut()
            .append_pair("code", "fixture-code")
            .append_pair("state", &params["state"]);
        assert!(complete_mobile_oauth_session(
            launch.session_id,
            Ok(callback.to_string()),
        ));
        Ok(())
    })
    .await
    .unwrap();
    assert_eq!(client.user_id().unwrap().as_str(), "@fixture:localhost");
    assert!(!has_pending_mobile_oauth());
}

#[tokio::test]
async fn mobile_oauth_account_or_device_mismatch_revokes_only_new_grant() {
    let _serial = MOBILE_OAUTH_TEST_LOCK.lock().await;
    let fixture = Fixture::new();
    let initial = Client::builder()
        .homeserver_url(&fixture.origin)
        .handle_refresh_tokens()
        .build()
        .await
        .unwrap();
    let device = fixture.device.clone();
    oauth_mobile_login_with_metadata(&initial, false, None, None, move |launch| async move {
        let url = Url::parse(&launch.url).unwrap();
        let params: std::collections::HashMap<String, String> = url
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        *device.lock().unwrap() = params["scope"]
            .split_whitespace()
            .find_map(|s| s.split_once("device:").map(|(_, d)| d.to_owned()));
        let mut callback = Url::parse(MOBILE_OAUTH_REDIRECT_URI).unwrap();
        callback
            .query_pairs_mut()
            .append_pair("code", "fixture-code")
            .append_pair("state", &params["state"]);
        assert!(dispatch_app_open_url(callback.to_string()).is_empty());
        Ok(())
    })
    .await
    .unwrap();

    let expected_owner = initial.user_id().unwrap().to_owned();
    let expected_device = initial.device_id().unwrap().to_owned();
    let registered_client_id = initial.oauth().client_id().unwrap().clone();

    for code in ["wrong-account-code", "wrong-device-code"] {
        let candidate = Client::builder()
            .homeserver_url(&fixture.origin)
            .handle_refresh_tokens()
            .build()
            .await
            .unwrap();
        candidate
            .oauth()
            .restore_registered_client(registered_client_id.clone());
        let device = fixture.device.clone();
        let result = oauth_mobile_login_with_metadata(
            &candidate,
            false,
            Some((expected_owner.clone(), expected_device.clone())),
            None,
            move |launch| async move {
                let url = Url::parse(&launch.url).unwrap();
                let params: std::collections::HashMap<String, String> = url
                    .query_pairs()
                    .map(|(k, v)| (k.into_owned(), v.into_owned()))
                    .collect();
                *device.lock().unwrap() = params["scope"]
                    .split_whitespace()
                    .find_map(|s| s.split_once("device:").map(|(_, d)| d.to_owned()));
                let mut callback = Url::parse(MOBILE_OAUTH_REDIRECT_URI).unwrap();
                callback
                    .query_pairs_mut()
                    .append_pair("code", code)
                    .append_pair("state", &params["state"]);
                assert!(dispatch_app_open_url(callback.to_string()).is_empty());
                Ok(())
            },
        )
        .await;
        assert!(result.is_err(), "mismatch code {code} must fail verification");
        assert!(!has_pending_mobile_oauth());
    }

    let requests = fixture.requests.lock().unwrap().clone();
    let revoked: Vec<_> = requests
        .iter()
        .filter(|(route, _)| route.contains("/auth/revoke "))
        .collect();
    assert_eq!(revoked.len(), 2);
    assert_eq!(revoked[0].1["token"], "oauth-refresh-wrong");
    assert_eq!(revoked[1].1["token"], "oauth-refresh-wrong-device");
    assert_eq!(initial.access_token().as_deref(), Some("oauth-access"));
}

#[tokio::test]
async fn mobile_oauth_cancel_and_session_replacement_leave_no_zombie_waiters() {
    let _serial = MOBILE_OAUTH_TEST_LOCK.lock().await;
    let fixture = Fixture::new();

    // 1) Explicit UI Cancel (`cancel_pending_mobile_oauth`) wakes the waiter,
    //    aborts PKCE state, marks error as cancelled, and leaves no zombie slot.
    let client_cancel = Client::builder()
        .homeserver_url(&fixture.origin)
        .build()
        .await
        .unwrap();
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        oauth_mobile_login_with_metadata(&client_cancel, false, None, None, |launch| async move {
            ready_tx.send(launch.session_id).unwrap();
            Ok(())
        })
        .await
    });
    let cancelled_sid = ready_rx.await.unwrap();
    assert!(is_mobile_oauth_session_pending(cancelled_sid));
    assert!(cancel_pending_mobile_oauth());
    assert!(!cancel_pending_mobile_oauth());
    let cancel_err = task.await.unwrap().unwrap_err();
    assert!(is_oauth_cancelled(&cancel_err));
    assert!(!has_pending_mobile_oauth());

    // 2) Starting a new mobile OAuth attempt cancels any previous pending attempt,
    //    and a late iOS callback from the superseded attempt cannot disturb the new one.
    let client_first = Client::builder()
        .homeserver_url(&fixture.origin)
        .build()
        .await
        .unwrap();
    let (first_tx, first_rx) = tokio::sync::oneshot::channel();
    let first_task = tokio::spawn(async move {
        oauth_mobile_login_with_metadata(&client_first, false, None, None, |launch| async move {
            first_tx.send(launch.session_id).unwrap();
            Ok(())
        })
        .await
    });
    let first_sid = first_rx.await.unwrap();
    assert!(is_mobile_oauth_session_pending(first_sid));

    let client_second = Client::builder()
        .homeserver_url(&fixture.origin)
        .handle_refresh_tokens()
        .build()
        .await
        .unwrap();
    let device = fixture.device.clone();
    let (second_tx, second_rx) = tokio::sync::oneshot::channel();
    let second_task = tokio::spawn(async move {
        oauth_mobile_login_with_metadata(
            &client_second,
            false,
            None,
            None,
            move |launch| async move {
                let url = Url::parse(&launch.url).unwrap();
                let params: std::collections::HashMap<String, String> = url
                    .query_pairs()
                    .map(|(k, v)| (k.into_owned(), v.into_owned()))
                    .collect();
                *device.lock().unwrap() = params["scope"]
                    .split_whitespace()
                    .find_map(|s| s.split_once("device:").map(|(_, d)| d.to_owned()));
                second_tx
                    .send((launch.session_id, params["state"].clone()))
                    .unwrap();
                Ok(())
            },
        )
        .await
        .map(|()| client_second)
    });
    let (second_sid, second_state) = second_rx.await.unwrap();
    let first_err = first_task.await.unwrap().unwrap_err();
    assert!(is_oauth_cancelled(&first_err));
    assert!(is_mobile_oauth_session_pending(second_sid));

    // Late iOS error/cancel from superseded first_sid must not affect second_sid.
    assert!(!complete_mobile_oauth_session(
        first_sid,
        Err(MobileOAuthError::failed("late stale completion")),
    ));
    assert!(is_mobile_oauth_session_pending(second_sid));

    let mut callback = Url::parse(MOBILE_OAUTH_REDIRECT_URI).unwrap();
    callback
        .query_pairs_mut()
        .append_pair("code", "fixture-code")
        .append_pair("state", &second_state);
    assert!(dispatch_app_open_url(callback.to_string()).is_empty());

    let signed_in = second_task.await.unwrap().unwrap();
    assert_eq!(signed_in.user_id().unwrap().as_str(), "@fixture:localhost");
    assert!(!has_pending_mobile_oauth());
}

#[tokio::test]
async fn ohos_bridge_deliver_open_url_drives_pkce_login_for_single_and_double_slash_callbacks() {
    use crate::login::ohos_bridge;
    let _serial = MOBILE_OAUTH_TEST_LOCK.lock().await;
    let _bridge_serial = ohos_bridge::OHOS_BRIDGE_TEST_LOCK.lock().await;
    ohos_bridge::reset_for_tests();

    // Verify both RFC 8252 single-slash and HarmonyOS double-slash callbacks complete
    // DCR + PKCE via `rinx_request_open_url` / `rinx_take_open_url` + `rinx_deliver_open_url`.
    for callback_base in [
        MOBILE_OAUTH_REDIRECT_URI,
        MOBILE_OAUTH_REDIRECT_URI_DOUBLE_SLASH,
    ] {
        let fixture = Fixture::with_registration(true);
        let client = Client::builder()
            .homeserver_url(&fixture.origin)
            .handle_refresh_tokens()
            .build()
            .await
            .unwrap();
        let device = fixture.device.clone();

        oauth_mobile_login_with_metadata(&client, true, None, None, move |launch| async move {
            ohos_bridge::request_open_oauth_url(&launch.url)
                .expect("OAuth authorize URL must pass OHOS outbound URL filter");
            let polled = ohos_bridge::rinx_take_open_url();
            assert_eq!(polled, launch.url);
            assert_eq!(ohos_bridge::rinx_take_open_url(), "");

            let url = Url::parse(&polled).unwrap();
            let params: std::collections::HashMap<String, String> = url
                .query_pairs()
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect();
            assert_eq!(params["redirect_uri"], MOBILE_OAUTH_REDIRECT_URI);
            assert_eq!(params["code_challenge_method"], "S256");
            *device.lock().unwrap() = params["scope"]
                .split_whitespace()
                .find_map(|s| s.split_once("device:").map(|(_, d)| d.to_owned()));

            let mut callback = Url::parse(callback_base).unwrap();
            callback
                .query_pairs_mut()
                .append_pair("code", "fixture-code")
                .append_pair("state", &params["state"]);

            assert!(ohos_bridge::rinx_deliver_open_url(callback.to_string()));
            assert_eq!(ohos_bridge::pending_incoming_open_url_count(), 1);
            assert_eq!(ohos_bridge::process_incoming_open_urls(), 1);
            assert_eq!(ohos_bridge::pending_incoming_open_url_count(), 0);
            Ok(())
        })
        .await
        .unwrap();

        assert_eq!(client.user_id().unwrap().as_str(), "@fixture:localhost");
        assert!(client.oauth().full_session().is_some());
        assert!(!has_pending_mobile_oauth());
    }

    // Tampered PKCE state delivered via `rinx_deliver_open_url` must be rejected without token exchange.
    let fixture = Fixture::new();
    let client = Client::builder()
        .homeserver_url(&fixture.origin)
        .handle_refresh_tokens()
        .build()
        .await
        .unwrap();
    let err = oauth_mobile_login_with_metadata(&client, false, None, None, |launch| async move {
        ohos_bridge::request_open_oauth_url(&launch.url).unwrap();
        let _ = ohos_bridge::rinx_take_open_url();
        assert!(ohos_bridge::rinx_deliver_open_url(
            "org.hagency.hagency://oauth/callback?code=fixture-code&state=tampered-state".into()
        ));
        assert_eq!(ohos_bridge::process_incoming_open_urls(), 1);
        Ok(())
    })
    .await
    .unwrap_err();
    assert!(!err.to_string().is_empty());
    assert!(!has_pending_mobile_oauth());
    assert!(client.session().is_none());
    assert!(
        !fixture
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|(route, _)| route.contains("/auth/token ")),
        "forged state delivered via OHOS bridge must never exchange tokens"
    );

    // CancelSsoLogin (`cancel_pending_mobile_oauth`) clears unconsumed OAuth launch URLs
    // and wakes the waiter with a cancellation error.
    let client_cancel = Client::builder()
        .homeserver_url(&fixture.origin)
        .build()
        .await
        .unwrap();
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        oauth_mobile_login_with_metadata(&client_cancel, false, None, None, |launch| async move {
            ohos_bridge::request_open_oauth_url(&launch.url).unwrap();
            ready_tx.send(()).unwrap();
            Ok(())
        })
        .await
    });
    ready_rx.await.unwrap();
    assert!(ohos_bridge::rinx_request_open_url(
        "https://hagency.org/privacy".into()
    ));
    assert!(cancel_pending_mobile_oauth());
    let cancel_err = task.await.unwrap().unwrap_err();
    assert!(is_oauth_cancelled(&cancel_err));
    assert!(!has_pending_mobile_oauth());
    // Unconsumed OAuth launch URL was purged, while the unrelated external URL remains in FIFO.
    assert_eq!(ohos_bridge::rinx_take_open_url(), "https://hagency.org/privacy");
    assert_eq!(ohos_bridge::rinx_take_open_url(), "");
}
