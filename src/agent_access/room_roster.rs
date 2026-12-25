//! Account- and room-scoped Agent presentation identities from the server.
//! These observations never grant message, work, or room authority.
use makepad_widgets::Cx;
use matrix_sdk::ruma::{OwnedRoomId, OwnedUserId, RoomId, UserId};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

const CACHE_TTL: Duration = Duration::from_secs(60);
const MAX_ROOMS: usize = 32;

#[derive(Clone, PartialEq, Eq)]
struct Pin { owner: OwnedUserId, origin: String, epoch: u64 }
struct Entry {
    pin: Pin,
    request: u64,
    at: Instant,
    agents: HashSet<OwnedUserId>,
}
#[derive(Default)]
struct Cache { next: u64, rooms: HashMap<OwnedRoomId, Entry> }
impl Cache {
    fn begin(&mut self, pin: Pin, room: OwnedRoomId, now: Instant) -> Option<u64> {
        if self.rooms.get(&room).is_some_and(|entry|
            entry.pin == pin && now.saturating_duration_since(entry.at) < CACHE_TTL) {
            return None;
        }
        if !self.rooms.contains_key(&room) && self.rooms.len() >= MAX_ROOMS {
            let oldest = self.rooms.iter().min_by_key(|(_, entry)| entry.at).map(|(room, _)| room.clone())?;
            self.rooms.remove(&oldest);
        }
        self.next = self.next.checked_add(1)?;
        let request = self.next;
        self.rooms.insert(room, Entry { pin, request, at: now, agents: HashSet::new() });
        Some(request)
    }
    fn finish(&mut self, pin: &Pin, room: &RoomId, request: u64,
        agents: HashSet<OwnedUserId>, now: Instant) -> bool {
        let Some(entry) = self.rooms.get_mut(room) else { return false };
        if &entry.pin != pin || entry.request != request { return false; }
        entry.at = now;
        entry.agents = agents;
        true
    }
    #[cfg(test)]
    fn contains(&self, pin: &Pin, room: &RoomId, agent: &UserId, now: Instant) -> bool {
        self.rooms.get(room).is_some_and(|entry| entry.pin == *pin
            && now.saturating_duration_since(entry.at) < CACHE_TTL && entry.agents.contains(agent))
    }
}
static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(Default::default);
/// Count of cached rooms with at least one known Agent. When 0, `contains`
/// short-circuits in 1ns without touching `CLIENT` or `CACHE`.
static NON_EMPTY_ENTRIES: AtomicUsize = AtomicUsize::new(0);
/// Monotonic version bumped whenever `CACHE` changes so UI-thread readers can
/// reuse a lock-free thread-local snapshot even when agents are present.
static CACHE_VERSION: AtomicU64 = AtomicU64::new(0);

fn sync_cache_metrics(cache: &Cache) {
    let non_empty = cache.rooms.values().filter(|e| !e.agents.is_empty()).count();
    NON_EMPTY_ENTRIES.store(non_empty, Ordering::Release);
    CACHE_VERSION.fetch_add(1, Ordering::Release);
}

#[derive(Debug)]
pub(crate) struct RoomRosterChanged { pub room: OwnedRoomId, pub epoch: u64 }

thread_local! {
    /// Per-thread cached `(epoch, client_revision, Arc<Pin>)` to eliminate
    /// repeated `CLIENT` locking and `homeserver().to_string()` allocation.
    static PIN_CACHE: RefCell<Option<(u64, u64, Arc<Pin>)>> = const { RefCell::new(None) };
    /// Per-thread snapshot of non-empty roster entries keyed by `CACHE_VERSION`.
    static LOCAL_SNAPSHOT: RefCell<(u64, HashMap<OwnedRoomId, (Pin, Instant, HashSet<OwnedUserId>)>)> =
        RefCell::new((u64::MAX, HashMap::new()));
}

