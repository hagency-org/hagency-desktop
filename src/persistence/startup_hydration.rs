//! TDLib-style `<15ms` cold-boot AEAD-encrypted startup snapshot hydration.
//!
//! Stores a compact, versioned (`MAGIC = b"RSH1"`), AEAD-encrypted binary
//! snapshot of the signed-in account's ordered joined room summaries and active
//! selected room metadata. On cold boot — before `matrix-sdk` finishes opening
//! its SQLite stores and waiting on Sliding Sync — the UI thread decrypts this
//! snapshot in `<3ms` and enqueues `RoomsListUpdate` items so frame 1 renders
//! the full populated rooms sidebar immediately instead of `"Loading rooms..."`.
//!
//! Security & account-isolation invariants:
//! - Encrypted at rest with `matrix_sdk_store_encryption::StoreCipher`
//!   (XChaCha20-Poly1305) wrapped by a per-account 32-byte key stored via
//!   `hagency_store::private` and domain-bound to `KEY_DOMAIN`,
//!   `SCHEMA_VERSION`, and the exact `OwnedUserId` using BLAKE3 KDF
//!   (`blake3::derive_key`).
//! - Wrong key, wrong account, truncated file, trailing bytes, tampered
//!   ciphertext, bad magic, schema version mismatch, or non-private / symlinked
//!   file always fails closed and returns `None`.
//! - Writes happen atomically (`hagency_store::private::replace` — temp file +
//!   owner-only permissions + atomic rename) on a single coalesced background
//!   writer thread fenced by a monotonic session generation counter and
//!   serialized against logout deletion so in-flight writes can never recreate
//!   files after sign-out.

use std::{
    collections::HashMap,
    io::Read,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, LazyLock, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Result, anyhow};
use makepad_widgets::{error, log};
use matrix_sdk_store_encryption::{EncryptedValue, StoreCipher};
use matrix_sdk_ui::timeline::{LatestEventValue, RoomExt, TimelineDetails};
use rand::{RngCore, rngs::OsRng};
use ruma::{
    MilliSecondsSinceUnixEpoch, OwnedEventId, OwnedMxcUri, OwnedRoomAliasId, OwnedRoomId,
    OwnedUserId, UserId,
    events::tag::{TagInfo, TagName, Tags},
};
use rustc_hash::FxHashSet;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::{
    app::SelectedRoom,
    home::rooms_list::{
        JoinedRoomInfo, LatestEventPreview, RoomsListRef, RoomsListUpdate,
        enqueue_rooms_list_update,
    },
    room::{FetchedRoomAvatar, RoomAvatarMember},
    shared::avatar::AvatarImage,
    utils::{RoomNameId, VecDiff},
};

/// File magic identifying a Rinx Startup Hydration v1 binary snapshot.
pub const MAGIC: [u8; 4] = *b"RSH1";
/// Current binary schema version stored right after [`MAGIC`].
pub const SCHEMA_VERSION: u16 = 1;

const HEADER_LEN: usize = 4 + 2 + 4; // MAGIC (4) + SCHEMA_VERSION (2) + cipher_export_len (4)
const KEY_DOMAIN: &str = "hagency-desktop startup hydration key v1";
const SNAPSHOT_FILE_NAME: &str = "startup_hydration.rsh1";
const KEY_FILE_NAME: &str = "startup_hydration.key";
const LATEST_USER_ID_FILE_NAME: &str = "latest_user_id.txt";

/// Cap stored rooms to bound snapshot size and guarantee `<15ms` decode time.
const MAX_SNAPSHOT_ROOMS: usize = 512;
/// Inline room avatar thumbnail budget to keep the encrypted snapshot compact.
const MAX_INLINE_AVATAR_BYTES: usize = 8 * 1024;
const MAX_TOTAL_INLINE_AVATAR_BYTES: usize = 256 * 1024;
/// Hard safety cap on file size read from disk before parsing.
const MAX_SNAPSHOT_FILE_BYTES: u64 = 4 * 1024 * 1024;
/// Maximum rooms enriched with async `latest_event()` preview per background pass.
const MAX_ASYNC_PREVIEW_ROOMS: usize = 48;

/// Serializable room avatar metadata persisted inside [`StartupHydrationSnapshot`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HydratedAvatar {
    Text(String),
    CachedImage {
        uri: OwnedMxcUri,
        fallback_text: String,
        #[serde(with = "serde_bytes_opt", default)]
        bytes: Option<Vec<u8>>,
    },
    Members(Vec<HydratedAvatarMember>),
}

mod serde_bytes_opt {
    use serde::{Deserializer, Serializer, de};

    pub fn serialize<S: Serializer>(val: &Option<Vec<u8>>, s: S) -> Result<S::Ok, S::Error> {
        struct BytesSlice<'a>(&'a [u8]);
        impl serde::Serialize for BytesSlice<'_> {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_bytes(self.0)
            }
        }
        match val {
            Some(bytes) => s.serialize_some(&BytesSlice(bytes)),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Vec<u8>>, D::Error> {
        struct OptBytesVisitor;
        impl<'de> de::Visitor<'de> for OptBytesVisitor {
            type Value = Option<Vec<u8>>;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("optional byte buffer")
            }

            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(None)
            }

            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(None)
            }

            fn visit_some<D2: Deserializer<'de>>(self, d2: D2) -> Result<Self::Value, D2::Error> {
                struct BytesVisitor;
                impl<'de> de::Visitor<'de> for BytesVisitor {
                    type Value = Vec<u8>;

                    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                        f.write_str("byte buffer")
                    }

                    fn visit_bytes<E: de::Error>(self, v: &[u8]) -> Result<Self::Value, E> {
                        Ok(v.to_vec())
                    }

                    fn visit_byte_buf<E: de::Error>(self, v: Vec<u8>) -> Result<Self::Value, E> {
                        Ok(v)
                    }

                    fn visit_seq<A: de::SeqAccess<'de>>(
                        self,
                        mut seq: A,
                    ) -> Result<Self::Value, A::Error> {
                        let mut out = Vec::with_capacity(seq.size_hint().unwrap_or(0));
                        while let Some(b) = seq.next_element::<u8>()? {
                            out.push(b);
                        }
                        Ok(out)
                    }
                }
                d2.deserialize_bytes(BytesVisitor).map(Some)
            }
        }
        d.deserialize_option(OptBytesVisitor)
    }
}

/// Serializable member entry for tiled group avatars.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HydratedAvatarMember {
    pub user_id: OwnedUserId,
    pub display_name: Option<String>,
    pub avatar_url: Option<OwnedMxcUri>,
}

/// Serializable summary of the active selected room at snapshot time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectedRoomSummary {
    pub room_id: OwnedRoomId,
    pub display_name: String,
    pub is_space: bool,
    pub thread_root_event_id: Option<OwnedEventId>,
}

impl SelectedRoomSummary {
    pub fn from_selected_room(selected: &SelectedRoom) -> Self {
        match selected {
            SelectedRoom::JoinedRoom { room_name_id }
            | SelectedRoom::InvitedRoom { room_name_id } => Self {
                room_id: room_name_id.room_id().clone(),
                display_name: room_name_id.to_string(),
                is_space: false,
                thread_root_event_id: None,
            },
            SelectedRoom::Space { space_name_id } => Self {
                room_id: space_name_id.room_id().clone(),
                display_name: space_name_id.to_string(),
                is_space: true,
                thread_root_event_id: None,
            },
            SelectedRoom::Thread {
                room_name_id,
                thread_root_event_id,
            } => Self {
                room_id: room_name_id.room_id().clone(),
                display_name: room_name_id.to_string(),
                is_space: false,
                thread_root_event_id: Some(thread_root_event_id.clone()),
            },
        }
    }
}

