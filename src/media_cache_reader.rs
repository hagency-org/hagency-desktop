//! Original-owner SDK cache IO. One OS worker awaits every SDK future to its
//! actual completion, including SQLite interact after its observer is dropped.
//! The queue holds at most 16 jobs, in addition to one active job. Reads accept
//! at most 64MiB; serialized reads need at most 129MiB of SDK Rust scratch.
//! SQLite native row buffers/page cache are additional, not a Rust/RSS cap.
//! Writes reserve at most 32MiB across queued and active cloned payloads before
//! cloning; SDK serialization/encryption and caller-owned results are separate.
use crate::transfer_budget::ByteBudget;
use matrix_sdk::{Client, media::MediaRequestParameters};
use matrix_sdk_base::media::store::{IgnoreMediaRetentionPolicy, MediaRetentionPolicy};
use std::{
    collections::VecDeque,
    sync::{Arc, Condvar, Mutex, OnceLock},
    time::{Duration, Instant},
};

pub(crate) type Current = Arc<dyn Fn() -> bool + Send + Sync>;
const MAX_READ_BYTES: usize = 64 * 1024 * 1024;
const MAX_WRITE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_QUEUED: usize = 64;
type Work = Box<dyn FnOnce() + Send>;
#[derive(Default)]
struct State {
    queue: VecDeque<Work>,
    active: bool,
    stopped: bool,
}
struct Worker {
    state: Mutex<State>,
    wake: Condvar,
    join: Mutex<Option<std::thread::JoinHandle<()>>>,
    writes: Arc<ByteBudget>,
}
static WORKER: OnceLock<Arc<Worker>> = OnceLock::new();

/// Which stored rows the retention policy's per-file cap bounds.
///
/// The SDK stores a row above that cap only for its send queue: a pending upload is kept
/// outside the policy under `send-queue.localhost`, and once uploaded the row moves to the
/// final mxc URI and falls under the policy without its size being checked. Only the next
/// cache cleanup removes it.
///
/// Existing policy-managed rows remain readable even while uploads are in flight (each
/// returned row is still checked against `max`), and a cleanup runs once all uploads
/// finish (and once per session, for rows a previous run left).
#[derive(Debug, Default)]
struct OwnUploads {
    /// The session whose send queue was counted.
    epoch: Option<u64>,
    in_flight: usize,
    /// Bumped whenever an upload may have left a row above the cap.
    generation: u64,
    /// The session and generation the last cleanup covered.
    cleaned: Option<(u64, u64)>,
}
#[derive(Debug, PartialEq, Eq)]
enum RowBound {
    /// Session send queue has not been counted yet.
    Unknown,
    /// An upload is in flight; existing policy-managed rows remain readable with per-entry
    /// length checks, and cleanup runs once in-flight uploads finish.
    InFlight,
    /// The per-file cap bounds every row once a cleanup has run for this generation.
    AfterCleanup(u64),
    PerFile,
}
impl OwnUploads {
    fn counted(&mut self, epoch: u64, in_flight: usize, ended: bool) {
        if ended || self.epoch != Some(epoch) {
            self.generation += 1;
        }
        self.epoch = Some(epoch);
        self.in_flight = in_flight;
    }
    fn bound(&self, epoch: u64) -> RowBound {
        if self.epoch != Some(epoch) {
            RowBound::Unknown
        } else if self.in_flight > 0 {
            RowBound::InFlight
        } else if self.cleaned != Some((epoch, self.generation)) {
            RowBound::AfterCleanup(self.generation)
        } else {
            RowBound::PerFile
        }
    }
}
static OWN_UPLOADS: Mutex<OwnUploads> = Mutex::new(OwnUploads { epoch: None, in_flight: 0, generation: 0, cleaned: None });

