//! Account-isolated, encrypted, persistent full-text message search engine.
//!
//! Architecture:
//! - **Single-pass zero-DOM event parsing**: extracts `event_id`, `sender`,
//!   `origin_server_ts`, `type`, `redacts`, `m.replace` relations and
//!   `RoomMessageEventContent` directly from raw Matrix JSON via borrowed
//!   `&serde_json::value::RawValue`, avoiding `serde_json::Value` DOM trees
//!   and `body.clone()`.
//! - **Pre-normalized, zero-clone in-memory query engine**: precomputes each
//!   message's effective content (resolving latest authorized non-redacted edit)
//!   and lowercase search haystack once on ingest/edit, paired with a sorted
//!   character-bigram + non-ASCII/CJK inverted index for sub-millisecond
//!   single-room and cross-room multi-keyword queries.
//! - **Encrypted SQLite WAL persistence + blinded-token FTS5**: all message
//!   content, sender names, room names, and IDs are authenticated-encrypted at
//!   rest with `matrix_sdk_store_encryption::StoreCipher` (XChaCha20Poly1305)
//!   keyed per account via an owner-only private key in `app_data_dir`, while
//!   SQLite FTS5 indexes only keyed-MAC blinded tokens. Redactions immediately
//!   erase both ciphertext and blinded tokens from disk and RAM.

use std::{
    borrow::Cow,
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock, Mutex, RwLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, anyhow};
use matrix_sdk::deserialized_responses::TimelineEvent;
use matrix_sdk_store_encryption::{EncryptedValue, StoreCipher};
use rand::{RngCore, rngs::OsRng};
use ruma::{
    EventId, OwnedEventId, OwnedRoomId, OwnedUserId, RoomId, UserId,
    events::room::message::{MessageType, Relation, RoomMessageEventContent},
};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use zeroize::Zeroizing;

const SCHEMA_VERSION: u32 = 1;
const KEY_DOMAIN: &str = "hagency-desktop message search index key v1";
const DB_FILE_NAME: &str = "message_search_index.sqlite3";
const KEY_FILE_NAME: &str = "search_index.key";
const MAX_BLINDED_TOKENS_PER_DOC: usize = 256;

const RECORD_KIND_MESSAGE: i64 = 1;
const RECORD_KIND_EDIT: i64 = 2;
const RECORD_KIND_REDACTION: i64 = 3;
const RECORD_KIND_REDACTED_SELF: i64 = 4;
const RECORD_KIND_LOCKED: i64 = 5;

/// Media / message category filter shared between the search engine and UI.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HistoryFilter {
    #[default]
    Messages,
    Media,
    Files,
    Audio,
}

/// Scope of a message history search.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SearchScope {
    #[default]
    CurrentRoom,
    AllRooms,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MessageKind {
    Image,
    Video,
    File,
    Audio,
    Other,
}

impl MessageKind {
    fn from_content(content: &MessageType) -> Self {
        match content {
            MessageType::Image(_) => Self::Image,
            MessageType::Video(_) => Self::Video,
            MessageType::File(_) => Self::File,
            MessageType::Audio(_) => Self::Audio,
            _ => Self::Other,
        }
    }

    #[inline]
    fn matches(self, filter: HistoryFilter) -> bool {
        match filter {
            HistoryFilter::Messages => true,
            HistoryFilter::Media => matches!(self, Self::Image | Self::Video),
            HistoryFilter::Files => matches!(self, Self::File),
            HistoryFilter::Audio => matches!(self, Self::Audio),
        }
    }
}

/// Materialized hit returned only for messages that matched a query.
#[derive(Clone, Debug)]
pub struct SearchHit {
    pub room_id: OwnedRoomId,
    pub room_name: String,
    pub id: OwnedEventId,
    pub sender: OwnedUserId,
    pub thread_reply: bool,
    pub name: String,
    pub timestamp: u64,
    pub content: MessageType,
}

/// Summary statistics for the current search scope.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScopeStats {
    pub searched_messages: usize,
    pub locked_messages: usize,
    pub room_count: usize,
}

/// Persisted per-room pagination state.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomPaginationState {
    pub room_id: Option<OwnedRoomId>,
    pub room_name: String,
    pub cursor: Option<String>,
    pub exhausted: bool,
}

/// Result of parsing a single Matrix timeline event in one pass without DOM allocation.
#[derive(Debug)]
pub enum ParsedEvent {
    Locked {
        event_id: OwnedEventId,
    },
    RedactedSelf {
        event_id: OwnedEventId,
    },
    Redaction {
        event_id: OwnedEventId,
        target: OwnedEventId,
    },
    Message {
        event_id: OwnedEventId,
        sender: OwnedUserId,
        timestamp: u64,
        thread_reply: bool,
        content: MessageType,
    },
    Edit {
        event_id: OwnedEventId,
        target: OwnedEventId,
        sender: OwnedUserId,
        timestamp: u64,
        content: MessageType,
    },
    Ignored {
        event_id: OwnedEventId,
    },
}

#[derive(Deserialize)]
struct RawTimelineEnvelope<'a> {
    #[serde(rename = "type")]
    event_type: Option<Cow<'a, str>>,
    event_id: Option<Cow<'a, str>>,
    sender: Option<Cow<'a, str>>,
    origin_server_ts: Option<u64>,
    redacts: Option<Cow<'a, str>>,
    #[serde(borrow)]
    content: Option<&'a RawValue>,
    #[serde(borrow)]
    unsigned: Option<RawUnsigned<'a>>,
}

#[derive(Deserialize)]
struct RawUnsigned<'a> {
    #[serde(borrow)]
    redacted_because: Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct RawRedactionContent<'a> {
    redacts: Option<Cow<'a, str>>,
}

#[derive(Deserialize)]
struct RawMessageHeader<'a> {
    #[serde(rename = "m.relates_to")]
    relates_to: Option<RawRelatesTo<'a>>,
    #[serde(rename = "m.new_content", borrow)]
    new_content: Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct RawRelatesTo<'a> {
    rel_type: Option<Cow<'a, str>>,
    event_id: Option<Cow<'a, str>>,
}

/// Single-pass, zero-`serde_json::Value` event parser.
///
/// Checks `unsigned.redacted_because` before `already_seen(&event_id, locked)`
/// so an already-indexed event that is later seen with an in-place redaction
/// still transitions to [`ParsedEvent::RedactedSelf`]. Duplicate non-redacted
/// events skip `content` parsing for near-zero rescan overhead.
pub fn parse_raw_event_json(
    raw_json: &str,
    locked: bool,
    already_seen: impl FnOnce(&EventId, bool) -> bool,
) -> Option<ParsedEvent> {
    let envelope: RawTimelineEnvelope<'_> = serde_json::from_str(raw_json).ok()?;
    let event_id = OwnedEventId::try_from(envelope.event_id?.as_ref()).ok()?;
    if envelope
        .unsigned
        .as_ref()
        .and_then(|u| u.redacted_because)
        .is_some()
    {
        return Some(ParsedEvent::RedactedSelf { event_id });
    }
    if already_seen(&event_id, locked) {
        return None;
    }
    if locked {
        return Some(ParsedEvent::Locked { event_id });
    }
    match envelope.event_type.as_deref() {
        Some("m.room.redaction") => {
            let target = envelope
                .redacts
                .as_deref()
                .and_then(|s| OwnedEventId::try_from(s).ok())
                .or_else(|| {
                    let raw = envelope.content?.get();
                    let content: RawRedactionContent<'_> = serde_json::from_str(raw).ok()?;
                    OwnedEventId::try_from(content.redacts?.as_ref()).ok()
                });
            Some(match target {
                Some(target) => ParsedEvent::Redaction { event_id, target },
                None => ParsedEvent::Ignored { event_id },
            })
        }
        Some("m.room.message") => {
            let Some(sender) = envelope
                .sender
                .as_deref()
                .and_then(|s| OwnedUserId::try_from(s).ok())
            else {
                return Some(ParsedEvent::Ignored { event_id });
            };
            let Some(timestamp) = envelope.origin_server_ts else {
                return Some(ParsedEvent::Ignored { event_id });
            };
            let Some(content_raw) = envelope.content.map(RawValue::get) else {
                return Some(ParsedEvent::Ignored { event_id });
            };
            let header: RawMessageHeader<'_> = match serde_json::from_str(content_raw) {
                Ok(h) => h,
                Err(_) => return Some(ParsedEvent::Ignored { event_id }),
            };
            let replacement_target = header
                .relates_to
                .as_ref()
                .filter(|rel| rel.rel_type.as_deref() == Some("m.replace"))
                .and_then(|rel| rel.event_id.as_deref())
                .and_then(|id| OwnedEventId::try_from(id).ok());

            if let Some(target) = replacement_target {
                let Some(new_raw) = header.new_content.map(RawValue::get) else {
                    return Some(ParsedEvent::Ignored { event_id });
                };
                let Ok(content) = serde_json::from_str::<RoomMessageEventContent>(new_raw) else {
                    return Some(ParsedEvent::Ignored { event_id });
                };
                Some(ParsedEvent::Edit {
                    event_id,
                    target,
                    sender,
                    timestamp,
                    content: content.msgtype,
                })
            } else {
                let Ok(content) = serde_json::from_str::<RoomMessageEventContent>(content_raw)
                else {
                    return Some(ParsedEvent::Ignored { event_id });
                };
                let thread_reply = matches!(content.relates_to, Some(Relation::Thread(_)));
                Some(ParsedEvent::Message {
                    event_id,
                    sender,
                    timestamp,
                    thread_reply,
                    content: content.msgtype,
                })
            }
        }
        _ => Some(ParsedEvent::Ignored { event_id }),
    }
}

/// Extract attachment filename from a [`MessageType`] without allocating.
#[inline]
pub fn message_filename(content: &MessageType) -> Option<&str> {
    match content {
        MessageType::Image(m) => Some(m.filename()),
        MessageType::Video(m) => Some(m.filename()),
        MessageType::File(m) => Some(m.filename()),
        MessageType::Audio(m) => Some(m.filename()),
        _ => None,
    }
}

#[inline]
fn bigram_key(a: char, b: char) -> u64 {
    ((a as u64) << 32) | (b as u64)
}

fn push_lowercase(out: &mut String, s: &str) {
    for ch in s.chars() {
        if ch.is_ascii() {
            out.push(ch.to_ascii_lowercase());
        } else {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
        }
    }
}

fn build_haystack_lower(content: &MessageType, sender_name: &str) -> String {
    let body = content.body();
    let filename = message_filename(content);
    let mut out = String::with_capacity(
        body.len() + sender_name.len() + filename.map_or(0, str::len) + 2,
    );
    push_lowercase(&mut out, body);
    out.push('\0');
    push_lowercase(&mut out, sender_name);
    if let Some(fname) = filename {
        out.push('\0');
        push_lowercase(&mut out, fname);
    }
    out
}

#[inline]
fn insert_sorted_unique(list: &mut Vec<u32>, doc_id: u32) {
    match list.last() {
        None => list.push(doc_id),
        Some(&last) if doc_id > last => list.push(doc_id),
        Some(&last) if doc_id == last => {}
        Some(_) => {
            if let Err(pos) = list.binary_search(&doc_id) {
                list.insert(pos, doc_id);
            }
        }
    }
}

fn intersect_sorted(a: &[u32], b: &[u32]) -> Vec<u32> {
    let mut out = Vec::with_capacity(a.len().min(b.len()));
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                out.push(a[i]);
                i += 1;
                j += 1;
            }
        }
    }
    out
}