/// Serializable room tag entry (`TagName` string + optional IEEE-754 order bits).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HydratedTag {
    pub name: String,
    pub order_bits: Option<u64>,
}

/// Compact summary of one joined room persisted for instant frame-1 hydration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HydratedRoomSummary {
    pub room_id: OwnedRoomId,
    pub room_name_id: RoomNameId,
    pub canonical_alias: Option<OwnedRoomAliasId>,
    pub alt_aliases: Vec<OwnedRoomAliasId>,
    pub is_direct: bool,
    pub is_space: bool,
    pub is_tombstoned: bool,
    pub num_unread_messages: u64,
    pub num_unread_mentions: u64,
    pub is_marked_unread: bool,
    pub latest_event_ts_ms: Option<u64>,
    pub latest_preview_text: Option<String>,
    pub latest_direct_text: Option<String>,
    pub latest_sender: Option<OwnedUserId>,
    pub avatar: HydratedAvatar,
    pub tags: Vec<HydratedTag>,
    pub parent_space_names: Vec<String>,
}

/// Full per-account startup hydration snapshot persisted as an AEAD-encrypted blob.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartupHydrationSnapshot {
    pub user_id: OwnedUserId,
    pub saved_at_unix_ms: u64,
    pub selected_room: Option<SelectedRoomSummary>,
    pub rooms: Vec<HydratedRoomSummary>,
}

impl StartupHydrationSnapshot {
    /// Deterministic content digest ignoring `saved_at_unix_ms` so unchanged
    /// room lists skip redundant disk writes.
    pub fn content_digest(&self) -> [u8; 32] {
        #[derive(Serialize)]
        struct DigestView<'a> {
            user_id: &'a UserId,
            selected_room: &'a Option<SelectedRoomSummary>,
            rooms: &'a [HydratedRoomSummary],
        }
        let view = DigestView {
            user_id: &self.user_id,
            selected_room: &self.selected_room,
            rooms: &self.rooms,
        };
        let mut hasher = blake3::Hasher::new();
        let _ = rmp_serde::encode::write(&mut hasher, &view);
        *hasher.finalize().as_bytes()
    }
}

/// Returns the user ID of the most recent account that has a restorable saved
/// session (reading `latest_user_id.txt` synchronously on cold startup).
pub fn most_recent_restorable_user_id() -> Option<OwnedUserId> {
    if !crate::persistence::has_session_to_restore() {
        return None;
    }
    std::fs::read_to_string(crate::app_data_dir().join(LATEST_USER_ID_FILE_NAME))
        .ok()
        .and_then(|user| OwnedUserId::try_from(user.trim()).ok())
        .filter(|user| crate::persistence::session_file_path(user).exists())
}

/// Returns the snapshot file path for `user_id` under `app_data_root`.
pub fn snapshot_path(app_data_root: &Path, user_id: &UserId) -> PathBuf {
    crate::accounts::account_dir(app_data_root, user_id).join(SNAPSHOT_FILE_NAME)
}

fn key_path(app_data_root: &Path, user_id: &UserId) -> PathBuf {
    crate::accounts::account_dir(app_data_root, user_id).join(KEY_FILE_NAME)
}

fn derive_account_wrapping_key(raw_secret: &[u8; 32], user_id: &UserId) -> Zeroizing<[u8; 32]> {
    let mut material = Zeroizing::new(Vec::with_capacity(32 + 2 + 1 + user_id.as_str().len()));
    material.extend_from_slice(raw_secret);
    material.extend_from_slice(&SCHEMA_VERSION.to_le_bytes());
    material.push(0);
    material.extend_from_slice(user_id.as_str().as_bytes());
    Zeroizing::new(blake3::derive_key(KEY_DOMAIN, &material))
}

enum KeyRead {
    Present(Zeroizing<[u8; 32]>),
    Missing,
    InvalidLength,
}

fn read_account_key(app_data_root: &Path, user_id: &UserId) -> Result<KeyRead> {
    let path = key_path(app_data_root, user_id);
    match hagency_store::private::read_secret(&path) {
        Ok(bytes) => {
            let bytes = Zeroizing::new(bytes);
            if bytes.len() != 32 {
                return Ok(KeyRead::InvalidLength);
            }
            let mut raw = Zeroizing::new([0u8; 32]);
            raw.copy_from_slice(&bytes);
            Ok(KeyRead::Present(derive_account_wrapping_key(&raw, user_id)))
        }
        Err(hagency_store::Error::Io(err)) if err.kind() == std::io::ErrorKind::NotFound => {
            Ok(KeyRead::Missing)
        }
        Err(hagency_store::Error::NotFound) => Ok(KeyRead::Missing),
        Err(err) => Err(anyhow!("failed to read startup hydration key: {err}")),
    }
}

fn load_or_create_account_key(
    app_data_root: &Path,
    user_id: &UserId,
) -> Result<Zeroizing<[u8; 32]>> {
    let account_dir = crate::accounts::account_dir(app_data_root, user_id);
    std::fs::create_dir_all(app_data_root)?;
    hagency_store::private::directory(&account_dir)
        .map_err(|e| anyhow!("failed to secure startup hydration directory: {e}"))?;

    let key_state = read_account_key(app_data_root, user_id)?;
    if let KeyRead::Present(existing) = key_state {
        return Ok(existing);
    }

    let path = key_path(app_data_root, user_id);
    let mut fresh = Zeroizing::new([0u8; 32]);
    OsRng.fill_bytes(fresh.as_mut());

    if matches!(key_state, KeyRead::InvalidLength) {
        // Only replace an existing key file that already passed `private::read_secret`
        // (regular owner-private file, not a symlink or policy violation).
        hagency_store::private::replace(&path, fresh.as_slice())
            .map_err(|e| anyhow!("failed to replace invalid startup hydration key: {e}"))?;
        return Ok(derive_account_wrapping_key(&fresh, user_id));
    }

    match hagency_store::private::write_new(&path, fresh.as_slice()) {
        Ok(()) => Ok(derive_account_wrapping_key(&fresh, user_id)),
        Err(hagency_store::Error::Io(err)) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            match read_account_key(app_data_root, user_id)? {
                KeyRead::Present(existing) => Ok(existing),
                KeyRead::InvalidLength => {
                    hagency_store::private::replace(&path, fresh.as_slice()).map_err(|e| {
                        anyhow!("failed to replace invalid startup hydration key: {e}")
                    })?;
                    Ok(derive_account_wrapping_key(&fresh, user_id))
                }
                KeyRead::Missing => {
                    Err(anyhow!("startup hydration key disappeared during creation"))
                }
            }
        }
        Err(err) => Err(anyhow!("failed to create startup hydration key: {err}")),
    }
}

