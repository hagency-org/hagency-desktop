use crate::home::{identity_reset_banner::IdentityReset, room_screen::TimelineUpdate};
use crate::profile::user_verification_cache::{enqueue_user_verification_update, UserVerificationState, UserVerificationUpdate};
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use futures_util::StreamExt;
use makepad_widgets::{error, log, Cx, SignalToUI};
use matrix_sdk_base::crypto::{AcceptedProtocols, CancelInfo, EmojiShortAuthString, IdentityState};
use matrix_sdk::{
    encryption::{
        identities::UserIdentity, verification::{SasState, SasVerification, Verification, VerificationRequest, VerificationRequestState}, VerificationState}, ruma::{
        api::client::to_device::send_event_to_device,
        events::{
            key::verification::{
                cancel::{CancelCode, ToDeviceKeyVerificationCancelEvent, ToDeviceKeyVerificationCancelEventContent},
                done::ToDeviceKeyVerificationDoneEventContent,
                ready::ToDeviceKeyVerificationReadyEventContent,
                request::ToDeviceKeyVerificationRequestEvent,
                start::ToDeviceKeyVerificationStartEvent,
                VerificationMethod,
            },
            room::message::{MessageType, OriginalSyncRoomMessageEvent},
            ToDeviceEventType,
        },
        serde::Raw,
        to_device::DeviceIdOrAllDevices,
        DeviceId, MilliSecondsSinceUnixEpoch, OwnedUserId, SecondsSinceUnixEpoch, TransactionId, UserId,
    }, Client, Room
};
use tokio::sync::{mpsc::{UnboundedReceiver, UnboundedSender}, oneshot};

use crate::shared::popup_list::{enqueue_popup_notification, PopupKind};

#[cfg(test)]
#[path = "verification/cold_cache_tests.rs"]
mod cold_cache_tests;
#[cfg(test)]
#[path = "verification/local_recovery_tests.rs"]
mod local_recovery_tests;

/// Verification request timestamp window matching the Matrix specification and `matrix-sdk-crypto`.
const VERIFICATION_MAX_AGE_SECS: u64 = 600;
const VERIFICATION_MAX_FUTURE_SECS: u64 = 300;
/// Retain recent remote cancellation tombstones long enough to suppress late key-query recovery.
const CANCEL_TOMBSTONE_TTL: Duration = Duration::from_secs(900);

fn now_unix_secs() -> u64 {
    u64::from(SecondsSinceUnixEpoch::now().get())
}

fn verification_expiry_delay(
    timestamp: MilliSecondsSinceUnixEpoch,
    now_secs: u64,
) -> Option<Duration> {
    let ts_secs = u64::from(timestamp.as_secs());
    if now_secs.saturating_sub(ts_secs) > VERIFICATION_MAX_AGE_SECS
        || ts_secs.saturating_sub(now_secs) > VERIFICATION_MAX_FUTURE_SECS
    {
        return None;
    }
    let expires_at = ts_secs.saturating_add(VERIFICATION_MAX_AGE_SECS);
    Some(Duration::from_secs(expires_at.saturating_sub(now_secs)))
}

/// Cancellation details for both SDK-tracked and cold-cache recovered verification flows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerificationCancelInfo {
    cancelled_by_us: bool,
    cancel_code: CancelCode,
    reason: String,
}

impl VerificationCancelInfo {
    pub fn local(cancel_code: CancelCode, reason: impl Into<String>) -> Self {
        Self {
            cancelled_by_us: true,
            cancel_code,
            reason: reason.into(),
        }
    }

    pub fn remote(cancel_code: CancelCode, reason: impl Into<String>) -> Self {
        Self {
            cancelled_by_us: false,
            cancel_code,
            reason: reason.into(),
        }
    }

    pub fn reason(&self) -> &str {
        &self.reason
    }

    pub fn cancel_code(&self) -> &CancelCode {
        &self.cancel_code
    }

    pub fn cancelled_by_us(&self) -> bool {
        self.cancelled_by_us
    }
}

impl From<CancelInfo> for VerificationCancelInfo {
    fn from(info: CancelInfo) -> Self {
        Self {
            cancelled_by_us: info.cancelled_by_us(),
            cancel_code: info.cancel_code().clone(),
            reason: info.reason().to_owned(),
        }
    }
}

enum RecoveredToDeviceEvent {
    Cancelled(VerificationCancelInfo),
    Started(SasVerification),
    Unsupported(Verification),
}

#[derive(Default)]
struct PendingToDeviceState {
    pending: HashMap<(OwnedUserId, String), UnboundedSender<RecoveredToDeviceEvent>>,
    cancelled: HashMap<(OwnedUserId, String), (VerificationCancelInfo, Instant)>,
}

impl PendingToDeviceState {
    fn prune_cancelled(&mut self, now: Instant) {
        self.cancelled
            .retain(|_, (_, recorded_at)| now.saturating_duration_since(*recorded_at) <= CANCEL_TOMBSTONE_TTL);
    }
}

/// Per-client tracker for to-device verification requests recovered after a cold device-key cache.
#[derive(Default)]
struct PendingToDeviceVerifications {
    inner: Mutex<PendingToDeviceState>,
}

impl PendingToDeviceVerifications {
    fn begin(
        &self,
        key: (OwnedUserId, String),
    ) -> Option<UnboundedReceiver<RecoveredToDeviceEvent>> {
        let mut state = self.inner.lock().unwrap();
        state.prune_cancelled(Instant::now());
        if state.cancelled.contains_key(&key) || state.pending.contains_key(&key) {
            return None;
        }
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        state.pending.insert(key, tx);
        Some(rx)
    }

    fn record_cancel(&self, key: (OwnedUserId, String), info: VerificationCancelInfo) {
        let mut state = self.inner.lock().unwrap();
        let now = Instant::now();
        state.prune_cancelled(now);
        state.cancelled.insert(key.clone(), (info.clone(), now));
        if let Some(tx) = state.pending.get(&key) {
            let _ = tx.send(RecoveredToDeviceEvent::Cancelled(info));
        }
    }

    fn is_cancelled(&self, key: &(OwnedUserId, String)) -> bool {
        let mut state = self.inner.lock().unwrap();
        state.prune_cancelled(Instant::now());
        state.cancelled.contains_key(key)
    }

