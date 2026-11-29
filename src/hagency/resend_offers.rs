//! What "Send again" offers for each message of a room that ended without a
//! turn for some of the Agents it was sent to, as the last read of the room's
//! status said. The notice at the end of the timeline speaks about the newest
//! message; the card on a message offers its own, so an earlier message keeps
//! its offer when a newer one arrives.

use serde_json::Value;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

/// The line of a message that ended without a turn for `{agent}`.
pub const UNPROCESSED_BY: &str = "{agent} did not process this message. It will not retry automatically.";

/// The sender's way out of a message that ended without a turn: the same
/// message, sent again to the Agents that did not process it. The server
/// decides for which Agents that is: it knows that nothing of the message
/// reached a model or a tool, that the reader sent it, and that the Agent is
/// in the room and not stopped.
#[derive(Clone, Debug, PartialEq)]
pub struct Resend {
    pub event: String,
    /// The thread the message was sent in, when it was.
    pub thread: Option<String>,
    pub agents: Vec<String>,
}

/// The field a message sent again carries in its content: the message it
/// was sent for, and the Agents it was sent to. Every device of the sender
/// that has the new message stops offering the first one to them, also after
/// a restart. In an encrypted room it is encrypted with the rest of the
/// content.
pub const SENT_AGAIN_FIELD: &str = "org.hagency.sent_again";

/// The extra content of a message sent again for `event` to `agents`.
pub fn marker<'a>(event: &str, agents: impl IntoIterator<Item = &'a str>) -> serde_json::Map<String, Value> {
    let agents = agents.into_iter().collect::<Vec<_>>();
    serde_json::Map::from_iter([(SENT_AGAIN_FIELD.to_owned(), serde_json::json!({"event_id": event, "agents": agents}))])
}

/// Whether `json`, a message or its content, may name the message it was
/// sent again for. Most messages do not, and are not parsed.
pub fn may_name_original(json: &str) -> bool {
    json.contains(SENT_AGAIN_FIELD)
}

/// The message that `content`, a message's content, says it was sent again
/// for.
pub fn original_of(content: &Value) -> Option<&str> {
    content[SENT_AGAIN_FIELD]["event_id"].as_str().filter(|id| {
        id.starts_with('$') && (2..=255).contains(&id.len()) && !id.chars().any(|c| c.is_control() || c.is_whitespace())
    })
}

/// The Agents that `content`, the content of a message sent again, says it
/// was sent to. None when it gives no list of them, as a message sent again
/// before copies named their Agents does: such a message was sent to every
/// Agent the first one was offered for, and is read as sent to every Agent.
/// A list that is not one of Matrix IDs is read the same way.
pub fn agents_of(content: &Value) -> Option<Vec<&matrix_sdk::ruma::UserId>> {
    let agents = content[SENT_AGAIN_FIELD]["agents"].as_array()?;
    let agents = agents.iter()
        .map(|agent| agent.as_str().and_then(|id| <&matrix_sdk::ruma::UserId>::try_from(id).ok()))
        .collect::<Option<Vec<_>>>()?;
    (!agents.is_empty()).then_some(agents)
}

/// What some message offers changed: the cards on the messages are drawn
/// again.
#[derive(Clone, Copy, Debug)]
pub struct ResendOffersChanged;

/// The Agent a row is about, when the server names it.
pub fn row_agent(row: &Value) -> Option<&str> {
    row["agentMxid"].as_str().filter(|id| id.starts_with('@') && id.len() <= 255 && !id.chars().any(char::is_control))
}

/// What "Send again" would send for one message, from its rows: one row for
/// each Agent the message was sent to. A row from a server that does not say
/// whether a message can be sent again offers nothing.
pub fn of_message(rows: &[&Value]) -> Option<Resend> {
    let event = rows.first()?["eventId"].as_str()?;
    let agents = rows.iter()
        .filter(|r| r["eventId"] == event && r["canSendAgain"] == true)
        .filter_map(|r| row_agent(r))
        .map(str::to_owned)
        .collect::<Vec<_>>();
    if agents.is_empty() {
        return None;
    }
    let root = rows[0]["threadRoot"].as_str().filter(|root| *root != event);
    Some(Resend { event: event.to_owned(), thread: root.map(str::to_owned), agents })
}

