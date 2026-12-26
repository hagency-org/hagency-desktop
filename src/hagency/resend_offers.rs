//! What "Send again" offers for each message of a room that ended without a
//! turn for some of the Agents it was sent to, as the last read of the room's
//! status said. The notice at the end of the timeline speaks about the newest
//! message; the card on a message offers its own, so an earlier message keeps
//! its offer when a newer one arrives.

use serde_json::Value;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::{Deref, DerefMut};
use std::sync::{
    Arc, LazyLock, Mutex, MutexGuard, PoisonError, RwLock,
    atomic::{AtomicU64, AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};

/// The line of a message that ended without a turn for `{agent}`.
pub const UNPROCESSED_BY: &str = "{agent} did not process this message. It will not retry automatically.";

/// The line of a message that its sender sent again to `{agent}`, as the
/// server lists it (`sentAgain`, `sent_again_links`), on every device of the
/// sender. The new message is a message of its own.
pub const SENT_AGAIN_BY: &str = "This message was sent again to {agent}.";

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
#[derive(Debug, Clone)]
pub struct ResendOffersChanged(pub crate::hagency::CardChange);

/// The Agent a row is about, when the server names it.
pub fn row_agent(row: &Value) -> Option<&str> {
    row["agentMxid"].as_str().filter(|id| id.starts_with('@') && id.len() <= 255 && !id.chars().any(char::is_control))
}

/// What "Send again" would send for one message, from its rows: one row for
/// each Agent the message was sent to. A row from a server that does not say
/// whether a message can be sent again offers nothing, nor does one that
/// says it was sent again.
pub fn of_message(rows: &[&Value]) -> Option<Resend> {
    let event = rows.first()?["eventId"].as_str()?;
    let agents = rows.iter()
        .filter(|r| r["eventId"] == event && r["canSendAgain"] == true && r["sentAgain"] != true)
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
    /// The messages the last read of each room, or thread of a room, or of
    /// one message's own scope (`own_scope`), listed. A message is kept by
    /// the newest read that lists it only. A read of a message's own scope
    /// that listed nothing is kept too, empty, until a read lists the message.
    reads: HashMap<(String, String), Vec<Listed>>,
    /// Messages whose offer named something that cannot be addressed. They
    /// are not offered again by this client.
    refused: Vec<(String, String)>,
    /// The messages the last read of each room listed, newest first, when
    /// the server could narrow a read to a scope (`executionThreadFilter`).
    room_reads: HashMap<String, Vec<String>>,
    /// When the own scope of each message, by room and event, was last read.
    own_reads: HashMap<(String, String), Instant>,
    /// The Agents that a row of each room named since the account's reads
    /// began, and whether one takes a message of its manager without a
    /// mention (`mention_or_direct`): `AGENTS_KEPT` at most a room. An Agent
    /// whose messages the room's reads no longer list is still looked for.
    agents: HashMap<String, HashMap<String, bool>>,
}

/// Active counts synced on every `STATE` unlock for 1ns lock-free empty fast paths.
static READS_COUNT: AtomicUsize = AtomicUsize::new(0);
static ROOM_READS_COUNT: AtomicUsize = AtomicUsize::new(0);
static REFUSED_COUNT: AtomicUsize = AtomicUsize::new(0);

/// Immutable lock-free read projection published on every `STATE` mutation.
#[derive(Default)]
struct ReadSnapshot {
    /// `room_id` -> `event_id` -> newest rows (O(1), zero-alloc lookup).
    by_event: HashMap<String, HashMap<String, Vec<Value>>>,
    /// `room_id` -> refused `event_id`s (O(1), zero-alloc lookup).
    refused: HashMap<String, HashSet<String>>,
}

impl ReadSnapshot {
    fn from_state(state: &State) -> Self {
        let mut by_event: HashMap<String, HashMap<String, Vec<Value>>> = HashMap::new();
        for ((room, _), messages) in &state.reads {
            if messages.is_empty() {
                continue;
            }
            let room_map = by_event.entry(room.clone()).or_default();
            for message in messages {
                room_map.insert(message.event.clone(), message.rows.clone());
            }
        }
        let mut refused: HashMap<String, HashSet<String>> = HashMap::new();
        for (room, event) in &state.refused {
            refused
                .entry(room.clone())
                .or_default()
                .insert(event.clone());
        }
        Self { by_event, refused }
    }
}

static SNAPSHOT_VERSION: AtomicU64 = AtomicU64::new(0);
static SNAPSHOT_LATEST: LazyLock<RwLock<Arc<ReadSnapshot>>> =
    LazyLock::new(|| RwLock::new(Arc::new(ReadSnapshot::default())));

thread_local! {
    static LOCAL_SNAPSHOT: RefCell<(u64, Arc<ReadSnapshot>)> =
        RefCell::new((0, Arc::new(ReadSnapshot::default())));
}

fn publish_snapshot(state: &State) {
    let snapshot = Arc::new(ReadSnapshot::from_state(state));
    *SNAPSHOT_LATEST.write().unwrap_or_else(|e| e.into_inner()) = snapshot;
    SNAPSHOT_VERSION.fetch_add(1, Ordering::Release);
}

#[inline]
fn with_snapshot<R>(f: impl FnOnce(&ReadSnapshot) -> R) -> R {
    let version = SNAPSHOT_VERSION.load(Ordering::Acquire);
    LOCAL_SNAPSHOT.with_borrow_mut(|(cached_ver, cached)| {
        if *cached_ver != version {
            *cached = Arc::clone(&*SNAPSHOT_LATEST.read().unwrap_or_else(|e| e.into_inner()));
            *cached_ver = version;
        }
        f(cached)
    })
}

struct TrackedState(Mutex<State>);
struct StateGuard<'a> {
    guard: MutexGuard<'a, State>,
    mutated: bool,
}
impl Deref for StateGuard<'_> {
    type Target = State;
    fn deref(&self) -> &State { &self.guard }
}
impl DerefMut for StateGuard<'_> {
    fn deref_mut(&mut self) -> &mut State {
        self.mutated = true;
        &mut self.guard
    }
}
impl Drop for StateGuard<'_> {
    fn drop(&mut self) {
        if self.mutated {
            let total_listed: usize = self.guard.reads.values().map(Vec::len).sum();
            READS_COUNT.store(total_listed, Ordering::Release);
            ROOM_READS_COUNT.store(self.guard.room_reads.len(), Ordering::Release);
            REFUSED_COUNT.store(self.guard.refused.len(), Ordering::Release);
            publish_snapshot(&self.guard);
        }
    }
}
impl TrackedState {
    fn lock(&self) -> Result<StateGuard<'_>, PoisonError<StateGuard<'_>>> {
        match self.0.lock() {
            Ok(guard) => Ok(StateGuard { guard, mutated: false }),
            Err(poisoned) => Err(PoisonError::new(StateGuard {
                guard: poisoned.into_inner(),
                mutated: false,
            })),
        }
    }
}