    fn has_pending(&self, key: &(OwnedUserId, String)) -> bool {
        self.inner.lock().unwrap().pending.contains_key(key)
    }

    fn deliver_event(&self, key: &(OwnedUserId, String), event: RecoveredToDeviceEvent) {
        if let Some(tx) = self.inner.lock().unwrap().pending.get(key) {
            let _ = tx.send(event);
        }
    }

    fn remove_pending(&self, key: &(OwnedUserId, String)) {
        self.inner.lock().unwrap().pending.remove(key);
    }
}

struct PendingRecoveryGuard {
    tracker: Arc<PendingToDeviceVerifications>,
    key: (OwnedUserId, String),
}

impl Drop for PendingRecoveryGuard {
    fn drop(&mut self) {
        self.tracker.remove_pending(&self.key);
    }
}

async fn send_to_device_verification_event<T: serde::Serialize>(
    client: &Client,
    recipient_user: &UserId,
    recipient_device: &DeviceId,
    event_type: ToDeviceEventType,
    content: &T,
) -> matrix_sdk::Result<()> {
    let raw = Raw::new(content)
        .map_err(matrix_sdk::Error::from)?
        .cast_unchecked();
    let mut devices = BTreeMap::new();
    devices.insert(DeviceIdOrAllDevices::DeviceId(recipient_device.to_owned()), raw);
    let mut messages = BTreeMap::new();
    messages.insert(recipient_user.to_owned(), devices);
    let request = send_event_to_device::v3::Request::new_raw(
        event_type,
        TransactionId::new(),
        messages,
    );
    client.send(request).await?;
    Ok(())
}

/// Whether a verification flow is currently in progress. See [`VerificationInProgress`].
static VERIFICATION_IN_PROGRESS: AtomicBool = AtomicBool::new(false);

/// A guard type to prevent multiple simultaneous verifications.
struct VerificationInProgress;
impl VerificationInProgress {
    /// Returns `None` if another verification flow is already in progress.
    fn start() -> Option<Self> {
        VERIFICATION_IN_PROGRESS
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
            .then_some(Self)
    }
}
impl Drop for VerificationInProgress {
    fn drop(&mut self) {
        VERIFICATION_IN_PROGRESS.store(false, Ordering::Release);
    }
}

#[derive(Clone, Debug)]
pub(crate) struct VerificationStateAction {
    pub pin: crate::matrix_context::SessionPin,
    pub state: VerificationState,
}

/// Both a session and an exact peer/transaction identify a verification UI.
/// A queued completion from an earlier request cannot complete a new modal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct VerificationScope {
    pub session: crate::matrix_context::SessionPin,
    pub peer: matrix_sdk::ruma::OwnedUserId,
    pub flow_id: String,
}
impl VerificationScope {
    fn capture(client: &Client, request: &VerificationRequest) -> Option<Self> {
        Self::capture_parts(client, request.other_user_id(), request.flow_id())
    }
    fn capture_parts(client: &Client, peer: &UserId, flow_id: &str) -> Option<Self> {
        let session = crate::matrix_context::SessionPin::capture(client)?;
        if !session.is_current() { return None; }
        Some(Self {session, peer: peer.to_owned(), flow_id: flow_id.to_owned()})
    }
    pub(crate) fn is_current(&self) -> bool { self.session.is_current() }
}
#[derive(Clone, Debug)]
pub(crate) struct ScopedVerificationAction {
    pub scope: VerificationScope,
    pub action: VerificationAction,
}
#[cfg(test)]
static TEST_ACTION_SINK: Mutex<Option<UnboundedSender<ScopedVerificationAction>>> = Mutex::new(None);

fn post_verification(scope: &VerificationScope, action: VerificationAction) {
    if !scope.is_current() {
        return;
    }
    let scoped = ScopedVerificationAction { scope: scope.clone(), action };
    #[cfg(test)]
    if let Some(sink) = TEST_ACTION_SINK.lock().unwrap().as_ref() {
        let _ = sink.send(scoped);
        return;
    }
    Cx::post_action(scoped);
}

pub fn add_verification_event_handlers_and_sync_client(client: Client) -> tokio::task::JoinHandle<()> {
    let pin = crate::matrix_context::SessionPin::capture(&client);
    let mut verification_state_subscriber = client.encryption().verification_state();
    log!("Initial verification state is {:?}", verification_state_subscriber.get());
    let verification_state_handle = crate::account_session::spawn(async move {
        while let Some(state) = verification_state_subscriber.next().await {
            log!("Received a verification state update: {state:?}");
            if let Some(pin)=&pin && pin.is_current() {Cx::post_action(VerificationStateAction {pin:pin.clone(),state});}
        }
    });

    register_verification_event_handlers(&client);

    verification_state_handle
}

