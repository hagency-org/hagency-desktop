//! A message sent again names the one it was sent for; every place a device
//! of its sender can find the new message stops the first one's offer. The
//! record of what was sent again is one for the process, so each test keeps
//! to a room of its own.
use super::*;
use crate::hagency::resend_offers::{self, SENT_AGAIN_FIELD};
use matrix_sdk::ruma::{event_id, room_id, serde::Raw, user_id};
use serde_json::{json, Value};
use wiremock::{
    matchers::{method, path_regex, query_param},
    Mock, MockServer, ResponseTemplate,
};

/// A message as the server returns it, with `extra` in its content.
fn message(id: &str, sender: &str, extra: Value) -> Value {
    let mut content = json!({"msgtype":"m.text","body":"hello"});
    content.as_object_mut().unwrap().extend(extra.as_object().cloned().unwrap_or_default());
    json!({"type":"m.room.message","event_id":id,"sender":sender,"origin_server_ts":10,"content":content})
}

fn raw(event: Value) -> Raw<AnySyncTimelineEvent> {
    Raw::from_json_string(event.to_string()).unwrap()
}

/// The Agent the tests' messages are offered for, as a press names it.
fn first_agent() -> [OwnedUserId; 1] {
    [user_id!("@first:x").to_owned()]
}

/// Whether `event_id` is kept from being offered for that Agent.
fn sent(room_id: &RoomId, event_id: &EventId) -> bool {
    sent_again(room_id, event_id, user_id!("@first:x"))
}

#[test]
fn a_copy_names_its_first_message_wherever_a_timeline_shows_it() {
    let room = room_id!("!copies-in-a-timeline:x");
    let copy = raw(message("$copy", "@me:x", json!({SENT_AGAIN_FIELD: {"event_id": "$first"}})));
    let theirs = raw(message("$their_copy", "@them:x", json!({SENT_AGAIN_FIELD: {"event_id": "$theirs"}})));
    let plain = raw(message("$plain", "@me:x", json!({})));
    // A message whose text mentions the field is read, and names nothing.
    let mentions = raw(message("$mentions", "@me:x", json!({"body": SENT_AGAIN_FIELD})));
    // The items a timeline holds when it is first watched: the copy came
    // from another device of the sender, or before a restart.
    assert!(note_sent_again_by(room, [(true, Some(&plain)), (false, Some(&theirs)), (true, Some(&mentions)), (true, Some(&copy))]));
    assert!(sent(room, event_id!("$first")));
    // Someone else's message names nothing for this sender.
    assert!(!sent(room, event_id!("$theirs")));
    // A later change that shows the same copy again changes nothing, so the
    // room is not drawn again for it.
    assert!(!note_sent_again_by(room, [(true, Some(&copy))]));
    // A copy that arrives later is read the same way.
    let later = raw(message("$later_copy", "@me:x", json!({SENT_AGAIN_FIELD: {"event_id": "$second"}})));
    assert!(note_sent_again_by(room, [(true, Some(&plain)), (true, Some(&later))]));
    assert!(sent(room, event_id!("$second")));
    // A malformed name is no name.
    for bad in [json!("$bad"), json!({"event_id": "bad"}), json!({"event_id": "$ bad"}), json!({"event_id": 7}), json!({})] {
        let malformed = raw(message("$malformed", "@me:x", json!({SENT_AGAIN_FIELD: bad})));
        assert!(!note_sent_again_by(room, [(true, Some(&malformed))]), "{bad}");
    }
    assert!(!sent(room, event_id!("$bad")));
    // A local echo has no JSON: a copy that has not gone out is read from
    // the send queue.
    assert!(!note_sent_again_by(room, [(true, None)]));
}

#[test]
fn a_failure_another_try_can_fix_offers_the_message_again_and_one_no_try_can_does_not() {
    let _turn = resend_offers::test_turn();
    let room = room_id!("!send-again-failures:x");
    let (later, unloaded, never) = (event_id!("$fails_for_now"), event_id!("$fails_until_loaded"), event_id!("$fails_for_good"));
    test_read_copies(room.as_str(), None);
    assert!(resend_offers::merge_read(resend_offers::TEST_READER, room.as_str(), "", &offered(room, &[later, unloaded, never])));
    // Pressed: none is offered while its copy is being made.
    for pressed in [later, unloaded, never] {
        note_sent_again(room, pressed, &first_agent());
        assert!(resend_offers::for_event(room.as_str(), pressed.as_str()).is_none());
    }
    // Not readable yet, the room's encryption not confirmed, an Agent's
    // device not ready, the send refused, or all that not done in time:
    // offered again.
    assert_eq!(send_again_failed(room, later, &first_agent(), &SendAgain::Later), "Could not send the message again. Try again in a moment.");
    assert!(!sent(room, later));
    assert!(resend_offers::for_event(room.as_str(), later.as_str()).is_some());
    // Not loaded by its timeline, which waiting does not change: offered
    // again, and its sender reads how to load it.
    assert_eq!(send_again_failed(room, unloaded, &first_agent(), &SendAgain::Unloaded), "Scroll to the message to send it again.");
    assert!(!sent(room, unloaded));
    assert!(resend_offers::for_event(room.as_str(), unloaded.as_str()).is_some());
    // Not the sender's message, or removed: not offered again while this
    // client runs.
    assert_eq!(send_again_failed(room, never, &first_agent(), &SendAgain::Never), "This message can no longer be sent again.");
    assert!(sent(room, never));
    assert!(resend_offers::for_event(room.as_str(), never.as_str()).is_none());
}

