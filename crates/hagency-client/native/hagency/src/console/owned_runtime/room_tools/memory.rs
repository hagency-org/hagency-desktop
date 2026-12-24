//! Room memory for one admitted dispatch: the injected block and the two Agent
//! tools. Reads and proposals only. This module has no way to write memory.
//! Encrypted rooms read encrypted timeline entries, filtered by sender power.
use super::{Source, e2ee::MemoryRoom};
use hagency_runtime::room_memory::{self as memory, Entry, MemoryOperation, Storage};
use hagency_runtime::room_memory_timeline::reduce_timeline;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub(super) trait MemoryIo {
    async fn room(&self) -> Result<MemoryRoom, &'static str>;
    async fn post(&self, txn: &str, content: Value) -> Result<String, &'static str>;
    /// (dispatch id, request event id, agent id)
    fn identity(&self) -> (&str, &str, &str);
}
impl MemoryIo for Source {
    async fn room(&self) -> Result<MemoryRoom, &'static str> {
        let room = &self.gate.expected.room_id;
        self.authorize(Some(room)).await?;
        self.device.memory_room(room).await.map_err(|_| "memory_unavailable")
    }
    async fn post(&self, txn: &str, content: Value) -> Result<String, &'static str> {
        let room = &self.gate.expected.room_id;
        self.authorize(Some(room)).await?;
        self.device
            .post_memory_proposal(room, txn, content)
            .await
            .map_err(|_| "memory_propose_failed")
    }
    fn identity(&self) -> (&str, &str, &str) {
        let d = &self.gate.expected;
        (&d.id, &d.event_id, &d.agent_id)
    }
}

/// What an encrypted room's scan could not see: how many events could not be
/// decrypted or authenticated, and whether the scan stopped at a cap.
#[derive(Clone, Copy)]
struct Gaps {
    unreadable: usize,
    truncated: bool,
}

/// Current entries and, for an encrypted room, its [`Gaps`]. State in an
/// encrypted room is never consulted.
fn entries(room: &MemoryRoom) -> (Vec<Entry>, Option<Gaps>) {
    match memory::storage_for(room.encrypted) {
        Storage::State => (memory::reduce(&room.events), None),
        Storage::Timeline => {
            let view = reduce_timeline(&room.scan, &room.levels);
            let gaps = Gaps { unreadable: view.unreadable, truncated: view.truncated };
            (view.entries, Some(gaps))
        }
    }
}

/// The block for the next prompt. Anything unexpected means no block, never a
/// failed turn.
pub(super) async fn block<I: MemoryIo>(io: &I) -> Option<String> {
    let room = io.room().await.ok()?;
    let (list, gaps) = entries(&room);
    with_gaps(memory::render_block(&list), gaps)
}

/// An incomplete encrypted scan says so in the block itself, so the model does
/// not take the entries shown (or their absence) as all of the room's memory.
/// Without entries the note still comes, under the same data-only header.
fn with_gaps(block: Option<String>, gaps: Option<Gaps>) -> Option<String> {
    let Some(gaps) = gaps.filter(|g| g.unreadable > 0 || g.truncated) else { return block };
    let mut note = String::from("\n(Room memory may be incomplete:");
    if gaps.truncated {
        note.push_str(" older room events were not scanned;");
    }
    if gaps.unreadable > 0 {
        note.push_str(&format!(
            " {} room events could not be decrypted or authenticated, and any of them may be an entry;",
            gaps.unreadable
        ));
    }
    note.push_str(" call memory_list for the counts.)");
    Some(block.unwrap_or_else(|| memory::BLOCK_HEADER.to_owned()) + note.as_str())
}

pub(super) async fn handle<I: MemoryIo>(io: &I, operation: &MemoryOperation) -> String {
    let room = match io.room().await {
        Ok(room) => room,
        Err(code) => return json!({"error": code}).to_string(),
    };
    match operation {
        MemoryOperation::List => list(&room),
        MemoryOperation::Propose { text, reason,replaces_id,archive } => {
            let current=entries(&room).0;
            let target=current.iter().find(|e|Some(&e.id)==replaces_id.as_ref());
            if replaces_id.is_some() && target.is_none(){return json!({"error":"invalid_arguments","tool":"memory_propose","reason":"Choose an existing id from memory_list"}).to_string()}
            propose(io,text,reason,target,*archive).await
        }
    }
}

async fn propose<I: MemoryIo>(io: &I, text: &str, reason: &str,target:Option<&Entry>,archive:bool) -> String {
    let (dispatch, event, agent) = io.identity();
    let key=target.map_or_else(||format!("{dispatch}\0{text}"),|e|format!("{dispatch}\0{}\0{}\0{archive}\0{text}",e.id,e.rev));
    let digest = format!("{:x}", Sha256::digest(key));
    let id = target.map_or_else(||format!("mem_{}", &digest[..16]),|e|e.id.clone());
    let mut content = memory::proposal_content(&id, text, reason, event, agent);
    if let Some(entry)=target{
        let p=&mut content[memory::MEMORY_PROPOSAL_KEY];
        p["replaces_id"]=json!(id);
        p["base_rev"]=entry.rev.into();
        p["previous_text"]=json!(entry.text);
        p["action"]=json!(if archive{"archive"}else{"upsert"});
        p["proposal_id"]=json!(format!("mp_{}",&digest[..16]));
        content["body"]=json!(if archive{
            format!("Archive memory: {}\nReason: {reason}", entry.text)
        }else{
            format!("Revise memory: {} -> {text}\nReason: {reason}", entry.text)
        });
    }
    match io.post(&format!("hagency_memory_{}", &digest[..24]), content).await {
        Ok(event_id) => json!({"status":"proposed","entry_id":id,"event_id":event_id,
            "note":"Not saved yet: a person with enough power level must accept the card."})
        .to_string(),
        Err(code) => json!({"error": code}).to_string(),
    }
}

#[cfg(test)]
mod tests;

pub(in crate::console) fn list(room:&MemoryRoom)->String {
    let (list, gaps) = entries(room);
    let notes: Vec<(&str, Value)> = gaps
        .map(|g| vec![("unreadable_events", json!(g.unreadable)), ("scan_truncated", json!(g.truncated))])
        .unwrap_or_default();
    memory::render_list_with(&list, &notes)
}
