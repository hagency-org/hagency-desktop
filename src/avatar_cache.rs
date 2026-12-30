use std::{cell::RefCell, sync::{Arc, atomic::{AtomicBool, AtomicU64, Ordering}}};
use hashbrown::HashMap;
use crossbeam_queue::ArrayQueue;
use makepad_widgets::{Cx, SignalToUI};
use matrix_sdk::ruma::OwnedMxcUri;

use crate::sliding_sync::{submit_async_request, MatrixRequest};

struct AvatarCacheSlot {
    entry: AvatarCacheEntry,
    last_used: u64,
}

#[derive(Default)]
struct AvatarCache {
    entries: HashMap<OwnedMxcUri, AvatarCacheSlot>,
    generation: u64,
    loaded_bytes: usize,
}

impl AvatarCache {
    const MAX_BYTES: usize = 16 * 1024 * 1024;
    const MAX_ENTRIES: usize = 256;

    fn next_gen(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.generation
    }

    fn insert(&mut self, uri: OwnedMxcUri, entry: AvatarCacheEntry) {
        let access_gen = self.next_gen();
        if let AvatarCacheEntry::Loaded(ref data) = entry {
            self.loaded_bytes = self.loaded_bytes.saturating_add(data.len());
        }
        if let Some(old) = self.entries.insert(uri, AvatarCacheSlot { entry, last_used: access_gen })
            && let AvatarCacheEntry::Loaded(data) = old.entry
        {
            self.loaded_bytes = self.loaded_bytes.saturating_sub(data.len());
        }
    }

    fn remove(&mut self, uri: &OwnedMxcUri) -> Option<AvatarCacheEntry> {
        let slot = self.entries.remove(uri)?;
        if let AvatarCacheEntry::Loaded(ref data) = slot.entry {
            self.loaded_bytes = self.loaded_bytes.saturating_sub(data.len());
        }
        Some(slot.entry)
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.loaded_bytes = 0;
    }

    fn trim(&mut self) {
        if self.loaded_bytes <= Self::MAX_BYTES && self.entries.len() < Self::MAX_ENTRIES {
            return;
        }
        // Common steady-state miss on a full cache: evict the single oldest non-pending entry
        // without allocating or sorting a candidate Vec.
        if self.loaded_bytes <= Self::MAX_BYTES && self.entries.len() == Self::MAX_ENTRIES {
            if let Some(oldest_uri) = self
                .entries
                .iter()
                .filter(|(_, slot)| !matches!(slot.entry, AvatarCacheEntry::Requested))
                .min_by_key(|(_, slot)| slot.last_used)
                .map(|(uri, _)| uri.clone())
            {
                self.remove(&oldest_uri);
            }
            return;
        }
        let mut candidates: Vec<(u64, OwnedMxcUri)> = self
            .entries
            .iter()
            .filter(|(_, slot)| !matches!(slot.entry, AvatarCacheEntry::Requested))
            .map(|(uri, slot)| (slot.last_used, uri.clone()))
            .collect();
        candidates.sort_unstable_by_key(|(last_used, _)| *last_used);
        for (_, uri) in candidates {
            if self.loaded_bytes <= Self::MAX_BYTES && self.entries.len() < Self::MAX_ENTRIES {
                break;
            }
            self.remove(&uri);
        }
    }
}

thread_local! {
    /// A cache of Avatar images, indexed by Matrix URI.
    ///
    /// To be of any use, this cache must only be accessed by the main UI thread.
    static AVATAR_NEW_CACHE: RefCell<AvatarCache> = RefCell::new(AvatarCache::default());
}

// Room lists and profile snapshots keep weak handles to a small wrapper.
// A Weak<[u8]> alone would still pin the inline allocation after eviction.
struct PhotoSlot {
    photo: Arc<Arc<[u8]>>,
    last_used: u64,
}

#[derive(Default)]
struct Photos {
    entries: HashMap<usize, PhotoSlot>,
    generation: u64,
}

impl Photos {
    fn new() -> Self {
        Self::default()
    }

    fn next_gen(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.generation
    }