/// The SDK as the app runs it: the items a timeline starts with carry the
/// JSON of the user's own messages, and a copy that has not gone out is a
/// local echo without its content's extra fields, kept with them in the
/// room's send queue.
#[tokio::test]
async fn copies_are_read_from_a_timelines_first_items_and_from_the_send_queue() {
    let server = MockServer::start().await;
    Mock::given(method("GET")).and(path_regex(".*/sync"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "next_batch": "first",
            "rooms": {"join": {"!first-items:example.org": {
                "state": {"events": [
                    {"type":"m.room.create","state_key":"","event_id":"$create","sender":"@me:example.org","origin_server_ts":1,"content":{"creator":"@me:example.org","room_version":"10"}},
                    {"type":"m.room.member","state_key":"@me:example.org","event_id":"$me","sender":"@me:example.org","origin_server_ts":2,"content":{"membership":"join"}},
                    {"type":"m.room.member","state_key":"@them:example.org","event_id":"$them","sender":"@them:example.org","origin_server_ts":3,"content":{"membership":"join"}}
                ]},
                "timeline": {"limited": false, "prev_batch": "older", "events": [
                    message("$first_message", "@me:example.org", json!({})),
                    message("$copy_message", "@me:example.org", json!({SENT_AGAIN_FIELD: {"event_id": "$first_message"}})),
                    message("$their_message", "@them:example.org", json!({SENT_AGAIN_FIELD: {"event_id": "$their_first"}})),
                ]}
            }}}
        })))
        .mount(&server).await;
    let client = Client::builder().homeserver_url(server.uri())
        .server_versions([matrix_sdk::ruma::api::MatrixVersion::V1_11]).build().await.unwrap();
    client.matrix_auth().restore_session(serde_json::from_value(json!({
        "access_token":"fixture", "user_id":"@me:example.org", "device_id":"COPIES"
    })).unwrap(), Default::default()).await.unwrap();
    client.sync_once(matrix_sdk::config::SyncSettings::default().timeout(Duration::ZERO)).await.unwrap();
    let room = client.get_room(room_id!("!first-items:example.org")).unwrap();
    let timeline = room.timeline_builder().build().await.unwrap();
    let (items, _updates) = timeline.subscribe().await;
    assert!(note_sent_again_by(room.room_id(), seen_events(&items, 0)));
    assert!(sent(room.room_id(), event_id!("$first_message")));
    assert!(!sent(room.room_id(), event_id!("$their_first")));

    // A copy that has not gone out: the send queue keeps it, across a restart.
    client.send_queue().set_enabled(false).await;
    timeline.send_with_extra_content(
        RoomMessageEventContent::text_plain("hello").into(),
        Some(resend_offers::marker("$queued_first", ["@first:x"])),
    ).await.unwrap();
    let echo = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let Some(echo) = timeline.items().await.iter().find_map(|item| item.as_event().filter(|e| e.is_local_echo()).cloned()) {
                break echo;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.expect("the copy shows as a local echo");
    assert!(echo.original_json().is_none());
    assert!(!note_sent_again_by(room.room_id(), [(echo.is_own(), echo.original_json())]));
    assert!(!sent(room.room_id(), event_id!("$queued_first")));
    let (queued, _) = room.send_queue().subscribe().await.unwrap();
    assert!(note_queued_copies(room.room_id(), queued_contents(&queued)));
    assert!(sent(room.room_id(), event_id!("$queued_first")));
    // Read again when the room's timeline is watched anew, it changes nothing.
    assert!(!note_queued_copies(room.room_id(), queued_contents(&queued)));
}

/// The content of a new message sent again for `first` to the tests' Agent,
/// as the send queue keeps it.
fn copy_content(first: &EventId) -> Raw<AnyMessageLikeEventContent> {
    Raw::from_json_string(json!({"msgtype":"m.text","body":"hello",
        SENT_AGAIN_FIELD: {"event_id": first.as_str(), "agents": ["@first:x"]}}).to_string()).unwrap()
}