fn register_verification_event_handlers(client: &Client) {
    let pending = Arc::new(PendingToDeviceVerifications::default());

    let pending_cancel = pending.clone();
    client.add_event_handler(
        move |ev: ToDeviceKeyVerificationCancelEvent| {
            let pending = pending_cancel.clone();
            async move {
                let key = (ev.sender, ev.content.transaction_id.as_str().to_owned());
                let info = VerificationCancelInfo::remote(ev.content.code, ev.content.reason);
                pending.record_cancel(key, info);
            }
        },
    );

    let pending_start = pending.clone();
    client.add_event_handler(
        move |ev: ToDeviceKeyVerificationStartEvent, client: Client| {
            let pending = pending_start.clone();
            async move {
                let key = (ev.sender.clone(), ev.content.transaction_id.as_str().to_owned());
                if !pending.has_pending(&key) {
                    return;
                }
                match client
                    .encryption()
                    .get_verification(&ev.sender, ev.content.transaction_id.as_str())
                    .await
                {
                    Some(Verification::SasV1(sas)) => {
                        pending.deliver_event(&key, RecoveredToDeviceEvent::Started(sas));
                    }
                    Some(other) => {
                        pending.deliver_event(&key, RecoveredToDeviceEvent::Unsupported(other));
                    }
                    None => {
                        log!(
                            "Received m.key.verification.start for recovered transaction {} from {} without an SDK verification object.",
                            ev.content.transaction_id,
                            ev.sender,
                        );
                    }
                }
            }
        },
    );

    let pending_request = pending.clone();
    client.add_event_handler(
        move |ev: ToDeviceKeyVerificationRequestEvent, client: Client| {
            let pending = pending_request.clone();
            async move {
                if let Some(request) = client
                    .encryption()
                    .get_verification_request(&ev.sender, &ev.content.transaction_id)
                    .await
                {
                    crate::account_session::spawn(request_verification_handler(client, request));
                    return;
                }

                // Ignore echoes of requests sent by this device itself.
                if client.user_id() == Some(ev.sender.as_ref())
                    && client.device_id() == Some(ev.content.from_device.as_ref())
                {
                    return;
                }

                let Some(expiry_delay) = verification_expiry_delay(ev.content.timestamp, now_unix_secs()) else {
                    log!(
                        "Ignoring expired or future-dated verification request {} from {}",
                        ev.content.transaction_id,
                        ev.sender,
                    );
                    return;
                };

                let key = (ev.sender.clone(), ev.content.transaction_id.as_str().to_owned());
                let Some(pending_rx) = pending.begin(key.clone()) else {
                    return;
                };
                let guard = PendingRecoveryGuard { tracker: pending.clone(), key };
                crate::account_session::spawn(recover_cold_cache_to_device_request(
                    client,
                    ev,
                    expiry_delay,
                    pending,
                    pending_rx,
                    guard,
                ));
            }
        },
    );

    client.add_event_handler(
        |ev: OriginalSyncRoomMessageEvent, client: Client| async move {
            if let MessageType::VerificationRequest(_) = &ev.content.msgtype {
                if let Some(request) = client
                    .encryption()
                    .get_verification_request(&ev.sender, &ev.event_id)
                    .await
                {
                    crate::account_session::spawn(request_verification_handler(client, request));
                    return;
                }

                if client.user_id() == Some(ev.sender.as_ref()) {
                    return;
                }
                if verification_expiry_delay(ev.origin_server_ts, now_unix_secs()).is_none() {
                    return;
                }
                // Warm the sender's device keys so a concurrent or follow-up room request can proceed.
                if let Err(e) = client.encryption().request_user_identity(&ev.sender).await {
                    log!("Failed to refresh sender keys for in-room verification request {}: {e:?}", ev.event_id);
                    return;
                }
                if verification_expiry_delay(ev.origin_server_ts, now_unix_secs()).is_none() {
                    return;
                }
                if let Some(request) = client
                    .encryption()
                    .get_verification_request(&ev.sender, &ev.event_id)
                    .await
                {
                    crate::account_session::spawn(request_verification_handler(client, request));
                }
            }
        }
    );
}

/// Keeps the UI's cache of users' verification states up to date as their identities change.
pub fn handle_user_identities_subscriber(client: Client) -> tokio::task::JoinHandle<()> {
    let session = crate::matrix_context::SessionPin::capture(&client);
    crate::account_session::spawn(async move {
        let Some(session) = session.filter(|pin| pin.is_current()) else { return };
        let Some(own_user_id) = client.user_id().map(ToOwned::to_owned) else { return };
        let identity_updates = match client.encryption().user_identities_stream().await {
            Ok(stream) => stream,
            Err(e) => {
                error!("Failed to subscribe to user identity updates: {e:?}");
                return;
            }
        };
        let mut identity_updates = std::pin::pin!(identity_updates);
        while let Some(updates) = identity_updates.next().await {
            if !session.is_current() { return; }
            if updates.new.contains_key(&own_user_id) || updates.changed.contains_key(&own_user_id) {
                enqueue_user_verification_update(session.clone(), UserVerificationUpdate::OwnIdentityChanged);
                continue;
            }
            let states: Vec<_> = updates.new.into_iter()
                .chain(updates.changed)
                .map(|(user_id, identity)| (user_id, UserVerificationState::from(&identity)))
                .collect();
            if !states.is_empty() {
                enqueue_user_verification_update(session.clone(), UserVerificationUpdate::States(states));
            }
        }
    })
}



/// Sends the members of the given room whose identities were reset to that room's timeline,
/// first right away and then again whenever that list changes.
pub async fn identity_resets_subscriber_handler(room: Room, sender: crate::timeline_updates::Sender) {
    // Identity resets only matter in encrypted rooms, and watching for them means loading every member's identity.
    if !room.latest_encryption_state().await.is_ok_and(|state| state.is_encrypted()) {
        return;
    }
    let changes = match room.subscribe_to_identity_status_changes().await {
        Ok(changes) => changes,
        Err(e) => {
            error!("Failed to subscribe to identity changes in room {}: {e:?}", room.room_id());
            return;
        }
    };
    let mut changes = std::pin::pin!(changes);
    // Each member whose identity was reset, and whether we had verified them before that.
    let mut resets: Vec<(OwnedUserId, bool)> = Vec::new();
    loop {
        let mut identity_resets = Vec::with_capacity(resets.len());
        for (user_id, was_verified) in &resets {
            let display_name = room.get_member_no_sync(user_id).await.ok().flatten()
                .and_then(|member| member.display_name().map(ToOwned::to_owned));
            identity_resets.push(IdentityReset { user_id: user_id.clone(), display_name, was_verified: *was_verified });
        }
        if sender.send(TimelineUpdate::IdentityResets(identity_resets)).is_err() {
            return;
        }
        SignalToUI::set_ui_signal();

        let Some(changes) = changes.next().await else { return };
        for change in changes {
            resets.retain(|(user_id, _)| *user_id != change.user_id);
            match change.changed_to {
                IdentityState::PinViolation => resets.push((change.user_id, false)),
                IdentityState::VerificationViolation => resets.push((change.user_id, true)),
                IdentityState::Pinned | IdentityState::Verified => { }
            }
        }
    }
}


