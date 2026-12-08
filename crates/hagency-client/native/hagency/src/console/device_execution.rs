//! Host-only device transport. This module performs no model/tool execution and
//! never ACKs automatically: callers must durably persist events before ACK.
use super::{AuthorizedDevice, Console};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAX_WIRE_BYTES: usize = 131_072;
const MAX_TEXT_BYTES: usize = 65_536;
// Up to 100 events with 64KiB text each, worst-case six-byte JSON escaping.
const MAX_RESPONSE_BYTES: usize = 40 * 1024 * 1024;
/// The lease length every server accepts, and the longest one a default
/// authorization window can hold.
const DEFAULT_LEASE_TTL_MS: i64 = 30_000;
/// The longest lease this host asks for.
pub(super) const MAX_LEASE_TTL_MS: i64 = 120_000;

/// The longest lease worth asking for with `device`'s proof. The server cuts a
/// lease to the device's authorization window, and only a server that granted
/// a window longer than the default one accepts a lease longer than a minute.
fn lease_limit_ms(device: &AuthorizedDevice) -> i64 {
    let window = device
        .valid_until()
        .saturating_duration_since(std::time::Instant::now());
    if window > Duration::from_millis(DEFAULT_LEASE_TTL_MS as u64 + 1_000) {
        MAX_LEASE_TTL_MS
    } else {
        DEFAULT_LEASE_TTL_MS
    }
}

