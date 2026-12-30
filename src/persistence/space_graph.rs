//! Cached space membership for immediate room-list filtering after restart.
//! Adapted from project-robius/robrix c0a8644a. This is display data only;
//! joined-room state and all authorization still come from the Matrix client.

use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Condvar, Mutex, OnceLock},
};
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};
use matrix_sdk::{Client, RoomState};
use ruma::{OwnedRoomId, OwnedUserId, UserId};
use serde::{Deserialize, Serialize};

const VERSION: u8 = 1;
const MAX_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedSpace {
    pub parent_chain: Vec<OwnedRoomId>,
    pub rooms: HashSet<OwnedRoomId>,
    pub subspaces: HashSet<OwnedRoomId>,
}

pub type SavedSpaceGraph = HashMap<OwnedRoomId, SavedSpace>;

#[derive(Serialize, Deserialize)]
struct CacheFile {
    version: u8,
    user_id: OwnedUserId,
    graph: SavedSpaceGraph,
}

fn cache_path(user_id: &UserId) -> PathBuf {
    crate::accounts::account_dir(crate::cache_dir(), user_id).join("space_graph.json")
}

fn decode(bytes: &[u8], user_id: &UserId) -> anyhow::Result<SavedSpaceGraph> {
    anyhow::ensure!(
        bytes.len() as u64 <= MAX_BYTES,
        "space graph cache exceeds size limit"
    );
    let cached: CacheFile = serde_json::from_slice(bytes)?;
    anyhow::ensure!(
        cached.version == VERSION && cached.user_id == user_id,
        "space graph cache identity/version mismatch"
    );
    Ok(cached.graph)
}

/// Drop explicitly left spaces unless still reachable through a joined parent.
/// A space may have several parents; the saved parent chain is only one path.
fn prune_left_spaces(
    graph: &mut SavedSpaceGraph,
    state: impl Fn(&OwnedRoomId) -> Option<RoomState>,
) {
    let mut dropped: SavedSpaceGraph = graph
        .extract_if(|id, space| {
            let mut left = false;
            for id in std::iter::once(id).chain(&space.parent_chain) {
                match state(id) {
                    Some(RoomState::Joined) => return false,
                    Some(RoomState::Left | RoomState::Banned) => left = true,
                    _ => {}
                }
            }
            left
        })
        .collect();
    let mut to_visit: Vec<_> = graph.keys().cloned().collect();
    while let Some(id) = to_visit.pop() {
        let subspaces = graph
            .get(&id)
            .map(|s| s.subspaces.clone())
            .unwrap_or_default();
        for subspace in subspaces {
            if let Some(saved) = dropped.remove(&subspace) {
                graph.insert(subspace.clone(), saved);
                to_visit.push(subspace);
            }
        }
    }
}

struct PendingSave {
    path: PathBuf,
    user_id: OwnedUserId,
    graph: SavedSpaceGraph,
}

#[derive(Default)]
struct WriterState {
    /// Latest pending snapshot per destination path (coalesces rapid bursts).
    pending: Vec<PendingSave>,
    writing_path: Option<PathBuf>,
    submitted: u64,
    completed: u64,
}

struct SpaceGraphWriter {
    state: Mutex<WriterState>,
    wake: Condvar,
    idle: Condvar,
}

static WRITER: OnceLock<&'static SpaceGraphWriter> = OnceLock::new();