async fn dump_devices(user_id: &UserId, client: &Client) -> String {
    let our_devices = match client.encryption().get_user_devices(user_id).await {
        Ok(d) => d,
        Err(e) => return format!("Couldn't get the list of devices for user {user_id}: {e}"),
    };
    let mut devices = String::new();
    for device in our_devices.devices() {
        let current = client.device_id().is_some_and(|id| id == device.device_id());
        let _ = writeln!(&mut devices,
            "    {:<10} {:<30} {:<}{}",
            device.device_id(),
            device.display_name().unwrap_or("(unknown name)"),
            if device.is_verified() { "✅" } else { "❌" },
            if current { " <-- this device" } else { "" },
        );
    }
    format!("Currently-known devices of user {user_id}:\n{}",
        if devices.is_empty() { "    (none)" } else { &devices },
    )
}


async fn sas_verification_handler(
    client: Client,
    sas: SasVerification,
    mut response_receiver: UnboundedReceiver<VerificationUserResponse>,
    _in_progress: VerificationInProgress,
    scope: VerificationScope,
    send_done_on_completion: bool,
) {
    log!(
        "Starting verification with {} {}",
        &sas.other_device().user_id(),
        &sas.other_device().device_id()
    );
    log!("[Pre-verification] {}", dump_devices(sas.other_device().user_id(), &client).await);

    let mut stream = sas.changes();
    // Accept the SAS verification with both default methods: emoji and decimal.
    if let Err(e) = sas.accept().await {
        log!("Error accepting SAS verification request: {:?}", e);
        post_verification(&scope, VerificationAction::RequestAcceptError(Arc::new(e)));
        return;
    }

    // Poll the modal's responses alongside the stream of verification state updates,
    // so that we can actually handle the user canceling the verification at any point.
    enum KeyConfirmation {
        NotYetAsked,
        WaitingOnUser,
        UserAnswered,
    }
    let mut key_confirmation = KeyConfirmation::NotYetAsked;
    let mut confirm_done_rx: Option<oneshot::Receiver<bool>> = None;

    loop {
        let state = tokio::select! {
            response = response_receiver.recv() => {
                match response {
                    Some(VerificationUserResponse::Accept)
                        if matches!(key_confirmation, KeyConfirmation::WaitingOnUser) =>
                    {
                        key_confirmation = KeyConfirmation::UserAnswered;
                        log!("User confirmed SAS verification keys");
                        let (done_tx, done_rx) = oneshot::channel();
                        confirm_done_rx = Some(done_rx);
                        let sas2 = sas.clone();
                        let scope=scope.clone();
                        crate::account_session::spawn(async move {
                            match sas2.confirm().await {
                                Ok(()) => {
                                    let _ = done_tx.send(true);
                                }
                                Err(e) => {
                                    log!("Failed to confirm SAS verification keys; error: {:?}", e);
                                    post_verification(&scope, VerificationAction::SasConfirmationError(Arc::new(e)));
                                    let _ = done_tx.send(false);
                                }
                            }
                        });
                    }
                    // An old or duplicate `Accept` shouldn't be treated as us confirming the keys match.
                    Some(VerificationUserResponse::Accept) => { }
                    Some(VerificationUserResponse::Mismatch) => {
                        log!("User reported that the SAS keys did not match");
                        if !sas.is_done() {
                            let _ = sas.mismatch().await;
                        }
                        return;
                    }
                    // `None` means the modal was dismissed, meaning that verification was cancelled.
                    Some(VerificationUserResponse::Cancel) | None => {
                        log!("User cancelled the SAS verification");
                        // Don't cancel a verification that already finished successfully.
                        if !sas.is_done() {
                            let _ = sas.cancel().await;
                        }
                        return;
                    }
                }
                continue;
            }
            state = stream.next() => match state {
                Some(state) => state,
                None => return,
            },
        };

        match state {
            SasState::Created { .. }
            | SasState::Started { .. } => { } // we've already passed these states

            SasState::Accepted { accepted_protocols } => post_verification(&scope,
                VerificationAction::SasAccepted(accepted_protocols)
            ),

            SasState::KeysExchanged { emojis, decimals } => match key_confirmation {
                KeyConfirmation::NotYetAsked => {
                    post_verification(&scope, VerificationAction::KeysExchanged { emojis, decimals });
                    log!("Waiting for user to confirm SAS verification keys...");
                    key_confirmation = KeyConfirmation::WaitingOnUser;
                }
                KeyConfirmation::WaitingOnUser | KeyConfirmation::UserAnswered => {
                    log!("The other side confirmed that the displayed keys matched.");
                }
            }

            SasState::Confirmed => post_verification(&scope, VerificationAction::SasConfirmed),

            SasState::Done { verified_devices, verified_identities } => {
                let device = sas.other_device();
                // Standalone SAS flows created from `m.key.verification.start` after cold-cache
                // recovery do not automatically emit `m.key.verification.done`. Wait until our
                // `sas.confirm()` finishes uploading MAC and signatures, then send `done` so the
                // requesting device can leave `WaitingForDone`.
                if send_done_on_completion && !sas.started_from_request() {
                    let confirm_ok = match confirm_done_rx.take() {
                        Some(rx) => rx.await.unwrap_or(false),
                        None => true,
                    };
                    if confirm_ok {
                        let done_content = ToDeviceKeyVerificationDoneEventContent::new(
                            scope.flow_id.clone().into(),
                        );
                        if let Err(e) = send_to_device_verification_event(
                            &client,
                            device.user_id(),
                            device.device_id(),
                            ToDeviceEventType::KeyVerificationDone,
                            &done_content,
                        ).await {
                            log!("Failed to send m.key.verification.done for recovered flow {}: {e:?}", scope.flow_id);
                        }
                    }
                }
                log!("SAS verification done.
                    Devices: {verified_devices:?}
                    Identities: {verified_identities:?}",
                );
                log!(
                    "Successfully verified device {} {} {:?}",
                    device.user_id(),
                    device.device_id(),
                    device.local_trust_state()
                );
                log!("[Post-verification] {}", dump_devices(sas.other_device().user_id(), &client).await);
                // We go ahead and send the RequestCompleted action here,
                // because it is not guaranteed that the VerificationRequestState stream loop
                // will receive an update an enter the `Done` state.
                post_verification(&scope, VerificationAction::RequestCompleted);
                break;
            }
            SasState::Cancelled(cancel_info) => {
                log!("SAS verification has been cancelled, reason: {}", cancel_info.reason());
                // We go ahead and send the RequestCancelled action here,
                // because it is not guaranteed that the VerificationRequestState stream loop
                // will receive an update an enter the `Cancelled` state.
                post_verification(&scope, VerificationAction::RequestCancelled(cancel_info.into()));
                break;
            }
        }
    }
}