/// The media cache's retention policy. Caps each stored row at `IMAGE_FILE_BYTES`,
/// bounds total SQLite media cache disk size, and schedules periodic cleanup so the
/// cache cannot grow without bound.
pub(crate) fn retention_policy() -> MediaRetentionPolicy {
    #[cfg(any(target_os = "ios", target_os = "android", target_env = "ohos"))]
    const MAX_CACHE_BYTES: u64 = 128 * 1024 * 1024;
    #[cfg(not(any(target_os = "ios", target_os = "android", target_env = "ohos")))]
    const MAX_CACHE_BYTES: u64 = 512 * 1024 * 1024;
    #[cfg(any(target_os = "ios", target_os = "android", target_env = "ohos"))]
    const LAST_ACCESS_EXPIRY_SECS: u64 = 14 * 24 * 60 * 60;
    #[cfg(not(any(target_os = "ios", target_os = "android", target_env = "ohos")))]
    const LAST_ACCESS_EXPIRY_SECS: u64 = 30 * 24 * 60 * 60;

    MediaRetentionPolicy::empty()
        .with_max_file_size(Some(crate::memory_budget::IMAGE_FILE_BYTES as u64))
        .with_max_cache_size(Some(MAX_CACHE_BYTES))
        .with_last_access_expiry(Some(Duration::from_secs(LAST_ACCESS_EXPIRY_SECS)))
        .with_cleanup_frequency(Some(Duration::from_secs(24 * 60 * 60)))
}

/// The send queue of the current session holds `in_flight` media uploads; `ended` says an
/// upload left the queue (sent or cancelled), or that some may have unseen.
pub(crate) fn note_own_uploads(in_flight: usize, ended: bool) {
    OWN_UPLOADS.lock().unwrap().counted(crate::account_session::epoch(), in_flight, ended);
}
fn is_send_queue_echo(request: &MediaRequestParameters) -> bool {
    crate::shared::attachment_download::media_source_mxc(&request.source)
        .server_name()
        .is_ok_and(|name| name == "send-queue.localhost")
}
fn worker() -> &'static Arc<Worker> {
    WORKER.get_or_init(Worker::start)
}

