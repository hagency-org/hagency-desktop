//! Whom a message is for, when the server cannot say. The server keeps a
//! record of an encrypted message for each Agent of its room that could take
//! it, and cannot read whether it is for that Agent. Its status lists such a
//! record as a row whose addressing it does not know (`state:
//! "addressing_unknown"`), with the row it would be if the message were for
//! the Agent (`ifMentioned`) and its offer then (`canSendAgainIfMentioned`).
//! This client holds the message decrypted, and decides by the rule of the
//! Agent's computer (`hagency::encrypted_requests`): for the Agent, the
//! row is that one; for another, or a message this client has not read,
//! nothing is said of that Agent and nothing is offered. The notice at the
//! end of the timeline and the card on the message both read rows through
//! `shown`.

use makepad_widgets::Cx;
use matrix_sdk::deserialized_responses::EncryptionInfo;
use matrix_sdk::ruma::{events::AnySyncTimelineEvent, serde::Raw, OwnedUserId, UserId};
use matrix_sdk_ui::timeline::EventTimelineItem;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// The state of a row whose addressing the server does not know.
pub const ADDRESSING_UNKNOWN: &str = "addressing_unknown";

/// A message as a timeline of this client reads it: who sent it, the users
/// its `m.mentions.user_ids` names in the event as it was sent (an edit does
/// not change whom the message was for), when the sender's server took it
/// (`origin_server_ts`, in milliseconds), the thread it was sent in (its
/// root's event ID; the server lists a reply in its thread's scope), and
/// whether the user of this client sent it.
#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub sender: OwnedUserId,
    pub mentions: BTreeSet<String>,
    pub at: u64,
    pub thread_root: Option<String>,
    pub own: bool,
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
/// message is for the Agent, by the rule of the Agent's computer
/// (`hagency::encrypted_requests::is_for`):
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
        let may_be_direct = match row["addressing"].as_str()? {
            "mention" => false,
            "mention_or_direct" => true,
            _ => return None,
        };
        let for_agent = ::hagency::encrypted_requests::is_for(&message.mentions, agent.as_str(), || {
            may_be_direct && members().is_some_and(|members| direct(&members, &message.sender, agent))
        });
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

/// What a timeline of this client reads of `event`: a request to an Agent,
/// back from the server and decrypted. None for any other item: not
/// decrypted, sent in the clear (the server reads those itself), removed,
/// not yet sent, or no request.
pub fn read(event: &EventTimelineItem) -> Option<Message> {
    let message = read_parts(event.original_json()?, event.encryption_info(), event.sender())?;
    Some(Message { own: event.is_own(), ..message })
}

/// Lightweight single-pass wire representation of an `m.room.message` event
/// for `read_parts`. Borrows string slices where unescaped, validates `body`
/// without allocating a `String`, skips `formatted_body` and unknown fields,
/// and extracts `origin_server_ts` in the same pass.
#[derive(serde::Deserialize)]
struct WireEvent<'a> {
    #[serde(rename = "type", borrow)]
    event_type: std::borrow::Cow<'a, str>,
    #[serde(borrow)]
    event_id: std::borrow::Cow<'a, str>,
    #[serde(borrow)]
    sender: std::borrow::Cow<'a, str>,
    origin_server_ts: matrix_sdk::ruma::MilliSecondsSinceUnixEpoch,
    #[serde(default)]
    unsigned: Option<WireUnsigned>,
    #[serde(borrow)]
    content: WireContent<'a>,
}

#[derive(serde::Deserialize)]
struct WireUnsigned {
    #[serde(default)]
    redacted_because: Option<serde::de::IgnoredAny>,
}

#[derive(serde::Deserialize)]
struct WireContent<'a> {
    #[serde(borrow)]
    msgtype: std::borrow::Cow<'a, str>,
    body: ValidBody,
    #[serde(rename = "m.mentions", default)]
    mentions: Option<matrix_sdk::ruma::events::Mentions>,
    #[serde(rename = "m.relates_to", default, borrow)]
    relates_to: Option<WireRelatesTo<'a>>,
}

