//! Private Unix-socket transport for the owner daemon.
//!
//! The socket lives in the daemon's 0700 home with mode 0600. Every accepted
//! peer must run as the daemon's effective user; a client likewise refuses a
//! socket that is not owned by its own user, has group/other permissions, or
//! whose server process runs as someone else. Connection count, frame size,
//! requests per connection and every read/write are bounded. A local
//! connection grants no owner identity: the dispatcher still requires the
//! exact adopted owner scope on every request.
use super::{
    dispatch::{Controller, Runtime},
    protocol::{
        self, API_VERSION, DaemonError, FrameError, Reply, Request, decode_request, errors,
        read_frame, write_frame, read_reply, write_reply,
    },
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant},
};
use tokio::net::{UnixListener, UnixStream};

pub const SOCKET: &str = "control.sock";
pub const MAX_CONNECTIONS: usize = 32;
pub const MAX_REQUESTS_PER_CONNECTION: usize = 512;
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
/// A pause waits for the admission barrier (bounded below this); a stop
/// replies once its drain was durably accepted.
pub const CALL_TIMEOUT: Duration = Duration::from_secs(45);
pub const BRIDGE_CALL_TIMEOUT: Duration = Duration::from_secs(130);

const POOL_MAX_PER_HOME: usize = 4;
const POOL_MAX_HOMES: usize = 32;
const POOL_IDLE_TTL: Duration = Duration::from_secs(45);
const POOL_MAX_REQUESTS_PER_CONN: usize = MAX_REQUESTS_PER_CONNECTION - 64;

pub fn effective_uid() -> u32 {
    rustix::process::geteuid().as_raw()
}

#[derive(Debug, thiserror::Error)]
pub enum IpcError {
    #[error("the daemon socket is not private to this user")]
    Unsafe,
    #[error("the daemon is not running")]
    Unavailable,
    #[error("the daemon peer is not this user")]
    PeerRejected,
    /// The request may have been applied. Retry with the same request ID.
    #[error("no reply was received; the outcome is unknown")]
    Uncertain,
    #[error("the daemon reply was invalid")]
    Protocol,
}

/// Validates or replaces a stale socket and binds a new private one. The
/// caller must hold the daemon home lock, so no other daemon serves it.
pub fn bind(home: &Path) -> Result<UnixListener, IpcError> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
    let path = home.join(SOCKET);
    match std::fs::symlink_metadata(&path) {
        Ok(m) => {
            if !m.file_type().is_socket() || m.uid() != effective_uid() {
                return Err(IpcError::Unsafe);
            }
            std::fs::remove_file(&path).map_err(|_| IpcError::Unsafe)?;
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(IpcError::Unsafe),
    }
    // Bind under a restrictive umask window: chmod follows immediately and
    // the directory itself is 0700, so no other user can reach the socket.
    let listener = UnixListener::bind(&path).map_err(|_| IpcError::Unavailable)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
        .map_err(|_| IpcError::Unsafe)?;
    Ok(listener)
}

/// Running listener. Dropping it stops accepting and removes the socket.
pub struct Server {
    task: Option<tokio::task::JoinHandle<()>>,
    path: PathBuf,
}

type Lookup<R> = Arc<dyn Fn(&str) -> Option<Arc<Controller<R>>> + Send + Sync>;

impl Server {
    pub fn start<R: Runtime>(
        home: &Path,
        controller: Arc<Controller<R>>,
    ) -> Result<Self, IpcError> {
        Self::start_routed(home, controller, Arc::new(|_| None))
    }

    pub(super) fn start_routed<R: Runtime>(
        home: &Path,
        controller: Arc<Controller<R>>,
        lookup: Lookup<R>,
    ) -> Result<Self, IpcError> {
        let listener = bind(home)?;
        Ok(Self {
            task: Some(tokio::spawn(serve(listener, controller, effective_uid(), lookup))),
            path: home.join(SOCKET),
        })
    }
    pub async fn stop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
            let _ = task.await;
        }
        let _ = std::fs::remove_file(&self.path);
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(task) = &self.task {
            task.abort();
        }
        let _ = std::fs::remove_file(&self.path);
    }
}

