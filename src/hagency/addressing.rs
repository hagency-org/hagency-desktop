//! Whom a message is for, when the server cannot say. The server keeps a
//! record of an encrypted message for each Agent of its room that could take
//! it, and cannot read whether it is for that Agent. Its status lists such a
//! record as a row whose addressing it does not know (`state:
//! "addressing_unknown"`), with the row it would be if the message were for
//! the Agent (`ifMentioned`) and its offer then (`canSendAgainIfMentioned`).
//! This client holds the message decrypted, and decides: for the Agent, the
//! row is that one; for another, or a message this client has not read,
//! nothing is said of that Agent and nothing is offered. The notice at the
//! end of the timeline and the card on the message both read rows through
//! `shown`.

use makepad_widgets::Cx;
use matrix_sdk::ruma::{OwnedUserId, UserId};
use matrix_sdk_ui::timeline::EventTimelineItem;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// The state of a row whose addressing the server does not know.
pub const ADDRESSING_UNKNOWN: &str = "addressing_unknown";

/// A message as a timeline of this client reads it: who sent it, and the
/// users its `m.mentions.user_ids` names in the event as it was sent (an
/// edit does not change whom the message was for).
#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub sender: OwnedUserId,
    pub mentions: Vec<OwnedUserId>,
}

/// The joined and invited members of a room that has no more than three.
#[derive(Clone, Debug, PartialEq)]
pub struct Members {
    pub joined: Vec<OwnedUserId>,
    pub invited: Vec<OwnedUserId>,
}

/// The rows of one message as this client shows and offers them. A row whose
/// addressing the server does not know stands for the row it would be if the
/// message were for its Agent (`ifMentioned`: its state, reason, end and why
/// it is not offered), offered as `canSendAgainIfMentioned` says, when the
/// message is for the Agent:
/// - `addressing: "mention"`: the message mentions the Agent;
/// - `addressing: "mention_or_direct"` (the sender manages the Agent in its
///   pool's room): it mentions the Agent, or the room is a conversation of
///   the sender with the Agent alone (`direct`), read from `members` only
///   when the message does not mention the Agent.
///
/// Otherwise the row is left out: nothing is said of that Agent and nothing
/// is offered. So it is when this client has not read the message
/// (`message` is None: not loaded, not decrypted, removed), for an
/// `addressing` this client does not know, and for a row whose `ifMentioned`
/// has no state. Every other row is kept as it is.
pub fn addressed(rows: &[&Value], message: Option<&Message>, members: impl Fn() -> Option<Members>) -> Vec<Value> {
    rows.iter().filter_map(|row| {
        if row["state"] != ADDRESSING_UNKNOWN {
            return Some((*row).clone());
        }
        let message = message?;
        let agent = crate::hagency::resend_offers::row_agent(row).and_then(|id| <&UserId>::try_from(id).ok())?;
        let mentioned = message.mentions.iter().any(|user| user == agent);
        let for_agent = match row["addressing"].as_str()? {
            "mention" => mentioned,
            "mention_or_direct" => mentioned || members().is_some_and(|members| direct(&members, &message.sender, agent)),
            _ => false,
        };
        if for_agent { as_addressed(row) } else { None }
    }).collect()
}

/// `row`, whose addressing the server does not know, as the row it would be
/// if its message were for its Agent.
fn as_addressed(row: &Value) -> Option<Value> {
    let then = row["ifMentioned"].as_object().filter(|then| then.get("state").is_some_and(Value::is_string))?.clone();
    let offered = row["canSendAgainIfMentioned"] == true;
    let mut row = row.clone();
    let fields = row.as_object_mut()?;
    for key in ["state", "reason", "endReason", "notOfferedBecause", "addressing", "ifMentioned", "canSendAgainIfMentioned"] {
        fields.remove(key);
    }
    for key in ["state", "reason", "endReason", "notOfferedBecause"] {
        if let Some(value) = then.get(key) {
            fields.insert(key.to_owned(), value.clone());
        }
    }
    fields.insert("canSendAgain".to_owned(), Value::Bool(offered));
    Some(row)
}