/// A new message sent again keeps its first message from being offered
/// while it waits in the send queue. Sent, it keeps it for good. Cancelled,
/// as the user cancels one that failed for good (it waits as any message of
/// theirs that failed, to be retried or cancelled), it keeps it no longer:
/// the first message is offered again. So it is for one read from the queue
/// when a timeline starts, as after a restart.
#[test]
fn a_copy_cancelled_in_the_send_queue_offers_its_message_again() {
    let _turn = resend_offers::test_turn();
    let room = room_id!("!copy-leaves-queue:x");
    let (cancelled, sent_out, from_before, edited) =
        (event_id!("$copy_cancelled"), event_id!("$copy_sent"), event_id!("$copy_from_before"), event_id!("$copy_edited"));
    test_read_copies(room.as_str(), None);
    assert!(resend_offers::merge_read(resend_offers::TEST_READER, room.as_str(), "", &offered(room, &[cancelled, sent_out, from_before, edited])));
    let offers = |first: &EventId| resend_offers::for_event(room.as_str(), first.as_str()).is_some();
    let cancel = |transaction: &TransactionId| note_copies_in(room, &RoomSendQueueUpdate::CancelledLocalEvent { transaction_id: transaction.to_owned() });
    // Pressed here; its copy waits in the queue.
    let (one, two, three, four) = (TransactionId::new(), TransactionId::new(), TransactionId::new(), TransactionId::new());
    note_sent_again(room, cancelled, &first_agent());
    assert!(!note_queued_copies(room, [(&*one, &copy_content(cancelled))]));
    assert!(!offers(cancelled));
    // A cancel of another message changes nothing, nor one of another
    // room's message with the same transaction.
    assert!(!cancel(&two));
    assert!(!note_copies_in(room_id!("!another-queue:x"), &RoomSendQueueUpdate::CancelledLocalEvent { transaction_id: one.clone() }));
    assert!(!offers(cancelled));
    // Cancelled: offered again.
    assert!(cancel(&one));
    assert!(!sent(room, cancelled));
    assert!(offers(cancelled));
    // Sent: not offered again, also once a later press of it fails for now.
    note_sent_again(room, sent_out, &first_agent());
    note_queued_copies(room, [(&*two, &copy_content(sent_out))]);
    assert!(!note_copies_in(room, &RoomSendQueueUpdate::SentEvent { transaction_id: two.clone(), event_id: event_id!("$the_copy").to_owned() }));
    assert!(!cancel(&two));
    send_again_failed(room, sent_out, &first_agent(), &SendAgain::Later);
    assert!(sent(room, sent_out));
    assert!(!offers(sent_out));
    // Read from the queue when a timeline starts, without a press here.
    assert!(note_queued_copies(room, [(&*three, &copy_content(from_before))]));
    assert!(!offers(from_before));
    assert!(cancel(&three));
    assert!(offers(from_before));
    // Edited while it waits: one that still names its message keeps it; one
    // that no longer does leaves it offered.
    note_sent_again(room, edited, &first_agent());
    note_queued_copies(room, [(&*four, &copy_content(edited))]);
    let edit = |content: Raw<AnyMessageLikeEventContent>| note_copies_in(room, &RoomSendQueueUpdate::ReplacedLocalEvent {
        transaction_id: four.clone(),
        new_content: matrix_sdk::store::SerializableEventContent::from_raw(content, "m.room.message".to_owned()),
    });
    edit(copy_content(edited));
    assert!(!offers(edited));
    edit(Raw::from_json_string(json!({"msgtype":"m.text","body":"hello again"}).to_string()).unwrap());
    assert!(offers(edited));
}

/// The send queue as the app runs it: a new message sent again starts to
/// wait there, and leaves it cancelled, each with its transaction.
#[tokio::test]
async fn the_send_queue_tells_when_a_copy_waits_and_when_it_is_cancelled() {
    let _turn = resend_offers::test_turn();
    let server = MockServer::start().await;
    let room_id = room_id!("!copy-in-queue:example.org");
    let first = event_id!("$queued_then_cancelled");
    Mock::given(method("GET")).and(path_regex(".*/sync"))
        .respond_with(ResponseTemplate::new(200).set_body_json(first_sync(room_id.as_str(), vec![
            message(first.as_str(), "@me:example.org", json!({})),
        ])))
        .mount(&server).await;
    let client = signed_in(&server, None, "QUEUE").await;
    client.sync_once(matrix_sdk::config::SyncSettings::default().timeout(Duration::ZERO)).await.unwrap();
    // Nothing leaves the queue: the copy waits, as one that failed does.
    client.send_queue().set_enabled(false).await;
    let room = client.get_room(room_id).unwrap();
    let timeline = room.timeline_builder().build().await.unwrap();
    test_read_copies(room_id.as_str(), None);
    assert!(resend_offers::merge_read(resend_offers::TEST_READER, room_id.as_str(), "", &offered(room_id, &[first])));
    let (_, mut updates) = room.send_queue().subscribe().await.unwrap();
    note_sent_again(room_id, first, &first_agent());
    let handle = timeline.send_with_extra_content(
        RoomMessageEventContent::text_plain("hello").into(),
        Some(resend_offers::marker(first.as_str(), ["@first:x"])),
    ).await.unwrap();
    // It waits: it was not offered since the press, and is not now.
    assert!(!read_until(room_id, &mut updates, |update| matches!(update, RoomSendQueueUpdate::NewLocalEvent(_))).await);
    assert!(resend_offers::for_event(room_id.as_str(), first.as_str()).is_none());
    // The user cancels it: offered again.
    assert!(handle.abort().await.unwrap());
    assert!(read_until(room_id, &mut updates, |update| matches!(update, RoomSendQueueUpdate::CancelledLocalEvent { .. })).await);
    assert!(resend_offers::for_event(room_id.as_str(), first.as_str()).is_some());
}