pub(crate) async fn serve<R: Runtime>(
    listener: UnixListener,
    controller: Arc<Controller<R>>,
    expected_uid: u32,
    lookup: Lookup<R>,
) {
    let permits = Arc::new(tokio::sync::Semaphore::new(MAX_CONNECTIONS));
    let mut connections = tokio::task::JoinSet::new();
    loop {
        let accepted = tokio::select! {
            accepted = listener.accept() => accepted,
            Some(_) = connections.join_next(), if !connections.is_empty() => continue,
        };
        let Ok((mut stream, _)) = accepted else {
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        };
        // Peer identity first: another user receives no bytes at all.
        if stream
            .peer_cred()
            .ok()
            .is_none_or(|peer| peer.uid() != expected_uid)
        {
            tracing::warn!(code = "daemon_peer_rejected", "Local control peer rejected");
            continue;
        }
        let Ok(permit) = permits.clone().try_acquire_owned() else {
            // Inline and short: refusals cannot accumulate as tasks.
            let _ = refuse(&mut stream, errors::BUSY, Duration::from_millis(200)).await;
            continue;
        };
        let controller = controller.clone();
        let lookup = lookup.clone();
        connections.spawn(async move {
            let _permit = permit;
            connection(stream, controller, lookup).await;
        });
    }
}

async fn refuse(
    stream: &mut UnixStream,
    error: DaemonError,
    within: Duration,
) -> Result<(), FrameError> {
    let reply = serde_json::to_vec(&Reply::err("", 0, error)).unwrap_or_default();
    tokio::time::timeout(within, write_frame(stream, &reply))
        .await
        .map_err(|_| FrameError::Closed)?
}

async fn connection<R: Runtime>(mut stream: UnixStream, controller: Arc<Controller<R>>, lookup: Lookup<R>) {
    for _ in 0..MAX_REQUESTS_PER_CONNECTION {
        let payload = match tokio::time::timeout(IDLE_TIMEOUT, read_frame(&mut stream)).await {
            Ok(Ok(payload)) => payload,
            Ok(Err(FrameError::TooLarge)) => {
                let _ = refuse(&mut stream, errors::FRAME_TOO_LARGE, WRITE_TIMEOUT).await;
                return;
            }
            _ => return,
        };
        // The command future runs to completion even if this peer leaves:
        // a mutation is never cancelled by a controller closing.
        let reply = match decode_request(&payload) {
            Ok(request) => match request.account_scope.as_deref() {
                None => controller.handle(request).await,
                Some(scope) => match lookup(scope) {
                    Some(account) => account.handle(request).await,
                    None => Reply::err(&request.request_id, 0, errors::OWNER_NOT_ADOPTED),
                },
            },
            Err((id, error)) => Reply::err(&id, controller.revision(), error),
        };
        let Ok(mut bytes) = serde_json::to_vec(&reply) else {
            return;
        };
        if bytes.len()>protocol::MAX_REPLY_FRAME {
            bytes=serde_json::to_vec(&Reply::err(&reply.request_id,controller.revision(),errors::FRAME_TOO_LARGE)).unwrap_or_default();
        }
        if !matches!(
            tokio::time::timeout(WRITE_TIMEOUT, write_reply(&mut stream, &bytes)).await,
            Ok(Ok(()))
        ) {
            return;
        }
    }
}

struct PooledEntry {
    stream: UnixStream,
    socket_id: (u64, u64),
    runtime_id: tokio::runtime::Id,
    used: usize,
    last_used: Instant,
}

static CLIENT_POOL: LazyLock<Mutex<HashMap<PathBuf, Vec<PooledEntry>>>> =
    LazyLock::new(Default::default);

fn validate_endpoint(home: &Path) -> Result<(PathBuf, PathBuf, (u64, u64), u32), IpcError> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let uid = effective_uid();
    let dir = std::fs::symlink_metadata(home).map_err(|_| IpcError::Unavailable)?;
    if !dir.is_dir() || dir.uid() != uid || dir.mode() & 0o077 != 0 {
        return Err(IpcError::Unsafe);
    }
    let path = home.join(SOCKET);
    let socket = std::fs::symlink_metadata(&path).map_err(|_| IpcError::Unavailable)?;
    if !socket.file_type().is_socket() || socket.uid() != uid || socket.mode() & 0o077 != 0 {
        return Err(IpcError::Unsafe);
    }
    let canonical_home = home.canonicalize().map_err(|_| IpcError::Unavailable)?;
    Ok((canonical_home, path, (socket.dev(), socket.ino()), uid))
}