async fn recover_cold_cache_to_device_request(
    client: Client,
    ev: ToDeviceKeyVerificationRequestEvent,
    expiry_delay: Duration,
    pending: Arc<PendingToDeviceVerifications>,
    mut pending_rx: UnboundedReceiver<RecoveredToDeviceEvent>,
    guard: PendingRecoveryGuard,
) {
    let key = (ev.sender.clone(), ev.content.transaction_id.as_str().to_owned());
    let mut early_event: Option<RecoveredToDeviceEvent> = None;

    {
        let encryption = client.encryption();
        let key_query = encryption.request_user_identity(&ev.sender);
        tokio::pin!(key_query);
        let expiry_sleep = tokio::time::sleep(expiry_delay);
        tokio::pin!(expiry_sleep);

        let query_ok = loop {
            tokio::select! {
                res = &mut key_query => match res {
                    Ok(_) => break true,
                    Err(e) => {
                        log!(
                            "Failed to fetch device keys for verification request {} from {}: {e:?}",
                            ev.content.transaction_id,
                            ev.sender,
                        );
                        break false;
                    }
                },
                evt = pending_rx.recv() => match evt {
                    Some(RecoveredToDeviceEvent::Cancelled(_)) | None => {
                        log!(
                            "Suppressing verification prompt for {} from {}: cancelled while fetching keys.",
                            ev.content.transaction_id,
                            ev.sender,
                        );
                        return;
                    }
                    Some(other) => {
                        early_event = Some(other);
                    }
                },
                _ = &mut expiry_sleep => {
                    log!(
                        "Suppressing verification prompt for {} from {}: expired while fetching keys.",
                        ev.content.transaction_id,
                        ev.sender,
                    );
                    return;
                }
            }
        };
        if !query_ok {
            return;
        }
    }

    if pending.is_cancelled(&key) {
        return;
    }
    let Some(remaining) = verification_expiry_delay(ev.content.timestamp, now_unix_secs()) else {
        return;
    };

    // If the SDK already holds the request object now, hand off to the standard handler.
    if let Some(request) = client
        .encryption()
        .get_verification_request(&ev.sender, &ev.content.transaction_id)
        .await
    {
        drop(guard);
        request_verification_handler(client, request).await;
        return;
    }

    // Only prompt once the sending device's keys are actually cached in the local store.
    match client
        .encryption()
        .get_device(&ev.sender, &ev.content.from_device)
        .await
    {
        Ok(Some(_)) => {}
        Ok(None) => {
            log!(
                "Device {} of {} still missing after key query; skipping verification request {}.",
                ev.content.from_device,
                ev.sender,
                ev.content.transaction_id,
            );
            return;
        }
        Err(e) => {
            log!(
                "Failed to read cached device {} of {} after key query: {e:?}",
                ev.content.from_device,
                ev.sender,
            );
            return;
        }
    }

    recovered_to_device_request_handler(client, ev, remaining, early_event, pending_rx, guard).await;
}

