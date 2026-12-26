//! Run cards admitted by the existing authenticated, retrying Matrix card
//! observer. This store owns presentation and sends only the signed-in user's
//! actions; the executor repeats identity, membership and execution checks.
use ::hagency::agent_run_controls::{self as protocol, Action, Card, State as RunState};
use makepad_widgets::Cx;
use matrix_sdk::ruma::{OwnedRoomId, OwnedTransactionId, OwnedUserId, RoomId};
use serde_json::Value;
use std::{
    cell::RefCell,
    collections::HashMap,
    ops::{Deref, DerefMut},
    sync::{
        Arc, LazyLock, Mutex, MutexGuard, PoisonError, RwLock,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};

#[derive(Clone, Debug)]
pub struct Entry {
    pub key: String,
    pub agent: String,
    pub name: String,
    pub card: Card,
    pub draft: String,
    pub hint: String,
    pub sending: bool,
    /// The reader sent the message that started the run (`requester`): only
    /// they add to it, and only they read how its status says it ended
    /// (`shown_for_event`).
    pub may_append: bool,
    pub may_stop: bool,
    pub recovered_drafts: Vec<String>,
    sent_event: Option<String>,
    sent_owner: Option<String>,
    pending_drafts: Vec<PendingDraft>,
    retry: Option<Requested>,
    /// How the run ended, as a read of the status of the reader's message
    /// said while the card said the run goes on (`told_end`): kept once the
    /// read is merged (`read_merged`), whether the card is on screen or not,
    /// or once the card is drawn. The card shows it while it says so, also
    /// once no read lists the message. It is kept in memory alone, and the
    /// Agent's next edit of the card forgets it.
    told: Option<RunState>,
}
#[derive(Clone, Debug)]
struct PendingDraft {
    event: String,
    owner: String,
    text: String,
}
impl Entry {
    pub fn unconfirmed_text(&self) -> Option<String> {
        (!self.card.state.active() && !self.pending_drafts.is_empty()).then(||
            self.pending_drafts.iter().map(|draft| draft.text.as_str()).collect::<Vec<_>>().join("\n\n")
        )
    }
    /// An activity-only card must never displace a pending instruction,
    /// an unfinished run or a failure from the three available slots.
    fn completed_without_instructions(&self) -> bool {
        self.card.state == RunState::Completed
            && self.draft.is_empty()
            && !self.sending
            && self.retry.is_none()
            && self.recovered_drafts.is_empty()
            && self.pending_drafts.is_empty()
    }
}
#[derive(Clone, Debug)]
pub struct Requested {
    generation: u64,
    key: String,
    owner: String,
    agent: String,
    room: String,
    txn: OwnedTransactionId,
    kind: &'static str,
    content: Value,
    text: Option<String>,
}
#[derive(Debug)]
pub struct Sent {
    request: Requested,
    result: Result<String, String>,
}
#[derive(Default)]
struct Store {
    generation: u64,
    owner: String,
    entries: Vec<Entry>,
    edits: Vec<(String, String, String, Card)>,
}
/// Active counts synced on every `STORE` unlock for 1ns lock-free empty fast paths.
static ENTRY_COUNT: AtomicUsize = AtomicUsize::new(0);
static ACTIVE_ENTRY_COUNT: AtomicUsize = AtomicUsize::new(0);

/// Immutable lock-free read projection published on every `STORE` mutation.
#[derive(Default)]
struct ReadSnapshot {
    entries: Vec<Entry>,
    /// `entry.key` -> index into `entries` (O(1), zero-alloc lookup).
    by_key: HashMap<String, usize>,
    /// `room_id` -> indices into `entries`.
    by_room: HashMap<String, Vec<usize>>,
    /// `room_id` -> `event_id` -> indices into `entries`.
    by_event: HashMap<String, HashMap<String, Vec<usize>>>,
    /// `room_id` -> `thread_root` (when `thread_root != event_id`) -> indices into `entries`.
    by_thread_root: HashMap<String, HashMap<String, Vec<usize>>>,
}

impl ReadSnapshot {
    fn from_store(store: &Store) -> Self {
        let mut by_key = HashMap::with_capacity(store.entries.len());
        let mut by_room: HashMap<String, Vec<usize>> = HashMap::new();
        let mut by_event: HashMap<String, HashMap<String, Vec<usize>>> = HashMap::new();
        let mut by_thread_root: HashMap<String, HashMap<String, Vec<usize>>> = HashMap::new();
        for (idx, entry) in store.entries.iter().enumerate() {
            by_key.insert(entry.key.clone(), idx);
            by_room
                .entry(entry.card.room_id.clone())
                .or_default()
                .push(idx);
            by_event
                .entry(entry.card.room_id.clone())
                .or_default()
                .entry(entry.card.event_id.clone())
                .or_default()
                .push(idx);
            if !entry.card.thread_root.is_empty() && entry.card.thread_root != entry.card.event_id {
                by_thread_root
                    .entry(entry.card.room_id.clone())
                    .or_default()
                    .entry(entry.card.thread_root.clone())
                    .or_default()
                    .push(idx);
            }
        }
        Self {
            entries: store.entries.clone(),
            by_key,
            by_room,
            by_event,
            by_thread_root,
        }
    }
}

static SNAPSHOT_VERSION: AtomicU64 = AtomicU64::new(0);
static SNAPSHOT_LATEST: LazyLock<RwLock<Arc<ReadSnapshot>>> =
    LazyLock::new(|| RwLock::new(Arc::new(ReadSnapshot::default())));

thread_local! {
    static LOCAL_SNAPSHOT: RefCell<(u64, Arc<ReadSnapshot>)> =
        RefCell::new((0, Arc::new(ReadSnapshot::default())));
}

fn publish_snapshot(store: &Store) {
    let snapshot = Arc::new(ReadSnapshot::from_store(store));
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

struct TrackedStore(Mutex<Store>);
struct StoreGuard<'a> {
    guard: MutexGuard<'a, Store>,
    mutated: bool,
}
impl Deref for StoreGuard<'_> {
    type Target = Store;
    fn deref(&self) -> &Store { &self.guard }
}
impl DerefMut for StoreGuard<'_> {
    fn deref_mut(&mut self) -> &mut Store {
        self.mutated = true;
        &mut self.guard
    }
}
impl Drop for StoreGuard<'_> {
    fn drop(&mut self) {
        if self.mutated {
            ENTRY_COUNT.store(self.guard.entries.len(), Ordering::Release);
            ACTIVE_ENTRY_COUNT.store(
                self.guard.entries.iter().filter(|e| e.card.state.active()).count(),
                Ordering::Release,
            );
            publish_snapshot(&self.guard);
        }
    }
}
impl TrackedStore {
    fn lock(&self) -> Result<StoreGuard<'_>, PoisonError<StoreGuard<'_>>> {
        match self.0.lock() {
            Ok(guard) => Ok(StoreGuard { guard, mutated: false }),
            Err(poisoned) => Err(PoisonError::new(StoreGuard {
                guard: poisoned.into_inner(),
                mutated: false,
            })),
        }
    }
}
static STORE: LazyLock<TrackedStore> = LazyLock::new(|| TrackedStore(Mutex::new(Store::default())));
pub(super) fn reset(generation: u64, owner: &str) {
    *STORE.lock().unwrap_or_else(|e| e.into_inner()) = Store {
        generation,
        owner: owner.into(),
        ..Default::default()
    };
}
fn apply(entry: &mut Entry, card: Card) -> bool {
    if !entry.card.same_identity(&card)
        || card.revision <= entry.card.revision
        || (!entry.card.state.active() && card.state != entry.card.state)
    {
        return false;
    }
    if entry.card.state == RunState::Stopping && card.state == RunState::Running {
        return false;
    }
    apply_receipts(entry, &card);
    entry.card = card;
    // The Agent's own word on the run replaces what a read said of it.
    entry.told = None;
    true
}
fn apply_receipts(entry: &mut Entry, card: &Card) {
    let mut recovered = false;
    let mut last_acknowledged = false;
    for receipt in card.action_receipts.iter().chain(card.last_action.iter()) {
        if entry.sent_event.as_deref() == Some(&receipt.event_id)
            && entry.sent_owner.as_deref() == Some(&receipt.sender)
        {
            last_acknowledged = true;
            entry.hint = match receipt.outcome.as_str() {
            "accepted" => crate::i18n::tr("The Agent accepted this action."),
            "queued" => crate::i18n::tr("The Agent queued the instruction for the next turn."),
            "rejected" => crate::i18n::tr("The runtime rejected this action."),
            "unsupported" => crate::i18n::tr("The current runtime does not support this action."),
            "in_progress" => crate::i18n::tr("A stop request is already in progress."),
            "busy" => crate::i18n::tr("The action queue is busy. Please submit again shortly."),
            "unavailable" => crate::i18n::tr("This run has ended; the action was not carried out."),
            _ => crate::i18n::tr("The result could not be confirmed. To avoid running it twice, it will not be resent automatically."),
        }
            .into();
        }
        let Some(index) = entry.pending_drafts.iter().position(|draft|
            draft.event == receipt.event_id && draft.owner == receipt.sender
        ) else { continue; };
        match receipt.outcome.as_str() {
            "accepted" | "queued" => { entry.pending_drafts.remove(index); }
            "rejected" | "unsupported" | "busy" | "unavailable" => {
                let draft = entry.pending_drafts.remove(index);
                entry.recovered_drafts.push(draft.text);
                recovered = true;
            }
            _ => {} // Unknown application is never retried or restored as unapplied.
        }
    }
    if recovered {
        restore_next_draft(entry);
        entry.hint = crate::i18n::tr("Some instructions were not carried out; the original text is kept. Copy it to send, or resubmit while the run is active.").into();
    } else if !card.state.active() && entry.sent_event.is_some() && !last_acknowledged {
        entry.hint = ended_unconfirmed().into();
    }
}
/// The hint of a card whose run ended while the reader's action had no
/// receipt (`apply_receipts`).
fn ended_unconfirmed() -> &'static str {
    crate::i18n::tr("The run has ended and the action's result is unconfirmed. Check first; it will not be resent automatically.")
}
/// Whether the card of `entry` holds a receipt of the reader's last action.
fn acknowledged(entry: &Entry) -> bool {
    entry.card.action_receipts.iter().chain(entry.card.last_action.iter()).any(|receipt|
        entry.sent_event.as_deref() == Some(&receipt.event_id)
            && entry.sent_owner.as_deref() == Some(&receipt.sender)
    )
}
fn restore_next_draft(entry: &mut Entry) -> bool {
    if !entry.draft.is_empty() || entry.recovered_drafts.is_empty() { return false; }
    entry.draft = entry.recovered_drafts.remove(0);
    true
}
pub fn restore_draft(key: &str) -> bool {
    if ENTRY_COUNT.load(Ordering::Acquire) == 0 {
        return false;
    }
    STORE.lock().unwrap_or_else(|e| e.into_inner()).entries.iter_mut()
        .find(|entry| entry.key == key).is_some_and(restore_next_draft)
}
/// Called only after the shared observer authenticates the Agent device and
/// verifies the event belongs to this room and this signed-in generation.
pub(super) fn authenticated(
    generation: u64,
    room: &str,
    event: &str,
    agent: &str,
    name: &str,
    content: &Value,
) -> bool {
    let edit = content["m.relates_to"]["rel_type"] == "m.replace";
    let Some(card) = Card::from_content(if edit {
        &content["m.new_content"]
    } else {
        content
    }) else {
        return false;
    };
    if card.room_id != room {
        return false;
    }
    let mut store = STORE.lock().unwrap_or_else(|e| e.into_inner());
    if store.generation != generation {
        return false;
    }
    if edit {
        let Some(target) = content["m.relates_to"]["event_id"].as_str() else {
            return false;
        };
        if let Some(entry) = store
            .entries
            .iter_mut()
            .find(|e| e.key == target && e.agent == agent && e.card.room_id == room)
        {
            return apply(entry, card);
        }
        if store.edits.len() >= 64 {
            store.edits.remove(0);
        }
        store
            .edits
            .push((room.into(), target.into(), agent.into(), card));
        return false;
    }
    if card.state != RunState::Running
        || card.revision != 0
        || store
            .entries
            .iter()
            .any(|e| e.key == event || (e.agent == agent && e.card.id == card.id))
    {
        return false;
    }
    let owner = store.owner.clone();
    let mut entry = Entry {
        key: event.into(),
        agent: agent.into(),
        name: name.into(),
        may_append: card.requester == owner,
        may_stop: card.requester == owner || card.owner == owner,
        card,
        draft: String::new(),
        hint: String::new(),
        sending: false,
        sent_event: None,
        sent_owner: None,
        pending_drafts: Vec::new(),
        recovered_drafts: Vec::new(),
        retry: None,
        told: None,
    };
    let mut edits: Vec<_> = store
        .edits
        .iter()
        .filter(|(r, t, a, _)| r == room && t == event && a == agent)
        .map(|(_, _, _, c)| c.clone())
        .collect();
    edits.sort_by_key(|c| c.revision);
    for card in edits {
        apply(&mut entry, card);
    }
    store
        .edits
        .retain(|(r, t, a, _)| r != room || t != event || a != agent);
    if store.entries.len() >= 256 {
        store.entries.remove(0);
    }
    store.entries.push(entry);
    true
}
/// The run cards shown under the message `event`, running ones first, with
/// what the store keeps of the status of each (`shown_for_event`). A run
/// that completed quietly shows none: its result is the Agent's reply.
pub fn for_event(room: &RoomId, event: &str, include_thread: bool) -> Vec<Entry> {
    shown_for_event(room, event, include_thread, |_| Vec::new())
}
/// The run cards shown under the message `event` of `room`, as `for_event`
/// has them, also those of the runs of its thread when `include_thread`.
/// `rows_of` gives the rows of a message in the newest read of the status
/// that lists it (`resend_offers::shown_rows`): those of the message that
/// started each run, the reply in a thread for the run of a reply. Where
/// they say how a run of the reader's own message ended while its card says
/// it goes on (`told_end`), the store keeps that (`Entry::told`), as a read
/// merged since did (`read_merged`), and the card shows it (`shown_state`),
/// with the hint the Agent's end would give an action of the reader's that
/// has no receipt; the card in the store keeps the Agent's state. Completed
/// runs remain visible only for pending instructions or tool history.
pub fn shown_for_event(
    room: &RoomId,
    event: &str,
    include_thread: bool,
    rows_of: impl Fn(&str) -> Vec<Value>,
) -> Vec<Entry> {
    if ENTRY_COUNT.load(Ordering::Acquire) == 0 {
        return Vec::new();
    }
    let room_str = room.as_str();
    let (has_match, active_events) = with_snapshot(|snap| {
        let direct = snap.by_event.get(room_str).and_then(|m| m.get(event));
        let threaded = if include_thread {
            snap.by_thread_root.get(room_str).and_then(|m| m.get(event))
        } else {
            None
        };
        if direct.is_none() && threaded.is_none() {
            return (false, Vec::new());
        }
        let mut active = Vec::new();
        if ACTIVE_ENTRY_COUNT.load(Ordering::Acquire) != 0 {
            for &idx in direct.into_iter().flatten().chain(threaded.into_iter().flatten()) {
                let entry = &snap.entries[idx];
                if entry.may_append
                    && entry.card.state.active()
                    && !active.iter().any(|ev: &String| ev == &entry.card.event_id)
                {
                    active.push(entry.card.event_id.clone());
                }
            }
        }
        (true, active)
    });
    if !has_match {
        return Vec::new();
    }
    if !active_events.is_empty() {
        let rows: HashMap<String, Vec<Value>> = active_events
            .into_iter()
            .map(|ev| {
                let r = rows_of(ev.as_str());
                (ev, r)
            })
            .collect();
        let needs_write = with_snapshot(|snap| {
            let direct = snap.by_event.get(room_str).and_then(|m| m.get(event));
            let threaded = if include_thread {
                snap.by_thread_root.get(room_str).and_then(|m| m.get(event))
            } else {
                None
            };
            direct
                .into_iter()
                .flatten()
                .chain(threaded.into_iter().flatten())
                .any(|&idx| {
                    let entry = &snap.entries[idx];
                    rows.get(&entry.card.event_id)
                        .and_then(|r| told_end(entry, r))
                        .is_some_and(|end| entry.told != Some(end))
                })
        });
        if needs_write {
            let mut store = STORE.lock().unwrap_or_else(|e| e.into_inner());
            for entry in store.entries.iter_mut().filter(|e| {
                e.card.room_id == room_str
                    && (e.card.event_id == event || (include_thread && e.card.thread_root == event))
            }) {
                if let Some(end) = rows.get(&entry.card.event_id).and_then(|r| told_end(entry, r)) {
                    entry.told = Some(end);
                }
            }
        }
    }
    with_snapshot(|snap| {
        let direct = snap.by_event.get(room_str).and_then(|m| m.get(event));
        let threaded = if include_thread {
            snap.by_thread_root.get(room_str).and_then(|m| m.get(event))
        } else {
            None
        };
        let mut entries = Vec::new();
        for &idx in direct.into_iter().flatten().chain(threaded.into_iter().flatten()) {
            let entry = &snap.entries[idx];
            let mut shown = entry.clone();
            shown.card.state = shown_state(entry);
            if !shown.card.state.active()
                && entry.card.state.active()
                && entry.sent_event.is_some()
                && !acknowledged(entry)
            {
                shown.hint = ended_unconfirmed().into();
            }
            if !shown.completed_without_instructions()
                || shown.card.progress.as_ref().is_some_and(|p| !p.activity.is_empty())
            {
                entries.push(shown);
            }
        }
        entries.sort_by_key(|e| (!e.card.state.active(), e.completed_without_instructions()));
        entries.truncate(3);
        entries
    })
}
/// Keep how the status says each run of the reader's own messages in `room`
/// ended (`told_end`) while its card says it goes on, as the newest read
/// that lists each message has its rows (`resend_offers::shown_rows`): once
/// a read of the room's status is merged, so that a card that is not on
/// screen then keeps it too, also once no read lists its message any more.
pub fn read_merged(room: &str) {
    if ACTIVE_ENTRY_COUNT.load(Ordering::Acquire) == 0 {
        return;
    }
    let events = with_snapshot(|snap| {
        let Some(indices) = snap.by_room.get(room) else {
            return std::collections::BTreeSet::new();
        };
        indices
            .iter()
            .map(|&idx| &snap.entries[idx])
            .filter(|e| e.may_append && e.card.state.active())
            .map(|e| e.card.event_id.clone())
            .collect::<std::collections::BTreeSet<_>>()
    });
    if events.is_empty() {
        return;
    }
    let rows = events
        .into_iter()
        .map(|event| {
            let rows = crate::hagency::resend_offers::shown_rows(room, event.as_str());
            (event, rows)
        })
        .collect::<HashMap<_, _>>();
    let needs_write = with_snapshot(|snap| {
        snap.by_room.get(room).is_some_and(|indices| {
            indices.iter().any(|&idx| {
                let entry = &snap.entries[idx];
                rows.get(&entry.card.event_id)
                    .and_then(|r| told_end(entry, r))
                    .is_some_and(|end| entry.told != Some(end))
            })
        })
    });
    if !needs_write {
        return;
    }
    let mut store = STORE.lock().unwrap_or_else(|e| e.into_inner());
    for entry in store.entries.iter_mut().filter(|e| e.card.room_id == room) {
        if let Some(end) = rows.get(&entry.card.event_id).and_then(|r| told_end(entry, r)) {
            entry.told = Some(end);
        }
    }
}
/// How `rows`, the status rows of the reader's own message that started the
/// run of `entry`, say the run ended, while its card says it goes on: the
/// state the row of the card's Agent implies. The Agent's computer saves the
/// card's end before it reports the run, but publishes it on its own, so a
/// read can say it first; and a computer that is away when the run ends
/// edits the card once it is back, and one that is gone for good, or whose
/// Agent device is revoked first, never does.
///
/// A run that failed (`failed`) failed, or stopped when the card says it is
/// stopping, as its Agent records a stopped run; one whose reply was
/// delivered (`replied`) completed; and one whose outcome is unknown
/// (`unknown`), or whose reply's delivery is (`reply_unknown`), went offline
/// (`Unknown`). A reply that waits for delivery (`reply_pending`) says
/// nothing yet: it reads as delivered or unknown soon after. None of these
/// rows is final: a run whose outcome is unknown can record its result
/// late, and its row then reads as a reply that waits; so the store keeps
/// what a row said (`Entry::told`) until the Agent edits the card.
fn told_end(entry: &Entry, rows: &[Value]) -> Option<RunState> {
    if !entry.may_append || !entry.card.state.active() {
        return None;
    }
    let row = rows.iter()
        .find(|row| crate::hagency::resend_offers::row_agent(row) == Some(entry.agent.as_str()))?;
    match row["state"].as_str()? {
        "failed" if entry.card.state == RunState::Stopping => Some(RunState::Interrupted),
        "failed" => Some(RunState::Failed),
        "replied" => Some(RunState::Completed),
        "unknown" | "reply_unknown" => Some(RunState::Unknown),
        _ => None,
    }
}
/// The state the run card of `entry` shows: the Agent's, as its last edit
/// says it, except where that edit says the run goes on and a read of the
/// status of the reader's message said how it ended (`Entry::told`): then
/// that end, with no input. Nothing is written to the card, and the Agent's
/// next edit replaces it. Only the sender reads that row, so another
/// reader's card says the run goes on until the Agent edits it; and the
/// store forgets it at a restart, so the card then says the run goes on
/// until a read lists the message again.
fn shown_state(entry: &Entry) -> RunState {
    match entry.told {
        Some(end) if entry.card.state.active() => end,
        _ => entry.card.state,
    }
}
pub(crate) fn typing(room: &str, thread: &str) -> Vec<crate::home::agent_typing::Run> {
    if ENTRY_COUNT.load(Ordering::Acquire) == 0 {
        return Vec::new();
    }
    use crate::home::agent_typing::{Run, in_scope};
    with_snapshot(|snap| {
        let Some(indices) = snap.by_room.get(room) else {
            return Vec::new();
        };
        indices
            .iter()
            .map(|&idx| &snap.entries[idx])
            .filter(|e| in_scope(room, thread, &e.card.thread_root, &e.card.event_id))
            .map(|e| Run {
                event: e.card.event_id.clone(),
                agent: e.agent.clone(),
                name: e.name.clone(),
                active: shown_state(e).active(),
            })
            .collect()
    })
}