/// The rows of a read of `room`, or of its thread `thread`.
fn rows_of<'a>(value: &'a Value, room: &str, thread: &str) -> Vec<&'a Value> {
    value["executions"].as_array().into_iter().flatten()
        .filter(|r| r["roomId"] == room && (thread.is_empty() || r["threadRoot"] == thread))
        .collect()
}

/// Every message that `rows` list, newest first as the server lists them,
/// whether or not it can be sent again.
fn listed<'a>(rows: &[&'a Value]) -> Vec<&'a str> {
    let mut events: Vec<&str> = Vec::new();
    for row in rows {
        if let Some(event) = row["eventId"].as_str()
            && !events.contains(&event)
        {
            events.push(event);
        }
    }
    events
}

/// What each message of `events`, as `rows` list it, offers.
fn offers_of(rows: &[&Value], events: &[&str]) -> Vec<Resend> {
    events.iter()
        .filter_map(|event| of_message(&rows.iter().copied().filter(|r| r["eventId"] == *event).collect::<Vec<_>>()))
        .collect()
}

/// Every message of a read of `room`, or of its thread `thread`, that can be
/// sent again, newest first as the server lists them.
pub fn of_read(value: &Value, room: &str, thread: &str) -> Vec<Resend> {
    let rows = rows_of(value, room, thread);
    offers_of(&rows, &listed(&rows))
}

/// A message as a read of the status lists it: one row for each Agent it was
/// sent to.
#[derive(Clone, Debug, PartialEq)]
struct Listed {
    event: String,
    rows: Vec<Value>,
}