    fn touch_key(&mut self, key: usize) {
        if let Some(slot) = self.entries.get_mut(&key) {
            self.generation = self.generation.wrapping_add(1);
            slot.last_used = self.generation;
        }
    }

    fn evict_oldest(&mut self) -> bool {
        let Some(&oldest_key) = self
            .entries
            .iter()
            .min_by_key(|(_, slot)| slot.last_used)
            .map(|(k, _)| k)
        else {
            return false;
        };
        self.entries.remove(&oldest_key).is_some()
    }

    fn clear(&mut self) {
        self.entries.clear();
    }
}

static PHOTOS: std::sync::LazyLock<std::sync::Mutex<Photos>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(Photos::new()));

pub(crate) fn remember(data: Arc<[u8]>) -> std::sync::Weak<Arc<[u8]>> {
    if data.is_empty() || !crate::memory_budget::admit_encoded(&data) {
        return std::sync::Weak::new();
    }
    retain_photo(&mut PHOTOS.lock().unwrap(), data)
}

fn retain_photo(photos: &mut Photos, data: Arc<[u8]>) -> std::sync::Weak<Arc<[u8]>> {
    let key = data.as_ptr() as usize;
    let access_gen = photos.next_gen();
    if let Some(slot) = photos.entries.get_mut(&key) {
        slot.last_used = access_gen;
        return Arc::downgrade(&slot.photo);
    }
    let photo = Arc::new(data);
    let handle = Arc::downgrade(&photo);
    photos.entries.insert(key, PhotoSlot { photo, last_used: access_gen });
    if photos.entries.len() > 256 {
        photos.evict_oldest();
    }
    handle
}

pub(crate) fn photo_bytes(handle: &std::sync::Weak<Arc<[u8]>>) -> Option<Arc<[u8]>> {
    let photo = handle.upgrade()?;
    let key = photo.as_ref().as_ptr() as usize;
    PHOTOS.lock().unwrap().touch_key(key);
    Some(Arc::clone(&photo))
}

pub(crate) fn release_oldest_photo() -> bool {
    PHOTOS.lock().unwrap().evict_oldest()
}

/// An entry in the avatar cache.
#[derive(Clone)]
pub enum AvatarCacheEntry {
    Loaded(Arc<[u8]>),
    Requested,
    Failed,
}

pub struct AvatarUpdate {
    pub generation: u64,
    pub mxc_uri: OwnedMxcUri,
    pub avatar_data: Result<Arc<[u8]>, matrix_sdk::Error>,
}

/// The queue of avatar updates waiting to be processed by the UI thread's event handler.
static PENDING_AVATAR_UPDATES: std::sync::LazyLock<ArrayQueue<AvatarUpdate>> = std::sync::LazyLock::new(|| ArrayQueue::new(256));
static GENERATION: AtomicU64 = AtomicU64::new(0);
static OVERFLOW: AtomicBool = AtomicBool::new(false);
pub fn generation() -> u64 { GENERATION.load(Ordering::Acquire) }

/// Enqueues a new avatar update and signals the UI
/// such that the new update will be handled by the avatar sliding pane widget.
pub fn enqueue_avatar_update(mut update: AvatarUpdate) {
    if update.generation != generation() { return; }
    if let Ok(data) = &update.avatar_data {
        if !crate::memory_budget::admit_encoded(data) {
            let limit = if data.len() > crate::memory_budget::IMAGE_FILE_BYTES {
                crate::media_transport::PreviewLimit::TooLarge
            } else {
                crate::media_transport::PreviewLimit::Busy
            };
            update.avatar_data = Err(matrix_sdk::Error::UnknownError(Box::new(limit)));
            if update.avatar_data.as_ref().is_err_and(crate::media_transport::retryable)
                && let Ok(runtime) = tokio::runtime::Handle::try_current()
            {
                runtime.spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                    enqueue_avatar_update(update);
                });
                return;
            }
        }
    }
    if PENDING_AVATAR_UPDATES.push(update).is_err() { OVERFLOW.store(true, Ordering::Release); }
    SignalToUI::set_ui_signal();
}