#[derive(Debug)]
struct IndexedMessage {
    room_id: OwnedRoomId,
    room_name: String,
    id: OwnedEventId,
    sender: OwnedUserId,
    sender_name: String,
    timestamp: u64,
    thread_reply: bool,
    original_content: MessageType,
    effective_content: MessageType,
    effective_kind: MessageKind,
    haystack_lower: String,
    redacted: bool,
}

#[derive(Clone, Debug)]
struct StoredEdit {
    id: OwnedEventId,
    sender: OwnedUserId,
    timestamp: u64,
    content: MessageType,
}

#[derive(Debug)]
struct RoomBucket {
    room_name: String,
    cursor: Option<String>,
    exhausted: bool,
    seen: FxHashSet<OwnedEventId>,
    locked_events: FxHashSet<OwnedEventId>,
    doc_ids: Vec<u32>,
}

impl RoomBucket {
    fn new(room_name: String) -> Self {
        Self {
            room_name,
            cursor: None,
            exhausted: false,
            seen: FxHashSet::default(),
            locked_events: FxHashSet::default(),
            doc_ids: Vec::new(),
        }
    }
}

/// Delta generated by an in-memory ingestion batch, ready to be persisted in
/// one encrypted SQLite transaction.
#[derive(Default)]
pub struct PersistDelta {
    room_updates: Vec<PersistedRoomMeta>,
    records: Vec<PersistedRecord>,
    redacted_targets: Vec<(OwnedRoomId, OwnedEventId)>,
    fts_updates: Vec<(OwnedRoomId, OwnedEventId, String)>,
}

impl PersistDelta {
    pub fn is_empty(&self) -> bool {
        self.room_updates.is_empty()
            && self.records.is_empty()
            && self.redacted_targets.is_empty()
            && self.fts_updates.is_empty()
    }
}

/// High-speed in-memory multi-room search index with pre-normalized haystacks,
/// pre-resolved effective edits, and a sorted bigram + CJK inverted index.
#[derive(Default)]
pub struct AccountSearchIndex {
    docs: Vec<IndexedMessage>,
    doc_by_key: FxHashMap<(OwnedRoomId, OwnedEventId), u32>,
    edits: FxHashMap<(OwnedRoomId, OwnedEventId), Vec<StoredEdit>>,
    redacted: FxHashMap<OwnedRoomId, FxHashSet<OwnedEventId>>,
    rooms: FxHashMap<OwnedRoomId, RoomBucket>,
    bigrams: FxHashMap<u64, Vec<u32>>,
    non_ascii_chars: FxHashMap<char, Vec<u32>>,
}

impl AccountSearchIndex {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn ensure_room(&mut self, room_id: &OwnedRoomId, room_name: &str) {
        if let Some(bucket) = self.rooms.get_mut(room_id) {
            if !room_name.is_empty() && bucket.room_name != room_name {
                bucket.room_name = room_name.to_owned();
                for &doc_id in &bucket.doc_ids {
                    if let Some(doc) = self.docs.get_mut(doc_id as usize) {
                        doc.room_name = bucket.room_name.clone();
                    }
                }
            }
        } else {
            self.rooms
                .insert(room_id.clone(), RoomBucket::new(room_name.to_owned()));
        }
    }

    pub fn room_pagination(&self, room_id: &RoomId) -> RoomPaginationState {
        self.rooms
            .get(room_id)
            .map(|b| RoomPaginationState {
                room_id: Some(room_id.to_owned()),
                room_name: b.room_name.clone(),
                cursor: b.cursor.clone(),
                exhausted: b.exhausted,
            })
            .unwrap_or_else(|| RoomPaginationState {
                room_id: Some(room_id.to_owned()),
                room_name: String::new(),
                cursor: None,
                exhausted: false,
            })
    }

    pub fn update_room_pagination(
        &mut self,
        room_id: &OwnedRoomId,
        room_name: &str,
        cursor: Option<String>,
        exhausted: bool,
        preserve_deeper_cursor: bool,
        delta: Option<&mut PersistDelta>,
    ) {
        self.ensure_room(room_id, room_name);
        let bucket = self
            .rooms
            .get_mut(room_id)
            .expect("room bucket ensured above");
        let mut changed = false;
        if !preserve_deeper_cursor || (bucket.cursor.is_none() && !bucket.exhausted) {
            if bucket.cursor != cursor {
                bucket.cursor = cursor;
                changed = true;
            }
            if bucket.exhausted != exhausted {
                bucket.exhausted = exhausted;
                changed = true;
            }
        }
        if let Some(delta) = delta {
            if changed || !room_name.is_empty() {
                delta.room_updates.push(PersistedRoomMeta {
                    room_id: room_id.clone(),
                    room_name: bucket.room_name.clone(),
                    cursor: bucket.cursor.clone(),
                    exhausted: bucket.exhausted,
                });
            }
        }
    }

    pub fn stats(&self, scope: SearchScope, room_id: Option<&RoomId>) -> ScopeStats {
        match scope {
            SearchScope::CurrentRoom => {
                let Some(room_id) = room_id else {
                    return ScopeStats::default();
                };
                let Some(bucket) = self.rooms.get(room_id) else {
                    return ScopeStats::default();
                };
                ScopeStats {
                    searched_messages: bucket.doc_ids.len(),
                    locked_messages: bucket.locked_events.len(),
                    room_count: 1,
                }
            }
            SearchScope::AllRooms => {
                let locked_messages = self.rooms.values().map(|b| b.locked_events.len()).sum();
                ScopeStats {
                    searched_messages: self.docs.len(),
                    locked_messages,
                    room_count: self.rooms.len(),
                }
            }
        }
    }

    pub fn seen_count(&self, room_id: &RoomId) -> usize {
        self.rooms.get(room_id).map_or(0, |b| b.seen.len())
    }

    pub fn is_event_redacted(&self, room_id: &RoomId, event_id: &EventId) -> bool {
        self.redacted
            .get(room_id)
            .is_some_and(|set| set.contains(event_id))
    }

    pub fn is_event_seen(&self, room_id: &RoomId, event_id: &EventId, locked: bool) -> bool {
        let Some(bucket) = self.rooms.get(room_id) else {
            return false;
        };
        if !bucket.seen.contains(event_id) {
            return false;
        }
        // Allow a previously undecryptable (UTD) event to be re-indexed once room keys arrive.
        if !locked && bucket.locked_events.contains(event_id) {
            return false;
        }
        true
    }

    /// Insert a Matrix SDK `TimelineEvent` using the single-pass zero-DOM parser.
    pub fn insert_timeline_event(
        &mut self,
        room_id: &OwnedRoomId,
        room_name: &str,
        event: &TimelineEvent,
        names: &BTreeMap<OwnedUserId, String>,
        delta: Option<&mut PersistDelta>,
    ) -> bool {
        self.insert_raw_json(
            room_id,
            room_name,
            event.kind.raw().json().get(),
            event.kind.is_utd(),
            names,
            delta,
        )
    }

    /// Insert a raw Matrix JSON event string using the single-pass zero-DOM parser.
    pub fn insert_raw_json(
        &mut self,
        room_id: &OwnedRoomId,
        room_name: &str,
        raw_json: &str,
        locked: bool,
        names: &BTreeMap<OwnedUserId, String>,
        delta: Option<&mut PersistDelta>,
    ) -> bool {
        let parsed = parse_raw_event_json(raw_json, locked, |event_id, is_locked| {
            self.is_event_seen(room_id, event_id, is_locked)
        });
        let Some(parsed) = parsed else {
            return false;
        };
        if let ParsedEvent::RedactedSelf { ref event_id } = parsed {
            if self.is_event_redacted(room_id, event_id)
                && self
                    .rooms
                    .get(room_id)
                    .is_some_and(|b| b.seen.contains(event_id))
            {
                return false;
            }
        }
        self.apply_parsed_event(room_id, room_name, parsed, names, delta);
        true
    }