impl SpaceGraphWriter {
    fn start() -> &'static Self {
        let writer: &'static Self = Box::leak(Box::new(Self {
            state: Mutex::new(WriterState::default()),
            wake: Condvar::new(),
            idle: Condvar::new(),
        }));
        std::thread::Builder::new()
            .name("space-graph-writer".into())
            .spawn(move || loop {
                let job = {
                    let mut state = writer.state.lock().unwrap();
                    while state.pending.is_empty() {
                        state = writer.wake.wait(state).unwrap();
                    }
                    let job = state.pending.remove(0);
                    state.writing_path = Some(job.path.clone());
                    job
                };
                let write_res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    save_at(&job.path, &job.graph, &job.user_id)
                }));
                match write_res {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => makepad_widgets::error!("Failed to save space graph: {e}"),
                    Err(_) => makepad_widgets::error!("Space graph background writer panicked"),
                }
                let mut state = writer.state.lock().unwrap();
                state.writing_path = None;
                if state.pending.is_empty() {
                    state.completed = state.submitted;
                }
                writer.idle.notify_all();
            })
            .expect("space graph writer thread");
        writer
    }

    fn enqueue(&self, path: PathBuf, user_id: OwnedUserId, graph: SavedSpaceGraph) {
        let mut state = self.state.lock().unwrap();
        state.submitted += 1;
        if let Some(existing) = state.pending.iter_mut().find(|item| item.path == path) {
            existing.user_id = user_id;
            existing.graph = graph;
        } else {
            state.pending.push(PendingSave {
                path,
                user_id,
                graph,
            });
        }
        self.wake.notify_one();
    }

    fn flush(&self) {
        let mut state = self.state.lock().unwrap();
        let target = state.submitted;
        while state.completed < target {
            state = self.idle.wait(state).unwrap();
        }
    }

    fn cancel_and_wait(&self, path: &Path) {
        let mut state = self.state.lock().unwrap();
        state.pending.retain(|item| item.path != path);
        if state.pending.is_empty() && state.writing_path.is_none() {
            state.completed = state.submitted;
            self.idle.notify_all();
        }
        while state.writing_path.as_deref() == Some(path) {
            state = self.idle.wait(state).unwrap();
        }
    }

    fn wait_for_path(&self, path: &Path) {
        let mut state = self.state.lock().unwrap();
        while state.writing_path.as_deref() == Some(path)
            || state.pending.iter().any(|item| item.path == path)
        {
            state = self.idle.wait(state).unwrap();
        }
    }
}

fn writer() -> &'static SpaceGraphWriter {
    *WRITER.get_or_init(SpaceGraphWriter::start)
}

/// Blocks until all previously enqueued background space-graph saves have finished writing.
pub fn flush_space_graph_writes() {
    if let Some(writer) = WRITER.get() {
        writer.flush();
    }
}

pub async fn load_space_graph(client: &Client, user_id: &UserId) -> SavedSpaceGraph {
    let path = cache_path(user_id);
    let client = client.clone();
    let user_id = user_id.to_owned();
    tokio::task::spawn_blocking(move || -> anyhow::Result<SavedSpaceGraph> {
        if let Some(writer) = WRITER.get() {
            writer.wait_for_path(&path);
        }
        let file = match std::fs::File::open(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(SavedSpaceGraph::default()),
            Err(e) => return Err(e.into()),
        };
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
        let mut graph = decode(&bytes, &user_id)?;
        prune_left_spaces(&mut graph, |id| {
            client.get_room(id).map(|room| room.state())
        });
        Ok(graph)
    })
    .await
    .ok()
    .and_then(Result::ok)
    .unwrap_or_default()
}

