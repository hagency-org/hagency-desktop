//! Which encrypted room messages are requests to an Agent, and for which
//! Agent. The server routes an encrypted message without reading it. The
//! Agent's computer reads it with the Agent's own device, confirms to the
//! server whether it is for the Agent, and runs it when it is. The Desktop
//! reads the same message in its timeline and decides with the same rule
//! which messages, whose addressing the server cannot tell, it describes and
//! offers to send again. Both call `request` and `is_for`, so that the two
//! cannot take different messages for the Agent's.
use matrix_sdk::{
    deserialized_responses::{DecryptedRoomEvent, EncryptionInfo},
    ruma::{
        events::{
            AnySyncMessageLikeEvent, AnySyncTimelineEvent, SyncMessageLikeEvent,
            room::message::{MessageType, Relation},
        },
        serde::Raw,
    },
};
use std::collections::BTreeSet;

/// The longest body a request may have, in bytes.
pub const MAX_BODY_BYTES: usize = 64 * 1024;

/// A message as the Agent takes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    /// What the sender wrote.
    pub body: String,
    /// The users that the message's `m.mentions` names.
    pub mentions: BTreeSet<String>,
    /// The thread the message was written in, if any.
    pub thread_root: Option<String>,
}

/// `event`, decrypted as `info` tells, as a request of `requester`, its
/// sender. None when it is no request:
/// - it was not decrypted (`info` is None), or Megolm does not authenticate
///   `requester` as its sender from a device linked to that sender
///   (`agent_questions::authentic`): an unknown device, a key from an
///   insecure source, a mismatched sender or a verification violation. A
///   device that its owner has not cross-signed is linked, and counts;
/// - it is not an original `m.room.message` of `requester`: removed, or of
///   another type;
/// - it is an edit;
/// - it is not text (`m.text`): an image or a file, also with a caption, a
///   notice, an emote;
/// - its body is blank, or longer than `MAX_BODY_BYTES`.
///
/// `event` is the event as it was decrypted, as `TimelineEvent::raw` gives it
/// (and a timeline item keeps it as its `original_json`).
pub fn request(
    event: &Raw<AnySyncTimelineEvent>,
    info: Option<&EncryptionInfo>,
    requester: &str,
) -> Option<Request> {
    if !info.is_some_and(|info| crate::agent_questions::authentic(info, requester)) {
        return None;
    }
    let Ok(AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::RoomMessage(
        SyncMessageLikeEvent::Original(message),
    ))) = event.deserialize()
    else {
        return None;
    };
    if message.sender.as_str() != requester
        || matches!(message.content.relates_to, Some(Relation::Replacement(_)))
    {
        return None;
    }
    let mentions = message
        .content
        .mentions
        .as_ref()
        .map(|m| m.user_ids.iter().map(ToString::to_string).collect())
        .unwrap_or_default();
    let thread_root = match &message.content.relates_to {
        Some(Relation::Thread(t)) => Some(t.event_id.to_string()),
        _ => None,
    };
    let MessageType::Text(text) = message.content.msgtype else {
        return None;
    };
    (!text.body.trim().is_empty() && text.body.len() <= MAX_BODY_BYTES).then_some(Request {
        body: text.body,
        mentions,
        thread_root,
    })
}

/// `request` of an event that the Agent's own device decrypted.
pub fn decrypted_request(event: &DecryptedRoomEvent, requester: &str) -> Option<Request> {
    request(
        event.event.cast_ref(),
        Some(&event.encryption_info),
        requester,
    )
}

/// Whether a request that mentions `mentions` is for `agent`: when it
/// mentions the Agent, or else when `direct` says that the room is a
/// conversation of the Agent's manager, who sent it, with the Agent alone.
/// `direct` is asked only for a request that does not mention the Agent.
pub fn is_for(mentions: &BTreeSet<String>, agent: &str, direct: impl FnOnce() -> bool) -> bool {
    mentions.contains(agent) || direct()
}

