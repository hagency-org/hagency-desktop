//! A short-lived memory of successful local CLI probes.
//!
//! Listing a local coding tool's models starts its CLI (`--version`, an
//! app-server or a `--print` probe), which takes seconds. Opening the create
//! page, saving the chosen model and connecting the provider each list them
//! again within moments, so a successful probe is kept for a minute, per
//! account scope and runtime. Failures are not kept, so a retry probes again.
//! Only a model listing reads the kept probe: a status check (the manual
//! refresh) and every change of the connection (use the local login,
//! disconnect, sign in or out, cancel) forget it before they are answered.
use std::{
    collections::VecDeque,
    future::Future,
    sync::Mutex,
    time::{Duration, Instant},
};

/// How long a successful probe answers again.
pub(crate) const TTL: Duration = Duration::from_secs(60);
/// Scopes × runtimes kept at most; the oldest goes first.
pub(crate) const CAPACITY: usize = 32;

pub(crate) struct ProbeCache<V> {
    ttl: Duration,
    capacity: usize,
    entries: Mutex<VecDeque<(String, Instant, V)>>,
}

impl<V> Default for ProbeCache<V> {
    fn default() -> Self {
        Self::new(TTL, CAPACITY)
    }
}

impl<V> std::fmt::Debug for ProbeCache<V> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProbeCache").field("ttl", &self.ttl).field("capacity", &self.capacity).finish_non_exhaustive()
    }
}

/// The key of one account scope's runtime: its private provider directory
/// and the runtime's name.
pub(crate) fn key(scope: &std::path::Path, runtime: &str) -> String {
    format!("{}\u{0}{runtime}", scope.display())
}

impl<V> ProbeCache<V> {
    pub(crate) fn new(ttl: Duration, capacity: usize) -> Self {
        Self { ttl, capacity: capacity.max(1), entries: Mutex::new(VecDeque::new()) }
    }
}

impl<V: Clone> ProbeCache<V> {

    fn lock(&self) -> std::sync::MutexGuard<'_, VecDeque<(String, Instant, V)>> {
        self.entries.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// A probe of `key` that succeeded less than the TTL ago.
    pub(crate) fn get(&self, key: &str) -> Option<V> {
        let mut entries = self.lock();
        entries.retain(|(_, at, _)| at.elapsed() < self.ttl);
        entries.iter().find(|(k, _, _)| k == key).map(|(_, _, value)| value.clone())
    }

    pub(crate) fn put(&self, key: &str, value: V) {
        let mut entries = self.lock();
        entries.retain(|(k, at, _)| k != key && at.elapsed() < self.ttl);
        while entries.len() >= self.capacity {
            entries.pop_front();
        }
        entries.push_back((key.to_owned(), Instant::now(), value));
    }

    /// Forget `key` and every key that extends it (`key` + NUL + …): that
    /// runtime's connection in that scope changed.
    pub(crate) fn invalidate(&self, key: &str) {
        let extended = format!("{key}\u{0}");
        self.lock().retain(|(k, _, _)| k != key && !k.starts_with(&extended));
    }

    /// The kept probe of `key`, or `probe`'s answer, kept when it succeeds.
    pub(crate) async fn through<E, F, Fut>(&self, key: &str, probe: F) -> Result<V, E>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<V, E>>,
    {
        if let Some(value) = self.get(key) {
            return Ok(value);
        }
        let value = probe().await?;
        self.put(key, value.clone());
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn probe<'a>(calls: &'a AtomicUsize, ok: bool) -> impl FnOnce() -> std::future::Ready<Result<usize, &'static str>> + 'a {
        move || {
            let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
            std::future::ready(if ok { Ok(n) } else { Err("probe_failed") })
        }
    }

    #[tokio::test]
    async fn a_successful_probe_answers_again_within_the_ttl() {
        let cache = ProbeCache::default();
        let calls = AtomicUsize::new(0);
        let k = key(std::path::Path::new("/scope/a"), "claude");
        assert_eq!(cache.through(&k, probe(&calls, true)).await, Ok(1));
        assert_eq!(cache.through(&k, probe(&calls, true)).await, Ok(1), "kept, not probed again");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        // Another runtime and another scope are probed on their own.
        assert_eq!(cache.through(&key(std::path::Path::new("/scope/a"), "codex"), probe(&calls, true)).await, Ok(2));
        assert_eq!(cache.through(&key(std::path::Path::new("/scope/b"), "claude"), probe(&calls, true)).await, Ok(3));
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn a_connection_change_forgets_the_probe_at_once() {
        let cache = ProbeCache::default();
        let calls = AtomicUsize::new(0);
        let k = key(std::path::Path::new("/scope/a"), "codex");
        let other = key(std::path::Path::new("/scope/a"), "claude");
        assert_eq!(cache.through(&k, probe(&calls, true)).await, Ok(1));
        assert_eq!(cache.through(&other, probe(&calls, true)).await, Ok(2));
        // Use local login / disconnect / sign in or out / cancel.
        cache.invalidate(&k);
        assert_eq!(cache.get(&k), None);
        assert_eq!(cache.through(&k, probe(&calls, true)).await, Ok(3), "probed again");
        assert_eq!(cache.get(&other), Some(2), "only that runtime of that scope");
        // Keys that extend it (a selected profile) go with it; a longer
        // runtime name does not.
        cache.put(&format!("{k}\u{0}profile-1"), 9);
        cache.put(&format!("{k}x"), 10);
        cache.invalidate(&k);
        assert_eq!(cache.get(&format!("{k}\u{0}profile-1")), None);
        assert_eq!(cache.get(&format!("{k}x")), Some(10));
    }

    #[tokio::test]
    async fn failures_are_not_kept_and_expired_probes_run_again() {
        let calls = AtomicUsize::new(0);
        let cache = ProbeCache::default();
        assert_eq!(cache.through("k", probe(&calls, false)).await, Err("probe_failed"));
        assert_eq!(cache.through("k", probe(&calls, true)).await, Ok(2), "a failure is retried at once");
        let expired = ProbeCache::new(Duration::ZERO, CAPACITY);
        assert_eq!(expired.through("k", probe(&calls, true)).await, Ok(3));
        assert_eq!(expired.through("k", probe(&calls, true)).await, Ok(4));
    }

    #[test]
    fn the_cache_is_bounded_and_drops_the_oldest() {
        let cache = ProbeCache::new(TTL, 2);
        cache.put("a", 1);
        cache.put("b", 2);
        cache.put("a", 3);
        cache.put("c", 4);
        assert_eq!(cache.get("b"), None, "the oldest went first");
        assert_eq!((cache.get("a"), cache.get("c")), (Some(3), Some(4)));
        let full = ProbeCache::default();
        for n in 0..100 {
            full.put(&n.to_string(), n);
        }
        assert_eq!(full.lock().len(), CAPACITY);
    }
}
