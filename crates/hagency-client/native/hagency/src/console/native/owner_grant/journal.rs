use std::path::{Path, PathBuf};
const MAX_BYTES: usize = 2 * 1024 * 1024;
const MAX_RECORDS: usize = 128;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Identity {
    origin: String,
    owner: String,
    issuer: String,
    subject: String,
    client: String,
    installation: String,
    device: String,
}
impl Identity {
    pub(super) fn same_profile(&self, other: &Self) -> bool {
        self.origin == other.origin
            && self.owner == other.owner
            && self.issuer == other.issuer
            && self.subject == other.subject
    }
}
impl From<super::project_setup::Identity> for Identity {
    fn from(value: super::project_setup::Identity) -> Self {
        Self {
            origin: value.origin,
            owner: value.owner,
            issuer: value.issuer,
            subject: value.subject,
            client: value.client,
            installation: value.installation,
            device: value.device,
        }
    }
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum State {
    Review,
    Applying,
    Recorded,
    Declined,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    original: Original,
    original_digest: String,
    state: State,
    // Retained immutable original bytes, never a current authorization proof.
    receipt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    publication: Option<PublicationIntent>,
}
impl Record {
    fn new(original: Original) -> Result<Self, NativeError> {
        let original_digest = digest(&original)?;
        Ok(Self {
            original,
            original_digest,
            state: State::Review,
            receipt: None,
            publication: None,
        })
    }
    fn progress(&self, state: OwnerGrantState) -> OwnerGrantProgress {
        OwnerGrantProgress {
            summary: self.summary(),
            state,
            closure: None,
            succession_state: None,
        }
    }
    /// The original summary; a recorded successor shows what its receipt
    /// carried rather than what the form estimated.
    fn summary(&self) -> OwnerGrantSummary {
        let mut summary = self.original.summary();
        if let (Some(view), Some(bytes)) = (summary.succession.as_mut(), &self.receipt)
            && let Ok(receipt) = serde_json::from_str::<NativeGrantReceipt>(bytes)
            && let Some(link) = receipt.succession
        {
            view.carried_children = link.carried_children;
            view.carried_retained_tokens = link.carried_retained_tokens;
        }
        summary
    }
    fn record(&mut self, receipt: &NativeGrantReceipt) -> Result<(), NativeError> {
        if !self.original.matches_receipt(receipt) {
            return Err(history_error());
        }
        let bytes = serde_json::to_string(receipt).map_err(|_| history_error())?;
        if self.receipt.as_ref().is_some_and(|old| old != &bytes) {
            return Err(history_error());
        }
        self.receipt.get_or_insert(bytes);
        self.state = State::Recorded;
        Ok(())
    }
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Journal {
    version: u32,
    identity: Identity,
    records: Vec<Record>,
}
struct History {
    path: PathBuf,
    data: Journal,
}
impl History {
    fn marker(path: &Path) -> PathBuf {
        path.with_file_name("owner-grant-intents-v1.identity")
    }
    fn load(path: &Path, identity: Identity) -> Result<Self, NativeError> {
        let marker = Self::marker(path);
        match (path.exists(), marker.exists()) {
            (true, true) => {
                let bytes = crate::console::server_login::read_private_json(&marker, 8192)
                    .map_err(|_| history_error())?;
                if serde_json::from_slice::<Identity>(&bytes).map_err(|_| history_error())?
                    != identity
                {
                    return Err(history_error());
                }
            }
            (false, false) => {}
            _ => return Err(history_error()),
        }
        let data = if path.exists() {
            let bytes = crate::console::server_login::read_private_json(path, MAX_BYTES as u64)
                .map_err(|_| history_error())?;
            serde_json::from_slice::<Journal>(&bytes).map_err(|_| history_error())?
        } else {
            Journal {
                version: 1,
                identity: identity.clone(),
                records: vec![],
            }
        };
        if data.version != 1 || data.identity != identity || data.records.len() > MAX_RECORDS {
            return Err(history_error());
        }
        let mut ids = std::collections::BTreeSet::new();
        for record in &data.records {
            record.original.validate(&identity)?;
            if record.original_digest != digest(&record.original)?
                || !ids.insert(&record.original.intent_id)
                || !ids.insert(&record.original.selection.command_id)
                || !ids.insert(&record.original.selection.grant_id)
                || (record.state == State::Recorded) != record.receipt.is_some()
            {
                return Err(history_error());
            }
            if let Some(publication) = &record.publication {
                super::key(&publication.command_id)?;
                positive(publication.expected_contribution_revision)?;
                if let Some(revision) = publication.expected_predecessor_revision {
                    positive(revision)?;
                }
                if record.state != State::Recorded
                    || !ids.insert(&publication.command_id)
                    || record.original.succession.is_some()
                        != publication.expected_predecessor_revision.is_some()
                {
                    return Err(history_error());
                }
            }
            if let Some(bytes) = &record.receipt {
                if bytes.len() > 12 * 1024 {
                    return Err(history_error());
                }
                let receipt: NativeGrantReceipt =
                    serde_json::from_str(bytes).map_err(|_| history_error())?;
                if !record.original.matches_receipt(&receipt) {
                    return Err(history_error());
                }
            }
        }
        Ok(Self {
            path: path.into(),
            data,
        })
    }
    fn save(&self) -> Result<(), NativeError> {
        let bytes = serde_json::to_vec(&self.data).map_err(|_| history_error())?;
        if bytes.len() > MAX_BYTES {
            return Err(failure(409, "owner_grant_history_full"));
        }
        let marker = Self::marker(&self.path);
        if !marker.exists() {
            if self.path.exists() {
                return Err(history_error());
            }
            let identity = serde_json::to_vec(&self.data.identity).map_err(|_| history_error())?;
            hagency_store::private::replace(&marker, &identity).map_err(|_| history_error())?;
        }
        hagency_store::private::replace(&self.path, &bytes).map_err(|_| history_error())
    }
    fn index(&self, intent: &str) -> Result<usize, NativeError> {
        self.data
            .records
            .iter()
            .position(|r| r.original.intent_id == intent)
            .ok_or_else(|| failure(404, "owner_grant_intent_missing"))
    }
    /// `prior` names the canonical grants that a new v2 original may follow:
    /// closed grants of another admission and, for a `regrant`, grants of this
    /// same admission whose UTC month ended before the new one starts.
    fn insert_after(
        &mut self,
        original: Original,
        prior: &[String],
        regrant: bool,
        void: &[String],
    ) -> Result<(), NativeError> {
        original.validate(&self.data.identity)?;
        if self.data.records.len() >= MAX_RECORDS {
            return Err(failure(409, "owner_grant_history_full"));
        }
        if self.data.records.iter().any(|r| {
            r.state != State::Declined
                && !void.contains(&r.original.selection.grant_id)
                && r.original.binding.contribution_id == original.binding.contribution_id
                && !(original.receipt_version >= 2
                    && r.state == State::Recorded
                    && prior.contains(&r.original.selection.grant_id)
                    && (r.original.admission.as_ref().map(|a| &a.request_id)
                        != original.admission.as_ref().map(|a| &a.request_id)
                        || (regrant && r.original.period.end_ms <= original.period.start_ms)))
        }) {
            return Err(failure(409, "owner_grant_original_intent_required"));
        }
        self.data.records.push(Record::new(original)?);
        self.save()
    }
    /// Journal a successor of the contribution's recorded chain head. Every
    /// other original of the contribution must be resolved: declined or
    /// recorded. The native writer repeats the chain-head check.
    fn insert_successor(&mut self, original: Original) -> Result<(), NativeError> {
        original.validate(&self.data.identity)?;
        let link = original.succession.as_ref().ok_or_else(history_error)?;
        if self.data.records.len() >= MAX_RECORDS {
            return Err(failure(409, "owner_grant_history_full"));
        }
        let contribution = &original.binding.contribution_id;
        let predecessor = self
            .data
            .records
            .iter()
            .find(|r| r.original.intent_id == link.predecessor_intent_id)
            .ok_or_else(history_error)?;
        if predecessor.state != State::Recorded
            || predecessor.original.selection.grant_id != link.predecessor_grant_id
            || &predecessor.original.binding.contribution_id != contribution
            || !admission::AdmissionRound::same_request(
                &predecessor.original.admission,
                &original.admission,
            )
        {
            return Err(history_error());
        }
        if self.data.records.iter().any(|r| {
            &r.original.binding.contribution_id == contribution
                && matches!(r.state, State::Review | State::Applying)
        }) {
            return Err(failure(409, "owner_grant_succession_pending"));
        }
        self.data.records.push(Record::new(original)?);
        self.save()
    }
    /// The contribution has recorded grants on this admission and every one
    /// covers a UTC month that ended by `now`: a new month may be granted on
    /// the same admission. The canonical writer repeats this check.
    fn admission_month_ended(
        &self,
        contribution: &str,
        admission: &str,
        now: u64,
        void: &[String],
    ) -> bool {
        let mut recorded = self
            .data
            .records
            .iter()
            .filter(|r| {
                r.state == State::Recorded
                    && !void.contains(&r.original.selection.grant_id)
                    && r.original.binding.contribution_id == contribution
                    && r.original
                        .admission
                        .as_ref()
                        .is_some_and(|a| a.request_id == admission)
            })
            .peekable();
        recorded.peek().is_some() && recorded.all(|r| r.original.period.end_ms <= now)
    }
    pub(super) fn all_terminal(&self) -> bool {
        self.data.records.iter().all(|r| match r.state {
            State::Declined => true,
            State::Recorded => r.publication.as_ref().is_none_or(|p| p.confirmed),
            State::Review | State::Applying => false,
        })
    }
}

static REAUTHORIZE_ARCHIVE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(super) fn reauthorized_archive_dir(owner_dir: &Path, old_device: &str) -> PathBuf {
    use sha2::{Digest, Sha256};
    let digest = format!("{:x}", Sha256::digest(old_device.as_bytes()));
    owner_dir.join("reauthorized-devices").join(digest)
}

pub(super) fn write_or_match_archive(
    path: &Path,
    bytes: &[u8],
    limit: u64,
) -> Result<(), NativeError> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            hagency_store::private::write_new(path, bytes).map_err(|_| history_error())
        }
        Ok(_) => {
            let existing = crate::console::server_login::read_private_json(path, limit)
                .map_err(|_| history_error())?;
            if existing == bytes {
                Ok(())
            } else {
                Err(history_error())
            }
        }
        Err(_) => Err(history_error()),
    }
}