    pub fn apply_parsed_event(
        &mut self,
        room_id: &OwnedRoomId,
        room_name: &str,
        parsed: ParsedEvent,
        names: &BTreeMap<OwnedUserId, String>,
        mut delta: Option<&mut PersistDelta>,
    ) {
        self.ensure_room(room_id, room_name);
        let resolved_room_name = self
            .rooms
            .get(room_id)
            .map(|b| b.room_name.clone())
            .unwrap_or_else(|| room_name.to_owned());

        match parsed {
            ParsedEvent::Ignored { event_id } => {
                if let Some(bucket) = self.rooms.get_mut(room_id) {
                    bucket.seen.insert(event_id);
                }
            }
            ParsedEvent::Locked { event_id } => {
                if let Some(bucket) = self.rooms.get_mut(room_id) {
                    bucket.seen.insert(event_id.clone());
                    bucket.locked_events.insert(event_id.clone());
                }
                if let Some(delta) = delta.as_deref_mut() {
                    delta.records.push(PersistedRecord::Locked {
                        room_id: room_id.clone(),
                        event_id,
                    });
                }
            }
            ParsedEvent::RedactedSelf { event_id } => {
                if let Some(bucket) = self.rooms.get_mut(room_id) {
                    bucket.seen.insert(event_id.clone());
                    bucket.locked_events.remove(&event_id);
                }
                self.mark_redacted(room_id, &event_id, delta.as_deref_mut());
                if let Some(delta) = delta.as_deref_mut() {
                    delta.records.push(PersistedRecord::RedactedSelf {
                        room_id: room_id.clone(),
                        event_id,
                    });
                }
            }
            ParsedEvent::Redaction { event_id, target } => {
                if let Some(bucket) = self.rooms.get_mut(room_id) {
                    bucket.seen.insert(event_id.clone());
                    bucket.locked_events.remove(&event_id);
                }
                self.mark_redacted(room_id, &target, delta.as_deref_mut());
                if let Some(delta) = delta.as_deref_mut() {
                    delta.records.push(PersistedRecord::Redaction {
                        room_id: room_id.clone(),
                        event_id,
                        target_event_id: target,
                    });
                }
            }
            ParsedEvent::Message {
                event_id,
                sender,
                timestamp,
                thread_reply,
                content,
            } => {
                if let Some(bucket) = self.rooms.get_mut(room_id) {
                    bucket.seen.insert(event_id.clone());
                    bucket.locked_events.remove(&event_id);
                }
                let sender_name = names
                    .get(&sender)
                    .cloned()
                    .unwrap_or_else(|| sender.to_string());
                let is_redacted = self
                    .redacted
                    .get(room_id)
                    .is_some_and(|set| set.contains(&event_id));
                if let Some(delta) = delta.as_deref_mut() {
                    if !is_redacted {
                        if let Ok(content_json) = serde_json::to_string(&content) {
                            delta.records.push(PersistedRecord::Message {
                                room_id: room_id.clone(),
                                event_id: event_id.clone(),
                                sender: sender.clone(),
                                sender_name: sender_name.clone(),
                                timestamp,
                                thread_reply,
                                content_json,
                            });
                        }
                    }
                }
                self.upsert_message(
                    room_id.clone(),
                    resolved_room_name,
                    event_id,
                    sender,
                    sender_name,
                    timestamp,
                    thread_reply,
                    content,
                    delta.as_deref_mut(),
                );
            }
            ParsedEvent::Edit {
                event_id,
                target,
                sender,
                timestamp,
                content,
            } => {
                if let Some(bucket) = self.rooms.get_mut(room_id) {
                    bucket.seen.insert(event_id.clone());
                    bucket.locked_events.remove(&event_id);
                }
                let is_edit_redacted = self
                    .redacted
                    .get(room_id)
                    .is_some_and(|set| set.contains(&event_id));
                let is_target_redacted = self
                    .redacted
                    .get(room_id)
                    .is_some_and(|set| set.contains(&target));
                if !is_edit_redacted && !is_target_redacted {
                    if let Some(delta) = delta.as_deref_mut() {
                        let sender_name = names
                            .get(&sender)
                            .cloned()
                            .unwrap_or_else(|| sender.to_string());
                        if let Ok(content_json) = serde_json::to_string(&content) {
                            delta.records.push(PersistedRecord::Edit {
                                room_id: room_id.clone(),
                                event_id: event_id.clone(),
                                target_event_id: target.clone(),
                                sender: sender.clone(),
                                sender_name,
                                timestamp,
                                content_json,
                            });
                        }
                    }
                    let edit = StoredEdit {
                        id: event_id,
                        sender,
                        timestamp,
                        content,
                    };
                    self.edits
                        .entry((room_id.clone(), target.clone()))
                        .or_default()
                        .push(edit);
                    if let Some(&doc_id) = self.doc_by_key.get(&(room_id.clone(), target)) {
                        self.recompute_effective(doc_id, delta.as_deref_mut());
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn upsert_message(
        &mut self,
        room_id: OwnedRoomId,
        room_name: String,
        event_id: OwnedEventId,
        sender: OwnedUserId,
        sender_name: String,
        timestamp: u64,
        thread_reply: bool,
        content: MessageType,
        delta: Option<&mut PersistDelta>,
    ) {
        let key = (room_id.clone(), event_id.clone());
        let doc_id = if let Some(&existing) = self.doc_by_key.get(&key) {
            let doc = &mut self.docs[existing as usize];
            doc.room_name = room_name;
            doc.sender = sender;
            doc.sender_name = sender_name;
            doc.timestamp = timestamp;
            doc.thread_reply = thread_reply;
            doc.original_content = content.clone();
            doc.effective_content = content;
            existing
        } else {
            let doc_id = self.docs.len() as u32;
            let effective_kind = MessageKind::from_content(&content);
            self.docs.push(IndexedMessage {
                room_id: room_id.clone(),
                room_name,
                id: event_id.clone(),
                sender,
                sender_name,
                timestamp,
                thread_reply,
                original_content: content.clone(),
                effective_content: content,
                effective_kind,
                haystack_lower: String::new(),
                redacted: false,
            });
            self.doc_by_key.insert(key, doc_id);
            if let Some(bucket) = self.rooms.get_mut(&room_id) {
                bucket.doc_ids.push(doc_id);
            }
            doc_id
        };
        self.recompute_effective(doc_id, delta);
    }

    fn mark_redacted(
        &mut self,
        room_id: &OwnedRoomId,
        target: &OwnedEventId,
        mut delta: Option<&mut PersistDelta>,
    ) {
        self.redacted
            .entry(room_id.clone())
            .or_default()
            .insert(target.clone());
        if let Some(delta) = delta.as_deref_mut() {
            delta
                .redacted_targets
                .push((room_id.clone(), target.clone()));
        }

        // Remove any child edits targeting this redacted message and schedule
        // their physical erasure from SQLite so edited text cannot survive.
        if let Some(child_edits) = self.edits.remove(&(room_id.clone(), target.clone())) {
            let room_redacted = self.redacted.entry(room_id.clone()).or_default();
            for edit in child_edits {
                room_redacted.insert(edit.id.clone());
                if let Some(delta) = delta.as_deref_mut() {
                    delta.redacted_targets.push((room_id.clone(), edit.id));
                }
            }
        }

        // Case 1: target is an original message.
        if let Some(&doc_id) = self.doc_by_key.get(&(room_id.clone(), target.clone())) {
            self.recompute_effective(doc_id, delta.as_deref_mut());
            return;
        }

        // Case 2: target may be an edit event; drop it from RAM and revert/recompute parent(s).
        let mut affected: Vec<OwnedEventId> = Vec::new();
        for ((r, parent), edits) in &mut self.edits {
            if r == room_id {
                let before = edits.len();
                edits.retain(|e| &e.id != target);
                if edits.len() != before {
                    affected.push(parent.clone());
                }
            }
        }
        for parent in affected {
            if let Some(&doc_id) = self.doc_by_key.get(&(room_id.clone(), parent)) {
                self.recompute_effective(doc_id, delta.as_deref_mut());
            }
        }
    }

    fn recompute_effective(&mut self, doc_id: u32, delta: Option<&mut PersistDelta>) {
        let (room_id, event_id, sender) = {
            let doc = &self.docs[doc_id as usize];
            (doc.room_id.clone(), doc.id.clone(), doc.sender.clone())
        };
        let is_redacted = self
            .redacted
            .get(&room_id)
            .is_some_and(|set| set.contains(&event_id));
        if is_redacted {
            let doc = &mut self.docs[doc_id as usize];
            doc.redacted = true;
            doc.original_content = MessageType::text_plain(String::new());
            doc.effective_content = MessageType::text_plain(String::new());
            doc.effective_kind = MessageKind::Other;
            doc.haystack_lower.clear();
            if let Some(delta) = delta {
                delta.redacted_targets.push((room_id, event_id));
            }
            return;
        }

        let best_edit_content = self
            .edits
            .get(&(room_id.clone(), event_id.clone()))
            .and_then(|edits| {
                let redacted_set = self.redacted.get(&room_id);
                edits
                    .iter()
                    .filter(|e| {
                        e.sender == sender
                            && redacted_set.is_none_or(|set| !set.contains(&e.id))
                    })
                    .max_by_key(|e| e.timestamp)
                    .map(|e| e.content.clone())
            });

        let haystack_for_index = {
            let doc = &mut self.docs[doc_id as usize];
            doc.redacted = false;
            doc.effective_content =
                best_edit_content.unwrap_or_else(|| doc.original_content.clone());
            doc.effective_kind = MessageKind::from_content(&doc.effective_content);
            doc.haystack_lower = build_haystack_lower(&doc.effective_content, &doc.sender_name);
            doc.haystack_lower.clone()
        };

        self.index_haystack_tokens(doc_id, &haystack_for_index);
        if let Some(delta) = delta {
            delta
                .fts_updates
                .push((room_id, event_id, haystack_for_index));
        }
    }

    fn index_haystack_tokens(&mut self, doc_id: u32, haystack_lower: &str) {
        for segment in haystack_lower.split('\0') {
            let mut prev: Option<char> = None;
            for ch in segment.chars() {
                if !ch.is_ascii() {
                    insert_sorted_unique(self.non_ascii_chars.entry(ch).or_default(), doc_id);
                }
                if let Some(p) = prev {
                    insert_sorted_unique(self.bigrams.entry(bigram_key(p, ch)).or_default(), doc_id);
                }
                prev = Some(ch);
            }
        }
    }

    /// Zero-clone query over the pre-normalized index.
    ///
    /// - Borrows `&IndexedMessage` during candidate narrowing and substring verification.
    /// - Supports case-insensitive English + Chinese substring and multi-keyword AND matching.
    /// - Materializes `SearchHit` ONLY for matched documents, sorted newest-first.
    pub fn search(
        &self,
        scope: SearchScope,
        room_id: Option<&RoomId>,
        query: &str,
        filter: HistoryFilter,
        cutoff: impl Fn(&RoomId) -> Option<u64>,
    ) -> Vec<SearchHit> {
        let target_room = match scope {
            SearchScope::CurrentRoom => match room_id {
                Some(r) => Some(r),
                None => return Vec::new(),
            },
            SearchScope::AllRooms => None,
        };

        let query_lower = query.trim().to_lowercase();
        let tokens: Vec<&str> = query_lower.split_whitespace().collect();

        // Collect posting lists from inverted index for instant candidate narrowing.
        let mut posting_lists: Vec<&[u32]> = Vec::new();
        for token in &tokens {
            let mut chars = token.chars();
            let Some(first) = chars.next() else { continue };
            if let Some(second) = chars.next() {
                let mut prev = first;
                let mut curr = second;
                loop {
                    let Some(list) = self.bigrams.get(&bigram_key(prev, curr)) else {
                        return Vec::new();
                    };
                    posting_lists.push(list.as_slice());
                    prev = curr;
                    match chars.next() {
                        Some(next) => curr = next,
                        None => break,
                    }
                }
            } else if !first.is_ascii() {
                let Some(list) = self.non_ascii_chars.get(&first) else {
                    return Vec::new();
                };
                posting_lists.push(list.as_slice());
            }
        }

        let mut matched_ids: Vec<u32> = Vec::new();

        let room_bucket_ids = target_room.and_then(|r| self.rooms.get(r)).map(|b| b.doc_ids.as_slice());
        if target_room.is_some() && room_bucket_ids.is_none() {
            return Vec::new();
        }

        // Check a single doc_id without cloning any message content.
        let matches_doc = |doc_id: u32| -> bool {
            let doc = &self.docs[doc_id as usize];
            if doc.redacted {
                return false;
            }
            if let Some(target) = target_room {
                if doc.room_id != target {
                    return false;
                }
            }
            if !doc.effective_kind.matches(filter) {
                return false;
            }
            if cutoff(&doc.room_id).is_some_and(|t| doc.timestamp <= t) {
                return false;
            }
            tokens
                .iter()
                .all(|tok| doc.haystack_lower.contains(tok))
        };

        if !posting_lists.is_empty() {
            posting_lists.sort_unstable_by_key(|list| list.len());
            let smallest_len = posting_lists[0].len();
            if let Some(room_ids) = room_bucket_ids.filter(|ids| ids.len() * 2 < smallest_len) {
                for &doc_id in room_ids {
                    if matches_doc(doc_id) {
                        matched_ids.push(doc_id);
                    }
                }
            } else if posting_lists.len() >= 2 && posting_lists[0].len() > 64 {
                // Two-pointer intersection of the two shortest posting lists shrinks candidates drastically.
                let intersected = intersect_sorted(posting_lists[0], posting_lists[1]);
                for doc_id in intersected {
                    if matches_doc(doc_id) {
                        matched_ids.push(doc_id);
                    }
                }
            } else {
                for &doc_id in posting_lists[0] {
                    if matches_doc(doc_id) {
                        matched_ids.push(doc_id);
                    }
                }
            }
        } else if let Some(room_ids) = room_bucket_ids {
            for &doc_id in room_ids {
                if matches_doc(doc_id) {
                    matched_ids.push(doc_id);
                }
            }
        } else {
            for doc_id in 0..self.docs.len() as u32 {
                if matches_doc(doc_id) {
                    matched_ids.push(doc_id);
                }
            }
        }

        matched_ids.sort_unstable_by(|&a, &b| {
            let da = &self.docs[a as usize];
            let db = &self.docs[b as usize];
            db.timestamp
                .cmp(&da.timestamp)
                .then_with(|| da.id.cmp(&db.id))
                .then_with(|| da.room_id.cmp(&db.room_id))
        });

        matched_ids
            .into_iter()
            .map(|doc_id| {
                let doc = &self.docs[doc_id as usize];
                SearchHit {
                    room_id: doc.room_id.clone(),
                    room_name: doc.room_name.clone(),
                    id: doc.id.clone(),
                    sender: doc.sender.clone(),
                    thread_reply: doc.thread_reply,
                    name: doc.sender_name.clone(),
                    timestamp: doc.timestamp,
                    content: doc.effective_content.clone(),
                }
            })
            .collect()
    }
}

// ============================================================================
// Encrypted SQLite WAL + Blinded FTS5 Persistence Layer
// ============================================================================

#[derive(Clone, Debug, Serialize, Deserialize)]
struct PersistedRoomMeta {
    room_id: OwnedRoomId,
    room_name: String,
    cursor: Option<String>,
    exhausted: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
enum PersistedRecord {
    Message {
        room_id: OwnedRoomId,
        event_id: OwnedEventId,
        sender: OwnedUserId,
        sender_name: String,
        timestamp: u64,
        thread_reply: bool,
        content_json: String,
    },
    Edit {
        room_id: OwnedRoomId,
        event_id: OwnedEventId,
        target_event_id: OwnedEventId,
        sender: OwnedUserId,
        sender_name: String,
        timestamp: u64,
        content_json: String,
    },
    Redaction {
        room_id: OwnedRoomId,
        event_id: OwnedEventId,
        target_event_id: OwnedEventId,
    },
    RedactedSelf {
        room_id: OwnedRoomId,
        event_id: OwnedEventId,
    },
    Locked {
        room_id: OwnedRoomId,
        event_id: OwnedEventId,
    },
}

impl PersistedRecord {
    fn kind_code(&self) -> i64 {
        match self {
            Self::Message { .. } => RECORD_KIND_MESSAGE,
            Self::Edit { .. } => RECORD_KIND_EDIT,
            Self::Redaction { .. } => RECORD_KIND_REDACTION,
            Self::RedactedSelf { .. } => RECORD_KIND_REDACTED_SELF,
            Self::Locked { .. } => RECORD_KIND_LOCKED,
        }
    }

    fn room_id(&self) -> &RoomId {
        match self {
            Self::Message { room_id, .. }
            | Self::Edit { room_id, .. }
            | Self::Redaction { room_id, .. }
            | Self::RedactedSelf { room_id, .. }
            | Self::Locked { room_id, .. } => room_id,
        }
    }

    fn event_id(&self) -> &EventId {
        match self {
            Self::Message { event_id, .. }
            | Self::Edit { event_id, .. }
            | Self::Redaction { event_id, .. }
            | Self::RedactedSelf { event_id, .. }
            | Self::Locked { event_id, .. } => event_id,
        }
    }

    fn timestamp(&self) -> i64 {
        match self {
            Self::Message { timestamp, .. } | Self::Edit { timestamp, .. } => {
                (*timestamp).min(i64::MAX as u64) as i64
            }
            Self::Redaction { .. } | Self::RedactedSelf { .. } | Self::Locked { .. } => 0,
        }
    }
}

/// Derives an account-bound 32-byte key from a 32-byte master secret and Matrix user ID.
pub fn derive_account_index_key(master_secret: &[u8; 32], user_id: &UserId) -> Zeroizing<[u8; 32]> {
    let mut material = Zeroizing::new(Vec::with_capacity(32 + user_id.as_str().len()));
    material.extend_from_slice(master_secret);
    material.extend_from_slice(user_id.as_str().as_bytes());
    Zeroizing::new(blake3::derive_key(KEY_DOMAIN, &material))
}

/// Loads or creates the per-account private master key under `app_data_root`.
pub fn load_or_create_account_key(
    app_data_root: &Path,
    user_id: &UserId,
) -> Result<Zeroizing<[u8; 32]>> {
    let account_dir = crate::accounts::account_dir(app_data_root, user_id);
    std::fs::create_dir_all(app_data_root)?;
    hagency_store::private::directory(&account_dir)
        .map_err(|e| anyhow!("failed to secure account directory: {e}"))?;
    let key_path = account_dir.join(KEY_FILE_NAME);
    let read_key = || -> Result<Option<Zeroizing<[u8; 32]>>> {
        match hagency_store::private::read_secret(&key_path) {
            Ok(bytes) => {
                let bytes = Zeroizing::new(bytes);
                if bytes.len() == 32 {
                    let mut raw = Zeroizing::new([0u8; 32]);
                    raw.copy_from_slice(&bytes);
                    Ok(Some(raw))
                } else {
                    Ok(None)
                }
            }
            Err(hagency_store::Error::Io(err)) if err.kind() == std::io::ErrorKind::NotFound => {
                Ok(None)
            }
            Err(err) => Err(anyhow!("failed to read search index key: {err}")),
        }
    };

    if let Some(raw) = read_key()? {
        return Ok(derive_account_index_key(&raw, user_id));
    }

    let mut fresh = Zeroizing::new([0u8; 32]);
    OsRng.fill_bytes(fresh.as_mut());
    match hagency_store::private::write_new(&key_path, fresh.as_slice()) {
        Ok(()) => Ok(derive_account_index_key(&fresh, user_id)),
        Err(hagency_store::Error::Io(err)) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            if let Some(raw) = read_key()? {
                Ok(derive_account_index_key(&raw, user_id))
            } else {
                hagency_store::private::replace(&key_path, fresh.as_slice())
                    .map_err(|e| anyhow!("failed to replace invalid search index key: {e}"))?;
                Ok(derive_account_index_key(&fresh, user_id))
            }
        }
        Err(err) => Err(anyhow!("failed to create search index key: {err}")),
    }
}

pub fn account_db_path(cache_root: &Path, user_id: &UserId) -> PathBuf {
    crate::accounts::account_dir(cache_root, user_id).join(DB_FILE_NAME)
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn blind_token(cipher: &StoreCipher, token: &str) -> String {
    let mac = cipher.hash_key("fts_token_v1", token.as_bytes());
    hex_encode(&mac[..8])
}

fn build_blinded_fts_document(cipher: &StoreCipher, haystack_lower: &str) -> String {
    let mut seen: FxHashSet<String> = FxHashSet::default();
    let mut blinded_tokens: Vec<String> = Vec::new();
    let mut push_tok = |tok: &str| {
        if blinded_tokens.len() >= MAX_BLINDED_TOKENS_PER_DOC || tok.is_empty() {
            return;
        }
        if seen.insert(tok.to_owned()) {
            blinded_tokens.push(blind_token(cipher, tok));
        }
    };

    for segment in haystack_lower.split('\0') {
        for word in segment.split(|c: char| !c.is_alphanumeric()) {
            if word.is_empty() {
                continue;
            }
            push_tok(word);
            let chars: Vec<char> = word.chars().collect();
            if chars.len() >= 2 {
                // Index short prefixes (2..=4 chars) and CJK bigrams/chars for fast blinded FTS5 lookup.
                let mut prefix = String::new();
                for (idx, &ch) in chars.iter().enumerate() {
                    if !ch.is_ascii() {
                        let mut single = [0u8; 4];
                        push_tok(ch.encode_utf8(&mut single));
                    }
                    prefix.push(ch);
                    if (1..=3).contains(&idx) {
                        push_tok(&prefix);
                    }
                    if idx + 1 < chars.len() && (!ch.is_ascii() || !chars[idx + 1].is_ascii()) {
                        let mut bi = String::with_capacity(8);
                        bi.push(ch);
                        bi.push(chars[idx + 1]);
                        push_tok(&bi);
                    }
                }
            } else if let Some(&ch) = chars.first().filter(|c| !c.is_ascii()) {
                let mut single = [0u8; 4];
                push_tok(ch.encode_utf8(&mut single));
            }
        }
    }
    blinded_tokens.join(" ")
}

fn encrypt_struct<T: Serialize>(cipher: &StoreCipher, value: &T) -> Result<Vec<u8>> {
    let plaintext = rmp_serde::to_vec(value)?;
    let encrypted = cipher
        .encrypt_value_data(plaintext)
        .map_err(|e| anyhow!("encrypt search record failed: {e}"))?;
    Ok(rmp_serde::to_vec(&encrypted)?)
}

fn decrypt_struct<T: for<'de> Deserialize<'de>>(cipher: &StoreCipher, blob: &[u8]) -> Result<T> {
    let encrypted: EncryptedValue = rmp_serde::from_slice(blob)?;
    let plaintext = Zeroizing::new(
        cipher
            .decrypt_value_data(encrypted)
            .map_err(|e| anyhow!("decrypt search record failed: {e}"))?,
    );
    Ok(rmp_serde::from_slice(&plaintext)?)
}

fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

/// Encrypted SQLite WAL database with blinded-token FTS5 for one Matrix account.
pub struct EncryptedSearchDb {
    conn: Connection,
    cipher: StoreCipher,
    has_fts5: bool,
}

impl EncryptedSearchDb {
    /// Opens or creates the encrypted search DB for `user_id` using the app's
    /// isolated account cache and app-data directories.
    pub fn open_for_account(user_id: &UserId) -> Result<Self> {
        let key = load_or_create_account_key(crate::app_data_dir(), user_id)?;
        let db_path = account_db_path(crate::cache_dir(), user_id);
        Self::open_at(&db_path, user_id, &key)
    }

    /// Opens or creates an encrypted search DB at an explicit path and 32-byte key.
    pub fn open_at(db_path: &Path, user_id: &UserId, wrapping_key: &[u8; 32]) -> Result<Self> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
            }
        }
        let mut conn = Connection::open_with_flags(
            db_path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .with_context(|| format!("failed to open search index db at {}", db_path.display()))?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(db_path, std::fs::Permissions::from_mode(0o600));
        }

        conn.busy_timeout(Duration::from_secs(5))?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA secure_delete = ON;
             PRAGMA temp_store = MEMORY;
             PRAGMA foreign_keys = OFF;",
        )?;

        let (cipher, has_fts5) = Self::init_or_recover(&mut conn, user_id, wrapping_key)?;
        Ok(Self {
            conn,
            cipher,
            has_fts5,
        })
    }

    pub fn has_fts5(&self) -> bool {
        self.has_fts5
    }

    fn init_schema(conn: &Connection) -> Result<bool> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS meta (
                key TEXT PRIMARY KEY,
                value BLOB NOT NULL
            );
            CREATE TABLE IF NOT EXISTS rooms (
                room_hash BLOB PRIMARY KEY,
                payload BLOB NOT NULL,
                updated_at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS records (
                room_hash BLOB NOT NULL,
                event_hash BLOB NOT NULL,
                kind INTEGER NOT NULL,
                ts INTEGER NOT NULL,
                payload BLOB NOT NULL,
                PRIMARY KEY (room_hash, event_hash)
            );
            CREATE INDEX IF NOT EXISTS idx_records_room_ts ON records(room_hash, ts DESC);",
        )?;
        let has_fts5 = conn
            .execute_batch(
                "CREATE VIRTUAL TABLE IF NOT EXISTS blinded_fts USING fts5(
                    room_hex UNINDEXED,
                    event_hex UNINDEXED,
                    tokens,
                    tokenize = 'ascii'
                );",
            )
            .is_ok();
        Ok(has_fts5)
    }