/// Whether a room with `members` is a conversation of `sender` with `agent`
/// alone: the sender has joined, and every joined and invited member is the
/// sender, the Agent or the Hagency service of the Agent's server
/// (`@_hagency_service`, as `mobile_chat_info::is_hagency_service` tells it).
/// It is the rule by which the Agent's computer takes a message from its
/// manager without a mention (the server's `one_to_one`).
pub fn direct(members: &Members, sender: &UserId, agent: &UserId) -> bool {
    members.joined.iter().any(|member| member == sender)
        && members.joined.iter().chain(&members.invited).all(|member| {
            member == sender || member == agent || crate::home::mobile_chat_info::is_hagency_service(member, agent)
        })
}

/// What a timeline of this client reads of `event`: a message decrypted (or
/// sent in the clear) and back from the server. None for any other item: not
/// decrypted, not a message, removed, or not yet sent.
pub fn read(event: &EventTimelineItem) -> Option<Message> {
    event.content().as_message()?;
    Some(Message { sender: event.sender().to_owned(), mentions: mentions_in(event.original_json()?)? })
}

/// The users that an event's `m.mentions.user_ids` names; none when it has
/// no `m.mentions`. None when its content cannot be read.
fn mentions_in(json: &matrix_sdk::ruma::serde::Raw<matrix_sdk::ruma::events::AnySyncTimelineEvent>) -> Option<Vec<OwnedUserId>> {
    #[derive(serde::Deserialize)]
    struct Content {
        #[serde(rename = "m.mentions", default)]
        mentions: Mentioned,
    }
    #[derive(serde::Deserialize, Default)]
    struct Mentioned {
        #[serde(default)]
        user_ids: Vec<Value>,
    }
    let content = json.get_field::<Content>("content").ok().flatten()?;
    Some(content.mentions.user_ids.iter()
        .filter_map(|id| id.as_str().and_then(|id| OwnedUserId::try_from(id).ok()))
        .collect())
}

/// How long what this client read of a room's members is used before it is
/// read again.
const MEMBERS_KEPT: Duration = Duration::from_secs(30);
/// How many rooms' members are kept.
const ROOMS_KEPT: usize = 64;

struct RoomMembers {
    /// The account session it was read in (`account_session::epoch`).
    epoch: u64,
    at: Instant,
    /// None: more than three, or not read.
    members: Option<Members>,
    asking: bool,
}

#[derive(Default)]
struct Read {
    /// What each timeline of this client that runs, by the id its reader of
    /// copies has, read of the messages it holds: its room, and each message
    /// by its event.
    timelines: HashMap<u64, (String, HashMap<String, Message>)>,
    rooms: HashMap<String, RoomMembers>,
}

static READ: LazyLock<Mutex<Read>> = LazyLock::new(Default::default);

fn lock() -> std::sync::MutexGuard<'static, Read> {
    READ.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Keeps what timeline `timeline` of `room` reads of `messages`, each an
/// event it holds and what it reads of it (`read`). `whole`: these are all
/// the events it holds, and what it read of any other is dropped. Returns the
/// events whose reading changed.
pub fn note(timeline: u64, room: &str, messages: impl IntoIterator<Item = (String, Option<Message>)>, whole: bool) -> Vec<String> {
    let mut read = lock();
    let (_, kept) = read.timelines.entry(timeline).or_insert_with(|| (room.to_owned(), HashMap::new()));
    let mut changed = Vec::new();
    let mut seen = Vec::new();
    for (event, message) in messages {
        let differs = kept.get(&event) != message.as_ref();
        match message {
            Some(message) => { kept.insert(event.clone(), message); }
            None => { kept.remove(&event); }
        }
        if differs { changed.push(event.clone()); }
        if whole { seen.push(event); }
    }
    if whole {
        kept.retain(|event, _| {
            let held = seen.contains(event);
            if !held { changed.push(event.clone()); }
            held
        });
    }
    changed
}