/// Reads each update of a room's send queue as the app does
/// (`note_copies_in`), until one that is `wanted`. True when what it read of
/// that one changed an offer.
async fn read_until(room_id: &RoomId, updates: &mut broadcast::Receiver<RoomSendQueueUpdate>, wanted: fn(&RoomSendQueueUpdate) -> bool) -> bool {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let update = updates.recv().await.unwrap();
            let changed = note_copies_in(room_id, &update);
            if wanted(&update) { break changed; }
        }
    }).await.expect("the send queue tells")
}

/// The room's status, offering each of `events` to its sender.
fn offered(room: &RoomId, events: &[&EventId]) -> Value {
    json!({"executions": events.iter().map(|event| json!({"roomId":room.as_str(),"threadRoot":event.as_str(),
        "eventId":event.as_str(),"agentMxid":"@first:x","canSendAgain":true})).collect::<Vec<_>>()})
}

/// A press whose new message is not ready in time, as when the request for
/// the room's encryption hangs, ends at its deadline and is taken back: the
/// message is offered again, and nothing went out.
#[tokio::test]
async fn a_press_not_ready_by_its_deadline_is_taken_back() {
    let _turn = resend_offers::test_turn();
    let room = room_id!("!send-again-deadline:x");
    let first = event_id!("$never_ready");
    test_read_copies(room.as_str(), None);
    assert!(resend_offers::merge_read(resend_offers::TEST_READER, room.as_str(), "", &offered(room, &[first])));
    note_sent_again(room, first, &first_agent());
    assert!(resend_offers::for_event(room.as_str(), first.as_str()).is_none());
    // A step that never answers.
    let again = within(Duration::from_millis(20), std::future::pending::<Result<(), SendAgain>>()).await.unwrap_err();
    assert_eq!(again, SendAgain::Later);
    assert_eq!(send_again_failed(room, first, &first_agent(), &again), "Could not send the message again. Try again in a moment.");
    assert!(resend_offers::for_event(room.as_str(), first.as_str()).is_some());
    // Steps done in time keep what they made, and their own failure.
    assert_eq!(within(SEND_AGAIN_DEADLINE, async { Ok::<_, SendAgain>(7) }).await, Ok(7));
    assert_eq!(within(SEND_AGAIN_DEADLINE, async { Err::<(), _>(SendAgain::Never) }).await, Err(SendAgain::Never));
}

#[test]
fn a_new_message_read_here_outlives_a_press_that_failed_for_now() {
    let _turn = resend_offers::test_turn();
    let room = room_id!("!read-outlives-press:x");
    let (pressed_first, read_first) = (event_id!("$pressed_then_read"), event_id!("$read_then_pressed"));
    test_read_copies(room.as_str(), None);
    assert!(resend_offers::merge_read(resend_offers::TEST_READER, room.as_str(), "", &offered(room, &[pressed_first, read_first])));
    for first in [pressed_first, read_first] {
        assert!(resend_offers::for_event(room.as_str(), first.as_str()).is_some());
    }
    // A new message sent for `first` to the Agent it is offered for.
    let copy = |first: &EventId| raw(message("$from_elsewhere", "@me:x", json!({SENT_AGAIN_FIELD: {"event_id": first.as_str(), "agents": ["@first:x"]}})));
    // Pressed here; then the new message another device sent for it arrives.
    // It was not offered for that Agent while pressed, so nothing on screen
    // changes.
    note_sent_again(room, pressed_first, &first_agent());
    assert!(!note_sent_again_by(room, [(true, Some(&copy(pressed_first)))]));
    // The other way round: read first, pressed afterwards from a card drawn
    // before.
    assert!(note_sent_again_by(room, [(true, Some(&copy(read_first)))]));
    note_sent_again(room, read_first, &first_agent());
    // This device's own new message cannot go out now. The press is taken
    // back, the new message read here is not: neither is offered again.
    for first in [pressed_first, read_first] {
        send_again_failed(room, first, &first_agent(), &SendAgain::Later);
        assert!(sent(room, first));
        assert!(resend_offers::for_event(room.as_str(), first.as_str()).is_none());
    }
}