pub(super) fn read_identity_marker(marker: &Path) -> Result<(Vec<u8>, Identity), NativeError> {
    let bytes = crate::console::server_login::read_private_json(marker, 8192)
        .map_err(|_| history_error())?;
    let identity: Identity = serde_json::from_slice(&bytes).map_err(|_| history_error())?;
    Ok((bytes, identity))
}

pub(super) fn remove_archived_active(path: &Path) -> Result<(), NativeError> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(history_error()),
    }
}

#[cfg(feature = "resource-adoption")]
pub(super) fn device_reauthorization_authorized(
    state: &Path,
    identity: &Identity,
) -> Result<bool, NativeError> {
    let profile = profile_digest(identity)?;
    Ok(super::current_profile::device_authorized(
        state,
        &identity.origin,
        &identity.owner,
        &profile,
        &identity.device,
    ))
}

#[cfg(not(feature = "resource-adoption"))]
pub(super) fn device_reauthorization_authorized(
    _state: &Path,
    _identity: &Identity,
) -> Result<bool, NativeError> {
    Ok(false)
}

fn archive_grant_pair_locked(
    path: &Path,
    marker: &Path,
    old: &Identity,
    marker_bytes: &[u8],
    new_device: &str,
) -> Result<(), NativeError> {
    let old_history = History::load(path, old.clone())?;
    if !old_history.all_terminal() {
        return Err(history_error());
    }
    let data_bytes = crate::console::server_login::read_private_json(path, MAX_BYTES as u64)
        .map_err(|_| history_error())?;
    let owner_dir = path.parent().ok_or_else(history_error)?;
    let archive_root = owner_dir.join("reauthorized-devices");
    let archive_dir = reauthorized_archive_dir(owner_dir, &old.device);
    hagency_store::private::directory(&archive_root).map_err(|_| history_error())?;
    hagency_store::private::directory(&archive_dir).map_err(|_| history_error())?;
    let archive_marker = archive_dir.join("owner-grant-intents-v1.identity");
    let archive_data = archive_dir.join("owner-grant-intents-v1.json");
    write_or_match_archive(&archive_marker, marker_bytes, 8192)?;
    write_or_match_archive(&archive_data, &data_bytes, MAX_BYTES as u64)?;
    let verified = History::load(&archive_data, old.clone())?;
    if !verified.all_terminal() {
        return Err(history_error());
    }
    remove_archived_active(path)?;
    remove_archived_active(marker)?;
    tracing::info!(
        old_device = %old.device,
        new_device = %new_device,
        records = old_history.data.records.len(),
        "Archived previous device owner grant journal after device re-authorization"
    );
    Ok(())
}