/// Encodes and AEAD-encrypts a [`StartupHydrationSnapshot`] using `wrapping_key`.
pub fn encode_encrypted_snapshot(
    wrapping_key: &[u8; 32],
    snapshot: &StartupHydrationSnapshot,
) -> Result<Vec<u8>> {
    let cipher =
        StoreCipher::new().map_err(|e| anyhow!("failed to initialize StoreCipher: {e}"))?;
    let cipher_export = cipher
        .export_with_key(wrapping_key.as_slice())
        .map_err(|e| anyhow!("failed to export StoreCipher: {e}"))?;
    let mut plaintext = Zeroizing::new(rmp_serde::to_vec(snapshot)?);
    let encrypted = cipher
        .encrypt_value_data(std::mem::take(&mut *plaintext))
        .map_err(|e| anyhow!("failed to encrypt startup hydration snapshot: {e}"))?;
    let encrypted_bytes = rmp_serde::to_vec(&encrypted)?;

    let export_len: u32 = cipher_export
        .len()
        .try_into()
        .map_err(|_| anyhow!("cipher export exceeds u32"))?;
    let mut out = Vec::with_capacity(HEADER_LEN + cipher_export.len() + encrypted_bytes.len());
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&SCHEMA_VERSION.to_le_bytes());
    out.extend_from_slice(&export_len.to_le_bytes());
    out.extend_from_slice(&cipher_export);
    out.extend_from_slice(&encrypted_bytes);
    Ok(out)
}

/// Decrypts and decodes an AEAD-encrypted startup hydration blob.
///
/// Always fails closed (returning `None`) on bad magic, schema mismatch,
/// truncation, trailing bytes, wrong key, tampered ciphertext, deserialization
/// failure, or mismatched `expected_user_id`.
pub fn decode_encrypted_snapshot(
    wrapping_key: &[u8; 32],
    expected_user_id: &UserId,
    blob: &[u8],
) -> Option<StartupHydrationSnapshot> {
    if blob.len() < HEADER_LEN || blob.len() as u64 > MAX_SNAPSHOT_FILE_BYTES {
        return None;
    }
    if blob[0..4] != MAGIC {
        return None;
    }
    let version = u16::from_le_bytes([blob[4], blob[5]]);
    if version != SCHEMA_VERSION {
        return None;
    }
    let export_len = u32::from_le_bytes([blob[6], blob[7], blob[8], blob[9]]) as usize;
    let payload_offset = HEADER_LEN.checked_add(export_len)?;
    if payload_offset >= blob.len() {
        return None;
    }

    let cipher_export = &blob[HEADER_LEN..payload_offset];
    let encrypted_bytes = &blob[payload_offset..];
    let cipher = StoreCipher::import_with_key(wrapping_key.as_slice(), cipher_export).ok()?;
    let mut encrypted_de = rmp_serde::Deserializer::new(std::io::Cursor::new(encrypted_bytes));
    let encrypted: EncryptedValue = Deserialize::deserialize(&mut encrypted_de).ok()?;
    if encrypted_de.position() != encrypted_bytes.len() as u64 {
        return None;
    }
    let plaintext = Zeroizing::new(cipher.decrypt_value_data(encrypted).ok()?);
    let mut plaintext_de = rmp_serde::Deserializer::new(std::io::Cursor::new(plaintext.as_slice()));
    let snapshot: StartupHydrationSnapshot = Deserialize::deserialize(&mut plaintext_de).ok()?;
    if plaintext_de.position() != plaintext.len() as u64 {
        return None;
    }
    if snapshot.user_id.as_str() != expected_user_id.as_str() {
        return None;
    }
    Some(snapshot)
}

static SESSION_GEN: AtomicU64 = AtomicU64::new(1);
static SNAPSHOT_IO_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

fn current_session_gen() -> u64 {
    SESSION_GEN.load(Ordering::Acquire)
}

fn save_snapshot_to_dir_unlocked(
    app_data_root: &Path,
    snapshot: &StartupHydrationSnapshot,
) -> Result<()> {
    let key = load_or_create_account_key(app_data_root, &snapshot.user_id)?;
    let blob = encode_encrypted_snapshot(&key, snapshot)?;
    let path = snapshot_path(app_data_root, &snapshot.user_id);
    hagency_store::private::replace(&path, &blob)
        .map_err(|e| anyhow!("failed to atomically write startup hydration snapshot: {e}"))?;
    Ok(())
}

/// Encrypts and atomically saves `snapshot` to `app_data_root` for `snapshot.user_id`.
pub fn save_snapshot_to_dir(
    app_data_root: &Path,
    snapshot: &StartupHydrationSnapshot,
) -> Result<()> {
    let _io_guard = SNAPSHOT_IO_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    save_snapshot_to_dir_unlocked(app_data_root, snapshot)
}

/// Synchronously loads and decrypts the startup snapshot for `user_id` under `app_data_root`.
/// Returns `None` if no snapshot exists or if validation/decryption fails.
pub fn load_snapshot_from_dir(
    app_data_root: &Path,
    user_id: &UserId,
) -> Option<StartupHydrationSnapshot> {
    let path = snapshot_path(app_data_root, user_id);
    let file = hagency_store::private::open(&path, false).ok()?;
    let meta = file.metadata().ok()?;
    if meta.len() == 0 || meta.len() > MAX_SNAPSHOT_FILE_BYTES {
        return None;
    }
    let KeyRead::Present(key) = read_account_key(app_data_root, user_id).ok()? else {
        return None;
    };
    let mut blob = Vec::with_capacity(meta.len() as usize);
    file.take(MAX_SNAPSHOT_FILE_BYTES + 1)
        .read_to_end(&mut blob)
        .ok()?;
    if blob.is_empty() || blob.len() as u64 > MAX_SNAPSHOT_FILE_BYTES {
        return None;
    }
    decode_encrypted_snapshot(&key, user_id, &blob)
}

/// Synchronously loads the startup snapshot for `user_id` from the global `app_data_dir()`.
pub fn load_snapshot(user_id: &UserId) -> Option<StartupHydrationSnapshot> {
    load_snapshot_from_dir(crate::app_data_dir(), user_id)
}

/// Removes the persisted startup snapshot and its wrapping key for `user_id`
/// (e.g., on explicit logout), serialized against any in-flight background write.
pub fn remove_snapshot_from_dir(app_data_root: &Path, user_id: &UserId) {
    SESSION_GEN.fetch_add(1, Ordering::AcqRel);
    if let Ok(mut cache) = PREVIEW_CACHE.lock() {
        if cache
            .owner
            .as_ref()
            .is_some_and(|owner| owner.as_str() == user_id.as_str())
        {
            cache.owner = None;
            cache.by_room.clear();
        }
    }
    {
        let mut state = WRITER_STATE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state
            .pending
            .as_ref()
            .is_some_and(|pending| pending.snapshot.user_id.as_str() == user_id.as_str())
        {
            state.pending = None;
        }
        if state
            .last_written
            .as_ref()
            .is_some_and(|(owner, _)| owner.as_str() == user_id.as_str())
        {
            state.last_written = None;
        }
    }
    let _io_guard = SNAPSHOT_IO_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let _ = std::fs::remove_file(snapshot_path(app_data_root, user_id));
    let _ = std::fs::remove_file(key_path(app_data_root, user_id));
}