static STATE: LazyLock<TrackedState> = LazyLock::new(|| TrackedState(Mutex::new(State::default())));

/// How many messages take places in a read of a scope (ADR 0016, "Known
/// bounds"). Besides them, a read lists at most as many messages whose rows
/// no computer may ever read, so 32 in all; the rows do not say which are
/// which. A read that lists this many or more is taken as full, also when
/// fewer of its messages take places.
const LISTED: usize = 16;
/// How often the own scope of one message is read at most.
const OWN_SCOPE_EVERY: Duration = Duration::from_secs(30);
/// How many Agents of a room are kept (`State::agents`), as many as a message
/// sent again can name.
const AGENTS_KEPT: usize = 64;

/// How the key of the reads of a message's own scope starts: no thread's
/// does, whose key is its root's event ID.
const OWN_SCOPE: &str = "message:";

/// The key of the reads of the own scope of `event`.
fn own_scope(event: &str) -> String {
    format!("{OWN_SCOPE}{event}")
}

/// Keep what a read of `room`, or of its thread `thread`, says of the
/// messages it lists, and how it says the runs of the reader's own messages
/// ended (`run_controls::read_merged`). Returns whether that changed what
/// this client says of a message, or offers for it.
pub fn merge_read(identity: &str, room: &str, thread: &str, value: &Value) -> bool {
    let rows = rows_of(value, room, thread);
    let changed = merge(identity, room, thread.to_owned(), &rows);
    if thread.is_empty() {
        let mut state = STATE.lock().unwrap();
        if value["executionThreadFilter"] == true {
            state.room_reads.insert(room.to_owned(), listed(&rows).into_iter().map(str::to_owned).collect());
        } else {
            state.room_reads.remove(room);
        }
    }
    crate::hagency::run_controls::read_merged(room);
    changed
}

/// Keep what a read of the own scope of `event` of `room` (its
/// `executionThread`) says of that message, as a read of the room would.
/// Returns whether that changed what this client says of it, or offers.
pub fn merge_message_read(identity: &str, room: &str, event: &str, value: &Value) -> bool {
    let rows = value["executions"].as_array().into_iter().flatten()
        .filter(|r| r["roomId"] == room && r["eventId"] == event)
        .collect::<Vec<_>>();
    let changed = merge(identity, room, own_scope(event), &rows);
    crate::hagency::run_controls::read_merged(room);
    changed
}

