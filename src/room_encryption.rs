//! A room the Matrix library records as unencrypted is confirmed with the
//! server before anything is sent to it.
//!
//! The library takes a room's encryption state as known as soon as a sync
//! response that asked for `m.room.encryption` arrives without it, and it
//! never asks again. A new room that reaches this client before its first
//! state events do (seen with rooms this client had just created) is then
//! recorded as unencrypted for good, and messages to it went out in plain
//! text. So the first send to such a room in a session asks the server for
//! the room's `m.room.encryption`. If the server has it, the record is
//! corrected and the members are read again, which makes the library track
//! their devices so the room key reaches them. Rooms are also checked in the
//! background when they are first listed.

use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex},
};

use makepad_widgets::{log, warning};
use matrix_sdk::{
    EncryptionState, Room,
    config::RequestConfig,
    ruma::{
        OwnedRoomId, OwnedUserId,
        api::{client::state::get_state_event_for_key, error::ErrorKind},
        events::{StateEventType, room::encryption::{PossiblyRedactedRoomEncryptionEventContent, RoomEncryptionEventContent}},
    },
};
use matrix_sdk_base::RoomInfoNotableUpdateReasons;
use tokio::sync::Semaphore;

/// Shown when a message is not sent because the check failed.
pub(crate) const UNCONFIRMED: &str =
    "Could not check whether this room is encrypted. Your message was not sent. Try again.";

// Serialize negative confirmations with an encryption change for this room
// only. A send must not reuse a cached negative while the PUT is in flight.
type Confirmation = Arc<tokio::sync::Mutex<bool>>;
static CONFIRMED: LazyLock<Mutex<HashMap<(OwnedUserId, OwnedRoomId), Confirmation>>> =
    LazyLock::new(Default::default);

/// Background checks run two at a time.
static BACKGROUND: Semaphore = Semaphore::const_new(2);

fn confirmation(room: &Room) -> Confirmation {
    let key = (room.own_user_id().to_owned(), room.room_id().to_owned());
    CONFIRMED.lock().unwrap_or_else(|e| e.into_inner()).entry(key).or_default().clone()
}

fn confirmed(room: &Room) -> bool {
    confirmation(room).try_lock().is_ok_and(|known| *known)
}