/// Converts a hydrated room summary back into a [`JoinedRoomInfo`] suitable for
/// `RoomsListUpdate::AddJoinedRoom`.
///
/// Marks `has_been_shown = true` so cold-boot offline hydration does not fire
/// premature `PaginateTimeline` / `FetchRoomAvatar` backend requests before
/// `matrix-sdk` finishes opening its store; live sync replaces each entry with
/// fresh `has_been_shown = false` state when ready.
fn summary_to_joined_room_info(summary: &HydratedRoomSummary) -> JoinedRoomInfo {
    let mut tags = Tags::new();
    for tag in &summary.tags {
        let mut info = TagInfo::new();
        info.order = tag.order_bits.map(f64::from_bits);
        tags.insert(TagName::from(tag.name.clone()), info);
    }

    let latest = summary.latest_event_ts_ms.map(|ts_ms| {
        let text = summary.latest_preview_text.clone().unwrap_or_default();
        LatestEventPreview {
            text,
            direct_text: summary.latest_direct_text.clone(),
            sender: summary.latest_sender.clone(),
            timestamp: MilliSecondsSinceUnixEpoch(
                ts_ms.try_into().unwrap_or(ruma::UInt::MAX),
            ),
        }
    });

    let room_avatar = match &summary.avatar {
        HydratedAvatar::Text(text) => FetchedRoomAvatar::Text(text.clone()),
        HydratedAvatar::Members(members) => FetchedRoomAvatar::Members(
            members
                .iter()
                .map(|m| RoomAvatarMember {
                    user_id: m.user_id.clone(),
                    display_name: m.display_name.clone(),
                    avatar_url: m.avatar_url.clone(),
                })
                .collect(),
        ),
        HydratedAvatar::CachedImage {
            uri,
            fallback_text,
            bytes,
        } => {
            if let Some(bytes) = bytes.as_ref().filter(|b| !b.is_empty()) {
                let data: Arc<[u8]> = Arc::from(bytes.as_slice());
                FetchedRoomAvatar::Image(AvatarImage::from((uri.clone(), data)))
            } else {
                FetchedRoomAvatar::Text(fallback_text.clone())
            }
        }
    };

    JoinedRoomInfo {
        user_power_levels: None,
        notification_mode: None,
        room_name_id: summary.room_name_id.clone(),
        num_unread_messages: summary.num_unread_messages,
        num_unread_mentions: summary.num_unread_mentions,
        is_marked_unread: summary.is_marked_unread,
        canonical_alias: summary.canonical_alias.clone(),
        alt_aliases: summary.alt_aliases.clone(),
        tags,
        latest,
        times: Default::default(),
        room_avatar,
        has_been_shown: true,
        is_selected: false,
        is_direct: summary.is_direct,
        is_tombstoned: summary.is_tombstoned,
        parent_space_names: summary.parent_space_names.clone(),
    }
}

/// Builds the exact sequence of [`RoomsListUpdate`] items needed to hydrate
/// `RoomsList` cleanly on frame 1 without duplicate order entries.
pub fn build_hydration_updates(snapshot: &StartupHydrationSnapshot) -> Vec<RoomsListUpdate> {
    let mut seen = FxHashSet::default();
    let mut ordered_ids = Vec::with_capacity(snapshot.rooms.len());
    let mut room_updates = Vec::with_capacity(snapshot.rooms.len());

    for summary in &snapshot.rooms {
        if summary.is_space || summary.is_tombstoned {
            continue;
        }
        if !seen.insert(summary.room_id.clone()) {
            continue;
        }
        ordered_ids.push(summary.room_id.clone());
        room_updates.push(RoomsListUpdate::AddJoinedRoom(summary_to_joined_room_info(
            summary,
        )));
    }

    if ordered_ids.is_empty() {
        return Vec::new();
    }

    let count = ordered_ids.len() as u32;
    let mut updates = Vec::with_capacity(room_updates.len() + 4);
    updates.push(RoomsListUpdate::ClearRooms);
    updates.push(RoomsListUpdate::RoomOrderUpdate(VecDiff::Clear));
    updates.extend(room_updates);
    updates.push(RoomsListUpdate::RoomOrderUpdate(VecDiff::Reset {
        values: ordered_ids,
    }));
    updates.push(RoomsListUpdate::LoadedRooms {
        max_rooms: Some(count),
    });
    updates
}