/// Keep what a read of `scope` of `room` says of the messages of `rows`.
fn merge(identity: &str, room: &str, scope: String, rows: &[&Value]) -> bool {
    let messages = listed(rows).into_iter()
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
        state.room_reads.clear();
        state.own_reads.clear();
        state.agents.clear();
    }
    let agents = state.agents.entry(room.to_owned()).or_default();
    for row in rows {
        if let Some(agent) = row_agent(row)
            && (agents.contains_key(agent) || agents.len() < AGENTS_KEPT)
        {
            *agents.entry(agent.to_owned()).or_default() |= row["addressing"] == "mention_or_direct";
        }
    }
    // A change: a message this read lists that the room's reads kept other
    // rows of, or none, and a message the last read of this scope listed
    // that this one does not.
    let key = (room.to_owned(), scope);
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
    for ((kept_room, kept_scope), kept) in state.reads.iter_mut() {
        if *kept_room == key.0 && *kept_scope != key.1 {
            kept.retain(|kept| !messages.iter().any(|message| message.event == kept.event));
        }
    }
    // The own scope of a message that a newer read lists is kept no longer,
    // whether it listed the message or nothing.
    state.reads.retain(|(kept_room, kept_scope), _| {
        *kept_room != key.0
            || *kept_scope == key.1
            || !kept_scope.strip_prefix(OWN_SCOPE).is_some_and(|event| messages.iter().any(|message| message.event == event))
    });
    // A read of a message's own scope that lists nothing is kept, empty: the
    // message is not read so again until a read lists it (`own_reads_due`).
    if messages.is_empty() && !key.1.starts_with(OWN_SCOPE) {
        state.reads.remove(&key);
    } else {
        state.reads.insert(key, messages);
    }
    changed
}

/// The messages of `room` whose own scope is read now. A read of the room
/// lists its 16 newest messages (`LISTED`); in an encrypted room, messages
/// whose addressing the server does not know count among them, also those
/// for no Agent, which this client does not show, until a computer of their
/// Agents has read them; those that no computer may ever read are listed
/// besides. So a message for an Agent can be left out of the room's read by
/// such messages above it, also one for an Agent that none of the read's
/// rows names. While the room's read is full and lists messages that say
/// nothing here (`addressing::shown`), as many of the newest of the reader's
/// own messages (`Message::own`) that no read of the room or of its threads
/// lists, that a timeline here has loaded and that are for an Agent, are
/// read in their own scope (`executionThread`: the message's event ID):
/// each at most once in 30 seconds, and no more once its rows there are
/// final (`settled`). Another's message is not read so: only its sender is
/// offered it, or told why not, and the server shows a reader no other
/// sender's message but one to an Agent whose computer is the reader's,
/// whose card says nothing of it. A message whose own scope listed nothing
/// takes no place, and is not read so again until a read of the room or of
/// a thread lists it: the server keeps no row of it for this reader, or it
/// is the root of a thread whose newer messages fill the read, as a root's
/// own scope is its whole thread. An Agent is one that a row of the room
/// has named since the account's reads began (`State::agents`), or one that
/// the message mentions (`agent_questions::is_agent`). A reply in a thread
/// is not read so: the server lists it in its thread's scope, which the
/// notice of its thread, open while the reply is loaded, reads. A server
/// that cannot narrow a read is not asked.
pub fn own_reads_due(room: &str) -> Vec<String> {
    if ROOM_READS_COUNT.load(Ordering::Acquire) == 0 {
        return Vec::new();
    }
    use crate::hagency::addressing;
    let (listed, agents, known, own) = {
        let state = STATE.lock().unwrap();
        let Some(events) = state.room_reads.get(room).filter(|events| events.len() >= LISTED) else {
            return Vec::new();
        };
        // The messages a read of the room or of one of its threads lists,
        // and those whose own scope was read last, each with its rows: none
        // when that read listed nothing.
        let mut known: HashMap<String, Vec<Value>> = HashMap::new();
        let mut own: HashMap<String, Vec<Value>> = HashMap::new();
        for ((_, scope), messages) in state.reads.iter().filter(|((r, _), _)| r == room) {
            if let Some(event) = scope.strip_prefix(OWN_SCOPE) {
                own.insert(event.to_owned(), messages.iter().flat_map(|message| message.rows.clone()).collect());
                continue;
            }
            for message in messages {
                known.insert(message.event.clone(), message.rows.clone());
            }
        }
        // What the room's read listed, as the newest read that lists each
        // message says it.
        let listed = events.iter().filter_map(|event| known.get(event).cloned()).collect::<Vec<_>>();
        (listed, state.agents.get(room).cloned().unwrap_or_default(), known, own)
    };
    let silent = listed.iter().filter(|rows| addressing::shown(room, &rows.iter().collect::<Vec<_>>()).is_empty()).count();
    if silent == 0 {
        return Vec::new();
    }
    let mut unlisted = addressing::loaded(room).into_iter()
        .filter(|(event, message)| {
            message.own
                && message.thread_root.is_none()
                && !known.contains_key(event)
                && !own.get(event).is_some_and(Vec::is_empty)
                && (message.mentions.iter().any(|user| ::hagency::agent_questions::is_agent(user))
                    || agents.iter().any(|(agent, direct)| addressing::for_agent(room, message, agent, *direct)))
        })
        .collect::<Vec<_>>();
    unlisted.sort_by(|(_, a), (_, b)| b.at.cmp(&a.at));
    // A message whose rows are final keeps its place, and is read no more.
    let unsettled = unlisted.into_iter().take(silent)
        .filter(|(event, _)| !own.get(event).is_some_and(|rows| settled(room, rows)))
        .map(|(event, _)| event)
        .collect::<Vec<_>>();
    let now = Instant::now();
    let mut state = STATE.lock().unwrap();
    state.own_reads.retain(|_, at| now.duration_since(*at) < OWN_SCOPE_EVERY);
    let mut due = Vec::new();
    for event in unsettled {
        let key = (room.to_owned(), event);
        if !state.own_reads.contains_key(&key) {
            due.push(key.1.clone());
            state.own_reads.insert(key, now);
        }
    }
    due
}