/// Whether this room's run for the message `event` ended because it was
/// stopped, as its run card says: it stopped, or it is stopping, as the card
/// shows a run that failed then (`told_end`). The Agent's record of such a
/// run is `failed`, which must not read as a failure to the person who sent
/// it.
pub fn stopped(room: &str, event: &str) -> bool {
    if ENTRY_COUNT.load(Ordering::Acquire) == 0 {
        return false;
    }
    with_snapshot(|snap| {
        snap.by_event
            .get(room)
            .and_then(|events| events.get(event))
            .is_some_and(|indices| {
                indices.iter().any(|&idx| {
                    matches!(
                        snap.entries[idx].card.state,
                        RunState::Interrupted | RunState::Stopping
                    )
                })
            })
    })
}
/// Run cards in the store for a test elsewhere, one for each room, message
/// and state of `cards`, until the guard is dropped. The guard holds the
/// lock of the tests that fill the store meanwhile.
#[cfg(test)]
pub(crate) fn test_cards(cards: &[(&str, &str, RunState)]) -> TestCards {
    let serial = super::pending_questions::test_serial();
    let entries = cards.iter().enumerate().map(|(n, (room, event, state))| {
        let card: Card = serde_json::from_value(serde_json::json!({
            "version":1,"id":format!("run_test_{n}"),"dispatchId":"dispatch","executionId":"execution",
            "roomId":room,"eventId":event,"threadRoot":room,"requester":"@requester:test",
            "owner":"@owner:test","runtime":"codex","state":state,"revision":1
        })).unwrap();
        Entry {
            key: format!("$test-card-{n}-{event}"),
            agent: "@_hagency_agt_test:test".into(),
            name: "Agent".into(),
            card,
            draft: String::new(),
            hint: String::new(),
            sending: false,
            may_append: true,
            may_stop: true,
            recovered_drafts: Vec::new(),
            sent_event: None,
            sent_owner: None,
            pending_drafts: Vec::new(),
            retry: None,
            told: None,
        }
    }).collect::<Vec<_>>();
    let keys = entries.iter().map(|e| e.key.clone()).collect();
    STORE.lock().unwrap_or_else(|e| e.into_inner()).entries.extend(entries);
    TestCards { keys, _serial: serial }
}
/// The run cards of `test_cards`, taken out of the store when dropped.
#[cfg(test)]
pub(crate) struct TestCards {
    keys: Vec<String>,
    _serial: tokio::sync::MutexGuard<'static, ()>,
}
#[cfg(test)]
impl Drop for TestCards {
    fn drop(&mut self) {
        STORE.lock().unwrap_or_else(|e| e.into_inner()).entries.retain(|e| !self.keys.contains(&e.key));
    }
}
impl Sent {
    pub fn key(&self) -> &str { &self.request.key }
}

