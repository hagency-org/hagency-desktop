//! Pure rules of the Memory list and proposal cards: what a change writes and
//! who may write it. No Matrix and no widgets here; the storage format is the
//! backend's (`room_memory`, `room_memory_timeline`), so the list, the cards
//! and the Agents always agree.
use hagency::room_memory::{self, AcceptError, Entry, MEMORY_PROPOSAL_KEY, MEMORY_REASON_BYTES, MEMORY_TEXT_BYTES, PowerLevels, Storage};
use hagency::room_memory_timeline::revision_content;
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// Where a write goes: a state event keyed by the entry id, or a custom
/// timeline event (encrypted rooms).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Delivery {
    State { state_key: String },
    Timeline,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Write {
    pub delivery: Delivery,
    pub content: Value,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WriteError {
    PowerLevel,
    Empty,
    TooLong,
    Missing,
    /// Accept found a different entry under the proposal's id.
    Changed,
    /// Accept found the proposal's id deleted from memory.
    Removed,
}
impl WriteError {
    pub fn message(&self) -> &'static str {
        match self {
            Self::PowerLevel => "You do not have permission to change this room's memory.",
            Self::Empty => "Write something to remember.",
            Self::TooLong => "That note is too long. Keep it under 500 characters.",
            Self::Missing => "That entry is no longer in the room's memory.",
            Self::Changed => "Room memory already has a different version of this entry. Edit it in the Memory list instead.",
            Self::Removed => "This entry was deleted from room memory. Add it again from the Memory list if it is still needed.",
        }
    }
}
impl From<AcceptError> for WriteError {
    fn from(_: AcceptError) -> Self {
        Self::PowerLevel
    }
}

/// One change a person makes to the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Add(String),
    Edit(String),
    Pin(bool),
    Delete,
}

/// Collapses whitespace and control characters, like the reader does.
pub fn tidy(raw: &str) -> String {
    let flat: String = raw.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    flat.split_whitespace().collect::<Vec<_>>().join(" ")
}
fn checked_text(raw: &str) -> Result<String, WriteError> {
    let text = tidy(raw);
    match text.len() {
        0 => Err(WriteError::Empty),
        n if n > MEMORY_TEXT_BYTES => Err(WriteError::TooLong),
        _ => Ok(text),
    }
}

fn delivery(storage: Storage, id: &str) -> Delivery {
    match storage {
        Storage::State => Delivery::State { state_key: id.into() },
        Storage::Timeline => Delivery::Timeline,
    }
}

/// The write for `change` by `me`. `current` is the entry being changed (none
/// for Add), `id` names a new entry. Edit, pin and delete bump `rev`; a delete
/// is empty state content, or a `deleted` revision in an encrypted room.
pub fn plan_write(change: &Change, current: Option<&Entry>, id: &str, me: &str, levels: &PowerLevels, storage: Storage) -> Result<Write, WriteError> {
    let mut entry = match (change, current) {
        (Change::Add(text), _) => Entry { id: id.into(), text: checked_text(text)?, author: me.into(), source_event: None, pinned: false, rev: 0 },
        (_, Some(entry)) => entry.clone(),
        (_, None) => return Err(WriteError::Missing),
    };
    let rev = if matches!(change, Change::Add(_)) { 1 } else { entry.rev + 1 };
    match change {
        Change::Edit(text) => entry.text = checked_text(text)?,
        Change::Pin(pinned) => entry.pinned = *pinned,
        Change::Add(_) | Change::Delete => {}
    }
    let content = room_memory::accept(&entry, me, levels, storage, rev)?;
    entry.rev = rev;
    let content = match (change, storage) {
        (Change::Delete, Storage::State) => json!({}),
        (Change::Delete, Storage::Timeline) => revision_content(&entry, true),
        _ => content,
    };
    Ok(Write { delivery: delivery(storage, &entry.id), content })
}

/// A card an Agent posted: the proposed entry and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proposal {
    pub entry: Entry,
    pub archive:bool,
    pub base_rev:Option<u64>,
    pub previous_text:Option<String>,
    pub card_id:String,
    pub reason: String,
}
/// Parses a message's raw content. `None` means a plain notice.
pub fn parse_proposal(content: &Value) -> Option<Proposal> {
    let entry = room_memory::proposal_from_content(content)?;
    let reason = tidy(content.get(MEMORY_PROPOSAL_KEY)?["reason"].as_str().unwrap_or_default());
    let p=&content[MEMORY_PROPOSAL_KEY];
    let archive=p["action"]=="archive";
    let base_rev=if !p["replaces_id"].is_null(){
        if p["replaces_id"]!=entry.id || reason.is_empty(){return None}
        Some(p["base_rev"].as_u64()?)
    }else{None};
    let previous_text = p["previous_text"]
        .as_str()
        .map(tidy)
        .filter(|s| !s.is_empty() && s.len() <= room_memory::MEMORY_TEXT_BYTES);
    let card_id=if base_rev.is_some(){p["proposal_id"].as_str().filter(|id|!id.is_empty() && id.len()<=64)?.to_owned()}else{entry.id.clone()};
    Some(Proposal { entry,archive,base_rev,previous_text,card_id, reason: reason.chars().take(MEMORY_REASON_BYTES).collect() })
}

