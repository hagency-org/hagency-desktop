use super::*;
use crate::settings::crypto_settings::test_support::install_link_client;
use matrix_sdk::{
    config::SyncSettings,
    encryption::verification::{SasState, VerificationRequestState},
    ruma::{device_id, user_id},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex as StdMutex},
};
use tokio::sync::Notify;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate, matchers::any};

const USER: &str = "@alice:example.org";
const RECEIVER_DEVICE: &str = "RECEIVER";
const SENDER_DEVICE: &str = "NEWDEV";
const RECEIVER_TOKEN: &str = "tok_receiver";
const SENDER_TOKEN: &str = "tok_sender";

#[derive(Default)]
struct HomeState {
    devices: BTreeMap<String, Value>,
    to_device_queues: BTreeMap<String, VecDeque<Value>>,
    device_list_changed: BTreeMap<String, bool>,
    sent_to_device_types: Vec<(String, String)>,
    keys_query_count: usize,
    sync_counter: u64,
}

#[derive(Clone)]
struct VerificationHomeserver {
    state: Arc<StdMutex<HomeState>>,
    keys_query_started: Option<Arc<Notify>>,
    keys_query_delay: Option<Arc<StdMutex<Option<Duration>>>>,
}

impl VerificationHomeserver {
    fn new() -> Self {
        Self {
            state: Arc::new(StdMutex::new(HomeState::default())),
            keys_query_started: None,
            keys_query_delay: None,
        }
    }

    fn with_keys_query_delay(
        started: Arc<Notify>,
        delay: Arc<StdMutex<Option<Duration>>>,
    ) -> Self {
        Self {
            state: Arc::new(StdMutex::new(HomeState::default())),
            keys_query_started: Some(started),
            keys_query_delay: Some(delay),
        }
    }

    fn device_for_auth(request: &Request) -> Option<&'static str> {
        let auth = request.headers.get("authorization")?.to_str().ok()?;
        if auth.ends_with(RECEIVER_TOKEN) {
            Some(RECEIVER_DEVICE)
        } else if auth.ends_with(SENDER_TOKEN) {
            Some(SENDER_DEVICE)
        } else {
            None
        }
    }
}

impl Respond for VerificationHomeserver {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let path = request.url.path().to_owned();
        let body: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
        let caller = Self::device_for_auth(request).unwrap_or(RECEIVER_DEVICE);
        let ok = |value: Value| ResponseTemplate::new(200).set_body_json(value);

        if path.ends_with("/keys/upload") {
            let mut home = self.state.lock().unwrap();
            if let Some(device) = body.get("device_keys").filter(|v| v.is_object()) {
                let id = device["device_id"].as_str().unwrap().to_owned();
                home.devices.insert(id, device.clone());
            }
            return ok(json!({"one_time_key_counts": {"signed_curve25519": 50}}));
        }

        if path.ends_with("/keys/query") {
            let delay = self
                .keys_query_delay
                .as_ref()
                .and_then(|slot| *slot.lock().unwrap());
            if let Some(started) = &self.keys_query_started {
                started.notify_waiters();
            }
            let mut home = self.state.lock().unwrap();
            home.keys_query_count += 1;
            let response = ok(json!({
                "failures": {},
                "device_keys": { USER: home.devices },
            }));
            return match delay {
                Some(delay) => response.set_delay(delay),
                None => response,
            };
        }

        if path.ends_with("/keys/signatures/upload") {
            return ok(json!({"failures": {}}));
        }

        if let Some(rest) = path.split("/sendToDevice/").nth(1) {
            let event_type = rest.split('/').next().unwrap_or("").to_owned();
            let mut home = self.state.lock().unwrap();
            home.sent_to_device_types
                .push((caller.to_owned(), event_type.clone()));
            if let Some(users) = body.get("messages").and_then(|v| v.as_object()) {
                for (_user, devices) in users {
                    for (target_device, content) in
                        devices.as_object().into_iter().flatten()
                    {
                        let event = json!({
                            "type": event_type,
                            "sender": USER,
                            "content": content,
                        });
                        if target_device == "*" {
                            for dev in [RECEIVER_DEVICE, SENDER_DEVICE] {
                                if dev != caller {
                                    home.to_device_queues
                                        .entry(dev.to_owned())
                                        .or_default()
                                        .push_back(event.clone());
                                }
                            }
                        } else {
                            home.to_device_queues
                                .entry(target_device.clone())
                                .or_default()
                                .push_back(event);
                        }
                    }
                }
            }
            return ok(json!({}));
        }