async fn recovered_to_device_request_handler(
    client: Client,
    ev: ToDeviceKeyVerificationRequestEvent,
    remaining: Duration,
    early_event: Option<RecoveredToDeviceEvent>,
    mut pending_rx: UnboundedReceiver<RecoveredToDeviceEvent>,
    guard: PendingRecoveryGuard,
) {
    let Some(own_device_id) = client.device_id().map(ToOwned::to_owned) else {
        return;
    };
    let Some(in_progress) = VerificationInProgress::start() else {
        log!("Declining recovered verification request: another verification is already in progress.");
        let cancel = ToDeviceKeyVerificationCancelEventContent::new(
            ev.content.transaction_id.clone(),
            "User cancelled".to_owned(),
            CancelCode::User,
        );
        let _ = send_to_device_verification_event(
            &client,
            &ev.sender,
            &ev.content.from_device,
            ToDeviceEventType::KeyVerificationCancel,
            &cancel,
        )
        .await;
        return;
    };
    let Some(scope) = VerificationScope::capture_parts(
        &client,
        &ev.sender,
        ev.content.transaction_id.as_str(),
    ) else {
        return;
    };

    let is_self_verification = client.user_id() == Some(ev.sender.as_ref());
    let (sender, mut response_receiver) =
        tokio::sync::mpsc::unbounded_channel::<VerificationUserResponse>();
    post_verification(
        &scope,
        VerificationAction::RequestReceived(VerificationRequestActionState {
            scope: scope.clone(),
            other_user_id: ev.sender.clone(),
            is_self_verification,
            we_started: false,
            local_recovery: None,
            response_sender: Some(sender),
        }),
    );

    let mut accepted = false;
    let mut early_sas = None;
    if let Some(evt) = early_event {
        match evt {
            RecoveredToDeviceEvent::Cancelled(info) => {
                post_verification(&scope, VerificationAction::RequestCancelled(info));
                return;
            }
            RecoveredToDeviceEvent::Started(sas) => early_sas = Some(sas),
            RecoveredToDeviceEvent::Unsupported(unsupported) => {
                post_verification(
                    &scope,
                    VerificationAction::RequestTransitionedToUnsupportedMethod(unsupported),
                );
                return;
            }
        }
    }

    let expiry_sleep = tokio::time::sleep(remaining);
    tokio::pin!(expiry_sleep);

    let sas = loop {
        tokio::select! {
            response = response_receiver.recv() => match response {
                Some(VerificationUserResponse::Accept) if !accepted => {
                    if verification_expiry_delay(ev.content.timestamp, now_unix_secs()).is_none() {
                        let cancel = ToDeviceKeyVerificationCancelEventContent::new(
                            ev.content.transaction_id.clone(),
                            "The verification process timed out.".to_owned(),
                            CancelCode::Timeout,
                        );
                        let _ = send_to_device_verification_event(
                            &client,
                            &ev.sender,
                            &ev.content.from_device,
                            ToDeviceEventType::KeyVerificationCancel,
                            &cancel,
                        )
                        .await;
                        post_verification(
                            &scope,
                            VerificationAction::RequestCancelled(VerificationCancelInfo::local(
                                CancelCode::Timeout,
                                "The verification process timed out.",
                            )),
                        );
                        return;
                    }
                    let ready = ToDeviceKeyVerificationReadyEventContent::new(
                        own_device_id.clone(),
                        vec![VerificationMethod::SasV1],
                        ev.content.transaction_id.clone(),
                    );
                    match send_to_device_verification_event(
                        &client,
                        &ev.sender,
                        &ev.content.from_device,
                        ToDeviceEventType::KeyVerificationReady,
                        &ready,
                    )
                    .await
                    {
                        Ok(()) => {
                            accepted = true;
                            post_verification(&scope, VerificationAction::RequestAccepted);
                            if let Some(sas) = early_sas.take() {
                                break sas;
                            }
                        }
                        Err(e) => {
                            post_verification(&scope, VerificationAction::RequestAcceptError(Arc::new(e)));
                            return;
                        }
                    }
                }
                Some(VerificationUserResponse::Accept) => {}
                Some(VerificationUserResponse::Cancel | VerificationUserResponse::Mismatch) | None => {
                    log!("User cancelled the recovered verification request.");
                    let cancel = ToDeviceKeyVerificationCancelEventContent::new(
                        ev.content.transaction_id.clone(),
                        "User cancelled".to_owned(),
                        CancelCode::User,
                    );
                    if let Err(e) = send_to_device_verification_event(
                        &client,
                        &ev.sender,
                        &ev.content.from_device,
                        ToDeviceEventType::KeyVerificationCancel,
                        &cancel,
                    )
                    .await
                    {
                        post_verification(&scope, VerificationAction::RequestCancelError(Arc::new(e)));
                    }
                    return;
                }
            },
            evt = pending_rx.recv() => match evt {
                Some(RecoveredToDeviceEvent::Cancelled(info)) => {
                    log!("Recovered verification request was cancelled, reason: {}", info.reason());
                    post_verification(&scope, VerificationAction::RequestCancelled(info));
                    return;
                }
                Some(RecoveredToDeviceEvent::Started(sas)) => {
                    log!("Recovered verification request transitioned to SAS V1.");
                    if accepted {
                        break sas;
                    }
                    early_sas = Some(sas);
                }
                Some(RecoveredToDeviceEvent::Unsupported(unsupported)) => {
                    log!("Recovered verification request transitioned to unsupported method: {:?}", unsupported);
                    post_verification(
                        &scope,
                        VerificationAction::RequestTransitionedToUnsupportedMethod(unsupported),
                    );
                    return;
                }
                None => return,
            },
            _ = &mut expiry_sleep => {
                log!("Recovered verification request {} timed out.", ev.content.transaction_id);
                let cancel = ToDeviceKeyVerificationCancelEventContent::new(
                    ev.content.transaction_id.clone(),
                    "The verification process timed out.".to_owned(),
                    CancelCode::Timeout,
                );
                let _ = send_to_device_verification_event(
                    &client,
                    &ev.sender,
                    &ev.content.from_device,
                    ToDeviceEventType::KeyVerificationCancel,
                    &cancel,
                )
                .await;
                post_verification(
                    &scope,
                    VerificationAction::RequestCancelled(VerificationCancelInfo::local(
                        CancelCode::Timeout,
                        "The verification process timed out.",
                    )),
                );
                return;
            }
        }
    };

    drop(guard);
    sas_verification_handler(client, sas, response_receiver, in_progress, scope, true).await;
}

async fn request_verification_handler(client: Client, request: VerificationRequest) {
    // A self-verification request we just sent can get delivered to us via homeserver sync,
    // so we must ignore that instead of treating it as a new request.
    if request.we_started() {
        return;
    }
    let mut stream = request.changes();
    let state = request.state();
    log!("Received a verification request; {state:?}, room {:?}", request.room_id());
    if matches!(state, VerificationRequestState::Cancelled(_) | VerificationRequestState::Done) {
        return;
    }
    let Some(in_progress) = VerificationInProgress::start() else {
        log!("Declining verification request: another verification is already in progress.");
        let _ = request.cancel().await;
        return;
    };
    let Some(scope)=VerificationScope::capture(&client,&request) else {return;};
    let (sender, mut response_receiver) = tokio::sync::mpsc::unbounded_channel::<VerificationUserResponse>();
    post_verification(&scope,
        VerificationAction::RequestReceived(
            VerificationRequestActionState::from_request(scope.clone(), &request, sender, None)
        )
    );

    let mut accepted = false;
    // If the other side starts SAS before the user clicks Yes,
    // that's fine, we just wait til they click Yes locally
    let mut early_sas = None;
    let sas = loop {
        tokio::select! {
            response = response_receiver.recv() => match response {
                Some(VerificationUserResponse::Accept) if !accepted => {
                    // We currently only support SAS verification.
                    match request.accept_with_methods(vec![VerificationMethod::SasV1]).await {
                        Ok(()) => {
                            accepted = true;
                            post_verification(&scope, VerificationAction::RequestAccepted);
                            if let Some(sas) = early_sas.take() {
                                break sas;
                            }
                        }
                        Err(e) => {
                            post_verification(&scope, VerificationAction::RequestAcceptError(Arc::new(e)));
                            return;
                        }
                    }
                }
                Some(VerificationUserResponse::Accept) => { }
                // `None` means the modal went away, which we treat as a cancel too.
                Some(VerificationUserResponse::Cancel | VerificationUserResponse::Mismatch) | None => {
                    log!("User cancelled the verification request.");
                    if let Err(e) = request.cancel().await {
                        post_verification(&scope, VerificationAction::RequestCancelError(Arc::new(e)));
                    }
                    return;
                }
            },
            state = stream.next() => {
                let Some(state) = state else { return };
                match state {
                    VerificationRequestState::Created { .. }
                    | VerificationRequestState::Requested { .. }
                    | VerificationRequestState::Ready { .. } => { }
                    VerificationRequestState::Transitioned { verification } => match verification {
                        // We only support SAS verification.
                        Verification::SasV1(sas) => {
                            log!("Verification request transitioned to SAS V1.");
                            if accepted {
                                break sas;
                            }
                            early_sas = Some(sas);
                        }
                        unsupported => {
                            log!("Verification request transitioned to unsupported method: {:?}", unsupported);
                            post_verification(&scope, VerificationAction::RequestTransitionedToUnsupportedMethod(unsupported));
                            return;
                        }
                    }
                    VerificationRequestState::Cancelled(info) => {
                        log!("Verification request was cancelled, reason: {}", info.reason());
                        post_verification(&scope, VerificationAction::RequestCancelled(info.into()));
                        return;
                    }
                    VerificationRequestState::Done => {
                        log!("Verification request is done!");
                        post_verification(&scope, VerificationAction::RequestCompleted);
                        return;
                    }
                }
            }
        }
    };

    sas_verification_handler(client, sas, response_receiver, in_progress, scope, false).await;
}