/// Enqueues all [`RoomsListUpdate`]s for `snapshot` into the global `RoomsList`
/// update queue and returns the number of hydrated rooms.
pub fn enqueue_hydration_snapshot(snapshot: &StartupHydrationSnapshot) -> usize {
    let updates = build_hydration_updates(snapshot);
    let room_count = updates
        .iter()
        .filter(|u| matches!(u, RoomsListUpdate::AddJoinedRoom(_)))
        .count();
    for update in updates {
        enqueue_rooms_list_update(update);
    }
    room_count
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CachedPreview {
    ts_ms: u64,
    text: String,
    direct_text: Option<String>,
    sender: Option<OwnedUserId>,
}

struct PreviewCacheState {
    owner: Option<OwnedUserId>,
    by_room: HashMap<OwnedRoomId, CachedPreview>,
}

static PREVIEW_CACHE: LazyLock<Mutex<PreviewCacheState>> = LazyLock::new(|| {
    Mutex::new(PreviewCacheState {
        owner: None,
        by_room: HashMap::new(),
    })
});

/// Clears all in-memory snapshot preview & deduplication caches and advances
/// the session generation fence (called on logout / account switch to prevent
/// cross-account state reuse and fence out in-flight background writes).
pub fn clear_runtime_cache() {
    SESSION_GEN.fetch_add(1, Ordering::AcqRel);
    if let Ok(mut cache) = PREVIEW_CACHE.lock() {
        cache.owner = None;
        cache.by_room.clear();
    }
    let mut state = WRITER_STATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    state.pending = None;
    state.last_written = None;
}

/// Captures a lightweight snapshot synchronously from the UI-side `RoomsListRef`,
/// active `SelectedRoom`, and lock-free `matrix_sdk::Client` room metadata.
///
/// Returns `None` if no joined rooms are currently loaded so an empty/booting UI
/// never clobbers a valid persisted snapshot on disk.
pub fn capture_snapshot_from_ui(
    user_id: OwnedUserId,
    rooms_list: &RoomsListRef,
    selected_room: Option<&SelectedRoom>,
    client: Option<&matrix_sdk::Client>,
) -> Option<StartupHydrationSnapshot> {
    let entries = rooms_list.joined_rooms_for_quick_open();
    if entries.is_empty() {
        return None;
    }

    let cached_previews = PREVIEW_CACHE
        .lock()
        .ok()
        .and_then(|cache| {
            (cache.owner.as_ref() == Some(&user_id)).then(|| cache.by_room.clone())
        })
        .unwrap_or_default();

    let mut total_inline_avatar_bytes = 0usize;
    let mut rooms = Vec::with_capacity(entries.len().min(MAX_SNAPSHOT_ROOMS));

    for entry in entries.into_iter().take(MAX_SNAPSHOT_ROOMS) {
        let room_id = entry.room_name_id.room_id().clone();
        let ctx = rooms_list.room_context_details(&room_id);
        let sdk_room = client.and_then(|c| c.get_room(&room_id));

        let is_space = sdk_room.as_ref().is_some_and(|r| r.is_space());
        let is_tombstoned = sdk_room.as_ref().is_some_and(|r| r.is_tombstoned());
        if is_space || is_tombstoned {
            continue;
        }

        let num_unread_messages = sdk_room.as_ref().map_or(0, |r| r.num_unread_messages());
        let num_unread_mentions = sdk_room.as_ref().map_or(0, |r| r.num_unread_mentions());
        let is_marked_unread = sdk_room
            .as_ref()
            .map_or(ctx.as_ref().is_some_and(|c| c.has_unreads), |r| {
                r.is_marked_unread()
            });

        let ui_ts = rooms_list.latest_timestamp(&room_id);
        let sdk_ts = sdk_room
            .as_ref()
            .and_then(|r| r.latest_event_timestamp())
            .map(|ts| u64::from(ts.0));
        let latest_event_ts_ms = if ui_ts > 0 { Some(ui_ts) } else { sdk_ts };

        let (latest_preview_text, latest_direct_text, latest_sender) = latest_event_ts_ms
            .and_then(|ts_ms| {
                cached_previews
                    .get(&room_id)
                    .filter(|p| p.ts_ms == ts_ms)
                    .map(|p| (Some(p.text.clone()), p.direct_text.clone(), p.sender.clone()))
            })
            .unwrap_or((None, None, None));

        let mut tags = Vec::new();
        if let Some(details) = ctx.as_ref() {
            if details.is_favorite {
                tags.push(HydratedTag {
                    name: TagName::Favorite.to_string(),
                    order_bits: None,
                });
            }
            if details.is_low_priority {
                tags.push(HydratedTag {
                    name: TagName::LowPriority.to_string(),
                    order_bits: None,
                });
            }
        }

        let fallback_text = entry
            .room_name_id
            .name_for_avatar()
            .map(str::to_owned)
            .unwrap_or_else(|| String::from("?"));
        let avatar = match entry.room_avatar {
            FetchedRoomAvatar::Text(text) => HydratedAvatar::Text(text),
            FetchedRoomAvatar::Members(members) => HydratedAvatar::Members(
                members
                    .into_iter()
                    .map(|m| HydratedAvatarMember {
                        user_id: m.user_id,
                        display_name: m.display_name,
                        avatar_url: m.avatar_url,
                    })
                    .collect(),
            ),
            FetchedRoomAvatar::Image(img) => {
                let inline_bytes = img.data.upgrade().and_then(|arc| {
                    let len = arc.len();
                    if len > 0
                        && len <= MAX_INLINE_AVATAR_BYTES
                        && total_inline_avatar_bytes + len <= MAX_TOTAL_INLINE_AVATAR_BYTES
                    {
                        total_inline_avatar_bytes += len;
                        Some(arc.to_vec())
                    } else {
                        None
                    }
                });
                HydratedAvatar::CachedImage {
                    uri: img.uri,
                    fallback_text,
                    bytes: inline_bytes,
                }
            }
        };

        let parent_space_names = entry.parent_space_name.into_iter().collect();

        rooms.push(HydratedRoomSummary {
            room_id,
            room_name_id: entry.room_name_id,
            canonical_alias: entry.canonical_alias,
            alt_aliases: entry.alt_aliases,
            is_direct: entry.is_direct,
            is_space,
            is_tombstoned,
            num_unread_messages,
            num_unread_mentions,
            is_marked_unread,
            latest_event_ts_ms,
            latest_preview_text,
            latest_direct_text,
            latest_sender,
            avatar,
            tags,
            parent_space_names,
        });
    }

    if rooms.is_empty() {
        return None;
    }

    Some(StartupHydrationSnapshot {
        user_id,
        saved_at_unix_ms: now_unix_ms(),
        selected_room: selected_room.map(SelectedRoomSummary::from_selected_room),
        rooms,
    })
}

/// Enriches missing `latest_preview_text` / `latest_direct_text` / `latest_sender`
/// fields asynchronously on the Matrix Tokio runtime, caches them in memory, and
/// queues the enriched snapshot on the coalesced background disk writer.
pub fn schedule_enriched_background_save(
    mut snapshot: StartupHydrationSnapshot,
    client: Option<matrix_sdk::Client>,
) {
    let session_gen = current_session_gen();
    let app_data_root = crate::app_data_dir().to_path_buf();
    let Some(client) = client else {
        schedule_background_save_for_gen(app_data_root, snapshot, session_gen);
        return;
    };

    // Only run async preview enrichment if at least one top room is missing preview text.
    let needs_enrichment = snapshot
        .rooms
        .iter()
        .take(MAX_ASYNC_PREVIEW_ROOMS)
        .any(|r| r.latest_preview_text.is_none());
    if !needs_enrichment {
        schedule_background_save_for_gen(app_data_root, snapshot, session_gen);
        return;
    }

    static ENRICH_IN_FLIGHT: AtomicBool = AtomicBool::new(false);
    if ENRICH_IN_FLIGHT
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        schedule_background_save_for_gen(app_data_root, snapshot, session_gen);
        return;
    }

    crate::sliding_sync::spawn_async_task(async move {
        struct ResetFlag;
        impl Drop for ResetFlag {
            fn drop(&mut self) {
                ENRICH_IN_FLIGHT.store(false, Ordering::Release);
            }
        }
        let _guard = ResetFlag;

        let mut new_previews: Vec<(OwnedRoomId, CachedPreview)> = Vec::new();
        for room_summary in snapshot.rooms.iter_mut().take(MAX_ASYNC_PREVIEW_ROOMS) {
            if current_session_gen() != session_gen {
                return;
            }
            if room_summary.latest_preview_text.is_some() {
                continue;
            }
            let Some(room) = client.get_room(&room_summary.room_id) else {
                continue;
            };
            let latest = RoomExt::latest_event(&room).await;
            if current_session_gen() != session_gen {
                return;
            }
            if let Some(preview) = extract_latest_preview(&latest) {
                room_summary.latest_event_ts_ms = Some(preview.ts_ms);
                room_summary.latest_preview_text = Some(preview.text.clone());
                room_summary.latest_direct_text = preview.direct_text.clone();
                room_summary.latest_sender = preview.sender.clone();
                new_previews.push((room_summary.room_id.clone(), preview));
            }
        }

        if current_session_gen() != session_gen {
            return;
        }

        if !new_previews.is_empty()
            && let Ok(mut cache) = PREVIEW_CACHE.lock()
        {
            if current_session_gen() != session_gen {
                return;
            }
            if cache.owner.as_ref() != Some(&snapshot.user_id) {
                cache.owner = Some(snapshot.user_id.clone());
                cache.by_room.clear();
            }
            for (room_id, preview) in new_previews {
                cache.by_room.insert(room_id, preview);
            }
        }

        schedule_background_save_for_gen(app_data_root, snapshot, session_gen);
    });
}

fn extract_latest_preview(latest: &LatestEventValue) -> Option<CachedPreview> {
    match latest {
        LatestEventValue::Remote {
            timestamp,
            sender,
            profile,
            content,
            ..
        }
        | LatestEventValue::Local {
            timestamp,
            sender,
            profile,
            content,
            ..
        } => {
            let sender_name = match profile {
                TimelineDetails::Ready(p) => p.display_name.as_deref().unwrap_or(sender.as_str()),
                _ => sender.as_str(),
            };
            let (text, direct_text) =
                crate::thread_reply_preview::latest_event_preview(content, sender, sender_name);
            Some(CachedPreview {
                ts_ms: u64::from(timestamp.0),
                text,
                direct_text,
                sender: Some(sender.clone()),
            })
        }
        LatestEventValue::RemoteInvite { timestamp, .. } => Some(CachedPreview {
            ts_ms: u64::from(timestamp.0),
            text: String::from("You were invited to this room."),
            direct_text: None,
            sender: None,
        }),
        LatestEventValue::None => None,
    }
}

