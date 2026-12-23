//! All state, including opaque pagination tokens, dies with the admitted turn.
use super::*;
use crate::console::owned_runtime::room_tools::{skills, memory};
use hagency_runtime::{
    room_memory::MemoryOperation,
    room_skills::{self, SkillOperation},
    room_tools::{Awareness, RoomOperation},
};

#[derive(Default)]
pub(super) struct Turn {
    dispatch: String,
    requester: String,
    thread: Option<String>,
    pages: HashMap<String, Continuation>,
    serial: u64,
    reactions: HashMap<String, Option<String>>,
}
struct Continuation {
    root: String,
    scope: Option<(String, String)>,
    batch: HistoryBatch,
}
impl<S: HistoryIo> Reader<S> {
    pub(in crate::console) fn bind(&mut self, dispatch: &str, requester: &str, thread: &str) {
        self.extra.dispatch = dispatch.into();
        self.extra.requester = requester.into();
        self.extra.thread =
            (thread.starts_with('$') && thread != self.anchor).then(|| thread.to_owned());
    }
    pub(in crate::console) async fn extra(
        &mut self,
        op: &RoomOperation,
        key: ContextKey<'_>,
    ) -> String {
        let bad = |reason: &str| {
            json!({"error":"invalid_arguments","tool":op.name(),"reason":reason}).to_string()
        };
        if let RoomOperation::Invalid { reason, .. } = op {
            return bad(reason);
        }
        let offline = || json!({"error":"room_tool_unavailable"}).to_string();
        let Some(device) = self.device.admitted_device(&self.room).await else {
            return offline();
        };
        let request = &self.extra.requester;
        let query = match op {
            RoomOperation::Post(hagency_runtime::room_tools::Post::ReactToMessage {
                event_id,
                emoji,
            }) => {
                use sha2::{Digest, Sha256};
                let target = event_id.as_deref().unwrap_or(&self.anchor);
                let txn = format!(
                    "{:x}",
                    Sha256::digest(format!("{}\0{target}\0{emoji}", self.extra.dispatch))
                );
                if let Some(Some(id)) = self.extra.reactions.get(&txn) {
                    return json!({"event_id":id}).to_string();
                }
                if self.extra.reactions.len() >= 3 && !self.extra.reactions.contains_key(&txn) {
                    return json!({"error":"reaction_limit","limit":3}).to_string();
                }
                if !device.message_target(&self.room, target).await {
                    return bad("Use a readable message event_id in this room");
                }
                self.extra.reactions.insert(txn.clone(), None);
                let Ok(id) = device.react(&self.room, target, emoji, &txn).await else {
                    return json!({"error":"reaction_outcome_unknown","reason":"Retry only the same target and emoji"}).to_string();
                };
                self.extra.reactions.insert(txn, Some(id.clone()));
                return json!({"event_id":id}).to_string();
            }
            RoomOperation::Memory(MemoryOperation::List) => {
                return device
                    .memory_room(&self.room)
                    .await
                    .map(|r| memory::list(&r))
                    .unwrap_or_else(|_| offline());
            }
            RoomOperation::Skill(read) => {
                let Ok(room) = device.skill_room(&self.room).await else {
                    return offline();
                };
                let list = skills::current(&room);
                return match read {
                    SkillOperation::Directory { offset } => room_skills::directory(&list, *offset),
                    SkillOperation::Read { name, offset } => {
                        room_skills::render_read(&list, name, *offset)
                    }
                    _ => offline(),
                };
            }
            RoomOperation::Awareness(q) => q,
            _ => return offline(),
        };
        if matches!(
            query,
            Awareness::GetRoomOverview {} | Awareness::ListRoomMembers { .. }
        ) {
            let Ok(mut result) = device.overview(&self.room, request, query).await else {
                return offline();
            };
            if matches!(query, Awareness::GetRoomOverview {}) {
                result["anchor"] = json!({"trigger_event_id":self.anchor,"thread_root":self.extra.thread,"requester_mxid":request});
            }
            return result.to_string();
        }
        let (mut root, cursor, thread) = match query {
            Awareness::ReadEventContext {
                mode,
                event_id,
                cursor,
                ..
            } => (event_id.clone(), cursor.as_ref(), mode == "thread"),
            _ => (None, None, false),
        };
        let scope = key.map(|(t, u)| (t.to_owned(), u.to_owned()));
        let cap = self.remaining(key).min(PAGE_BYTES);
        if cap < 1024 {
            return json!({"error":"context_budget","complete":false}).to_string();
        }
        let mut batch = if let Some(c) = cursor {
            let Some(page) = self.extra.pages.get(c) else {
                return bad("Use the most recent nextCursor for this thread");
            };
            if page.scope != scope || root.as_ref().is_some_and(|r| r != &page.root) {
                return bad("Cursor belongs to another thread");
            }
            root = Some(page.root.clone());
            let page = self.extra.pages.remove(c).unwrap();
            page.batch
        } else {
            if thread {
                root = root.or_else(|| self.extra.thread.clone());
                if root.is_none() {
                    return bad(
                        "No current thread. Provide event_id of a thread root in this room",
                    );
                }
            }
            HistoryBatch {
                events: vec![],
                next: None,
            }
        };
        let root = root.unwrap_or_default();
        if batch.events.is_empty() {
            batch = match device
                .located(&self.room, query, &root, batch.next.as_deref())
                .await
            {
                Ok(v) => v,
                Err(_) => return bad("Use a readable message event_id from this room"),
            };
        }
        let mut result = json!({"messages":[],"complete":false,"untrusted":true});
        let count = batch.events.len().max(1);
        let mut rest = Vec::new();
        // Keep target first when even metadata alone exceeds the response cap.
        if !thread && !root.is_empty() {
            if let Some(i) = batch.events.iter().position(|v| v["eventId"] == root) {
                batch.events.swap(0, i);
            }
        }
        for mut message in batch.events {
            if let Some(body) = message["body"].as_str() {
                let max = if thread {
                    768
                } else {
                    (cap / count).saturating_sub(180).max(64)
                };
                if body.len() > max {
                    message["body"] = body[..body.floor_char_boundary(max)].into();
                    message["truncated"] = true.into();
                }
            }
            self.documents.describe(&mut message);
            if message.to_string().len() + 200 > cap {
                message =
                    json!({"eventId":message["eventId"],"status":"too_large","truncated":true});
            }
            if !rest.is_empty() || result.to_string().len() + message.to_string().len() + 100 > cap
            {
                rest.push(message);
            } else {
                result["messages"].as_array_mut().unwrap().push(message);
            }
        }
        if !thread && !root.is_empty() {
            result["messages"]
                .as_array_mut()
                .unwrap()
                .sort_by_key(|v| v["timestamp"].as_u64());
        }
        if rest.is_empty() && batch.next.is_none() {
            result["complete"] = true.into();
        } else if thread {
            if self.extra.pages.len() >= 8 {
                return bad("Finish an open thread page before starting another");
            }
            self.extra.serial += 1;
            let cursor = format!("thread_{}", self.extra.serial);
            batch.events = rest;
            self.extra
                .pages
                .insert(cursor.clone(), Continuation { root, scope, batch });
            result["nextCursor"] = cursor.into();
        }
        let text = result.to_string();
        self.charge(key, text.len());
        text
    }
}
