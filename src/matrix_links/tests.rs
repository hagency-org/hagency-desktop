use super::*;
use super::{Pending, Ticket};

#[test]
fn native_app_open_routes_matrix_urls_and_ignores_other_items() {
    use makepad_widgets::makepad_platform::event::{AppOpenEvent, AppOpenItem, AppOpenSource};
    let _serial = crate::login::homeserver::MOBILE_OAUTH_TEST_LOCK.blocking_lock();
    let event = AppOpenEvent {
        source: AppOpenSource::System,
        items: vec![
            AppOpenItem::Path("/tmp/example.txt".into()),
            AppOpenItem::Url("https://example.org/".into()),
            AppOpenItem::Url(
                "org.hagency.hagency://oauth/callback?code=unsolicited&state=none".into(),
            ),
            AppOpenItem::Url("ORG.HAGENCY.HAGENCY://oauth/callback/extra".into()),
            AppOpenItem::Url("matrix:r/alias:test".into()),
        ],
    };
    let mut cx = Cx::new(Box::new(|_, _| {}));
    let actions = cx.capture_actions(|cx| handle_app_open(cx, &event));
    assert_eq!(actions.len(), 1);
    assert!(matches!(actions[0].downcast_ref::<LinkAction>(), Some(LinkAction::Open(Ok(_), _, _))));
    assert!(!crate::login::homeserver::has_pending_mobile_oauth());
}

#[tokio::test]
async fn app_open_intercepts_mobile_oauth_callback_and_wakes_pending_oauth_login() {
    use makepad_widgets::makepad_platform::event::{AppOpenEvent, AppOpenItem, AppOpenSource};
    use std::io::{Read, Write};

    let _serial = crate::login::homeserver::MOBILE_OAUTH_TEST_LOCK.lock().await;

    let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", socket.local_addr().unwrap());
    socket.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = stop.clone();
    let root = origin.clone();
    let device = Arc::new(std::sync::Mutex::new(None::<String>));
    let current_device = device.clone();
    let server_thread = std::thread::spawn(move || {
        while !stopped.load(Ordering::Acquire) {
            let Ok((mut stream, _)) = socket.accept() else {
                std::thread::sleep(Duration::from_millis(2));
                continue;
            };
            stream.set_nonblocking(false).unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut bytes = Vec::new();
            let mut buf = [0u8; 4096];
            let route = loop {
                let n = stream.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    break String::new();
                }
                bytes.extend_from_slice(&buf[..n]);
                if let Some(i) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8(bytes[..i].to_vec()).unwrap();
                    let len = head
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    if bytes.len() >= i + 4 + len {
                        break head.lines().next().unwrap().to_owned();
                    }
                }
            };
            if route.is_empty() {
                continue;
            }
            let body = if route.contains("/versions ") {
                serde_json::json!({"versions":["v1.15"],"unstable_features":{"org.matrix.simplified_msc3575":true}})
            } else if route.contains("/hagency/api/v1/discovery ") {
                serde_json::json!({
                    "product":"hagency-server",
                    "version":"0.1.0",
                    "protocolVersion":3,
                    "homeserver":format!("{root}/"),
                    "issuer":format!("{root}/auth/"),
                    "capabilities":["pasion-oauth","owner-agent-appservice-v1","global-agent-identity-v2","execution-device-v1","owner-direct-v1"]
                })
            } else if route.contains("/auth_metadata ") {
                serde_json::json!({
                    "issuer":format!("{root}/auth/"),
                    "authorization_endpoint":format!("{root}/auth/authorize"),
                    "token_endpoint":format!("{root}/auth/token"),
                    "registration_endpoint":format!("{root}/auth/register"),
                    "revocation_endpoint":format!("{root}/auth/revoke"),
                    "response_types_supported":["code"],
                    "grant_types_supported":["authorization_code","refresh_token"],
                    "code_challenge_methods_supported":["S256"],
                    "token_endpoint_auth_methods_supported":["none"],
                    "prompt_values_supported":["login"]
                })
            } else if route.contains("/register ") {
                serde_json::json!({
                    "client_id":"mobile-link-test",
                    "client_id_issued_at":1,
                    "client_name":"Hagency",
                    "application_type":"native",
                    "token_endpoint_auth_method":"none",
                    "grant_types":["authorization_code","refresh_token"],
                    "response_types":["code"],
                    "redirect_uris":[crate::login::homeserver::MOBILE_OAUTH_REDIRECT_URI]
                })
            } else if route.contains("/token ") {
                serde_json::json!({
                    "access_token":"mobile-link-access",
                    "refresh_token":"mobile-link-refresh",
                    "token_type":"Bearer",
                    "expires_in":3600
                })
            } else if route.contains("/whoami ") {
                serde_json::json!({
                    "user_id":"@mobile:localhost",
                    "device_id":current_device.lock().unwrap().clone()
                })
            } else {
                serde_json::json!({})
            }
            .to_string();
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
        }
    });

    let client = Client::builder()
        .homeserver_url(&origin)
        .handle_refresh_tokens()
        .build()
        .await
        .unwrap();
    let result = crate::login::homeserver::oauth_mobile_login_with_metadata(
        &client,
        false,
        None,
        None,
        move |launch| async move {
            let parsed = url::Url::parse(&launch.url).unwrap();
            let params: std::collections::HashMap<String, String> = parsed
                .query_pairs()
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect();
            *device.lock().unwrap() = params["scope"]
                .split_whitespace()
                .find_map(|s| s.split_once("device:").map(|(_, d)| d.to_owned()));
            let mut callback =
                url::Url::parse(crate::login::homeserver::MOBILE_OAUTH_REDIRECT_URI).unwrap();
            callback
                .query_pairs_mut()
                .append_pair("code", "fixture-code")
                .append_pair("state", &params["state"]);
            let event = AppOpenEvent {
                source: AppOpenSource::System,
                items: vec![AppOpenItem::Url(callback.to_string())],
            };
            let mut cx = Cx::new(Box::new(|_, _| {}));
            let actions = cx.capture_actions(|cx| handle_app_open(cx, &event));
            assert!(
                actions.is_empty(),
                "OAuth callback URL must never fall through to Matrix link error actions"
            );
            Ok(())
        },
    )
    .await;

    stop.store(true, Ordering::Release);
    server_thread.join().unwrap();

    result.unwrap();
    assert_eq!(client.user_id().unwrap().as_str(), "@mobile:localhost");
    assert_eq!(client.access_token().as_deref(), Some("mobile-link-access"));
    assert!(!crate::login::homeserver::has_pending_mobile_oauth());
}