/// Write atomically so an interrupted exit never destroys the previous cache.
fn save_at(path: &Path, graph: &SavedSpaceGraph, user_id: &UserId) -> anyhow::Result<()> {
    let bytes = serde_json::to_vec(&CacheFile {
        version: VERSION,
        user_id: user_id.to_owned(),
        graph: graph.clone(),
    })?;
    anyhow::ensure!(
        bytes.len() as u64 <= MAX_BYTES,
        "space graph cache exceeds size limit"
    );
    std::fs::create_dir_all(
        path.parent()
            .ok_or_else(|| anyhow::anyhow!("cache path has no parent"))?,
    )?;
    let temporary = path.with_extension(format!("{:016x}.tmp", rand::random::<u64>()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = (|| -> anyhow::Result<()> {
        let mut file = options.open(&temporary)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        std::fs::rename(&temporary, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

/// Enqueues the latest space-graph snapshot onto the background coalescing writer so the
/// UI thread never blocks on JSON serialization or synchronous `fsync`.
pub fn save_space_graph(graph: &SavedSpaceGraph, user_id: &UserId) -> anyhow::Result<()> {
    writer().enqueue(cache_path(user_id), user_id.to_owned(), graph.clone());
    Ok(())
}

/// A fresh login creates a new store, which cannot tell us what was left while logged out.
pub async fn delete_space_graph(user_id: &UserId) {
    let path = cache_path(user_id);
    if let Some(writer) = WRITER.get() {
        let cancel_path = path.clone();
        let _ = tokio::task::spawn_blocking(move || writer.cancel_and_wait(&cancel_path)).await;
    }
    if let Err(e) = tokio::fs::remove_file(&path).await
        && e.kind() != std::io::ErrorKind::NotFound
    {
        makepad_widgets::error!("Failed to remove space graph cache: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruma::{room_id, user_id};

    #[test]
    fn cache_roundtrip_rejects_wrong_account_version_and_corruption() {
        let user = user_id!("@alice:example.org");
        let graph: SavedSpaceGraph = [(
            room_id!("!space:example.org").to_owned(),
            SavedSpace {
                rooms: [room_id!("!room:example.org").to_owned()].into_iter().collect(),
                ..Default::default()
            },
        )]
        .into_iter()
        .collect();
        let mut file = CacheFile {
            version: VERSION,
            user_id: user.to_owned(),
            graph: graph.clone(),
        };
        let bytes = serde_json::to_vec(&file).unwrap();
        assert_eq!(decode(&bytes, user).unwrap(), graph);
        assert!(decode(&bytes, user_id!("@alice:other.org")).is_err());
        assert!(decode(&bytes[..bytes.len() - 1], user).is_err());
        file.version += 1;
        assert!(decode(&serde_json::to_vec(&file).unwrap(), user).is_err());
        assert!(decode(&vec![b' '; MAX_BYTES as usize + 1], user).is_err());
    }

    #[test]
    fn prune_retains_alternate_joined_parent_and_terminates_on_cycles() {
        let a = room_id!("!a:example.org").to_owned();
        let b = room_id!("!b:example.org").to_owned();
        let c = room_id!("!c:example.org").to_owned();
        let abandoned = room_id!("!left:example.org").to_owned();
        let mut graph: SavedSpaceGraph = [
            (
                a.clone(),
                SavedSpace {
                    subspaces: [b.clone()].into_iter().collect(),
                    ..Default::default()
                },
            ),
            (
                b.clone(),
                SavedSpace {
                    parent_chain: vec![abandoned.clone()],
                    subspaces: [c.clone()].into_iter().collect(),
                    ..Default::default()
                },
            ),
            (
                c.clone(),
                SavedSpace {
                    parent_chain: vec![abandoned.clone()],
                    subspaces: [b.clone()].into_iter().collect(),
                    ..Default::default()
                },
            ),
            (abandoned.clone(), SavedSpace::default()),
        ]
        .into_iter()
        .collect();
        prune_left_spaces(&mut graph, |id| {
            Some(if id == &a {
                RoomState::Joined
            } else {
                RoomState::Left
            })
        });
        assert_eq!(graph.len(), 3);
        assert!(graph.contains_key(&b) && graph.contains_key(&c));
        assert!(!graph.contains_key(&abandoned));
        prune_left_spaces(&mut graph, |_| Some(RoomState::Banned));
        assert!(graph.is_empty());
    }

    #[test]
    fn cache_file_is_atomic_and_account_paths_do_not_collide() {
        let dir = std::env::temp_dir().join(format!(
            "hagency-space-cache-{:016x}",
            rand::random::<u64>()
        ));
        let path = dir.join("graph.json");
        let user = user_id!("@alice:example.org");
        let graph = SavedSpaceGraph::default();
        save_at(&path, &graph, user).unwrap();
        assert_eq!(decode(&std::fs::read(&path).unwrap(), user).unwrap(), graph);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        assert_ne!(
            crate::accounts::account_dir(&dir, user),
            crate::accounts::account_dir(&dir, user_id!("@alice:other.org"))
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn background_writer_coalesces_bursts_and_flushes_latest_snapshot() {
        let dir = std::env::temp_dir().join(format!(
            "hagency-space-async-{:016x}",
            rand::random::<u64>()
        ));
        let path = dir.join("graph.json");
        let user = user_id!("@alice:example.org");
        let mut latest = SavedSpaceGraph::default();
        for n in 0..50 {
            let mut graph = SavedSpaceGraph::default();
            graph.insert(
                ruma::OwnedRoomId::try_from(format!("!space{n}:example.org")).unwrap(),
                SavedSpace {
                    rooms: [ruma::OwnedRoomId::try_from(format!("!room{n}:example.org")).unwrap()]
                        .into_iter()
                        .collect(),
                    ..Default::default()
                },
            );
            writer().enqueue(path.clone(), user.to_owned(), graph.clone());
            latest = graph;
        }
        flush_space_graph_writes();
        assert_eq!(decode(&std::fs::read(&path).unwrap(), user).unwrap(), latest);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