#[derive(serde::Deserialize)]
struct WireRelatesTo<'a> {
    #[serde(default, borrow)]
    rel_type: Option<std::borrow::Cow<'a, str>>,
    #[serde(default, borrow)]
    event_id: Option<std::borrow::Cow<'a, str>>,
}

/// Validates that a JSON string is non-blank and within `MAX_BODY_BYTES`
/// without retaining an owned `String` copy of the message body.
struct ValidBody(bool);

impl<'de> serde::Deserialize<'de> for ValidBody {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl serde::de::Visitor<'_> for Visitor {
            type Value = ValidBody;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a message body string")
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(ValidBody(
                    !v.trim().is_empty() && v.len() <= ::hagency::encrypted_requests::MAX_BODY_BYTES,
                ))
            }
        }
        deserializer.deserialize_str(Visitor)
    }
}

/// What a timeline reads of a message from what its item holds: the event
/// as it was sent and decrypted, how it was decrypted (None: it was not),
/// and its sender. It is a request by the rule of the Agent's computer
/// (`hagency::encrypted_requests::request`): text, not an edit, a body that
/// is not blank and is at most 64 KiB, from a device linked to its sender.
/// After an edit, the item holds the edit's decryption (the SDK's timeline
/// keeps the newest), so the device is the edit's, of the same sender. Who
/// the user of this client is the item knows (`read`); here it is no one.
fn read_parts(event: &Raw<AnySyncTimelineEvent>, info: Option<&EncryptionInfo>, sender: &UserId) -> Option<Message> {
    // Plaintext rooms and unauthenticated devices are never encrypted requests.
    let info = info?;
    if !::hagency::agent_questions::authentic(info, sender.as_str()) {
        return None;
    }
    // A request is a text message: anything else is passed over before it is parsed.
    let json = event.json().get();
    if !may_be_request(json) {
        return None;
    }
    let parsed: WireEvent<'_> = serde_json::from_str(json).ok()?;
    if parsed.event_type != "m.room.message"
        || parsed.sender != sender.as_str()
        || parsed.unsigned.is_some_and(|u| u.redacted_because.is_some())
        || <&matrix_sdk::ruma::EventId>::try_from(parsed.event_id.as_ref()).is_err()
    {
        return None;
    }
    let content = parsed.content;
    if content.msgtype != "m.text" || !content.body.0 {
        return None;
    }
    let thread_root = match content.relates_to {
        Some(rel) => match rel.rel_type.as_deref() {
            Some("m.replace")
                if rel
                    .event_id
                    .as_deref()
                    .is_some_and(|id| <&matrix_sdk::ruma::EventId>::try_from(id).is_ok()) =>
            {
                return None;
            }
            Some("m.thread" | "io.element.thread") => rel
                .event_id
                .filter(|id| <&matrix_sdk::ruma::EventId>::try_from(id.as_ref()).is_ok())
                .map(std::borrow::Cow::into_owned),
            _ => None,
        },
        None => None,
    };
    let mentions = content
        .mentions
        .map(|m| m.user_ids.into_iter().map(|id| id.to_string()).collect())
        .unwrap_or_default();
    let at: u64 = parsed.origin_server_ts.get().into();
    Some(Message { sender: sender.to_owned(), mentions, at, thread_root, own: false })
}

/// Whether event JSON `json` may hold a request: one names its type and its
/// message type, as every client writes them.
fn may_be_request(json: &str) -> bool {
    json.contains("m.room.message") && json.contains("m.text")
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
    let mut seen = HashSet::new();
    for (event, message) in messages {
        let differs = kept.get(&event) != message.as_ref();
        match message {
            Some(message) => { kept.insert(event.clone(), message); }
            None => { kept.remove(&event); }
        }
        if differs { changed.push(event.clone()); }
        if whole { seen.insert(event); }
    }
    if whole {
        drop_unheld(kept, &seen, &mut changed);
    }
    changed
}