/// Whether `rows`, the rows of a message of `room` that its sender, the
/// reader, read in its own scope, are final as this client shows them
/// (`addressing::shown`): nothing the server can still learn changes what
/// this client says of the message, or offers for it. A row is final when
/// its Agent replied (`replied`); when its run began and failed (`failed`
/// with no `endReason`: a failed run's record never changes, and one that
/// began is never offered); or when the message was sent again to its Agent
/// (`sentAgain`), which is offered no more.
///
/// Every other row can still change: a message that waits, is paused or
/// runs; a start its Agent refused (`failed` with an `endReason`), which
/// ended without a turn and may be offered; a message that is offered (a
/// press on another device lists it as sent again), or not offered for a
/// reason that can lift (`notOfferedBecause`); a reply not yet delivered;
/// and an unknown outcome. The server can still learn one: a run whose
/// outcome is `unknown` may record its result late, and its reply then
/// reads as waiting, delivered or unknown; and a reply whose delivery is
/// unknown (`reply_unknown`) is sent again under its original transaction
/// until its delivery is confirmed (`replied`). A reply that can no longer
/// be sent (blocked) reads `reply_unknown` too, and the row does not tell
/// the two apart, so it is read on as well.
fn settled(room: &str, rows: &[Value]) -> bool {
    crate::hagency::addressing::shown(room, &rows.iter().collect::<Vec<_>>()).iter()
        .all(|row| row["sentAgain"] == true || row["state"] == "replied"
            || (row["state"] == "failed" && row["endReason"].is_null()))
}

/// Reads the own scope of each message of `room` that is due
/// (`own_reads_due`), and keeps what it lists of the message: its card says
/// what its rows say, and offers what they offer.
pub fn read_own_scopes(room: &str) {
    for event in own_reads_due(room) {
        read_own_scope(room.to_owned(), event);
    }
}

#[cfg(not(test))]
fn read_own_scope(room: String, event: String) {
    let _read = crate::account_session::spawn(async move {
        let Ok(service) = crate::hagency::backend::Service::for_current() else { return };
        let read = service.read_shared_approvals(Some(room.clone()), Some(event.clone()), None, false);
        let Ok(Ok(value)) = tokio::time::timeout(Duration::from_secs(30), read).await else { return };
        // A missing list is not a fresh empty one.
        if value["approvals"].is_array() && merge_message_read(&service.identity(), &room, &event, &value) {
            makepad_widgets::Cx::post_action(ResendOffersChanged(crate::hagency::CardChange::message(&room, &event, "")));
        }
    });
}

/// The tests read no server: they call `own_reads_due` and
/// `merge_message_read`.
#[cfg(test)]
fn read_own_scope(_room: String, _event: String) {}

/// The rows of `event` of `room` in the newest read of the status that lists
/// it, one for each Agent it was sent to: what this client says of the
/// message, on its card and on the notice alike.
pub fn newest_rows(room: &str, event: &str) -> Option<Vec<Value>> {
    if READS_COUNT.load(Ordering::Acquire) == 0 {
        return None;
    }
    with_snapshot(|snap| {
        snap.by_event
            .get(room)
            .and_then(|events| events.get(event))
            .cloned()
    })
}

/// The rows of `event` of `room` in the newest read of the status that lists
/// it (`newest_rows`), for the Agents the message is for
/// (`addressing::shown`): what its card says of each.
pub fn shown_rows(room: &str, event: &str) -> Vec<Value> {
    newest_rows(room, event)
        .map(|rows| crate::hagency::addressing::shown(room, &rows.iter().collect::<Vec<_>>()))
        .unwrap_or_default()
}