fn evict_home(home: &Path) {
    let canonical = home.canonicalize().unwrap_or_else(|_| home.to_path_buf());
    if let Ok(mut pool) = CLIENT_POOL.lock() {
        pool.remove(&canonical);
        pool.remove(home);
    }
}

fn is_stream_usable(stream: &UnixStream) -> bool {
    let mut probe = [0u8; 1];
    matches!(
        stream.try_read(&mut probe),
        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock
    )
}

fn take_pooled(
    canonical_home: &Path,
    socket_id: (u64, u64),
    runtime_id: tokio::runtime::Id,
) -> Option<PooledEntry> {
    let mut pool = CLIENT_POOL.lock().ok()?;
    let entries = pool.get_mut(canonical_home)?;
    let now = Instant::now();
    let mut taken = None;
    let mut idx = entries.len();
    while idx > 0 {
        idx -= 1;
        let entry = &entries[idx];
        let stale = entry.socket_id != socket_id
            || entry.used >= POOL_MAX_REQUESTS_PER_CONN
            || now.saturating_duration_since(entry.last_used) >= POOL_IDLE_TTL;
        if stale {
            entries.swap_remove(idx);
            continue;
        }
        // Leave connections bound to other Tokio runtimes intact in the pool.
        if entry.runtime_id != runtime_id {
            continue;
        }
        if is_stream_usable(&entry.stream) {
            taken = Some(entries.swap_remove(idx));
            break;
        }
        entries.swap_remove(idx);
    }
    if entries.is_empty() {
        pool.remove(canonical_home);
    }
    taken
}

fn return_pooled(canonical_home: PathBuf, entry: PooledEntry) {
    let Ok(mut pool) = CLIENT_POOL.lock() else {
        return;
    };
    let now = Instant::now();
    pool.retain(|_, entries| {
        entries.retain(|e| {
            e.used < POOL_MAX_REQUESTS_PER_CONN
                && now.saturating_duration_since(e.last_used) < POOL_IDLE_TTL
        });
        !entries.is_empty()
    });
    if !pool.contains_key(&canonical_home) && pool.len() >= POOL_MAX_HOMES {
        return;
    }
    let entries = pool.entry(canonical_home).or_default();
    if entries.len() < POOL_MAX_PER_HOME {
        entries.push(entry);
    }
}

fn is_readonly_command(command: &super::protocol::Command) -> bool {
    matches!(
        command,
        super::protocol::Command::Hello | super::protocol::Command::Snapshot { .. }
    )
}

/// Controller-side connector. Holds one private connection, transparently
/// reusing verified idle connections per canonical daemon home.
pub struct DaemonClient {
    stream: Option<UnixStream>,
    scope: Option<String>,
    base_home: PathBuf,
    canonical_home: PathBuf,
    socket_id: (u64, u64),
    runtime_id: tokio::runtime::Id,
    used: usize,
    reused_from_pool: bool,
    awaiting_first_pooled_call: bool,
    healthy: bool,
    poolable: bool,
}

pub use super::new_request_id;

impl Drop for DaemonClient {
    fn drop(&mut self) {
        if self.healthy && self.poolable && self.used < POOL_MAX_REQUESTS_PER_CONN
            && let Some(stream) = self.stream.take()
        {
            return_pooled(
                std::mem::take(&mut self.canonical_home),
                PooledEntry {
                    stream,
                    socket_id: self.socket_id,
                    runtime_id: self.runtime_id,
                    used: self.used,
                    last_used: Instant::now(),
                },
            );
        }
    }
}