        if path.ends_with("/sync") {
            let mut home = self.state.lock().unwrap();
            home.sync_counter += 1;
            let next_batch = format!("s{}", home.sync_counter);
            let events: Vec<Value> = home
                .to_device_queues
                .entry(caller.to_owned())
                .or_default()
                .drain(..)
                .collect();
            let changed = if home
                .device_list_changed
                .remove(caller)
                .unwrap_or(false)
            {
                vec![USER]
            } else {
                vec![]
            };
            return ok(json!({
                "next_batch": next_batch,
                "device_lists": { "changed": changed },
                "to_device": { "events": events },
            }));
        }

        ResponseTemplate::new(404)
            .set_body_json(json!({"errcode": "M_NOT_FOUND", "error": "Not found"}))
    }
}

async fn make_client(server_url: &str, device: &str, token: &str) -> Client {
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
                "access_token": token,
                "user_id": USER,
                "device_id": device,
            }))
            .unwrap(),
            Default::default(),
        )
        .await
        .unwrap();
    client
}

async fn sync_once(client: &Client) {
    client
        .sync_once(SyncSettings::default().timeout(Duration::ZERO))
        .await
        .unwrap();
}

static COLD_CACHE_TEST_LOCK: StdMutex<()> = StdMutex::new(());

fn run_isolated(name: &str, body: impl FnOnce()) {
    if std::env::var("HAGENCY_COLD_CACHE_VERIFY_TEST").as_deref() != Ok(name) {
        let profile = tempfile::tempdir().expect("create isolated test profile dir");
        let output = std::process::Command::new(std::env::current_exe().expect("test binary path"))
            .args(["--exact", name, "--nocapture", "--test-threads=1"])
            .env("HAGENCY_COLD_CACHE_VERIFY_TEST", name)
            .env("HAGENCY_DESKTOP_DATA_DIR", profile.path())
            .output()
            .expect("spawn isolated cold-cache verification test");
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
    let _guard = COLD_CACHE_TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    body();
}

struct ActionSinkGuard;
impl Drop for ActionSinkGuard {
    fn drop(&mut self) {
        TEST_ACTION_SINK.lock().unwrap().take();
        install_link_client(None);
    }
}

fn install_test_sink(
    receiver: &Client,
) -> (ActionSinkGuard, UnboundedReceiver<ScopedVerificationAction>) {
    install_link_client(Some(receiver.clone()));
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    *TEST_ACTION_SINK.lock().unwrap() = Some(tx);
    (ActionSinkGuard, rx)
}

#[test]
fn verification_timestamp_window_matches_spec_bounds() {
    let now = 1_700_000_000u64;
    let ms = |secs: u64| MilliSecondsSinceUnixEpoch(matrix_sdk::ruma::UInt::try_from(secs * 1000).unwrap());

    assert_eq!(verification_expiry_delay(ms(now), now), Some(Duration::from_secs(600)));
    assert_eq!(verification_expiry_delay(ms(now - 599), now), Some(Duration::from_secs(1)));
    assert_eq!(verification_expiry_delay(ms(now - 600), now), Some(Duration::from_secs(0)));
    assert_eq!(verification_expiry_delay(ms(now - 601), now), None);

    assert_eq!(verification_expiry_delay(ms(now + 300), now), Some(Duration::from_secs(900)));
    assert_eq!(verification_expiry_delay(ms(now + 301), now), None);
}

#[test]
fn cold_cache_first_verification_request_recovers_and_completes_sas() {
    run_isolated(
        "verification::cold_cache_tests::cold_cache_first_verification_request_recovers_and_completes_sas",
        || {
    crate::account_session::open();
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let server = MockServer::start().await;
        let home = VerificationHomeserver::new();
        Mock::given(any())
            .respond_with(home.clone())
            .mount(&server)
            .await;

        let receiver = make_client(&server.uri(), RECEIVER_DEVICE, RECEIVER_TOKEN).await;
        let sender = make_client(&server.uri(), SENDER_DEVICE, SENDER_TOKEN).await;

        // Upload both devices' keys while keeping receiver's cache of SENDER_DEVICE cold.
        sync_once(&receiver).await;
        sync_once(&sender).await;

        let user = user_id!("@alice:example.org");
        assert!(
            receiver
                .encryption()
                .get_device(user, device_id!(SENDER_DEVICE))
                .await
                .unwrap()
                .is_none(),
            "precondition: receiver must start with a cold device cache for the new device"
        );

        // Sender queries keys so it can address RECEIVER directly.
        let _ = sender.encryption().request_user_identity(user).await.unwrap();
        let receiver_on_sender = sender
            .encryption()
            .get_device(user, device_id!(RECEIVER_DEVICE))
            .await
            .unwrap()
            .expect("sender knows receiver device");

        let (_sink_guard, mut actions_rx) = install_test_sink(&receiver);
        register_verification_event_handlers(&receiver);

        // Mark device_lists.changed for receiver just like Palpo delivers alongside the first request.
        home.state
            .lock()
            .unwrap()
            .device_list_changed
            .insert(RECEIVER_DEVICE.to_owned(), true);

        let sender_req = receiver_on_sender
            .request_verification_with_methods(vec![VerificationMethod::SasV1])
            .await
            .unwrap();
        let flow_id = sender_req.flow_id().to_owned();

        // Deliver the first sync batch containing both device_lists.changed and m.key.verification.request.
        sync_once(&receiver).await;

        // Confirm the pinned SDK itself dropped the request on the cold cache.
        assert!(
            receiver
                .encryption()
                .get_verification_request(user, &flow_id)
                .await
                .is_none(),
            "pinned matrix-sdk-crypto drops the first request when sender keys are uncached"
        );

        // Our recovery path should query sender keys and still present the prompt on the first attempt.
        let received = tokio::time::timeout(Duration::from_secs(15), actions_rx.recv())
            .await
            .expect("timed out waiting for recovered RequestReceived prompt")
            .expect("action channel closed while waiting for recovered RequestReceived prompt");
        assert_eq!(received.scope.flow_id, flow_id);
        let request_state = match received.action {
            VerificationAction::RequestReceived(state) => state,
            other => panic!("expected RequestReceived, got {other:?}"),
        };
        assert!(!request_state.we_started());
        assert!(request_state.is_self_verification());
        assert_eq!(request_state.other_user_id(), user);

        // Receiver user clicks Yes -> sends m.key.verification.ready.
        request_state
            .response_sender
            .as_ref()
            .expect("recovered RequestReceived must carry a response_sender")
            .send(VerificationUserResponse::Accept)
            .expect("send Accept response to recovered verification handler");
        let accepted = tokio::time::timeout(Duration::from_secs(15), actions_rx.recv())
            .await
            .expect("timed out waiting for RequestAccepted after receiver accepted")
            .expect("action channel closed while waiting for RequestAccepted");
        assert!(
            matches!(accepted.action, VerificationAction::RequestAccepted),
            "expected RequestAccepted after receiver accepted, got {:?}",
            accepted.action
        );

        // Sender receives m.key.verification.ready and starts SAS.
        sync_once(&sender).await;
        assert!(
            matches!(sender_req.state(), VerificationRequestState::Ready { .. }),
            "sender should observe Ready after receiver accepts recovered request, got {:?}",
            sender_req.state()
        );
        let sender_sas = sender_req
            .start_sas()
            .await
            .unwrap()
            .expect("sender should transition to SAS");

        // Drive key exchange between receiver and sender.
        let mut receiver_emojis = None;
        let mut receiver_decimals = None;
        for _ in 0..40 {
            sync_once(&receiver).await;
            sync_once(&sender).await;
            while let Ok(scoped) = actions_rx.try_recv() {
                if let VerificationAction::KeysExchanged { emojis, decimals } = scoped.action {
                    receiver_emojis = emojis;
                    receiver_decimals = Some(decimals);
                }
            }
            if receiver_decimals.is_some() && matches!(sender_sas.state(), SasState::KeysExchanged { .. }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        let receiver_decimals = receiver_decimals.expect("receiver must reach KeysExchanged");
        let sender_decimals = sender_sas.decimals().expect("sender must reach KeysExchanged");
        assert_eq!(receiver_decimals, sender_decimals, "SAS decimals must match on both devices");
        let r_emojis = receiver_emojis
            .expect("receiver must produce 7 SAS emojis")
            .emojis
            .map(|e| e.symbol);
        let s_emojis = sender_sas
            .emoji()
            .expect("sender must produce 7 SAS emojis")
            .map(|e| e.symbol);
        assert_eq!(r_emojis, s_emojis, "SAS emojis must match identically");

        // Confirm on both sides and drive MAC + Done delivery.
        request_state
            .response_sender
            .as_ref()
            .expect("recovered RequestReceived must retain response_sender")
            .send(VerificationUserResponse::Accept)
            .expect("send SAS confirmation to recovered verification handler");
        sender_sas.confirm().await.unwrap();

        let mut receiver_completed = false;
        for _ in 0..40 {
            sync_once(&receiver).await;
            sync_once(&sender).await;
            while let Ok(scoped) = actions_rx.try_recv() {
                if matches!(scoped.action, VerificationAction::RequestCompleted) {
                    receiver_completed = true;
                }
            }
            if receiver_completed && sender_sas.is_done() && sender_req.is_done() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        assert!(receiver_completed, "receiver must emit RequestCompleted");
        assert!(sender_sas.is_done(), "sender SAS must reach Done after receiving m.key.verification.done");
        assert!(sender_req.is_done(), "sender VerificationRequest must reach Done");
        assert!(
            home.state
                .lock()
                .unwrap()
                .sent_to_device_types
                .iter()
                .any(|(from, ty)| from == RECEIVER_DEVICE && ty == "m.key.verification.done"),
            "receiver must send m.key.verification.done for recovered standalone SAS"
        );
        let verified_sender = receiver
            .encryption()
            .get_device(user, device_id!(SENDER_DEVICE))
            .await
            .unwrap()
            .expect("sender device cached on receiver");
        assert!(
            verified_sender.is_verified(),
            "receiver must mark sender device verified after SAS completes"
        );
    });
        },
    );
}

#[test]
fn cancellation_while_fetching_keys_suppresses_prompt() {
    run_isolated(
        "verification::cold_cache_tests::cancellation_while_fetching_keys_suppresses_prompt",
        || {
    crate::account_session::open();
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let server = MockServer::start().await;
        let query_started = Arc::new(Notify::new());
        let query_delay = Arc::new(StdMutex::new(None));
        let home = VerificationHomeserver::with_keys_query_delay(
            query_started.clone(),
            query_delay.clone(),
        );
        Mock::given(any())
            .respond_with(home.clone())
            .mount(&server)
            .await;

        let receiver = make_client(&server.uri(), RECEIVER_DEVICE, RECEIVER_TOKEN).await;
        let sender = make_client(&server.uri(), SENDER_DEVICE, SENDER_TOKEN).await;
        sync_once(&receiver).await;
        sync_once(&sender).await;

        let (_sink_guard, mut actions_rx) = install_test_sink(&receiver);
        register_verification_event_handlers(&receiver);

        // Delay /keys/query asynchronously (without blocking wiremock's HTTP worker) so a
        // cancellation delivered on the next /sync arrives while recovery is awaiting keys.
        *query_delay.lock().unwrap() = Some(Duration::from_millis(1500));
        let now_ms = now_unix_secs() * 1000;
        let tx_id = "txn-cancel-during-keys";
        home.state
            .lock()
            .unwrap()
            .to_device_queues
            .entry(RECEIVER_DEVICE.to_owned())
            .or_default()
            .push_back(json!({
                "type": "m.key.verification.request",
                "sender": USER,
                "content": {
                    "from_device": SENDER_DEVICE,
                    "methods": ["m.sas.v1"],
                    "timestamp": now_ms,
                    "transaction_id": tx_id,
                }
            }));

        let wait_started = query_started.notified();
        sync_once(&receiver).await;
        tokio::time::timeout(Duration::from_secs(10), wait_started)
            .await
            .expect("recovery task should trigger /keys/query");

        // Deliver a cancellation while /keys/query is still in flight.
        home.state
            .lock()
            .unwrap()
            .to_device_queues
            .entry(RECEIVER_DEVICE.to_owned())
            .or_default()
            .push_back(json!({
                "type": "m.key.verification.cancel",
                "sender": USER,
                "content": {
                    "code": "m.user",
                    "reason": "User cancelled",
                    "transaction_id": tx_id,
                }
            }));
        sync_once(&receiver).await;

        // Wait past the delayed /keys/query window and verify no prompt ever appears.
        tokio::time::sleep(Duration::from_millis(1800)).await;
        assert!(
            actions_rx.try_recv().is_err(),
            "cancelled verification request must not open a late prompt after /keys/query completes"
        );
    });
        },
    );
}