fn current_pin() -> Option<Arc<Pin>> {
    let epoch = crate::account_session::epoch();
    if crate::sliding_sync::account_changing() { return None; }
    let revision = crate::sliding_sync::client_revision();
    if let Some(cached) = PIN_CACHE.with_borrow(|slot| {
        slot.as_ref()
            .filter(|(e, r, _)| *e == epoch && *r == revision)
            .map(|(_, _, pin)| Arc::clone(pin))
    }) {
        if epoch == crate::account_session::epoch() && !crate::sliding_sync::account_changing() {
            return Some(cached);
        }
        return None;
    }
    let client = crate::sliding_sync::get_client()?;
    let owner = client.user_id()?.to_owned();
    let origin = client.homeserver().to_string();
    let revision_after = crate::sliding_sync::client_revision();
    if epoch != crate::account_session::epoch()
        || revision != revision_after
        || crate::sliding_sync::account_changing()
    {
        return None;
    }
    let pin = Arc::new(Pin { owner, origin, epoch });
    PIN_CACHE.with_borrow_mut(|slot| {
        *slot = Some((epoch, revision, Arc::clone(&pin)));
    });
    Some(pin)
}

/// Refresh off the UI thread. A result from a prior account or request cannot
/// replace the current room roster. Failures retain ordinary Matrix rendering.
pub(crate) fn request(room: &OwnedRoomId) {
    let Some(pin) = current_pin() else { return };
    let room = room.clone();
    let request = {
        let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        let req = cache.begin((*pin).clone(), room.clone(), Instant::now());
        if req.is_some() {
            sync_cache_metrics(&cache);
        }
        req
    };
    let Some(request) = request else { return };
    crate::sliding_sync::spawn_async_task(async move {
        let result = tokio::time::timeout(Duration::from_secs(30),
            crate::home::mobile_chat_info::fetch_member_owners(room.as_str(), &pin.owner)).await;
        let agents = match result {
            Ok(Ok((owners, _))) => owners.into_keys().collect(),
            _ => HashSet::new(),
        };
        if current_pin().as_deref() != Some(pin.as_ref()) { return; }
        let changed = {
            let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
            let changed = cache.finish(&pin, &room, request, agents, Instant::now());
            if changed {
                sync_cache_metrics(&cache);
            }
            changed
        };
        if changed { Cx::post_action(RoomRosterChanged { room, epoch: pin.epoch }); }
    });
}

pub(crate) fn contains(room: &RoomId, user: &UserId) -> bool {
    if NON_EMPTY_ENTRIES.load(Ordering::Acquire) == 0 {
        return false;
    }
    let Some(pin) = current_pin() else { return false };
    let now = Instant::now();
    let version = CACHE_VERSION.load(Ordering::Acquire);
    LOCAL_SNAPSHOT.with_borrow_mut(|(cached_ver, rooms)| {
        if *cached_ver != version {
            let cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
            rooms.clear();
            for (room_id, entry) in &cache.rooms {
                if !entry.agents.is_empty() {
                    rooms.insert(
                        room_id.clone(),
                        (entry.pin.clone(), entry.at, entry.agents.clone()),
                    );
                }
            }
            *cached_ver = version;
        }
        rooms.get(room).is_some_and(|(entry_pin, at, agents)| {
            entry_pin == pin.as_ref()
                && now.saturating_duration_since(*at) < CACHE_TTL
                && agents.contains(user)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn roster_results_are_scoped_and_stale_requests_are_rejected() {
        let mut cache = Cache::default();
        let now = Instant::now();
        let pin = Pin { owner: "@owner:test".try_into().unwrap(), origin: "https://test/".into(), epoch: 1 };
        let room: OwnedRoomId = "!room:test".try_into().unwrap();
        let other: OwnedRoomId = "!other:test".try_into().unwrap();
        let agent: OwnedUserId = "@dragon:test".try_into().unwrap();
        let first = cache.begin(pin.clone(), room.clone(), now).unwrap();
        assert!(cache.begin(pin.clone(), room.clone(), now).is_none());
        assert!(cache.finish(&pin, &room, first, [agent.clone()].into(), now));
        assert!(cache.contains(&pin, &room, &agent, now));
        assert!(!cache.contains(&pin, &other, &agent, now));
        let mut next_pin = pin.clone(); next_pin.epoch += 1;
        let next = cache.begin(next_pin.clone(), room.clone(), now).unwrap();
        assert!(!cache.finish(&pin, &room, first, [agent.clone()].into(), now));
        assert!(!cache.contains(&next_pin, &room, &agent, now));
        assert!(cache.finish(&next_pin, &room, next, [agent.clone()].into(), now));
        assert!(!cache.contains(&pin, &room, &agent, now));
        assert!(cache.contains(&next_pin, &room, &agent, now));
        assert!(!cache.contains(&next_pin, &room, &agent, now + CACHE_TTL));
    }
}