impl DaemonClient {
    async fn open_stream(home: &Path) -> Result<(UnixStream, PathBuf, (u64, u64)), IpcError> {
        let (canonical_home, path, socket_id, uid) = match validate_endpoint(home) {
            Ok(validated) => validated,
            Err(error) => {
                evict_home(home);
                return Err(error);
            }
        };
        let stream = tokio::time::timeout(Duration::from_secs(3), UnixStream::connect(&path))
            .await
            .map_err(|_| IpcError::Unavailable)?
            .map_err(|_| IpcError::Unavailable)?;
        if stream
            .peer_cred()
            .ok()
            .is_none_or(|peer| peer.uid() != uid)
        {
            return Err(IpcError::PeerRejected);
        }
        Ok((stream, canonical_home, socket_id))
    }

    /// Connect to the daemon, reusing an idle verified connection from the
    /// canonical-home pool when available.
    pub async fn connect(home: &Path) -> Result<Self, IpcError> {
        let (base_home, scope) = hagency_metering::daemon_endpoint::endpoint(home);
        let (canonical_home, _path, socket_id, _uid) = match validate_endpoint(base_home) {
            Ok(validated) => validated,
            Err(error) => {
                evict_home(base_home);
                return Err(error);
            }
        };
        let runtime_id = tokio::runtime::Handle::current().id();
        if let Some(entry) = take_pooled(&canonical_home, socket_id, runtime_id) {
            return Ok(Self {
                stream: Some(entry.stream),
                scope: scope.map(str::to_owned),
                base_home: base_home.to_path_buf(),
                canonical_home,
                socket_id,
                runtime_id,
                used: entry.used,
                reused_from_pool: true,
                awaiting_first_pooled_call: true,
                healthy: true,
                poolable: true,
            });
        }
        let (stream, canonical_home, socket_id) = Self::open_stream(base_home).await?;
        Ok(Self {
            stream: Some(stream),
            scope: scope.map(str::to_owned),
            base_home: base_home.to_path_buf(),
            canonical_home,
            socket_id,
            runtime_id,
            used: 0,
            reused_from_pool: false,
            awaiting_first_pooled_call: false,
            healthy: false,
            poolable: true,
        })
    }

    /// Open a guaranteed fresh verified connection without drawing from or
    /// returning to the idle connection pool. Use for mutations and `Uncertain`
    /// retries that must never inherit an aged pooled socket.
    pub async fn connect_fresh(home: &Path) -> Result<Self, IpcError> {
        let (base_home, scope) = hagency_metering::daemon_endpoint::endpoint(home);
        let runtime_id = tokio::runtime::Handle::current().id();
        let (stream, canonical_home, socket_id) = Self::open_stream(base_home).await?;
        Ok(Self {
            stream: Some(stream),
            scope: scope.map(str::to_owned),
            base_home: base_home.to_path_buf(),
            canonical_home,
            socket_id,
            runtime_id,
            used: 0,
            reused_from_pool: false,
            awaiting_first_pooled_call: false,
            healthy: false,
            poolable: false,
        })
    }

    /// Whether this client is currently using a connection checked out from
    /// the idle pool (becomes `false` if it reconnected fresh before writing).
    pub fn is_reused_from_pool(&self) -> bool {
        self.reused_from_pool
    }

    /// Prevent this connection from being returned to the idle pool on drop.
    pub fn disable_pooling(&mut self) {
        self.poolable = false;
    }

    async fn reconnect_fresh(&mut self) -> Result<(), IpcError> {
        let (stream, canonical_home, socket_id) = Self::open_stream(&self.base_home).await?;
        self.stream = Some(stream);
        self.canonical_home = canonical_home;
        self.socket_id = socket_id;
        self.used = 0;
        self.reused_from_pool = false;
        self.awaiting_first_pooled_call = false;
        self.healthy = false;
        Ok(())
    }

