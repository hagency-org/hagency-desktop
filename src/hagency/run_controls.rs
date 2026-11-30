//! Run cards admitted by the existing authenticated, retrying Matrix card
//! observer. This store owns presentation and sends only the signed-in user's
//! actions; the executor repeats identity, membership and execution checks.
use ::hagency::agent_run_controls::{self as protocol, Action, Card, State as RunState};
use makepad_widgets::Cx;
use matrix_sdk::ruma::{OwnedRoomId, OwnedTransactionId, OwnedUserId, RoomId};
use serde_json::Value;
use std::{
    sync::{LazyLock, Mutex},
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
    /// (`shown_state`).
    pub may_append: bool,
    pub may_stop: bool,
    pub recovered_drafts: Vec<String>,
    sent_event: Option<String>,
    sent_owner: Option<String>,
    pending_drafts: Vec<PendingDraft>,
    retry: Option<Requested>,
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
    /// A run that completed and holds no instruction of the person's: none being
    /// written, sent, retried, unconfirmed or left unexecuted. Its result is the
    /// Agent's reply, so its card has nothing to add. A note on an action the
    /// Agent already answered, such as a stop request, does not keep the card.
    fn completed_quietly(&self) -> bool {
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
static STORE: LazyLock<Mutex<Store>> = LazyLock::new(Default::default);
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
        entry.hint = crate::i18n::tr("The run has ended and the action's result is unconfirmed. Check first; it will not be resent automatically.").into();
    }
}
fn restore_next_draft(entry: &mut Entry) -> bool {
    if !entry.draft.is_empty() || entry.recovered_drafts.is_empty() { return false; }
    entry.draft = entry.recovered_drafts.remove(0);
    true
}
pub fn restore_draft(key: &str) -> bool {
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
/// The run cards shown under the message `event`, running ones first. A run
/// that completed quietly shows none: its result is the Agent's reply.
pub fn for_event(room: &RoomId, event: &str, include_thread: bool) -> Vec<Entry> {
    let store = STORE.lock().unwrap_or_else(|e| e.into_inner());
    let mut entries: Vec<_> = store
        .entries
        .iter()
        .filter(|e| {
            e.card.room_id == room.as_str()
                && (e.card.event_id == event
                    || (include_thread && e.card.thread_root == event))
                && !e.completed_quietly()
        })
        .cloned()
        .collect();
    entries.sort_by_key(|e| !e.card.state.active());
    entries.truncate(3);
    entries
}
/// Whether `row`, the status row of the message that started a run for the
/// run's Agent, says that the run is over: it failed, its reply was
/// delivered or its delivery is unknown, or the run's outcome is unknown,
/// as when its lease lapsed. Each holds for good: a lapsed lease is renewed
/// no more. A reply that waits for delivery (`reply_pending`) is not
/// counted: the Agent's edit that ends the card comes before it, and that
/// row reads as delivered or unknown soon after.
fn run_over(row: &Value) -> bool {
    matches!(row["state"].as_str(), Some("unknown" | "failed" | "replied" | "reply_unknown"))
}
/// The state the run card of `entry` shows: the Agent's, as its last edit
/// says it, except where that edit says the run goes on while the status of
/// the reader's own message that started it says the run is over
/// (`run_over`). `rows` are that message's rows in the newest read that
/// lists it (`resend_offers::shown_rows`). The Agent's computer edits the
/// card when the run ends, also after a lapse once it is back; one that is
/// gone for good, or whose Agent device is revoked first, leaves it running.
/// The card then shows the run as gone offline (`Unknown`), with no input.
/// Nothing is written to the card: a later edit from the Agent that ends
/// the run shows as it says. Only the sender reads that row, so another
/// reader's card says the run goes on until the Agent's computer is back.
pub fn shown_state(entry: &Entry, rows: &[Value]) -> RunState {
    let over = entry.may_append
        && entry.card.state.active()
        && rows.iter().any(|row| {
            crate::hagency::resend_offers::row_agent(row) == Some(entry.agent.as_str()) && run_over(row)
        });
    if over { RunState::Unknown } else { entry.card.state }
}
/// Whether this room's run for the message `event` ended because it was
/// stopped, as its run card says. The Agent's record of such a run is
/// `failed`, which must not read as a failure to the person who sent it.
pub fn stopped(room: &str, event: &str) -> bool {
    STORE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .entries
        .iter()
        .any(|e| e.card.room_id == room && e.card.event_id == event && e.card.state == RunState::Interrupted)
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
        }
    }
    /// A card that says the run goes on shows it as gone offline when the
    /// status of the reader's own message says the run is over for the
    /// card's Agent; the Agent's edit that ends it shows as it says, and the
    /// card keeps the Agent's state.
    #[test]
    fn a_run_whose_status_says_it_is_over_shows_as_gone_offline() {
        let row = |agent: &str, state: &str| serde_json::json!({"eventId":"$trigger","agentMxid":agent,"state":state});
        let agent = "@_hagency_agt_test:test";
        let mut e = entry();
        // Over, or its outcome unknown: the lease lapsed, the run failed, or
        // its reply was delivered or its delivery is unknown.
        for state in ["unknown", "failed", "replied", "reply_unknown"] {
            for card in [RunState::Running, RunState::Stopping] {
                e.card.state = card;
                assert_eq!(shown_state(&e, &[row(agent, state)]), RunState::Unknown, "{state}");
            }
        }
        // Still running or waiting, or a reply that waits for delivery; no
        // row; a row of another Agent.
        e.card.state = RunState::Running;
        for rows in [vec![row(agent, "started")], vec![row(agent, "reply_pending")], vec![row(agent, "pending")],
            vec![], vec![row("@_hagency_agt_other:test", "unknown")]] {
            assert_eq!(shown_state(&e, &rows), RunState::Running, "{rows:?}");
        }
        // Another's message: its sender reads that row, not this reader.
        e.may_append = false;
        assert_eq!(shown_state(&e, &[row(agent, "unknown")]), RunState::Running);
        e.may_append = true;
        // The lease lapsed while the Agent's computer was slow; it comes back
        // and ends the run: its edit shows, whatever the status says.
        for end in [RunState::Completed, RunState::Failed, RunState::Interrupted, RunState::Unknown] {
            let mut update = e.card.clone();
            update.revision += 1;
            update.state = end;
            let mut later = e.clone();
            assert!(apply(&mut later, update));
            assert_eq!(shown_state(&later, &[row(agent, "unknown")]), end);
        }
        // Nothing is written: the card keeps the Agent's state, and a status
        // that no longer says the run is over shows it as the Agent says.
        assert_eq!(shown_state(&e, &[row(agent, "unknown")]), RunState::Unknown);
        assert_eq!(e.card.state, RunState::Running);
        assert_eq!(shown_state(&e, &[row(agent, "started")]), RunState::Running);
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

    /// A stopped run is found by its room and message; a failed or running
    /// one, or another message's, is not.
    #[test]
    fn a_stopped_run_is_found_for_its_own_message_only() {
        let _guard = super::super::pending_questions::test_serial();
        let mut cards = Vec::new();
        for (key, event, state) in [
            ("$card-stopped", "$stopped", RunState::Interrupted),
            ("$card-failed", "$failed", RunState::Failed),
            ("$card-running", "$running", RunState::Running),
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
        ];
        STORE.lock().unwrap_or_else(|e| e.into_inner()).entries
            .retain(|entry| cards.iter().all(|card| card.key != entry.key));
        assert_eq!(found, [true, false, false, false, false]);
    }

    /// A completed run shows no card under its message: its result is the
    /// Agent's reply. A run that ended otherwise keeps its card, and so does a
    /// completed one that still holds an instruction of the person's.
    #[test]
    fn a_completed_run_shows_no_card_unless_it_still_holds_an_instruction() {
        let _guard = super::super::pending_questions::test_serial();
        let mut cards = Vec::new();
        for (key, event, state) in [
            ("$card-done", "$done", RunState::Completed),
            ("$card-done-noted", "$done-noted", RunState::Completed),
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
        assert_eq!(shown, [0, 0, 1, 1, 1, 1, 1, 1, 1, 1]);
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
}