#[derive(Default)]
struct State {
    /// The account the reads below belong to.
    identity: String,
    /// The messages the last read of each room, or thread of a room, listed.
    /// A message is kept by the newest read that lists it only.
    reads: HashMap<(String, String), Vec<Listed>>,
    /// Messages whose offer named something that cannot be addressed. They
    /// are not offered again by this client.
    refused: Vec<(String, String)>,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(Default::default);

/// Keep what a read of `room`, or of its thread `thread`, says of the
/// messages it lists. Returns whether that changed what this client says of
/// a message, or offers for it.
pub fn merge_read(identity: &str, room: &str, thread: &str, value: &Value) -> bool {
    let rows = rows_of(value, room, thread);
    let messages = listed(&rows).into_iter()
        .map(|event| Listed {
            event: event.to_owned(),
            rows: rows.iter().filter(|r| r["eventId"] == event).map(|r| (*r).clone()).collect(),
        })
        .collect::<Vec<_>>();
    let mut state = STATE.lock().unwrap();
    if state.identity != identity {
        state.identity = identity.to_owned();
        state.reads.clear();
        state.refused.clear();
    }
    // A change: a message this read lists that the room's reads kept other
    // rows of, or none, and a message the last read of this scope listed
    // that this one does not.
    let key = (room.to_owned(), thread.to_owned());
    let mut changed = messages.iter().any(|message| {
        state.reads.iter()
            .filter(|((r, _), _)| r == room)
            .flat_map(|(_, kept)| kept)
            .find(|kept| kept.event == message.event)
            .is_none_or(|kept| kept.rows != message.rows)
    });
    changed |= state.reads.get(&key)
        .is_some_and(|kept| kept.iter().any(|kept| !messages.iter().any(|message| message.event == kept.event)));
    // What this read says of a message replaces what an earlier read of the
    // room, or of another of its threads, said of it: an old read of a thread
    // does not keep an offer that a newer read of the room no longer makes. A
    // read that does not list a message says nothing of it.
    for ((kept_room, kept_thread), kept) in state.reads.iter_mut() {
        if kept_room == room && kept_thread != thread {
            kept.retain(|kept| !messages.iter().any(|message| message.event == kept.event));
        }
    }
    if messages.is_empty() {
        state.reads.remove(&key);
    } else {
        state.reads.insert(key, messages);
    }
    changed
}

/// The rows of `event` of `room` in the newest read of the status that lists
/// it, one for each Agent it was sent to: what this client says of the
/// message, on its card and on the notice alike.
pub fn newest_rows(room: &str, event: &str) -> Option<Vec<Value>> {
    let state = STATE.lock().unwrap();
    state.reads.iter()
        .filter(|((r, _), _)| r == room)
        .flat_map(|(_, messages)| messages)
        .find(|message| message.event == event)
        .map(|message| message.rows.clone())
}

/// What "Send again" offers on `event` of `room`, as the newest read that
/// lists it offers it (`offered`), for the Agents the message is for
/// (`addressing::shown`).
pub fn for_event(room: &str, event: &str) -> Option<Resend> {
    let rows = newest_rows(room, event)?;
    let rows = crate::hagency::addressing::shown(room, &rows.iter().collect::<Vec<_>>());
    offered(room, of_message(&rows.iter().collect::<Vec<_>>())?)
}

/// Whether the newest read that lists `event` of `room` has a row whose
/// addressing the server does not know: what this client shows of the
/// message then depends on how its timelines read it.
pub fn awaits_addressing(room: &str, event: &str) -> bool {
    newest_rows(room, event).is_some_and(|rows| rows.iter().any(|row| row["state"] == crate::hagency::addressing::ADDRESSING_UNKNOWN))
}

/// `offer`, a message of `room`, as this client offers it now: to the Agents
/// it has not sent the message again to (`unsent`), once the timeline its
/// copy would stand in has read the copies it holds.
pub fn offered(room: &str, offer: Resend) -> Option<Resend> {
    unsent(room, offer).filter(|offer| copies_read(room, offer))
}

/// `offer`, a message of `room`, without the Agents this client has already
/// sent it again to. None when no Agent is left, or when the message cannot
/// be sent again. An Agent whose end came after the message was sent again
/// to others is offered on its own.
pub fn unsent(room: &str, mut offer: Resend) -> Option<Resend> {
    let event = &offer.event;
    offer.agents.retain(|agent| !sent_again(room, event, agent));
    (!offer.agents.is_empty()).then_some(offer)
}

/// Whether the timeline that a copy of `offer` would stand in, the room's
/// own or its thread's, runs on this client and has read the copies it
/// started with. Until it has, `offer` is not shown: a copy read a moment
/// later would withdraw it, and a press in between would send the message a
/// second time.
pub fn copies_read(room: &str, offer: &Resend) -> bool {
    use matrix_sdk::ruma::{EventId, RoomId};
    let Ok(room) = <&RoomId>::try_from(room) else { return false };
    match offer.thread.as_deref().map(<&EventId>::try_from) {
        None => crate::sliding_sync::copies_read(room, None),
        Some(Ok(root)) => crate::sliding_sync::copies_read(room, Some(root)),
        Some(Err(_)) => false,
    }
}

/// Whether this client has already sent `event` of `room` again to `agent`,
/// or found that it cannot be sent again.
pub fn sent_again(room: &str, event: &str, agent: &str) -> bool {
    use matrix_sdk::ruma::{EventId, RoomId, UserId};
    let sent = matches!(
        (<&RoomId>::try_from(room), <&EventId>::try_from(event), <&UserId>::try_from(agent)),
        (Ok(room), Ok(event), Ok(agent)) if crate::sliding_sync::sent_again(room, event, agent)
    );
    sent || STATE.lock().unwrap().refused.iter().any(|(r, e)| r == room && e == event)
}

/// Send `offer`, a message of `room`, again as a new message to the Agents it
/// names. It goes out as a new message of the same account, so it is taken in
/// and counted like any other; the first one stays as it ended. Returns false
/// when what the server named cannot be addressed: it never will be, and the
/// message is not offered again.
pub fn send(room: &str, offer: &Resend) -> bool {
    use matrix_sdk::ruma::{OwnedEventId, OwnedRoomId, OwnedUserId};
    // The notice and the card offer the newest message both: whichever is
    // pressed second finds it sent, to every Agent it offers it for.
    let Some(offer) = unsent(room, offer.clone()) else { return true };
    let parsed = (|| {
        let room = OwnedRoomId::try_from(room).ok()?;
        let event = OwnedEventId::try_from(offer.event.as_str()).ok()?;
        let thread = match offer.thread.as_deref() {
            Some(root) => Some(OwnedEventId::try_from(root).ok()?),
            None => None,
        };
        let agents = offer.agents.iter().map(|a| OwnedUserId::try_from(a.as_str()).ok()).collect::<Option<Vec<_>>>()?;
        Some((room, event, thread, agents))
    })();
    let Some((room_id, event_id, thread_root, agents)) = parsed else {
        let mut state = STATE.lock().unwrap();
        if state.refused.len() >= 256 {
            state.refused.remove(0);
        }
        state.refused.push((room.to_owned(), offer.event.clone()));
        return false;
    };
    // One click sends once to each Agent, also after the room was left and
    // opened again.
    crate::sliding_sync::note_sent_again(&room_id, &event_id, &agents);
    crate::sliding_sync::submit_async_request(crate::sliding_sync::MatrixRequest::SendAgainToAgents {
        room_id,
        event_id,
        thread_root,
        agents,
    });
    true
}

/// The account every test that keeps reads reads as. The store is one for
/// the process and forgets its reads when the account changes, so each such
/// test reads as this one, keeps to rooms of its own, and takes `test_turn`.
#[cfg(test)]
pub(crate) const TEST_READER: &str = "@reader:x";

/// The turn of the tests of the room's status: the notice's tests read it as
/// other accounts while they hold the same turn.
#[cfg(test)]
pub(crate) fn test_turn() -> std::sync::MutexGuard<'static, ()> {
    crate::hagency::pending_approvals::TEST_TURN.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_sdk::ruma::OwnedUserId;
    use serde_json::json;