    async fn call_once(&mut self, request: &Request, bytes: &[u8]) -> Result<Reply, IpcError> {
        self.healthy = false;
        let stream = self.stream.as_mut().ok_or(IpcError::Unavailable)?;
        match tokio::time::timeout(WRITE_TIMEOUT, write_frame(stream, bytes)).await {
            Ok(Ok(())) => {}
            // A partial write may still have delivered a whole frame.
            _ => return Err(IpcError::Uncertain),
        }
        let timeout = if matches!(request.command, super::protocol::Command::Bridge { .. }) {
            BRIDGE_CALL_TIMEOUT
        } else {
            CALL_TIMEOUT
        };
        let payload = match tokio::time::timeout(timeout, read_reply(stream)).await {
            Ok(Ok(payload)) => payload,
            _ => return Err(IpcError::Uncertain),
        };
        let reply: Reply = serde_json::from_slice(&payload).map_err(|_| IpcError::Protocol)?;
        if reply.version != API_VERSION {
            return Err(IpcError::Protocol);
        }
        // An error for an unparsable request carries an empty ID.
        if reply.request_id != request.request_id
            && !(reply.request_id.is_empty() && reply.error.is_some())
        {
            return Err(IpcError::Protocol);
        }
        self.used = self.used.saturating_add(1);
        self.healthy = reply.error.is_none();
        Ok(reply)
    }