/// Archives a verified, all-terminal grant journal belonging to a previous
/// device of the exact same owner profile once `adopted-management-initializer-v1.json`
/// authorizes `current.device`.
fn archive_reauthorized_grant_history(
    state: &Path,
    path: &Path,
    current: &Identity,
) -> Result<bool, NativeError> {
    let _guard = REAUTHORIZE_ARCHIVE_LOCK
        .lock()
        .map_err(|_| history_error())?;
    if !device_reauthorization_authorized(state, current)? {
        return Ok(false);
    }
    let marker = History::marker(path);
    match (path.exists(), marker.exists()) {
        (false, false) => return Ok(false),
        (true, false) => return Err(history_error()),
        (false, true) => {
            let (marker_bytes, old) = read_identity_marker(&marker)?;
            if old == *current || !old.same_profile(current) || old.device == current.device {
                return Err(history_error());
            }
            let owner_dir = path.parent().ok_or_else(history_error)?;
            let archive_dir = reauthorized_archive_dir(owner_dir, &old.device);
            let archive_data = archive_dir.join("owner-grant-intents-v1.json");
            let archive_marker = archive_dir.join("owner-grant-intents-v1.identity");
            if !archive_data.exists() || !archive_marker.exists() {
                return Err(history_error());
            }
            let archived_marker_bytes =
                crate::console::server_login::read_private_json(&archive_marker, 8192)
                    .map_err(|_| history_error())?;
            if archived_marker_bytes != marker_bytes {
                return Err(history_error());
            }
            let archived = History::load(&archive_data, old)?;
            if !archived.all_terminal() {
                return Err(history_error());
            }
            remove_archived_active(&marker)?;
            return Ok(true);
        }
        (true, true) => {}
    }
    let (marker_bytes, old) = read_identity_marker(&marker)?;
    if old == *current {
        return Ok(false);
    }
    if !old.same_profile(current) || old.device == current.device {
        return Err(history_error());
    }
    archive_grant_pair_locked(path, &marker, &old, &marker_bytes, &current.device)?;
    Ok(true)
}