pub fn changed(key: &str) -> super::pending_questions::PendingQuestionsChanged {
    if ENTRY_COUNT.load(Ordering::Acquire) == 0 {
        return super::pending_questions::PendingQuestionsChanged(Default::default());
    }
    with_snapshot(|snap| {
        super::pending_questions::PendingQuestionsChanged(
            snap.by_key
                .get(key)
                .map(|&idx| {
                    let e = &snap.entries[idx];
                    crate::hagency::CardChange::message(
                        &e.card.room_id,
                        &e.card.event_id,
                        &e.card.thread_root,
                    )
                })
                .unwrap_or_default(),
        )
    })
}

pub fn draft(key: &str, value: String) {
    if value.len() > protocol::MAX_INPUT_BYTES {
        return;
    }
    if let Some(entry) = STORE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .entries
        .iter_mut()
        .find(|e| e.key == key)
    {
        entry.draft = value;
    }
}
pub fn request(key: &str, stop: bool) -> Option<Requested> {
    let mut store = STORE.lock().ok()?;
    let generation = store.generation;
    let owner = store.owner.clone();
    let entry = store.entries.iter_mut().find(|e| e.key == key)?;
    if entry.sending || entry.card.state != RunState::Running {
        return None;
    }
    if !stop && entry.pending_drafts.len() + entry.recovered_drafts.len() >= protocol::MAX_ACTION_RECEIPTS {
        entry.hint = crate::i18n::tr("Resolve instructions that are unconfirmed or not carried out first.").into();
        return None;
    }
    // Codex and Claude alike take the text into the running turn.
    let action = if stop {
        Action::Interrupt {}
    } else {
        Action::Steer {
            text: entry.draft.clone(),
        }
    };
    let content = entry.card.action_content(key, &owner, action).ok()?;
    // A failed HTTP send retries this exact transaction. An explicit later
    // action gets a new transaction, even if its text happens to be identical.
    let request = entry
        .retry
        .clone()
        .filter(|r| r.content == content)
        .unwrap_or_else(|| Requested {
            generation,
            key: key.into(),
            owner,
            agent: entry.agent.clone(),
            room: entry.card.room_id.clone(),
            txn: matrix_sdk::ruma::TransactionId::new(),
            kind: protocol::ACTION_EVENT,
            content,
            text: (!stop).then(|| entry.draft.clone()),
        });
    entry.sending = true;
    entry.hint = crate::i18n::tr("Sending…").into();
    Some(request)
}
pub fn sent(value: &Sent) -> bool {
    let mut store = STORE.lock().unwrap_or_else(|e| e.into_inner());
    if store.generation != value.request.generation {
        return false;
    }
    let Some(entry) = store
        .entries
        .iter_mut()
        .find(|e| e.key == value.request.key)
    else {
        return false;
    };
    apply_send_result(entry, value);
    true
}
fn apply_send_result(entry: &mut Entry, value: &Sent) {
    entry.sending = false;
    match &value.result {
        Ok(event) => {
            entry.sent_event = Some(event.clone());
            entry.sent_owner = Some(value.request.owner.clone());
            entry.retry = None;
            entry.hint = crate::i18n::tr("Sent; waiting for the Agent to confirm.").into();
            if let Some(text) = &value.request.text {
                if entry.draft == *text { entry.draft.clear(); }
                if !entry.pending_drafts.iter().any(|draft| draft.event == *event) {
                    entry.pending_drafts.push(PendingDraft {
                        event: event.clone(), owner: value.request.owner.clone(), text: text.clone(),
                    });
                }
            }
            // The terminal card may arrive before the HTTP send response.
            let card = entry.card.clone();
            apply_receipts(entry, &card);
        }
        Err(_) => {
            entry.retry = Some(value.request.clone());
            entry.hint = crate::i18n::tr("Sending was not confirmed; you can retry the same action.").into();
        }
    }
}
pub fn send(request: Requested) {
    let client = crate::sliding_sync::get_client();
    crate::sliding_sync::spawn_async_task(async move {
        let result = tokio::time::timeout(Duration::from_secs(30), async {
            let client = client.ok_or("matrix_sign_in_required")?;
            if client.user_id().map(|u| u.as_str()) != Some(request.owner.as_str()) {
                return Err("matrix_identity_changed");
            }
            let room_id =
                OwnedRoomId::try_from(request.room.as_str()).map_err(|_| "room_unavailable")?;
            let room = client.get_room(&room_id).ok_or("room_unavailable")?;
            if crate::room_encryption::confirmed_state(&room)
                .await
                .map_err(|_| "room_state_unavailable")?
                .is_unknown()
            {
                return Err("room_state_unavailable");
            }
            let agent =
                OwnedUserId::try_from(request.agent.as_str()).map_err(|_| "agent_unavailable")?;
            let _ = tokio::time::timeout(
                Duration::from_secs(10),
                client.encryption().request_user_identity(&agent),
            )
            .await;
            {
                let store = STORE.lock().map_err(|_| "matrix_identity_changed")?;
                if store.generation != request.generation || store.owner != request.owner {
                    return Err("matrix_identity_changed");
                }
                let entry = store
                    .entries
                    .iter()
                    .find(|e| e.key == request.key)
                    .ok_or("run_unavailable")?;
                if entry.card.state != RunState::Running {
                    return Err("run_unavailable");
                }
            }
            room.send_raw(request.kind, request.content.clone())
                .with_transaction_id(&request.txn)
                .await
                .map(|sent| sent.response.event_id.to_string())
                .map_err(|_| "action_send_failed")
        })
        .await
        .unwrap_or(Err("action_send_failed"))
        .map_err(str::to_owned);
        Cx::post_action(Sent { request, result });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn activity_is_optional_bounded_and_outside_the_closed_card() {
        use protocol::{Activity, Progress, MAX_ACTIVITY, MSGTYPE, PROGRESS_KEY};
        let mut card = entry().card;
        card.preview = "\\".repeat(4096);
        let activity = (0..MAX_ACTIVITY).map(|i| Activity::tool("Write",
            &serde_json::json!({"file_path":format!("src/{i}-{}", "\u{1f980}".repeat(80))}), &[])).collect();
        card.progress = Some(Progress { steps: 15, activity, ..Default::default() });
        let mut edit = card.edit_content("$card").unwrap();
        assert!(serde_json::to_vec(&edit).unwrap().len() <= 20 * 1024);
        assert_eq!(edit[PROGRESS_KEY], edit["m.new_content"][PROGRESS_KEY]);
        assert!(edit[MSGTYPE].get("activity").is_none());
        assert!(serde_json::from_value::<Card>(edit[MSGTYPE].clone()).unwrap().progress.is_none());
        let parsed = Card::from_content(&edit).unwrap().progress.unwrap();
        assert!(!parsed.activity.is_empty() && parsed.activity.len() < MAX_ACTIVITY);
        assert_eq!(parsed.activity.last(), card.progress.as_ref().unwrap().activity.last());
        for bad in [
            serde_json::json!([{"summary":"broken\nentry","atSecs":10}]),
            serde_json::json!(vec![parsed.activity[0].clone(); MAX_ACTIVITY + 1]),
        ] {
            edit[PROGRESS_KEY]["activity"] = bad;
            let parsed = Card::from_content(&edit).unwrap().progress.unwrap();
            assert!(parsed.activity.is_empty());
            assert_eq!(parsed.steps, 15);
        }
    }

    #[test]
    fn activity_does_not_displace_controls_or_pending_instructions() {
        let room = matrix_sdk::ruma::room_id!("!activity:test");
        let guard = test_cards(&[
            (room.as_str(), "$request", RunState::Running),
            (room.as_str(), "$request", RunState::Completed),
            (room.as_str(), "$request", RunState::Failed),
            (room.as_str(), "$request", RunState::Running),
        ]);
        {
            let mut store = STORE.lock().unwrap_or_else(|e| e.into_inner());
            let first = store.entries.iter_mut().find(|e| e.key == guard.keys[0]).unwrap();
            let mut update = first.card.clone();
            update.revision += 1;
            update.state = RunState::Completed;
            update.progress = Some(protocol::Progress {
                activity: vec![protocol::Activity::tool("Read", &Value::Null, &[])],
                ..Default::default()
            });
            let edit = update.edit_content("$card").unwrap();
            assert!(apply(first, Card::from_content(&edit["m.new_content"]).unwrap()));
            store.entries.iter_mut().find(|e| e.key == guard.keys[1]).unwrap().draft = "unsent".into();
        }
        let cards = for_event(room, "$request", false);
        assert_eq!(cards.iter().map(|e| &e.key).collect::<Vec<_>>(), [&guard.keys[3], &guard.keys[1], &guard.keys[2]]);
    }

    fn entry() -> Entry {
        let card: Card = serde_json::from_value(serde_json::json!({
            "version":1,"id":"run_fixture","dispatchId":"dispatch","executionId":"execution",
            "roomId":"!room:test","eventId":"$trigger","threadRoot":"!room:test",
            "requester":"@requester:test","owner":"@owner:test","runtime":"codex","state":"running","revision":0
        })).unwrap();
        Entry {
            key: "$card".into(),
            agent: "@_hagency_agt_test:test".into(),
            name: "Agent".into(),
            card,
            draft: "draft survives edits".into(),
            hint: String::new(),
            sending: false,
            may_append: true,
            may_stop: true,
            recovered_drafts: Vec::new(),
            sent_event: Some("$action".into()),
            sent_owner: Some("@requester:test".into()),
            pending_drafts: Vec::new(),
            retry: None,
            told: None,
        }
    }
    /// A read of the status of the reader's message says how a run ended
    /// while its card says it goes on: by the state the row of the card's
    /// Agent implies. The card shows that end until the Agent edits it, and
    /// the store keeps the Agent's state.
    #[test]
    fn a_read_of_the_status_says_how_a_run_ended_until_the_agent_does() {
        let row = |agent: &str, state: &str| serde_json::json!({"eventId":"$trigger","agentMxid":agent,"state":state});
        let agent = "@_hagency_agt_test:test";
        let mut e = entry();
        for (state, running, stopping) in [
            ("failed", RunState::Failed, RunState::Interrupted),
            ("replied", RunState::Completed, RunState::Completed),
            ("unknown", RunState::Unknown, RunState::Unknown),
            ("reply_unknown", RunState::Unknown, RunState::Unknown),
        ] {
            for (card, end) in [(RunState::Running, running), (RunState::Stopping, stopping)] {
                e.card.state = card;
                assert_eq!(told_end(&e, &[row(agent, state)]), Some(end), "{state} {card:?}");
            }
        }
        // Still running or waiting, or a reply that waits for delivery; no
        // row; a row of another Agent.
        e.card.state = RunState::Running;
        for rows in [vec![row(agent, "started")], vec![row(agent, "reply_pending")], vec![row(agent, "pending")],
            vec![], vec![row("@_hagency_agt_other:test", "unknown")]] {
            assert_eq!(told_end(&e, &rows), None, "{rows:?}");
        }
        // Another's message: its sender reads that row, not this reader.
        e.may_append = false;
        assert_eq!(told_end(&e, &[row(agent, "unknown")]), None);
        e.may_append = true;
        // A card the Agent ended says its own end.
        for end in [RunState::Completed, RunState::Failed, RunState::Interrupted, RunState::Unknown] {
            e.card.state = end;
            assert_eq!(told_end(&e, &[row(agent, "unknown")]), None);
            e.told = Some(RunState::Unknown);
            assert_eq!(shown_state(&e), end);
        }
        // What a read said shows while the card says the run goes on; the
        // card keeps the Agent's state.
        e.card.state = RunState::Running;
        e.told = Some(RunState::Unknown);
        assert_eq!(shown_state(&e), RunState::Unknown);
        assert_eq!(e.card.state, RunState::Running);
        e.told = None;
        assert_eq!(shown_state(&e), RunState::Running);
        // The Agent's next edit replaces it: one that says the run goes on,
        // as from a computer that was slow, and one that ends it.
        e.told = Some(RunState::Unknown);
        let mut update = e.card.clone();
        update.revision += 1;
        update.preview = "still working".into();
        assert!(apply(&mut e, update.clone()));
        assert_eq!((e.told, shown_state(&e)), (None, RunState::Running));
        e.told = Some(RunState::Unknown);
        update.revision += 1;
        update.state = RunState::Completed;
        assert!(apply(&mut e, update));
        assert_eq!(shown_state(&e), RunState::Completed);
    }
    /// The run cards of a message and of its thread: each reads the rows of
    /// the message that started its run, and keeps what a read said of its
    /// end once no read lists that message, until the Agent edits it.
    #[test]
    fn a_run_card_keeps_how_a_read_said_its_run_ended() {
        let _guard = super::super::pending_questions::test_serial();
        let row = |state: &str| serde_json::json!({"agentMxid":"@_hagency_agt_test:test","state":state});
        let room = matrix_sdk::ruma::room_id!("!told:test");
        let card = |key: &str, event: &str, own: bool| {
            let mut e = entry();
            (e.key, e.card.event_id, e.card.thread_root) = (key.into(), event.into(), "$told-root".into());
            e.card.room_id = room.as_str().into();
            (e.may_append, e.draft, e.sent_event, e.sent_owner) = (own, String::new(), None, None);
            e
        };
        // The root's run, a reply's run in its thread, another's reply's run,
        // and a reply's run that completed.
        let cards = [card("$told-card-root", "$told-root", true), card("$told-card-reply", "$told-reply", true),
            card("$told-card-other", "$told-other", false), card("$told-card-done", "$told-done", true)];
        STORE.lock().unwrap_or_else(|e| e.into_inner()).entries.extend(cards.iter().cloned());
        let shown = |event: &str, thread: bool, rows: &dyn Fn(&str) -> Vec<Value>| {
            let mut shown = shown_for_event(room, event, thread, rows).into_iter()
                .map(|e| (e.key, e.card.state)).collect::<Vec<_>>();
            shown.sort_by(|a, b| a.0.cmp(&b.0));
            shown
        };
        let listed = |event: &str| match event {
            "$told-root" => vec![row("started")],
            "$told-reply" | "$told-other" => vec![row("unknown")],
            "$told-done" => vec![row("replied")],
            _ => Vec::new(),
        };
        // On the root: each card by the rows of its own message; the run a
        // read said completed shows no card.
        let on_root = vec![
            ("$told-card-other".to_owned(), RunState::Running),
            ("$told-card-reply".to_owned(), RunState::Unknown),
            ("$told-card-root".to_owned(), RunState::Running),
        ];
        assert_eq!(shown("$told-root", true, &listed), on_root);
        assert_eq!(shown("$told-reply", false, &listed), [("$told-card-reply".to_owned(), RunState::Unknown)]);
        // No read lists the messages, as after 16 newer ones: the same.
        assert_eq!(shown("$told-root", true, &|_| Vec::new()), on_root);
        assert_eq!(for_event(room, "$told-reply", false)[0].card.state, RunState::Unknown);
        // A row that no longer says the run ended, as a late result of a run
        // whose outcome was unknown: the same.
        assert_eq!(shown("$told-root", true, &|_| vec![row("reply_pending")]), on_root);
        // The store keeps the Agent's state, and its next edit shows.
        let edit = {
            let mut store = STORE.lock().unwrap_or_else(|e| e.into_inner());
            let reply = store.entries.iter_mut().find(|e| e.key == "$told-card-reply").unwrap();
            assert_eq!(reply.card.state, RunState::Running);
            let mut update = reply.card.clone();
            update.revision += 1;
            update.preview = "back".into();
            apply(reply, update)
        };
        assert!(edit);
        assert_eq!(shown("$told-reply", false, &|_| Vec::new()), [("$told-card-reply".to_owned(), RunState::Running)]);
        STORE.lock().unwrap_or_else(|e| e.into_inner()).entries
            .retain(|entry| cards.iter().all(|card| card.key != entry.key));
    }
    /// A read of the room's status that says how a run of the reader's own
    /// message ended is kept once it is merged, also for a card that is not
    /// drawn then: drawn once no read lists the message, the card shows
    /// that end. An action of the reader's that has no receipt then reads as
    /// unconfirmed, as the Agent's end would have it.
    #[test]
    fn a_read_says_how_a_run_ended_also_for_a_card_not_drawn() {
        use crate::hagency::resend_offers;
        let _turn = resend_offers::test_turn();
        let _guard = super::super::pending_questions::test_serial();
        let room = matrix_sdk::ruma::room_id!("!undrawn:test");
        let mut e = entry();
        (e.key, e.card.event_id, e.card.room_id) = ("$undrawn-card".into(), "$undrawn".into(), room.as_str().into());
        e.hint = crate::i18n::tr("Sent; waiting for the Agent to confirm.").into();
        let waiting = e.hint.clone();
        STORE.lock().unwrap_or_else(|e| e.into_inner()).entries.push(e);
        let read = |state: &str| serde_json::json!({"executions":[{
            "roomId":room.as_str(),"eventId":"$undrawn","agentMxid":"@_hagency_agt_test:test","state":state}]});
        let kept = || STORE.lock().unwrap_or_else(|e| e.into_inner()).entries.iter()
            .find(|e| e.key == "$undrawn-card").map(|e| (e.card.state, e.told));
        let drawn = || {
            let shown = shown_for_event(room, "$undrawn", false, |event| resend_offers::shown_rows(room.as_str(), event));
            (shown[0].card.state, shown[0].hint.clone())
        };
        // A read that says the run goes on: nothing is kept.
        resend_offers::merge_read(resend_offers::TEST_READER, room.as_str(), "", &read("started"));
        assert_eq!(kept(), Some((RunState::Running, None)));
        // One that says its outcome is unknown, merged while the card is
        // not drawn: kept, and the card in the store keeps the Agent's state.
        resend_offers::merge_read(resend_offers::TEST_READER, room.as_str(), "", &read("unknown"));
        assert_eq!(kept(), Some((RunState::Running, Some(RunState::Unknown))));
        // A newer read of the room lists the message no more.
        resend_offers::merge_read(resend_offers::TEST_READER, room.as_str(), "", &serde_json::json!({"executions":[]}));
        assert!(resend_offers::shown_rows(room.as_str(), "$undrawn").is_empty());
        assert_eq!(drawn(), (RunState::Unknown, ended_unconfirmed().to_owned()));
        // An action that has its receipt keeps the hint the store has for it.
        {
            let mut store = STORE.lock().unwrap_or_else(|e| e.into_inner());
            let e = store.entries.iter_mut().find(|e| e.key == "$undrawn-card").unwrap();
            e.card.last_action = Some(protocol::Receipt {
                event_id: "$action".into(), sender: "@requester:test".into(), outcome: "accepted".into(),
            });
        }
        assert_eq!(drawn(), (RunState::Unknown, waiting));
        STORE.lock().unwrap_or_else(|e| e.into_inner()).entries.retain(|e| e.key != "$undrawn-card");
    }
    #[test]
    fn reordered_edits_cannot_change_identity_or_reactivate_a_finished_run() {
        let mut e = entry();
        let mut update = e.card.clone();
        update.revision = 2;
        update.preview = "progress".into();
        assert!(apply(&mut e, update.clone()));
        assert_eq!(e.draft, "draft survives edits");
        update.revision = 1;
        assert!(!apply(&mut e, update.clone()));
        update.revision = 3;
        update.execution_id = "different".into();
        assert!(!apply(&mut e, update));
        let mut update = e.card.clone();
        update.revision = 4;
        update.state = RunState::Stopping;
        assert!(apply(&mut e, update.clone()));
        update.revision = 5;
        update.state = RunState::Running;
        assert!(!apply(&mut e, update.clone()));
        update.state = RunState::Interrupted;
        assert!(apply(&mut e, update.clone()));
        update.revision = 6;
        update.state = RunState::Running;
        assert!(!apply(&mut e, update));
        assert_eq!(e.card.state, RunState::Interrupted);
    }
    #[test]
    fn late_terminal_receipt_recovers_text_without_reopening_or_changing_the_run() {
        let mut e = entry();
        e.draft.clear();
        e.pending_drafts.push(PendingDraft {
            event: "$late".into(), owner: "@requester:test".into(), text: "keep this instruction".into(),
        });
        let mut card = e.card.clone();
        card.state = RunState::Completed;
        card.revision = 1;
        assert!(apply(&mut e, card.clone()));
        card.revision = 2;
        card.action_receipts.push(protocol::Receipt {
            event_id: "$late".into(), sender: "@requester:test".into(), outcome: "unavailable".into(),
        });
        assert!(apply(&mut e, card.clone()));
        assert_eq!(e.draft, "keep this instruction");
        assert_eq!(e.card.state, RunState::Completed);
        assert!(!apply(&mut e, card.clone()), "duplicate revision");
        card.revision = 3;
        card.state = RunState::Interrupted;
        assert!(!apply(&mut e, card.clone()), "the terminal outcome cannot change");
        card.state = RunState::Running;
        assert!(!apply(&mut e, card), "a receipt never reopens the run");
    }

    #[test]
    fn native_ack_changes_only_the_matching_action_and_not_completion() {
        let mut e = entry();
        let mut update = e.card.clone();
        update.revision = 1;
        update.last_action = Some(protocol::Receipt {
            event_id: "$someone-else".into(),
            sender: "@requester:test".into(),
            outcome: "accepted".into(),
        });
        assert!(apply(&mut e, update.clone()));
        assert!(e.hint.is_empty());
        update.revision = 2;
        update.last_action.as_mut().unwrap().event_id = "$action".into();
        assert!(apply(&mut e, update));
        assert_eq!(e.hint, crate::i18n::tr("The Agent accepted this action."));
        assert_eq!(e.card.state, RunState::Running);
    }
    #[test]
    fn terminal_receipt_restores_each_unapplied_draft_and_checks_its_sender() {
        let mut e = entry();
        e.draft.clear();
        for (event, text) in [("$one", "first"), ("$two", "second"), ("$three", "third")] {
            e.pending_drafts.push(PendingDraft {
                event: event.into(), owner: "@requester:test".into(), text: text.into(),
            });
        }
        let mut card = e.card.clone();
        card.revision = 1;
        card.state = RunState::Completed;
        card.action_receipts = [("$one", "@requester:test", "unavailable"),
            ("$two", "@requester:test", "busy"), ("$three", "@other:test", "unavailable")]
            .into_iter().map(|(event, sender, outcome)| protocol::Receipt {
                event_id: event.into(), sender: sender.into(), outcome: outcome.into(),
            }).collect();
        assert!(apply(&mut e, card));
        assert_eq!(e.draft, "first");
        assert_eq!(e.recovered_drafts, ["second"]);
        assert_eq!(e.pending_drafts.len(), 1);
        assert_eq!(e.pending_drafts[0].event, "$three");
        assert!(!restore_next_draft(&mut e), "Do not replace an edited or restored draft");
        e.draft.clear();
        assert!(restore_next_draft(&mut e));
        assert_eq!(e.draft, "second");
    }
    #[test]
    fn completion_before_send_response_keeps_newer_edits_and_recovers_the_sent_text() {
        let mut e = entry();
        e.draft = "newer edit".into();
        e.card.state = RunState::Completed;
        e.card.action_receipts.push(protocol::Receipt {
            event_id: "$action".into(), sender: "@requester:test".into(), outcome: "unavailable".into(),
        });
        let sent = Sent {
            request: Requested {
                generation: 1, key: e.key.clone(), owner: "@requester:test".into(),
                agent: e.agent.clone(), room: e.card.room_id.clone(),
                txn: matrix_sdk::ruma::TransactionId::new(), kind: protocol::ACTION_EVENT,
                content: serde_json::json!({"action":{"kind":"steer","text":"sent text"}}),
                text: Some("sent text".into()),
            },
            result: Ok("$action".into()),
        };
        apply_send_result(&mut e, &sent);
        assert_eq!(e.draft, "newer edit");
        assert_eq!(e.recovered_drafts, ["sent text"]);
        assert!(e.pending_drafts.is_empty());
    }
    #[test]
    fn unknown_application_is_not_restored_as_an_unapplied_draft() {
        let mut e = entry();
        e.draft.clear();
        e.pending_drafts.push(PendingDraft {
            event: "$action".into(), owner: "@requester:test".into(), text: "possibly applied".into(),
        });
        let mut card = e.card.clone();
        card.revision = 1;
        card.state = RunState::Unknown;
        card.action_receipts.push(protocol::Receipt {
            event_id: "$action".into(), sender: "@requester:test".into(), outcome: "unknown".into(),
        });
        assert!(apply(&mut e, card));
        assert!(e.draft.is_empty() && e.recovered_drafts.is_empty());
        assert_eq!(e.pending_drafts.len(), 1);
        assert_eq!(e.unconfirmed_text().as_deref(), Some("possibly applied"));
    }
    #[test]
    fn terminal_without_exact_receipt_exposes_unknown_text_for_both_delivery_orders() {
        for completion_first in [false, true] {
            let mut e = entry();
            e.draft = "an unsent newer edit".into();
            let mut terminal = e.card.clone();
            terminal.revision = 1;
            terminal.state = RunState::Completed;
            if completion_first { assert!(apply(&mut e, terminal.clone())); }
            let sent = Sent {
                request: Requested {
                    generation: 1, key: e.key.clone(), owner: "@requester:test".into(),
                    agent: e.agent.clone(), room: e.card.room_id.clone(),
                    txn: matrix_sdk::ruma::TransactionId::new(), kind: protocol::ACTION_EVENT,
                    content: serde_json::json!({"action":{"kind":"steer","text":"exact sent text"}}),
                    text: Some("exact sent text".into()),
                }, result: Ok("$missing-receipt".into()),
            };
            apply_send_result(&mut e, &sent);
            if !completion_first { assert!(apply(&mut e, terminal.clone())); }
            assert!(e.hint.contains("unconfirmed"));
            assert!(!e.hint.contains("waiting"));
            assert_eq!(e.unconfirmed_text().as_deref(), Some("exact sent text"));
            assert_eq!(e.draft, "an unsent newer edit");
            assert!(e.recovered_drafts.is_empty() && e.retry.is_none());
            terminal.revision = 2;
            terminal.action_receipts.push(protocol::Receipt {
                event_id: "$missing-receipt".into(), sender: "@requester:test".into(), outcome: "accepted".into(),
            });
            assert!(apply(&mut e, terminal));
            assert!(e.unconfirmed_text().is_none());
            assert_eq!(e.draft, "an unsent newer edit");
        }
    }

    /// A stopped run, or one that is stopping, is found by its room and
    /// message; a failed or running one, or another message's, is not.
    #[test]
    fn a_stopped_run_is_found_for_its_own_message_only() {
        let _guard = super::super::pending_questions::test_serial();
        let mut cards = Vec::new();
        for (key, event, state) in [
            ("$card-stopped", "$stopped", RunState::Interrupted),
            ("$card-failed", "$failed", RunState::Failed),
            ("$card-running", "$running", RunState::Running),
            ("$card-stopping", "$stopping", RunState::Stopping),
        ] {
            let mut e = entry();
            (e.key, e.card.event_id, e.card.state) = (key.into(), event.into(), state);
            cards.push(e);
        }
        STORE.lock().unwrap_or_else(|e| e.into_inner()).entries.extend(cards.iter().cloned());
        let found = [
            stopped("!room:test", "$stopped"),
            stopped("!other:test", "$stopped"),
            stopped("!room:test", "$failed"),
            stopped("!room:test", "$running"),
            stopped("!room:test", "$trigger"),
            stopped("!room:test", "$stopping"),
        ];
        STORE.lock().unwrap_or_else(|e| e.into_inner()).entries
            .retain(|entry| cards.iter().all(|card| card.key != entry.key));
        assert_eq!(found, [true, false, false, false, false, true]);
    }

    /// A completed run shows no card under its message: its result is the
    /// Agent's reply. A run that ended otherwise keeps its card, and so does a
    /// completed one that still holds an instruction of the person's.
    #[test]
    fn a_completed_run_stays_visible_for_activity_or_pending_instructions() {
        let _guard = super::super::pending_questions::test_serial();
        let mut cards = Vec::new();
        for (key, event, state) in [
            ("$card-done", "$done", RunState::Completed),
            ("$card-done-noted", "$done-noted", RunState::Completed),
            ("$card-activity", "$activity", RunState::Completed),
            ("$card-done-draft", "$done-draft", RunState::Completed),
            ("$card-done-recovered", "$done-recovered", RunState::Completed),
            ("$card-done-unconfirmed", "$done-unconfirmed", RunState::Completed),
            ("$card-done-sending", "$done-sending", RunState::Completed),
            ("$card-stopped", "$stopped", RunState::Interrupted),
            ("$card-failed", "$failed", RunState::Failed),
            ("$card-unknown", "$unknown", RunState::Unknown),
            ("$card-running", "$running", RunState::Running),
        ] {
            let mut e = entry();
            (e.key, e.card.event_id, e.card.state) = (key.into(), event.into(), state);
            e.draft.clear();
            match event {
                "$done-noted" => e.hint = crate::i18n::tr("The Agent accepted this action.").into(),
                "$activity" => e.card.progress = Some(protocol::Progress {
                    activity: vec![protocol::Activity::tool("Read", &Value::Null, &[])],
                    ..Default::default()
                }),
                "$done-draft" => e.draft = "not sent yet".into(),
                "$done-recovered" => e.recovered_drafts.push("left unexecuted".into()),
                "$done-unconfirmed" => e.pending_drafts.push(PendingDraft {
                    event: "$sent".into(), owner: "@requester:test".into(), text: "maybe applied".into(),
                }),
                "$done-sending" => e.sending = true,
                _ => {}
            }
            cards.push(e);
        }
        STORE.lock().unwrap_or_else(|e| e.into_inner()).entries.extend(cards.iter().cloned());
        let room = matrix_sdk::ruma::room_id!("!room:test");
        let shown = cards.iter().map(|card| for_event(room, &card.card.event_id, true).len()).collect::<Vec<_>>();
        STORE.lock().unwrap_or_else(|e| e.into_inner()).entries
            .retain(|entry| cards.iter().all(|card| card.key != entry.key));
        assert_eq!(shown, [0, 0, 1, 1, 1, 1, 1, 1, 1, 1, 1]);
    }

    #[test]
    fn claude_input_joins_the_running_turn_and_waits_for_its_receipt_like_codex() {
        // The entry below sits in the shared store until `request` has read it.
        let _guard = super::super::pending_questions::test_serial();
        for runtime in ["codex", "claude", "octos"] {
            let mut e = entry();
            e.key = format!("$card-{runtime}");
            e.card.runtime = runtime.into();
            e.draft = "also check the tests".into();
            (e.sent_event, e.sent_owner) = (None, None);
            {
                let mut store = STORE.lock().unwrap_or_else(|e| e.into_inner());
                store.owner = "@requester:test".into();
                store.entries.push(e.clone());
            }
            let request = request(&e.key, false).unwrap();
            STORE.lock().unwrap_or_else(|e| e.into_inner()).entries.retain(|entry| entry.key != e.key);
            // One per-run action bound to this card: not a separate room message.
            assert_eq!(request.kind, protocol::ACTION_EVENT, "{runtime}");
            assert!(matches!(
                e.card.receive(&e.key, "@requester:test", &request.content),
                Some(Action::Steer { text }) if text == "also check the tests"
            ), "{runtime}");
            // Its receipt is awaited, and text the run did not take comes back.
            apply_send_result(&mut e, &Sent { request, result: Ok("$steer".into()) });
            assert_eq!(e.hint, crate::i18n::tr("Sent; waiting for the Agent to confirm."));
            assert!(e.draft.is_empty());
            assert_eq!(e.pending_drafts.len(), 1);
            let mut accepted = e.clone();
            let mut card = e.card.clone();
            card.revision = 1;
            card.action_receipts.push(protocol::Receipt {
                event_id: "$steer".into(), sender: "@requester:test".into(), outcome: "accepted".into(),
            });
            assert!(apply(&mut accepted, card.clone()));
            assert_eq!(accepted.hint, crate::i18n::tr("The Agent accepted this action."));
            assert!(accepted.pending_drafts.is_empty() && accepted.draft.is_empty());
            card.action_receipts[0].outcome = "unavailable".into();
            assert!(apply(&mut e, card));
            assert_eq!(e.draft, "also check the tests", "{runtime}");
            assert!(e.pending_drafts.is_empty());
        }
    }

    #[test]
    fn lock_free_snapshot_reads_do_not_block_on_store_mutex_and_bench_100k() {
        let room = matrix_sdk::ruma::room_id!("!bench-run:test");
        let specs: Vec<(&str, String, RunState)> = (0..16)
            .map(|i| (room.as_str(), format!("$run_{i}"), RunState::Running))
            .collect();
        let borrowed: Vec<(&str, &str, RunState)> = specs
            .iter()
            .map(|(r, e, s)| (*r, e.as_str(), *s))
            .collect();
        let guard = test_cards(&borrowed);

        // Hold `STORE` write lock while calling all UI read APIs: would deadlock if any read locked `STORE`.
        let _held = STORE.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(for_event(room, "$run_3", false).len(), 1);
        assert!(for_event(room, "$miss", true).is_empty());
        assert_eq!(typing(room.as_str(), "").len(), 16);
        assert!(!stopped(room.as_str(), "$run_3"));
        assert!(changed(&guard.keys[0]).0.room.is_some());

        let start = std::time::Instant::now();
        let mut hits = 0usize;
        for i in 0..100_000usize {
            if !for_event(room, if i % 10 == 0 { "$run_3" } else { "$miss" }, true).is_empty() {
                hits += 1;
            }
        }
        let lock_free_elapsed = start.elapsed();
        assert_eq!(hits, 10_000);
        drop(_held);

        let baseline_start = std::time::Instant::now();
        let mut baseline_hits = 0usize;
        for i in 0..100_000usize {
            let ev = if i % 10 == 0 { "$run_3" } else { "$miss" };
            let store = STORE.lock().unwrap_or_else(|e| e.into_inner());
            let found = store
                .entries
                .iter()
                .any(|e| e.card.room_id == room.as_str() && (e.card.event_id == ev || e.card.thread_root == ev));
            if found {
                baseline_hits += 1;
            }
        }
        let baseline_elapsed = baseline_start.elapsed();
        assert_eq!(baseline_hits, 10_000);
        eprintln!(
            "run_controls 100k lookups (16 active runs): before(Mutex+linear)={baseline_elapsed:?} after(lock-free+O(1))={lock_free_elapsed:?}"
        );
        drop(guard);
    }
}