/// Messages encrypted and decrypted by real devices.
#[cfg(any(test, feature = "test-support"))]
pub mod test_support {
    use matrix_sdk::{
        deserialized_responses::DecryptedRoomEvent,
        ruma::{
            RoomId,
            api::client::keys::{claim_keys, get_keys},
            device_id,
            serde::Raw,
            user_id,
        },
    };
    use matrix_sdk_crypto::{
        DecryptionSettings, EncryptionSettings, EncryptionSyncChanges, OlmMachine,
        TrustRequirement, types::requests::AnyOutgoingRequest,
    };
    use serde_json::{Value, json};
    use std::collections::BTreeMap;

    /// The sender of the messages.
    pub const SENDER: &str = "@alice:example.test";
    /// Their room.
    pub const ROOM: &str = "!room:example.test";
    /// The user whose device reads them.
    pub const READER: &str = "@agent:example.test";

    /// Each of `contents`, the content of an `m.room.message`, as `SENDER`'s
    /// device sent it in `ROOM` encrypted with Megolm, and as `READER`'s
    /// device decrypted it. The reading device got the room key from the
    /// sending device over Olm and knows that device from a keys query. The
    /// sender has no cross-signing identity: their device is not
    /// cross-signed. The events are `$message0`, `$message1`, and so on.
    pub async fn decrypted(contents: &[Value]) -> Vec<DecryptedRoomEvent> {
        let sender = OlmMachine::new(user_id!("@alice:example.test"), device_id!("ALICE")).await;
        let reader = OlmMachine::new(user_id!("@agent:example.test"), device_id!("AGENT")).await;
        let mut keys = json!({});
        let mut one_time = None;
        for machine in [&sender, &reader] {
            for outgoing in machine.outgoing_requests().await.unwrap() {
                if let AnyOutgoingRequest::KeysUpload(upload) = outgoing.request() {
                    keys[machine.user_id().as_str()][machine.device_id().as_str()] =
                        serde_json::to_value(&upload.device_keys).unwrap();
                    if machine.user_id() == reader.user_id() {
                        one_time = Some(upload.one_time_keys.clone());
                    }
                }
            }
        }
        let mut query = get_keys::v3::Response::new();
        query.device_keys = serde_json::from_value(keys).unwrap();
        for machine in [&sender, &reader] {
            let (id, _) = machine.query_keys_for_users([sender.user_id(), reader.user_id()]);
            machine.mark_request_as_sent(&id, &query).await.unwrap();
        }
        let (id, _) = sender
            .get_missing_sessions(std::iter::once(reader.user_id()))
            .await
            .unwrap()
            .unwrap();
        let key = one_time.unwrap().into_iter().next().unwrap();
        let claimed = claim_keys::v3::Response::new(BTreeMap::from([(
            reader.user_id().to_owned(),
            BTreeMap::from([(reader.device_id().to_owned(), BTreeMap::from([key]))]),
        )]));
        sender.mark_request_as_sent(&id, &claimed).await.unwrap();
        let room = <&RoomId>::try_from(ROOM).unwrap();
        let mut to_device = Vec::new();
        for share in sender
            .share_room_key(
                room,
                std::iter::once(reader.user_id()),
                EncryptionSettings::default(),
            )
            .await
            .unwrap()
        {
            for content in share.messages[reader.user_id()].values() {
                let content: Value = serde_json::from_str(content.json().get()).unwrap();
                to_device.push(
                    serde_json::from_value(
                        json!({"sender":SENDER,"type":share.event_type,"content":content}),
                    )
                    .unwrap(),
                );
            }
        }
        assert!(
            !to_device.is_empty(),
            "the room key goes to the reading device"
        );
        let settings = DecryptionSettings {
            sender_device_trust_requirement: TrustRequirement::Untrusted,
        };
        reader
            .receive_sync_changes(
                EncryptionSyncChanges {
                    to_device_events: to_device,
                    changed_devices: &Default::default(),
                    one_time_keys_counts: &Default::default(),
                    unused_fallback_keys: None,
                    next_batch_token: None,
                },
                &settings,
            )
            .await
            .unwrap();
        let mut events = Vec::new();
        for (index, content) in contents.iter().enumerate() {
            let encrypted = sender
                .encrypt_room_event_raw(
                    room,
                    "m.room.message",
                    &Raw::from_json_string(content.to_string()).unwrap(),
                )
                .await
                .unwrap();
            let event = serde_json::from_value(json!({"type":"m.room.encrypted",
                "event_id":format!("$message{index}"),"room_id":ROOM,"sender":SENDER,
                "origin_server_ts":1_764_400_000_000u64 + index as u64,"content":encrypted.content}))
            .unwrap();
            events.push(
                reader
                    .decrypt_room_event(&event, room, &settings)
                    .await
                    .unwrap(),
            );
        }
        events
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::{READER, SENDER, decrypted};
    use super::*;
    use matrix_sdk::deserialized_responses::{
        DeviceLinkProblem, TimelineEvent, VerificationLevel, VerificationState,
    };
    use serde_json::{Value, json};
    use std::sync::Arc;

    fn text(body: &str, mentions: &[&str]) -> Value {
        json!({"msgtype":"m.text","body":body,"m.mentions":{"user_ids":mentions}})
    }

    /// The messages the Agent's computer does not take, though each one
    /// mentions the Agent, and why.
    fn not_requests() -> Vec<(&'static str, Value)> {
        vec![
            (
                "an image with a caption",
                json!({"msgtype":"m.image","body":"@agent what is this?",
                "url":"mxc://example.test/image","m.mentions":{"user_ids":[READER]}}),
            ),
            (
                "a file",
                json!({"msgtype":"m.file","body":"@agent read this","url":"mxc://example.test/file",
                "m.mentions":{"user_ids":[READER]}}),
            ),
            (
                "a notice",
                json!({"msgtype":"m.notice","body":"@agent build finished",
                "m.mentions":{"user_ids":[READER]}}),
            ),
            (
                "an emote",
                json!({"msgtype":"m.emote","body":"waves at @agent","m.mentions":{"user_ids":[READER]}}),
            ),
            (
                "a body over 64 KiB",
                text(&"a".repeat(MAX_BODY_BYTES + 1), &[READER]),
            ),
            ("a blank body", text(" \n ", &[READER])),
            (
                "an edit",
                json!({"msgtype":"m.text","body":"* @agent summarise this","m.mentions":{"user_ids":[READER]},
                "m.new_content":{"msgtype":"m.text","body":"@agent summarise this","m.mentions":{"user_ids":[READER]}},
                "m.relates_to":{"rel_type":"m.replace","event_id":"$original"}}),
            ),
        ]
    }

    #[tokio::test]
    async fn a_request_is_a_text_message_of_its_sender_from_a_linked_device() {
        let mut contents = vec![
            text("@agent summarise this", &[READER]),
            json!({"msgtype":"m.text","body":"@agent and in the thread","m.mentions":{"user_ids":[READER]},
                "m.relates_to":{"rel_type":"m.thread","event_id":"$root","is_falling_back":true,
                "m.in_reply_to":{"event_id":"$root"}}}),
            text("Bob, lunch?", &[]),
            text(&"a".repeat(MAX_BODY_BYTES), &[]),
        ];
        let refused = not_requests();
        contents.extend(refused.iter().map(|(_, content)| content.clone()));
        let events = decrypted(&contents).await;
        // Decrypted from a device that is known and not cross-signed.
        assert_eq!(
            events[0].encryption_info.verification_state,
            VerificationState::Unverified(VerificationLevel::UnsignedDevice)
        );
        let request = decrypted_request(&events[0], SENDER).unwrap();
        assert_eq!(request.body, "@agent summarise this");
        assert_eq!(request.mentions, BTreeSet::from([READER.to_owned()]));
        assert_eq!(request.thread_root, None);
        let threaded = decrypted_request(&events[1], SENDER).unwrap();
        assert_eq!(threaded.thread_root.as_deref(), Some("$root"));
        // A request that mentions nobody, and one of exactly 64 KiB.
        assert!(
            decrypted_request(&events[2], SENDER)
                .unwrap()
                .mentions
                .is_empty()
        );
        assert_eq!(
            decrypted_request(&events[3], SENDER).unwrap().body.len(),
            MAX_BODY_BYTES
        );
        for ((case, _), event) in refused.iter().zip(&events[4..]) {
            assert_eq!(decrypted_request(event, SENDER), None, "{case}");
        }
        // Another sender than the one Megolm authenticates.
        assert_eq!(decrypted_request(&events[0], READER), None);
    }

    #[tokio::test]
    async fn a_request_is_refused_from_a_device_not_linked_to_its_sender() {
        let mut event = decrypted(&[text("@agent summarise this", &[READER])])
            .await
            .remove(0);
        for (level, taken) in [
            (VerificationLevel::UnsignedDevice, true),
            (VerificationLevel::UnverifiedIdentity, true),
            (
                VerificationLevel::None(DeviceLinkProblem::MissingDevice),
                false,
            ),
            (
                VerificationLevel::None(DeviceLinkProblem::InsecureSource),
                false,
            ),
            (VerificationLevel::MismatchedSender, false),
            (VerificationLevel::VerificationViolation, false),
        ] {
            Arc::make_mut(&mut event.encryption_info).verification_state =
                VerificationState::Unverified(level.clone());
            assert_eq!(
                decrypted_request(&event, SENDER).is_some(),
                taken,
                "{level:?}"
            );
        }
        Arc::make_mut(&mut event.encryption_info).verification_state = VerificationState::Verified;
        assert!(decrypted_request(&event, SENDER).is_some());
        // Megolm authenticates another sender: the event's envelope is no
        // proof.
        Arc::make_mut(&mut event.encryption_info).sender = READER.try_into().unwrap();
        assert_eq!(decrypted_request(&event, SENDER), None);
    }

    #[tokio::test]
    async fn a_timeline_reads_the_same_request_as_the_agents_device() {
        // A timeline item keeps what `TimelineEvent::raw` and
        // `TimelineEventKind::encryption_info` give, as its `original_json`
        // and `encryption_info`.
        let mut contents = vec![
            text("@agent summarise this", &[READER]),
            text("Bob, lunch?", &[]),
        ];
        contents.extend(not_requests().into_iter().map(|(_, content)| content));
        for event in decrypted(&contents).await {
            let taken = decrypted_request(&event, SENDER);
            let item = TimelineEvent::from_decrypted(event, None);
            let read = request(
                item.raw(),
                item.kind.encryption_info().map(|info| &**info),
                SENDER,
            );
            assert_eq!(read, taken);
        }
        // Not decrypted: no request.
        let plain = TimelineEvent::from_plaintext(
            Raw::from_json_string(
                json!({"type":"m.room.message","event_id":"$plain","sender":SENDER,
                "origin_server_ts":1,"content":text("@agent hi", &[READER])})
                .to_string(),
            )
            .unwrap(),
        );
        assert_eq!(
            request(
                plain.raw(),
                plain.kind.encryption_info().map(|info| &**info),
                SENDER
            ),
            None
        );
    }

    #[test]
    fn a_request_is_for_an_agent_it_mentions_or_in_a_direct_room() {
        let mentions = BTreeSet::from([READER.to_owned()]);
        assert!(is_for(&mentions, READER, || panic!(
            "not asked when mentioned"
        )));
        assert!(!is_for(&BTreeSet::new(), READER, || false));
        assert!(is_for(&BTreeSet::new(), READER, || true));
        assert!(!is_for(
            &BTreeSet::from(["@bob:example.test".to_owned()]),
            READER,
            || false
        ));
    }
}