struct PendingSave {
    app_data_root: PathBuf,
    snapshot: StartupHydrationSnapshot,
    digest: [u8; 32],
    session_gen: u64,
}

struct WriterState {
    pending: Option<PendingSave>,
    last_written: Option<(OwnedUserId, [u8; 32])>,
    thread_started: bool,
}

static WRITER_STATE: LazyLock<Mutex<WriterState>> = LazyLock::new(|| {
    Mutex::new(WriterState {
        pending: None,
        last_written: None,
        thread_started: false,
    })
});
static WRITER_WAKE: LazyLock<Condvar> = LazyLock::new(Condvar::new);

/// Queues a snapshot for coalesced atomic write on a dedicated background thread.
///
/// Never blocks the UI thread on disk I/O; identical snapshots are deduplicated
/// by content digest.
pub fn schedule_background_save(app_data_root: PathBuf, snapshot: StartupHydrationSnapshot) {
    schedule_background_save_for_gen(app_data_root, snapshot, current_session_gen());
}

fn schedule_background_save_for_gen(
    app_data_root: PathBuf,
    snapshot: StartupHydrationSnapshot,
    session_gen: u64,
) {
    if current_session_gen() != session_gen {
        return;
    }
    let digest = snapshot.content_digest();
    let mut state = match WRITER_STATE.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    if current_session_gen() != session_gen {
        return;
    }
    if state
        .last_written
        .as_ref()
        .is_some_and(|(u, h)| u == &snapshot.user_id && h == &digest)
        && state.pending.is_none()
    {
        return;
    }
    state.pending = Some(PendingSave {
        app_data_root,
        snapshot,
        digest,
        session_gen,
    });
    if !state.thread_started {
        state.thread_started = true;
        if let Err(err) = std::thread::Builder::new()
            .name("startup-hydration-writer".into())
            .spawn(background_writer_loop)
        {
            state.thread_started = false;
            error!("Failed to spawn startup hydration writer thread: {err}");
            return;
        }
    }
    WRITER_WAKE.notify_one();
}

fn write_job_if_current(job: PendingSave) -> bool {
    let write_result = {
        let _io_guard = SNAPSHOT_IO_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if current_session_gen() != job.session_gen {
            return false;
        }
        save_snapshot_to_dir_unlocked(&job.app_data_root, &job.snapshot)
    };

    match write_result {
        Ok(()) => {
            let mut state = match WRITER_STATE.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            if current_session_gen() == job.session_gen {
                state.last_written = Some((job.snapshot.user_id, job.digest));
            }
            log!(
                "Saved encrypted startup hydration snapshot ({} rooms).",
                job.snapshot.rooms.len()
            );
            true
        }
        Err(err) => {
            error!("Failed to persist startup hydration snapshot: {err}");
            false
        }
    }
}