/// As `note` of every event the timeline holds (`whole`), when only `front`,
/// with what it reads of each, is new and the others (`held`) are the items
/// read before and unchanged: only the new ones are read. None when one of
/// `front` is also among `held`; the whole timeline is then read again.
pub fn note_front(timeline: u64, room: &str, front: Vec<(String, Option<Message>)>, held: HashSet<String>) -> Option<Vec<String>> {
    if front.iter().any(|(event, _)| held.contains(event)) {
        return None;
    }
    let mut seen = held;
    seen.extend(front.iter().map(|(event, _)| event.clone()));
    let mut changed = note(timeline, room, front, false);
    let mut read = lock();
    if let Some((_, kept)) = read.timelines.get_mut(&timeline) {
        drop_unheld(kept, &seen, &mut changed);
    }
    Some(changed)
}

/// Drops what `kept` read of an event the timeline no longer holds (not in
/// `seen`): each is a change.
fn drop_unheld(kept: &mut HashMap<String, Message>, seen: &HashSet<String>, changed: &mut Vec<String>) {
    kept.retain(|event, _| {
        let held = seen.contains(event);
        if !held { changed.push(event.clone()); }
        held
    });
}

/// Timeline `timeline` no longer runs: what it read goes.
pub fn forget(timeline: u64) {
    lock().timelines.remove(&timeline);
}

/// Every message of `room` that a timeline of this client that runs has
/// read, by its event.
pub fn loaded(room: &str) -> Vec<(String, Message)> {
    let mut loaded = HashMap::new();
    for (_, messages) in lock().timelines.values().filter(|(r, _)| r == room) {
        for (event, message) in messages {
            loaded.entry(event.clone()).or_insert_with(|| message.clone());
        }
    }
    loaded.into_iter().collect()
}