#[test]
fn expired_cold_cache_verification_request_is_ignored_without_querying_keys() {
    run_isolated(
        "verification::cold_cache_tests::expired_cold_cache_verification_request_is_ignored_without_querying_keys",
        || {
    crate::account_session::open();
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let server = MockServer::start().await;
        let home = VerificationHomeserver::new();
        Mock::given(any())
            .respond_with(home.clone())
            .mount(&server)
            .await;

        let receiver = make_client(&server.uri(), RECEIVER_DEVICE, RECEIVER_TOKEN).await;
        sync_once(&receiver).await;
        let queries_before = home.state.lock().unwrap().keys_query_count;

        let (_sink_guard, mut actions_rx) = install_test_sink(&receiver);
        register_verification_event_handlers(&receiver);

        let expired_ms = now_unix_secs().saturating_sub(900) * 1000;
        home.state
            .lock()
            .unwrap()
            .to_device_queues
            .entry(RECEIVER_DEVICE.to_owned())
            .or_default()
            .push_back(json!({
                "type": "m.key.verification.request",
                "sender": USER,
                "content": {
                    "from_device": SENDER_DEVICE,
                    "methods": ["m.sas.v1"],
                    "timestamp": expired_ms,
                    "transaction_id": "txn-expired",
                }
            }));

        sync_once(&receiver).await;
        tokio::time::sleep(Duration::from_millis(100)).await;

        assert_eq!(
            home.state.lock().unwrap().keys_query_count,
            queries_before,
            "expired request must not trigger /keys/query"
        );
        assert!(
            actions_rx.try_recv().is_err(),
            "expired request must not prompt"
        );
    });
        },
    );
}