/// Timeline `timeline` no longer runs: what it read goes.
pub fn forget(timeline: u64) {
    lock().timelines.remove(&timeline);
}

/// What a timeline of this client that runs reads of `event` of `room`.
pub fn message(room: &str, event: &str) -> Option<Message> {
    lock().timelines.values()
        .filter(|(r, _)| r == room)
        .find_map(|(_, messages)| messages.get(event).cloned())
}

/// The joined and invited members of `room` as this client last read them,
/// when they are no more than three. A reading older than `MEMBERS_KEPT`, or
/// none, is asked for again; the cards and the notice are drawn again when
/// its answer changes what they show.
pub fn members(room: &str) -> Option<Members> {
    let epoch = crate::account_session::epoch();
    let mut read = lock();
    // What another account session read is not this one's.
    if read.rooms.get(room).is_some_and(|kept| kept.epoch != epoch) {
        read.rooms.remove(room);
    }
    let due = read.rooms.get(room).is_none_or(|kept| !kept.asking && kept.at.elapsed() >= MEMBERS_KEPT);
    let members = read.rooms.get(room).and_then(|kept| kept.members.clone());
    if due {
        if !read.rooms.contains_key(room) && read.rooms.len() >= ROOMS_KEPT {
            let oldest = read.rooms.iter().min_by_key(|(_, kept)| kept.at).map(|(room, _)| room.clone());
            if let Some(oldest) = oldest {
                read.rooms.remove(&oldest);
            }
        }
        read.rooms.entry(room.to_owned())
            .or_insert_with(|| RoomMembers { epoch, at: Instant::now(), members: None, asking: false })
            .asking = true;
        drop(read);
        ask_members(room.to_owned(), epoch);
    }
    members
}

fn ask_members(room: String, epoch: u64) {
    crate::sliding_sync::spawn_async_task(async move {
        let answer = read_members(&room).await;
        let mut read = lock();
        let Some(kept) = read.rooms.get_mut(&room).filter(|kept| kept.epoch == epoch) else { return };
        kept.asking = false;
        kept.at = Instant::now();
        // A room that could not be read keeps what was read of it before,
        // and is asked again later.
        let Some(members) = answer else { return };
        if kept.members != members {
            kept.members = members;
            drop(read);
            Cx::post_action(crate::hagency::resend_offers::ResendOffersChanged);
        }
    });
}

/// The joined and invited members of `room`: Some(None) when they are more
/// than three, None when they cannot be read.
async fn read_members(room: &str) -> Option<Option<Members>> {
    use matrix_sdk::ruma::{events::room::member::MembershipState, RoomId};
    let room_id = <&RoomId>::try_from(room).ok()?;
    let room = crate::sliding_sync::get_client()?.get_room(room_id)?;
    if room.active_members_count() > 3 {
        return Some(None);
    }
    let members = room.members(matrix_sdk::RoomMemberships::ACTIVE).await.ok()?;
    if members.len() > 3 {
        return Some(None);
    }
    let (joined, invited): (Vec<_>, Vec<_>) = members.iter().partition(|member| *member.membership() == MembershipState::Join);
    Some(Some(Members {
        joined: joined.into_iter().map(|member| member.user_id().to_owned()).collect(),
        invited: invited.into_iter().map(|member| member.user_id().to_owned()).collect(),
    }))
}

/// The rows of one message of `room`, as the status lists them, as this
/// client shows and offers them (`addressed`): from what its timelines read
/// of the message and of the room's members.
pub fn shown(room: &str, rows: &[&Value]) -> Vec<Value> {
    if !rows.iter().any(|row| row["state"] == ADDRESSING_UNKNOWN) {
        return rows.iter().map(|row| (*row).clone()).collect();
    }
    let read = rows.first().and_then(|row| row["eventId"].as_str()).and_then(|event| message(room, event));
    addressed(rows, read.as_ref(), || members(room))
}