/// Processes all pending avatar updates in the queue.
///
/// Triggers a redraw if any updates arrived.
pub fn process_avatar_updates(cx: &mut Cx) {
    if OVERFLOW.swap(false, Ordering::AcqRel) { clear_all_pending_and_failed_requests(); }
    let mut should_redraw = false;
    AVATAR_NEW_CACHE.with_borrow_mut(|cache| {
        let mut processed = 0;
        while processed < 64 {
            let Some(update) = PENDING_AVATAR_UPDATES.pop() else { break };
            processed += 1;
            if update.generation != generation() { continue; }
            // An old request may finish after account teardown; only accept a current reservation.
            if !matches!(cache.entries.get(&update.mxc_uri).map(|s| &s.entry), Some(AvatarCacheEntry::Requested)) {
                continue;
            }
            if update.avatar_data.as_ref().is_err_and(crate::media_transport::retryable) {
                // A visible avatar can reserve again after transport backoff.
                cache.remove(&update.mxc_uri);
                should_redraw = true;
                continue;
            }
            let new_entry = match update.avatar_data {
                Ok(data) => {
                    cache.loaded_bytes = cache.loaded_bytes.saturating_add(data.len());
                    AvatarCacheEntry::Loaded(data)
                }
                Err(_e) => AvatarCacheEntry::Failed,
            };
            let access_gen = cache.next_gen();
            if let Some(slot) = cache.entries.get_mut(&update.mxc_uri) {
                slot.entry = new_entry;
                slot.last_used = access_gen;
            }
            should_redraw = true;
        }
        cache.trim();
    });
    if !PENDING_AVATAR_UPDATES.is_empty() { SignalToUI::set_ui_signal(); }
    if should_redraw {
        crate::profile::schedule_cache_redraw(cx);
    }
}

/// Returns the cached avatar for the given Matrix URI if it exists,
/// or submits a request to fetch it from the server if it isn't already cached.
///
/// If a request has already been submitted, it will not re-submit a duplicate request
/// and will simply return `AvatarCacheEntry::Requested`.
///
/// This function requires passing in a reference to `Cx`,
/// which isn't used, but acts as a guarantee that this function
/// must only be called by the main UI thread.
pub fn get_or_fetch_avatar(
    _cx: &mut Cx,
    avatar_uri: &OwnedMxcUri,
) -> AvatarCacheEntry {
    AVATAR_NEW_CACHE.with_borrow_mut(|cache| {
        if let Some(slot) = cache.entries.get_mut(avatar_uri) {
            cache.generation = cache.generation.wrapping_add(1);
            slot.last_used = cache.generation;
            return slot.entry.clone();
        }
        cache.trim();
        // Bound new work without evicting a request that is already in flight.
        if cache.entries.len() >= AvatarCache::MAX_ENTRIES {
            return AvatarCacheEntry::Requested;
        }
        cache.insert(avatar_uri.clone(), AvatarCacheEntry::Requested);
        submit_async_request(MatrixRequest::FetchAvatar {
            mxc_uri: avatar_uri.clone(), on_fetched: enqueue_avatar_update,
        });
        AvatarCacheEntry::Requested
    })
}

/// Removes all `Requested` and `Failed` entries from the avatar cache,
/// allowing them to be re-fetched.
///
/// This should be called when the app transitions from offline back to online,
/// because any in-flight requests that were submitted while offline have likely
/// failed, leaving stale entries that permanently block re-fetching.
pub fn clear_all_pending_and_failed_requests() {
    crate::profile::invalidate_display_cache();
    AVATAR_NEW_CACHE.with_borrow_mut(|cache| {
        cache.entries.retain(|_, slot| matches!(slot.entry, AvatarCacheEntry::Loaded(_)));
    });
}

/// Clears cached avatars.
/// This function requires passing in a reference to `Cx`,
/// which acts as a guarantee that this function must only be called by the main UI thread.
pub fn clear_avatar_cache(_cx: &mut Cx) {
    crate::profile::invalidate_display_cache();
    PHOTOS.lock().unwrap().clear();
    GENERATION.fetch_add(1, Ordering::AcqRel);
    while PENDING_AVATAR_UPDATES.pop().is_some() {}
    AVATAR_NEW_CACHE.with_borrow_mut(|cache| {
        cache.clear();
    });
}