#[test]
fn parsing_keeps_targets_via_actions_and_consumes_native_failures() {
    let link = parse("https://matrix.to/#/!room:test/$event?via=one.test&via=two.test")
        .unwrap()
        .unwrap();
    assert_eq!(link.room.as_str(), "!room:test");
    assert_eq!(link.event.unwrap().as_str(), "$event");
    assert_eq!(
        link.via
            .iter()
            .map(|server| server.as_str())
            .collect::<Vec<_>>(),
        ["one.test", "two.test"]
    );
    assert!(
        parse("matrix:r/alias:test?action=join")
            .unwrap()
            .unwrap()
            .action
            .is_some()
    );
    assert!(is_user_profile_link("https://matrix.to/#/@alice:test"));
    assert!(!is_user_profile_link(&format!(
        "https://matrix.to/#/@alice:test?{}",
        "x".repeat(MAX_URL_BYTES)
    )));
    assert!(parse("matrix:garbage").unwrap().is_err());
    assert!(parse("https://matrix.to/#/invalid").unwrap().is_err());
    assert!(parse("https://example.org/!room:test").is_none());
    assert!(
        parse(&format!("https://matrix.to?{}", "x".repeat(MAX_URL_BYTES)))
            .unwrap()
            .is_err()
    );
    assert!(
        parse(&format!(
            "https://user@matrix.to/{}",
            "x".repeat(MAX_URL_BYTES)
        ))
        .unwrap()
        .is_err()
    );
    assert!(
        parse(&format!(
            "https://example.org/?{}",
            "x".repeat(MAX_URL_BYTES)
        ))
        .is_none()
    );
}