#[test]
fn the_record_drops_only_entries_of_rooms_no_timeline_reads() {
    let (read, unread) = (room_id!("!bound-read:x"), room_id!("!bound-unread:x"));
    let event = |n: usize| OwnedEventId::try_from(format!("$bound{n}")).unwrap();
    // A record of its own: the process's record is shared by every test.
    let mut record = SentAgainRecord::new();
    record.readings.push(CopyReading { id: u64::MAX, room: read.to_owned(), thread: None, ready: true, synced: true });
    for n in 0..SENT_AGAIN_KEPT / 2 {
        assert!(record.note(read, &event(n), None, false));
    }
    for n in 0..SENT_AGAIN_KEPT {
        assert!(record.note(unread, &event(n), None, n % 2 == 0));
    }
    // At the bound, the oldest entries of the room no timeline reads went;
    // every entry of the room a timeline reads stayed.
    assert_eq!(record.entries.len(), SENT_AGAIN_KEPT);
    assert!((0..SENT_AGAIN_KEPT / 2).all(|n| record.covers(read, &event(n), None)));
    assert!(!record.covers(unread, &event(0), None) && !record.covers(unread, &event(SENT_AGAIN_KEPT / 2 - 1), None));
    assert!(record.covers(unread, &event(SENT_AGAIN_KEPT / 2), None) && record.covers(unread, &event(SENT_AGAIN_KEPT - 1), None));
    // Past the bound, a room a timeline reads keeps all it reads: the record
    // grows by it alone.
    for n in SENT_AGAIN_KEPT / 2..SENT_AGAIN_KEPT * 2 {
        assert!(record.note(read, &event(n), None, false));
    }
    assert!((0..SENT_AGAIN_KEPT * 2).all(|n| record.covers(read, &event(n), None)));
    assert!(record.entries.iter().all(|entry| *entry.room == *read));
    // Once no timeline reads it, its oldest entries go first.
    record.readings.clear();
    assert!(record.note(unread, &event(0), None, false));
    assert_eq!(record.entries.len(), SENT_AGAIN_KEPT);
    assert!(!record.covers(read, &event(0), None) && record.covers(read, &event(SENT_AGAIN_KEPT * 2 - 1), None));
    assert!(record.covers(unread, &event(0), None));
}

/// A message sent again to some of its Agents stays offered for the others:
/// a copy names the Agents it was sent to, and one that names none was sent
/// before copies named them, to every Agent.
#[test]
fn a_copy_keeps_its_message_from_being_offered_for_the_agents_it_names() {
    let room = room_id!("!copies-per-agent:x");
    let (one, every) = (event_id!("$sent_to_one"), event_id!("$sent_to_every"));
    let (first, second) = (user_id!("@first:x"), user_id!("@second:x"));
    let named = raw(message("$named_copy", "@me:x", json!({SENT_AGAIN_FIELD: {"event_id": one.as_str(), "agents": [first.as_str()]}})));
    let unnamed = raw(message("$unnamed_copy", "@me:x", json!({SENT_AGAIN_FIELD: {"event_id": every.as_str()}})));
    assert!(note_sent_again_by(room, [(true, Some(&named)), (true, Some(&unnamed))]));
    assert!(sent_again(room, one, first));
    assert!(!sent_again(room, one, second));
    assert!(sent_again(room, every, first) && sent_again(room, every, second));
    // The second Agent is sent the message again later: its own copy names it.
    let later = raw(message("$later_copy", "@me:x", json!({SENT_AGAIN_FIELD: {"event_id": one.as_str(), "agents": [second.as_str()]}})));
    assert!(note_sent_again_by(room, [(true, Some(&later))]));
    assert!(sent_again(room, one, second));
    // A press for both Agents that cannot go out now is taken back for both,
    // and only the press: a copy read here stays.
    let both = [first.to_owned(), second.to_owned()];
    let pressed = event_id!("$pressed_for_both");
    note_sent_again(room, pressed, &both);
    assert!(sent_again(room, pressed, first) && sent_again(room, pressed, second));
    send_again_failed(room, pressed, &both, &SendAgain::Later);
    assert!(!sent_again(room, pressed, first) && !sent_again(room, pressed, second));
    note_sent_again(room, one, &both);
    send_again_failed(room, one, &both, &SendAgain::Later);
    assert!(sent_again(room, one, first) && sent_again(room, one, second));
}

