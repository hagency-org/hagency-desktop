//! Functions for loading and saving the TSP wallet state to persistent storage.

use std::collections::BTreeMap;

use std::{fs, io::Write, path::Path};
use matrix_sdk::ruma::OwnedUserId;
use serde::{Deserialize, Serialize};
use crate::{app_data_dir, tsp::TspWalletMetadata};

const TSP_STATE_FILE_NAME: &str = "tsp_state.json";

const WALLETS_DIR_NAME: &str = "tsp_wallets";

/// Returns the path to the persistent app data directory for TSP wallets.
/// When Rinx creates a new TSP wallet, it will be saved in this directory.
pub fn tsp_wallets_dir() -> std::path::PathBuf {
    app_data_dir().join(WALLETS_DIR_NAME)
}


/// The TSP state that is saved to persistent storage.
///
/// It contains metadata about all wallets that have been created or imported.
#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub struct SavedTspState {
    /// All wallets that have been created or imported into Rinx.
    ///
    /// This is a list of metadata, not the actual wallet objects.
    pub wallets: Vec<TspWalletMetadata>,
    /// The index of the default wallet in `wallets`, if any.
    pub default_wallet: Option<usize>,
    /// The default VID selected by the current user as the
    /// public-facing identity for sending and receiving TSP messages.
    /// This must be stored/present in the default wallet.
    pub default_vid: Option<String>,
    /// Known associations between other Matrix user IDs and their TSP DIDs.
    pub associations: BTreeMap<OwnedUserId, String>,
}
impl SavedTspState {
    /// Returns true if this TSP state has any content.
    pub fn has_content(&self) -> bool {
        !self.wallets.is_empty()
            || self.default_wallet.is_some()
            || self.default_vid.is_some()
            || !self.associations.is_empty()
    }

    pub fn num_wallets(&self) -> usize {
        self.default_wallet.is_some() as usize
            + self.wallets.len()
    }
}


/// Loads the TSP state from persistent storage.
pub async fn load_tsp_state() -> anyhow::Result<SavedTspState> {
    let content = match tokio::fs::read_to_string(
        app_data_dir().join(TSP_STATE_FILE_NAME)
    ).await {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(SavedTspState::default()),
        Err(e) => return Err(e.into())
    };
    serde_json::from_str(&content)
        .map_err(anyhow::Error::msg)
}

pub(crate) fn tsp_state_path() -> std::path::PathBuf {
    app_data_dir().join(TSP_STATE_FILE_NAME)
}

/// Metadata includes wallet passwords. Stage a private file beside the target
/// so failed writes leave the last complete snapshot available.
pub(crate) fn save_tsp_state(path: &Path, state: &SavedTspState) -> anyhow::Result<()> {
    if !state.has_content() {
        return match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        };
    }
    let temp = path.with_extension(uuid::Uuid::new_v4().to_string());
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temp)?;
    let result = (|| -> anyhow::Result<()> {
        file.write_all(&serde_json::to_vec(state)?)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

pub async fn save_tsp_state_async(state: SavedTspState) -> anyhow::Result<()> {
    tokio::task::spawn_blocking(move || save_tsp_state(&tsp_state_path(), &state)).await?
}