use makepad_widgets::*;
use std::process::Command;
fn isolated(name: &str) -> bool {
    if std::env::var("HAGENCY_MATRIX_LINK_TEST").as_deref() == Ok(name) {
        return true;
    }
    let profile = TestDir::new().unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            &format!("matrix_links::tests::{name}"),
            "--nocapture",
            "--test-threads=1",
        ])
        .env("HAGENCY_MATRIX_LINK_TEST", name)
        .env("HAGENCY_DESKTOP_DATA_DIR", profile.path())
        .env("RINX_DATA_DIR", profile.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "isolated original fixture failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "isolated selector must actually run: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    false
}
mod fixture;
use fixture::Server;
fn install_link_client(client: Option<Client>) {
    crate::sliding_sync::install_link_test_client(client);
}
struct TestDir(std::path::PathBuf);
impl TestDir {
    fn new() -> std::io::Result<Self> {
        let path =
            std::env::temp_dir().join(format!("hagency-matrix-link-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path)?;
        Ok(Self(path))
    }
    fn path(&self) -> &std::path::Path {
        &self.0
    }
}
impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn event(id: &str, thread: Option<&str>) -> serde_json::Value {
    let mut event = serde_json::json!({"type":"m.room.message","event_id":id,
        "room_id":"!room:example.org","sender":"@alice:example.org","origin_server_ts":10,
        "content":{"msgtype":"m.text","body":"Linked original event"}});
    if let Some(root) = thread {
        event["content"]["m.relates_to"] =
            serde_json::json!({"rel_type":"m.thread","event_id":root,"is_falling_back":true});
    }
    event
}
fn fixture() -> Server {
    Server::with_handler(
        false,
        Arc::new(|path| {
            if path.contains("/directory/room/") {
                Some((
                    200,
                    serde_json::json!({"room_id":"!room:example.org","servers":["relay.example.org"]}),
                ))
            } else if path.contains("/event/%24reply") || path.contains("/event/$reply") {
                Some((200, event("$reply", Some("$root"))))
            } else if path.contains("/event/%24root") || path.contains("/event/$root") {
                Some((200, event("$root", None)))
            } else if path.contains("/event/%24ancient") || path.contains("/event/$ancient") {
                Some((200, event("$ancient", None)))
            } else if path.contains("/event/%24wrong") || path.contains("/event/$wrong") {
                Some((200, event("$substitute", None)))
            } else if path.contains("/event/%24missing") || path.contains("/event/$missing") {
                Some((404, serde_json::json!({"errcode":"M_NOT_FOUND","error":"event not found"})))
            } else if path.contains("/event/%24denied") || path.contains("/event/$denied") {
                Some((
                    403,
                    serde_json::json!({"errcode":"M_FORBIDDEN","error":"Not allowed"}),
                ))
            } else if path.contains("/context/") {
                let target = if path.contains("reply") {
                    event("$reply", Some("$root"))
                } else {
                    event("$ancient", None)
                };
                Some((
                    200,
                    serde_json::json!({"event":target,"events_before":[],"events_after":[],"state":[],"start":"ctx-start","end":"ctx-end"}),
                ))
            } else if path.contains("/summary") {
                Some((
                    200,
                    serde_json::json!({"room_id":"!new:example.org","name":"New room", "num_joined_members":2,"world_readable":false,"guest_can_join":false,"join_rule":"public"}),
                ))
            } else if path.contains("/join/") {
                Some((200, serde_json::json!({"room_id":"!new:example.org"})))
            } else {
                None
            }
        }),
    )
}
fn controller_for(ticket: &Ticket, phase: Phase, room: Option<ResolvedRoom>) -> Controller {
    Controller {
        pending: Some(Pending {
            ticket: ticket.clone(),
            phase,
            room,
        }),
        job: None,
    }
}

#[tokio::test]
async fn confirmation_native_modal_keeps_original_via_and_never_joins_before_click() {
    if !isolated("confirmation_native_modal_keeps_original_via_and_never_joins_before_click") {
        return;
    }
    let server = fixture();
    let existing = server.room_for_links().await;
    install_link_client(Some(existing.client().clone()));
    let ticket = Ticket::new(&existing.client());
    let link = parse(
        "matrix:roomid/new:example.org?via=first.example.org&via=second.example.org&action=join",
    )
    .unwrap()
    .unwrap();
    let outcome = resolve(&existing.client(), link, ticket.clone())
        .await
        .unwrap();
    let Outcome::Confirmation {
        details,
        is_space,
        room,
        ..
    } = outcome
    else {
        panic!("unjoined requires confirmation")
    };
    assert!(
        !server
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|path| path.contains("/join/"))
    );
    let mut cx = Cx::new(Box::new(|_, _| {}));
    let widget = cx.with_vm(|vm| {
        makepad_widgets::script_mod(vm);
        crate::app::register_widgets(vm);
        let value = script_eval!(vm,{mod.widgets.JoinLeaveRoomModal {}});
        WidgetRef::script_from_value(vm, value)
    });
    use crate::join_leave_room_modal::JoinLeaveRoomModalWidgetRefExt;
    let stale = Ticket::new(&existing.client());
    stale.cancel();
    widget.as_join_leave_room_modal().set_kind(
        &mut cx,
        crate::join_leave_room_modal::JoinLeaveModalKind::JoinMatrixLink {
            details: (*details).clone(),
            is_space,
            ticket: stale,
        },
        false,
    );
    let uid = widget.button(&cx, ids!(accept_button)).widget_uid();
    let clicks = cx.capture_actions(|cx| {
        cx.widget_action(uid, ButtonAction::Clicked(KeyModifiers::default()))
    });
    let rejected = cx.capture_actions(|cx| {
        widget.handle_event(cx, &Event::Actions(clicks), &mut Scope::empty())
    });
    assert!(!rejected.iter().any(|action| matches!(
        action.downcast_ref::<LinkAction>(),
        Some(LinkAction::Confirm(_))
    )));
    widget.as_join_leave_room_modal().set_kind(
        &mut cx,
        crate::join_leave_room_modal::JoinLeaveModalKind::JoinMatrixLink {
            details: *details,
            is_space,
            ticket: ticket.clone(),
        },
        false,
    );
    let uid = widget.button(&cx, ids!(accept_button)).widget_uid();
    let clicks = cx.capture_actions(|cx| {
        cx.widget_action(uid, ButtonAction::Clicked(KeyModifiers::default()))
    });
    let actions = cx.capture_actions(|cx| {
        widget.handle_event(cx, &Event::Actions(clicks), &mut Scope::empty())
    });
    assert!(actions.iter().any(|action|matches!(action.downcast_ref(),Some(LinkAction::Confirm(current)) if current.same(&ticket))));
    assert!(
        !server
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|path| path.contains("/join/"))
    );
    let mut controller = controller_for(&ticket, Phase::Consent, Some(room));
    for action in &actions {
        if let Some(action) = action.downcast_ref::<LinkAction>() {
            controller.action(action);
        }
    }
    tokio::time::timeout(
        Duration::from_secs(5),
        controller
            .job
            .take()
            .expect("native consent must start its original controller job"),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        existing
            .client()
            .get_room(matrix_sdk::ruma::room_id!("!new:example.org"))
            .unwrap()
            .state(),
        RoomState::Joined
    );
    let requests = server.requests.lock().unwrap();
    let joins = requests
        .iter()
        .filter(|path| path.contains("/join/"))
        .collect::<Vec<_>>();
    assert_eq!(joins.len(), 1, "{requests:?}");
    let parsed = url::Url::parse(&format!("http://fixture{}", joins[0])).unwrap();
    let via = parsed
        .query_pairs()
        .filter(|(key, _)| key == "via")
        .map(|(_, value)| value.to_string())
        .collect::<Vec<_>>();
    assert_eq!(via, ["first.example.org", "second.example.org"]);
    drop(requests);
    install_link_client(None);
}