#[cfg(feature = "resource-adoption")]
pub(super) fn check_reauthorizable_journals(
    state: &Path,
    profile: &str,
    origin: &str,
    owner: &str,
    new_device: &str,
) -> Result<(), NativeError> {
    let _guard = REAUTHORIZE_ARCHIVE_LOCK
        .lock()
        .map_err(|_| history_error())?;
    let owner_dir = state
        .join("owned-agent-owners")
        .join(format!("owner_{profile}"));
    let grant_path = owner_dir.join("owner-grant-intents-v1.json");
    let grant_marker = History::marker(&grant_path);
    match (grant_path.exists(), grant_marker.exists()) {
        (false, false) => {}
        (true, true) => {
            let (_, old) = read_identity_marker(&grant_marker)?;
            if old.origin != origin
                || old.owner != owner
                || profile_digest(&old)? != profile
                || old.device == new_device
            {
                return Err(history_error());
            }
            let history = History::load(&grant_path, old)?;
            if !history.all_terminal() {
                return Err(history_error());
            }
        }
        _ => return Err(history_error()),
    }
    let enroll_path = owner_dir.join("management-enrollments-v1.json");
    let enroll_marker = enrollment::Enrollments::marker(&enroll_path);
    match (enroll_path.exists(), enroll_marker.exists()) {
        (false, false) => {}
        (true, true) => {
            let (_, old) = read_identity_marker(&enroll_marker)?;
            if old.origin != origin
                || old.owner != owner
                || profile_digest(&old)? != profile
                || old.device == new_device
            {
                return Err(history_error());
            }
            let _ = enrollment::Enrollments::load(&enroll_path, &old)?;
        }
        _ => return Err(history_error()),
    }
    Ok(())
}

#[cfg(feature = "resource-adoption")]
pub(super) fn archive_reauthorized_device_journals(
    state: &Path,
    profile: &str,
    origin: &str,
    owner: &str,
    new_device: &str,
) -> Result<(), NativeError> {
    let _guard = REAUTHORIZE_ARCHIVE_LOCK
        .lock()
        .map_err(|_| history_error())?;
    if !super::current_profile::device_authorized(state, origin, owner, profile, new_device) {
        return Err(history_error());
    }
    let owner_dir = state
        .join("owned-agent-owners")
        .join(format!("owner_{profile}"));
    let grant_path = owner_dir.join("owner-grant-intents-v1.json");
    let grant_marker = History::marker(&grant_path);
    match (grant_path.exists(), grant_marker.exists()) {
        (false, false) => {}
        (true, true) => {
            let (marker_bytes, old) = read_identity_marker(&grant_marker)?;
            if old.origin != origin
                || old.owner != owner
                || profile_digest(&old)? != profile
                || old.device == new_device
            {
                return Err(history_error());
            }
            archive_grant_pair_locked(&grant_path, &grant_marker, &old, &marker_bytes, new_device)?;
        }
        _ => return Err(history_error()),
    }
    let enroll_path = owner_dir.join("management-enrollments-v1.json");
    let enroll_marker = enrollment::Enrollments::marker(&enroll_path);
    match (enroll_path.exists(), enroll_marker.exists()) {
        (false, false) => {}
        (true, true) => {
            let (marker_bytes, old) = read_identity_marker(&enroll_marker)?;
            if old.origin != origin
                || old.owner != owner
                || profile_digest(&old)? != profile
                || old.device == new_device
            {
                return Err(history_error());
            }
            enrollment::archive_enrollment_pair_locked(
                &enroll_path,
                &enroll_marker,
                &old,
                &marker_bytes,
                new_device,
            )?;
        }
        _ => return Err(history_error()),
    }
    Ok(())
}