/// The Agents that the newest read that lists `event` of `room` says its
/// reader sent it again to (`sentAgain`), of those the message is for
/// (`shown_rows`): its card says so, and offers it for none of them.
pub fn sent_again_to(room: &str, event: &str) -> Vec<String> {
    shown_rows(room, event).iter()
        .filter(|row| row["sentAgain"] == true)
        .filter_map(|row| row_agent(row).map(str::to_owned))
        .collect()
}

/// What "Send again" offers on `event` of `room`, as the newest read that
/// lists it offers it (`offered`), for the Agents the message is for
/// (`shown_rows`).
pub fn for_event(room: &str, event: &str) -> Option<Resend> {
    let rows = shown_rows(room, event);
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
    sent || (REFUSED_COUNT.load(Ordering::Acquire) != 0
        && with_snapshot(|snap| {
            snap.refused
                .get(room)
                .is_some_and(|events| events.contains(event))
        }))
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
        // The server lists an ended message for both Agents of the room.
        use crate::hagency::addressing::server_rows::{self, ENDED};
        let read = |event: &str| {
            let rows = ["@first:x", "@second:x"].map(|agent| server_rows::of(server_rows::parsed(ENDED), room, event, Some(agent)));
            json!({"executions": rows})
        };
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

    /// A message the server lists as sent again by its reader, from any of
    /// the reader's devices, is offered for none of those Agents, also on a
    /// device that never loaded the new message; its card says so.
    #[test]
    fn a_message_the_server_lists_as_sent_again_is_offered_for_none_of_its_agents() {
        let _turn = test_turn();
        let room = "!listed-sent-again:x";
        crate::sliding_sync::test_read_copies(room, None);
        let row = |agent: &str, again: bool, sent: bool| json!({"roomId":room,"threadRoot":"$sent","eventId":"$sent",
            "agentMxid":agent,"state":"expired","canSendAgain":again,"sentAgain":sent});
        assert!(merge_read(READER, room, "", &json!({"executions":[row("@first:x", false, true), row("@second:x", true, false)]})));
        assert_eq!(for_event(room, "$sent").unwrap().agents, ["@second:x"]);
        assert_eq!(sent_again_to(room, "$sent"), ["@first:x"]);
        // A row that says both offers nothing.
        assert!(of_message(&[&row("@first:x", true, true)]).is_none());
        // A message whose addressing the server does not know: for the Agents
        // a timeline here reads it is for.
        use crate::hagency::addressing::{test_read, server_rows::{self, ENDED}};
        let mut unknown = server_rows::of(server_rows::then(ENDED, json!({"state":"expired","reason":"event_expired"}), false), room, "$sent_encrypted", Some("@first:x"));
        unknown["sentAgain"] = json!(true);
        assert!(merge_read(READER, room, "", &json!({"executions":[unknown]})));
        assert!(sent_again_to(room, "$sent_encrypted").is_empty());
        test_read(room, "$sent_encrypted", "@reader:x", &["@first:x"]);
        assert_eq!(sent_again_to(room, "$sent_encrypted"), ["@first:x"]);
        assert!(for_event(room, "$sent_encrypted").is_none());
    }

    /// In an encrypted room, messages that are for no Agent take places in
    /// the room's read: a message for an Agent that they leave out of it is
    /// read in its own scope, and its card offers it.
    #[test]
    fn a_message_for_an_agent_left_out_of_a_full_read_is_read_in_its_own_scope() {
        let _turn = test_turn();
        use crate::hagency::addressing::{test_read, server_rows::{self, ENDED}};
        let room = "!crowded:x";
        crate::sliding_sync::test_read_copies(room, None);
        let unknown = |event: &str| server_rows::of(server_rows::parsed(ENDED), room, event, Some("@first:x"));
        let read = |events: &[String], narrowed: bool| json!({"approvals": [], "executionThreadFilter": narrowed,
            "executions": events.iter().rev().map(|event| unknown(event)).collect::<Vec<_>>()});
        // Oldest first: two messages for the Agent, fifteen more, and "Bob, lunch?".
        let mut timeline = vec!["$older_for_first".to_owned(), "$left_out".to_owned()];
        timeline.extend((0..15).map(|i| format!("$for_first_{i}")));
        for event in &timeline {
            test_read(room, event, "@reader:x", &["@first:x"]);
        }
        test_read(room, "$lunch", "@reader:x", &["@bob:x"]);
        timeline.push("$lunch".to_owned());
        // A read that is not full left nothing out.
        assert!(merge_read(READER, room, "", &read(&timeline[3..], true)));
        assert!(own_reads_due(room).is_empty());
        // A full read from a server that cannot narrow a read: not asked.
        assert!(merge_read(READER, room, "", &read(&timeline[2..], false)));
        assert!(own_reads_due(room).is_empty());
        // Full, with one message that says nothing here: the newest message
        // left out is read in its own scope, the one before it is not.
        merge_read(READER, room, "", &read(&timeline[2..], true));
        assert_eq!(own_reads_due(room), ["$left_out"]);
        // Not again within 30 seconds.
        assert!(own_reads_due(room).is_empty());
        // Its own scope lists it: its card offers it.
        assert!(for_event(room, "$left_out").is_none());
        assert!(merge_message_read(READER, room, "$left_out", &json!({"approvals": [], "executions": [unknown("$left_out"), unknown("$for_first_0")]})));
        assert_eq!(for_event(room, "$left_out").unwrap().agents, ["@first:x"]);
        // The room's read still keeps the other message it lists.
        assert_eq!(newest_rows(room, "$for_first_0").unwrap().len(), 1);
        // The message before it, also left out, is not read: one message of
        // the room's read says nothing here, and it is the newest's place.
        assert!(own_reads_due(room).is_empty());
        // Once a read of the room lists it, that read decides, and the own
        // scope's is gone.
        let mut newer = read(&timeline[1..17], true);
        assert_eq!(newer["executions"][15]["eventId"], "$left_out");
        newer["executions"][15]["canSendAgainIfMentioned"] = json!(false);
        assert!(merge_read(READER, room, "", &newer));
        assert!(for_event(room, "$left_out").is_none());
        assert!(!STATE.lock().unwrap().reads.contains_key(&(room.to_owned(), own_scope("$left_out"))));
    }

    /// A full read of `room`, newest first, from a server that can narrow a
    /// read to a scope.
    fn narrowed(rows: Vec<Value>) -> Value {
        json!({"approvals": [], "executionThreadFilter": true, "executions": rows})
    }

    /// Sixteen messages for no one in `room`, newer than any before, each
    /// with a row of the stopped Agent `stopped`, which no computer reads:
    /// the room's read lists them alone, and none says anything here.
    fn crowd(room: &str, stopped: &str) -> Value {
        use crate::hagency::addressing::{test_read, server_rows::{self, ENDED}};
        let chats = (0..16).map(|i| format!("$chat_{i}")).collect::<Vec<_>>();
        for chat in &chats {
            test_read(room, chat, "@alice:x", &[]);
        }
        let paused = json!({"state":"paused","reason":"paused_at_receipt","endReason":"paused_at_receipt","notOfferedBecause":"agent_stopped"});
        narrowed(chats.iter().rev().map(|chat| server_rows::of(server_rows::then(ENDED, paused.clone(), false), room, chat, Some(stopped))).collect())
    }

    /// X is stopped, Y runs. Y's computer sets aside the rows of messages not
    /// for Y; X's stay. Sixteen chat lines then fill the room's read with
    /// X's rows alone, which name no Y: a message for Y left out of it is
    /// still read in its own scope, also after a restart, when no read since
    /// has named Y.
    #[test]
    fn a_message_for_a_running_agent_left_out_by_a_stopped_agents_rows_is_read_in_its_own_scope() {
        let _turn = test_turn();
        use crate::hagency::addressing::{test_read, server_rows::{self, ENDED}};
        // Y is named by an earlier read, or, after a restart, by its Agent ID.
        for (room, x, y, named) in [("!stopped-x:x", "@x:x", "@y:x", true), ("!stopped-x-restarted:x", "@_hagency_agt_x:x", "@_hagency_agt_y:x", false)] {
            crate::sliding_sync::test_read_copies(room, None);
            // "@Y draft …" ended without a turn, and is offered for Y.
            test_read(room, "$for_y", READER, &[y]);
            let rows = [x, y].map(|agent| server_rows::of(server_rows::parsed(ENDED), room, "$for_y", Some(agent)));
            if named {
                assert!(merge_read(READER, room, "", &narrowed(rows.to_vec())));
                assert_eq!(for_event(room, "$for_y").unwrap().agents, [y]);
            }
            merge_read(READER, room, "", &crowd(room, x));
            assert!(for_event(room, "$for_y").is_none(), "{room}");
            assert_eq!(own_reads_due(room), ["$for_y"], "{room}");
            // Its own scope lists it: offered again.
            assert!(merge_message_read(READER, room, "$for_y", &narrowed(rows.to_vec())));
            assert_eq!(for_event(room, "$for_y").unwrap().agents, [y], "{room}");
        }
    }

    /// A message whose rows in its own scope are final keeps its place, and
    /// its own scope is read no more; one that can still change is read
    /// again after 30 seconds.
    #[test]
    fn a_message_whose_rows_in_its_own_scope_are_final_is_read_no_more() {
        let _turn = test_turn();
        let room = "!settled:x";
        const Y: &str = "@_hagency_agt_y:x";
        crate::sliding_sync::test_read_copies(room, None);
        let row = |event: &str, state: &str, again: bool| json!({"roomId":room,"threadRoot":event,"eventId":event,
            "agentMxid":Y,"state":state,"canSendAgain":again});
        let mut sent = row("$sent_again", "expired", false);
        sent["sentAgain"] = json!(true);
        let mut stopped = row("$stopped", "paused", false);
        stopped["notOfferedBecause"] = json!("agent_stopped");
        let mut refused = row("$refused", "failed", true);
        refused["endReason"] = json!("never_started");
        // Replied, failed after it began, sent again; offered, refused before
        // it began, not offered while Y is stopped, and outcome unknown.
        let cases = [
            ("$replied", row("$replied", "replied", false), true),
            ("$failed", row("$failed", "failed", false), true),
            ("$sent_again", sent, true),
            ("$offered", row("$offered", "expired", true), false),
            ("$refused", refused, false),
            ("$stopped", stopped, false),
            ("$unknown", row("$unknown", "unknown", false), false),
            ("$reply_unknown", row("$reply_unknown", "reply_unknown", false), false),
        ];
        for (event, _, _) in &cases {
            crate::hagency::addressing::test_read(room, event, READER, &[Y]);
        }
        merge_read(READER, room, "", &crowd(room, "@_hagency_agt_x:x"));
        let mut due = own_reads_due(room);
        due.sort();
        assert_eq!(due, ["$failed", "$offered", "$refused", "$replied", "$reply_unknown", "$sent_again", "$stopped", "$unknown"]);
        for (event, row, _) in &cases {
            merge_message_read(READER, room, event, &narrowed(vec![row.clone()]));
        }
        // Thirty seconds later.
        STATE.lock().unwrap().own_reads.clear();
        let mut due = own_reads_due(room);
        due.sort();
        let mut unsettled = cases.iter().filter(|(.., is_final)| !is_final).map(|(event, ..)| *event).collect::<Vec<_>>();
        unsettled.sort();
        assert_eq!(due, unsettled);
    }

    /// Alice's "@Y draft" ended without a turn and is offered. Y's owner's
    /// computer is away, so her sixteen chat lines, which it has not read,
    /// fill her read of the room and push the message out of it. Bob then
    /// sends sixteen messages to Z, which her timeline loads and the server
    /// never shows her: they are not read in their own scope, and take no
    /// place of hers.
    #[test]
    fn messages_of_another_sender_take_no_place_of_the_readers_own() {
        let _turn = test_turn();
        use crate::hagency::addressing::{test_read, server_rows::{self, ENDED, WAITING}};
        let room = "!crowded-by-bob:x";
        const Y: &str = "@_hagency_agt_y:x";
        crate::sliding_sync::test_read_copies(room, None);
        test_read(room, "$draft", READER, &[Y]);
        let draft = server_rows::of(server_rows::parsed(ENDED), room, "$draft", Some(Y));
        assert!(merge_read(READER, room, "", &narrowed(vec![draft.clone()])));
        assert_eq!(for_event(room, "$draft").unwrap().agents, [Y]);
        let chats = (0..16).map(|i| format!("$chat_{i}")).collect::<Vec<_>>();
        for chat in &chats {
            test_read(room, chat, READER, &[]);
        }
        for i in 0..16 {
            test_read(room, &format!("$for_z_{i}"), "@bob:x", &["@_hagency_agt_z:x"]);
        }
        let waiting = chats.iter().rev().map(|chat| server_rows::of(server_rows::parsed(WAITING), room, chat, Some(Y)));
        assert!(merge_read(READER, room, "", &narrowed(waiting.collect())));
        assert!(for_event(room, "$draft").is_none());
        assert_eq!(own_reads_due(room), ["$draft"]);
        // Its own scope lists it: offered again.
        assert!(merge_message_read(READER, room, "$draft", &narrowed(vec![draft])));
        assert_eq!(for_event(room, "$draft").unwrap().agents, [Y]);
    }

    /// A message whose own scope listed nothing is not read so again, and
    /// takes no place of an older one: one the server keeps no row of, as
    /// one older than its rows are kept, or the root of a thread whose newer
    /// messages fill the thread's read. Once a read of the room lists it, a
    /// later one that leaves it out has it read again.
    #[test]
    fn a_message_whose_own_scope_listed_nothing_is_not_read_so_again() {
        let _turn = test_turn();
        use crate::hagency::addressing::{test_read, server_rows::{self, ENDED}};
        let room = "!listed-nothing:x";
        const Y: &str = "@_hagency_agt_y:x";
        crate::sliding_sync::test_read_copies(room, None);
        let read = |events: &[String]| narrowed(events.iter().rev()
            .map(|event| server_rows::of(server_rows::parsed(ENDED), room, event, Some(Y))).collect());
        // Oldest first: two messages for Y, fifteen more, and "Bob, lunch?",
        // which says nothing here.
        let mut timeline = vec!["$older".to_owned(), "$no_rows".to_owned()];
        timeline.extend((0..15).map(|i| format!("$for_y_{i}")));
        for event in &timeline {
            test_read(room, event, READER, &[Y]);
        }
        test_read(room, "$lunch", READER, &["@bob:x"]);
        timeline.push("$lunch".to_owned());
        merge_read(READER, room, "", &read(&timeline[2..]));
        assert_eq!(own_reads_due(room), ["$no_rows"]);
        // Its own scope lists nothing. Thirty seconds later it is not read
        // again, and the message before it takes the place.
        assert!(!merge_message_read(READER, room, "$no_rows", &narrowed(Vec::new())));
        STATE.lock().unwrap().own_reads.clear();
        assert_eq!(own_reads_due(room), ["$older"]);
        STATE.lock().unwrap().own_reads.clear();
        assert_eq!(own_reads_due(room), ["$older"]);
        // A read of the room lists it, and a later one leaves it out again.
        merge_read(READER, room, "", &read(&timeline[1..17]));
        assert!(own_reads_due(room).is_empty());
        merge_read(READER, room, "", &read(&timeline[2..]));
        STATE.lock().unwrap().own_reads.clear();
        assert_eq!(own_reads_due(room), ["$no_rows"]);
    }

    /// A reply in a thread is listed in its thread's scope, not its own: it
    /// is left to the read of its thread, which the notice of its open thread
    /// makes.
    #[test]
    fn a_reply_in_a_thread_is_not_read_in_its_own_scope() {
        let _turn = test_turn();
        let room = "!thread-reply:x";
        const Y: &str = "@_hagency_agt_y:x";
        crate::sliding_sync::test_read_copies(room, None);
        crate::hagency::addressing::test_read_in(room, "$reply", Some("$root"), READER, &[Y]);
        crate::hagency::addressing::test_read(room, "$in_the_room", READER, &[Y]);
        merge_read(READER, room, "", &crowd(room, "@_hagency_agt_x:x"));
        assert_eq!(own_reads_due(room), ["$in_the_room"]);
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

    #[test]
    fn lock_free_snapshot_reads_do_not_block_on_state_mutex_and_bench_100k() {
        let _turn = test_turn();
        let room = "!bench-resend:x";
        crate::sliding_sync::test_read_copies(room, None);
        let executions: Vec<Value> = (0..32)
            .map(|i| {
                json!({
                    "roomId": room,
                    "threadRoot": format!("$ev_{i}"),
                    "eventId": format!("$ev_{i}"),
                    "agentMxid": "@first:x",
                    "canSendAgain": true
                })
            })
            .collect();
        assert!(merge_read(READER, room, "", &json!({ "executions": executions })));
        // Hold `STATE` lock while running UI read queries: would deadlock if any read took `STATE.lock()`.
        let _held = STATE.lock().unwrap();
        assert!(newest_rows(room, "$ev_5").is_some());
        assert!(newest_rows(room, "$miss").is_none());
        assert!(!shown_rows(room, "$ev_5").is_empty());
        assert!(for_event(room, "$ev_5").is_some());
        assert!(for_event(room, "$miss").is_none());

        let start = Instant::now();
        let mut hits = 0usize;
        for i in 0..100_000usize {
            if newest_rows(room, if i % 10 == 0 { "$ev_5" } else { "$miss" }).is_some() {
                hits += 1;
            }
        }
        let lock_free_elapsed = start.elapsed();
        assert_eq!(hits, 10_000);
        drop(_held);

        let baseline_start = Instant::now();
        let mut baseline_hits = 0usize;
        for i in 0..100_000usize {
            let ev = if i % 10 == 0 { "$ev_5" } else { "$miss" };
            let state = STATE.lock().unwrap();
            let found = state.reads.iter()
                .filter(|((r, _), _)| r == room)
                .flat_map(|(_, messages)| messages)
                .find(|message| message.event == ev)
                .map(|message| message.rows.clone());
            if found.is_some() {
                baseline_hits += 1;
            }
        }
        let baseline_elapsed = baseline_start.elapsed();
        assert_eq!(baseline_hits, 10_000);
        eprintln!(
            "resend_offers 100k lookups (32 listed rows): before(Mutex+linear)={baseline_elapsed:?} after(lock-free+O(1))={lock_free_elapsed:?}"
        );
    }
}