#[tokio::test]
async fn scope_original_client_nonce_and_dismissal_reject_late_results() {
    if !isolated("scope_original_client_nonce_and_dismissal_reject_late_results") {
        return;
    }
    let server = fixture();
    let room = server.room_for_links().await;
    install_link_client(Some(room.client().clone()));
    let old = Ticket::new(&room.client());
    let mut controller = controller_for(&old, Phase::Resolving, None);
    let navigation = conversation(&room, Some("$ancient".try_into().unwrap()), old.clone())
        .await
        .unwrap();
    let mut cx = Cx::new(Box::new(|_, _| {}));
    let actions = cx.capture_actions(|cx| {
        cx.action(crate::shared::web_browser::WebBrowserAction::Open(
            url::Url::parse("https://example.org/").unwrap(),
        ))
    });
    for action in &actions {
        controller.observe_navigation(action);
    }
    assert!(!old.is_current());
    assert!(
        controller
            .action(&LinkAction::Finished(
                old.clone(),
                Ok(Outcome::Ready(navigation))
            ))
            .is_empty()
    );
    // The first-run Agent entry is also a navigation that replaces a pending link.
    let agent_link = Ticket::new(&room.client());
    let mut agent_controller = controller_for(&agent_link, Phase::Resolving, None);
    let actions = cx.capture_actions(|cx| cx.action(crate::miniapps::MiniAppsAction::OpenAgent));
    for action in &actions {
        agent_controller.observe_navigation(action);
    }
    assert!(!agent_link.is_current());
    let fresh = Ticket::new(&room.client());
    controller = controller_for(
        &fresh,
        Phase::Consent,
        Some(ResolvedRoom {
            room: "!new:example.org".try_into().unwrap(),
            via: vec![],
            event: None,
        }),
    );
    assert!(controller.action(&LinkAction::Confirm(old)).is_empty());
    assert!(
        !server
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|path| path.contains("/join/"))
    );
    let effects = controller.action(&LinkAction::Dismiss(fresh.clone()));
    assert!(matches!(effects.as_slice(), [Effect::CloseJoin]));
    assert!(!fresh.is_current());
    // Same user/device but a different SDK BaseClient cannot inherit ownership.
    let replacement = server.room_for_links().await;
    let original = Ticket::new(&room.client());
    install_link_client(Some(replacement.client().clone()));
    assert!(!original.is_current());
    assert!(
        join(
            &room.client(),
            ResolvedRoom {
                room: "!new:example.org".try_into().unwrap(),
                via: vec![],
                event: None
            },
            original
        )
        .await
        .is_err()
    );
    assert!(
        !server
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|path| path.contains("/join/"))
    );
    let epoch_ticket = Ticket::new(&replacement.client());
    assert!(epoch_ticket.is_current());
    crate::account_session::close().await;
    assert!(
        !epoch_ticket.is_current(),
        "same client cannot survive an account epoch retirement"
    );
    crate::account_session::open();
    install_link_client(None);
}

