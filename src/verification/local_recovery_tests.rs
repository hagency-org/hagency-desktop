use super::*;
use crate::settings::crypto_settings::test_support::install_link_client;
use matrix_sdk::config::SyncSettings;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex as StdMutex};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate, matchers::any};

const USER: &str = "@alice:example.org";
const NEW_DEVICE: &str = "RELOGINDEV";
const OLD_DEVICE: &str = "OLDVERIFIED";

#[derive(Default)]
struct SingleSessionHomeState {
    devices: std::collections::BTreeMap<String, Value>,
    master_key: Option<Value>,
    self_signing_key: Option<Value>,
    user_signing_key: Option<Value>,
    default_recovery_key: Option<Value>,
    to_device_sent: usize,
}

#[derive(Clone, Default)]
struct SingleSessionHomeserver(Arc<StdMutex<SingleSessionHomeState>>);

impl Respond for SingleSessionHomeserver {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let mut home = self.0.lock().unwrap();
        let path = request.url.path().to_owned();
        let body: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
        let ok = |value: Value| ResponseTemplate::new(200).set_body_json(value);
        let missing = || {
            ResponseTemplate::new(404)
                .set_body_json(json!({"errcode": "M_NOT_FOUND", "error": "Not found"}))
        };

        if path.ends_with("/sync") {
            return ok(json!({"next_batch": "s1"}));
        }
        if path.ends_with("/keys/upload") {
            if let Some(device) = body.get("device_keys").filter(|v| v.is_object()) {
                let id = device["device_id"].as_str().unwrap().to_owned();
                home.devices.insert(id, device.clone());
            }
            return ok(json!({"one_time_key_counts": {"signed_curve25519": 50}}));
        }
        if path.ends_with("/keys/device_signing/upload") {
            home.master_key = Some(body["master_key"].clone());
            home.self_signing_key = Some(body["self_signing_key"].clone());
            home.user_signing_key = Some(body["user_signing_key"].clone());
            return ok(json!({}));
        }
        if path.ends_with("/keys/signatures/upload") {
            return ok(json!({"failures": {}}));
        }
        if path.ends_with("/keys/query") {
            let mut reply = json!({
                "failures": {},
                "device_keys": { USER: home.devices },
            });
            if let Some(key) = &home.master_key {
                reply["master_keys"] = json!({ USER: key });
            }
            if let Some(key) = &home.self_signing_key {
                reply["self_signing_keys"] = json!({ USER: key });
            }
            if let Some(key) = &home.user_signing_key {
                reply["user_signing_keys"] = json!({ USER: key });
            }
            return ok(reply);
        }
        if path.contains("/account_data/m.secret_storage.default_key") {
            return match &home.default_recovery_key {
                Some(val) => ok(val.clone()),
                None => missing(),
            };
        }
        if path.contains("/sendToDevice/") {
            home.to_device_sent += 1;
            return ok(json!({}));
        }
        missing()
    }
}

async fn make_client(server_url: &str, device_id: &str) -> Client {
    let client = Client::builder()
        .http_client(matrix_sdk::reqwest::Client::builder().no_proxy().build().unwrap())
        .homeserver_url(server_url)
        .server_versions([matrix_sdk::ruma::api::MatrixVersion::V1_11])
        .build()
        .await
        .unwrap();
    client
        .matrix_auth()
        .restore_session(
            serde_json::from_value(json!({
                "access_token": format!("tok_{device_id}"),
                "user_id": USER,
                "device_id": device_id,
            }))
            .unwrap(),
            Default::default(),
        )
        .await
        .unwrap();
    client
        .sync_once(SyncSettings::default().timeout(Duration::ZERO))
        .await
        .unwrap();
    client
}

struct SinkGuard;
impl Drop for SinkGuard {
    fn drop(&mut self) {
        TEST_ACTION_SINK.lock().unwrap().take();
        install_link_client(None);
    }
}

static LOCAL_RECOVERY_TEST_LOCK: StdMutex<()> = StdMutex::new(());