    fn row(event: &str, agent: &str, again: bool) -> Value {
        json!({"roomId":"!room:x","threadRoot":event,"eventId":event,"agentMxid":agent,
            "state":"expired","canSendAgain":again})
    }

    #[test]
    fn every_message_that_can_be_sent_again_is_offered_with_its_own_agents() {
        let value = json!({"executions":[
            row("$new","@first:x",false),
            row("$old","@first:x",true),
            row("$old","@second:x",true),
            row("$older","@second:x",false),
            row("$oldest","@first:x",true),
            {"roomId":"!other:x","threadRoot":"$elsewhere","eventId":"$elsewhere","agentMxid":"@first:x","canSendAgain":true},
        ]});
        assert_eq!(of_read(&value, "!room:x", ""), vec![
            Resend { event: "$old".into(), thread: None, agents: vec!["@first:x".into(), "@second:x".into()] },
            Resend { event: "$oldest".into(), thread: None, agents: vec!["@first:x".into()] },
        ]);
        // A reply in a thread is offered with its thread, and only in reads of
        // the room or of that thread.
        let reply = json!({"executions":[
            {"roomId":"!room:x","threadRoot":"$root","eventId":"$reply","agentMxid":"@first:x","canSendAgain":true},
        ]});
        let offered = vec![Resend { event: "$reply".into(), thread: Some("$root".into()), agents: vec!["@first:x".into()] }];
        assert_eq!(of_read(&reply, "!room:x", ""), offered);
        assert_eq!(of_read(&reply, "!room:x", "$root"), offered);
        assert!(of_read(&reply, "!room:x", "$another").is_empty());
        // A server that does not describe each Agent offers nothing.
        let old = json!({"executions":[{"roomId":"!room:x","eventId":"$e","state":"cancelled"}]});
        assert!(of_read(&old, "!room:x", "").is_empty());
    }