/// Immutable host-only profile/device pin. No bearer or browser token is stored.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct DeviceIdentity {
    pub(super) origin: String,
    pub(super) issuer: String,
    pub(super) subject: String,
    pub(super) owner: String,
    pub(super) user: String,
    pub(super) id: String,
    pub(super) generation: u64,
}
impl From<&AuthorizedDevice> for DeviceIdentity {
    fn from(device: &AuthorizedDevice) -> Self {
        Self {
            origin: device.origin().into(),
            issuer: device.issuer().into(),
            subject: device.subject().into(),
            owner: device.owner_mxid().into(),
            user: device.user_id().into(),
            id: device.device_id().into(),
            generation: device.generation(),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceError {
    pub status: u16,
    pub code: String,
}
impl std::fmt::Display for DeviceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.code)
    }
}
impl std::error::Error for DeviceError {}
impl DeviceError {
    /// What the failure says about its step, read as every failure of this
    /// host is: by `said()`.
    pub(super) fn said(&self) -> super::native::Said {
        super::native::NativeError {
            status: self.status,
            code: self.code.clone(),
        }
        .said()
    }
}
fn error(status: u16, code: &str) -> DeviceError {
    DeviceError {
        status,
        code: code.into(),
    }
}
/// The failure of an execution step that could not get the device's proof:
/// not made while the server gives no answer, decided and named while this
/// computer's clock is ahead of the server's, and refused otherwise.
fn without_device(failure: super::Error) -> DeviceError {
    let (status, code) = super::without_proof(
        &failure,
        (503, "server_unavailable"),
        (401, "device_authorization_required"),
    );
    error(status, code)
}
/// The failure of an execution step that reached no server: there was no
/// proof of the device to send it with (`without_device`), no client to send
/// it, or no connection to the server. Nothing of it was sent, so it is read
/// as not asked (`Said::NotAsked`): a turn's start that fails so is asked
/// again and marks nothing (see `owned_runtime::ask_start`).
fn not_sent(failure: DeviceError) -> DeviceError {
    if failure.status == 503 && failure.code == "server_unavailable" {
        error(503, "execution_not_sent")
    } else {
        failure
    }
}
fn id(value: &str) -> Result<(), DeviceError> {
    if value.is_empty()
        || value.len() > 128
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        Err(error(400, "invalid_execution_arguments"))
    } else {
        Ok(())
    }
}
/// Room version 3+ event IDs are opaque `$` identifiers without a server part.
fn event_id(value: &str) -> Result<(), DeviceError> {
    if value.starts_with('$')
        && (2..=512).contains(&value.len())
        && !value.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        Ok(())
    } else {
        Err(error(400, "invalid_execution_arguments"))
    }
}
fn matrix(value: &str, prefix: char) -> Result<(), DeviceError> {
    if value.starts_with(prefix)
        && value.len() <= 255
        && value[1..]
            .split_once(':')
            .is_some_and(|(a, b)| !a.is_empty() && !b.is_empty())
        && !value.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        Ok(())
    } else {
        Err(error(502, "invalid_execution_response"))
    }
}
fn now_ms() -> Result<i64, DeviceError> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(i64::MAX as u128) as i64)
        .map_err(|_| error(503, "invalid_local_clock"))
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LeaseRef {
    pub agent_id: String,
    pub epoch: i64,
}
impl LeaseRef {
    fn validate(&self) -> Result<(), DeviceError> {
        id(&self.agent_id)?;
        if self.epoch < 1 {
            Err(error(400, "invalid_lease_epoch"))
        } else {
            Ok(())
        }
    }
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Lease {
    pub agent_id: String,
    pub owner_user_id: String,
    pub device_id: String,
    pub device_generation: i64,
    pub epoch: i64,
    pub expires_at_ms: i64,
    /// Where the lease ends on this computer's monotonic clock: counted from
    /// the moment its request went out, with the server's time from the
    /// answer, and cut by the wall clock. It is set when the answer is read;
    /// a lease that has none is read with the wall clock alone.
    #[serde(skip)]
    pub held_until: Option<std::time::Instant>,
    /// Where the lease ends on the wall clock, in this computer's terms:
    /// `expires_at_ms`, the server's end on the server's clock, or, on a
    /// clock that is behind the server's, where `held_until` lies on the wall
    /// clock as it stood when the request went out, when that is earlier
    /// (see `hagency_core::wall_end`). After a sleep, the wall clock is read
    /// against it. A lease that has none is read against `expires_at_ms`.
    #[serde(skip)]
    pub wall_until_ms: Option<i64>,
}
impl Lease {
    pub fn reference(&self) -> LeaseRef {
        LeaseRef {
            agent_id: self.agent_id.clone(),
            epoch: self.epoch,
        }
    }
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Dispatch {
    pub id: String,
    pub binding_id: String,
    pub agent_id: String,
    pub event_id: String,
    pub room_id: String,
    pub requester_mxid: String,
    pub thread_root: String,
    pub body: String,
    pub state: String,
    pub binding_generation: i64,
    pub dispatch_epoch: Option<i64>,
    pub dispatch_device_id: Option<String>,
    pub execution_id: Option<String>,
    pub outcome: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionStart {
    pub dispatch: Dispatch,
    pub newly_started: bool,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplyReceipt {
    pub id: String,
    pub owner_event_id: String,
    pub agent_id: String,
    pub binding_id: String,
    pub owner_user_id: String,
    pub room_id: String,
    pub puppet_mxid: String,
    pub binding_generation: i64,
    pub dispatch_epoch: i64,
    pub delivery_epoch: i64,
    pub requester_mxid: String,
    pub thread_root: String,
    pub body: String,
    pub payload_digest: String,
    pub matrix_txn_id: String,
    pub state: String,
    pub matrix_event_id: Option<String>,
}
/// Token for the Agent's dedicated Matrix device, issued only to the lease holder
/// so it can decrypt and encrypt locally in an encrypted owner-direct Room.
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct E2eeDeviceGrant {
    pub user_id: String,
    pub device_id: String,
    pub access_token: String,
    pub homeserver: String,
}
impl std::fmt::Debug for E2eeDeviceGrant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("E2eeDeviceGrant")
            .field("user_id", &self.user_id)
            .field("device_id", &self.device_id)
            .finish_non_exhaustive()
    }
}
/// Taking over another live device lease requires a deliberate owner action.
#[derive(Clone, Copy)]
pub enum Takeover {
    Never,
    OwnerRequested,
}
#[derive(Clone, Copy)]
pub enum Outcome {
    Rejected,
    Failed,
    Unknown,
}
impl Outcome {
    fn wire(self) -> &'static str {
        match self {
            Self::Rejected => "rejected",
            Self::Failed => "failed",
            Self::Unknown => "unknown",
        }
    }
}
/// Text already durably persisted for an original execution. These local
/// expectations never become client-supplied membership facts on the wire.
pub struct KnownReply {
    pub dispatch_id: String,
    pub execution_id: String,
    pub body: String,
    pub binding_id: String,
    pub room_id: String,
    pub requester_mxid: String,
    pub thread_root: String,
    pub binding_generation: i64,
    pub original_epoch: i64,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HistorySnapshot {
    pub count: u64,
    pub digest: String,
}
impl HistorySnapshot {
    fn validate(&self) -> Result<(), DeviceError> {
        if self.digest.len() != 64
            || !self
                .digest
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        {
            return Err(error(502, "invalid_execution_history"));
        }
        Ok(())
    }
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExecutionHistory {
    pub agent_id: String,
    pub snapshot: HistorySnapshot,
    pub executions: Vec<hagency_agent_local::inbox::HistoryExecution>,
    pub next_cursor: Option<String>,
}
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProcessingReceipt {
    pub id: String,
    pub dispatch_id: String,
    pub execution_id: String,
    pub state: String,
    pub matrix_event_id: Option<String>,
}
impl ProcessingReceipt {
    fn validate(&self, dispatch_id: &str, execution_id: &str) -> Result<(), DeviceError> {
        id(&self.id).map_err(|_| error(502, "invalid_execution_response"))?;
        if self.dispatch_id != dispatch_id
            || self.execution_id != execution_id
            || !["pending", "sending", "sent", "unknown", "cancelled"]
                .contains(&self.state.as_str())
            || (self.state == "sent") != self.matrix_event_id.is_some()
            || self.matrix_event_id.as_ref().is_some_and(|event| {
                !event.starts_with('$') || event.len() > 1024 || event.chars().any(char::is_control)
            })
        {
            return Err(error(502, "execution_scope_mismatch"));
        }
        Ok(())
    }
}

/// A server proof for sending one message on an already configured route.
/// This proof grants no authority to start or continue provider work.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentMessageAuthorization {
    pub agent_id: String,
    pub binding_id: String,
    pub binding_generation: i64,
    pub room_id: String,
    pub puppet_mxid: String,
    pub encrypted: bool,
    pub lease_epoch: i64,
    pub device_generation: i64,
    pub valid_until_ms: i64,
    /// Where it ends on this computer's monotonic clock: counted from its
    /// request with the server's date, and cut by the wall clock (see
    /// `message_end`). None until an answer was read.
    #[serde(skip)]
    pub held_until: Option<std::time::Instant>,
    /// Where it ends on the wall clock, in this computer's terms, as a lease
    /// does (`Lease::wall_until_ms`). None until an answer was read; then
    /// `wall_end_ms` reads `valid_until_ms`.
    #[serde(skip)]
    pub wall_until_ms: Option<i64>,
}
/// The longest a message authorization may last by the server's date.
const MAX_MESSAGE_AUTHORIZATION_MS: i64 = 60_000;
/// The longest the server issues a message authorization for.
const ISSUED_MESSAGE_AUTHORIZATION_MS: i64 = 30_000;
/// Where a message authorization that ends at `valid_until_ms` ends here. It
/// is read as an execution lease is: counted from its request with the
/// server's date; without it, held to `proof_end` (see `lease_end`) and to
/// the longest the server issues one for, counted from the request, as an
/// undated lease is held to what was asked (`undated_lease_end`); and ended
/// early by the wall clock, which lengthens and refuses none. The server cuts
/// it to the session too. One that the server's own date reads as longer
/// than any it issues is an answer this host cannot hold, and is refused.
/// Without the date, a reading that long is this computer's clock behind the
/// server's, and the authorization is held to those ends all the same: it is
/// refused for nothing, as an undated lease is not.
fn message_end(
    valid_until_ms: i64,
    clock: AnswerClock,
    now: std::time::Instant,
    local_ms: i64,
    proof_end: std::time::Instant,
) -> Result<std::time::Instant, DeviceError> {
    let (granted, end) = lease_end(valid_until_ms, clock, now, local_ms, proof_end);
    if granted <= 0 {
        Err(error(502, "execution_scope_mismatch"))
    } else if clock.server_second_ms.is_none() {
        if granted > MAX_MESSAGE_AUTHORIZATION_MS + 1_000 {
            tracing::debug!(
                authorization_ends_in_ms = granted,
                "An undated reply authorization reads longer than any the server issues, as on a computer whose clock is behind; it is held to its request and the session's proof"
            );
        }
        Ok(undated_lease_end(end, clock, ISSUED_MESSAGE_AUTHORIZATION_MS))
    } else if granted > MAX_MESSAGE_AUTHORIZATION_MS + 1_000 {
        Err(error(502, "execution_scope_mismatch"))
    } else {
        Ok(end)
    }
}
impl AgentMessageAuthorization {
    /// Where it ends on the wall clock: in this computer's terms once read
    /// from an answer, never later than the end the server stated.
    pub(in crate::console) fn wall_end_ms(&self) -> i64 {
        self.wall_until_ms.map_or(self.valid_until_ms, |held| held.min(self.valid_until_ms))
    }
    /// Whether the authorization is for this route and still holds: its end
    /// as counted from its request has not come, and the wall clock, which
    /// may only end it early, has not passed its end in this computer's terms
    /// either (`wall_end_ms`).
    pub(super) fn validate(&self, lease: &LeaseRef, binding: &str, generation: i64,
        room: &str, puppet: &str, device_generation: u64, now: i64) -> Result<(), DeviceError> {
        if self.agent_id != lease.agent_id || self.binding_id != binding
            || self.binding_generation != generation || self.room_id != room
            || self.puppet_mxid != puppet || self.lease_epoch != lease.epoch
            || u64::try_from(self.device_generation).ok() != Some(device_generation)
            || self.held_until.is_none_or(|end| end <= std::time::Instant::now())
            || self.wall_end_ms() <= now
        {
            return Err(error(502, "execution_scope_mismatch"));
        }
        matrix(&self.room_id, '!')?;
        matrix(&self.puppet_mxid, '@')?;
        Ok(())
    }
}
pub enum DeviceOperation {
    History {
        agent_id: String,
        cursor: Option<String>,
        snapshot: Option<HistorySnapshot>,
    },
    Acquire {
        agent_id: String,
        ttl_ms: i64,
        takeover: Takeover,
        history_snapshot: HistorySnapshot,
    },
    Renew {
        lease: LeaseRef,
        ttl_ms: i64,
    },
    Release {
        lease: LeaseRef,
    },
    Poll {
        lease: LeaseRef,
        binding_id: String,
        limit: usize,
    },
    Ack {
        lease: LeaseRef,
        dispatch_id: String,
    },
    Start {
        lease: LeaseRef,
        dispatch_id: String,
        execution_id: String,
    },
    Processing {
        lease: LeaseRef,
        dispatch_id: String,
        execution_id: String,
    },
    AuthorizeTool {
        lease: LeaseRef,
        dispatch_id: String,
        execution_id: String,
    },
    AuthorizeMessage {
        lease: LeaseRef,
        binding_id: String,
        binding_generation: i64,
        /// Expected values are held by the host, not chosen by the model.
        room_id: String,
        puppet_mxid: String,
    },
    Finish {
        lease: LeaseRef,
        dispatch_id: String,
        execution_id: String,
        outcome: Outcome,
    },
    ReconcileKnownReply {
        lease: LeaseRef,
        known: KnownReply,
    },
    Reply {
        lease: LeaseRef,
        dispatch_id: String,
        execution_id: String,
        body: String,
    },
    E2eeCandidates { lease: LeaseRef, binding_id: String },
    E2eeConfirm { lease: LeaseRef, binding_id: String, event_id: String, mentions: Vec<String>, thread_root: Option<String> },
    E2eeDevice {
        lease: LeaseRef,
    },
    /// Records an encrypted reply this device already sent with the Agent device.
    EncryptedReply {
        lease: LeaseRef,
        dispatch_id: String,
        execution_id: String,
        matrix_event_id: String,
    },
}
pub enum DeviceResponse {
    History(ExecutionHistory),
    Lease(Lease),
    Released,
    Events(Vec<Dispatch>),
    Acknowledged,
    Started(ExecutionStart),
    Processing(ProcessingReceipt),
    ToolAuthorized(Dispatch),
    MessageAuthorized(AgentMessageAuthorization),
    Finished,
    ReplyQueued(ReplyReceipt),
    E2eeDevice(E2eeDeviceGrant),
    E2eeCandidates(serde_json::Value),
    E2eeConfirmed,
}
impl DeviceOperation {
    /// The same operation, asking for a lease no longer than `limit_ms`.
    fn lease_within(self, limit_ms: i64) -> Self {
        match self {
            Self::Acquire {
                agent_id,
                ttl_ms,
                takeover,
                history_snapshot,
            } => Self::Acquire {
                agent_id,
                ttl_ms: ttl_ms.min(limit_ms),
                takeover,
                history_snapshot,
            },
            Self::Renew { lease, ttl_ms } => Self::Renew {
                lease,
                ttl_ms: ttl_ms.min(limit_ms),
            },
            other => other,
        }
    }
    fn lease(&self) -> Option<&LeaseRef> {
        match self {
            Self::Acquire { .. } | Self::History { .. } => None,
            Self::Renew { lease, .. }
            | Self::Release { lease }
            | Self::Poll { lease, .. }
            | Self::Ack { lease, .. }
            | Self::Start { lease, .. }
            | Self::Processing { lease, .. }
            | Self::AuthorizeTool { lease, .. }
            | Self::AuthorizeMessage { lease, .. }
            | Self::Finish { lease, .. }
            | Self::Reply { lease, .. }
            | Self::E2eeCandidates { lease, .. }
            | Self::E2eeConfirm { lease, .. }
            | Self::E2eeDevice { lease }
            | Self::EncryptedReply { lease, .. }
            | Self::ReconcileKnownReply { lease, .. } => Some(lease),
        }
    }
    fn request(&self) -> Result<(&'static str, Vec<u8>), DeviceError> {
        if let Some(lease) = self.lease() {
            lease.validate()?;
        }
        let (path, body) = match self {
            Self::E2eeCandidates {lease,binding_id} => { id(binding_id)?; ("e2ee-candidates",json!({"lease":lease,"bindingId":binding_id})) },
            Self::E2eeConfirm {lease,binding_id,event_id,mentions,thread_root} => {
                id(binding_id)?;
                // Room version 3+ event IDs are opaque hashes, not Matrix user
                // or room IDs with a server suffix. Rejecting them here leaves
                // encrypted group candidates permanently unconfirmed.
                self::event_id(event_id)?;
                if let Some(root) = thread_root { self::event_id(root)?; }
                ("e2ee-confirm",json!({"lease":lease,"bindingId":binding_id,"eventId":event_id,"mentions":mentions,"threadRoot":thread_root}))
            },
            Self::History {
                agent_id,
                cursor,
                snapshot,
            } => {
                id(agent_id)?;
                if let Some(cursor) = cursor {
                    id(cursor)?;
                }
                if cursor.is_some() != snapshot.is_some() {
                    return Err(error(400, "invalid_execution_history"));
                }
                if let Some(snapshot) = snapshot {
                    snapshot.validate()?;
                }
                (
                    "history",
                    json!({"agentId":agent_id,"cursor":cursor,"snapshot":snapshot}),
                )
            }
            Self::Acquire {
                agent_id,
                ttl_ms,
                takeover,
                history_snapshot,
            } => {
                history_snapshot.validate()?;
                id(agent_id)?;
                ttl(*ttl_ms)?;
                (
                    "leases/acquire",
                    json!({"agentId":agent_id,"ttlMs":ttl_ms,"takeover":matches!(takeover,Takeover::OwnerRequested),"historySnapshot":history_snapshot}),
                )
            }
            Self::Renew { lease, ttl_ms } => {
                ttl(*ttl_ms)?;
                ("leases/renew", json!({"lease":lease,"ttlMs":ttl_ms}))
            }
            Self::Release { lease } => ("leases/release", json!({"lease":lease})),
            Self::Poll {
                lease,
                binding_id,
                limit,
            } => {
                id(binding_id)?;
                if !(1..=100).contains(limit) {
                    return Err(error(400, "invalid_poll_limit"));
                }
                (
                    "events/poll",
                    json!({"lease":lease,"bindingId":binding_id,"limit":limit}),
                )
            }
            Self::Ack { lease, dispatch_id } => {
                id(dispatch_id)?;
                (
                    "events/ack",
                    json!({"lease":lease,"dispatchId":dispatch_id}),
                )
            }
            Self::Start {
                lease,
                dispatch_id,
                execution_id,
            } => {
                id(dispatch_id)?;
                id(execution_id)?;
                (
                    "events/start",
                    json!({"lease":lease,"dispatchId":dispatch_id,"executionId":execution_id}),
                )
            }
            Self::Processing {
                lease,
                dispatch_id,
                execution_id,
            } => {
                id(dispatch_id)?;
                id(execution_id)?;
                (
                    "events/processing",
                    json!({"lease":lease,"dispatchId":dispatch_id,"executionId":execution_id}),
                )
            }
            Self::AuthorizeTool {
                lease,
                dispatch_id,
                execution_id,
            } => {
                id(dispatch_id)?;
                id(execution_id)?;
                (
                    "events/authorize-tool",
                    json!({"lease":lease,"dispatchId":dispatch_id,"executionId":execution_id}),
                )
            }
            Self::AuthorizeMessage { lease, binding_id, binding_generation, room_id, puppet_mxid } => {
                id(binding_id)?;
                if *binding_generation <= 0 { return Err(error(400, "invalid_execution_arguments")); }
                matrix(room_id, '!')?;
                matrix(puppet_mxid, '@')?;
                ("messages/authorize", json!({"lease":lease,"bindingId":binding_id,
                    "bindingGeneration":binding_generation}))
            }
            Self::Finish {
                lease,
                dispatch_id,
                execution_id,
                outcome,
            } => {
                id(dispatch_id)?;
                id(execution_id)?;
                (
                    "events/finish",
                    json!({"lease":lease,"dispatchId":dispatch_id,"executionId":execution_id,"outcome":outcome.wire()}),
                )
            }
            Self::ReconcileKnownReply { lease, known } => {
                for value in [&known.dispatch_id, &known.execution_id, &known.binding_id] {
                    id(value)?;
                }
                matrix(&known.room_id, '!')
                    .map_err(|_| error(400, "invalid_execution_arguments"))?;
                matrix(&known.requester_mxid, '@')
                    .map_err(|_| error(400, "invalid_execution_arguments"))?;
                if known.original_epoch < 1
                    || known.original_epoch > lease.epoch
                    || known.binding_generation < 1
                    || !(known.thread_root.starts_with('$') || known.thread_root == known.room_id)
                    || known.thread_root.is_empty()
                    || known.thread_root.len() > 1024
                    || known.thread_root.chars().any(char::is_control)
                {
                    return Err(error(400, "invalid_execution_arguments"));
                }
                if known.body.is_empty() || known.body.len() > MAX_TEXT_BYTES {
                    return Err(error(400, "reply_too_large"));
                }
                (
                    "replies/reconcile-known",
                    json!({"lease":lease,"reply":{"dispatchId":known.dispatch_id,"executionId":known.execution_id,"body":known.body}}),
                )
            }
            Self::Reply {
                lease,
                dispatch_id,
                execution_id,
                body,
            } => {
                id(dispatch_id)?;
                id(execution_id)?;
                if body.is_empty() || body.len() > MAX_TEXT_BYTES {
                    return Err(error(400, "reply_too_large"));
                }
                (
                    "replies",
                    json!({"lease":lease,"reply":{"dispatchId":dispatch_id,"executionId":execution_id,"body":body}}),
                )
            }
            Self::E2eeDevice { lease } => ("e2ee-device", json!({"lease":lease})),
            Self::EncryptedReply {
                lease,
                dispatch_id,
                execution_id,
                matrix_event_id,
            } => {
                id(dispatch_id)?;
                id(execution_id)?;
                event_id(matrix_event_id)?;
                (
                    "replies/encrypted",
                    json!({"lease":lease,"reply":{"dispatchId":dispatch_id,"executionId":execution_id,"matrixEventId":matrix_event_id}}),
                )
            }
        };
        let bytes =
            serde_json::to_vec(&body).map_err(|_| error(400, "invalid_execution_arguments"))?;
        if bytes.len() > MAX_WIRE_BYTES {
            return Err(error(400, "execution_wire_body_too_large"));
        }
        Ok((path, bytes))
    }
}
fn ttl(ttl: i64) -> Result<(), DeviceError> {
    if (1000..=MAX_LEASE_TTL_MS).contains(&ttl) {
        Ok(())
    } else {
        Err(error(400, "invalid_lease_ttl"))
    }
}
fn decode<T: serde::de::DeserializeOwned>(value: &Value, key: &str) -> Result<T, DeviceError> {
    serde_json::from_value(value[key].clone()).map_err(|_| error(502, "invalid_execution_response"))
}
fn check_dispatch(
    dispatch: &Dispatch,
    reference: &LeaseRef,
    device: &AuthorizedDevice,
) -> Result<(), DeviceError> {
    for value in [&dispatch.id, &dispatch.binding_id, &dispatch.agent_id] {
        id(value).map_err(|_| error(502, "invalid_execution_response"))?;
    }
    matrix(&dispatch.room_id, '!')?;
    matrix(&dispatch.requester_mxid, '@')?;
    if dispatch.agent_id != reference.agent_id
        || dispatch.binding_generation < 1
        || dispatch.dispatch_epoch != Some(reference.epoch)
        || dispatch.dispatch_device_id.as_deref() != Some(device.device_id())
        || dispatch.body.len() > MAX_TEXT_BYTES
        || dispatch.event_id.is_empty()
        || dispatch.event_id.len() > 1024
        || dispatch.event_id.chars().any(char::is_control)
        || !(dispatch.thread_root.starts_with('$') || dispatch.thread_root == dispatch.room_id)
        || dispatch.thread_root.is_empty()
        || dispatch.thread_root.len() > 1024
        || dispatch.thread_root.chars().any(char::is_control)
    {
        return Err(error(502, "execution_scope_mismatch"));
    }
    Ok(())
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SubmitDigest<'a> {
    dispatch_id: &'a str,
    execution_id: &'a str,
    body: &'a str,
}
fn payload_digest(
    dispatch_id: &str,
    execution_id: &str,
    body: &str,
) -> Result<String, DeviceError> {
    let encoded = serde_json::to_vec(&SubmitDigest {
        dispatch_id,
        execution_id,
        body,
    })
    .map_err(|_| error(400, "invalid_execution_arguments"))?;
    Ok(format!("{:x}", Sha256::digest(encoded)))
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EncryptedDigest<'a> {
    dispatch_id: &'a str,
    execution_id: &'a str,
    matrix_event_id: &'a str,
}
/// This device already sent the encrypted reply: the server keeps no body and
/// records exactly that Matrix event as sent under the current lease.
fn check_encrypted_reply(
    reply: &ReplyReceipt,
    lease: &LeaseRef,
    device: &AuthorizedDevice,
    dispatch_id: &str,
    execution_id: &str,
    matrix_event_id: &str,
) -> Result<(), DeviceError> {
    let digest = serde_json::to_vec(&EncryptedDigest {
        dispatch_id,
        execution_id,
        matrix_event_id,
    })
    .map_err(|_| error(400, "invalid_execution_arguments"))?;
    if reply.owner_event_id != dispatch_id
        || reply.agent_id != lease.agent_id
        || reply.owner_user_id != device.user_id()
        || reply.binding_generation < 1
        || reply.dispatch_epoch != lease.epoch
        || reply.delivery_epoch != lease.epoch
        || !reply.body.is_empty()
        || reply.payload_digest != format!("{:x}", Sha256::digest(digest))
        || reply.matrix_txn_id != format!("hagency_{:x}", Sha256::digest(dispatch_id.as_bytes()))
        || reply.state != "sent"
        || reply.matrix_event_id.as_deref() != Some(matrix_event_id)
        || !(reply.thread_root.starts_with('$') || reply.thread_root == reply.room_id)
    {
        return Err(error(502, "execution_scope_mismatch"));
    }
    matrix(&reply.room_id, '!')?;
    matrix(&reply.puppet_mxid, '@')?;
    matrix(&reply.requester_mxid, '@')?;
    id(&reply.id).map_err(|_| error(502, "invalid_execution_response"))?;
    id(&reply.binding_id).map_err(|_| error(502, "invalid_execution_response"))
}
fn check_reply(
    reply: &ReplyReceipt,
    lease: &LeaseRef,
    device: &AuthorizedDevice,
    dispatch_id: &str,
    execution_id: &str,
    body: &str,
) -> Result<(), DeviceError> {
    if reply.owner_event_id != dispatch_id
        || reply.agent_id != lease.agent_id
        || reply.owner_user_id != device.user_id()
        || reply.binding_generation < 1
        || reply.delivery_epoch < 1
        || reply.body != body
        || reply.payload_digest != payload_digest(dispatch_id, execution_id, body)?
        || reply.matrix_txn_id != format!("hagency_{:x}", Sha256::digest(dispatch_id.as_bytes()))
        || !["pending", "unknown", "sending", "sent", "cancelled"].contains(&reply.state.as_str())
        || !(reply.thread_root.starts_with('$') || reply.thread_root == reply.room_id)
        || reply.thread_root.is_empty()
        || reply.thread_root.len() > 1024
        || reply.thread_root.chars().any(char::is_control)
    {
        return Err(error(502, "execution_scope_mismatch"));
    }
    matrix(&reply.room_id, '!')?;
    matrix(&reply.puppet_mxid, '@')?;
    matrix(&reply.requester_mxid, '@')?;
    id(&reply.id).map_err(|_| error(502, "invalid_execution_response"))?;
    id(&reply.binding_id).map_err(|_| error(502, "invalid_execution_response"))?;
    if reply
        .matrix_event_id
        .as_ref()
        .is_some_and(|id| id.is_empty() || id.len() > 1024 || id.chars().any(char::is_control))
    {
        return Err(error(502, "execution_scope_mismatch"));
    }
    // Durable acceptance and historical sent receipts do not permit model replay.
    Ok(())
}
/// When a request went out, on the monotonic and the wall clock, and the
/// server's time in its answer.
#[derive(Clone, Copy)]
struct AnswerClock {
    started: std::time::Instant,
    wall_started_ms: u64,
    server_second_ms: Option<u64>,
}
impl AnswerClock {
    #[cfg(test)]
    fn undated() -> Self {
        Self::at(std::time::Instant::now(), None)
    }
    /// A request that went out at `started`, with the wall clock as it reads
    /// now, and an answer with `server_second_ms`.
    #[cfg(test)]
    fn at(started: std::time::Instant, server_second_ms: Option<u64>) -> Self {
        let wall_started_ms = now_ms().unwrap() as u64;
        Self { started, wall_started_ms, server_second_ms }
    }
    /// Where `end`, the end on the monotonic clock that this answer's count
    /// gave, lies on the wall clock in this computer's terms, against
    /// `stated_ms`, the end the server stated on its clock: the earlier one
    /// (see `hagency_core::wall_end`).
    fn wall_end(&self, stated_ms: i64, end: std::time::Instant) -> i64 {
        let held = hagency_core::wall_end::held_wall_end_ms(
            u64::try_from(stated_ms).unwrap_or(0),
            self.wall_started_ms,
            end.saturating_duration_since(self.started),
        );
        i64::try_from(held).unwrap_or(i64::MAX)
    }
}
/// The device whose proof an answer is held to: `device`, read before the
/// request went out, or `current`, read after its answer, when a renewal
/// meanwhile moved the window on. The server cuts a lease to the window it
/// knows when it handles the request, which may be the later one. An answer
/// without the server's date is held to `device` all the same (see
/// `lease_end`): the later proof may come from a renewal the server handled
/// after it cut the lease.
fn held_by<'a>(
    device: &'a AuthorizedDevice,
    current: &'a AuthorizedDevice,
    clock: AnswerClock,
) -> &'a AuthorizedDevice {
    if clock.server_second_ms.is_some() && current.window_until() > device.window_until() {
        current
    } else {
        device
    }
}
/// What the end of a lease the server cut to `device`'s window is measured
/// against: with the server's date, that window as the local clock alone
/// reads it; without it, the device's own deadline, to which `lease_end` held
/// the lease.
fn lease_bound(device: &AuthorizedDevice, clock: AnswerClock) -> std::time::Instant {
    if clock.server_second_ms.is_some() {
        device.window_until()
    } else {
        device.valid_until()
    }
}
/// How long the server granted a lease that ends at `expires_at_ms`, and
/// where it ends on the monotonic clock. With the server's date the grant is
/// the server's own reading, and the lease is counted from the moment the
/// request went out, charged the whole second the date rounds away. Without
/// it the wall clock reads the grant, and the lease is counted for that long
/// from the request and held to `proof_end`, where the session's proof that
/// was in hand when the request went out ends: a clock that is behind reads
/// the grant long, and the server cuts the lease to a session that this proof
/// does not outlast. The wall clock keeps running while the computer sleeps,
/// so it is read as well, and it may only end the lease early: it lengthens
/// none and refuses none.
fn lease_end(
    expires_at_ms: i64,
    clock: AnswerClock,
    now: std::time::Instant,
    local_ms: i64,
    proof_end: std::time::Instant,
) -> (i64, std::time::Instant) {
    let by_wall = expires_at_ms.saturating_sub(local_ms);
    let wall_end = if by_wall <= 0 {
        Some(now)
    } else {
        now.checked_add(Duration::from_millis(by_wall as u64))
    };
    match clock.server_second_ms.and_then(|second| i64::try_from(second).ok()) {
        Some(second) => {
            let granted = expires_at_ms.saturating_sub(second);
            let counted = clock.started
                + Duration::from_millis(granted.clamp(1_000, MAX_LEASE_TTL_MS + 1_000) as u64 - 1_000);
            (granted, wall_end.map_or(counted, |wall| wall.min(counted)))
        }
        None => {
            let wall = wall_end.unwrap_or(now);
            let counted = clock
                .started
                .checked_add(Duration::from_millis(by_wall.max(0) as u64))
                .unwrap_or(wall);
            (by_wall, wall.min(counted).min(proof_end))
        }
    }
}
/// Where a lease that came without the server's date ends: at `end`, which
/// `lease_end` read with the wall clock and held to the proof in hand, or
/// where what was asked (`asked_ms`) runs out, counted from the request,
/// whichever comes first.
fn undated_lease_end(
    end: std::time::Instant,
    clock: AnswerClock,
    asked_ms: i64,
) -> std::time::Instant {
    clock
        .started
        .checked_add(Duration::from_millis(asked_ms.max(0) as u64))
        .map_or(end, |asked| end.min(asked))
}
fn parse_response(
    operation: &DeviceOperation,
    value: Value,
    device: &AuthorizedDevice,
    clock: AnswerClock,
) -> Result<DeviceResponse, DeviceError> {
    let invalid = || error(502, "invalid_execution_response");
    match operation {
        DeviceOperation::History {
            agent_id,
            cursor,
            snapshot,
        } => {
            let history: ExecutionHistory = decode(&value, "history")?;
            history.snapshot.validate()?;
            if history.agent_id != *agent_id
                || history.executions.len() > 128
                || snapshot.as_ref().is_some_and(|s| s != &history.snapshot)
            {
                return Err(invalid());
            }
            let mut previous = cursor.as_deref();
            for h in &history.executions {
                for v in [
                    &h.dispatch_id,
                    &h.execution_id,
                    &h.binding_id,
                    &h.dispatch_device_id,
                ] {
                    id(v).map_err(|_| invalid())?;
                }
                matrix(&h.room_id, '!')?;
                matrix(&h.requester_mxid, '@')?;
                if h.agent_id != *agent_id
                    || h.dispatch_epoch < 1
                    || h.binding_generation < 1
                    || h.immutable_digest.len() != 64
                    || !h
                        .immutable_digest
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                    || previous.is_some_and(|p| p >= h.dispatch_id.as_str())
                    || !h.event_id.starts_with('$')
                    || h.event_id.len() > 1024
                    || !(h.thread_root.starts_with('$') || h.thread_root == h.room_id)
                    || h.thread_root.is_empty()
                    || h.thread_root.len() > 1024
                    || h.thread_root.chars().any(char::is_control)
                {
                    return Err(invalid());
                }
                previous = Some(&h.dispatch_id);
            }
            if let Some(next) = &history.next_cursor
                && (history.executions.is_empty() || Some(next.as_str()) != previous)
            {
                return Err(invalid());
            }
            Ok(DeviceResponse::History(history))
        }
        DeviceOperation::Acquire {
            agent_id, ttl_ms, ..
        }
        | DeviceOperation::Renew {
            lease: LeaseRef { agent_id, .. },
            ttl_ms,
        } => {
            let lease: Lease = decode(&value, "lease")?;
            let now = std::time::Instant::now();
            let (granted, end) =
                lease_end(lease.expires_at_ms, clock, now, now_ms()?, device.valid_until());
            let dated = clock.server_second_ms.is_some();
            // Never longer than was asked. By the server's date, which is cut
            // to its second, a longer lease is an answer this host cannot hold.
            if granted <= 0 || (dated && granted > ttl_ms.saturating_add(1_000)) {
                tracing::warn!(
                    lease_ends_in_ms = granted,
                    asked_ms = *ttl_ms,
                    dated,
                    "An Agent execution lease ends outside what was asked"
                );
                return Err(invalid());
            }
            // Without the date, this computer's clock reads the lease, and one
            // that is behind reads it long. The server counted no more than
            // was asked, from when it handled the request, which is later than
            // the request went out, and no longer than the session, which the
            // proof in hand does not outlast: held to the earliest of these,
            // the lease ends here first, and it is refused for nothing.
            let end = if dated {
                end
            } else {
                if granted > ttl_ms.saturating_add(1_000) {
                    tracing::debug!(
                        lease_ends_in_ms = granted,
                        asked_ms = *ttl_ms,
                        "An undated Agent execution lease reads longer than was asked, as on a computer whose clock is behind; it is held to what was asked"
                    );
                }
                undated_lease_end(end, clock, *ttl_ms)
            };
            if &lease.agent_id != agent_id
                || lease.owner_user_id != device.user_id()
                || lease.device_id != device.device_id()
                || lease.device_generation
                    != i64::try_from(device.generation()).map_err(|_| invalid())?
                || lease.epoch < 1
                // The server cuts a lease to the device's authorization
                // window. A dated lease's end is read as the proof's was, so it
                // is measured against the window read the same way: the
                // device's own deadline is earlier by what its proof clock left
                // out. An undated one is held to that deadline itself.
                || end > lease_bound(device, clock) + Duration::from_secs(1)
                || operation
                    .lease()
                    .is_some_and(|reference| reference.epoch != lease.epoch)
            {
                return Err(error(502, "execution_scope_mismatch"));
            }
            Ok(DeviceResponse::Lease(Lease {
                held_until: Some(end),
                wall_until_ms: Some(clock.wall_end(lease.expires_at_ms, end)),
                ..lease
            }))
        }
        DeviceOperation::Poll {
            lease,
            binding_id,
            limit,
        } => {
            let events: Vec<Dispatch> = decode(&value, "events")?;
            if events.len() > *limit {
                return Err(invalid());
            }
            let mut ids = std::collections::BTreeSet::new();
            for event in &events {
                check_dispatch(event, lease, device)?;
                if event.binding_id != *binding_id
                    || !["offered", "acknowledged"].contains(&event.state.as_str())
                    || !ids.insert(&event.id)
                {
                    return Err(invalid());
                }
            }
            Ok(DeviceResponse::Events(events))
        }
        DeviceOperation::Start {
            lease,
            dispatch_id,
            execution_id,
        } => {
            let start: ExecutionStart = decode(&value, "execution")?;
            check_dispatch(&start.dispatch, lease, device)?;
            if &start.dispatch.id != dispatch_id
                || start.dispatch.execution_id.as_deref() != Some(execution_id.as_str())
                || start.dispatch.state != "running"
            {
                return Err(error(502, "execution_scope_mismatch"));
            }
            Ok(DeviceResponse::Started(start))
        }
        DeviceOperation::Processing {
            dispatch_id,
            execution_id,
            ..
        } => {
            let receipt: ProcessingReceipt = decode(&value, "processing")?;
            receipt.validate(dispatch_id, execution_id)?;
            Ok(DeviceResponse::Processing(receipt))
        }
        DeviceOperation::AuthorizeTool {
            lease,
            dispatch_id,
            execution_id,
        } => {
            let dispatch: Dispatch = decode(&value, "dispatch")?;
            check_dispatch(&dispatch, lease, device)?;
            if dispatch.id != *dispatch_id
                || dispatch.execution_id.as_deref() != Some(execution_id.as_str())
                || dispatch.state != "running"
            {
                return Err(error(502, "execution_scope_mismatch"));
            }
            Ok(DeviceResponse::ToolAuthorized(dispatch))
        }
        DeviceOperation::AuthorizeMessage { lease, binding_id, binding_generation, room_id, puppet_mxid } => {
            let mut authorization: AgentMessageAuthorization = decode(&value, "authorization")?;
            let local_ms = now_ms()?;
            let held_until = message_end(
                authorization.valid_until_ms,
                clock,
                std::time::Instant::now(),
                local_ms,
                device.valid_until(),
            )?;
            authorization.held_until = Some(held_until);
            authorization.wall_until_ms = Some(clock.wall_end(authorization.valid_until_ms, held_until));
            authorization.validate(lease, binding_id, *binding_generation, room_id, puppet_mxid,
                device.generation(), local_ms)?;
            Ok(DeviceResponse::MessageAuthorized(authorization))
        }
        DeviceOperation::Reply {
            lease,
            dispatch_id,
            execution_id,
            body,
        } => {
            let reply: ReplyReceipt = decode(&value, "reply")?;
            check_reply(&reply, lease, device, dispatch_id, execution_id, body)?;
            if reply.dispatch_epoch != lease.epoch || reply.delivery_epoch != lease.epoch {
                return Err(error(502, "execution_scope_mismatch"));
            }
            Ok(DeviceResponse::ReplyQueued(reply))
        }
        DeviceOperation::ReconcileKnownReply { lease, known } => {
            let reply: ReplyReceipt = decode(&value, "reply")?;
            check_reply(
                &reply,
                lease,
                device,
                &known.dispatch_id,
                &known.execution_id,
                &known.body,
            )?;
            if reply.dispatch_epoch != known.original_epoch
                || reply.binding_id != known.binding_id
                || reply.room_id != known.room_id
                || reply.requester_mxid != known.requester_mxid
                || reply.thread_root != known.thread_root
                || reply.binding_generation != known.binding_generation
                || (reply.state != "sent" && reply.delivery_epoch != lease.epoch)
                || (reply.state == "sent"
                    && (reply.delivery_epoch < 1
                        || reply.delivery_epoch > lease.epoch
                        || reply.matrix_event_id.as_deref().is_none_or(str::is_empty)))
            {
                return Err(error(502, "execution_scope_mismatch"));
            }
            Ok(DeviceResponse::ReplyQueued(reply))
        }
        DeviceOperation::Release { .. } if value["released"] == true => {
            Ok(DeviceResponse::Released)
        }
        DeviceOperation::Ack { .. } if value["acknowledged"] == true => {
            Ok(DeviceResponse::Acknowledged)
        }
        DeviceOperation::Finish { .. } if value["finished"] == true => Ok(DeviceResponse::Finished),
        DeviceOperation::EncryptedReply {
            lease,
            dispatch_id,
            execution_id,
            matrix_event_id,
        } => {
            let reply: ReplyReceipt = decode(&value, "reply")?;
            check_encrypted_reply(
                &reply,
                lease,
                device,
                dispatch_id,
                execution_id,
                matrix_event_id,
            )?;
            Ok(DeviceResponse::ReplyQueued(reply))
        }
        DeviceOperation::E2eeCandidates { .. } => Ok(DeviceResponse::E2eeCandidates(value.clone())),
        DeviceOperation::E2eeConfirm { .. } if value["confirmed"].is_boolean() => Ok(DeviceResponse::E2eeConfirmed),
        DeviceOperation::E2eeDevice { .. } => {
            let grant: E2eeDeviceGrant =
                serde_json::from_value(value.clone()).map_err(|_| invalid())?;
            matrix(&grant.user_id, '@')?;
            if !(1..=255).contains(&grant.device_id.len())
                || !grant.device_id.bytes().all(|b| b.is_ascii_alphanumeric())
                || !(1..=1024).contains(&grant.access_token.len())
                || !(grant.homeserver.starts_with("https://")
                    || grant.homeserver.starts_with("http://127.0.0.1"))
            {
                return Err(invalid());
            }
            Ok(DeviceResponse::E2eeDevice(grant))
        }
        _ => Err(invalid()),
    }
}
impl Console {
    /// Obtain a fresh owner/device snapshot for each operation. No credential,
    /// arbitrary URL or arbitrary remote path is accepted from a caller.
    pub async fn execution_api(
        &self,
        operation: DeviceOperation,
    ) -> Result<DeviceResponse, DeviceError> {
        self.execution_api_inner(operation, None).await
    }
    pub(super) async fn execution_api_pinned(
        &self,
        operation: DeviceOperation,
        expected: &DeviceIdentity,
    ) -> Result<DeviceResponse, DeviceError> {
        self.execution_api_inner(operation, Some(expected)).await
    }
    async fn execution_api_inner(
        &self,
        operation: DeviceOperation,
        expected: Option<&DeviceIdentity>,
    ) -> Result<DeviceResponse, DeviceError> {
        let (path, body) = operation.request()?;
        let device = self
            .authorized_device()
            .await
            .map_err(|failure| not_sent(without_device(failure)))?;
        if expected.is_some_and(|pin| pin != &DeviceIdentity::from(&device)) {
            return Err(error(401, "device_authorization_required"));
        }
        // A lease is asked for no longer than this device's proof can hold.
        let limit = lease_limit_ms(&device);
        let refit = matches!(
            &operation,
            DeviceOperation::Acquire { ttl_ms, .. } | DeviceOperation::Renew { ttl_ms, .. }
                if *ttl_ms > limit
        );
        let (operation, path, body) = if refit {
            let fitted = operation.lease_within(limit);
            let (path, body) = fitted.request()?;
            (fitted, path, body)
        } else {
            (operation, path, body)
        };
        let server =
            Url::parse(device.origin()).map_err(|_| error(503, "invalid_server_binding"))?;
        let client = super::server_login::http().map_err(|_| error(503, "execution_not_sent"))?;
        let bearer = device
            .bearer()
            .map_err(|_| error(401, "device_authorization_required"))?;
        // A lease is counted from before its request goes out, and placed on
        // the wall clock as it read then.
        let started = std::time::Instant::now();
        let wall_started_ms = u64::try_from(now_ms()?).unwrap_or(0);
        let mut response = client
            .post(
                server
                    .join(&format!("/hagency/api/v1/execution/{path}"))
                    .unwrap(),
            )
            .bearer_auth(bearer)
            .header("content-type", "application/json")
            .body(body)
            .send()
            .await
            // A connection that was never made carried nothing of the step.
            .map_err(|failure| {
                let code =
                    if failure.is_connect() { "execution_not_sent" } else { "server_unavailable" };
                error(503, code)
            })?;
        let clock = AnswerClock {
            started,
            wall_started_ms,
            server_second_ms: super::server_login::server_date_ms(response.headers()),
        };
        let status = response.status().as_u16();
        let mut raw = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| error(503, "server_unavailable"))?
        {
            if raw.len() + chunk.len() > MAX_RESPONSE_BYTES {
                return Err(error(502, "execution_response_too_large"));
            }
            raw.extend_from_slice(&chunk);
        }
        // A response from an already-started request cannot resurrect local
        // authorization revoked while that request was in flight.
        device
            .bearer()
            .map_err(|_| error(401, "device_authorization_required"))?;
        let current = self.authorized_device().await.map_err(without_device)?;
        current
            .bearer()
            .map_err(|_| error(401, "device_authorization_required"))?;
        if DeviceIdentity::from(&current) != DeviceIdentity::from(&device) {
            return Err(error(401, "device_authorization_required"));
        }
        let value: Value =
            serde_json::from_slice(&raw).map_err(|_| error(502, "invalid_execution_response"))?;
        if !(200..300).contains(&status) {
            let code = value["code"]
                .as_str()
                .filter(|s| {
                    !s.is_empty()
                        && s.len() <= 80
                        && s.bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
                })
                .unwrap_or("execution_request_failed");
            return Err(error(status, code));
        }
        // Another caller's renewal can move the window on after `device` was
        // read; `current` is the same device with the proof this host holds
        // now (see `held_by`).
        parse_response(&operation, value, held_by(&device, &current, clock), clock)
    }
    /// The shared project folder of `room`'s space, asked with the execution
    /// device the local runtime is pinned to. `Ok(None)` is the server's
    /// answer that there is none for this owner.
    #[cfg(unix)]
    pub(super) async fn room_project_folder_pinned(
        &self,
        room: &str,
        expected: &DeviceIdentity,
    ) -> Result<Option<super::space_folder::RoomFolder>, DeviceError> {
        let path = super::space_folder::lookup_path(room)
            .ok_or_else(|| error(400, "invalid_room_id"))?;
        let device = self
            .authorized_device()
            .await
            .map_err(crate::console::proof_refused(error, 401, "device_authorization_required"))?;
        if expected != &DeviceIdentity::from(&device) {
            return Err(error(401, "device_authorization_required"));
        }
        let server =
            Url::parse(device.origin()).map_err(|_| error(503, "invalid_server_binding"))?;
        let url = server
            .join(&path)
            .map_err(|_| error(503, "invalid_server_binding"))?;
        let client = super::server_login::http().map_err(|_| error(503, "server_unavailable"))?;
        let bearer = device
            .bearer()
            .map_err(|_| error(401, "device_authorization_required"))?;
        let mut response = client
            .get(url)
            .bearer_auth(bearer)
            .send()
            .await
            .map_err(|_| error(503, "server_unavailable"))?;
        let status = response.status().as_u16();
        let mut raw = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| error(503, "server_unavailable"))?
        {
            if raw.len() + chunk.len() > super::space_folder::MAX_REPLY_BYTES {
                return Err(error(502, "execution_response_too_large"));
            }
            raw.extend_from_slice(&chunk);
        }
        if !(200..300).contains(&status) {
            return Err(error(status, "room_project_folder_unavailable"));
        }
        let reply: super::space_folder::RoomFolderReply =
            serde_json::from_slice(&raw).map_err(|_| error(502, "invalid_execution_response"))?;
        Ok(reply.project_folder)
    }
}