/// A proposal from the event that carried it. Only a Hagency Agent on the
/// room's own homeserver may propose, and the author is the event's real
/// sender: the payload's `author` is attacker-controlled text and is ignored.
/// Whether an event may carry a memory proposal, decided without parsing it: its sender
/// is an Agent of the room's own homeserver and its raw JSON names the payload key.
/// The timeline asks this of every visible message on every draw.
pub fn may_carry_proposal(raw: &str, sender: &str, room: &str) -> bool {
    agent_of_room(sender, room) && raw.contains(MEMORY_PROPOSAL_KEY)
}
/// Whether `sender` is an Agent of `room`'s own homeserver, the only sender whose
/// proposal cards (memory or skill) are drawn.
pub fn agent_of_room(sender: &str, room: &str) -> bool {
    hagency::agent_questions::server_name(room).is_some_and(|server| hagency::agent_questions::is_agent_on(sender, server))
}
/// The memory proposal in an event's raw JSON, parsed only when it may carry one.
pub fn proposal_in_raw(raw: &str, sender: &str, room: &str) -> Option<Proposal> {
    if !may_carry_proposal(raw, sender, room) {
        return None;
    }
    let value: Value = serde_json::from_str(raw).ok()?;
    trusted_proposal(&value["content"], sender, room)
}
pub fn trusted_proposal(content: &Value, sender: &str, room: &str) -> Option<Proposal> {
    let server = hagency::agent_questions::server_name(room)?;
    if !hagency::agent_questions::is_agent_on(sender, server) {
        return None;
    }
    let mut proposal = parse_proposal(content)?;
    proposal.entry.author = sender.to_owned();
    Some(proposal)
}

/// Where a proposal's id stands in the room's memory right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    Target {rev:u64,pinned:bool},
    /// Never in memory: Accept adds it.
    Absent,
    /// In memory with the proposed text: accepted already.
    Same,
    /// In memory with other text (edited since, or another entry's id).
    Different,
    /// Was in memory and was deleted.
    Deleted,
}
pub fn standing(proposal: &Proposal, entries: &[Entry], retired: &BTreeSet<String>) -> Standing {
    match entries.iter().find(|e| e.id == proposal.entry.id) {
        Some(entry) if entry.text == proposal.entry.text => Standing::Same,
        Some(entry) if proposal.base_rev==Some(entry.rev)=>Standing::Target{rev:entry.rev,pinned:entry.pinned},
        Some(_) => Standing::Different,
        None if proposal.archive && retired.contains(&proposal.entry.id)=>Standing::Same,
        None if proposal.base_rev.is_some()=>Standing::Deleted,
        None if retired.contains(&proposal.entry.id) => Standing::Deleted,
        None => Standing::Absent,
    }
}
/// Ids that had memory events but are not live now: deleted entries. A card
/// for one of them must not bring it back.
pub fn retired<'a>(seen: impl Iterator<Item = &'a str>, entries: &[Entry]) -> BTreeSet<String> {
    seen.filter(|id| !entries.iter().any(|e| e.id == *id)).map(str::to_owned).collect()
}

/// Accept only the revision observed when the proposal was made.
pub fn accept_plan(proposal: &Proposal, standing: Standing, me: &str, levels: &PowerLevels, storage: Storage) -> Result<Write, WriteError> {
    match standing {
        Standing::Target{rev,pinned} if proposal.base_rev==Some(rev)=>{
            let mut entry=proposal.entry.clone();
            entry.pinned=pinned;
            entry.rev=rev.checked_add(1).ok_or(WriteError::Changed)?;
            let mut content=room_memory::accept(&entry,me,levels,storage,entry.rev)?;
            if proposal.archive{
                content=match storage{
                    Storage::State=>json!({"deleted":true,"rev":entry.rev}),
                    Storage::Timeline=>revision_content(&entry,true)
                };
            }
            return Ok(Write{delivery:delivery(storage,&entry.id),content})
        }
        Standing::Absent if proposal.base_rev.is_none() && !proposal.archive=>{}
        Standing::Target{..}|Standing::Absent=>return Err(WriteError::Changed),
        Standing::Same | Standing::Different => return Err(WriteError::Changed),
        Standing::Deleted => return Err(WriteError::Removed),
    }
    let content = room_memory::accept(&proposal.entry, me, levels, storage, 1)?;
    Ok(Write { delivery: delivery(storage, &proposal.entry.id), content })
}

/// What a proposal card shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CardState {
    Pending,
    Adding,
    Added,
    Dismissed,
    /// Memory holds other text under this id; Accept would overwrite it.
    Changed,
    /// This id was deleted from memory; Accept would bring it back.
    Removed,
    Failed(String),
}
/// Whether Accept is offered. Everyone sees the card; only members who may
/// write memory can accept it.
pub fn can_accept(state: &CardState, can_write: bool) -> bool {
    can_write && matches!(state, CardState::Pending | CardState::Failed(_))
}
pub fn can_dismiss(state: &CardState) -> bool {
    matches!(state, CardState::Pending | CardState::Failed(_) | CardState::Changed | CardState::Removed)
}
/// "Added" only when memory holds the proposed text; a dismissed card stays
/// hidden; a changed or deleted entry is never offered again.
pub fn card_state(standing: Standing, dismissed: bool, working: bool, failure: Option<&str>) -> CardState {
    match (standing, dismissed, working, failure) {
        (Standing::Same, ..) => CardState::Added,
        (_, true, ..) => CardState::Dismissed,
        (_, _, true, _) => CardState::Adding,
        (Standing::Different, ..) => CardState::Changed,
        (Standing::Deleted, ..) => CardState::Removed,
        (_, _, _, Some(message)) => CardState::Failed(message.into()),
        _ => CardState::Pending,
    }
}

/// A new entry id: short, unique, within the 64-byte id limit.
pub fn new_entry_id() -> String {
    format!("m-{}", uuid::Uuid::new_v4().simple())
}