/// As if a timeline of `room` ran and had read `event`, sent by `sender` and
/// mentioning `mentions`, for the rest of the process. Each test keeps to
/// rooms of its own.
#[cfg(test)]
pub(crate) fn test_read(room: &str, event: &str, sender: &str, mentions: &[&str]) {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX / 2);
    let timeline = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let message = Message {
        sender: OwnedUserId::try_from(sender).unwrap(),
        mentions: mentions.iter().map(|user| OwnedUserId::try_from(*user).unwrap()).collect(),
    };
    note(timeline, room, [(event.to_owned(), Some(message))], false);
}

/// Rows whose addressing the server does not know, exactly as the server
/// writes them in `executions[]` of the status.
#[cfg(test)]
pub(crate) mod server_rows {
    use serde_json::{json, Value};

    /// A message within its 24 hours that its Agent has not taken, the
    /// owner's service current.
    pub const WAITING: &str = r#"{"agentId":"agt_x","agentMxid":"@agent:example.org","roomId":"!room:example.org","eventId":"$ev","threadRoot":"$ev","receivedAtMs":1764400000000,"addressing":"mention","state":"addressing_unknown","canSendAgain":false,"canSendAgainIfMentioned":false,"ifMentioned":{"state":"pending","reason":null}}"#;
    /// A message whose 24 hours are over, as its sender reads it: the Agent
    /// available, its allowance not spent.
    pub const ENDED: &str = r#"{"agentId":"agt_x","agentMxid":"@agent:example.org","roomId":"!room:example.org","eventId":"$ev","threadRoot":"$ev","receivedAtMs":1764400000000,"addressing":"mention","state":"addressing_unknown","canSendAgain":false,"canSendAgainIfMentioned":true,"ifMentioned":{"state":"expired","reason":"event_expired","endReason":"event_expired"}}"#;
    /// The same ended message whose Agent's allowance is spent, for its
    /// sender (`allowance_spent`, or `allowance_spent_no_period`).
    pub fn allowance_spent(why: &str) -> Value {
        then(ENDED, json!({"state":"expired","reason":"event_expired","endReason":"event_expired","notOfferedBecause":why}), false)
    }
    /// The same ended message whose Agent was fenced, for its sender.
    pub fn fenced() -> Value {
        then(ENDED, json!({"state":"blocked","reason":"assignment_authority_changed","endReason":"assignment_authority_changed","notOfferedBecause":"agent_retired"}), false)
    }
    /// The same waiting message, its owner's service unable to read it
    /// (`owner_daemon_update_required`, or `owner_daemon_unavailable`).
    pub fn daemon(reason: &str) -> Value {
        then(WAITING, json!({"state":"blocked","reason":reason}), false)
    }
    /// `shape` with the row it would be if its message were for its Agent
    /// (`ifMentioned`) and the offer then.
    pub fn then(shape: &str, then: Value, offered: bool) -> Value {
        let mut row: Value = serde_json::from_str(shape).unwrap();
        row["ifMentioned"] = then;
        row["canSendAgainIfMentioned"] = json!(offered);
        row
    }
    /// `row` for the message `event` of `room` to `agent` (None: an Agent
    /// the server does not name).
    pub fn of(mut row: Value, room: &str, event: &str, agent: Option<&str>) -> Value {
        row["roomId"] = json!(room);
        row["eventId"] = json!(event);
        row["threadRoot"] = json!(event);
        row["agentMxid"] = json!(agent);
        row
    }
    /// `shape` as it is.
    pub fn parsed(shape: &str) -> Value {
        serde_json::from_str(shape).unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::server_rows::{self, ENDED, WAITING};
    use serde_json::json;

    /// A row whose addressing the server does not know, as the server writes
    /// it for an ended message, for `agent`, that would read as `then` if the
    /// message were for it.
    fn unknown(agent: &str, addressing: &str, then: Value, offered: bool) -> Value {
        let mut row = server_rows::of(server_rows::then(ENDED, then, offered), "!room:example.org", "$ev", Some(agent));
        row["addressing"] = json!(addressing);
        row
    }

    fn sent_by(sender: &str, mentions: &[&str]) -> Message {
        Message {
            sender: OwnedUserId::try_from(sender).unwrap(),
            mentions: mentions.iter().map(|user| OwnedUserId::try_from(*user).unwrap()).collect(),
        }
    }

    fn room_of(joined: &[&str], invited: &[&str]) -> Option<Members> {
        let users = |users: &[&str]| users.iter().map(|user| OwnedUserId::try_from(*user).unwrap()).collect();
        Some(Members { joined: users(joined), invited: users(invited) })
    }

    fn unread() -> Option<Members> {
        panic!("the room's members are read only for a message that may be direct")
    }

    #[test]
    fn a_row_whose_addressing_is_unknown_is_shown_only_for_an_agent_its_message_mentions() {
        let ended = server_rows::parsed(ENDED);
        let rows = [&ended];
        let for_agent = sent_by("@alice:example.org", &["@agent:example.org"]);
        // Mentioned: the row it would be, with the offer it would have, and
        // everything else the server wrote.
        let shown = addressed(&rows, Some(&for_agent), unread);
        assert_eq!(shown, vec![json!({"agentId":"agt_x","agentMxid":"@agent:example.org","roomId":"!room:example.org",
            "eventId":"$ev","threadRoot":"$ev","receivedAtMs":1764400000000u64,"state":"expired","reason":"event_expired",
            "endReason":"event_expired","canSendAgain":true})]);
        // Not mentioned ("Bob, lunch?"), or another user mentioned: nothing.
        assert!(addressed(&rows, Some(&sent_by("@alice:example.org", &[])), unread).is_empty());
        assert!(addressed(&rows, Some(&sent_by("@alice:example.org", &["@bob:example.org"])), unread).is_empty());
        // Not loaded, or not decrypted: nothing.
        assert!(addressed(&rows, None, unread).is_empty());
        // A waiting message reads as waiting, and is not offered.
        let shown = addressed(&[&server_rows::parsed(WAITING)], Some(&for_agent), unread);
        assert_eq!((&shown[0]["state"], &shown[0]["reason"], &shown[0]["canSendAgain"]), (&json!("pending"), &Value::Null, &json!(false)));
        assert!(shown[0].get("endReason").is_none() && shown[0].get("notOfferedBecause").is_none());
        // An owner's service that cannot read it: the reason it would have.
        for reason in ["owner_daemon_update_required", "owner_daemon_unavailable"] {
            let shown = addressed(&[&server_rows::daemon(reason)], Some(&for_agent), unread);
            assert_eq!((&shown[0]["state"], &shown[0]["reason"]), (&json!("blocked"), &json!(reason)));
        }
        // Not offered when the server would not offer it, and why.
        for why in ["allowance_spent", "allowance_spent_no_period"] {
            let shown = addressed(&[&server_rows::allowance_spent(why)], Some(&for_agent), unread);
            assert_eq!((&shown[0]["state"], &shown[0]["notOfferedBecause"], &shown[0]["canSendAgain"]), (&json!("expired"), &json!(why), &json!(false)));
        }
        let shown = addressed(&[&server_rows::fenced()], Some(&for_agent), unread);
        assert_eq!((&shown[0]["state"], &shown[0]["reason"], &shown[0]["endReason"], &shown[0]["notOfferedBecause"], &shown[0]["canSendAgain"]),
            (&json!("blocked"), &json!("assignment_authority_changed"), &json!("assignment_authority_changed"), &json!("agent_retired"), &json!(false)));
        // The owner reads the ended row without why, and not offered.
        let owners = server_rows::then(ENDED, json!({"state":"expired","reason":"event_expired","endReason":"event_expired"}), false);
        let shown = addressed(&[&owners], Some(&for_agent), unread);
        assert_eq!((&shown[0]["state"], &shown[0]["canSendAgain"]), (&json!("expired"), &json!(false)));
        assert!(shown[0].get("notOfferedBecause").is_none());
        // An Agent the server does not name: no mention can be checked, so
        // nothing, also for its sender's `agent_unnamed`.
        let unnamed = server_rows::of(server_rows::then(ENDED, json!({"state":"expired","reason":"event_expired",
            "endReason":"event_expired","notOfferedBecause":"agent_unnamed"}), false), "!room:example.org", "$ev", None);
        assert!(addressed(&[&unnamed], Some(&for_agent), unread).is_empty());
    }

    #[test]
    fn each_agent_of_a_message_is_decided_on_its_own_and_other_rows_are_kept() {
        let then = json!({"state":"expired","reason":"event_expired"});
        let (first, second) = (unknown("@first:x", "mention", then.clone(), true), unknown("@second:x", "mention", then, true));
        let known = json!({"roomId":"!room:example.org","eventId":"$ev","agentMxid":"@third:x","state":"replied","canSendAgain":false});
        let shown = addressed(&[&first, &second, &known], Some(&sent_by("@alice:x", &["@second:x"])), unread);
        assert_eq!(shown.iter().map(|row| row["agentMxid"].as_str().unwrap()).collect::<Vec<_>>(), ["@second:x", "@third:x"]);
        // A row the server knows the addressing of is kept as it is, read or not.
        assert_eq!(addressed(&[&known], None, unread), vec![known.clone()]);
    }

    #[test]
    fn an_addressing_this_client_does_not_know_is_never_shown_nor_offered() {
        let then = json!({"state":"expired","reason":"event_expired"});
        let read = sent_by("@alice:x", &["@x:x"]);
        for addressing in [json!("reply"), json!(null), json!(7)] {
            let mut row = unknown("@x:x", "mention", then.clone(), true);
            row["addressing"] = addressing.clone();
            assert!(addressed(&[&row], Some(&read), unread).is_empty(), "{addressing}");
        }
        // Nor is a row without the row it would be.
        for then in [json!(null), json!({}), json!({"state":7})] {
            let row = unknown("@x:x", "mention", then.clone(), true);
            assert!(addressed(&[&row], Some(&read), unread).is_empty(), "{then}");
        }
        // Nor one whose Agent is no Matrix ID.
        let row = unknown("not an id", "mention", json!({"state":"expired"}), true);
        assert!(addressed(&[&row], Some(&sent_by("@alice:x", &[])), unread).is_empty());
    }

    #[test]
    fn a_message_of_the_manager_is_for_the_agent_in_a_room_of_the_two_and_the_service() {
        let then = json!({"state":"expired","reason":"event_expired"});
        let row = unknown("@_hagency_agt_x:s", "mention_or_direct", then, true);
        let from_manager = sent_by("@manager:s", &[]);
        let shown = |members: Option<Members>| addressed(&[&row], Some(&from_manager), || members.clone()).len() == 1;
        // The manager, the Agent and the Hagency service: direct.
        assert!(shown(room_of(&["@manager:s", "@_hagency_agt_x:s", "@_hagency_service:s"], &[])));
        assert!(shown(room_of(&["@manager:s"], &["@_hagency_agt_x:s"])));
        // Someone else joined, or invited: not direct.
        assert!(!shown(room_of(&["@manager:s", "@_hagency_agt_x:s", "@bob:s"], &[])));
        assert!(!shown(room_of(&["@manager:s", "@_hagency_agt_x:s"], &["@bob:s"])));
        // Another Agent, or a service of another server, is someone else.
        assert!(!shown(room_of(&["@manager:s", "@_hagency_agt_x:s", "@_hagency_agt_y:s"], &[])));
        assert!(!shown(room_of(&["@manager:s", "@_hagency_agt_x:s", "@_hagency_service:elsewhere"], &[])));
        // The sender has not joined, or the members are more than three or
        // not read: not direct.
        assert!(!shown(room_of(&["@_hagency_agt_x:s"], &["@manager:s"])));
        assert!(!shown(None));
        // A mention is enough, and the members are then not read.
        assert_eq!(addressed(&[&row], Some(&sent_by("@manager:s", &["@_hagency_agt_x:s"])), unread).len(), 1);
        // A message that mentions only the Agent of a `mention` row is not
        // read as direct.
        let mention_only = unknown("@_hagency_agt_x:s", "mention", json!({"state":"expired"}), true);
        assert!(addressed(&[&mention_only], Some(&from_manager), unread).is_empty());
    }

    #[test]
    fn a_message_is_read_from_the_mentions_of_its_event_as_it_was_sent() {
        use matrix_sdk::ruma::{events::AnySyncTimelineEvent, serde::Raw};
        let event = |content: Value| -> Raw<AnySyncTimelineEvent> {
            Raw::from_json_string(json!({"type":"m.room.message","event_id":"$e","sender":"@alice:x",
                "origin_server_ts":1,"content":content}).to_string()).unwrap()
        };
        let ids = |users: &[&str]| users.iter().map(|user| OwnedUserId::try_from(*user).unwrap()).collect::<Vec<_>>();
        assert_eq!(mentions_in(&event(json!({"msgtype":"m.text","body":"@x hi","m.mentions":{"user_ids":["@x:x","@y:x"]}}))), Some(ids(&["@x:x", "@y:x"])));
        // No mentions: none, also for a body that names the Agent.
        assert_eq!(mentions_in(&event(json!({"msgtype":"m.text","body":"@x:x hi"}))), Some(ids(&[])));
        assert_eq!(mentions_in(&event(json!({"msgtype":"m.text","body":"hi","m.mentions":{}}))), Some(ids(&[])));
        // What is not a Matrix ID is not a mention.
        assert_eq!(mentions_in(&event(json!({"msgtype":"m.text","body":"hi","m.mentions":{"user_ids":["@x:x","x",7]}}))), Some(ids(&["@x:x"])));
        // Mentions that cannot be read are not read as none.
        assert_eq!(mentions_in(&event(json!({"msgtype":"m.text","body":"hi","m.mentions":"@x:x"}))), None);
    }

    #[test]
    fn what_a_timeline_read_is_kept_while_it_runs() {
        let read = |sender: &str| Some(sent_by(sender, &[]));
        let room = "!kept-by-timeline:x";
        // Ids no reader of copies takes.
        const TIMELINE: u64 = u64::MAX / 4;
        assert_eq!(note(TIMELINE, room, [("$a".to_owned(), read("@a:x")), ("$b".to_owned(), None)], true), ["$a"]);
        assert_eq!(message(room, "$a"), read("@a:x"));
        // Read again the same: nothing changed. Decrypted later: changed.
        assert!(note(TIMELINE, room, [("$a".to_owned(), read("@a:x"))], false).is_empty());
        assert_eq!(note(TIMELINE, room, [("$b".to_owned(), read("@b:x"))], false), ["$b"]);
        // Another timeline of the room (a thread's) reads its own.
        note(TIMELINE + 1, room, [("$c".to_owned(), read("@c:x"))], true);
        assert_eq!(message(room, "$c"), read("@c:x"));
        assert!(message("!another-room:x", "$c").is_none());
        // The whole timeline read again without `$a`: it goes.
        assert_eq!(note(TIMELINE, room, [("$b".to_owned(), read("@b:x"))], true), ["$a"]);
        assert!(message(room, "$a").is_none());
        // A timeline that stops takes what it read along.
        forget(TIMELINE);
        assert!(message(room, "$b").is_none());
        assert_eq!(message(room, "$c"), read("@c:x"));
        forget(TIMELINE + 1);
    }

    #[test]
    fn rows_are_shown_from_what_the_timelines_read() {
        let room = "!shown-from-reads:x";
        let row = server_rows::of(server_rows::parsed(ENDED), room, "$shown", Some("@x:x"));
        assert!(shown(room, &[&row]).is_empty());
        test_read(room, "$shown", "@alice:x", &["@x:x"]);
        assert_eq!(shown(room, &[&row])[0]["state"], "expired");
        // A room whose rows the server knows the addressing of is read as it is.
        let known = json!({"roomId":room,"eventId":"$other","agentMxid":"@x:x","state":"expired","canSendAgain":true});
        assert_eq!(shown(room, &[&known]), vec![known.clone()]);
    }
}