/// Sends a self-verification request to the user's other logged-in sessions,
/// or opens a local recovery/reset prompt when no other active session can verify this device.
pub async fn request_self_verification_handler(client: Client) {
    let Some(user_id) = client.user_id() else {
        enqueue_popup_notification("Can't verify this device: you are not logged in.", PopupKind::Error, Some(5.0));
        return;
    };

    // Get a fresh copy of the user's device list, don't rely on a cached one
    let identity = match client.encryption().request_user_identity(user_id).await {
        Ok(Some(identity)) => identity,
        Ok(None) => {
            enqueue_popup_notification(
                "No cross-signing identity exists yet. Open Settings → Account → Encryption and recovery to set up recovery protection on this device.",
                PopupKind::Error,
                Some(8.0),
            );
            return;
        }
        Err(e) => {
            error!("Failed to get own user identity for self-verification: {e:?}");
            enqueue_popup_notification(crate::i18n::format("Couldn't start verification: {e}", &[("e", e.to_string())]), PopupKind::Error, Some(6.0));
            return;
        }
    };

    let recovery_configured = crate::settings::crypto_settings::has_recovery_key(&client).await;

    // Check whether another logged-in session can verify this device.
    let mut single_session = false;
    match client.encryption().get_user_devices(user_id).await {
        Ok(devices) => {
            let mut other_devices = devices.devices()
                .filter(|d| Some(d.device_id()) != client.device_id() && !d.is_dehydrated())
                .peekable();
            if other_devices.peek().is_none() {
                single_session = true;
            } else if !other_devices.any(|d| d.is_cross_signed_by_owner()) {
                enqueue_popup_notification(
                    "You don't have any other devices/sessions with cross-signing keys. \
                    Verification might succeed, but this device will stay unverified.\n\n\
                    Use your recovery key on this device or unlock another session, then try again.",
                    PopupKind::Warning,
                    Some(20.0),
                );
            }
        }
        Err(e) => error!("Couldn't list our own devices before self-verification: {e:?}"),
    }

    let local_recovery = LocalRecoveryOptions {
        recovery_configured,
        single_session,
        can_reset_identity: true,
    };

    if single_session {
        let Some(scope) = VerificationScope::capture_parts(&client, user_id, "local-recovery-prompt") else {
            return;
        };
        post_verification(
            &scope,
            VerificationAction::RequestReceived(VerificationRequestActionState::local_recovery_prompt(
                scope.clone(),
                user_id.to_owned(),
                local_recovery,
            )),
        );
        return;
    }

    outgoing_verification_request_handler(client, identity, Some(local_recovery)).await;
}


/// Sends a verification request to another user in our DM room with them,
/// which the SDK creates (or re-invites them to) if needed.
pub async fn request_user_verification_handler(client: Client, user_id: OwnedUserId) {
    // Only a device with our user-signing key can sign (verify) another user's identity.
    if !client.encryption().cross_signing_status().await.is_some_and(|status| status.has_user_signing) {
        enqueue_popup_notification(
            crate::i18n::tr("You need to verify this device before you can verify other users.\n\nYou can verify it in Settings."),
            PopupKind::Error,
            Some(8.0),
        );
        return;
    }

    // Get a fresh copy of their identity, don't rely on a cached one
    let identity = match client.encryption().request_user_identity(&user_id).await {
        Ok(Some(identity)) => identity,
        Ok(None) => {
            enqueue_popup_notification(
                crate::i18n::format("Can't verify {user_id} yet, since they haven't set up cross-signing.", &[("user_id", user_id.to_string())]),
                PopupKind::Error,
                Some(8.0),
            );
            return;
        }
        Err(e) => {
            error!("Failed to get the identity of {user_id} for verification: {e:?}");
            enqueue_popup_notification(crate::i18n::format("Couldn't start verification: {e}", &[("e", e.to_string())]), PopupKind::Error, Some(6.0));
            return;
        }
    };

    outgoing_verification_request_handler(client, identity, None).await;
}