#[tokio::test]
async fn event_actual_megolm_inner_relation_rejects_outer_only_thread_and_missing_keys() {
    if !isolated("event_actual_megolm_inner_relation_rejects_outer_only_thread_and_missing_keys") {
        return;
    }
    use matrix_sdk_crypto::{EncryptionSettings, OlmMachine};
    let room_id = matrix_sdk::ruma::room_id!("!room:example.org");
    let source = OlmMachine::new(
        matrix_sdk::ruma::user_id!("@alice:example.org"),
        matrix_sdk::ruma::device_id!("SOURCE"),
    )
    .await;
    source
        .share_room_key(room_id, std::iter::empty(), EncryptionSettings::default())
        .await
        .unwrap();
    let mut events = std::collections::BTreeMap::new();
    for (id, inner_thread, outer_thread) in [
        ("$encrypted-reply", true, true),
        ("$outer-only", false, true),
        ("$encrypted-main", false, false),
    ] {
        let mut content =
            serde_json::json!({"msgtype":"m.text","body":"Authenticated original body"});
        if inner_thread {
            content["m.relates_to"] = serde_json::json!({"rel_type":"m.thread","event_id":"$root","is_falling_back":true});
        }
        let raw = matrix_sdk::ruma::serde::Raw::new(&content)
            .unwrap()
            .cast_unchecked();
        let encrypted = source
            .encrypt_room_event_raw(room_id, "m.room.message", &raw)
            .await
            .unwrap();
        let mut body: serde_json::Value =
            serde_json::from_str(encrypted.content.json().get()).unwrap();
        if outer_thread {
            body["m.relates_to"] =
                serde_json::json!({"rel_type":"m.thread","event_id":"$forged-outer"});
        }
        events.insert(
            id.to_owned(),
            serde_json::json!({"type":"m.room.encrypted","event_id":id,
            "room_id":room_id,"sender":"@alice:example.org","origin_server_ts":50,"content":body}),
        );
    }
    let server = Server::with_handler(
        false,
        Arc::new(move |path| {
            if path.contains("/event/") {
                if path.ends_with("$root") || path.ends_with("%24root") {
                    return Some((200, event("$root", None)));
                }
                for (id, event) in &events {
                    if path.ends_with(id) || path.ends_with(&id.replace('$', "%24")) {
                        return Some((200, event.clone()));
                    }
                }
            }
            None
        }),
    );
    let room = server.room_for_links().await;
    install_link_client(Some(room.client()));
    let ticket = Ticket::new(&room.client());
    assert!(
        conversation(
            &room,
            Some("$encrypted-reply".try_into().unwrap()),
            ticket.clone()
        )
        .await
        .is_err(),
        "unknown keys must not become a main-room navigation"
    );
    let keys = source
        .store()
        .export_room_keys(|session| session.room_id() == room_id)
        .await
        .unwrap();
    assert_eq!(keys.len(), 1);
    let directory = TestDir::new().unwrap();
    let keyfile = directory.path().join("fixture.keys");
    std::fs::write(
        &keyfile,
        matrix_sdk_crypto::encrypt_room_key_export(&keys, "fixture-only", 1).unwrap(),
    )
    .unwrap();
    room.client()
        .encryption()
        .import_room_keys(keyfile, "fixture-only")
        .await
        .unwrap();
    let navigation = conversation(
        &room,
        Some("$encrypted-reply".try_into().unwrap()),
        ticket.clone(),
    )
    .await
    .unwrap();
    assert!(
        matches!(navigation.selected,SelectedRoom::Thread {ref thread_root_event_id,..} if thread_root_event_id.as_str()=="$root"),
        "only authenticated inner root may choose the composer"
    );
    assert!(
        conversation(
            &room,
            Some("$outer-only".try_into().unwrap()),
            ticket.clone()
        )
        .await
        .unwrap_err()
        .contains("could not be authenticated")
    );
    let main = conversation(&room, Some("$encrypted-main".try_into().unwrap()), ticket)
        .await
        .unwrap();
    assert!(matches!(main.selected, SelectedRoom::JoinedRoom { .. }));
    assert!(
        !server
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|path| path.contains("/join/")
                || path.contains("/event/%24forged")
                || path.contains("/event/$forged"))
    );
    install_link_client(None);
}