pub(crate) fn trim_inactive() {
    AVATAR_NEW_CACHE.with_borrow_mut(|cache| {
        let quota = cache.entries.len().div_ceil(4);
        if quota == 0 {
            return;
        }
        let mut candidates: Vec<(u64, OwnedMxcUri)> = cache
            .entries
            .iter()
            .filter(|(_, slot)| {
                matches!(&slot.entry, AvatarCacheEntry::Loaded(data) if Arc::strong_count(data) == 1)
            })
            .map(|(uri, slot)| (slot.last_used, uri.clone()))
            .collect();
        if candidates.len() > quota {
            candidates.select_nth_unstable_by(quota, |a, b| a.0.cmp(&b.0));
            candidates.truncate(quota);
        }
        for (_, uri) in candidates {
            cache.remove(&uri);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn avatar_batches_share_the_display_timer_and_drain_the_tail() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        cx.new_draw_event = Default::default();
        for n in 0..65 {
            let mxc_uri: OwnedMxcUri = format!("mxc://example.org/burst{n}").into();
            AVATAR_NEW_CACHE.with_borrow_mut(|cache| cache.insert(mxc_uri.clone(), AvatarCacheEntry::Requested));
            enqueue_avatar_update(AvatarUpdate { generation: generation(), mxc_uri, avatar_data: Ok(Arc::from([n as u8])) });
        }
        process_avatar_updates(&mut cx);
        process_avatar_updates(&mut cx);
        let tail: OwnedMxcUri = "mxc://example.org/burst64".into();
        assert!(AVATAR_NEW_CACHE.with_borrow(|cache| matches!(cache.entries.get(&tail).map(|s| &s.entry), Some(AvatarCacheEntry::Loaded(_)))));
        assert!(!cx.new_draw_event.redraw_all);
        crate::profile::fire_cache_timer(&mut cx);
        assert!(cx.new_draw_event.redraw_all);
        AVATAR_NEW_CACHE.with_borrow_mut(|cache| cache.clear());
    }

    #[test]
    fn room_photo_handles_do_not_pin_evicted_bytes() {
        let mut photos = Photos::new();
        let first = retain_photo(&mut photos, Arc::from([1u8]));
        let second = retain_photo(&mut photos, Arc::from([2u8]));
        let visible = photo_bytes(&first).unwrap();
        retain_photo(&mut photos, visible.clone());
        assert!(photos.evict_oldest());
        assert!(second.upgrade().is_none());
        assert!(photo_bytes(&first).is_some());
        photos.clear();
        assert!(photo_bytes(&first).is_none());
        assert_eq!(&*visible, &[1]);
    }

    #[test]
    fn avatar_budget_retains_inflight_reservations_and_recent_data() {
        let mut cache = AvatarCache::default();
        for n in 0..260 {
            cache.insert(format!("mxc://example.org/{n}").into(), AvatarCacheEntry::Loaded(Arc::from([1u8])));
        }
        // Touch entry 0 so entry 1 becomes the oldest evictable entry.
        let zero: OwnedMxcUri = "mxc://example.org/0".into();
        let access_gen = cache.next_gen();
        cache.entries.get_mut(&zero).unwrap().last_used = access_gen;
        let pending: OwnedMxcUri = "mxc://example.org/pending".into();
        cache.insert(pending.clone(), AvatarCacheEntry::Requested);
        cache.trim();
        assert!(cache.entries.len() < 256);
        assert!(matches!(cache.entries.get(&pending).map(|s| &s.entry), Some(AvatarCacheEntry::Requested)));
        assert!(cache.entries.contains_key(&zero), "recently accessed entry 0 stays resident");
        assert!(!cache.entries.contains_key(&OwnedMxcUri::from("mxc://example.org/1")));
        assert!(cache.entries.contains_key(&OwnedMxcUri::from("mxc://example.org/259")));
        assert_eq!(
            cache.loaded_bytes,
            cache.entries.values().filter(|s| matches!(s.entry, AvatarCacheEntry::Loaded(_))).count()
        );
    }
}