/// Sends a verification request to the given identity, then runs that verification flow.
async fn outgoing_verification_request_handler(
    client: Client,
    identity: UserIdentity,
    local_recovery: Option<LocalRecoveryOptions>,
) {
    // Now we try to start the verification flow.
    let Some(in_progress) = VerificationInProgress::start() else {
        enqueue_popup_notification(
            "A verification request is already in progress. Finish or cancel it first.",
            PopupKind::Error,
            Some(6.0),
        );
        return;
    };

    let request = match identity.request_verification_with_methods(vec![VerificationMethod::SasV1]).await {
        Ok(request) => request,
        Err(e) => {
            error!("Failed to send verification request to {}: {e:?}", identity.user_id());
            enqueue_popup_notification(format!("Couldn't send verification request: {e}"), PopupKind::Error, Some(6.0));
            return;
        }
    };
    log!("Sent verification request to {}, flow ID: {}", identity.user_id(), request.flow_id());

    // we use the same verification modal as we do for incoming requests.
    let Some(scope)=VerificationScope::capture(&client,&request) else {return;};
    let (sender, mut response_receiver) = tokio::sync::mpsc::unbounded_channel::<VerificationUserResponse>();
    post_verification(&scope, VerificationAction::RequestReceived(
        VerificationRequestActionState::from_request(scope.clone(), &request, sender, local_recovery)
    ));

    // Wait for another session to respond, then start SAS verification.
    let mut stream = request.changes();
    let sas = loop {
        // Use `select` so we can receive a cancel request from the modal
        tokio::select! {
            // The user cancelled from the modal while we were waiting on another session.
            response = response_receiver.recv() => {
                if !matches!(response, Some(VerificationUserResponse::Accept)) {
                    let _ = request.cancel().await;
                    return;
                }
            }
            state = stream.next() => {
                let Some(state) = state else { return };
                match state {
                    VerificationRequestState::Created { .. }
                    | VerificationRequestState::Requested { .. } => { }
                    // Another session accepted, so we can now start SAS
                    VerificationRequestState::Ready { .. } => match request.start_sas().await {
                        Ok(Some(sas)) => break sas,
                        // If the other side already started SAS, handle it in the `Transitioned` state below.
                        Ok(None) => { }
                        Err(e) => {
                            post_verification(&scope, VerificationAction::RequestAcceptError(Arc::new(e)));
                            return;
                        }
                    }
                    VerificationRequestState::Transitioned { verification } => match verification {
                        Verification::SasV1(sas) => break sas,
                        unsupported => {
                            post_verification(&scope, VerificationAction::RequestTransitionedToUnsupportedMethod(unsupported));
                            return;
                        }
                    }
                    VerificationRequestState::Cancelled(info) => {
                        post_verification(&scope, VerificationAction::RequestCancelled(info.into()));
                        return;
                    }
                    VerificationRequestState::Done => {
                        post_verification(&scope, VerificationAction::RequestCompleted);
                        return;
                    }
                }
            }
        }
    };

    sas_verification_handler(client, sas, response_receiver, in_progress, scope, false).await;
}


/// Actions related to verification that should be handled by the top-level app context.
#[derive(Clone, Debug)]
pub enum VerificationAction {
    /// Informs the main UI thread that a verification request has been received.
    RequestReceived(VerificationRequestActionState),
    /// Informs the main UI thread that a verification request was cancelled successfully.
    RequestCancelled(VerificationCancelInfo),
    /// Informs the main UI thread that a verification request was accepted successfully.
    /// This is effectively just a status update for the sake of user awareness;
    /// the user doesn't need to do anything to respond to this, but rather only needs
    /// to wait for the verification to proceed to the next step.
    RequestAccepted,
    /// Informs the main UI thread that an error occurred while accepting a verification request.
    RequestAcceptError(Arc<matrix_sdk::Error>),
    /// Informs the main UI thread that an error occurred while cancelling a verification request.
    RequestCancelError(Arc<matrix_sdk::Error>),
    /// Informs the main UI thread that a verification request transitioned to an unsupported method.
    RequestTransitionedToUnsupportedMethod(Verification),
    /// Informs the main UI thread that the given SAS verification protocols
    /// have been accepted by both sides.
    /// This is effectively just a status update for the sake of user awareness;
    /// the user doesn't need to do anything to respond to this, but rather only needs
    /// to wait for the verification to proceed to the next step, i.e., KeysExchanged.
    SasAccepted(AcceptedProtocols),
    /// Informs the main UI thread that the SAS verification has exchanged keys with the other side.
    /// The UI should display the given keys to the user for interactive confirmation.
    KeysExchanged {
        emojis: Option<EmojiShortAuthString>,
        decimals: (u16, u16, u16),
    },
    /// Informs the main UI thread that SAS verification keys have been confirmed by the current user,
    /// and that we're just waiting for the other side to confirm too.
    SasConfirmed,
    /// Informs the main UI thread that an error occurred while confirming SAS verification keys.
    SasConfirmationError(Arc<matrix_sdk::Error>),
    /// Informs the main UI thread that a verification request has been fully completed.
    RequestCompleted,
}

/// Local recovery and identity reset options offered in a self-verification prompt.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LocalRecoveryOptions {
    /// Whether the account has secret-storage recovery configured.
    pub recovery_configured: bool,
    /// Whether this session is the only logged-in device on the account.
    pub single_session: bool,
    /// Whether an existing encryption identity exists and can be reset if keys are lost.
    pub can_reset_identity: bool,
}

/// The state included in a verification request action.
///
/// This is passed from the background async task to the main UI thread,
/// where it is extracted from the `VerificationAction` and then stored
/// in the `VerificationModal` widget.
#[derive(Clone, Debug)]
pub struct VerificationRequestActionState {
    pub(crate) scope: VerificationScope,
    pub(crate) other_user_id: OwnedUserId,
    pub(crate) is_self_verification: bool,
    pub(crate) we_started: bool,
    pub(crate) local_recovery: Option<LocalRecoveryOptions>,
    pub response_sender: Option<UnboundedSender<VerificationUserResponse>>,
}

impl VerificationRequestActionState {
    fn from_request(
        scope: VerificationScope,
        request: &VerificationRequest,
        response_sender: UnboundedSender<VerificationUserResponse>,
        local_recovery: Option<LocalRecoveryOptions>,
    ) -> Self {
        Self {
            scope,
            other_user_id: request.other_user_id().to_owned(),
            is_self_verification: request.is_self_verification(),
            we_started: request.we_started(),
            local_recovery,
            response_sender: Some(response_sender),
        }
    }

    pub(crate) fn local_recovery_prompt(
        scope: VerificationScope,
        own_user_id: OwnedUserId,
        local_recovery: LocalRecoveryOptions,
    ) -> Self {
        Self {
            scope,
            other_user_id: own_user_id,
            is_self_verification: true,
            we_started: true,
            local_recovery: Some(local_recovery),
            response_sender: None,
        }
    }

    pub fn other_user_id(&self) -> &UserId {
        &self.other_user_id
    }

    pub fn is_self_verification(&self) -> bool {
        self.is_self_verification
    }

    pub fn we_started(&self) -> bool {
        self.we_started
    }

    pub fn local_recovery(&self) -> Option<LocalRecoveryOptions> {
        self.local_recovery
    }
}

/// Responses that the user can make to a verification request,
/// which are then sent from the main UI thread to the background async task
/// that originally received the verification request.
pub enum VerificationUserResponse {
    Accept,
    Cancel,
    Mismatch,
}