    #[test]
    fn a_message_sent_again_names_the_message_it_was_sent_for() {
        let mut content = json!({"msgtype":"m.text","body":"hello"});
        content.as_object_mut().unwrap().extend(marker("$first", ["@first:x", "@second:x"]));
        assert_eq!(original_of(&content), Some("$first"));
        // And the Agents it was sent to.
        let agents = agents_of(&content).unwrap();
        assert_eq!(agents.iter().map(|agent| agent.as_str()).collect::<Vec<_>>(), ["@first:x", "@second:x"]);
        // One sent before copies named their Agents names none: it was sent
        // to every Agent. So is one whose list is not one of Matrix IDs.
        assert!(agents_of(&json!({SENT_AGAIN_FIELD: {"event_id": "$first"}})).is_none());
        for bad in [json!([]), json!("@first:x"), json!(["@first:x", "first"]), json!(["@first:x", 7])] {
            assert!(agents_of(&json!({SENT_AGAIN_FIELD: {"event_id": "$first", "agents": bad}})).is_none(), "{bad}");
        }
        // Any other message names none, and a malformed name is no name.
        assert_eq!(original_of(&json!({"msgtype":"m.text","body":"hello"})), None);
        for bad in [json!("$first"), json!({"event_id":"first"}), json!({"event_id":"$ first"}), json!({"event_id":7})] {
            assert_eq!(original_of(&json!({SENT_AGAIN_FIELD: bad})), None);
        }
        // Only a message that carries the field is parsed at all.
        assert!(may_name_original(&content.to_string()));
        assert!(!may_name_original(r#"{"msgtype":"m.text","body":"hello"}"#));
    }

    const READER: &str = TEST_READER;

    fn offered(room: &str, event: &str, agent: &str) -> Value {
        json!({"executions":[{"roomId":room,"threadRoot":event,"eventId":event,"agentMxid":agent,"canSendAgain":true}]})
    }

    #[test]
    fn a_read_replaces_what_the_same_room_or_thread_offered() {
        let _turn = test_turn();
        crate::sliding_sync::test_read_copies("!kept:x", None);
        assert!(merge_read(READER, "!kept:x", "", &offered("!kept:x", "$kept", "@first:x")));
        // The same read again changes nothing, and neither does a read of a
        // room that offers nothing.
        assert!(!merge_read(READER, "!kept:x", "", &offered("!kept:x", "$kept", "@first:x")));
        assert!(!merge_read(READER, "!empty:x", "", &json!({"executions":[]})));
        assert_eq!(for_event("!kept:x", "$kept").unwrap().agents, vec!["@first:x".to_owned()]);
        assert!(for_event("!kept:x", "$other").is_none());
        assert!(for_event("!other:x", "$kept").is_none());
        // A read of one of the room's threads keeps what the room's read offers.
        assert!(!merge_read(READER, "!kept:x", "$thread", &json!({"executions":[]})));
        assert!(for_event("!kept:x", "$kept").is_some());
        // The offer ends when the server stops making it.
        assert!(merge_read(READER, "!kept:x", "", &json!({"executions":[]})));
        assert!(for_event("!kept:x", "$kept").is_none());
    }

    #[test]
    fn the_newest_read_that_lists_a_message_decides_its_offer() {
        let _turn = test_turn();
        crate::sliding_sync::test_read_copies("!newest:x", Some("$newest_root"));
        let reply = |again: bool| json!({"executions":[
            {"roomId":"!newest:x","threadRoot":"$newest_root","eventId":"$newest_reply","agentMxid":"@first:x","canSendAgain":again},
        ]});
        let empty = json!({"executions":[]});
        // The thread's read offers its reply.
        assert!(merge_read(READER, "!newest:x", "$newest_root", &reply(true)));
        assert!(for_event("!newest:x", "$newest_reply").is_some());
        // A newer read of the room lists it and no longer offers it: the
        // thread's older read does not keep the offer.
        assert!(merge_read(READER, "!newest:x", "", &reply(false)));
        assert!(for_event("!newest:x", "$newest_reply").is_none());
        assert_eq!(newest_rows("!newest:x", "$newest_reply").unwrap()[0]["canSendAgain"], false);
        // The thread's next read offers it again, and decides.
        assert!(merge_read(READER, "!newest:x", "$newest_root", &reply(true)));
        assert!(for_event("!newest:x", "$newest_reply").is_some());
        // A read that does not list it says nothing of it: one of the room
        // with 16 newer rows above it, or one of another thread.
        assert!(!merge_read(READER, "!newest:x", "", &empty));
        assert!(!merge_read(READER, "!newest:x", "$other_root", &empty));
        assert!(for_event("!newest:x", "$newest_reply").is_some());
        // A read that says the same of it changes nothing on screen; the
        // other way round, a newer read of the thread withdraws what the
        // room's read offered.
        assert!(!merge_read(READER, "!newest:x", "", &reply(true)));
        assert!(merge_read(READER, "!newest:x", "$newest_root", &reply(false)));
        assert!(for_event("!newest:x", "$newest_reply").is_none());
    }

    #[test]
    fn an_offer_that_cannot_be_addressed_is_made_once() {
        let _turn = test_turn();
        crate::sliding_sync::test_read_copies("!refused:x", None);
        // The server's row names an Agent that is no Matrix ID this client
        // can address.
        assert!(merge_read(READER, "!refused:x", "", &offered("!refused:x", "$refused", "@not an id")));
        let offer = for_event("!refused:x", "$refused").unwrap();
        assert!(!send("!refused:x", &offer));
        assert!(sent_again("!refused:x", "$refused", "@not an id"));
        assert!(sent_again("!refused:x", "$refused", "@first:x"));
        assert!(for_event("!refused:x", "$refused").is_none());
        // A later read that offers it again does not bring it back.
        merge_read(READER, "!refused:x", "", &offered("!refused:x", "$refused", "@first:x"));
        assert!(for_event("!refused:x", "$refused").is_none());
    }

    #[test]
    fn a_message_sent_again_from_one_place_is_not_sent_from_the_other() {
        let _turn = test_turn();
        crate::sliding_sync::test_read_copies("!twice:x", None);
        use matrix_sdk::ruma::{OwnedEventId, OwnedRoomId};
        assert!(merge_read(READER, "!twice:x", "", &offered("!twice:x", "$twice", "@first:x")));
        let offer = for_event("!twice:x", "$twice").unwrap();
        // The notice sent it: the card no longer offers it, and a press that
        // raced the notice sends nothing.
        crate::sliding_sync::note_sent_again(&OwnedRoomId::try_from("!twice:x").unwrap(), &OwnedEventId::try_from("$twice").unwrap(),
            &[OwnedUserId::try_from("@first:x").unwrap()]);
        assert!(for_event("!twice:x", "$twice").is_none());
        assert!(send("!twice:x", &offer));
    }

    #[test]
    fn a_message_sent_again_to_some_agents_is_offered_for_the_others() {
        let _turn = test_turn();
        crate::sliding_sync::test_read_copies("!per-agent:x", None);
        let read = |agents: &[&str]| json!({"executions": agents.iter().map(|agent| json!({"roomId":"!per-agent:x",
            "threadRoot":"$per_agent","eventId":"$per_agent","agentMxid":agent,"canSendAgain":true})).collect::<Vec<_>>()});
        // The first Agent did not process the message; the second still
        // waits on its allowance. The message is sent again to the first.
        assert!(merge_read(READER, "!per-agent:x", "", &read(&["@first:x"])));
        let offer = for_event("!per-agent:x", "$per_agent").unwrap();
        assert_eq!(offer.agents, ["@first:x"]);
        assert!(send("!per-agent:x", &offer));
        assert!(for_event("!per-agent:x", "$per_agent").is_none());
        // The second one's wait ends later: the server offers the message for
        // both, as it does not know of the copy. It is offered for the second
        // one only, and a press sends it to the second one only.
        assert!(merge_read(READER, "!per-agent:x", "", &read(&["@first:x", "@second:x"])));
        let offer = for_event("!per-agent:x", "$per_agent").unwrap();
        assert_eq!(offer.agents, ["@second:x"]);
        assert_eq!(unsent("!per-agent:x", Resend { agents: vec!["@first:x".into(), "@second:x".into()], ..offer.clone() }), Some(offer.clone()));
        assert!(send("!per-agent:x", &offer));
        assert!(sent_again("!per-agent:x", "$per_agent", "@second:x"));
        assert!(for_event("!per-agent:x", "$per_agent").is_none());
        assert!(!sent_again("!per-agent:x", "$per_agent", "@third:x"));
    }

    /// The card on a message offers it for the Agents the message is for,
    /// when the server cannot say which those are.
    #[test]
    fn a_message_whose_addressing_is_unknown_is_offered_for_the_agents_it_mentions() {
        let _turn = test_turn();
        let room = "!card-addressing:x";
        crate::sliding_sync::test_read_copies(room, None);
        let read = |event: &str| json!({"executions": ["@first:x", "@second:x"].iter().map(|agent| json!({"roomId":room,
            "threadRoot":event,"eventId":event,"agentMxid":agent,"state":"addressing_unknown","canSendAgain":false,
            "addressing":"mention","canSendAgainIfMentioned":true,
            "ifMentioned":{"state":"expired","reason":"event_expired","endReason":"event_expired"}})).collect::<Vec<_>>()});
        assert!(merge_read(READER, room, "", &read("$for_second")));
        assert!(awaits_addressing(room, "$for_second"));
        // No timeline here has read the message: nothing is offered.
        assert!(for_event(room, "$for_second").is_none());
        // Read, mentioning the second Agent only: offered for it alone.
        crate::hagency::addressing::test_read(room, "$for_second", "@reader:x", &["@second:x"]);
        assert_eq!(for_event(room, "$for_second").unwrap().agents, ["@second:x"]);
        // "Bob, lunch?" mentions no Agent: offered for none.
        assert!(merge_read(READER, room, "", &read("$for_bob")));
        crate::hagency::addressing::test_read(room, "$for_bob", "@reader:x", &["@bob:x"]);
        assert!(for_event(room, "$for_bob").is_none());
        // Rows whose addressing the server knows await nothing.
        assert!(merge_read(READER, room, "", &offered(room, "$known", "@first:x")));
        assert!(!awaits_addressing(room, "$known"));
        assert!(for_event(room, "$known").is_some());
    }

    #[test]
    fn an_offer_waits_until_the_timeline_its_copy_would_stand_in_has_read_its_copies() {
        let _turn = test_turn();
        let read = json!({"executions":[
            {"roomId":"!gated:x","threadRoot":"$gated_main","eventId":"$gated_main","agentMxid":"@first:x","canSendAgain":true},
            {"roomId":"!gated:x","threadRoot":"$gated_root","eventId":"$gated_reply","agentMxid":"@first:x","canSendAgain":true},
        ]});
        assert!(merge_read(READER, "!gated:x", "", &read));
        // No timeline of the room has read its copies yet: after a restart,
        // or before the room is opened, nothing is offered.
        assert!(for_event("!gated:x", "$gated_main").is_none());
        assert!(for_event("!gated:x", "$gated_reply").is_none());
        // Its thread has: the reply is offered, and the message of the room's
        // own timeline is not, whose copy stands in a timeline not read.
        crate::sliding_sync::test_read_copies("!gated:x", Some("$gated_root"));
        assert!(for_event("!gated:x", "$gated_reply").is_some());
        assert!(for_event("!gated:x", "$gated_main").is_none());
        crate::sliding_sync::test_read_copies("!gated:x", None);
        assert!(for_event("!gated:x", "$gated_main").is_some());
    }
}
