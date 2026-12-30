//! Wallet lifecycle operations run in request order on the TSP worker.
//! Never hold the state mutex across an SDK await.
use super::*;
use std::fs;
use anyhow::{Result, ensure};

impl TspState {
    fn snapshot(&self) -> SavedTspState {
        let wallets = self
            .current_wallet
            .iter()
            .map(|w| w.metadata.clone())
            .chain(self.other_wallets.iter().map(|w| w.metadata().clone()))
            .collect();
        SavedTspState {
            wallets,
            default_wallet: self.current_wallet.as_ref().map(|_| 0),
            default_vid: self.current_local_vid.clone(),
            associations: self.associations.clone(),
        }
    }

    pub(super) fn retire_identity(&mut self) {
        self.current_local_vid = None;
        for (_, task) in std::mem::take(&mut self.receive_loop_tasks) {
            task.join_handle.abort();
        }
        self.pending_verification_requests.clear();
    }

    pub(super) fn remove_association(&mut self, user: &UserId, path: &Path) -> Result<()> {
        let mut next = self.snapshot();
        ensure!(
            next.associations.remove(user).is_some(),
            "No association for this user"
        );
        persistence::save_tsp_state(path, &next)?;
        self.associations = next.associations;
        self.pending_verification_requests
            .retain(|v| v.responding_user_id != user);
        Ok(())
    }
}

impl TspWalletMetadata {
    pub(super) fn for_import(name: &str, path: &str, password: String) -> Result<Self> {
        let name = name.trim();
        ensure!(
            !name.is_empty() && !password.is_empty(),
            "Missing wallet name or password"
        );
        let path = Path::new(path.trim());
        validate_file(path)?;
        let path = path.canonicalize()?;
        let path = path
            .to_str()
            .ok_or_else(|| anyhow!("Invalid wallet path"))?;
        Ok(Self {
            wallet_name: name.to_owned(),
            url: TspWalletSqliteUrl(format!("sqlite:///{path}")),
            password,
        })
    }

    fn local_file(&self) -> Result<fs::Metadata> {
        ensure!(
            self.url.0.starts_with("sqlite:///"),
            "Expected a local SQLite wallet"
        );
        validate_file(
            self.url
                .get_path()
                .ok_or_else(|| anyhow!("Missing wallet path"))?,
        )
    }
}

fn validate_file(path: &Path) -> Result<fs::Metadata> {
    ensure!(
        path.is_absolute()
            && !path
                .components()
                .any(|c| c == std::path::Component::ParentDir)
            && path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("sqlite")),
        "Expected an absolute .sqlite file path"
    );
    let info = fs::symlink_metadata(path)?;
    ensure!(
        info.is_file(),
        "Wallet must be a regular file, not a link or directory"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(info.nlink() == 1, "Wallet has multiple links");
    }
    Ok(info)
}

fn same_file(first: &fs::Metadata, second: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        first.dev() == second.dev() && first.ino() == second.ino()
    }
    #[cfg(not(unix))]
    {
        first
            .created()
            .is_ok_and(|t| second.created().ok() == Some(t))
    }
}

impl OpenedTspWallet {
    fn check_file(&self) -> Result<()> {
        let info = self.metadata.local_file()?;
        ensure!(
            self.opened_file
                .as_ref()
                .is_some_and(|original| same_file(original, &info)),
            "Wallet file changed after opening"
        );
        Ok(())
    }
}

pub(super) async fn import(
    state: &Mutex<TspState>,
    path: &Path,
    metadata: TspWalletMetadata,
) -> Result<TspWalletMetadata> {
    let file = metadata.local_file()?;
    {
        let state = state.lock().unwrap();
        let opened = state
            .current_wallet
            .iter()
            .chain(state.other_wallets.iter().filter_map(|w| match w {
                TspWalletEntry::Opened(wallet) => Some(wallet),
                _ => None,
            }));
        for wallet in opened {
            ensure!(
                wallet.metadata != metadata
                    && !wallet
                        .opened_file
                        .as_ref()
                        .is_some_and(|f| same_file(f, &file)),
                "Wallet is already open"
            );
        }
    }
    let wallet = metadata.open_wallet().await?;
    wallet.check_file()?;
    let mut state = state.lock().unwrap();
    let mut next = state.snapshot();
    if let Some(entry) = next.wallets.iter_mut().find(|w| **w == metadata) {
        *entry = metadata.clone();
    } else {
        next.wallets.push(metadata.clone());
    }
    persistence::save_tsp_state(path, &next)?;
    let entry = TspWalletEntry::Opened(wallet);
    if let Some(previous) = state
        .other_wallets
        .iter_mut()
        .find(|w| w.metadata() == &metadata)
    {
        *previous = entry;
    } else {
        state.other_wallets.push(entry);
    }
    Ok(metadata)
}