#[tokio::test]
async fn scope_cancelling_an_actual_pending_http_response_cannot_deliver_navigation() {
    if !isolated("scope_cancelling_an_actual_pending_http_response_cannot_deliver_navigation") {
        return;
    }
    let entered = Arc::new(AtomicBool::new(false));
    let release = Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
    let on_request = entered.clone();
    let gated = release.clone();
    let server = Server::with_handler(
        false,
        Arc::new(move |path| {
            if path.contains("/event/") && path.contains("slow") {
                on_request.store(true, Ordering::Release);
                let (lock, wake) = &*gated;
                let (_guard, timeout) = wake
                    .wait_timeout_while(lock.lock().unwrap(), Duration::from_secs(5), |released| {
                        !*released
                    })
                    .unwrap();
                assert!(
                    !timeout.timed_out(),
                    "fixture requires explicit response release"
                );
                return Some((200, event("$slow", None)));
            }
            None
        }),
    );
    let room = server.room_for_links().await;
    install_link_client(Some(room.client()));
    let ticket = Ticket::new(&room.client());
    let original = ticket.clone();
    let client = room.client();
    let task = tokio::spawn(async move {
        resolve(
            &client,
            parse("https://matrix.to/#/!room:example.org/$slow")
                .unwrap()
                .unwrap(),
            original,
        )
        .await
    });
    tokio::time::timeout(Duration::from_secs(5), async {
        while !entered.load(Ordering::Acquire) {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .expect("original event HTTP request actually arrived");
    ticket.cancel();
    {
        let (lock, wake) = &*release;
        *lock.lock().unwrap() = true;
        wake.notify_all();
    }
    assert!(
        task.await.unwrap().is_err(),
        "late original HTTP body must not become a navigation"
    );
    assert!(
        !server
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|path| path.contains("/join/"))
    );
    install_link_client(None);
}

#[tokio::test]
async fn scope_queued_input_keeps_its_original_account_before_any_controller_mutation() {
    if !isolated("scope_queued_input_keeps_its_original_account_before_any_controller_mutation") {
        return;
    }
    let server = fixture();
    let original = server.room_for_links().await;
    install_link_client(Some(original.client()));
    let queued = opening(parse("https://matrix.to/#/!room:example.org").unwrap());
    let replacement = server.room_for_links().await;
    install_link_client(Some(replacement.client()));
    let current = Ticket::new(&replacement.client());
    let mut controller = controller_for(&current, Phase::Resolving, None);
    assert!(controller.action(&queued).is_empty());
    assert!(
        controller.matches(&current),
        "stale queued input must not cancel the new account's intent"
    );
    install_link_client(None);
    let before_login = opening(parse("https://matrix.to/#/!room:example.org").unwrap());
    install_link_client(Some(replacement.client()));
    let current = Ticket::new(&replacement.client());
    let mut controller = controller_for(&current, Phase::Resolving, None);
    assert!(
        controller.action(&before_login).is_empty(),
        "a previously unauthenticated click cannot acquire a later account"
    );
    assert!(controller.matches(&current));
    controller.cancel();
    install_link_client(None);
}

#[tokio::test]
async fn aliases_events_and_threads_use_the_actual_sdk_identity() {
    if !isolated("aliases_events_and_threads_use_the_actual_sdk_identity") {
        return;
    }
    let server = fixture();
    let room = server.room_for_links().await;
    install_link_client(Some(room.client()));
    let ticket = Ticket::new(&room.client());
    for (url, thread, event) in [
        (
            "https://matrix.to/#/#alias:example.org/$ancient?via=first.example.org",
            false,
            Some("$ancient"),
        ),
        (
            "matrix:roomid/room:example.org/e/reply",
            true,
            Some("$reply"),
        ),
        ("https://matrix.to/#/!room:example.org", false, None),
    ] {
        let Outcome::Ready(nav) =
            resolve(&room.client(), parse(url).unwrap().unwrap(), ticket.clone())
                .await
                .unwrap()
        else {
            panic!("already joined")
        };
        assert_eq!(nav.event.as_deref().map(|e| e.as_str()), event);
        assert_eq!(nav.selected.room_id(), room.room_id());
        assert_eq!(
            matches!(nav.selected,SelectedRoom::Thread{ref thread_root_event_id,..} if thread_root_event_id.as_str()=="$root"),
            thread
        );
    }
    let missing = conversation(&room, Some("$missing".try_into().unwrap()), ticket.clone()).await;
    assert!(matches!(missing, Err(message) if message.contains("M_NOT_FOUND")));
    for id in ["$wrong", "$denied"] {
        assert!(
            conversation(&room, Some(id.try_into().unwrap()), ticket.clone())
                .await
                .is_err()
        );
    }
    assert!(
        !server
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|path| path.contains("/join/"))
    );
    install_link_client(None);
}

#[test]
fn unsupported_actions_and_excessive_routing_never_fall_through() {
    for url in [
        "matrix:r/alias:example.org?action=knock",
        "matrix:u/alice:example.org?action=chat",
    ] {
        assert!(parse(url).unwrap().is_err());
    }
    let via = (0..17)
        .map(|i| format!("via=relay{i}.example.org"))
        .collect::<Vec<_>>()
        .join("&");
    assert!(
        parse(&format!("https://matrix.to/#/!room:example.org?{via}"))
            .unwrap()
            .is_err()
    );
}

#[tokio::test]
async fn native_root_delivery_keeps_main_and_thread_composers_in_both_layouts() {
    if !isolated("native_root_delivery_keeps_main_and_thread_composers_in_both_layouts") {
        return;
    }
    let server = fixture();
    let room = server.room_for_links().await;
    install_link_client(Some(room.client()));
    for width in [1280.0, 375.0] {
        for event in ["$ancient", "$reply"] {
            let navigation = conversation(
                &room,
                Some(event.try_into().unwrap()),
                Ticket::new(&room.client()),
            )
            .await
            .unwrap();
            crate::home::home_screen::responsive_layout_tests::matrix_link_delivery(
                navigation, width,
            );
        }
    }
    install_link_client(None);
}