pub(crate) fn scope(client: &Client) -> Current {
    let epoch = crate::account_session::epoch();
    let original = client.downgrade();
    Arc::new(move || {
        epoch == crate::account_session::epoch()
            && !crate::logout::logout_state_machine::is_logout_in_progress()
            && original
                .get()
                .is_some_and(|client| crate::matrix_context::is_current(&client))
    })
}
impl Worker {
    fn start() -> Arc<Self> {
        let worker = Arc::new(Self {
            state: Mutex::default(),
            wake: Condvar::new(),
            join: Mutex::default(),
            writes: Arc::default(),
        });
        let owned = worker.clone();
        let join = std::thread::Builder::new()
            .name("media-cache-owner".into())
            .spawn(move || {
                loop {
                    let work = {
                        let mut state = owned.state.lock().unwrap();
                        while state.queue.is_empty() && !state.stopped {
                            state = owned.wake.wait(state).unwrap();
                        }
                        if state.stopped {
                            break;
                        }
                        state.active = true;
                        state.queue.pop_front().unwrap()
                    };
                    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).is_err() {
                        makepad_widgets::error!("Original media cache job panicked");
                    }
                    owned.state.lock().unwrap().active = false;
                    owned.wake.notify_all();
                }
                owned.wake.notify_all();
            })
            .expect("media cache owner worker");
        *worker.join.lock().unwrap() = Some(join);
        worker
    }
    async fn execute<T: Send + 'static>(
        &self,
        current: Current,
        operation: impl FnOnce(Current) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        let (done, receiver) = tokio::sync::oneshot::channel();
        {
            let mut state = self.state.lock().unwrap();
            if state.stopped || state.queue.len() >= MAX_QUEUED || !current() {
                return Err("Media cache is busy, stopping or the session changed".into());
            }
            let owner = current.clone();
            state.queue.push_back(Box::new(move || {
                // A cancelled observer can remove work before SDK IO starts.
                if done.is_closed() || !owner() {
                    return;
                }
                let result = operation(owner.clone());
                // Once started, operation is never dropped early. Retired/late
                // results are discarded while original client/buffers still belong here.
                if owner() {
                    let _ = done.send(result);
                }
            }));
            self.wake.notify_one();
        }
        let result = receiver
            .await
            .map_err(|_| "Media cache request cancelled or stopped".to_owned())?;
        if !current() {
            return Err("Matrix session changed".into());
        }
        result
    }
    fn stop(&self, deadline: Instant) -> bool {
        let mut state = self.state.lock().unwrap();
        state.stopped = true;
        state.queue.clear();
        self.wake.notify_all();
        loop {
            let finished = self
                .join
                .lock()
                .unwrap()
                .as_ref()
                .is_none_or(|join| join.is_finished());
            if finished {
                break;
            }
            let now = Instant::now();
            if now >= deadline {
                makepad_widgets::error!(
                    "Media cache shutdown unconfirmed: original IO active={} write_bytes={}",
                    state.active,
                    self.writes.used()
                );
                return false;
            }
            state = self
                .wake
                .wait_timeout(state, (deadline - now).min(Duration::from_millis(50)))
                .unwrap()
                .0;
        }
        drop(state);
        if let Some(join) = self.join.lock().unwrap().take() {
            if join.join().is_err() {
                makepad_widgets::error!("Original media cache worker failed");
            }
        }
        true
    }
}
async fn read_from(
    worker: &Worker,
    client: Client,
    request: MediaRequestParameters,
    max: usize,
    current: Current,
) -> Result<Option<Vec<u8>>, String> {
    if max > MAX_READ_BYTES {
        return Err("Media cache read limit exceeds 64MiB".into());
    }
    worker
        .execute(current, move |current| {
            crate::sliding_sync::backend_runtime().block_on(async move {
                let store = client
                    .media_store()
                    .lock()
                    .await
                    .map_err(|error| error.to_string())?;
                if !current() {
                    return Err("Matrix session changed".into());
                }
                // For policy-managed non-echo rows, never compare the entire SQLite
                // database size (`store.get_size()`, up to 512 MiB) against a single-file
                // `max` (32 MiB): doing so invalidates 100% of cached media & avatars
                // whenever an upload is in flight and the cache DB exceeds 32 MiB.
                // Instead, run retention cleanup when due and always enforce `data.len() <= max`
                // on the retrieved entry. Send-queue local echoes and stores without a
                // per-file retention cap still verify the store's reported size first.
                let cap = store.media_retention_policy().computed_max_file_size();
                let epoch = crate::account_session::epoch();
                let is_echo = is_send_queue_echo(&request);
                let policy_managed = !is_echo && cap.is_some_and(|cap| cap <= MAX_READ_BYTES as u64);
                if policy_managed {
                    let bound = OWN_UPLOADS.lock().unwrap().bound(epoch);
                    if let RowBound::AfterCleanup(generation) = bound {
                        store.clean().await.map_err(|error| error.to_string())?;
                        let mut uploads = OWN_UPLOADS.lock().unwrap();
                        if uploads.bound(epoch) == bound {
                            uploads.cleaned = Some((epoch, generation));
                        }
                    }
                } else {
                    let size = store.get_size().await.map_err(|error| error.to_string())?;
                    if size.is_none_or(|size| size > max) {
                        return Err("Pending upload preview exceeds the safe SDK cache-read budget; retry after upload completes".into());
                    }
                }
                let content = store.get_media_content(&request).await.map_err(|error| error.to_string())?;
                if content.as_ref().is_some_and(|data| data.len() > max) {
                    return Err("Media cache entry exceeds the safe SDK cache-read budget".into());
                }
                Ok(content)
            })
        })
        .await
}
pub(crate) async fn read(
    client: Client,
    request: MediaRequestParameters,
    max: usize,
    current: Current,
) -> Result<Option<Vec<u8>>, String> {
    read_from(worker(), client, request, max, current).await
}
async fn write_to(
    worker: &Worker,
    client: Client,
    request: MediaRequestParameters,
    content: &[u8],
    current: Current,
) -> Result<(), String> {
    // Reserve before cloning. This reservation lives in the original job, not
    // its async observer, until add_media_content actually returns.
    let quota = worker
        .writes
        .reserve(content.len() as u64, MAX_WRITE_BYTES)?;
    let content = content.to_vec();
    worker
        .execute(current, move |current| {
            let _quota = quota;
            crate::sliding_sync::backend_runtime().block_on(async move {
                let store = client
                    .media_store()
                    .lock()
                    .await
                    .map_err(|error| error.to_string())?;
                if !current() {
                    return Err("Matrix session changed".into());
                }
                store
                    .add_media_content(&request, content, IgnoreMediaRetentionPolicy::No)
                    .await
                    .map_err(|error| error.to_string())
            })
        })
        .await
}
pub(crate) async fn write(
    client: Client,
    request: MediaRequestParameters,
    content: &[u8],
    current: Current,
) -> Result<(), String> {
    write_to(worker(), client, request, content, current).await
}
pub(crate) fn shutdown(deadline: Instant) {
    if let Some(worker) = WORKER.get() {
        worker.stop(deadline);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_sdk::{media::MediaFormat, ruma::{api::MatrixVersion, events::room::MediaSource}};

    #[tokio::test]
    async fn official_encrypted_sqlite_local_cache_reads_are_admitted_before_payload_allocation() {
        let root = tempfile::tempdir().unwrap();
        let client = Client::builder().homeserver_url("http://127.0.0.1:1")
            .server_versions([MatrixVersion::V1_11])
            .sqlite_store(root.path(), Some("isolated-cache-test-secret"))
            .build().await.unwrap();
        let request = MediaRequestParameters {
            source: MediaSource::Plain("mxc://send-queue.localhost/local-echo".into()),
            format: MediaFormat::File,
        };
        let owner = Worker::start();
        {
            let store = client.media_store().lock().await.unwrap();
            store.add_media_content(&request, b"local plaintext".to_vec(), IgnoreMediaRetentionPolicy::No).await.unwrap();
        }
        let current: Current = Arc::new(|| true);
        assert_eq!(read_from(&owner, client.clone(), request.clone(), 8 * 1024 * 1024, current.clone()).await.unwrap().unwrap(), b"local plaintext");
        assert!(read_from(&owner, client.clone(), request.clone(), 1, current.clone()).await.is_err());
        // Rejecting a read does not delete queued upload content or its metadata.
        assert_eq!(read_from(&owner, client, request, 8 * 1024 * 1024, current).await.unwrap().unwrap(), b"local plaintext");
        assert!(owner.stop(Instant::now() + Duration::from_secs(5)));
    }

    #[test]
    fn own_uploads_bound_rows_only_when_none_is_in_flight_and_a_cleanup_covered_them() {
        let mut uploads = OwnUploads::default();
        assert_eq!(uploads.bound(7), RowBound::Unknown, "a session whose queue is not counted yet");
        uploads.counted(7, 0, false);
        let RowBound::AfterCleanup(first) = uploads.bound(7) else { panic!("a new session cleans first") };
        uploads.cleaned = Some((7, first));
        assert_eq!(uploads.bound(7), RowBound::PerFile);
        assert_eq!(uploads.bound(8), RowBound::Unknown, "another session's count says nothing");
        uploads.counted(7, 1, false);
        assert_eq!(uploads.bound(7), RowBound::InFlight, "an upload in flight marks InFlight without blocking cached reads");
        uploads.counted(7, 0, true);
        assert!(matches!(uploads.bound(7), RowBound::AfterCleanup(g) if g != first), "an ended upload needs a cleanup");
    }

    async fn sqlite_client(root: &std::path::Path) -> Client {
        Client::builder().homeserver_url("http://127.0.0.1:1")
            .server_versions([MatrixVersion::V1_11])
            .sqlite_store(root, Some("isolated-cache-test-secret"))
            .build().await.unwrap()
    }
    fn file(uri: &str) -> MediaRequestParameters {
        MediaRequestParameters { source: MediaSource::Plain(uri.into()), format: MediaFormat::File }
    }

    #[tokio::test]
    async fn small_files_and_avatars_are_read_while_the_media_database_exceeds_the_budget() {
        let root = tempfile::tempdir().unwrap();
        let client = sqlite_client(root.path()).await;
        let max = crate::memory_budget::IMAGE_FILE_BYTES;
        let (echo, avatar) = (file("mxc://send-queue.localhost/big-echo"), file("mxc://example.org/avatar"));
        {
            let store = client.media_store().lock().await.unwrap();
            store.set_media_retention_policy(retention_policy()).await.unwrap();
            // A pending upload outside the policy grows the database past the read budget.
            store.add_media_content(&echo, vec![7; max + 1024 * 1024], IgnoreMediaRetentionPolicy::Yes).await.unwrap();
            store.add_media_content(&avatar, b"avatar".to_vec(), IgnoreMediaRetentionPolicy::No).await.unwrap();
            assert!(store.get_size().await.unwrap().unwrap() > max);
        }
        let owner = Worker::start();
        let current: Current = Arc::new(|| true);
        note_own_uploads(0, false);
        assert_eq!(read_from(&owner, client.clone(), avatar.clone(), max, current.clone()).await.expect("an avatar is read from the cache").unwrap(), b"avatar");
        assert!(read_from(&owner, client.clone(), echo, max, current.clone()).await.is_err(), "a pending upload is still bounded by the database");
        note_own_uploads(1, false);
        assert_eq!(
            read_from(&owner, client.clone(), avatar.clone(), max, current.clone())
                .await
                .expect("cached avatar remains readable from SQLite while an upload is in flight")
                .unwrap(),
            b"avatar"
        );
        // An oversized non-echo row exceeding `max` is still rejected by its actual byte length.
        let oversized = file("mxc://example.org/oversized-during-upload");
        {
            let store = client.media_store().lock().await.unwrap();
            store.add_media_content(&oversized, vec![9; max + 1], IgnoreMediaRetentionPolicy::Yes).await.unwrap();
            store.set_ignore_media_retention_policy(&oversized, IgnoreMediaRetentionPolicy::No).await.unwrap();
        }
        assert!(
            read_from(&owner, client.clone(), oversized.clone(), max, current.clone()).await.is_err(),
            "an oversized row is still rejected by its own byte length during upload"
        );
        note_own_uploads(0, true);
        assert_eq!(
            read_from(&owner, client.clone(), oversized, max, current.clone()).await.unwrap(),
            None,
            "oversized row is cleaned once the upload ends"
        );
        assert_eq!(read_from(&owner, client, avatar, max, current).await.expect("read again once the upload ended").unwrap(), b"avatar");
        assert!(owner.stop(Instant::now() + Duration::from_secs(5)));
    }

    #[tokio::test]
    async fn an_uploaded_row_above_the_cap_is_cleaned_before_it_could_be_read() {
        let root = tempfile::tempdir().unwrap();
        let client = sqlite_client(root.path()).await;
        let (cap, max) = (1024 * 1024, 2 * 1024 * 1024);
        let (echo, uploaded, small) = (file("mxc://send-queue.localhost/echo"), file("mxc://example.org/uploaded"), file("mxc://example.org/small"));
        {
            let store = client.media_store().lock().await.unwrap();
            store.set_media_retention_policy(MediaRetentionPolicy::empty().with_max_file_size(Some(cap))).await.unwrap();
            store.add_media_content(&echo, vec![1; 3 * cap as usize], IgnoreMediaRetentionPolicy::Yes).await.unwrap();
            store.add_media_content(&small, b"small".to_vec(), IgnoreMediaRetentionPolicy::No).await.unwrap();
            // What the send queue leaves once an upload is sent: a row above the cap,
            // under the final URI, back under the policy.
            store.add_media_content(&uploaded, vec![2; cap as usize + cap as usize / 2], IgnoreMediaRetentionPolicy::Yes).await.unwrap();
            store.set_ignore_media_retention_policy(&uploaded, IgnoreMediaRetentionPolicy::No).await.unwrap();
        }
        let owner = Worker::start();
        let current: Current = Arc::new(|| true);
        note_own_uploads(0, true);
        assert_eq!(read_from(&owner, client.clone(), uploaded, max, current.clone()).await.unwrap(), None, "cleaned, never read");
        assert_eq!(read_from(&owner, client, small, max, current).await.unwrap().unwrap(), b"small");
        assert!(owner.stop(Instant::now() + Duration::from_secs(5)));
    }

    #[tokio::test]
    async fn unknown_storage_bound_is_rejected_without_unbounded_fallback() {
        let client = Client::builder().homeserver_url("http://127.0.0.1:1")
            .server_versions([MatrixVersion::V1_11]).build().await.unwrap();
        let request = MediaRequestParameters {
            source: MediaSource::Plain("mxc://send-queue.localhost/unknown".into()), format: MediaFormat::File,
        };
        let owner = Worker::start();
        assert!(read_from(&owner, client, request, 8 * 1024 * 1024, Arc::new(|| true)).await.is_err());
        assert!(owner.stop(Instant::now() + Duration::from_secs(5)));
    }
}
