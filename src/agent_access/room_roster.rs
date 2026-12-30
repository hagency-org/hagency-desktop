//! Account- and room-scoped Agent presentation identities from the server.
//! These observations never grant message, work, or room authority.
use makepad_widgets::Cx;
use matrix_sdk::ruma::{OwnedRoomId, OwnedUserId, RoomId, UserId};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicU64, Ordering},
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Lookup {
    /// Whether `user` should currently be presented as a known Agent.
    /// Same-session expired entries serve stale-while-revalidate while the
    /// background refresh runs so badges never flicker off.
    known: bool,
    /// Whether a single-flight background refresh should be triggered.
    needs_refresh: bool,
}

fn lookup_entry(
    entry: Option<&(Pin, Instant, HashSet<OwnedUserId>)>,
    pin: &Pin,
    user: &UserId,
    now: Instant,
) -> Lookup {
    match entry {
        Some((entry_pin, at, agents)) if entry_pin == pin => {
            let expired = now.saturating_duration_since(*at) >= CACHE_TTL;
            Lookup {
                known: agents.contains(user),
                needs_refresh: expired,
            }
        }
        // Missing entry or mismatched session pin: never serve another
        // session's agents, and schedule a refresh for the current session.
        Some(_) | None => Lookup {
            known: false,
            needs_refresh: true,
        },
    }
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
        // Preserve known agents across same-session TTL refreshes so badges stay
        // steady (stale-while-revalidate) while the background refresh runs.
        // Never carry agents across a different session pin.
        let agents = self
            .rooms
            .get_mut(&room)
            .filter(|entry| entry.pin == pin)
            .map(|entry| std::mem::take(&mut entry.agents))
            .unwrap_or_default();
        self.rooms.insert(room, Entry { pin, request, at: now, agents });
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
/// Monotonic version bumped whenever `CACHE` changes so UI-thread readers can
/// reuse a lock-free thread-local snapshot.
static CACHE_VERSION: AtomicU64 = AtomicU64::new(0);

fn bump_cache_version() {
    CACHE_VERSION.fetch_add(1, Ordering::Release);
}

#[derive(Debug)]
pub(crate) struct RoomRosterChanged { pub room: OwnedRoomId, pub epoch: u64 }

thread_local! {
    /// Per-thread cached `(epoch, client_revision, Option<Arc<Pin>>)` to eliminate
    /// repeated `CLIENT` locking and `homeserver().to_string()` allocation.
    static PIN_CACHE: RefCell<Option<(u64, u64, Option<Arc<Pin>>)>> = const { RefCell::new(None) };
    /// Per-thread snapshot of cached room roster entries keyed by `CACHE_VERSION`.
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
            .map(|(_, _, pin)| pin.clone())
    }) {
        if epoch == crate::account_session::epoch() && !crate::sliding_sync::account_changing() {
            return cached;
        }
        return None;
    }
    let pin = crate::sliding_sync::get_client().and_then(|client| {
        let owner = client.user_id()?.to_owned();
        let origin = client.homeserver().to_string();
        Some(Arc::new(Pin { owner, origin, epoch }))
    });
    let revision_after = crate::sliding_sync::client_revision();
    if epoch != crate::account_session::epoch()
        || revision != revision_after
        || crate::sliding_sync::account_changing()
    {
        return None;
    }
    PIN_CACHE.with_borrow_mut(|slot| {
        *slot = Some((epoch, revision, pin.clone()));
    });
    pin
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
            bump_cache_version();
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
                bump_cache_version();
            }
            changed
        };
        if changed { Cx::post_action(RoomRosterChanged { room, epoch: pin.epoch }); }
    });
}

pub(crate) fn contains(room: &RoomId, user: &UserId) -> bool {
    let Some(pin) = current_pin() else { return false };
    let now = Instant::now();
    let version = CACHE_VERSION.load(Ordering::Acquire);
    let lookup = LOCAL_SNAPSHOT.with_borrow_mut(|(cached_ver, rooms)| {
        if *cached_ver != version {
            let cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
            rooms.clear();
            for (room_id, entry) in &cache.rooms {
                rooms.insert(
                    room_id.clone(),
                    (entry.pin.clone(), entry.at, entry.agents.clone()),
                );
            }
            *cached_ver = version;
        }
        lookup_entry(rooms.get(room), pin.as_ref(), user, now)
    });
    if lookup.needs_refresh {
        request(&room.to_owned());
    }
    lookup.known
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

    #[test]
    fn ttl_expiry_serves_stale_while_revalidating_and_triggers_single_flight_refresh() {
        let mut cache = Cache::default();
        let t0 = Instant::now();
        let pin = Pin {
            owner: "@owner:test".try_into().unwrap(),
            origin: "https://test/".into(),
            epoch: 1,
        };
        let room: OwnedRoomId = "!room:test".try_into().unwrap();
        let agent: OwnedUserId = "@dragon:test".try_into().unwrap();
        let req1 = cache.begin(pin.clone(), room.clone(), t0).unwrap();
        assert!(cache.finish(&pin, &room, req1, [agent.clone()].into(), t0));

        let snapshot = |cache: &Cache| {
            let entry = cache.rooms.get(&room).unwrap();
            (entry.pin.clone(), entry.at, entry.agents.clone())
        };

        // Fresh entry returns known without requesting a refresh.
        let snap = snapshot(&cache);
        assert_eq!(
            lookup_entry(Some(&snap), &pin, &agent, t0 + CACHE_TTL - Duration::from_secs(1)),
            Lookup {
                known: true,
                needs_refresh: false,
            }
        );

        // Once TTL expires for the same pin, serve stale-while-revalidate and request a refresh.
        let expired_at = t0 + CACHE_TTL;
        assert_eq!(
            lookup_entry(Some(&snap), &pin, &agent, expired_at),
            Lookup {
                known: true,
                needs_refresh: true,
            }
        );

        // Single-flight refresh preserves known agents for the same pin while in flight.
        let req2 = cache.begin(pin.clone(), room.clone(), expired_at).unwrap();
        assert!(cache.begin(pin.clone(), room.clone(), expired_at).is_none());
        let in_flight_snap = snapshot(&cache);
        assert_eq!(
            lookup_entry(Some(&in_flight_snap), &pin, &agent, expired_at),
            Lookup {
                known: true,
                needs_refresh: false,
            }
        );

        // A mismatched session pin never serves stale agents and requests a refresh.
        let mut other_pin = pin.clone();
        other_pin.epoch += 1;
        assert_eq!(
            lookup_entry(Some(&in_flight_snap), &other_pin, &agent, expired_at),
            Lookup {
                known: false,
                needs_refresh: true,
            }
        );
        // Missing room entry also requests a refresh.
        assert_eq!(
            lookup_entry(None, &pin, &agent, expired_at),
            Lookup {
                known: false,
                needs_refresh: true,
            }
        );

        // Finishing the refresh with an empty roster updates the cached entry cleanly.
        assert!(cache.finish(&pin, &room, req2, HashSet::new(), expired_at + Duration::from_secs(1)));
        let cleared_snap = snapshot(&cache);
        assert_eq!(
            lookup_entry(Some(&cleared_snap), &pin, &agent, expired_at + Duration::from_secs(1)),
            Lookup {
                known: false,
                needs_refresh: false,
            }
        );
    }
}