/// Once a copy's send has returned its event ID, the server is told which
/// message it was sent again for, and to which Agents; once while the app
/// runs: the timeline that reads the copy back tells it nothing more. After a
/// restart, the timeline that reads it tells the server again, which keeps
/// one record (`sent_again_links`). What the device itself reads of the copy
/// does not wait for the server: a server without the record changes nothing.
#[test]
fn a_copy_is_linked_to_its_message_once_its_send_has_returned_its_event_id() {
    use crate::hagency::sent_again_links::{test_restart, test_started, Link};
    let _turn = resend_offers::test_turn();
    let room = room_id!("!copy-linked:x");
    let (first, copy) = (event_id!("$linked_first"), event_id!("$linked_copy"));
    test_read_copies(room.as_str(), None);
    assert!(resend_offers::merge_read(resend_offers::TEST_READER, room.as_str(), "", &offered(room, &[first])));
    let transaction = TransactionId::new();
    note_sent_again(room, first, &first_agent());
    note_queued_copies(room, [(&*transaction, &copy_content(first))]);
    // While it waits, nothing is told.
    assert!(test_started(room.as_str()).is_empty());
    assert!(!note_copies_in(room, &RoomSendQueueUpdate::SentEvent { transaction_id: transaction.clone(), event_id: copy.to_owned() }));
    let link = Link { room: room.to_string(), original: first.to_string(), copy: copy.to_string(), agents: vec!["@first:x".into()] };
    assert_eq!(test_started(room.as_str()), [link.clone()]);
    // The message is not offered again here, whatever the server answers.
    assert!(sent(room, first));
    assert!(resend_offers::for_event(room.as_str(), first.as_str()).is_none());
    // The timeline reads the copy back: told once only.
    let read_back = raw(message(copy.as_str(), "@me:x", json!({SENT_AGAIN_FIELD: {"event_id": first.as_str(), "agents": ["@first:x"]}})));
    assert!(!note_sent_again_by(room, [(true, Some(&read_back))]));
    assert_eq!(test_started(room.as_str()).len(), 1);
    // Someone else's copy, and one that names no Agents, tell nothing.
    let theirs = raw(message("$their_linked_copy", "@them:x", json!({SENT_AGAIN_FIELD: {"event_id": "$theirs", "agents": ["@first:x"]}})));
    let unnamed = raw(message("$unnamed_linked_copy", "@me:x", json!({SENT_AGAIN_FIELD: {"event_id": "$before_names"}})));
    note_sent_again_by(room, [(false, Some(&theirs)), (true, Some(&unnamed))]);
    assert_eq!(test_started(room.as_str()).len(), 1);
    // After a restart the timeline tells the server of it again.
    test_restart(room.as_str());
    note_sent_again_by(room, [(true, Some(&read_back))]);
    assert_eq!(test_started(room.as_str()), [link.clone(), link]);
}

/// The room list's state says whether it has taken in a sync response: only
/// its first state, and an error or end of its very first request, do not.
#[test]
fn the_room_list_has_synced_once_it_has_taken_in_a_response() {
    use matrix_sdk_ui::room_list_service::State;
    assert!(!room_list_synced(&State::Init));
    assert!(!room_list_synced(&State::Error { from: Box::new(State::SettingUp) }));
    assert!(!room_list_synced(&State::Terminated { from: Box::new(State::SettingUp) }));
    for state in [
        State::SettingUp, State::Running, State::Recovering,
        State::Error { from: Box::new(State::Running) }, State::Terminated { from: Box::new(State::Recovering) },
    ] {
        assert!(room_list_synced(&state), "{state:?}");
    }
}

/// A timeline that has read its copies offers nothing before the room list
/// of its client has taken in a sync response since the client started: a
/// copy sent just before a restart may be in neither the send queue nor the
/// room's stored events until then. One that starts after it offers at once.
#[test]
fn a_timeline_offers_nothing_before_the_room_lists_first_sync() {
    let room = room_id!("!before-first-sync:x");
    let mut record = SentAgainRecord::new();
    record.start_reading(1, room, None);
    record.readings[0].ready = true;
    assert!(!record.copies_read(room, None));
    record.set_synced(true);
    assert!(record.copies_read(room, None));
    // Another timeline, after it.
    record.start_reading(2, room, Some(event_id!("$root").to_owned()));
    record.readings[1].ready = true;
    assert!(record.copies_read(room, Some(event_id!("$root"))));
    // A new client starts: its timelines wait for its own first sync, and
    // the ones already reading keep theirs.
    record.set_synced(false);
    record.start_reading(3, room_id!("!after-new-client:x"), None);
    record.readings[2].ready = true;
    assert!(!record.copies_read(room_id!("!after-new-client:x"), None));
    assert!(record.copies_read(room, None));
}

/// A room as the server returns it on a first sync, with `events` in its
/// timeline.
fn first_sync(room: &str, events: Vec<Value>) -> Value {
    json!({
        "next_batch": "first",
        "rooms": {"join": {room: {
            "state": {"events": [
                {"type":"m.room.create","state_key":"","event_id":"$create","sender":"@me:example.org","origin_server_ts":1,"content":{"creator":"@me:example.org","room_version":"10"}},
                {"type":"m.room.member","state_key":"@me:example.org","event_id":"$me","sender":"@me:example.org","origin_server_ts":2,"content":{"membership":"join"}},
                {"type":"m.room.member","state_key":"@them:example.org","event_id":"$them","sender":"@them:example.org","origin_server_ts":3,"content":{"membership":"join"}}
            ]},
            "timeline": {"limited": false, "prev_batch": "older", "events": events}
        }}}
    })
}