pub(super) async fn delete(
    state: &Mutex<TspState>,
    path: &Path,
    metadata: &TspWalletMetadata,
) -> Result<()> {
    // Resolve the trusted, already-opened wallet. Never unlink a request-supplied URL.
    let (wallet, was_default, previous_vid) = {
        let mut state = state.lock().unwrap();
        let mut next = state.snapshot();
        let index = next
            .wallets
            .iter()
            .position(|w| w == metadata)
            .ok_or_else(|| anyhow!("Wallet is not registered"))?;
        let was_default = next.default_wallet == Some(index);
        let other = index.saturating_sub(usize::from(next.default_wallet.is_some()));
        let wallet = if was_default {
            next.default_wallet = None;
            next.default_vid = None;
            state.current_wallet.as_ref()
        } else {
            match state.other_wallets.get(other) {
                Some(TspWalletEntry::Opened(w)) => Some(w),
                _ => None,
            }
        }
        .ok_or_else(|| anyhow!("Wallet is not open"))?;
        wallet.check_file()?;
        next.wallets.remove(index);
        // Persist first. A failed metadata write must never destroy the wallet.
        persistence::save_tsp_state(path, &next)?;
        let previous_vid = state.current_local_vid.clone();
        let wallet = if was_default {
            state.retire_identity();
            state.current_wallet.take().unwrap()
        } else if let TspWalletEntry::Opened(w) = state.other_wallets.remove(other) {
            w
        } else {
            anyhow::bail!("Wallet is no longer open");
        };
        (wallet, was_default, previous_vid)
    };

    let metadata = wallet.metadata.clone();
    let original = wallet.opened_file.clone();
    let result: Result<()> = async {
        wallet.persist().await?;
        wallet.vault.close().await?;
        let now = metadata.local_file()?;
        ensure!(
            wallet
                .opened_file
                .as_ref()
                .is_some_and(|f| same_file(f, &now)),
            "Wallet file changed during close"
        );
        fs::remove_file(
            metadata
                .url
                .get_path()
                .ok_or_else(|| anyhow!("Missing wallet path"))?,
        )?;
        Ok(())
    }
    .await;
    if let Err(error) = result {
        // An open database or filesystem permissions can prevent deletion.
        // Restore the entry even when the wallet cannot be reopened.
        let unchanged = metadata.local_file().is_ok_and(|current| {
            original
                .as_ref()
                .is_some_and(|old| same_file(old, &current))
        });
        let reopened = if unchanged {
            metadata.open_wallet().await.ok()
        } else {
            None
        };
        let mut state = state.lock().unwrap();
        match reopened {
            Some(w) if was_default => {
                if let Some(vid) = previous_vid {
                    state.get_or_spawn_receive_loop(Handle::current(), &w.db, &vid);
                    state.current_local_vid = Some(vid);
                }
                state.current_wallet = Some(w);
            }
            Some(w) => state.other_wallets.push(TspWalletEntry::Opened(w)),
            None => state.other_wallets.push(TspWalletEntry::NotFound(metadata)),
        }
        persistence::save_tsp_state(path, &state.snapshot())?;
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_rejects_missing_relative_linked_or_non_wallet_paths() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("a.sqlite");
        let make =
            |path: &Path| TspWalletMetadata::for_import("a", path.to_str().unwrap(), "pass".into());
        assert!(make(&file).is_err());
        assert!(make(Path::new("a.sqlite")).is_err());
        fs::write(&file, b"test").unwrap();
        assert!(make(&file).is_ok());
        let other = temp.path().join("other.txt");
        fs::write(&other, b"test").unwrap();
        assert!(make(&other).is_err());
        assert!(make(&temp.path().join("sub/../a.sqlite")).is_err());
        assert!(TspWalletMetadata::for_import(" ", file.to_str().unwrap(), "pass".into()).is_err());
        assert!(TspWalletMetadata::for_import("a", file.to_str().unwrap(), String::new()).is_err());
        #[cfg(unix)]
        {
            let link = temp.path().join("symbolic.sqlite");
            std::os::unix::fs::symlink(&file, &link).unwrap();
            assert!(make(&link).is_err());
            fs::hard_link(&file, temp.path().join("other.sqlite")).unwrap();
            assert!(make(&file).is_err());
        }
    }

    #[test]
    fn removing_one_association_preserves_others_and_rolls_back_on_save_failure() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("state.json");
        let alice = matrix_sdk::ruma::owned_user_id!("@alice:example.org");
        let bob = matrix_sdk::ruma::owned_user_id!("@bob:example.org");
        let mut state = TspState::new();
        state.associations.insert(alice.clone(), "did:alice".into());
        state.associations.insert(bob.clone(), "did:bob".into());
        assert!(
            state
                .remove_association(&alice, &temp.path().join("missing/state"))
                .is_err()
        );
        assert!(state.associations.contains_key(&alice));
        state.remove_association(&alice, &path).unwrap();
        let saved: SavedTspState = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved.associations, state.associations);
        assert!(!saved.associations.contains_key(&alice));
        assert_eq!(saved.associations[&bob], "did:bob");
        state.remove_association(&bob, &path).unwrap();
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn actual_sqlite_import_and_default_wallet_deletion() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("state.json");
        let file = temp
            .path()
            .canonicalize()
            .unwrap()
            .join("test wallet.sqlite");
        let url = TspWalletSqliteUrl(format!("sqlite:///{}", file.display()));
        let vault = AskarSecureStorage::new(&url.to_url_encoded(), b"test")
            .await
            .unwrap();
        vault.close().await.unwrap();
        let state = Mutex::new(TspState::new());
        let mut metadata =
            TspWalletMetadata::for_import("test", file.to_str().unwrap(), "wrong".into()).unwrap();
        assert!(import(&state, &path, metadata.clone()).await.is_err());
        assert!(!path.exists());
        metadata.password = "test".into();
        import(&state, &path, metadata.clone()).await.unwrap();
        assert!(import(&state, &path, metadata.clone()).await.is_err());
        let saved: SavedTspState = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved.wallets, [metadata.clone()]);
        assert!(saved.default_wallet.is_none());
        {
            let mut state = state.lock().unwrap();
            let TspWalletEntry::Opened(wallet) = state.other_wallets.remove(0) else {
                panic!()
            };
            state.current_wallet = Some(wallet);
            state.current_local_vid = Some("did:example".into());
            state.associations.insert(
                matrix_sdk::ruma::owned_user_id!("@a:example.org"),
                "did:a".into(),
            );
        }
        assert!(
            delete(&state, &temp.path().join("absent/state.json"), &metadata)
                .await
                .is_err()
        );
        assert!(file.exists());
        let moved = temp.path().join("original.sqlite");
        fs::rename(&file, &moved).unwrap();
        fs::write(&file, b"replacement").unwrap();
        assert!(delete(&state, &path, &metadata).await.is_err());
        assert_eq!(fs::read(&file).unwrap(), b"replacement");
        fs::remove_file(&file).unwrap();
        fs::rename(&moved, &file).unwrap();
        delete(&state, &path, &metadata).await.unwrap();
        let saved: SavedTspState = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert!(
            saved.wallets.is_empty()
                && saved.default_wallet.is_none()
                && saved.default_vid.is_none()
        );
        assert_eq!(saved.associations.len(), 1);
        assert!(!file.exists());
        assert!(state.lock().unwrap().current_wallet.is_none());
        assert!(state.lock().unwrap().current_local_vid.is_none());
    }
}