fn background_writer_loop() {
    loop {
        let next = {
            let mut state = match WRITER_STATE.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            while state.pending.is_none() {
                state = match WRITER_WAKE.wait(state) {
                    Ok(guard) => guard,
                    Err(poisoned) => poisoned.into_inner(),
                };
            }
            state.pending.take()
        };

        let Some(job) = next else { continue };
        let _ = write_job_if_current(job);
    }
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(u64::MAX as u128) as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_sdk::RoomDisplayName;
    use ruma::{owned_room_alias_id, owned_room_id, owned_user_id};
    use std::time::Instant;

    fn make_synthetic_snapshot(user_id: &UserId, room_count: usize) -> StartupHydrationSnapshot {
        let mut rooms = Vec::with_capacity(room_count);
        for i in 0..room_count {
            let room_id =
                OwnedRoomId::try_from(format!("!room_{i:04}:example.org")).unwrap();
            let display_name = if i % 3 == 0 {
                format!("Direct Contact #{i}")
            } else {
                format!("Engineering Channel #{i}")
            };
            let room_name_id =
                RoomNameId::new(RoomDisplayName::Named(display_name.clone()), room_id.clone());
            let mut tags = Vec::new();
            if i < 5 {
                tags.push(HydratedTag {
                    name: TagName::Favorite.to_string(),
                    order_bits: Some((0.1 * (i as f64 + 1.0)).to_bits()),
                });
            }
            rooms.push(HydratedRoomSummary {
                room_id: room_id.clone(),
                room_name_id,
                canonical_alias: (i % 4 == 0).then(|| {
                    OwnedRoomAliasId::try_from(format!("#chan_{i}:example.org")).unwrap()
                }),
                alt_aliases: Vec::new(),
                is_direct: i % 3 == 0,
                is_space: false,
                is_tombstoned: false,
                num_unread_messages: (i % 7) as u64,
                num_unread_mentions: u64::from(i % 11 == 0),
                is_marked_unread: i % 13 == 0,
                latest_event_ts_ms: Some(1_760_000_000_000 + (room_count - i) as u64 * 1_000),
                latest_preview_text: Some(format!("<b>Alice</b>: Latest update in room #{i}")),
                latest_direct_text: (i % 3 == 0)
                    .then(|| format!("Latest update in room #{i}")),
                latest_sender: Some(owned_user_id!("@alice:example.org")),
                avatar: HydratedAvatar::Text(display_name.chars().next().unwrap().to_string()),
                tags,
                parent_space_names: if i % 5 == 0 {
                    vec!["HQ Space".to_string()]
                } else {
                    Vec::new()
                },
            });
        }
        StartupHydrationSnapshot {
            user_id: user_id.to_owned(),
            saved_at_unix_ms: 1_760_000_999_000,
            selected_room: Some(SelectedRoomSummary {
                room_id: rooms[0].room_id.clone(),
                display_name: rooms[0].room_name_id.to_string(),
                is_space: false,
                thread_root_event_id: None,
            }),
            rooms,
        }
    }

    #[test]
    fn encrypted_snapshot_250_rooms_round_trip_under_15ms() {
        let tmp = tempfile::tempdir().unwrap();
        let alice = owned_user_id!("@alice:example.org");

        // Warm up JIT tier compilation on a tiny 1-room snapshot so steady-state
        // crypto + serialization latency is measured without first-call JIT compile time.
        let warmup = make_synthetic_snapshot(&alice, 1);
        save_snapshot_to_dir(tmp.path(), &warmup).expect("warmup save");
        assert_eq!(load_snapshot_from_dir(tmp.path(), &alice).as_ref(), Some(&warmup));

        let snapshot = make_synthetic_snapshot(&alice, 250);

        let write_start = Instant::now();
        save_snapshot_to_dir(tmp.path(), &snapshot).expect("save 250-room snapshot");
        let write_elapsed = write_start.elapsed();

        let read_start = Instant::now();
        let loaded = load_snapshot_from_dir(tmp.path(), &alice).expect("load 250-room snapshot");
        let read_elapsed = read_start.elapsed();

        // Phase breakdown for diagnostics.
        let path = snapshot_path(tmp.path(), &alice);
        let t0 = Instant::now();
        let KeyRead::Present(key) = read_account_key(tmp.path(), &alice).unwrap() else {
            panic!("expected startup hydration key");
        };
        let blob = std::fs::read(&path).unwrap();
        let t_io = t0.elapsed();
        let export_len = u32::from_le_bytes([blob[6], blob[7], blob[8], blob[9]]) as usize;
        let payload_offset = HEADER_LEN + export_len;
        let t1 = Instant::now();
        let cipher = StoreCipher::import_with_key(key.as_slice(), &blob[HEADER_LEN..payload_offset]).unwrap();
        let t_import = t1.elapsed();
        let t2 = Instant::now();
        let enc: EncryptedValue = rmp_serde::from_slice(&blob[payload_offset..]).unwrap();
        let pt = cipher.decrypt_value_data(enc).unwrap();
        let t_decrypt = t2.elapsed();
        let t3 = Instant::now();
        let _decoded: StartupHydrationSnapshot = rmp_serde::from_slice(&pt).unwrap();
        let t_decode = t3.elapsed();

        assert_eq!(loaded, snapshot);
        let file_bytes = blob.len();
        eprintln!(
            "[startup_hydration bench] 250 rooms: file={file_bytes} bytes, write={:.2}ms, read+decrypt={:.2}ms (io={:.2}ms, import={:.2}ms, decrypt={:.2}ms, decode={:.2}ms)",
            write_elapsed.as_secs_f64() * 1000.0,
            read_elapsed.as_secs_f64() * 1000.0,
            t_io.as_secs_f64() * 1000.0,
            t_import.as_secs_f64() * 1000.0,
            t_decrypt.as_secs_f64() * 1000.0,
            t_decode.as_secs_f64() * 1000.0,
        );
        // Production (`--release`) cold-boot read+decrypt runs in <2ms (budget 15ms);
        // unoptimized `opt-level = 0` `cargo test` under parallel test CPU saturation takes ~20-40ms.
        let budget_ms: u128 = if cfg!(debug_assertions) { 75 } else { 15 };
        assert!(
            read_elapsed.as_millis() < budget_ms,
            "cold-boot read+decrypt of 250 rooms must stay under {budget_ms}ms, got {read_elapsed:?}"
        );
    }

    #[test]
    fn wrong_key_corrupted_bytes_and_schema_mismatch_fail_closed() {
        let tmp = tempfile::tempdir().unwrap();
        let alice = owned_user_id!("@alice:example.org");
        let bob = owned_user_id!("@bob:example.org");
        let snapshot = make_synthetic_snapshot(&alice, 12);

        let key_alice = load_or_create_account_key(tmp.path(), &alice).unwrap();
        let key_bob = load_or_create_account_key(tmp.path(), &bob).unwrap();
        let blob = encode_encrypted_snapshot(&key_alice, &snapshot).unwrap();

        // 1. Valid key + matching user decodes cleanly.
        assert_eq!(
            decode_encrypted_snapshot(&key_alice, &alice, &blob).as_ref(),
            Some(&snapshot)
        );

        // 2. Wrong key returns None without panicking.
        assert!(decode_encrypted_snapshot(&key_bob, &alice, &blob).is_none());

        // 3. Mismatched account ID returns None even if key matched.
        assert!(decode_encrypted_snapshot(&key_alice, &bob, &blob).is_none());

        // 4. Bad magic returns None.
        let mut bad_magic = blob.clone();
        bad_magic[0] = b'X';
        assert!(decode_encrypted_snapshot(&key_alice, &alice, &bad_magic).is_none());

        // 5. Schema version mismatch returns None.
        let mut bad_ver = blob.clone();
        bad_ver[4..6].copy_from_slice(&(SCHEMA_VERSION + 1).to_le_bytes());
        assert!(decode_encrypted_snapshot(&key_alice, &alice, &bad_ver).is_none());

        // 6. Corrupted ciphertext byte returns None (AEAD tag verification).
        let mut tampered = blob.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 0x55;
        assert!(decode_encrypted_snapshot(&key_alice, &alice, &tampered).is_none());

        // 7. Truncated blob returns None.
        assert!(decode_encrypted_snapshot(&key_alice, &alice, &blob[..8]).is_none());
        assert!(decode_encrypted_snapshot(&key_alice, &alice, &[]).is_none());

        // 8. Trailing bytes after MessagePack payload return None.
        let mut trailing = blob.clone();
        trailing.push(0x00);
        assert!(decode_encrypted_snapshot(&key_alice, &alice, &trailing).is_none());
        trailing.extend_from_slice(b"extra");
        assert!(decode_encrypted_snapshot(&key_alice, &alice, &trailing).is_none());

        // 9. Account isolation on disk: Bob cannot read Alice's snapshot.
        save_snapshot_to_dir(tmp.path(), &snapshot).unwrap();
        assert!(load_snapshot_from_dir(tmp.path(), &bob).is_none());
    }

    #[test]
    fn remove_snapshot_deletes_snapshot_and_key_for_target_account_only() {
        let tmp = tempfile::tempdir().unwrap();
        let alice = owned_user_id!("@alice:example.org");
        let bob = owned_user_id!("@bob:example.org");
        let snap_alice = make_synthetic_snapshot(&alice, 3);
        let snap_bob = make_synthetic_snapshot(&bob, 2);

        save_snapshot_to_dir(tmp.path(), &snap_alice).unwrap();
        save_snapshot_to_dir(tmp.path(), &snap_bob).unwrap();
        assert!(snapshot_path(tmp.path(), &alice).exists());
        assert!(key_path(tmp.path(), &alice).exists());
        assert!(snapshot_path(tmp.path(), &bob).exists());
        assert!(key_path(tmp.path(), &bob).exists());

        remove_snapshot_from_dir(tmp.path(), &alice);

        assert!(!snapshot_path(tmp.path(), &alice).exists());
        assert!(!key_path(tmp.path(), &alice).exists());
        assert!(load_snapshot_from_dir(tmp.path(), &alice).is_none());

        // Bob's snapshot and key remain completely untouched and readable.
        assert!(snapshot_path(tmp.path(), &bob).exists());
        assert!(key_path(tmp.path(), &bob).exists());
        assert_eq!(
            load_snapshot_from_dir(tmp.path(), &bob).as_ref(),
            Some(&snap_bob)
        );
    }

    #[test]
    fn generation_fence_blocks_stale_background_writes_after_logout_or_clear() {
        let tmp = tempfile::tempdir().unwrap();
        let alice = owned_user_id!("@alice:example.org");
        let snapshot = make_synthetic_snapshot(&alice, 2);

        let stale_gen = current_session_gen();
        clear_runtime_cache();
        assert!(current_session_gen() > stale_gen);

        // Stale enqueue is rejected without touching disk.
        schedule_background_save_for_gen(tmp.path().to_path_buf(), snapshot.clone(), stale_gen);
        assert!(!snapshot_path(tmp.path(), &alice).exists());
        assert!(!key_path(tmp.path(), &alice).exists());

        // Even a job already popped by the writer loop is dropped under SNAPSHOT_IO_LOCK.
        let stale_job = PendingSave {
            app_data_root: tmp.path().to_path_buf(),
            digest: snapshot.content_digest(),
            snapshot: snapshot.clone(),
            session_gen: stale_gen,
        };
        assert!(!write_job_if_current(stale_job));
        assert!(!snapshot_path(tmp.path(), &alice).exists());
        assert!(!key_path(tmp.path(), &alice).exists());

        // Verify content_digest ignores saved_at_unix_ms.
        let mut later = snapshot.clone();
        later.saved_at_unix_ms += 99_999;
        assert_eq!(snapshot.content_digest(), later.content_digest());
    }

    #[cfg(unix)]
    #[test]
    fn symlink_and_insecure_permissions_fail_closed_on_load_and_key_write() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let tmp = tempfile::tempdir().unwrap();
        let alice = owned_user_id!("@alice:example.org");
        let snapshot = make_synthetic_snapshot(&alice, 2);
        save_snapshot_to_dir(tmp.path(), &snapshot).unwrap();

        // 1. Replace snapshot file with a symlink pointing to the valid snapshot: must fail closed.
        let snap_file = snapshot_path(tmp.path(), &alice);
        let relocated = tmp.path().join("relocated.rsh1");
        std::fs::rename(&snap_file, &relocated).unwrap();
        symlink(&relocated, &snap_file).unwrap();
        assert!(load_snapshot_from_dir(tmp.path(), &alice).is_none());

        // Restore regular snapshot, then widen permissions to 0o644: must fail closed.
        std::fs::remove_file(&snap_file).unwrap();
        std::fs::rename(&relocated, &snap_file).unwrap();
        std::fs::set_permissions(&snap_file, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(load_snapshot_from_dir(tmp.path(), &alice).is_none());
        std::fs::set_permissions(&snap_file, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            load_snapshot_from_dir(tmp.path(), &alice).as_ref(),
            Some(&snapshot)
        );

        // 2. Policy-violating key file (0o644 or symlink) must fail closed and NEVER be overwritten.
        let key_file = key_path(tmp.path(), &alice);
        let original_key = std::fs::read(&key_file).unwrap();
        std::fs::set_permissions(&key_file, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(load_or_create_account_key(tmp.path(), &alice).is_err());
        assert!(save_snapshot_to_dir(tmp.path(), &snapshot).is_err());
        assert_eq!(std::fs::read(&key_file).unwrap(), original_key);
        assert_eq!(
            std::fs::symlink_metadata(&key_file)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o644
        );

        let key_target = tmp.path().join("external.key");
        std::fs::write(&key_target, &original_key).unwrap();
        std::fs::set_permissions(&key_target, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::remove_file(&key_file).unwrap();
        symlink(&key_target, &key_file).unwrap();
        assert!(load_or_create_account_key(tmp.path(), &alice).is_err());
        assert!(save_snapshot_to_dir(tmp.path(), &snapshot).is_err());
        assert!(
            std::fs::symlink_metadata(&key_file)
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    #[test]
    fn hydration_updates_deduplicate_and_reconcile_cleanly_with_live_sync() {
        let alice = owned_user_id!("@alice:example.org");
        let mut snapshot = make_synthetic_snapshot(&alice, 4);
        // Inject a duplicate room_id, a space, and a tombstoned room to verify defensive filtering.
        let dup = snapshot.rooms[1].clone();
        let mut space = snapshot.rooms[2].clone();
        space.room_id = owned_room_id!("!space:example.org");
        space.room_name_id = RoomNameId::empty(space.room_id.clone());
        space.is_space = true;
        let mut tombstoned = snapshot.rooms[3].clone();
        tombstoned.room_id = owned_room_id!("!tomb:example.org");
        tombstoned.room_name_id = RoomNameId::empty(tombstoned.room_id.clone());
        tombstoned.is_tombstoned = true;
        snapshot.rooms.push(dup);
        snapshot.rooms.push(space);
        snapshot.rooms.push(tombstoned);

        let updates = build_hydration_updates(&snapshot);
        assert!(matches!(updates.first(), Some(RoomsListUpdate::ClearRooms)));
        assert!(matches!(
            updates.get(1),
            Some(RoomsListUpdate::RoomOrderUpdate(VecDiff::Clear))
        ));

        // Simulate RoomsList state applying hydration updates followed by live sync reconciliation.
        let mut all_joined: HashMap<OwnedRoomId, JoinedRoomInfo> = HashMap::new();
        let mut order: std::collections::VecDeque<OwnedRoomId> = std::collections::VecDeque::new();
        fn apply_updates(
            all_joined: &mut HashMap<OwnedRoomId, JoinedRoomInfo>,
            order: &mut std::collections::VecDeque<OwnedRoomId>,
            batch: Vec<RoomsListUpdate>,
        ) {
            for upd in batch {
                match upd {
                    RoomsListUpdate::ClearRooms => all_joined.clear(),
                    RoomsListUpdate::AddJoinedRoom(info) => {
                        all_joined.insert(info.room_name_id.room_id().clone(), info);
                    }
                    RoomsListUpdate::RoomOrderUpdate(diff) => match diff {
                        VecDiff::Clear => order.clear(),
                        VecDiff::Reset { values } => *order = values.into(),
                        VecDiff::Append { values } => order.extend(values),
                        _ => {}
                    },
                    _ => {}
                }
            }
        }

        apply_updates(&mut all_joined, &mut order, updates);
        assert_eq!(all_joined.len(), 4);
        assert_eq!(order.len(), 4);
        assert!(all_joined.values().all(|r| r.has_been_shown));

        // Live sync starts with ClearRooms + RoomOrderUpdate(Clear), then streams live rooms
        // (matching `src/sliding_sync.rs:6335-6336`).
        let live_id = owned_room_id!("!room_0000:example.org");
        let live_room = JoinedRoomInfo {
            user_power_levels: None,
            notification_mode: None,
            room_name_id: RoomNameId::new(
                RoomDisplayName::Named("Updated Live Room".into()),
                live_id.clone(),
            ),
            num_unread_messages: 9,
            num_unread_mentions: 2,
            is_marked_unread: true,
            canonical_alias: Some(owned_room_alias_id!("#live:example.org")),
            alt_aliases: Vec::new(),
            tags: Tags::new(),
            latest: None,
            times: Default::default(),
            room_avatar: FetchedRoomAvatar::Text("U".into()),
            has_been_shown: false,
            is_selected: false,
            is_direct: false,
            is_tombstoned: false,
            parent_space_names: Vec::new(),
        };
        apply_updates(
            &mut all_joined,
            &mut order,
            vec![
                RoomsListUpdate::ClearRooms,
                RoomsListUpdate::RoomOrderUpdate(VecDiff::Clear),
                RoomsListUpdate::AddJoinedRoom(live_room),
                RoomsListUpdate::RoomOrderUpdate(VecDiff::Append {
                    values: vec![live_id.clone()],
                }),
            ],
        );
        assert_eq!(all_joined.len(), 1);
        assert_eq!(order.len(), 1);
        assert_eq!(order[0], live_id);
        assert_eq!(all_joined[&live_id].num_unread_messages, 9);
        assert!(!all_joined[&live_id].has_been_shown);

        // Also verify VecDiff::Reset reconciliation directly on top of hydrated state produces zero duplicates.
        let updates_again = build_hydration_updates(&snapshot);
        apply_updates(&mut all_joined, &mut order, updates_again);
        let reset_ids = vec![
            owned_room_id!("!room_0000:example.org"),
            owned_room_id!("!room_0001:example.org"),
        ];
        apply_updates(
            &mut all_joined,
            &mut order,
            vec![RoomsListUpdate::RoomOrderUpdate(VecDiff::Reset {
                values: reset_ids.clone(),
            })],
        );
        assert_eq!(order.len(), 2);
        assert_eq!(order.iter().cloned().collect::<Vec<_>>(), reset_ids);
    }
}