/// The room's encryption state to send by. A "not encrypted" record is
/// confirmed with the server once per session; an unknown state is asked for
/// as the library does. An error means the state is not confirmed, so
/// nothing may be sent.
pub(crate) async fn confirmed_state(room: &Room) -> matrix_sdk::Result<EncryptionState> {
    if room.encryption_state().is_encrypted() { return Ok(room.encryption_state()); }
    let entry = confirmation(room);
    let mut known = entry.lock().await;
    let state = room.encryption_state();
    if state.is_encrypted() || (*known && matches!(state, EncryptionState::NotEncrypted)) {
        return Ok(state);
    }
    let state = if state.is_unknown() {
        room.latest_encryption_state().await?
    } else {
        read_server(room).await?
    };
    *known = matches!(state, EncryptionState::NotEncrypted);
    Ok(state)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EnableResult { Enabled, Forbidden, Unconfirmed }

/// Never retry a write on an ambiguous response. Even an acknowledged PUT
/// needs a state read before we report success. Cancellation leaves no
/// cached negative, so a subsequent send must also ask the server.
pub(crate) async fn enable(
    room: &Room,
    authorized: impl std::future::Future<Output = anyhow::Result<bool>>,
    current: impl Fn() -> bool,
) -> EnableResult {
    use EnableResult::*;
    let entry = confirmation(room);
    let mut known = entry.lock().await;
    *known = false;
    if !current() { return Unconfirmed; }
    match read_server(room).await {
        Ok(state) if state.is_encrypted() => return Enabled,
        Ok(EncryptionState::NotEncrypted) => {}
        _ => return Unconfirmed,
    }
    match authorized.await {
        Ok(true) => {}
        Ok(false) => return Forbidden,
        Err(_) => return Unconfirmed,
    }
    if !current() || room.state() != matrix_sdk::RoomState::Joined { return Unconfirmed; }
    if room.encryption_state().is_encrypted() { return Enabled; }
    let result = tokio::time::timeout(std::time::Duration::from_secs(12),
        room.send_state_event(RoomEncryptionEventContent::with_recommended_defaults())
    ).await;
    if read_server(room).await.is_ok_and(|state| state.is_encrypted()) {
        Enabled
    } else if matches!(result, Ok(Err(error)) if error.client_api_error_kind() == Some(&ErrorKind::Forbidden)) {
        Forbidden
    } else {
        Unconfirmed
    }
}

/// A settings refresh bypasses a previous negative confirmation.
pub(crate) async fn recheck(room: &Room) -> matrix_sdk::Result<EncryptionState> {
    let entry = confirmation(room);
    let mut known = entry.lock().await;
    *known = false;
    let state = read_server(room).await?;
    *known = matches!(state, EncryptionState::NotEncrypted);
    Ok(state)
}

async fn read_server(room: &Room) -> matrix_sdk::Result<EncryptionState> {
    if room.encryption_state().is_encrypted() { return Ok(room.encryption_state()); }
    let request = get_state_event_for_key::v3::Request::new(
        room.room_id().to_owned(),
        StateEventType::RoomEncryption,
        String::new(),
    );
    // A sender waits for this answer, so a failing server is retried only a
    // few times (the library's default retries without end).
    let sent = room.client().send(request).with_request_config(RequestConfig::short_retry());
    let content = match sent.await {
        Ok(response) => response
            .into_content()
            .deserialize_as_unchecked::<PossiblyRedactedRoomEncryptionEventContent>()?,
        Err(error) if error.client_api_error_kind() == Some(&ErrorKind::NotFound) => {
            let state = room.encryption_state();
            return Ok(if state.is_encrypted() {state} else {EncryptionState::NotEncrypted});
        }
        Err(error) => return Err(error.into()),
    };
    warning!(
        "Room {} was recorded as unencrypted but is encrypted on the server; correcting the record.",
        room.room_id()
    );
    // Written under the store lock that sync processing holds, so a sync in
    // progress cannot put the old record back. The event stays: later syncs
    // only mark the state as known.
    room.update_and_save_room_info(|mut info| {
        info.set_encryption_event(Some(content));
        info.mark_encryption_state_synced();
        info.mark_members_missing();
        (info, RoomInfoNotableUpdateReasons::empty())
    })
    .await?;
    // Now that the room counts as encrypted, reading its members makes the
    // library track their devices. The message is encrypted either way.
    if let Err(error) = room.sync_members().await {
        warning!(
            "Could not read the members of room {} after correcting its encryption: {error}",
            room.room_id()
        );
    }
    Ok(room.encryption_state())
}

/// Checks a newly listed room that is recorded as unencrypted, so it shows
/// and behaves as encrypted before anyone sends to it.
pub(crate) fn check_in_background(room: Room) {
    if !matches!(room.encryption_state(), EncryptionState::NotEncrypted) || confirmed(&room) {
        return;
    }
    crate::account_session::spawn(async move {
        let Ok(_permit) = BACKGROUND.acquire().await else {
            return;
        };
        if let Err(error) = confirmed_state(&room).await {
            log!(
                "Could not check the encryption of room {}; the next send asks again: {error}",
                room.room_id()
            );
        }
    });
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use matrix_sdk::Client;
    use std::time::Duration;
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{method, path, path_regex},
    };

    const USER: &str = "@alice:example.org";

    /// A client with one joined room that the library records as unencrypted,
    /// the way a sliding sync response without the room's state leaves it.
    pub(crate) async fn recorded_unencrypted(server: &MockServer, room: &str) -> (Client, Room) {
        let joined = serde_json::json!({ room: {
            "state": {"events": [
                {"type":"m.room.create","state_key":"","event_id":"$create","sender":USER,"origin_server_ts":1,"content":{"creator":USER,"room_version":"10"}},
                {"type":"m.room.member","state_key":USER,"event_id":"$join","sender":USER,"origin_server_ts":2,"content":{"membership":"join"}}
            ]},
            "timeline": {"events": [], "limited": false, "prev_batch": "older"}
        }});
        Mock::given(method("GET"))
            .and(path_regex(".*/sync"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({"next_batch": "initial", "rooms": {"join": joined}}),
            ))
            .mount(server)
            .await;
        let client = Client::builder()
            .homeserver_url(server.uri())
            .server_versions([matrix_sdk::ruma::api::MatrixVersion::V1_11])
            .build()
            .await
            .unwrap();
        client
            .matrix_auth()
            .restore_session(
                serde_json::from_value(serde_json::json!({
                    "access_token": "fixture", "user_id": USER, "device_id": "ENCRYPTIONCHECK"
                }))
                .unwrap(),
                Default::default(),
            )
            .await
            .unwrap();
        client
            .sync_once(matrix_sdk::config::SyncSettings::default().timeout(Duration::ZERO))
            .await
            .unwrap();
        let room = client.get_room(&OwnedRoomId::try_from(room).unwrap()).unwrap();
        room.update_and_save_room_info(|mut info| {
            info.mark_encryption_state_synced();
            (info, RoomInfoNotableUpdateReasons::empty())
        })
        .await
        .unwrap();
        assert!(matches!(room.encryption_state(), EncryptionState::NotEncrypted));
        (client, room)
    }

    fn state_path(room: &str) -> String {
        format!("/_matrix/client/v3/rooms/{room}/state/m.room.encryption/")
    }

    fn run(test: impl std::future::Future<Output = ()>) {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(test);
    }

    #[test]
    fn an_encrypted_room_recorded_as_unencrypted_is_corrected_and_its_members_tracked() {
        run(async {
            let server = MockServer::start().await;
            let room_id = "!corrected:example.org";
            let (client, room) = recorded_unencrypted(&server, room_id).await;
            Mock::given(method("GET"))
                .and(path(state_path(room_id)))
                .respond_with(ResponseTemplate::new(200).set_body_json(
                    serde_json::json!({"algorithm": "m.megolm.v1.aes-sha2"}),
                ))
                .expect(1)
                .mount(&server)
                .await;
            let bob = "@bob:example.org";
            Mock::given(method("GET"))
                .and(path(format!("/_matrix/client/v3/rooms/{room_id}/members")))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"chunk": [
                    {"type":"m.room.member","room_id":room_id,"state_key":USER,"event_id":"$join","sender":USER,"origin_server_ts":2,"content":{"membership":"join"}},
                    {"type":"m.room.member","room_id":room_id,"state_key":bob,"event_id":"$bob","sender":bob,"origin_server_ts":3,"content":{"membership":"join"}}
                ]})))
                .expect(1)
                .mount(&server)
                .await;

            // The fault: the library alone keeps the record and never asks the
            // server (the state mock allows one question, the one below).
            assert!(matches!(
                room.latest_encryption_state().await.unwrap(),
                EncryptionState::NotEncrypted
            ));
            let state = confirmed_state(&room).await.unwrap();
            assert!(state.is_encrypted());
            assert!(room.encryption_state().is_encrypted());
            // The corrected record is final: no second server question.
            assert!(confirmed_state(&room).await.unwrap().is_encrypted());
            let tracked = client.encryption().tracked_users().await.unwrap();
            assert!(tracked.iter().any(|user| user.as_str() == bob), "{tracked:?}");
        });
    }

    #[test]
    fn a_room_the_server_confirms_unencrypted_is_asked_once_per_session() {
        run(async {
            let server = MockServer::start().await;
            let room_id = "!plain:example.org";
            let (_client, room) = recorded_unencrypted(&server, room_id).await;
            Mock::given(method("GET"))
                .and(path(state_path(room_id)))
                .respond_with(ResponseTemplate::new(404).set_body_json(
                    serde_json::json!({"errcode": "M_NOT_FOUND", "error": "Event not found."}),
                ))
                .expect(1)
                .mount(&server)
                .await;

            assert!(matches!(confirmed_state(&room).await.unwrap(), EncryptionState::NotEncrypted));
            assert!(matches!(confirmed_state(&room).await.unwrap(), EncryptionState::NotEncrypted));
        });
    }

    fn missing() -> ResponseTemplate {
        ResponseTemplate::new(404).set_body_json(
            serde_json::json!({"errcode": "M_NOT_FOUND", "error": "Event not found."}),
        )
    }

    #[test]
    fn enabling_rechecks_a_cached_negative_and_serializes_duplicate_writes_and_sends() {
        run(async {
            let server = MockServer::start().await;
            let id = "!enable:example.org";
            let (_client, room) = recorded_unencrypted(&server, id).await;
            let encrypted = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let state = encrypted.clone();
            Mock::given(method("GET")).and(path(state_path(id)))
                .respond_with(move |_: &wiremock::Request| {
                    if state.load(std::sync::atomic::Ordering::SeqCst) {
                        ResponseTemplate::new(200).set_body_json(serde_json::json!({"algorithm":"m.megolm.v1.aes-sha2"}))
                    } else { missing() }
                }).expect(3).mount(&server).await;
            Mock::given(method("PUT")).and(path_regex(".*/state/m[.]room[.]encryption/?$"))
                .and(wiremock::matchers::body_partial_json(serde_json::json!({"algorithm":"m.megolm.v1.aes-sha2"})))
                .respond_with(move |_: &wiremock::Request| {
                    encrypted.store(true, std::sync::atomic::Ordering::SeqCst);
                    ResponseTemplate::new(200).set_body_json(serde_json::json!({"event_id":"$enabled"}))
                }).expect(1).mount(&server).await;
            Mock::given(method("GET")).and(path_regex(".*/members"))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"chunk":[]})))
                .mount(&server).await;
            assert!(matches!(confirmed_state(&room).await.unwrap(), EncryptionState::NotEncrypted));
            let (first, second, send) = tokio::join!(biased;
                enable(&room, async {Ok(true)}, || true),
                enable(&room, async {Ok(true)}, || true),
                confirmed_state(&room),
            );
            assert_eq!(first, EnableResult::Enabled);
            assert_eq!(second, EnableResult::Enabled);
            assert!(send.unwrap().is_encrypted());
            assert!(recheck(&room).await.unwrap().is_encrypted());
        });
    }

    async fn send_pair(room: &Room) {
        use matrix_sdk::{attachment::AttachmentConfig, ruma::events::room::message::RoomMessageEventContent};
        tokio::time::timeout(Duration::from_secs(45), async {
            room.send(RoomMessageEventContent::text_plain("sample message")).await.unwrap();
            room.send_attachment("sample.txt", &mime::TEXT_PLAIN, b"sample attachment".to_vec(), AttachmentConfig::new()).await.unwrap();
        }).await.unwrap();
    }

    #[test]
    fn enabling_changes_both_message_and_attachment_transport() {
        run(async {
            let server = MockServer::start().await;
            let id = "!transport:example.org";
            let (_client, room) = recorded_unencrypted(&server, id).await;
            Mock::given(method("GET")).and(path(state_path(id)))
                .respond_with(missing()).up_to_n_times(1).mount(&server).await;
            Mock::given(method("GET")).and(path(state_path(id)))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"algorithm":"m.megolm.v1.aes-sha2"})))
                .mount(&server).await;
            Mock::given(method("PUT")).and(path_regex(".*/state/m[.]room[.]encryption/?$"))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"event_id":"$enabled"})))
                .expect(1).mount(&server).await;
            Mock::given(method("GET")).and(path_regex(".*/members"))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"chunk":[{
                    "type":"m.room.member","state_key":USER,"sender":USER,
                    "event_id":"$alice","origin_server_ts":1,"content":{"membership":"join"}
                }]}))).mount(&server).await;
            Mock::given(method("POST")).and(path_regex(".*/keys/query"))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"device_keys":{USER:{}}})))
                .mount(&server).await;
            Mock::given(method("GET")).and(path_regex(".*/media/(v3/)?config$"))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"m.upload.size":1048576})))
                .mount(&server).await;
            Mock::given(method("POST")).and(path_regex(".*/media/v3/upload$"))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"content_uri":"mxc://example.org/file"})))
                .expect(2).mount(&server).await;
            Mock::given(method("PUT")).and(path_regex(".*/send/.*"))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"event_id":"$sent"})))
                .expect(4).mount(&server).await;
            send_pair(&room).await;
            assert_eq!(enable(&room, async {Ok(true)}, || true).await, EnableResult::Enabled);
            send_pair(&room).await;
            let requests = server.received_requests().await.unwrap();
            let uploads: Vec<_> = requests.iter().filter(|r| r.url.path().ends_with("/media/v3/upload")).collect();
            assert_eq!(uploads.len(), 2);
            assert_eq!(uploads[0].body.as_slice(), b"sample attachment");
            assert_ne!(uploads[1].body.as_slice(), b"sample attachment");
            let events: Vec<_> = requests.iter().filter(|r| r.url.path().contains("/send/")).collect();
            assert!(events[..2].iter().all(|r| r.url.path().contains("/m.room.message/")));
            for request in &events[2..] {
                assert!(request.url.path().contains("/m.room.encrypted/"));
                let content: serde_json::Value = request.body_json().unwrap();
                assert_eq!(content["algorithm"], "m.megolm.v1.aes-sha2");
                assert!(content["ciphertext"].as_str().is_some_and(|s| !s.is_empty()));
                assert!(!content.to_string().contains("sample message"));
                assert!(!content.to_string().contains("sample.txt"));
            }
        });
    }

    #[test]
    fn insufficient_power_and_a_session_change_during_preflight_never_write() {
        run(async {
            let server = MockServer::start().await;
            let id = "!forbidden:example.org";
            let (_client, room) = recorded_unencrypted(&server, id).await;
            Mock::given(method("GET")).and(path(state_path(id)))
                .respond_with(missing()).expect(2).mount(&server).await;
            Mock::given(method("PUT")).respond_with(ResponseTemplate::new(403)).expect(0).mount(&server).await;
            assert_eq!(enable(&room, async {Ok(false)}, || true).await, EnableResult::Forbidden);
            let live = std::cell::Cell::new(true);
            assert_eq!(enable(&room, async {live.set(false); Ok(true)}, || live.get()).await, EnableResult::Unconfirmed);
        });
    }

    #[test]
    fn a_rejected_write_differs_from_an_acknowledged_but_unconfirmed_write() {
        run(async {
            for (status, expected) in [(403, EnableResult::Forbidden), (200, EnableResult::Unconfirmed)] {
                let server = MockServer::start().await;
                let id = "!unconfirmed:example.org";
                let (_client, room) = recorded_unencrypted(&server, id).await;
                Mock::given(method("GET")).and(path(state_path(id)))
                    .respond_with(missing()).expect(2).mount(&server).await;
                let body = if status == 403 {serde_json::json!({"errcode":"M_FORBIDDEN","error":"Denied"})}
                    else {serde_json::json!({"event_id":"$sent"})};
                Mock::given(method("PUT")).and(path_regex(".*/state/m[.]room[.]encryption/?$"))
                    .respond_with(ResponseTemplate::new(status).set_body_json(body)).expect(1).mount(&server).await;
                assert_eq!(enable(&room, async {Ok(true)}, || true).await, expected);
                assert!(!confirmed(&room));
            }
        });
    }

    #[test]
    fn a_refused_check_stops_the_send_and_is_asked_again() {
        run(async {
            let server = MockServer::start().await;
            let room_id = "!refused:example.org";
            let (_client, room) = recorded_unencrypted(&server, room_id).await;
            Mock::given(method("GET"))
                .and(path(state_path(room_id)))
                .respond_with(ResponseTemplate::new(403).set_body_json(
                    serde_json::json!({"errcode": "M_FORBIDDEN", "error": "Not allowed."}),
                ))
                .expect(2)
                .mount(&server)
                .await;

            assert!(confirmed_state(&room).await.is_err());
            assert!(!confirmed(&room));
            assert!(confirmed_state(&room).await.is_err());
            assert!(matches!(room.encryption_state(), EncryptionState::NotEncrypted));
        });
    }
}