async fn signed_in(server: &MockServer, store: Option<&std::path::Path>, device: &str) -> Client {
    let mut builder = Client::builder().homeserver_url(server.uri())
        .server_versions([matrix_sdk::ruma::api::MatrixVersion::V1_11]);
    if let Some(store) = store {
        builder = builder.sqlite_store(store, None);
    }
    let client = builder.build().await.unwrap();
    // Nothing leaves the send queue: a new message waits there as it does
    // on a device that had not sent it yet.
    client.send_queue().set_enabled(false).await;
    client.matrix_auth().restore_session(serde_json::from_value(json!({
        "access_token":"fixture", "user_id":"@me:example.org", "device_id":device
    })).unwrap(), Default::default()).await.unwrap();
    client
}

/// What can and cannot be sent again, as the timeline shows a message.
#[tokio::test]
async fn a_message_not_loaded_or_not_readable_can_be_sent_later_and_one_not_the_users_or_removed_never() {
    let server = MockServer::start().await;
    let room_id = room_id!("!send-again-classes:example.org");
    Mock::given(method("GET")).and(path_regex(".*/sync"))
        .respond_with(ResponseTemplate::new(200).set_body_json(first_sync(room_id.as_str(), vec![
            message("$mine", "@me:example.org", json!({})),
            message("$theirs", "@them:example.org", json!({})),
            json!({"type":"m.room.message","event_id":"$removed","sender":"@me:example.org","origin_server_ts":11,"content":{},
                "unsigned":{"redacted_because":{"type":"m.room.redaction","event_id":"$removal","sender":"@me:example.org",
                    "origin_server_ts":12,"redacts":"$removed","content":{"redacts":"$removed"}}}}),
            json!({"type":"m.room.encrypted","event_id":"$locked","sender":"@me:example.org","origin_server_ts":13,"content":{
                "algorithm":"m.megolm.v1.aes-sha2","ciphertext":"AwgAEoAB","device_id":"ELSEWHERE",
                "sender_key":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","session_id":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}}),
        ])))
        .mount(&server).await;
    let client = signed_in(&server, None, "CLASSES").await;
    client.sync_once(matrix_sdk::config::SyncSettings::default().timeout(Duration::ZERO)).await.unwrap();
    let timeline = client.get_room(room_id).unwrap().timeline_builder().build().await.unwrap();
    // The user's own message, as shown.
    assert!(matches!(message_to_send_again(&timeline, event_id!("$mine")).await, Ok(MessageType::Text(_))));
    // Not loaded: a try works once it is. Its key may still arrive: another
    // try may work.
    assert_eq!(message_to_send_again(&timeline, event_id!("$absent")).await.err(), Some(SendAgain::Unloaded));
    let locked = timeline.item_by_event_id(event_id!("$locked")).await.expect("the encrypted message is shown");
    assert!(locked.content().is_unable_to_decrypt());
    assert_eq!(message_to_send_again(&timeline, event_id!("$locked")).await.err(), Some(SendAgain::Later));
    // Someone else's, or removed: no try can.
    assert_eq!(message_to_send_again(&timeline, event_id!("$theirs")).await.err(), Some(SendAgain::Never));
    assert!(timeline.item_by_event_id(event_id!("$removed")).await.is_some());
    assert_eq!(message_to_send_again(&timeline, event_id!("$removed")).await.err(), Some(SendAgain::Never));
}

/// A restart as the app makes one: a new client opens the store the last one
/// left, with a new message still in the send queue and others sent from
/// another device in the room's timeline, one of them to only one of its
/// message's Agents. The room's subscriber, the task the app runs for an open
/// timeline, reads them before the room offers anything. Nothing is offered
/// either before the room list's first sync, which brings a new message
/// kept in neither place: here one that another device sent while this one
/// was off, as a copy this one sent just before it stopped can be. Then a
/// message is offered for the Agents no new message was sent to.
#[tokio::test]
async fn after_a_restart_the_subscriber_reads_new_messages_before_the_room_offers_any() {
    let _turn = resend_offers::test_turn();
    // A new client starts: no sync of its room list yet.
    SENT_AGAIN.lock().unwrap().set_synced(false);
    let store = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    let room_id = room_id!("!restart:example.org");
    let marker = |first: &str| json!({SENT_AGAIN_FIELD: {"event_id": first}});
    Mock::given(method("GET")).and(path_regex(".*/sync")).and(query_param("since", "first"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "next_batch": "second",
            "rooms": {"join": {room_id.as_str(): {"timeline": {"limited": false, "events": [
                message("$arrived_copy", "@me:example.org", marker("$arrives_later")),
            ]}}}}
        })))
        .with_priority(1)
        .mount(&server).await;
    Mock::given(method("GET")).and(path_regex(".*/sync"))
        .respond_with(ResponseTemplate::new(200).set_body_json(first_sync(room_id.as_str(), vec![
            message("$in_timeline", "@me:example.org", json!({})),
            message("$in_queue", "@me:example.org", json!({})),
            message("$arrives_later", "@me:example.org", json!({})),
            message("$no_copy", "@me:example.org", json!({})),
            message("$to_two", "@me:example.org", json!({})),
            // A new message from before copies named their Agents: sent to
            // every Agent.
            message("$timeline_copy", "@me:example.org", marker("$in_timeline")),
            // One sent to the first of the two Agents only.
            message("$copy_to_one", "@me:example.org", json!({SENT_AGAIN_FIELD: {"event_id": "$to_two", "agents": ["@first:x"]}})),
        ])))
        .mount(&server).await;
    // Before the restart: a new message that has not gone out.
    {
        let client = signed_in(&server, Some(store.path()), "RESTART").await;
        client.sync_once(matrix_sdk::config::SyncSettings::default().timeout(Duration::ZERO)).await.unwrap();
        let room = client.get_room(room_id).unwrap();
        let timeline = room.timeline_builder().build().await.unwrap();
        timeline.send_with_extra_content(
            RoomMessageEventContent::text_plain("hello").into(),
            Some(resend_offers::marker("$in_queue", ["@first:x"])),
        ).await.unwrap();
        let (queued, _) = room.send_queue().subscribe().await.unwrap();
        assert_eq!(queued.len(), 1);
    }
    // The server offers all five, the last one for its two Agents: it does
    // not read the new messages.
    let firsts = ["$in_timeline", "$in_queue", "$arrives_later", "$no_copy", "$to_two"];
    let mut rows = firsts.iter().map(|first| json!({"roomId":room_id.as_str(),"threadRoot":first,"eventId":first,
        "agentMxid":"@first:x","canSendAgain":true})).collect::<Vec<_>>();
    rows.push(json!({"roomId":room_id.as_str(),"threadRoot":"$to_two","eventId":"$to_two","agentMxid":"@second:x","canSendAgain":true}));
    resend_offers::merge_read(resend_offers::TEST_READER, room_id.as_str(), "", &json!({"executions":rows}));
    // After it: nothing is offered before the room's timeline has read what
    // it starts with.
    let client = signed_in(&server, Some(store.path()), "RESTART").await;
    let room = client.get_room(room_id).expect("the room is in the store");
    let timeline = Arc::new(room.timeline_builder().build().await.unwrap());
    for first in firsts {
        assert!(resend_offers::for_event(room_id.as_str(), first).is_none(), "{first}");
    }
    let (update_sender, _update_receiver) = crate::timeline_updates::channel();
    let (_requests, request_receiver) = watch::channel(TimelineRequest { backwards_paginate: Vec::new(), is_timeline_open: true });
    let subscriber = tokio::spawn(timeline_subscriber_handler(timeline.clone(), update_sender, request_receiver, None));
    let first_copies_read = || SENT_AGAIN.lock().unwrap().readings.iter().any(|reading| reading.ready && *reading.room == *room_id);
    tokio::time::timeout(Duration::from_secs(20), async {
        while !first_copies_read() { tokio::time::sleep(Duration::from_millis(10)).await; }
    }).await.expect("the subscriber reads the timeline's first items and the send queue");
    // The new messages in the timeline and the one in the send queue were
    // read first, each for the Agents it names.
    assert!(sent(room_id, event_id!("$in_timeline")));
    assert!(sent_again(room_id, event_id!("$in_timeline"), user_id!("@second:x")));
    assert!(sent(room_id, event_id!("$in_queue")));
    assert!(sent(room_id, event_id!("$to_two")));
    assert!(!sent_again(room_id, event_id!("$to_two"), user_id!("@second:x")));
    // The room list has not synced yet: still nothing is offered.
    assert!(!copies_read(room_id, None));
    for first in firsts {
        assert!(resend_offers::for_event(room_id.as_str(), first).is_none(), "{first}");
    }
    // Its first sync brings a new message the timeline did not start with;
    // the timeline reads it, and the room list has synced.
    client.sync_once(matrix_sdk::config::SyncSettings::default().timeout(Duration::ZERO)).await.unwrap();
    tokio::time::timeout(Duration::from_secs(20), async {
        while !sent(room_id, event_id!("$arrives_later")) { tokio::time::sleep(Duration::from_millis(10)).await; }
    }).await.expect("the subscriber reads a new message that arrives");
    SENT_AGAIN.lock().unwrap().set_synced(true);
    assert!(copies_read(room_id, None));
    // Not offered: every message a new message was sent for. Offered: the
    // one without a new message, and the one sent again to one of its two
    // Agents, for the other one.
    for first in ["$in_timeline", "$in_queue", "$arrives_later"] {
        assert!(resend_offers::for_event(room_id.as_str(), first).is_none(), "{first}");
    }
    assert!(resend_offers::for_event(room_id.as_str(), "$no_copy").is_some());
    assert_eq!(resend_offers::for_event(room_id.as_str(), "$to_two").map(|offer| offer.agents), Some(vec!["@second:x".to_owned()]));
    // Once the timeline is gone, the room offers nothing until one reads it again.
    subscriber.abort();
    let _ = subscriber.await;
    assert!(!copies_read(room_id, None));
    assert!(resend_offers::for_event(room_id.as_str(), "$no_copy").is_none());
}