/// Whether `message` of `room` is for `agent` by the rule of the Agent's
/// computer: it mentions the Agent, or, for an Agent that takes a message of
/// its manager without a mention (`may_be_direct`: `mention_or_direct`),
/// the room is a conversation of the sender with the Agent alone.
pub fn for_agent(room: &str, message: &Message, agent: &str, may_be_direct: bool) -> bool {
    ::hagency::encrypted_requests::is_for(&message.mentions, agent, || {
        may_be_direct
            && <&UserId>::try_from(agent).is_ok_and(|agent| members(room).is_some_and(|members| direct(&members, &message.sender, agent)))
    })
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
            Cx::post_action(crate::hagency::resend_offers::ResendOffersChanged(crate::hagency::CardChange::room(&room)));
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
/// mentioning `mentions`, for the rest of the process; each one read after
/// the one before. Each test keeps to rooms of its own.
#[cfg(test)]
pub(crate) fn test_read(room: &str, event: &str, sender: &str, mentions: &[&str]) {
    test_read_in(room, event, None, sender, mentions);
}

/// As `test_read`, for a message sent in the thread of `root` (None: in the
/// room's own timeline). The tests' account (`resend_offers::TEST_READER`)
/// is the user of this client.
#[cfg(test)]
pub(crate) fn test_read_in(room: &str, event: &str, root: Option<&str>, sender: &str, mentions: &[&str]) {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX / 2);
    let timeline = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let message = Message {
        sender: OwnedUserId::try_from(sender).unwrap(),
        mentions: mentions.iter().map(|user| (*user).to_owned()).collect(),
        at: timeline,
        thread_root: root.map(str::to_owned),
        own: sender == crate::hagency::resend_offers::TEST_READER,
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
            mentions: mentions.iter().map(|user| (*user).to_owned()).collect(),
            at: 0,
            thread_root: None,
            own: false,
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

    /// What a timeline reads of `event`. A timeline item holds what
    /// `TimelineEvent::raw` and `TimelineEventKind::encryption_info` give, as
    /// its `original_json` and `encryption_info`; an item cannot be made
    /// outside the SDK, so this reads those.
    fn read_as_a_timeline(event: matrix_sdk::deserialized_responses::DecryptedRoomEvent) -> Option<Message> {
        // The item's sender is the event's, as its envelope names it.
        let sender: OwnedUserId = event.event.get_field("sender").unwrap().unwrap();
        let event = matrix_sdk::deserialized_responses::TimelineEvent::from_decrypted(event, None);
        read_parts(event.raw(), event.kind.encryption_info().map(|info| &**info), &sender)
    }

    #[tokio::test]
    async fn a_message_is_for_an_agent_here_exactly_when_the_agents_computer_takes_it() {
        use ::hagency::encrypted_requests::{decrypted_request, test_support::{decrypted, READER, SENDER}, MAX_BODY_BYTES};
        use matrix_sdk::deserialized_responses::{DeviceLinkProblem, VerificationLevel, VerificationState};
        let text = |body: &str, mentions: &[&str]| json!({"msgtype":"m.text","body":body,"m.mentions":{"user_ids":mentions}});
        let cases = [
            ("text that mentions the Agent", text("@agent summarise this", &[READER]), true),
            ("text that mentions nobody", text("Bob, lunch?", &[]), true),
            ("a reply in a thread", json!({"msgtype":"m.text","body":"@agent and in the thread","m.mentions":{"user_ids":[READER]},
                "m.relates_to":{"rel_type":"m.thread","event_id":"$root","is_falling_back":true,
                    "m.in_reply_to":{"event_id":"$root"}}}), true),
            ("an image with a caption", json!({"msgtype":"m.image","body":"@agent what is this?",
                "url":"mxc://example.test/image","m.mentions":{"user_ids":[READER]}}), false),
            ("a notice", json!({"msgtype":"m.notice","body":"@agent build finished","m.mentions":{"user_ids":[READER]}}), false),
            ("a body over 64 KiB", text(&"a".repeat(MAX_BODY_BYTES + 1), &[READER]), false),
            ("an edit", json!({"msgtype":"m.text","body":"* @agent summarise this","m.mentions":{"user_ids":[READER]},
                "m.new_content":{"msgtype":"m.text","body":"@agent summarise this","m.mentions":{"user_ids":[READER]}},
                "m.relates_to":{"rel_type":"m.replace","event_id":"$original"}}), false),
        ];
        let events = decrypted(&cases.iter().map(|(_, content, _)| content.clone()).collect::<Vec<_>>()).await;
        // Each message as its sender's device sent it, from a device that
        // its owner has not cross-signed, and as if it came from a device of
        // each other kind.
        let devices = [
            (None, true),
            (Some(VerificationLevel::UnverifiedIdentity), true),
            (Some(VerificationLevel::None(DeviceLinkProblem::MissingDevice)), false),
            (Some(VerificationLevel::None(DeviceLinkProblem::InsecureSource)), false),
            (Some(VerificationLevel::MismatchedSender), false),
            (Some(VerificationLevel::VerificationViolation), false),
        ];
        for ((case, _, request), mut event) in cases.iter().zip(events) {
            for (device, linked) in &devices {
                if let Some(level) = device {
                    std::sync::Arc::make_mut(&mut event.encryption_info).verification_state = VerificationState::Unverified(level.clone());
                } else {
                    assert_eq!(event.encryption_info.verification_state, VerificationState::Unverified(VerificationLevel::UnsignedDevice));
                }
                let taken = decrypted_request(&event, SENDER);
                assert_eq!(taken.is_some(), *request && *linked, "{case}, {device:?}");
                let read = read_as_a_timeline(event.clone());
                assert_eq!(read.as_ref().map(|message| &message.mentions), taken.as_ref().map(|request| &request.mentions), "{case}, {device:?}");
                // The same thread: the server lists a reply in its thread's scope.
                assert_eq!(read.as_ref().map(|message| &message.thread_root), taken.as_ref().map(|request| &request.thread_root), "{case}, {device:?}");
                assert!(read.is_none_or(|message| message.sender.as_str() == SENDER), "{case}");
            }
        }
        let reply = read_as_a_timeline(decrypted(&[cases[2].1.clone()]).await.remove(0)).unwrap();
        assert_eq!(reply.thread_root.as_deref(), Some("$root"));
        // A message for the Agent here is one for it there.
        let for_agent = read_as_a_timeline(decrypted(&[text("@agent summarise this", &[READER])]).await.remove(0)).unwrap();
        let row = server_rows::of(server_rows::parsed(ENDED), "!room:example.org", "$ev", Some(READER));
        assert_eq!(addressed(&[&row], Some(&for_agent), unread).len(), 1);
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

    /// `note` as it was, comparing with a list: the reference for order and dedupe.
    fn note_as_before(kept: &mut HashMap<String, Message>, messages: Vec<(String, Option<Message>)>, whole: bool) -> Vec<String> {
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

    fn kept_by(timeline: u64) -> HashMap<String, Message> {
        lock().timelines.get(&timeline).map(|(_, kept)| kept.clone()).unwrap_or_default()
    }

    #[test]
    fn noting_reads_change_and_drop_in_the_same_order_as_before() {
        let read = |sender: &str| Some(sent_by(sender, &[]));
        let room = "!same-as-before:x";
        const TIMELINE: u64 = u64::MAX / 4 + 10;
        // Each batch once: new, read again, decrypted later, a duplicate, one gone.
        let batches: Vec<(Vec<(String, Option<Message>)>, bool)> = vec![
            ((0..40).map(|i| (format!("$e{i}"), if i % 3 == 0 { None } else { read(&format!("@u{i}:x")) })).collect(), true),
            ((0..40).map(|i| (format!("$e{i}"), read(&format!("@u{i}:x")))).collect(), false),
            (vec![("$e1".to_owned(), read("@other:x")), ("$e1".to_owned(), read("@u1:x")), ("$new".to_owned(), read("@n:x"))], false),
            ((5..30).rev().map(|i| (format!("$e{i}"), read(&format!("@u{i}:x")))).collect(), true),
        ];
        let mut before = HashMap::new();
        for (messages, whole) in batches {
            let mut expected = note_as_before(&mut before, messages.clone(), whole);
            let mut changed = note(TIMELINE, room, messages, whole);
            // What is dropped comes in the map's order, in both.
            let order = |changed: &mut Vec<String>| changed.sort();
            assert_eq!(changed.len(), expected.len());
            order(&mut expected);
            order(&mut changed);
            assert_eq!(changed, expected);
            assert_eq!(kept_by(TIMELINE), before);
        }
        forget(TIMELINE);
    }

    #[test]
    fn back_pagination_reads_only_its_items_as_a_whole_read_would() {
        let read = |sender: &str| Some(sent_by(sender, &[]));
        let room = "!front-only:x";
        const WHOLE: u64 = u64::MAX / 4 + 20;
        const FRONT: u64 = u64::MAX / 4 + 21;
        let older: Vec<_> = (0..20).map(|i| (format!("$old{i}"), read(&format!("@o{i}:x")))).collect();
        let shown: Vec<_> = (0..30).map(|i| (format!("$e{i}"), if i % 4 == 0 { None } else { read(&format!("@u{i}:x")) })).collect();
        for timeline in [WHOLE, FRONT] {
            // A message read that the timeline has since lost without a whole read.
            note(timeline, room, shown.iter().cloned().chain([("$lost".to_owned(), read("@l:x"))]), true);
            note(timeline, room, [("$lost".to_owned(), read("@l:x"))], false);
        }
        let all: Vec<_> = older.iter().chain(&shown).cloned().filter(|(event, _)| event != "$lost").collect();
        let mut whole = note(WHOLE, room, all, true);
        let held = shown.iter().map(|(event, _)| event.clone()).collect();
        let mut front = note_front(FRONT, room, older.clone(), held).expect("no new item is held");
        assert_eq!(front[..older.len()], whole[..older.len()], "the new ones in the timeline's order");
        whole.sort();
        front.sort();
        assert_eq!(front, whole);
        assert!(front.contains(&"$lost".to_owned()));
        assert_eq!(kept_by(FRONT), kept_by(WHOLE));
        // A new item the timeline also holds further on: the whole timeline is read.
        let again = [("$e1".to_owned(), read("@u1:x"))].into_iter().collect::<Vec<_>>();
        assert!(note_front(FRONT, room, again, ["$e1".to_owned()].into_iter().collect()).is_none());
        forget(WHOLE);
        forget(FRONT);
    }

    #[test]
    fn only_a_text_message_is_parsed() {
        assert!(may_be_request(r#"{"type":"m.room.message","content":{"msgtype":"m.text","body":"hi"}}"#));
        assert!(!may_be_request(r#"{"type":"m.reaction","content":{"m.relates_to":{"key":"m.text"}}}"#));
        assert!(!may_be_request(r#"{"type":"m.room.message","content":{"msgtype":"m.image","body":"x"}}"#));
    }

    #[tokio::test]
    async fn single_pass_reader_extracts_timestamp_rejects_redacted_and_skips_plaintext() {
        use ::hagency::encrypted_requests::test_support::{decrypted, READER, SENDER};
        let sender = OwnedUserId::try_from(SENDER).unwrap();
        // Plaintext (no EncryptionInfo) short-circuits immediately.
        let plain: Raw<AnySyncTimelineEvent> = Raw::from_json_string(
            json!({"type":"m.room.message","event_id":"$p","sender":SENDER,"origin_server_ts":42,
                "content":{"msgtype":"m.text","body":"hi"}}).to_string(),
        ).unwrap();
        assert!(read_parts(&plain, None, &sender).is_none());

        // Decrypted message with formatted_body and unstable thread relation extracts timestamp & thread root.
        let mut events = decrypted(&[
            json!({"msgtype":"m.text","body":"hello\nworld","format":"org.matrix.custom.html","formatted_body":"<b>hello</b>",
                "m.mentions":{"user_ids":[READER]},
                "m.relates_to":{"rel_type":"io.element.thread","event_id":"$root"}}),
            json!({"msgtype":"m.text","body":"   \t\n  "}),
        ]).await;
        let first = events.remove(0);
        let msg = read_as_a_timeline(first.clone()).unwrap();
        assert_eq!(msg.at, 1_764_400_000_000);
        assert_eq!(msg.thread_root.as_deref(), Some("$root"));
        assert!(msg.mentions.contains(READER));

        // Blank body is rejected.
        assert!(read_as_a_timeline(events.remove(0)).is_none());

        // Redacted event (unsigned.redacted_because present) is rejected.
        let redacted: Raw<AnySyncTimelineEvent> = Raw::from_json_string(
            json!({"type":"m.room.message","event_id":"$r","sender":SENDER,"origin_server_ts":99,
                "unsigned":{"redacted_because":{"event_id":"$red"}},
                "content":{"msgtype":"m.text","body":"hi"}}).to_string(),
        ).unwrap();
        assert!(read_parts(&redacted, Some(&first.encryption_info), &sender).is_none());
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
/// Optimistic addressing uses only joined Agents. Include invitees in the
/// direct-chat check, even though they do not belong in the mention menu.
#[derive(Default)]
pub(crate) struct Outgoing {
    agents: Vec<(OwnedUserId, String)>,
    small: Option<Members>,
}

fn named(body: &str, agent: &UserId) -> bool {
    body.split(|c: char| c.is_whitespace() || ",;!?()[]<>，。！？、；：「」".contains(c))
        .map(|token| token.trim_end_matches('.'))
        .any(|token| token == agent.as_str() || token.strip_prefix('@') == Some(agent.localpart()))
}

impl Outgoing {
    pub fn from_room(
        room: &matrix_sdk::ruma::RoomId,
        members: &[matrix_sdk::room::RoomMember],
    ) -> Self {
        use matrix_sdk::ruma::events::room::member::MembershipState;
        let mut out = Self::default();
        if members.len() <= 3
            && crate::sliding_sync::get_client()
                .and_then(|c| c.get_room(room))
                .is_some_and(|r| r.active_members_count() as usize <= members.len())
        {
            out.small = Some(Members {
                joined: vec![],
                invited: vec![],
            });
        }
        for m in members {
            let id = m.user_id();
            if *m.membership() == MembershipState::Join {
                if let Some(s) = &mut out.small {
                    s.joined.push(id.to_owned());
                }
                if ::hagency::agent_questions::is_agent(id.as_str()) {
                    out.agents.push((
                        id.to_owned(),
                        m.display_name().unwrap_or(id.localpart()).to_owned(),
                    ));
                }
            } else if let Some(s) = &mut out.small {
                s.invited.push(id.to_owned());
            }
        }
        out
    }

    pub fn targets(
        &self,
        viewer: &UserId,
        message: &matrix_sdk::ruma::events::room::message::RoomMessageEventContent,
        reply: Option<&UserId>,
        route: Option<&str>,
    ) -> Vec<(String, String)> {
        self.agents
            .iter()
            .filter(|(id, _)| {
                id != viewer
                    && (message
                        .mentions
                        .as_ref()
                        .is_some_and(|m| m.user_ids.contains(id))
                        || reply == Some(id.as_ref())
                        || route == Some(id.as_str())
                        || named(message.msgtype.body(), id)
                        || self.small.as_ref().is_some_and(|m| direct(m, viewer, id)))
            })
            .map(|(id, name)| (id.to_string(), name.clone()))
            .collect()
    }
}

#[test]
fn outgoing_targets_joined_agents_and_respects_invites() {
    use matrix_sdk::ruma::{
        user_id,
        events::{Mentions, room::message::RoomMessageEventContent as Text},
    };
    let me = user_id!("@me:test");
    let agent = user_id!("@_hagency_agt_a:test");
    let mut out = Outgoing {
        agents: vec![(agent.to_owned(), "Al".into())],
        small: Some(Members {
            joined: vec![me.to_owned(), agent.to_owned()],
            invited: vec![user_id!("@_hagency_service:test").to_owned()],
        }),
    };
    let msg = Text::text_plain("hi");
    assert_eq!(out.targets(me, &msg, None, None).len(), 1);
    out.small
        .as_mut()
        .unwrap()
        .invited
        .push(user_id!("@other:test").to_owned());
    assert!(out.targets(me, &msg, None, None).is_empty());
    assert!(
        out.targets(me, &Text::text_plain("@_hagency_agt_a:foreign"), None, None)
            .is_empty()
    );
    assert_eq!(
        out.targets(me, &Text::text_plain("@_hagency_agt_a，hi"), None, None)
            .len(),
        1
    );
    assert_eq!(out.targets(me, &msg, Some(agent), None).len(), 1);
    assert_eq!(out.targets(me, &msg, None, Some(agent.as_str())).len(), 1);
    let mut msg = msg;
    msg.mentions = Some(Mentions::with_user_ids([agent.to_owned()]));
    assert_eq!(out.targets(me, &msg, None, None).len(), 1);
    out.agents.clear();
    assert!(out.targets(me, &msg, None, None).is_empty());
}