fn run_isolated(name: &str, body: impl FnOnce()) {
    let exe = std::env::current_exe().expect("test binary path");
    let is_jit_runner = exe
        .file_stem()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s == "makepad" || s == "relax");
    if !is_jit_runner
        && std::env::var("HAGENCY_LOCAL_RECOVERY_VERIFY_TEST").as_deref() != Ok(name)
    {
        let profile = tempfile::tempdir().expect("create isolated test profile dir");
        let output = std::process::Command::new(exe)
            .args(["--exact", name, "--nocapture", "--test-threads=1"])
            .env("HAGENCY_LOCAL_RECOVERY_VERIFY_TEST", name)
            .env("HAGENCY_DESKTOP_DATA_DIR", profile.path())
            .output()
            .expect("spawn isolated local-recovery verification test");
        assert!(
            output.status.success(),
            "isolated test `{name}` failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "isolated test `{name}` did not report 1 passed:\n{}",
            String::from_utf8_lossy(&output.stdout)
        );
        return;
    }
    let _guard = LOCAL_RECOVERY_TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    body();
}

async fn run_single_session_case(default_recovery_key: Option<Value>) -> (VerificationRequestActionState, usize) {
    let server = MockServer::start().await;
    let home = SingleSessionHomeserver::default();
    home.0.lock().unwrap().default_recovery_key = default_recovery_key;
    Mock::given(any())
        .respond_with(home.clone())
        .mount(&server)
        .await;

    // Simulate the old verified session bootstrapping cross-signing, then signing out.
    let old = make_client(&server.uri(), OLD_DEVICE).await;
    old.encryption().bootstrap_cross_signing(None).await.unwrap();
    home.0.lock().unwrap().devices.remove(OLD_DEVICE);
    drop(old);

    // User signs back in on the same computer with a new device ID.
    let current = make_client(&server.uri(), NEW_DEVICE).await;
    install_link_client(Some(current.clone()));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    *TEST_ACTION_SINK.lock().unwrap() = Some(tx);
    let _guard = SinkGuard;

    request_self_verification_handler(current).await;

    let scoped = tokio::time::timeout(Duration::from_secs(3), rx.recv())
        .await
        .expect("single-session self-verification must open local recovery prompt")
        .expect("action sink closed");
    let state = match scoped.action {
        VerificationAction::RequestReceived(state) => state,
        other => panic!("expected RequestReceived, got {other:?}"),
    };
    let to_device_sent = home.0.lock().unwrap().to_device_sent;
    (state, to_device_sent)
}

#[test]
fn single_session_self_verification_offers_local_recovery_when_configured() {
    run_isolated(
        "verification::local_recovery_tests::single_session_self_verification_offers_local_recovery_when_configured",
        || {
            crate::account_session::open();
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                let (state, to_device_sent) =
                    run_single_session_case(Some(json!({"key": "recovery-key-1"}))).await;
                assert_eq!(
                    to_device_sent, 0,
                    "single session must not send an unreachable to-device verification request"
                );
                assert!(state.is_self_verification());
                assert!(state.we_started());
                assert!(state.response_sender.is_none());
                assert_eq!(
                    state.local_recovery(),
                    Some(LocalRecoveryOptions {
                        recovery_configured: true,
                        single_session: true,
                        can_reset_identity: true,
                    })
                );
            });
        },
    );
}

#[test]
fn single_session_self_verification_without_recovery_offers_reset_path_only() {
    run_isolated(
        "verification::local_recovery_tests::single_session_self_verification_without_recovery_offers_reset_path_only",
        || {
            crate::account_session::open();
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                let (state, to_device_sent) = run_single_session_case(None).await;
                assert_eq!(to_device_sent, 0);
                assert_eq!(
                    state.local_recovery(),
                    Some(LocalRecoveryOptions {
                        recovery_configured: false,
                        single_session: true,
                        can_reset_identity: true,
                    })
                );
            });
        },
    );
}