    fn reset_tables(conn: &Connection) -> Result<bool> {
        conn.execute_batch(
            "DROP TABLE IF EXISTS blinded_fts;
             DROP TABLE IF EXISTS records;
             DROP TABLE IF EXISTS rooms;
             DROP TABLE IF EXISTS meta;",
        )?;
        Self::init_schema(conn)
    }

    fn init_or_recover(
        conn: &mut Connection,
        user_id: &UserId,
        wrapping_key: &[u8; 32],
    ) -> Result<(StoreCipher, bool)> {
        let mut has_fts5 = Self::init_schema(conn)?;
        let existing_version: Option<Vec<u8>> = conn
            .query_row("SELECT value FROM meta WHERE key = 'schema_version'", [], |r| {
                r.get(0)
            })
            .optional()?;
        let existing_cipher: Option<Vec<u8>> = conn
            .query_row("SELECT value FROM meta WHERE key = 'cipher'", [], |r| {
                r.get(0)
            })
            .optional()?;
        let existing_owner: Option<Vec<u8>> = conn
            .query_row("SELECT value FROM meta WHERE key = 'owner_hash'", [], |r| {
                r.get(0)
            })
            .optional()?;

        if let (Some(ver_bytes), Some(cipher_blob), Some(owner_bytes)) =
            (existing_version, existing_cipher, existing_owner)
        {
            if ver_bytes == SCHEMA_VERSION.to_le_bytes() {
                if let Ok(cipher) = StoreCipher::import_with_key(wrapping_key.as_slice(), &cipher_blob)
                {
                    let expected_owner = cipher.hash_key("owner", user_id.as_str().as_bytes());
                    if owner_bytes.as_slice() == expected_owner.as_slice() {
                        return Ok((cipher, has_fts5));
                    }
                }
            }
            // Key rotated, owner mismatch, or schema mismatch: fail closed and wipe cache cleanly.
            has_fts5 = Self::reset_tables(conn)?;
        }

        let cipher = StoreCipher::new().map_err(|e| anyhow!("failed to create StoreCipher: {e}"))?;
        let exported = cipher
            .export_with_key(wrapping_key.as_slice())
            .map_err(|e| anyhow!("failed to export StoreCipher: {e}"))?;
        let owner_hash = cipher.hash_key("owner", user_id.as_str().as_bytes());
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES ('schema_version', ?)",
            [SCHEMA_VERSION.to_le_bytes().as_slice()],
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES ('cipher', ?)",
            [exported.as_slice()],
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES ('owner_hash', ?)",
            [owner_hash.as_slice()],
        )?;
        tx.commit()?;
        Ok((cipher, has_fts5))
    }

    /// Persists an incremental delta in a single atomic SQLite WAL transaction.
    pub fn persist_delta(&mut self, delta: &PersistDelta) -> Result<()> {
        if delta.is_empty() {
            return Ok(());
        }
        let now = now_unix_ms();
        let redacted_set: FxHashSet<(&RoomId, &EventId)> = delta
            .redacted_targets
            .iter()
            .map(|(room_id, event_id)| (&**room_id, &**event_id))
            .collect();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;

        if !delta.room_updates.is_empty() {
            let mut stmt = tx.prepare_cached(
                "INSERT OR REPLACE INTO rooms (room_hash, payload, updated_at) VALUES (?1, ?2, ?3)",
            )?;
            for room in &delta.room_updates {
                let room_hash = self.cipher.hash_key("rooms", room.room_id.as_str().as_bytes());
                let payload = encrypt_struct(&self.cipher, room)?;
                stmt.execute(params![room_hash.as_slice(), payload.as_slice(), now])?;
            }
        }

        // Physical erasure of redacted message & child-edit ciphertext and blinded FTS tokens.
        // Run before inserting fresh records so `PersistedRecord::RedactedSelf` tombstones
        // written in the same delta are preserved while stale ciphertext is erased.
        if !redacted_set.is_empty() {
            let mut del_record = tx.prepare_cached(
                "DELETE FROM records WHERE room_hash = ?1 AND event_hash = ?2",
            )?;
            let mut del_fts = if self.has_fts5 {
                Some(tx.prepare_cached(
                    "DELETE FROM blinded_fts WHERE room_hex = ?1 AND event_hex = ?2",
                )?)
            } else {
                None
            };
            for (room_id, target_id) in &redacted_set {
                let room_hash = self.cipher.hash_key("rooms", room_id.as_str().as_bytes());
                let event_hash = self.cipher.hash_key("events", target_id.as_str().as_bytes());
                del_record.execute(params![room_hash.as_slice(), event_hash.as_slice()])?;
                if let Some(del_fts) = del_fts.as_mut() {
                    let room_hex = hex_encode(&room_hash);
                    let event_hex = hex_encode(&event_hash);
                    del_fts.execute(params![room_hex, event_hex])?;
                }
            }
        }

        if !delta.records.is_empty() {
            let mut stmt = tx.prepare_cached(
                "INSERT OR REPLACE INTO records (room_hash, event_hash, kind, ts, payload)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )?;
            for record in &delta.records {
                let is_tombstone = matches!(
                    record,
                    PersistedRecord::Redaction { .. } | PersistedRecord::RedactedSelf { .. }
                );
                if !is_tombstone && redacted_set.contains(&(record.room_id(), record.event_id())) {
                    continue;
                }
                let room_hash = self
                    .cipher
                    .hash_key("rooms", record.room_id().as_str().as_bytes());
                let event_hash = self
                    .cipher
                    .hash_key("events", record.event_id().as_str().as_bytes());
                let payload = encrypt_struct(&self.cipher, record)?;
                stmt.execute(params![
                    room_hash.as_slice(),
                    event_hash.as_slice(),
                    record.kind_code(),
                    record.timestamp(),
                    payload.as_slice(),
                ])?;
            }
        }

        if self.has_fts5 && !delta.fts_updates.is_empty() {
            let mut del_fts = tx.prepare_cached(
                "DELETE FROM blinded_fts WHERE room_hex = ?1 AND event_hex = ?2",
            )?;
            let mut ins_fts = tx.prepare_cached(
                "INSERT INTO blinded_fts (room_hex, event_hex, tokens) VALUES (?1, ?2, ?3)",
            )?;
            for (room_id, event_id, haystack_lower) in &delta.fts_updates {
                if redacted_set.contains(&(&**room_id, &**event_id)) {
                    continue;
                }
                let room_hash = self.cipher.hash_key("rooms", room_id.as_str().as_bytes());
                let event_hash = self.cipher.hash_key("events", event_id.as_str().as_bytes());
                let room_hex = hex_encode(&room_hash);
                let event_hex = hex_encode(&event_hash);
                del_fts.execute(params![&room_hex, &event_hex])?;
                let tokens = build_blinded_fts_document(&self.cipher, haystack_lower);
                if !tokens.is_empty() {
                    ins_fts.execute(params![&room_hex, &event_hex, &tokens])?;
                }
            }
        }

        tx.commit()?;
        Ok(())
    }

    /// Decrypts and loads all persisted rooms and records into `index`.
    pub fn hydrate_into(&self, index: &mut AccountSearchIndex) -> Result<usize> {
        let mut loaded_records = 0usize;

        {
            let mut stmt = self.conn.prepare("SELECT payload FROM rooms")?;
            let rows = stmt.query_map([], |row| row.get::<_, Vec<u8>>(0))?;
            for row in rows {
                let Ok(blob) = row else { continue };
                let Ok(meta) = decrypt_struct::<PersistedRoomMeta>(&self.cipher, &blob) else {
                    continue;
                };
                index.update_room_pagination(
                    &meta.room_id,
                    &meta.room_name,
                    meta.cursor,
                    meta.exhausted,
                    false,
                    None,
                );
            }
        }

        // Load redactions first, then messages, then edits so effective state is resolved cleanly.
        let mut messages = Vec::new();
        let mut edits = Vec::new();
        {
            let mut stmt = self.conn.prepare("SELECT payload FROM records")?;
            let rows = stmt.query_map([], |row| row.get::<_, Vec<u8>>(0))?;
            for row in rows {
                let Ok(blob) = row else { continue };
                let Ok(record) = decrypt_struct::<PersistedRecord>(&self.cipher, &blob) else {
                    continue;
                };
                loaded_records += 1;
                match record {
                    PersistedRecord::Redaction {
                        room_id,
                        event_id,
                        target_event_id,
                    } => {
                        index.ensure_room(&room_id, "");
                        if let Some(bucket) = index.rooms.get_mut(&room_id) {
                            bucket.seen.insert(event_id);
                        }
                        index.mark_redacted(&room_id, &target_event_id, None);
                    }
                    PersistedRecord::RedactedSelf { room_id, event_id } => {
                        index.ensure_room(&room_id, "");
                        if let Some(bucket) = index.rooms.get_mut(&room_id) {
                            bucket.seen.insert(event_id.clone());
                        }
                        index.mark_redacted(&room_id, &event_id, None);
                    }
                    PersistedRecord::Locked { room_id, event_id } => {
                        index.ensure_room(&room_id, "");
                        if let Some(bucket) = index.rooms.get_mut(&room_id) {
                            bucket.seen.insert(event_id.clone());
                            bucket.locked_events.insert(event_id);
                        }
                    }
                    PersistedRecord::Message { .. } => messages.push(record),
                    PersistedRecord::Edit { .. } => edits.push(record),
                }
            }
        }

        let empty_names = BTreeMap::new();
        for record in messages {
            if let PersistedRecord::Message {
                room_id,
                event_id,
                sender,
                sender_name,
                timestamp,
                thread_reply,
                content_json,
            } = record
            {
                let Ok(content) = serde_json::from_str::<MessageType>(&content_json) else {
                    continue;
                };
                let mut names = BTreeMap::new();
                names.insert(sender.clone(), sender_name);
                index.apply_parsed_event(
                    &room_id,
                    "",
                    ParsedEvent::Message {
                        event_id,
                        sender,
                        timestamp,
                        thread_reply,
                        content,
                    },
                    &names,
                    None,
                );
            }
        }
        for record in edits {
            if let PersistedRecord::Edit {
                room_id,
                event_id,
                target_event_id,
                sender,
                sender_name,
                timestamp,
                content_json,
            } = record
            {
                let Ok(content) = serde_json::from_str::<MessageType>(&content_json) else {
                    continue;
                };
                let mut names = BTreeMap::new();
                if !sender_name.is_empty() {
                    names.insert(sender.clone(), sender_name);
                }
                index.apply_parsed_event(
                    &room_id,
                    "",
                    ParsedEvent::Edit {
                        event_id,
                        target: target_event_id,
                        sender,
                        timestamp,
                        content,
                    },
                    if names.is_empty() { &empty_names } else { &names },
                    None,
                );
            }
        }

        Ok(loaded_records)
    }

    /// Direct SQLite FTS5 blinded-token query (returns matching `(room_hex, event_hex)` pairs).
    pub fn query_blinded_fts(
        &self,
        query: &str,
        room_id: Option<&RoomId>,
    ) -> Result<Vec<(String, String)>> {
        if !self.has_fts5 {
            return Ok(Vec::new());
        }
        let lower = query.trim().to_lowercase();
        let blinded: Vec<String> = lower
            .split(|c: char| !c.is_alphanumeric())
            .filter(|t| !t.is_empty())
            .map(|t| blind_token(&self.cipher, t))
            .collect();
        if blinded.is_empty() {
            return Ok(Vec::new());
        }
        let fts_expr = blinded.join(" ");
        let room_hex_filter = room_id.map(|r| hex_encode(&self.cipher.hash_key("rooms", r.as_str().as_bytes())));
        let mut results = Vec::new();
        if let Some(room_hex) = room_hex_filter {
            let mut stmt = self.conn.prepare(
                "SELECT room_hex, event_hex FROM blinded_fts WHERE tokens MATCH ?1 AND room_hex = ?2",
            )?;
            let rows = stmt.query_map(params![fts_expr, room_hex], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            for row in rows {
                results.push(row?);
            }
        } else {
            let mut stmt = self
                .conn
                .prepare("SELECT room_hex, event_hex FROM blinded_fts WHERE tokens MATCH ?1")?;
            let rows = stmt.query_map(params![fts_expr], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            for row in rows {
                results.push(row?);
            }
        }
        Ok(results)
    }

    /// Forces a WAL checkpoint (useful in tests verifying on-disk encryption).
    #[cfg(test)]
    pub fn checkpoint(&self) -> Result<()> {
        self.conn
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
        Ok(())
    }
}

// ============================================================================
// Account-Isolated Shared Search Session Registry
// ============================================================================

/// Shared per-account search session holding the warm in-memory index and
/// encrypted SQLite backing store.
pub struct AccountSearchSession {
    owner: OwnedUserId,
    index: RwLock<AccountSearchIndex>,
    db: Mutex<Option<EncryptedSearchDb>>,
    hydrated: AtomicBool,
    event_cache_scanned: Mutex<FxHashSet<OwnedRoomId>>,
}

impl AccountSearchSession {
    pub fn new(owner: OwnedUserId) -> Self {
        Self {
            owner,
            index: RwLock::new(AccountSearchIndex::new()),
            db: Mutex::new(None),
            hydrated: AtomicBool::new(false),
            event_cache_scanned: Mutex::new(FxHashSet::default()),
        }
    }

    pub fn owner(&self) -> &OwnedUserId {
        &self.owner
    }

    pub fn is_hydrated(&self) -> bool {
        self.hydrated.load(Ordering::Acquire)
    }

    pub fn mark_event_cache_scanned(&self, room_id: &OwnedRoomId) -> bool {
        self.event_cache_scanned
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(room_id.clone())
    }

    pub fn is_event_cache_scanned(&self, room_id: &RoomId) -> bool {
        self.event_cache_scanned
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(room_id)
    }

    /// Hydrates the in-memory index from the account's encrypted SQLite database
    /// (idempotent; runs once per session lifecycle). Intended to run on a blocking thread.
    pub fn hydrate_blocking(&self) -> bool {
        if self.hydrated.load(Ordering::Acquire) {
            return false;
        }
        let mut db_guard = self.db.lock().unwrap_or_else(|e| e.into_inner());
        if self.hydrated.load(Ordering::Acquire) {
            return false;
        }
        if db_guard.is_none() {
            match EncryptedSearchDb::open_for_account(&self.owner) {
                Ok(db) => *db_guard = Some(db),
                Err(err) => {
                    makepad_widgets::warning!(
                        "Could not open encrypted message search DB for {}: {err}",
                        self.owner
                    );
                    return false;
                }
            }
        }
        let Some(db) = db_guard.as_ref() else {
            return false;
        };
        let loaded = {
            let mut idx = self.index.write().unwrap_or_else(|e| e.into_inner());
            match db.hydrate_into(&mut idx) {
                Ok(count) => count,
                Err(err) => {
                    makepad_widgets::warning!(
                        "Could not hydrate encrypted message search DB for {}: {err}",
                        self.owner
                    );
                    return false;
                }
            }
        };
        self.hydrated.store(true, Ordering::Release);
        loaded > 0
    }

    /// Persists an incremental delta to SQLite on a blocking thread.
    pub fn persist_delta_blocking(&self, delta: PersistDelta) {
        if delta.is_empty() {
            return;
        }
        let mut db_guard = self.db.lock().unwrap_or_else(|e| e.into_inner());
        if db_guard.is_none() {
            if let Ok(db) = EncryptedSearchDb::open_for_account(&self.owner) {
                *db_guard = Some(db);
            }
        }
        if let Some(db) = db_guard.as_mut() {
            if let Err(err) = db.persist_delta(&delta) {
                makepad_widgets::warning!(
                    "Failed to persist message search delta for {}: {err}",
                    self.owner
                );
            }
        }
    }

    /// Ingests a batch of SDK `TimelineEvent`s into the in-memory index and returns
    /// the persistence delta.
    pub fn ingest_timeline_events(
        &self,
        room_id: &OwnedRoomId,
        room_name: &str,
        events: &[TimelineEvent],
        names: &BTreeMap<OwnedUserId, String>,
        pagination: Option<(Option<String>, bool, bool)>,
    ) -> (usize, PersistDelta) {
        let mut delta = PersistDelta::default();
        let mut inserted = 0usize;
        {
            let mut idx = self.index.write().unwrap_or_else(|e| e.into_inner());
            idx.ensure_room(room_id, room_name);
            for event in events {
                if idx.insert_timeline_event(room_id, room_name, event, names, Some(&mut delta)) {
                    inserted += 1;
                }
            }
            if let Some((cursor, exhausted, preserve_deeper)) = pagination {
                idx.update_room_pagination(
                    room_id,
                    room_name,
                    cursor,
                    exhausted,
                    preserve_deeper,
                    Some(&mut delta),
                );
            }
        }
        (inserted, delta)
    }

    pub fn search(
        &self,
        scope: SearchScope,
        room_id: Option<&RoomId>,
        query: &str,
        filter: HistoryFilter,
        cutoff: impl Fn(&RoomId) -> Option<u64>,
    ) -> Vec<SearchHit> {
        let idx = self.index.read().unwrap_or_else(|e| e.into_inner());
        idx.search(scope, room_id, query, filter, cutoff)
    }

    pub fn stats(&self, scope: SearchScope, room_id: Option<&RoomId>) -> ScopeStats {
        let idx = self.index.read().unwrap_or_else(|e| e.into_inner());
        idx.stats(scope, room_id)
    }

    pub fn room_pagination(&self, room_id: &RoomId) -> RoomPaginationState {
        let idx = self.index.read().unwrap_or_else(|e| e.into_inner());
        idx.room_pagination(room_id)
    }

    pub fn ensure_room(&self, room_id: &OwnedRoomId, room_name: &str) {
        let mut idx = self.index.write().unwrap_or_else(|e| e.into_inner());
        idx.ensure_room(room_id, room_name);
    }

    pub fn has_any_non_exhausted_room(&self, room_ids: &[OwnedRoomId]) -> bool {
        let idx = self.index.read().unwrap_or_else(|e| e.into_inner());
        room_ids
            .iter()
            .any(|id| idx.rooms.get(id).is_none_or(|b| !b.exhausted))
    }

    pub fn all_tracked_rooms_exhausted(&self) -> bool {
        let idx = self.index.read().unwrap_or_else(|e| e.into_inner());
        !idx.rooms.is_empty() && idx.rooms.values().all(|b| b.exhausted)
    }
}

static ACTIVE_SESSION: LazyLock<Mutex<Option<Arc<AccountSearchSession>>>> =
    LazyLock::new(|| Mutex::new(None));

/// Returns the warm in-memory search session for `owner`, evicting any
/// previously active account's session for strict account isolation.
pub fn session_for_account(owner: &OwnedUserId) -> Arc<AccountSearchSession> {
    let mut guard = ACTIVE_SESSION.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = guard.as_ref() {
        if existing.owner() == owner {
            return Arc::clone(existing);
        }
    }
    let fresh = Arc::new(AccountSearchSession::new(owner.clone()));
    *guard = Some(Arc::clone(&fresh));
    fresh
}

/// Evicts the active in-memory search session if the signed-in account changed
/// or signed out.
pub fn evict_if_owner_mismatch(current: Option<&OwnedUserId>) {
    let mut guard = ACTIVE_SESSION.lock().unwrap_or_else(|e| e.into_inner());
    let keep = match (guard.as_ref(), current) {
        (Some(session), Some(owner)) => session.owner() == owner,
        _ => false,
    };
    if !keep {
        *guard = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruma::{owned_room_id, owned_user_id};

    fn make_text_json(id: &str, sender: &str, body: &str, ts: u64) -> String {
        serde_json::json!({
            "type": "m.room.message",
            "event_id": id,
            "sender": sender,
            "origin_server_ts": ts,
            "content": {
                "msgtype": "m.text",
                "body": body
            }
        })
        .to_string()
    }

    fn make_edit_json(id: &str, target: &str, sender: &str, new_body: &str, ts: u64) -> String {
        serde_json::json!({
            "type": "m.room.message",
            "event_id": id,
            "sender": sender,
            "origin_server_ts": ts,
            "content": {
                "msgtype": "m.text",
                "body": format!("* {new_body}"),
                "m.relates_to": {
                    "rel_type": "m.replace",
                    "event_id": target
                },
                "m.new_content": {
                    "msgtype": "m.text",
                    "body": new_body
                }
            }
        })
        .to_string()
    }

    fn make_redaction_json(id: &str, target: &str, top_level: bool) -> String {
        if top_level {
            serde_json::json!({
                "type": "m.room.redaction",
                "event_id": id,
                "redacts": target,
                "content": {}
            })
            .to_string()
        } else {
            serde_json::json!({
                "type": "m.room.redaction",
                "event_id": id,
                "content": { "redacts": target }
            })
            .to_string()
        }
    }

    #[test]
    fn single_pass_parser_handles_messages_edits_redactions_threads_and_ignored() {
        let msg = make_text_json("$m1", "@alice:example.org", "Hello Rust", 100);
        match parse_raw_event_json(&msg, false, |_, _| false) {
            Some(ParsedEvent::Message {
                event_id,
                sender,
                timestamp,
                thread_reply,
                content,
            }) => {
                assert_eq!(event_id.as_str(), "$m1");
                assert_eq!(sender.as_str(), "@alice:example.org");
                assert_eq!(timestamp, 100);
                assert!(!thread_reply);
                assert_eq!(content.body(), "Hello Rust");
            }
            other => panic!("unexpected parse result: {other:?}"),
        }

        // Duplicate fast-path skips parsing entirely.
        assert!(parse_raw_event_json(&msg, false, |_, _| true).is_none());

        // Thread reply preserves thread_reply=true.
        let thread = serde_json::json!({
            "type": "m.room.message",
            "event_id": "$t1",
            "sender": "@alice:example.org",
            "origin_server_ts": 105,
            "content": {
                "msgtype": "m.text",
                "body": "in thread",
                "m.relates_to": {
                    "rel_type": "m.thread",
                    "event_id": "$m1",
                    "is_falling_back": true,
                    "m.in_reply_to": { "event_id": "$m1" }
                }
            }
        })
        .to_string();
        assert!(matches!(
            parse_raw_event_json(&thread, false, |_, _| false),
            Some(ParsedEvent::Message { thread_reply: true, .. })
        ));

        // Edit event extracts m.new_content directly without Value DOM.
        let edit = make_edit_json("$e1", "$m1", "@alice:example.org", "Updated Rust", 200);
        match parse_raw_event_json(&edit, false, |_, _| false) {
            Some(ParsedEvent::Edit {
                event_id,
                target,
                content,
                ..
            }) => {
                assert_eq!(event_id.as_str(), "$e1");
                assert_eq!(target.as_str(), "$m1");
                assert_eq!(content.body(), "Updated Rust");
            }
            other => panic!("unexpected edit parse: {other:?}"),
        }

        // Redaction supports both top-level and content.redacts.
        let r1 = make_redaction_json("$r1", "$m1", true);
        let r2 = make_redaction_json("$r2", "$e1", false);
        assert!(matches!(
            parse_raw_event_json(&r1, false, |_, _| false),
            Some(ParsedEvent::Redaction { target, .. }) if target.as_str() == "$m1"
        ));
        assert!(matches!(
            parse_raw_event_json(&r2, false, |_, _| false),
            Some(ParsedEvent::Redaction { target, .. }) if target.as_str() == "$e1"
        ));

        // Non-message events become Ignored without touching content.
        let reaction = serde_json::json!({
            "type": "m.reaction",
            "event_id": "$rx1",
            "sender": "@alice:example.org",
            "origin_server_ts": 300,
            "content": { "m.relates_to": { "key": "👍" } }
        })
        .to_string();
        assert!(matches!(
            parse_raw_event_json(&reaction, false, |_, _| false),
            Some(ParsedEvent::Ignored { .. })
        ));
    }

    #[test]
    fn cross_room_global_search_and_multikeyword_bilingual_matching() {
        let mut index = AccountSearchIndex::new();
        let room_a = owned_room_id!("!alpha:example.org");
        let room_b = owned_room_id!("!beta:example.org");
        let mut names = BTreeMap::new();
        names.insert(owned_user_id!("@alice:example.org"), "Alice 张".to_owned());
        names.insert(owned_user_id!("@bob:example.org"), "Bob 李".to_owned());

        index.insert_raw_json(
            &room_a,
            "Alpha Engineering",
            &make_text_json("$a1", "@alice:example.org", "SQLite FTS5 搜索架构设计", 100),
            false,
            &names,
            None,
        );
        index.insert_raw_json(
            &room_b,
            "Beta Product",
            &make_text_json("$b1", "@bob:example.org", "Telegram 级秒搜 SQLite 基准测试", 200),
            false,
            &names,
            None,
        );
        index.insert_raw_json(
            &room_b,
            "Beta Product",
            &make_text_json("$b2", "@bob:example.org", "Unrelated lunch note", 300),
            false,
            &names,
            None,
        );

        // Global cross-room search finds both rooms sorted newest-first.
        let all_sqlite = index.search(
            SearchScope::AllRooms,
            None,
            "sqlite",
            HistoryFilter::Messages,
            |_| None,
        );
        assert_eq!(all_sqlite.len(), 2);
        assert_eq!(all_sqlite[0].room_id, room_b);
        assert_eq!(all_sqlite[0].room_name, "Beta Product");
        assert_eq!(all_sqlite[0].id.as_str(), "$b1");
        assert_eq!(all_sqlite[1].room_id, room_a);
        assert_eq!(all_sqlite[1].room_name, "Alpha Engineering");
        assert_eq!(all_sqlite[1].id.as_str(), "$a1");

        // Multi-keyword prefix + Chinese case-insensitive AND matching across body & sender.
        let multi = index.search(
            SearchScope::AllRooms,
            None,
            "架构 fts ALIC",
            HistoryFilter::Messages,
            |_| None,
        );
        assert_eq!(multi.len(), 1);
        assert_eq!(multi[0].id.as_str(), "$a1");

        // Single-character Chinese query hits non-ASCII inverted index.
        let single_cjk = index.search(
            SearchScope::AllRooms,
            None,
            "搜",
            HistoryFilter::Messages,
            |_| None,
        );
        assert_eq!(single_cjk.len(), 2);

        // Single-room scope restricts strictly to room_a.
        let only_a = index.search(
            SearchScope::CurrentRoom,
            Some(&room_a),
            "sqlite",
            HistoryFilter::Messages,
            |_| None,
        );
        assert_eq!(only_a.len(), 1);
        assert_eq!(only_a[0].room_id, room_a);
    }

    #[test]
    fn encrypted_persistence_roundtrip_redaction_erasure_and_no_plaintext_leak() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("search.sqlite3");
        let user = owned_user_id!("@alice:example.org");
        let master = [0x42u8; 32];
        let key = derive_account_index_key(&master, &user);

        let room = owned_room_id!("!secret:example.org");
        let names = BTreeMap::new();

        {
            let mut db = EncryptedSearchDb::open_at(&db_path, &user, &key).unwrap();
            assert!(db.has_fts5(), "bundled rusqlite should expose FTS5");

            let mut index = AccountSearchIndex::new();
            let mut delta = PersistDelta::default();
            index.insert_raw_json(
                &room,
                "Vault Room",
                &make_text_json("$keep", "@alice:example.org", "TOP_SECRET_QUANTUM_PASSCODE_9981 机密文档", 100),
                false,
                &names,
                Some(&mut delta),
            );
            index.insert_raw_json(
                &room,
                "Vault Room",
                &make_text_json("$edited", "@alice:example.org", "OLD_UNEDITED_BODY_1111", 150),
                false,
                &names,
                Some(&mut delta),
            );
            index.insert_raw_json(
                &room,
                "Vault Room",
                &make_edit_json("$e1", "$edited", "@alice:example.org", "NEW_EDITED_BODY_2222 修订版", 160),
                false,
                &names,
                Some(&mut delta),
            );
            index.insert_raw_json(
                &room,
                "Vault Room",
                &make_text_json("$gone", "@alice:example.org", "DELETED_SECRET_PAYLOAD_7777", 180),
                false,
                &names,
                Some(&mut delta),
            );
            index.update_room_pagination(
                &room,
                "Vault Room",
                Some("cursor_abc".into()),
                false,
                false,
                Some(&mut delta),
            );
            db.persist_delta(&delta).unwrap();

            // Blinded FTS5 finds the encrypted document by token without storing plaintext.
            let fts_hits = db.query_blinded_fts("top_secret_quantum_passcode_9981", Some(&room)).unwrap();
            assert_eq!(fts_hits.len(), 1);
            let fts_edited = db.query_blinded_fts("修订版", None).unwrap();
            assert_eq!(fts_edited.len(), 1);

            // Now redact $gone and persist the redaction delta.
            let mut redact_delta = PersistDelta::default();
            index.insert_raw_json(
                &room,
                "Vault Room",
                &make_redaction_json("$r_gone", "$gone", true),
                false,
                &names,
                Some(&mut redact_delta),
            );
            db.persist_delta(&redact_delta).unwrap();
            assert!(db.query_blinded_fts("deleted_secret_payload_7777", None).unwrap().is_empty());

            db.checkpoint().unwrap();
        }

        // Verify ZERO plaintext leakage in the raw SQLite file bytes on disk!
        let raw_bytes = std::fs::read(&db_path).unwrap();
        for forbidden in [
            b"TOP_SECRET_QUANTUM_PASSCODE_9981".as_slice(),
            b"top_secret_quantum_passcode_9981".as_slice(),
            "机密文档".as_bytes(),
            b"NEW_EDITED_BODY_2222".as_slice(),
            b"DELETED_SECRET_PAYLOAD_7777".as_slice(),
            b"Vault Room".as_slice(),
            b"cursor_abc".as_slice(),
        ] {
            assert!(
                !raw_bytes.windows(forbidden.len()).any(|w| w == forbidden),
                "found plaintext leak on disk for {:?}",
                String::from_utf8_lossy(forbidden)
            );
        }

        // Cold restart hydration restores messages, edits, cursor, and keeps redacted content gone.
        {
            let db = EncryptedSearchDb::open_at(&db_path, &user, &key).unwrap();
            let mut restored = AccountSearchIndex::new();
            let loaded = db.hydrate_into(&mut restored).unwrap();
            assert!(loaded >= 3);

            let page = restored.room_pagination(&room);
            assert_eq!(page.cursor.as_deref(), Some("cursor_abc"));
            assert_eq!(page.room_name, "Vault Room");
            assert!(!page.exhausted);

            let keep_hits = restored.search(
                SearchScope::CurrentRoom,
                Some(&room),
                "quantum 机密",
                HistoryFilter::Messages,
                |_| None,
            );
            assert_eq!(keep_hits.len(), 1);
            assert_eq!(keep_hits[0].id.as_str(), "$keep");

            let edit_hits = restored.search(
                SearchScope::AllRooms,
                None,
                "new_edited_body_2222",
                HistoryFilter::Messages,
                |_| None,
            );
            assert_eq!(edit_hits.len(), 1);
            assert_eq!(edit_hits[0].id.as_str(), "$edited");
            assert!(
                restored
                    .search(SearchScope::AllRooms, None, "old_unedited_body", HistoryFilter::Messages, |_| None)
                    .is_empty()
            );
            assert!(
                restored
                    .search(SearchScope::AllRooms, None, "deleted_secret", HistoryFilter::Messages, |_| None)
                    .is_empty()
            );
        }

        // Opening the same DB file as another account fails closed & wipes previous data cleanly.
        {
            let other_user = owned_user_id!("@bob:example.org");
            let other_key = derive_account_index_key(&master, &other_user);
            let db = EncryptedSearchDb::open_at(&db_path, &other_user, &other_key).unwrap();
            let mut other_index = AccountSearchIndex::new();
            let loaded = db.hydrate_into(&mut other_index).unwrap();
            assert_eq!(loaded, 0);
            assert!(
                other_index
                    .search(SearchScope::AllRooms, None, "", HistoryFilter::Messages, |_| None)
                    .is_empty()
            );
        }
    }

    #[test]
    fn account_session_registry_isolates_accounts_on_switch() {
        let alice = owned_user_id!("@alice_iso:example.org");
        let bob = owned_user_id!("@bob_iso:example.org");
        let room = owned_room_id!("!iso:example.org");

        let s_alice = session_for_account(&alice);
        {
            let mut idx = s_alice.index.write().unwrap();
            idx.insert_raw_json(
                &room,
                "Alice Room",
                &make_text_json("$a1", "@alice_iso:example.org", "alice private secret", 10),
                false,
                &BTreeMap::new(),
                None,
            );
        }
        assert_eq!(
            session_for_account(&alice)
                .search(SearchScope::AllRooms, None, "alice private", HistoryFilter::Messages, |_| None)
                .len(),
            1
        );

        // Switching to Bob immediately evicts Alice's warm session.
        let s_bob = session_for_account(&bob);
        assert_eq!(s_bob.owner(), &bob);
        assert!(
            s_bob
                .search(SearchScope::AllRooms, None, "alice private", HistoryFilter::Messages, |_| None)
                .is_empty()
        );

        // Explicit mismatch eviction drops Bob when signed out.
        evict_if_owner_mismatch(None);
        let s_bob_fresh = session_for_account(&bob);
        assert!(!Arc::ptr_eq(&s_bob, &s_bob_fresh));
    }

    #[test]
    fn large_multi_room_index_queries_accurately_and_handles_utd_recovery() {
        let mut index = AccountSearchIndex::new();
        let names = BTreeMap::new();
        let rooms: Vec<OwnedRoomId> = (0..5)
            .map(|i| OwnedRoomId::try_from(format!("!room_{i}:example.org")).unwrap())
            .collect();

        // Insert 1,500 messages across 5 rooms plus a locked UTD event that later decrypts.
        for i in 0..1500usize {
            let room = &rooms[i % rooms.len()];
            let body = if i == 777 {
                "Needle_Target_Alpha 极速搜索基准"
            } else {
                "Routine background discussion message about sprint planning"
            };
            index.insert_raw_json(
                room,
                &format!("Room {}", i % rooms.len()),
                &make_text_json(&format!("$msg_{i}"), "@alice:example.org", body, 1000 + i as u64),
                false,
                &names,
                None,
            );
        }

        // Locked UTD event is not searchable initially, then becomes searchable once decrypted.
        let locked_json = make_text_json("$utd_1", "@alice:example.org", "Recovered E2EE Key 密钥", 5000);
        index.insert_raw_json(&rooms[0], "Room 0", &locked_json, true, &names, None);
        assert_eq!(index.stats(SearchScope::CurrentRoom, Some(&rooms[0])).locked_messages, 1);
        assert!(
            index
                .search(SearchScope::AllRooms, None, "recovered e2ee", HistoryFilter::Messages, |_| None)
                .is_empty()
        );

        // Once room keys arrive (locked = false), the same event_id is re-indexed and locked count drops to 0.
        assert!(index.insert_raw_json(&rooms[0], "Room 0", &locked_json, false, &names, None));
        assert_eq!(index.stats(SearchScope::CurrentRoom, Some(&rooms[0])).locked_messages, 0);
        let recovered = index.search(
            SearchScope::AllRooms,
            None,
            "recovered 密钥",
            HistoryFilter::Messages,
            |_| None,
        );
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0].id.as_str(), "$utd_1");

        // Multi-room needle query finds exact hit immediately.
        let hits = index.search(
            SearchScope::AllRooms,
            None,
            "极速 needle_target",
            HistoryFilter::Messages,
            |_| None,
        );
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id.as_str(), "$msg_777");
        assert_eq!(hits[0].room_id, rooms[777 % rooms.len()]);
    }

    #[test]
    fn same_batch_message_and_redaction_erases_fts_and_preserves_redacted_self_tombstone() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("same_batch.sqlite3");
        let user = owned_user_id!("@alice:example.org");
        let key = derive_account_index_key(&[0x33u8; 32], &user);
        let room = owned_room_id!("!batch:example.org");
        let names = BTreeMap::new();

        {
            let mut db = EncryptedSearchDb::open_at(&db_path, &user, &key).unwrap();
            let secure_delete: i64 = db
                .conn
                .pragma_query_value(None, "secure_delete", |r| r.get(0))
                .unwrap();
            assert_eq!(secure_delete, 1, "PRAGMA secure_delete must be ON");

            let mut index = AccountSearchIndex::new();
            let mut delta = PersistDelta::default();
            index.insert_raw_json(
                &room,
                "Batch Room",
                &make_text_json("$m1", "@alice:example.org", "SAME_BATCH_SECRET_ALPHA", 100),
                false,
                &names,
                Some(&mut delta),
            );
            index.insert_raw_json(
                &room,
                "Batch Room",
                &make_redaction_json("$r1", "$m1", true),
                false,
                &names,
                Some(&mut delta),
            );
            let self_redacted = serde_json::json!({
                "type": "m.room.message",
                "event_id": "$self_red",
                "sender": "@alice:example.org",
                "origin_server_ts": 105,
                "content": {},
                "unsigned": { "redacted_because": { "event_id": "$r_self" } }
            })
            .to_string();
            index.insert_raw_json(
                &room,
                "Batch Room",
                &self_redacted,
                false,
                &names,
                Some(&mut delta),
            );
            db.persist_delta(&delta).unwrap();

            // Redacted message must NEVER be re-inserted into blinded_fts in the same delta.
            assert!(
                db.query_blinded_fts("same_batch_secret_alpha", None)
                    .unwrap()
                    .is_empty()
            );
            let msg_rows: i64 = db
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM records WHERE kind = ?1",
                    [RECORD_KIND_MESSAGE],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(msg_rows, 0);
            let tombstone_rows: i64 = db
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM records WHERE kind = ?1",
                    [RECORD_KIND_REDACTED_SELF],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(tombstone_rows, 1);
            db.checkpoint().unwrap();
        }

        // Reopen and hydrate: redacted message stays gone and RedactedSelf tombstone survived.
        let db = EncryptedSearchDb::open_at(&db_path, &user, &key).unwrap();
        let mut restored = AccountSearchIndex::new();
        db.hydrate_into(&mut restored).unwrap();
        assert!(
            restored
                .search(
                    SearchScope::AllRooms,
                    None,
                    "same_batch_secret_alpha",
                    HistoryFilter::Messages,
                    |_| None,
                )
                .is_empty()
        );
        assert!(restored.is_event_redacted(&room, &OwnedEventId::try_from("$self_red").unwrap()));
    }

    #[test]
    fn redacting_edited_message_erases_child_edits_from_ram_and_sqlite() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("child_edits.sqlite3");
        let user = owned_user_id!("@alice:example.org");
        let key = derive_account_index_key(&[0x55u8; 32], &user);
        let room = owned_room_id!("!edits:example.org");
        let names = BTreeMap::new();

        {
            let mut db = EncryptedSearchDb::open_at(&db_path, &user, &key).unwrap();
            let mut index = AccountSearchIndex::new();

            let mut delta1 = PersistDelta::default();
            index.insert_raw_json(
                &room,
                "Edits Room",
                &make_text_json("$parent", "@alice:example.org", "ORIGINAL_SECRET_111", 100),
                false,
                &names,
                Some(&mut delta1),
            );
            index.insert_raw_json(
                &room,
                "Edits Room",
                &make_edit_json("$edit_child", "$parent", "@alice:example.org", "EDITED_SECRET_222", 150),
                false,
                &names,
                Some(&mut delta1),
            );
            db.persist_delta(&delta1).unwrap();
            assert_eq!(db.query_blinded_fts("edited_secret_222", None).unwrap().len(), 1);

            let mut delta2 = PersistDelta::default();
            index.insert_raw_json(
                &room,
                "Edits Room",
                &make_redaction_json("$r_parent", "$parent", true),
                false,
                &names,
                Some(&mut delta2),
            );
            db.persist_delta(&delta2).unwrap();

            // Verify RAM erasure of parent content and child edits.
            assert!(index.edits.is_empty());
            let doc_id = index.doc_by_key[&(room.clone(), OwnedEventId::try_from("$parent").unwrap())];
            let doc = &index.docs[doc_id as usize];
            assert!(doc.redacted);
            assert!(doc.original_content.body().is_empty());
            assert!(doc.effective_content.body().is_empty());
            assert!(doc.haystack_lower.is_empty());

            // Verify SQLite erasure of both parent message and child edit ciphertext + FTS.
            assert!(db.query_blinded_fts("original_secret_111", None).unwrap().is_empty());
            assert!(db.query_blinded_fts("edited_secret_222", None).unwrap().is_empty());
            let remaining_content_rows: i64 = db
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM records WHERE kind IN (?1, ?2)",
                    params![RECORD_KIND_MESSAGE, RECORD_KIND_EDIT],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(remaining_content_rows, 0);
            db.checkpoint().unwrap();
        }

        let raw = std::fs::read(&db_path).unwrap();
        assert!(!raw.windows(b"ORIGINAL_SECRET_111".len()).any(|w| w == b"ORIGINAL_SECRET_111"));
        assert!(!raw.windows(b"EDITED_SECRET_222".len()).any(|w| w == b"EDITED_SECRET_222"));

        let db = EncryptedSearchDb::open_at(&db_path, &user, &key).unwrap();
        let mut restored = AccountSearchIndex::new();
        db.hydrate_into(&mut restored).unwrap();
        assert!(
            restored
                .search(SearchScope::AllRooms, None, "edited_secret_222", HistoryFilter::Messages, |_| None)
                .is_empty()
        );
        assert!(
            restored
                .search(SearchScope::AllRooms, None, "original_secret_111", HistoryFilter::Messages, |_| None)
                .is_empty()
        );
    }

    #[test]
    fn in_place_redacted_self_on_already_indexed_event_erases_ram_and_sqlite() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("inplace.sqlite3");
        let user = owned_user_id!("@alice:example.org");
        let key = derive_account_index_key(&[0x77u8; 32], &user);
        let room = owned_room_id!("!inplace:example.org");
        let names = BTreeMap::new();

        let mut db = EncryptedSearchDb::open_at(&db_path, &user, &key).unwrap();
        let mut index = AccountSearchIndex::new();

        let mut delta1 = PersistDelta::default();
        assert!(index.insert_raw_json(
            &room,
            "InPlace Room",
            &make_text_json("$m_inplace", "@alice:example.org", "INPLACE_SECRET_999", 100),
            false,
            &names,
            Some(&mut delta1),
        ));
        assert!(index.insert_raw_json(
            &room,
            "InPlace Room",
            &make_edit_json("$e_inplace", "$m_inplace", "@alice:example.org", "INPLACE_EDIT_888", 120),
            false,
            &names,
            Some(&mut delta1),
        ));
        db.persist_delta(&delta1).unwrap();
        assert_eq!(
            index
                .search(SearchScope::AllRooms, None, "inplace_edit_888", HistoryFilter::Messages, |_| None)
                .len(),
            1
        );
        assert_eq!(db.query_blinded_fts("inplace_edit_888", None).unwrap().len(), 1);

        // Same event_id arrives again later with unsigned.redacted_because populated.
        let redacted_in_place = serde_json::json!({
            "type": "m.room.message",
            "event_id": "$m_inplace",
            "sender": "@alice:example.org",
            "origin_server_ts": 100,
            "content": {},
            "unsigned": {
                "redacted_because": {
                    "type": "m.room.redaction",
                    "event_id": "$r_because",
                    "redacts": "$m_inplace"
                }
            }
        })
        .to_string();
        let mut delta2 = PersistDelta::default();
        assert!(index.insert_raw_json(
            &room,
            "InPlace Room",
            &redacted_in_place,
            false,
            &names,
            Some(&mut delta2),
        ));
        db.persist_delta(&delta2).unwrap();

        // RAM and SQLite are erased, while the RedactedSelf tombstone is persisted.
        assert!(
            index
                .search(SearchScope::AllRooms, None, "inplace_edit_888", HistoryFilter::Messages, |_| None)
                .is_empty()
        );
        assert!(index.edits.is_empty());
        let doc_id = index.doc_by_key[&(room.clone(), OwnedEventId::try_from("$m_inplace").unwrap())];
        let doc = &index.docs[doc_id as usize];
        assert!(doc.redacted);
        assert!(doc.original_content.body().is_empty());
        assert!(doc.effective_content.body().is_empty());
        assert!(db.query_blinded_fts("inplace_secret_999", None).unwrap().is_empty());
        assert!(db.query_blinded_fts("inplace_edit_888", None).unwrap().is_empty());
        let content_rows: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM records WHERE kind IN (?1, ?2)",
                params![RECORD_KIND_MESSAGE, RECORD_KIND_EDIT],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(content_rows, 0);
        let tombstone_rows: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM records WHERE kind = ?1",
                [RECORD_KIND_REDACTED_SELF],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(tombstone_rows, 1);

        // Rescanning the already-redacted event again is a no-op.
        let mut delta3 = PersistDelta::default();
        assert!(!index.insert_raw_json(
            &room,
            "InPlace Room",
            &redacted_in_place,
            false,
            &names,
            Some(&mut delta3),
        ));
        assert!(delta3.is_empty());

        // Hydrating into a fresh index keeps the event redacted and unsearchable.
        let mut restored = AccountSearchIndex::new();
        db.hydrate_into(&mut restored).unwrap();
        assert!(restored.is_event_redacted(&room, &OwnedEventId::try_from("$m_inplace").unwrap()));
        assert!(
            restored
                .search(SearchScope::AllRooms, None, "inplace", HistoryFilter::Messages, |_| None)
                .is_empty()
        );
    }
}
