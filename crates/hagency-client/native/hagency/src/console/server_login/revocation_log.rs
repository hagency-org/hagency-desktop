//! Best-effort, bounded history in the private owner directory. No free-form
//! fields, identifiers, URLs or credentials. Never consulted for authorization.
use super::{Path, Serialize, Deserialize, read_private_json, wall_now_ms};

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Reason {
    OwnerShutdown,
    SavedAccountLogout,
    DeviceProofRejected,
    AdoptionFailed,
    SessionEnded,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Event {
    unix_ms: u64,
    reason: Reason,
}

pub(super) fn record(journal: &Path, reason: Reason) {
    let path = journal.with_file_name("server-login-revocation-history.json");
    let unix_ms = wall_now_ms();
    tracing::info!(?reason, unix_ms, "Native session resumption revoked");
    let mut history: Vec<Event> = read_private_json(&path, 8192)
        .ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .unwrap_or_default();
    history.push(Event { unix_ms, reason });
    let start = history.len().saturating_sub(64);
    if let Ok(data) = serde_json::to_vec(&history[start..])
        && hagency_store::private::replace(&path, &data).is_err()
    {
        tracing::warn!(?reason, "Could not persist native revocation history");
    }
}