#[cfg(test)]
mod processing_tests {
    use super::*;
    #[test]
    fn a_lease_is_measured_against_the_window_the_proof_clock_shortened() {
        let renew = DeviceOperation::Renew {
            lease: LeaseRef { agent_id: "agent-a".into(), epoch: 3 },
            ttl_ms: 30_000,
        };
        let answer = |remaining_ms: i64| json!({"lease":{
            "agentId":"agent-a","ownerUserId":"owner-subject","deviceId":"fixture_device",
            "deviceGeneration":1,"epoch":3,"expiresAtMs":now_ms().unwrap() + remaining_ms
        }});
        let device = |window_ms: u64, taken_ms: u64| {
            super::super::server_login::fixture_device(
                "https://example.test/", "owner-subject", "@owner:example.test",
            )
            .0
            .with_fixture_window(Duration::from_millis(window_ms), Duration::from_millis(taken_ms))
        };
        // The server's date reads the lease as 30.5 s, so it is held 29.5 s
        // from its request.
        let read = |device: &AuthorizedDevice| {
            let answer = answer(30_000);
            let expires = answer["lease"]["expiresAtMs"].as_i64().unwrap();
            let clock = AnswerClock::at(std::time::Instant::now(), Some((expires - 30_500) as u64));
            parse_response(&renew, answer, device, clock)
        };
        let refused = |device: &AuthorizedDevice| {
            let error = read(device).err().unwrap();
            (error.status, error.code)
        };
        // The server cut the lease to the end of the device's window. The proof
        // clock ended the device's own deadline 2 s before that end.
        assert!(read(&device(30_000, 2_000)).is_ok());
        // Measured against that deadline alone, the same lease was refused.
        assert_eq!(
            refused(&device(28_000, 0)),
            (502, "execution_scope_mismatch".to_owned())
        );
        // A lease that outlives the window itself by more than a second still is.
        assert_eq!(
            refused(&device(28_400, 500)),
            (502, "execution_scope_mismatch".to_owned())
        );
    }
    #[test]
    fn an_undated_lease_is_held_to_the_proof_in_hand_on_a_clock_that_is_behind() {
        // Behind a proxy that drops the date, on a clock 10 s behind: the
        // session's proof was renewed 10 s ago and held to 30 s from that
        // request, so 20 s are left of it; the local clock reads 10 s more of
        // the window the server gave.
        let device = super::super::server_login::fixture_device(
            "https://example.test/", "owner-subject", "@owner:example.test",
        )
        .0
        .with_fixture_window(Duration::from_millis(30_000), Duration::from_millis(10_000));
        let renew = DeviceOperation::Renew {
            lease: LeaseRef { agent_id: "agent-a".into(), epoch: 3 },
            ttl_ms: 30_000,
        };
        // The server cut the 30 s asked for to the session's end, 20 s away,
        // which this clock reads as 30 s: no longer than was asked.
        let answer = json!({"lease":{
            "agentId":"agent-a","ownerUserId":"owner-subject","deviceId":"fixture_device",
            "deviceGeneration":1,"epoch":3,"expiresAtMs":now_ms().unwrap() + 30_000
        }});
        let Ok(DeviceResponse::Lease(lease)) =
            parse_response(&renew, answer, &device, AnswerClock::undated())
        else {
            panic!("a lease cut to the session was refused");
        };
        // Held to the proof in hand, which ends no later than the server's
        // session and so than the lease; read by this clock alone, it was
        // held 10 s past the server's end.
        let held = lease.held_until.unwrap();
        let past = held.saturating_duration_since(device.valid_until());
        assert!(held <= device.valid_until(), "{past:?}");
        assert!(held + Duration::from_millis(500) > device.valid_until());
        // With the date, the window as the local clock reads it is the bound.
        let dated = AnswerClock::at(std::time::Instant::now(), Some(1));
        assert_eq!(lease_bound(&device, dated), device.window_until());
        assert_eq!(lease_bound(&device, AnswerClock::undated()), device.valid_until());
        // An undated answer is held to the proof read before its request went
        // out, never to one a later renewal brought.
        let later =
            device.clone().with_fixture_window(Duration::from_millis(60_000), Duration::ZERO);
        assert_eq!(
            held_by(&device, &later, AnswerClock::undated()).valid_until(),
            device.valid_until()
        );
        assert_eq!(held_by(&device, &later, dated).valid_until(), later.valid_until());
        assert_eq!(held_by(&later, &device, dated).valid_until(), later.valid_until());
    }
    #[test]
    fn an_undated_lease_asked_just_after_a_renewal_is_held_to_what_was_asked() {
        // Behind a proxy that drops the date, on a clock 5 s behind, just
        // after the session's renewal: its proof holds 30 s, and the server
        // cut the 30 s asked for to its session, 30 s away, which this clock
        // reads as 35 s. It was refused as `execution_clock_behind`, and the
        // run ended.
        let device = super::super::server_login::fixture_device(
            "https://example.test/", "owner-subject", "@owner:example.test",
        )
        .0
        .with_fixture_window(Duration::from_millis(30_000), Duration::ZERO);
        // An acquisition's answer is read by the same step.
        let renew = DeviceOperation::Renew {
            lease: LeaseRef { agent_id: "agent-a".into(), epoch: 3 },
            ttl_ms: 30_000,
        };
        let answer = json!({"lease":{
            "agentId":"agent-a","ownerUserId":"owner-subject","deviceId":"fixture_device",
            "deviceGeneration":1,"epoch":3,"expiresAtMs":now_ms().unwrap() + 35_000
        }});
        let started = std::time::Instant::now();
        let clock = AnswerClock::at(started, None);
        let Ok(DeviceResponse::Lease(lease)) = parse_response(&renew, answer, &device, clock) else {
            panic!("an undated lease that reads long was refused");
        };
        // Held to what was asked from the request and to the proof in hand,
        // both of which end no later than the server's lease.
        let held = lease.held_until.unwrap();
        assert!(held <= started + Duration::from_millis(30_000));
        assert!(held <= device.valid_until());
        assert!(held + Duration::from_millis(500) > device.valid_until());
        // What was asked ends it where the wall clock and the proof would not.
        let started = std::time::Instant::now();
        let clock = AnswerClock::at(started, None);
        let far = started + Duration::from_secs(3_600);
        assert_eq!(undated_lease_end(far, clock, 30_000), started + Duration::from_secs(30));
        let early = started + Duration::from_secs(10);
        assert_eq!(undated_lease_end(early, clock, 30_000), early);
    }
    #[test]
    fn a_lease_is_counted_from_its_request_with_the_server_date_and_cut_by_the_wall_clock() {
        let started = std::time::Instant::now();
        let now = started + Duration::from_millis(400);
        let dated = |second: u64| AnswerClock::at(started, Some(second));
        let undated = AnswerClock::at(started, None);
        // No proof in hand ends before the lease, unless it is said.
        let far = started + Duration::from_secs(3_600);
        // The server granted 120 s at 1 000 s by its own date. This
        // computer's clock is 5 s behind the server's.
        let (granted, end) = lease_end(1_120_000, dated(1_000_000), now, 995_400, far);
        assert_eq!(granted, 120_000);
        // Counted from the request, less the second the date rounds away.
        assert_eq!(end, started + Duration::from_millis(119_000));
        // The proof in hand does not cut a dated lease: the server's date
        // reads the lease, and the window the lease is measured against.
        let proof_end = started + Duration::from_millis(100_000);
        assert_eq!(lease_end(1_120_000, dated(1_000_000), now, 995_400, proof_end).1, end);
        // Without the date the same answer reads as 124.6 s, counted from the
        // request...
        assert_eq!(
            lease_end(1_120_000, undated, now, 995_400, far),
            (124_600, started + Duration::from_millis(124_600))
        );
        // ...and held to the proof in hand, which the server's lease does not
        // outlast.
        assert_eq!(
            lease_end(1_120_000, undated, now, 995_400, proof_end),
            (124_600, proof_end)
        );
        // A clock 5 s ahead ends the lease 5 s early.
        assert_eq!(
            lease_end(1_120_000, dated(1_000_000), now, 1_005_400, far),
            (120_000, now + Duration::from_millis(114_600))
        );
        assert_eq!(
            lease_end(1_120_000, undated, now, 1_005_400, far).1,
            started + Duration::from_millis(114_600)
        );
        // A wall clock past the end, as after a sleep through it, ends it now.
        assert_eq!(lease_end(1_120_000, dated(1_000_000), now, 1_130_000, far).1, now);
        // A grant of less than the rounded second is held for nothing.
        assert_eq!(lease_end(1_000_500, dated(1_000_000), now, 995_400, far).1, started);
    }
    #[test]
    fn a_lease_by_the_server_date_is_held_to_what_was_asked_whatever_this_clock_says() {
        let renew = DeviceOperation::Renew {
            lease: LeaseRef { agent_id: "agent-a".into(), epoch: 3 },
            ttl_ms: 120_000,
        };
        let answer = |expires_at_ms: i64| json!({"lease":{
            "agentId":"agent-a","ownerUserId":"owner-subject","deviceId":"fixture_device",
            "deviceGeneration":1,"epoch":3,"expiresAtMs":expires_at_ms
        }});
        // A proof read the same way: 121 s by the local clock, of which the
        // proof clock left out the server's second and the round trip.
        let device = super::super::server_login::fixture_device(
            "https://example.test/", "owner-subject", "@owner:example.test",
        )
        .0
        .with_fixture_window(Duration::from_millis(121_000), Duration::from_millis(2_000));
        let code = |result: Result<DeviceResponse, DeviceError>| result.err().unwrap().code;
        // The server's clock is 5 s ahead of this computer's.
        let server_ms = now_ms().unwrap() + 5_000;
        let second = server_ms - server_ms % 1_000;
        let clock = AnswerClock::at(std::time::Instant::now(), Some(second as u64));
        // Read with this computer's clock alone, the lease ends 125 s away,
        // more than was asked, as on a clock that is behind. It is held to
        // what was asked and to the proof in hand, and refused for nothing.
        let started = std::time::Instant::now();
        let undated = AnswerClock::at(started, None);
        let Ok(DeviceResponse::Lease(behind)) =
            parse_response(&renew, answer(server_ms + 120_000), &device, undated)
        else {
            panic!("an undated lease that reads long was refused");
        };
        let held = behind.held_until.unwrap();
        assert!(held <= started + Duration::from_millis(120_000));
        assert!(held <= device.valid_until());
        // By the server's date it is the 120 s that were asked, held from the
        // moment the request went out.
        let Ok(DeviceResponse::Lease(lease)) =
            parse_response(&renew, answer(server_ms + 120_000), &device, clock)
        else {
            panic!("a lease of the length asked is refused");
        };
        let held = lease.held_until.unwrap();
        assert!(held >= clock.started + Duration::from_millis(119_000));
        assert!(held < clock.started + Duration::from_millis(120_000));
        // On the wall clock it ends in this computer's terms: the server's
        // end, read on this clock, lies 5 s later than its count runs out.
        let wall_until = lease.wall_until_ms.unwrap();
        assert!(wall_until <= clock.wall_started_ms as i64 + 120_000, "{wall_until}");
        assert!(wall_until < server_ms + 120_000 - 4_000, "{wall_until}");
        assert!(behind.wall_until_ms.unwrap() <= undated.wall_started_ms as i64 + 120_000);
        // A lease that ends past what was asked and the rounded second is
        // refused, even when this computer's clock, 3 s ahead of the
        // server's, reads it as short enough.
        let local_ms = now_ms().unwrap() - 3_000;
        let slow_second = local_ms - local_ms % 1_000;
        let slow_server = AnswerClock::at(std::time::Instant::now(), Some(slow_second as u64));
        assert_eq!(
            code(parse_response(&renew, answer(slow_second + 121_500), &device, slow_server)),
            "invalid_execution_response"
        );
    }
    #[test]
    fn a_lease_is_asked_for_as_long_as_the_device_window_can_hold() {
        let device = |window_ms: u64| {
            super::super::server_login::fixture_device(
                "https://example.test/", "owner-subject", "@owner:example.test",
            )
            .0
            .with_fixture_window(Duration::from_millis(window_ms), Duration::ZERO)
        };
        // A default window: the lease every server accepts.
        assert_eq!(lease_limit_ms(&device(30_000)), 30_000);
        assert_eq!(lease_limit_ms(&device(31_000)), 30_000);
        // A window the server made longer: the longest lease this host asks for.
        assert_eq!(lease_limit_ms(&device(45_000)), 120_000);
        assert_eq!(lease_limit_ms(&device(120_000)), 120_000);
        let renew = |ttl_ms: i64| DeviceOperation::Renew {
            lease: LeaseRef { agent_id: "agent-a".into(), epoch: 3 },
            ttl_ms,
        };
        let asked = |operation: DeviceOperation| {
            serde_json::from_slice::<Value>(&operation.request().unwrap().1).unwrap()["ttlMs"]
                .clone()
        };
        assert_eq!(asked(renew(120_000).lease_within(30_000)), json!(30_000));
        assert_eq!(asked(renew(120_000).lease_within(120_000)), json!(120_000));
        assert_eq!(asked(renew(30_000).lease_within(120_000)), json!(30_000));
        assert!(renew(120_001).request().is_err());
        // The answer is held to what was asked.
        let answer = |remaining_ms: i64| json!({"lease":{
            "agentId":"agent-a","ownerUserId":"owner-subject","deviceId":"fixture_device",
            "deviceGeneration":1,"epoch":3,"expiresAtMs":now_ms().unwrap() + remaining_ms
        }});
        assert!(parse_response(&renew(120_000), answer(119_000), &device(120_000), AnswerClock::undated()).is_ok());
        // Without the date, one that reads longer than was asked, as on a
        // clock that is behind, is held to what was asked from its request.
        let started = std::time::Instant::now();
        let Ok(DeviceResponse::Lease(lease)) = parse_response(
            &renew(30_000),
            answer(119_000),
            &device(120_000),
            AnswerClock::at(started, None),
        ) else {
            panic!("an undated lease that reads long was refused");
        };
        let held = lease.held_until.unwrap();
        assert!(held <= started + Duration::from_millis(30_000));
        assert!(held > started + Duration::from_millis(29_000));
    }
    #[test]
    fn message_authorization_pins_the_host_route_and_expires() {
        let lease = LeaseRef { agent_id: "agent-a".into(), epoch: 3 };
        let op = DeviceOperation::AuthorizeMessage {
            lease: lease.clone(), binding_id: "binding-a".into(), binding_generation: 4,
            room_id: "!room:example.test".into(), puppet_mxid: "@agent:example.test".into(),
        };
        let (route, body) = op.request().unwrap();
        assert_eq!(route, "messages/authorize");
        assert_eq!(serde_json::from_slice::<Value>(&body).unwrap(), json!({
            "lease":{"agentId":"agent-a","epoch":3},"bindingId":"binding-a","bindingGeneration":4
        }));
        let mut proof: AgentMessageAuthorization = serde_json::from_value(json!({
            "agentId":"agent-a","bindingId":"binding-a","bindingGeneration":4,
            "roomId":"!room:example.test","puppetMxid":"@agent:example.test",
            "encrypted":true,"leaseEpoch":3,"deviceGeneration":2,"validUntilMs":12000
        })).unwrap();
        // Not read from an answer: not counted, so not held.
        assert!(proof.validate(&lease, "binding-a", 4, "!room:example.test", "@agent:example.test", 2, 10_000).is_err());
        proof.held_until = Some(std::time::Instant::now() + Duration::from_secs(2));
        let validate = |room: &str, puppet: &str, generation: i64, device: u64, now: i64|
            proof.validate(&lease, "binding-a", generation, room, puppet, device, now);
        assert!(validate("!room:example.test", "@agent:example.test", 4, 2, 10_000).is_ok());
        assert!(validate("!other:example.test", "@agent:example.test", 4, 2, 10_000).is_err());
        assert!(validate("!room:example.test", "@other:example.test", 4, 2, 10_000).is_err());
        assert!(validate("!room:example.test", "@agent:example.test", 5, 2, 10_000).is_err());
        assert!(validate("!room:example.test", "@agent:example.test", 4, 3, 10_000).is_err());
        // The wall clock past its end ends it, as after a sleep through it.
        assert!(validate("!room:example.test", "@agent:example.test", 4, 2, 12_000).is_err());
        // So does the end counted from its request.
        proof.held_until = Some(std::time::Instant::now());
        assert!(proof.validate(&lease, "binding-a", 4, "!room:example.test", "@agent:example.test", 2, 10_000).is_err());
    }
    #[test]
    fn a_message_authorization_is_counted_from_its_request_and_cut_by_the_wall_clock() {
        let started = std::time::Instant::now();
        let now = started + Duration::from_millis(400);
        let dated = |second: u64| AnswerClock::at(started, Some(second));
        let undated = AnswerClock::at(started, None);
        let far = started + Duration::from_secs(3_600);
        // The server issued 30 s at 1 000 s by its own date. This computer's
        // clock is a minute behind, which read the authorization as 90 s and
        // refused it.
        assert_eq!(
            message_end(1_030_000, dated(1_000_000), now, 940_400, far),
            Ok(started + Duration::from_millis(29_000))
        );
        // Without the date that reading is all there is: held to 30 s from
        // the request (`an_undated_reply_authorization_that_reads_long_is_held_not_refused`).
        assert_eq!(
            message_end(1_030_000, undated, now, 940_400, far),
            Ok(started + Duration::from_millis(30_000))
        );
        // Behind by 5 s, it reads 35 s, which is not refused, and is held no
        // later than the proof in hand, which ends no later than the server's
        // session, to which the server cuts the authorization too.
        let proof_end = started + Duration::from_millis(25_000);
        assert_eq!(message_end(1_030_000, undated, now, 995_400, proof_end), Ok(proof_end));
        // A clock 10 s ahead ends it 10 s early; one 30 s ahead ends it at once.
        assert_eq!(
            message_end(1_030_000, dated(1_000_000), now, 1_010_400, far),
            Ok(now + Duration::from_millis(19_600))
        );
        assert_eq!(message_end(1_030_000, dated(1_000_000), now, 1_030_400, far), Ok(now));
        // One the server's own date reads as longer than any it issues, or
        // as over, is not held.
        for until in [1_062_000, 1_000_000] {
            assert_eq!(
                message_end(until, dated(1_000_000), now, 1_000_400, far).unwrap_err(),
                error(502, "execution_scope_mismatch")
            );
        }
        // Read from an answer, with the server's date.
        let op = DeviceOperation::AuthorizeMessage {
            lease: LeaseRef { agent_id: "agent-a".into(), epoch: 3 },
            binding_id: "binding-a".into(), binding_generation: 4,
            room_id: "!room:example.test".into(), puppet_mxid: "@agent:example.test".into(),
        };
        let device = super::super::server_login::fixture_device(
            "https://example.test/", "owner-subject", "@owner:example.test",
        )
        .0;
        // The server's clock is a minute ahead of this computer's.
        let server_ms = now_ms().unwrap() + 60_000;
        let second = server_ms - server_ms % 1_000;
        let answer = json!({"authorization":{
            "agentId":"agent-a","bindingId":"binding-a","bindingGeneration":4,
            "roomId":"!room:example.test","puppetMxid":"@agent:example.test",
            "encrypted":false,"leaseEpoch":3,"deviceGeneration":1,"validUntilMs":second + 30_000
        }});
        let clock = AnswerClock::at(std::time::Instant::now(), Some(second as u64));
        let Ok(DeviceResponse::MessageAuthorized(proof)) =
            parse_response(&op, answer, &device, clock)
        else {
            panic!("an authorization of 30 s by the server's date was refused");
        };
        let held = proof.held_until.unwrap();
        assert!(held >= clock.started + Duration::from_millis(29_000));
        assert!(held < clock.started + Duration::from_millis(30_000));
        // On the wall clock it ends where its count does, in this computer's
        // terms, not where the server's end reads on a clock a minute behind.
        let wall_end = proof.wall_end_ms();
        assert!(wall_end <= clock.wall_started_ms as i64 + 30_000, "{wall_end}");
        assert!(wall_end < second + 30_000 - 58_000, "{wall_end}");
        // The lid closes and opens 40 s later: the count, kept on a clock that
        // stops in sleep, has most of its 30 s to run, and the server's end,
        // read on this clock, 50 s. The authorization is over all the same.
        let woke = clock.wall_started_ms as i64 + 40_000;
        assert!(proof.held_until.unwrap() > std::time::Instant::now());
        assert!(
            proof
                .validate(
                    &LeaseRef { agent_id: "agent-a".into(), epoch: 3 },
                    "binding-a", 4, "!room:example.test", "@agent:example.test", 1, woke,
                )
                .is_err()
        );
        assert!(woke < second + 30_000);
    }
    #[test]
    fn an_undated_reply_authorization_that_reads_long_is_held_not_refused() {
        let started = std::time::Instant::now();
        let now = started + Duration::from_millis(400);
        let undated = AnswerClock::at(started, None);
        let far = started + Duration::from_secs(3_600);
        // Behind a proxy that drops the date, on a clock a minute behind: the
        // server's 30 s read as 90 s. It was refused as
        // `execution_clock_behind`, which ended the run, though the
        // authorization was held to the proof in hand all the same. It is
        // held to the longest the server issues one for, counted from its
        // request, and to the proof.
        assert_eq!(
            message_end(1_030_000, undated, now, 940_400, far),
            Ok(started + Duration::from_millis(30_000))
        );
        let proof_end = started + Duration::from_millis(12_000);
        assert_eq!(message_end(1_030_000, undated, now, 940_400, proof_end), Ok(proof_end));
        // So whatever the reading, it ends here by those, never later; and a
        // clock ahead may still end it early.
        for local_ms in [-3_000_000, 0, 940_400, 1_000_400] {
            let end = message_end(1_030_000, undated, now, local_ms, far).unwrap();
            assert!(end <= started + Duration::from_millis(30_000), "{local_ms}");
        }
        assert_eq!(
            message_end(1_030_000, undated, now, 1_020_400, far),
            Ok(started + Duration::from_millis(9_600))
        );
        // One this clock reads as over says nothing it could hold.
        assert_eq!(
            message_end(1_030_000, undated, now, 1_030_400, far).unwrap_err(),
            error(502, "execution_scope_mismatch")
        );
        // Read from an answer without the date, on a clock a minute behind.
        let op = DeviceOperation::AuthorizeMessage {
            lease: LeaseRef { agent_id: "agent-a".into(), epoch: 3 },
            binding_id: "binding-a".into(), binding_generation: 4,
            room_id: "!room:example.test".into(), puppet_mxid: "@agent:example.test".into(),
        };
        let device = super::super::server_login::fixture_device(
            "https://example.test/", "owner-subject", "@owner:example.test",
        )
        .0;
        let answer = json!({"authorization":{
            "agentId":"agent-a","bindingId":"binding-a","bindingGeneration":4,
            "roomId":"!room:example.test","puppetMxid":"@agent:example.test",
            "encrypted":false,"leaseEpoch":3,"deviceGeneration":1,
            "validUntilMs":now_ms().unwrap() + 90_000
        }});
        let clock = AnswerClock::undated();
        let Ok(DeviceResponse::MessageAuthorized(proof)) =
            parse_response(&op, answer, &device, clock)
        else {
            panic!("an undated authorization that reads long was refused");
        };
        let held = proof.held_until.unwrap();
        assert!(held <= clock.started + Duration::from_millis(30_000));
        assert!(held <= device.valid_until());
    }
    #[test]
    fn encrypted_candidate_confirmation_accepts_real_matrix_event_ids() {
        let operation = |event: &str, root: Option<&str>| DeviceOperation::E2eeConfirm {
            lease: LeaseRef { agent_id: "agent-a".into(), epoch: 1 },
            binding_id: "binding-a".into(), event_id: event.into(),
            mentions: vec!["@agent:example.test".into()], thread_root: root.map(str::to_owned),
        };
        for event in ["$sFSDgP24phmdQkrcSXwQWTZM7-QArRju-59jc9-uNIY", "$legacy:example.test"] {
            let (route, bytes) = operation(event, Some("$opaque_thread_root")).request().unwrap();
            assert_eq!(route, "e2ee-confirm");
            let body: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(body["eventId"], event);
            assert_eq!(body["threadRoot"], "$opaque_thread_root");
        }
        for invalid in ["", "$", "!room:example.test", "$has space", "$line\nfeed"] {
            assert!(operation(invalid, None).request().is_err());
            assert!(operation("$valid", Some(invalid)).request().is_err());
        }
    }
    #[test]
    fn processing_route_is_closed_and_receipt_pins_execution() {
        let op = DeviceOperation::Processing {
            lease: LeaseRef {
                agent_id: "agent-a".into(),
                epoch: 1,
            },
            dispatch_id: "dispatch-a".into(),
            execution_id: "execution-a".into(),
        };
        let (route, bytes) = op.request().unwrap();
        assert_eq!(route, "events/processing");
        assert_eq!(
            serde_json::from_slice::<Value>(&bytes).unwrap(),
            json!({"lease":{"agentId":"agent-a","epoch":1},"dispatchId":"dispatch-a","executionId":"execution-a"})
        );
        let mut receipt: ProcessingReceipt=serde_json::from_value(json!({"id":"processing-a","dispatchId":"dispatch-a","executionId":"execution-a","state":"pending","matrixEventId":null})).unwrap();
        receipt.validate("dispatch-a", "execution-a").unwrap();
        assert!(receipt.validate("dispatch-other", "execution-a").is_err());
        assert!(receipt.validate("dispatch-a", "execution-other").is_err());
        receipt.state = "sent".into();
        assert!(receipt.validate("dispatch-a", "execution-a").is_err());
        receipt.matrix_event_id = Some("$eyes:test".into());
        receipt.validate("dispatch-a", "execution-a").unwrap();
        receipt.matrix_event_id = Some("!room:test".into());
        assert!(receipt.validate("dispatch-a", "execution-a").is_err());
        receipt.state = "arbitrary".into();
        assert!(receipt.validate("dispatch-a", "execution-a").is_err());
    }

    #[test]
    fn a_step_without_the_device_names_a_clock_ahead_and_decides_it() {
        use super::super::native::Said;
        let ahead = without_device(super::super::Error::ClockAhead);
        assert_eq!(ahead, error(409, "execution_clock_ahead"));
        assert_eq!(ahead.said(), Said::Decided);
        let unanswered = without_device(super::super::Error::Unavailable);
        assert_eq!(unanswered, error(503, "server_unavailable"));
        assert_ne!(unanswered.said(), Said::Decided);
        // Before an execution step is sent, that failure says that nothing of
        // it was: it is not asked, and not decided either.
        let unsent = not_sent(unanswered);
        assert_eq!(unsent, error(503, "execution_not_sent"));
        assert_eq!(unsent.said(), Said::NotAsked);
        let kept = [
            error(401, "device_authorization_required"),
            error(409, "execution_clock_ahead"),
        ];
        for failure in kept {
            assert_eq!(not_sent(failure.clone()), failure);
        }
        assert_eq!(
            without_device(super::super::Error::Unauthorized),
            error(401, "device_authorization_required")
        );
    }
}