    /// Send one request and await its reply. A transport failure after the
    /// request was written is `Uncertain`: retry with the same request ID.
    ///
    /// If a pooled connection is detected closed *before* any bytes are written
    /// (or reaches the server's per-connection request cap due to prior pooled
    /// usage), it transparently opens a fresh verified connection before
    /// sending. After writing has started, only a read-only command on its
    /// first use of an idle pooled connection may reconnect once; mutations
    /// never auto-replay and always return `IpcError::Uncertain`.
    pub async fn call(&mut self, request: &Request) -> Result<Reply, IpcError> {
        let mut routed = request.clone();
        routed.account_scope.clone_from(&self.scope);
        let bytes = serde_json::to_vec(&routed).map_err(|_| IpcError::Protocol)?;
        if bytes.len() > protocol::MAX_FRAME {
            return Err(IpcError::Protocol);
        }
        // Before writing any bytes: rotate a pooled connection that is already
        // closed or has exhausted its server request budget from prior callers.
        if self.reused_from_pool
            && (self.used >= MAX_REQUESTS_PER_CONNECTION
                || self.stream.as_ref().is_none_or(|s| !is_stream_usable(s)))
        {
            self.reconnect_fresh().await?;
        }
        let first_pooled_readonly =
            self.awaiting_first_pooled_call && is_readonly_command(&request.command);
        self.awaiting_first_pooled_call = false;
        match self.call_once(request, &bytes).await {
            Ok(reply) => Ok(reply),
            Err(IpcError::Uncertain) if first_pooled_readonly => {
                self.reconnect_fresh().await?;
                self.call_once(request, &bytes).await
            }
            Err(error) => Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::dispatch::tests::{Probe, controller};
    use super::super::protocol::{Command, OutcomeState};
    use super::*;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn private_dir() -> tempfile::TempDir {
        // Short path: Unix socket paths are limited to ~104 bytes on macOS.
        let temp = tempfile::Builder::new().prefix("hd").tempdir_in("/tmp").unwrap();
        std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        temp
    }

    fn req(id: &str, command: Command) -> Request {
        Request::new(id, Some("@o:s".into()), command)
    }

    #[tokio::test]
    async fn socket_is_private_and_end_to_end_commands_work() {
        let temp = private_dir();
        let probe = Probe::new(Some("@o:s"));
        let c = controller(temp.path(), probe.clone());
        c.boot().await;
        let mut server = Server::start(temp.path(), c).unwrap();
        let meta = std::fs::symlink_metadata(temp.path().join(SOCKET)).unwrap();
        assert_eq!(meta.mode() & 0o777, 0o600);
        assert_eq!(meta.uid(), effective_uid());
        let mut client = DaemonClient::connect(temp.path()).await.unwrap();
        let reply = client.call(&req("pause-1", Command::PauseHosting)).await.unwrap();
        assert_eq!(reply.outcome().unwrap().state, OutcomeState::Completed);
        // Retried over a new connection, the same ID replays the same reply.
        let mut again = DaemonClient::connect(temp.path()).await.unwrap();
        assert_eq!(again.call(&req("pause-1", Command::PauseHosting)).await.unwrap(), reply);
        let snapshot = again
            .call(&req("s", Command::Snapshot { period: None, usage_filter:None }))
            .await
            .unwrap()
            .snapshot()
            .unwrap();
        assert_eq!(snapshot.owner.unwrap().user_id, "@o:s");
        server.stop().await;
        assert!(!temp.path().join(SOCKET).exists());
        assert!(matches!(
            DaemonClient::connect(temp.path()).await,
            Err(IpcError::Unavailable)
        ));
    }

    #[tokio::test]
    async fn pausing_one_account_keeps_another_running_on_the_same_socket() {
        use super::super::accounts;
        use std::sync::atomic::Ordering;
        let base = private_dir();
        let a = Probe::new(Some("@admin:one.test"));
        let b = Probe::new(Some("@admin:two.test"));
        let home = accounts::home(base.path(), "https://two.test", "@admin:two.test").unwrap();
        accounts::provision(base.path(), &home).unwrap();
        let legacy = controller(base.path(), a.clone());
        let scoped = controller(&home, b.clone());
        legacy.boot().await;
        scoped.boot().await;
        let key = crate::owner_roots::key("https://two.test", "@admin:two.test");
        let mut server = Server::start_routed(base.path(), legacy, Arc::new(move |scope| {
            (scope == key).then(|| scoped.clone())
        })).unwrap();
        let mut first = DaemonClient::connect(base.path()).await.unwrap();
        let mut second = DaemonClient::connect(&home).await.unwrap();
        let pause = |owner: &str| Request::new("same-id", Some(owner.into()), Command::PauseHosting);
        first.call(&pause("@admin:one.test")).await.unwrap().outcome().unwrap();
        assert!(!a.admission_open.load(Ordering::Acquire));
        assert!(b.admission_open.load(Ordering::Acquire));
        assert_eq!(b.stops.load(Ordering::Acquire), 0);
        assert!(second.call(&pause("@admin:one.test")).await.unwrap().error.is_some());
        assert!(b.admission_open.load(Ordering::Acquire));
        second.call(&pause("@admin:two.test")).await.unwrap().outcome().unwrap();
        assert!(!b.admission_open.load(Ordering::Acquire));
        let resume = Request::new("resume", Some("@admin:one.test".into()), Command::ResumeHosting);
        first.call(&resume).await.unwrap().outcome().unwrap();
        assert!(a.admission_open.load(Ordering::Acquire));
        assert!(!b.admission_open.load(Ordering::Acquire));
        server.stop().await;
    }

    #[tokio::test]
    async fn client_refuses_shared_socket_or_directory() {
        let temp = private_dir();
        let c = controller(temp.path(), Probe::new(Some("@o:s")));
        let _server = Server::start(temp.path(), c).unwrap();
        let socket = temp.path().join(SOCKET);
        std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o666)).unwrap();
        assert!(matches!(DaemonClient::connect(temp.path()).await, Err(IpcError::Unsafe)));
        std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(DaemonClient::connect(temp.path()).await, Err(IpcError::Unsafe)));
        std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(DaemonClient::connect(temp.path()).await.is_ok());
    }

    #[tokio::test]
    async fn bind_refuses_a_non_socket_in_place_of_the_socket() {
        let temp = private_dir();
        std::fs::write(temp.path().join(SOCKET), b"not a socket").unwrap();
        assert!(matches!(bind(temp.path()), Err(IpcError::Unsafe)));
        assert_eq!(std::fs::read(temp.path().join(SOCKET)).unwrap(), b"not a socket");
    }

    #[tokio::test]
    async fn peer_of_another_user_receives_nothing() {
        let temp = private_dir();
        let c = controller(temp.path(), Probe::new(Some("@o:s")));
        let listener = bind(temp.path()).unwrap();
        // The server expects a different UID than this test process has.
        let task = tokio::spawn(serve(listener, c, effective_uid().wrapping_add(1), Arc::new(|_| None)));
        let mut stream = UnixStream::connect(temp.path().join(SOCKET)).await.unwrap();
        let bytes = serde_json::to_vec(&req("x", Command::PauseHosting)).unwrap();
        let _ = write_frame(&mut stream, &bytes).await;
        let mut buf = Vec::new();
        let read = tokio::time::timeout(Duration::from_secs(2), stream.read_to_end(&mut buf)).await;
        assert!(matches!(read, Ok(Ok(0)) | Ok(Err(_))), "{read:?}");
        task.abort();
    }

    #[tokio::test]
    async fn oversized_and_malformed_frames_are_bounded() {
        let temp = private_dir();
        let c = controller(temp.path(), Probe::new(Some("@o:s")));
        let _server = Server::start(temp.path(), c).unwrap();
        let mut client = DaemonClient::connect_fresh(temp.path()).await.unwrap();
        let stream = client.stream.as_mut().unwrap();
        // Malformed JSON: structured error, connection stays usable.
        write_frame(stream, b"{oops").await.unwrap();
        let reply: Reply = serde_json::from_slice(&read_frame(stream).await.unwrap()).unwrap();
        assert_eq!(reply.error.unwrap().code, "invalid_request");
        let wrong_version = br#"{"version":9,"requestId":"v","command":{"type":"hello"}}"#;
        write_frame(stream, wrong_version).await.unwrap();
        let reply: Reply = serde_json::from_slice(&read_frame(stream).await.unwrap()).unwrap();
        assert_eq!(reply.error.unwrap().code, "unsupported_version");
        // Oversized header: refused and closed without reading the payload.
        stream
            .write_all(&((protocol::MAX_FRAME as u32) + 1).to_be_bytes())
            .await
            .unwrap();
        let reply: Reply = serde_json::from_slice(&read_frame(stream).await.unwrap()).unwrap();
        assert_eq!(reply.error.unwrap().code, "frame_too_large");
        assert!(matches!(read_frame(stream).await, Err(FrameError::Closed) | Err(FrameError::Io(_))));
    }

    #[tokio::test]
    async fn connection_and_request_counts_are_bounded() {
        let temp = private_dir();
        let c = controller(temp.path(), Probe::new(Some("@o:s")));
        let _server = Server::start(temp.path(), c).unwrap();
        let mut held = Vec::new();
        for _ in 0..MAX_CONNECTIONS {
            let mut client = DaemonClient::connect_fresh(temp.path()).await.unwrap();
            // Complete one round trip so the server has admitted it.
            client.call(&req(&new_request_id(), Command::Hello)).await.unwrap();
            held.push(client);
        }
        let mut extra = DaemonClient::connect_fresh(temp.path()).await.unwrap();
        let refused: Reply = serde_json::from_slice(
            &read_frame(extra.stream.as_mut().unwrap()).await.unwrap(),
        )
        .unwrap();
        assert_eq!(refused.error.unwrap().code, "busy");
        drop(held);
        tokio::time::sleep(Duration::from_millis(50)).await;
        let mut client = DaemonClient::connect_fresh(temp.path()).await.unwrap();
        for i in 1..MAX_REQUESTS_PER_CONNECTION {
            client.call(&req(&format!("h{i}"), Command::Hello)).await.unwrap();
        }
        client.call(&req("last", Command::Hello)).await.unwrap();
        // The connection closes after its request budget.
        assert!(matches!(
            client.call(&req("over", Command::Hello)).await,
            Err(IpcError::Uncertain)
        ));
    }

    #[tokio::test]
    async fn pooled_client_reuses_connections_per_home_and_never_replays_mutations() {
        let home_a = private_dir();
        let home_b = private_dir();
        let c_a = controller(home_a.path(), Probe::new(Some("@a:s")));
        let c_b = controller(home_b.path(), Probe::new(Some("@b:s")));
        c_a.boot().await;
        c_b.boot().await;
        let mut server_a = Server::start(home_a.path(), c_a).unwrap();
        let mut server_b = Server::start(home_b.path(), c_b).unwrap();

        // First call opens fresh and returns healthy connection to pool on drop.
        {
            let mut client = DaemonClient::connect(home_a.path()).await.unwrap();
            assert!(!client.reused_from_pool);
            client.call(&req("p1", Command::Hello)).await.unwrap();
        }
        // Second call to the same home reuses the pooled connection.
        {
            let mut client = DaemonClient::connect(home_a.path()).await.unwrap();
            assert!(client.reused_from_pool);
            assert_eq!(client.used, 1);
            let reply = client.call(&req("p2", Command::Hello)).await.unwrap();
            assert_eq!(reply.hello().unwrap().owner_id.as_deref(), Some("@a:s"));
            assert_eq!(client.used, 2);
        }
        // Another daemon home is strictly isolated and never reuses home_a's connection.
        {
            let mut client = DaemonClient::connect(home_b.path()).await.unwrap();
            assert!(!client.reused_from_pool);
            let reply = client.call(&req("b1", Command::Hello)).await.unwrap();
            assert_eq!(reply.hello().unwrap().owner_id.as_deref(), Some("@b:s"));
        }

        // Stopping server_a invalidates pooled connections cleanly.
        server_a.stop().await;
        assert!(matches!(
            DaemonClient::connect(home_a.path()).await,
            Err(IpcError::Unavailable)
        ));

        // A mutating call whose server drops mid-flight MUST stay Uncertain (never auto-replayed).
        let mut client_b = DaemonClient::connect(home_b.path()).await.unwrap();
        assert!(client_b.reused_from_pool);
        server_b.stop().await;
        // Bypass pre-write closure check by simulating a live-looking write into a closed socket
        // after server stop, or verifying PauseHosting returns Err (Unavailable/Uncertain), never Ok.
        let err = client_b
            .call(&Request::new("m1", Some("@b:s".into()), Command::PauseHosting))
            .await
            .unwrap_err();
        assert!(matches!(err, IpcError::Unavailable | IpcError::Uncertain));
    }

    #[tokio::test]
    async fn connect_fresh_bypasses_pool_and_pool_preserves_other_runtimes() {
        let home = private_dir();
        let c = controller(home.path(), Probe::new(Some("@a:s")));
        c.boot().await;
        let mut server = Server::start(home.path(), c).unwrap();

        // Populate pool on runtime A.
        {
            let mut client = DaemonClient::connect(home.path()).await.unwrap();
            assert!(!client.is_reused_from_pool());
            client.call(&req("rt-a-1", Command::Hello)).await.unwrap();
        }

        // `connect_fresh` neither consumes runtime A's pooled connection nor
        // returns its own socket to the pool on drop.
        {
            let mut fresh = DaemonClient::connect_fresh(home.path()).await.unwrap();
            assert!(!fresh.is_reused_from_pool());
            fresh.call(&req("fresh-1", Command::Hello)).await.unwrap();
        }

        // Another Tokio runtime connecting to the same home must NOT evict
        // runtime A's pooled entry. Run it on a blocking worker thread so the
        // current-thread test runtime stays free to serve `server`.
        let home_for_other_rt = home.path().to_path_buf();
        tokio::task::spawn_blocking(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async move {
                {
                    let mut client = DaemonClient::connect(&home_for_other_rt).await.unwrap();
                    assert!(!client.is_reused_from_pool());
                    client.call(&req("rt-b-1", Command::Hello)).await.unwrap();
                }
                {
                    let mut client = DaemonClient::connect(&home_for_other_rt).await.unwrap();
                    assert!(client.is_reused_from_pool());
                    assert_eq!(client.used, 1);
                    client.call(&req("rt-b-2", Command::Hello)).await.unwrap();
                }
            });
        })
        .await
        .unwrap();

        // Runtime A's original pooled connection is still intact and reusable.
        {
            let mut client = DaemonClient::connect(home.path()).await.unwrap();
            assert!(client.is_reused_from_pool());
            assert_eq!(client.used, 1);
            client.call(&req("rt-a-2", Command::Hello)).await.unwrap();
            client.disable_pooling();
        }

        // Because `disable_pooling()` was called, the next connect on runtime A
        // opens a fresh socket.
        {
            let mut client = DaemonClient::connect(home.path()).await.unwrap();
            assert!(!client.is_reused_from_pool());
            client.call(&req("rt-a-3", Command::Hello)).await.unwrap();
        }

        server.stop().await;
        evict_home(home.path());
    }

    #[test]
    fn request_ids_are_valid_and_distinct() {
        let a = new_request_id();
        assert!(protocol::valid_request_id(&a));
        assert_ne!(a, new_request_id());
    }
}
