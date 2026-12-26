//! Account-scoped meeting workflow. Native callbacks and HTTP tasks never
//! borrow widgets. Only the UI event loop changes the meeting surface.
pub use super::desktop_screen_capture::{NativeCaptureTarget, TargetKind, screen_share_sources};
use super::{
    desktop_screen_capture,
    call_window::{self, CallWindowAction, CallWindowHostRef, CallWindowHostWidgetRefExt},
    navigation_tab_bar::{NavigationBarAction, SelectedTab},
    room_call_banner::{DEFAULT_FALLBACK_CALL_BASE, read_room_msc3401_state},
    room_screen::call_link,
};
use crate::{
    account_session,
    app::AppState,
    i18n::tr,
    sliding_sync::get_client,
    shared::popup_list::{enqueue_popup_notification, PopupKind},
};
use hagency_meet_proto::{
    ClientSignalMsg as Signal, CreateMeetingRequest, GuestJoinPolicy,
    HostControlCommand as Control, InviteLocale, JoinGuestRequest, JoinMeetingRequest,
    JoinMeetingOutcome, MATRIX_MEETING_INVITE_EVENT, MatrixMeetingInviteContent, MediaTrackKind,
    MeetingCode, MeetingInfo, ParticipantRole, ParticipantSummary, ServerSignalMsg,
    VideoQualityLayer, format_invite_text, parse_invite_from_text,
};
use hagency_meet_ui::{
    DeviceKind, MeetUiAction, MeetingHubView, MeetingMiniPipView, MeetingSecurity,
    MeetingStageView, PreJoinLobbyView,
};
use hagency_rtc::{
    DecodedVideoFrame, MeetApiClient, PlatformMediaBackend, RtcClientEvent, RtcSessionController,
    media::{MediaBridge, VideoAccessUnit},
};
use makepad_widgets::*;
use matrix_sdk::{Client, ruma::OwnedRoomId};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

const DESKTOP: bool = cfg!(any(
    target_os = "macos",
    target_os = "windows",
    all(target_os = "linux", not(target_env = "ohos"))
));
static EXTERNAL: Mutex<Option<Intent>> = Mutex::new(None);

/// Accept a cold or warm launch. A link selects a code, never the server to
/// which a Matrix identity is disclosed. Always ask the user before joining.
pub fn enqueue_external_meet_link(raw_url_or_code: &str) {
    if let Some(intent) = Intent::parse(raw_url_or_code) {
        *EXTERNAL.lock().unwrap_or_else(|e| e.into_inner()) = Some(intent);
        SignalToUI::set_ui_signal();
    }
}

pub(super) fn timeline_invite(
    event: &matrix_sdk_ui::timeline::EventTimelineItem,
) -> Option<MatrixMeetingInviteContent> {
    if event.content().is_redacted() {
        return None;
    }
    parse_timeline_invite(event.original_json()?.json().get())
}

fn parse_timeline_invite(raw: &str) -> Option<MatrixMeetingInviteContent> {
    if !raw.contains(MATRIX_MEETING_INVITE_EVENT) {
        return None;
    }
    let json: serde_json::Value = serde_json::from_str(raw).ok()?;
    match json.get("type")?.as_str()? {
        MATRIX_MEETING_INVITE_EVENT => MatrixMeetingInviteContent::parse(raw),
        "m.room.message" if json["content"]["msgtype"] == "m.text" => {
            MatrixMeetingInviteContent::parse(
                &json["content"]
                    .get(MATRIX_MEETING_INVITE_EVENT)?
                    .to_string(),
            )
        }
        _ => None,
    }
}

// The SDK's default timeline filter drops unknown message-like types.
// Keep the canonical event for interoperating clients and reference it from
// a visible text message with a credential-free notification body.
fn invite_fallback(content: &MatrixMeetingInviteContent, event_id: &str) -> serde_json::Value {
    serde_json::json!({
        "msgtype": "m.text", "body": content.body,
        (MATRIX_MEETING_INVITE_EVENT): content,
        "m.relates_to": {"rel_type":"m.reference", "event_id":event_id}
    })
}

#[derive(Clone, Default)]
struct Intent {
    code: String,
    pass: Option<String>,
    token: Option<String>,
    room: Option<(OwnedRoomId, String)>,
    screen: bool,
    video: bool,
    base: String,
    created: Option<MeetingInfo>,
}
impl Intent {
    fn parse(raw: &str) -> Option<Self> {
        let parsed = parse_invite_from_text(raw.trim());
        let code = parsed
            .meeting_code
            .or_else(|| MeetingCode::parse(raw.trim()).ok())?;
        Some(Self {
            code: code.digits().into(),
            pass: parsed.passcode,
            token: parsed.pwd_token,
            ..Default::default()
        })
    }
    fn from_info(info: MeetingInfo) -> Self {
        Self {
            code: info.meeting_code.clone(),
            pass: info.passcode.clone(),
            token: info.pwd_token.clone(),
            created: Some(info),
            ..Default::default()
        }
    }
}

fn host(ui: &WidgetRef, cx: &mut Cx) -> CallWindowHostRef {
    ui.widget(cx, ids!(call_window_host)).as_call_window_host()
}
fn notice(message: &'static str, kind: PopupKind) {
    enqueue_popup_notification(tr(message), kind, Some(5.));
}
#[cfg(target_os = "macos")]
pub(super) fn screen_permission_notice() {
    notice(
        "Grant Screen Recording permission in macOS System Settings to share your full desktop; sharing Hagency window meanwhile.",
        PopupKind::Warning,
    );
}
fn failed() {
    notice(
        "Meeting unavailable. Check the meeting number and connection.",
        PopupKind::Error,
    );
}

fn display_name() -> String {
    crate::sliding_sync::current_user_id()
        .map(|u| u.localpart().to_owned())
        .unwrap_or_else(|| tr("Guest").to_owned())
}

async fn server(client: Option<&Client>) -> String {
    if let Some(base) = call_link::override_base() {
        return base;
    }
    if let Some(client) = client
        && let Some(base) = call_link::fetch_well_known_call_base(client).await
    {
        return base;
    }
    DEFAULT_FALLBACK_CALL_BASE.to_owned()
}

async fn openid(client: Option<&Client>, base: &str) -> Option<(String, String)> {
    // LAN testing is guest-only. Never transmit a real OpenID token over HTTP.
    if !base.starts_with("https://") {
        return None;
    }
    let response = client?.account().request_openid_token().await.ok()?;
    Some((
        response.access_token,
        response.matrix_server_name.to_string(),
    ))
}

// MeetApiClient reports "HTTP <status> <reason> <code>". Match the
// status and trailing server code separately, never a substring of a URL.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ApiFailure {
    Passcode,
    Unauthorized,
    Other,
}

impl ApiFailure {
    fn classify(error: &str) -> Self {
        let Some(status) = error.strip_prefix("HTTP ") else {
            return Self::Other;
        };
        if status.ends_with(" invalid_passcode") {
            Self::Passcode
        } else if status.split_ascii_whitespace().next() == Some("401") {
            Self::Unauthorized
        } else {
            Self::Other
        }
    }
}

async fn join(intent: Intent, name: String) -> Result<JoinMeetingOutcome, String> {
    let api = MeetApiClient::new(&intent.base)?;
    let client = get_client();
    let (openid_access_token, matrix_server_name) =
        openid(client.as_ref(), &intent.base).await.unzip();
    join_with_credentials(
        &api,
        &intent.code,
        JoinMeetingRequest {
            display_name: name,
            openid_access_token,
            matrix_server_name,
            passcode: intent.pass,
            pwd_token: intent.token,
            device_id: client.and_then(|c| c.device_id().map(|d| d.as_str().to_owned())),
        },
    )
    .await
}

async fn join_with_credentials(
    api: &MeetApiClient,
    code: &str,
    request: JoinMeetingRequest,
) -> Result<JoinMeetingOutcome, String> {
    if request.openid_access_token.is_some() {
        let result = api.join_as_matrix_user(code, &request).await;
        let has_invite = [request.passcode.as_deref(), request.pwd_token.as_deref()]
            .into_iter()
            .flatten()
            .any(|s| !s.trim().is_empty());
        if !has_invite
            || !matches!(&result, Err(e) if ApiFailure::classify(e) == ApiFailure::Unauthorized)
        {
            return result;
        }
    }
    // Rebuild the guest body so no OpenID token, server or device ID crosses over.
    api.join_as_guest(
        code,
        &JoinGuestRequest {
            display_name: request.display_name,
            passcode: request.passcode,
            pwd_token: request.pwd_token,
        },
    )
    .await
}

fn invitation(info: &MeetingInfo) -> String {
    format!(
        "{}\n\n{}",
        format_invite_text(info, InviteLocale::ZhCn),
        format_invite_text(info, InviteLocale::EnUs)
    )
}

fn share(cx: &mut Cx, meeting: &MeetingInfo, room_id: Option<OwnedRoomId>) {
    let text = invitation(meeting);
    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    let copied = arboard::Clipboard::new()
        .and_then(|mut board| board.set_text(text.clone()))
        .is_ok();
    #[cfg(not(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    )))]
    let copied = false;
    if !copied {
        cx.copy_to_clipboard(&text);
    }
    notice(
        "Meeting invitation copied to clipboard.",
        PopupKind::Success,
    );
    let Some(id) = room_id else {
        return;
    };
    let Some(room) = get_client().and_then(|c| c.get_room(&id)) else {
        notice("Meeting invitation could not be sent", PopupKind::Error);
        return;
    };
    let Some(content) = MatrixMeetingInviteContent::from_meeting(meeting) else {
        notice("Meeting invitation could not be sent", PopupKind::Error);
        return;
    };
    let epoch = account_session::epoch();
    account_session::spawn(async move {
        if epoch != account_session::epoch() {
            return;
        }
        let sent = match room
            .send_raw(MATRIX_MEETING_INVITE_EVENT, serde_json::json!(content))
            .await
        {
            Ok(response) if epoch == account_session::epoch() => room
                .send_raw(
                    "m.room.message",
                    invite_fallback(&content, response.response.event_id.as_str()),
                )
                .await
                .is_ok(),
            _ => false,
        };
        if !sent && epoch == account_session::epoch() {
            notice("Meeting invitation could not be sent", PopupKind::Error);
            SignalToUI::set_ui_signal();
        }
    });
}

enum Reply {
    Lobby(Intent, String),
    Scheduled(MeetingInfo, bool, Option<OwnedRoomId>),
    Joined(JoinMeetingOutcome, Option<Intent>),
    List(String, Vec<MeetingInfo>),
}
struct Job {
    epoch: u64,
    rx: oneshot::Receiver<Result<Reply, String>>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Job {
    fn spawn(f: impl std::future::Future<Output = Result<Reply, String>> + Send + 'static) -> Self {
        let epoch = account_session::epoch();
        let (tx, rx) = oneshot::channel();
        let task = account_session::spawn(async move {
            let value = f.await;
            if tx.send(value).is_ok() {
                SignalToUI::set_ui_signal();
            }
        });
        Self { epoch, rx, task }
    }
    fn take(slot: &mut Option<Self>) -> Option<Result<Reply, String>> {
        let job = slot.as_mut()?;
        if job.epoch != account_session::epoch() {
            *slot = None;
            return None;
        }
        let value = match job.rx.try_recv() {
            Ok(result) => Some(result),
            Err(oneshot::error::TryRecvError::Empty) => return None,
            Err(oneshot::error::TryRecvError::Closed) => None,
        };
        *slot = None;
        value
    }
}

async fn preview(mut intent: Intent) -> Result<Reply, String> {
    if intent.base.is_empty() {
        intent.base = server(get_client().as_ref()).await;
    }
    let preview = MeetApiClient::new(&intent.base)?
        .preview_meeting(&intent.code)
        .await?;
    Ok(Reply::Lobby(intent, preview.title))
}

struct Create {
    title: String,
    policy: GuestJoinPolicy,
    pmi: bool,
    pass: Option<String>,
    when: Option<(i64, u32)>,
    room: Option<OwnedRoomId>,
    share: bool,
    video: bool,
    direct_join: bool,
}
impl Create {
    fn quick(name: &str, pmi: bool, video: bool) -> Self {
        let title = format!("{name}{}", tr("'s Quick Meeting"));
        Self {
            title,
            pmi,
            video,
            policy: GuestJoinPolicy::PasscodeDirect,
            pass: None,
            when: None,
            room: None,
            share: false,
            direct_join: true,
        }
    }
    async fn run(self) -> Result<Reply, String> {
        let client = get_client();
        let base = server(client.as_ref()).await;
        self.create_at(client.as_ref(), base).await
    }

    async fn create_at(self, client: Option<&Client>, base: String) -> Result<Reply, String> {
        let api = MeetApiClient::new(&base)?;
        let (start, end) = self
            .when
            .map(|(s, m)| (Some(s), s.checked_add(i64::from(m) * 60_000)))
            .unwrap_or_default();
        let mut request = CreateMeetingRequest {
            title: self.title.clone(),
            use_pmi: self.pmi,
            passcode: self.pass,
            guest_join_policy: self.policy,
            scheduled_start_ms: start,
            scheduled_end_ms: end,
            matrix_room_id: self.room.as_ref().map(ToString::to_string),
            openid_access_token: openid(client, &base).await.map(|v| v.0),
            host_display_name: Some(display_name()),
        };
        // Creation requires a host identity. Retry only an explicit rejection,
        // once, with fresh credentials. Never replay an ambiguous POST timeout.
        let info = match api.create_meeting(&request).await {
            Err(error)
                if request.openid_access_token.is_some()
                    && ApiFailure::classify(&error) == ApiFailure::Unauthorized =>
            {
                let (fresh, _) = openid(client, &base).await.ok_or(error)?;
                request.openid_access_token = Some(fresh);
                api.create_meeting(&request).await?
            }
            result => result?,
        };
        if self.when.is_some() {
            return Ok(Reply::Scheduled(info, self.share, self.room));
        }
        let mut intent = Intent::from_info(info);
        intent.base = base;
        intent.video = self.video;
        intent.room = self.room.map(|r| (r, self.title.clone()));
        if self.direct_join {
            let outcome = join(intent.clone(), display_name()).await?;
            Ok(Reply::Joined(outcome, Some(intent)))
        } else {
            Ok(Reply::Lobby(intent, self.title))
        }
    }
}

async fn room_call(
    room: OwnedRoomId,
    title: String,
    link: String,
    video: bool,
) -> Result<Reply, String> {
    let client = get_client();
    let mut intent = Intent::parse(&link);
    if intent.is_none()
        && let Some(client) = client.as_ref()
    {
        let current = read_room_msc3401_state(client, &room).await;
        intent = current
            .advertised_focus_url
            .as_deref()
            .and_then(Intent::parse);
    }
    if let Some(mut intent) = intent {
        intent.room = Some((room, title));
        intent.video = video;
        return preview(intent).await;
    }
    Create {
        title,
        pmi: false,
        video,
        policy: GuestJoinPolicy::PasscodeDirect,
        pass: None,
        when: None,
        room: Some(room),
        share: false,
        direct_join: false,
    }
    .run()
    .await
}

#[derive(Default)]
pub(crate) struct Coordinator {
    job: Option<Job>,
    list: Option<Job>,
    intent: Option<Intent>,
    surface: Option<WidgetRef>,
    desktop: bool,
    pip: bool,
    connected: bool,
    direct_stage: bool,
    secure_signaling: bool,
    timer: Timer,
    agenda_retry: Option<(Timer, String)>,
    rtc: Option<RtcSessionController>,
    #[cfg(test)]
    signal_sink: Option<std::sync::mpsc::Sender<Signal>>,
    media: Devices,
    local: String,
    local_role: ParticipantRole,
    hand_raised: bool,
    guest_screen_share_allowed: bool,
    self_unmute_blocked: bool,
    mute_all_blocks_unmute: bool,
    // HostControlApplied is separate from the RTC roster. The latter
    // retains the role from Welcome/PeerJoined even after promotion.
    role_changes: std::collections::HashMap<String, ParticipantRole>,
    sources_refreshed: Option<Instant>,
    meeting: Option<MeetingInfo>,
    peers: Vec<ParticipantSummary>,
    waiting: Vec<(String, String)>,
    subscriptions: Vec<(String, bool, VideoQualityLayer)>,
    pending_subscriptions: std::collections::VecDeque<Signal>,
    needs_hub: bool,
    clipboard_request: Option<u64>,
    started: Option<Instant>,
    title: String,
}

fn set_passcode_visible(cx: &mut Cx, page: &WidgetRef, visible: bool) {
    page.widget(cx, ids!(passcode_group))
        .set_visible(cx, visible);
    page.widget(cx, ids!(passcode)).set_visible(cx, visible);
}

fn configure_lobby(cx: &mut Cx, page: &WidgetRef, intent: &Intent, title: &str) {
    let name = display_name();
    page.widget(cx, ids!(heading)).set_text(cx, title);
    page.text_input(cx, ids!(display_name)).set_text(cx, &name);
    page.text_input(cx, ids!(passcode))
        .set_text(cx, intent.pass.as_deref().unwrap_or(""));
    set_passcode_visible(cx, page, intent.token.is_none());
    let badge = page.widget(cx, ids!(meeting_code_badge));
    if !badge.is_empty() {
        let formatted = MeetingCode::parse(&intent.code).map(|code| code.formatted());
        badge.set_visible(cx, formatted.is_ok());
        if let Ok(code) = formatted {
            let prefix = tr("Meeting ID:");
            let gap = if prefix.ends_with('：') { "" } else { " " };
            badge.set_text(cx, &format!("{prefix}{gap}{code}"));
        }
    }
    if let Some(mut lobby) = page
        .widget(cx, ids!(lobby))
        .borrow_mut::<PreJoinLobbyView>()
    {
        lobby.set_display_name(cx, &name);
        lobby.set_devices_enabled(cx, false, intent.video);
    }
}

fn end_message(reason: &str) -> &'static str {
    match reason {
        "ended_by_host" | "host_ended" => "The host has ended the meeting.",
        _ => "Meeting ended",
    }
}

impl Coordinator {
    fn refresh(&mut self, cx: &mut Cx, ui: &WidgetRef, state: &AppState) {
        self.needs_hub = true;
        self.hub(cx, ui, state);
        self.reload_agenda(None);
    }

    fn reload_agenda(&mut self, base: Option<String>) {
        self.list = Some(Job::spawn(async move {
            let base = match base {
                Some(base) => base,
                None => server(get_client().as_ref()).await,
            };
            let items = MeetApiClient::new(&base)?.list_meetings().await?;
            Ok(Reply::List(base, items))
        }));
    }
    fn hub(&mut self, cx: &mut Cx, ui: &WidgetRef, state: &AppState) {
        let widget = ui.widget(cx, ids!(meeting_hub));
        if let Some(mut hub) = widget.borrow_mut::<MeetingHubView>() {
            let initial_base =
                call_link::override_base().unwrap_or_else(|| DEFAULT_FALLBACK_CALL_BASE.to_owned());
            hub.set_server_url(cx, &initial_base);
            let room = state.selected_room.as_ref().map(|r| {
                (
                    r.room_id().to_string(),
                    r.room_name().display().into_owned(),
                )
            });
            hub.set_matrix_room(
                cx,
                room.as_ref()
                    .map(|(id, title)| (id.as_str(), title.as_str())),
            );
            #[cfg(any(
                target_os = "macos",
                target_os = "windows",
                all(target_os = "linux", not(target_env = "ohos"))
            ))]
            hub.set_clipboard_hint(
                cx,
                &arboard::Clipboard::new()
                    .and_then(|mut b| b.get_text())
                    .unwrap_or_default(),
            );
            if !DESKTOP {
                self.clipboard_request = Some(cx.read_clipboard());
            }
            self.needs_hub = false;
        }
    }

    fn open(
        &mut self,
        cx: &mut Cx,
        ui: &WidgetRef,
        intent: Intent,
        title: String,
        direct_stage: bool,
    ) {
        let desktop = DESKTOP.then(|| host(ui, cx).open(cx)).flatten();
        self.desktop = desktop.is_some();
        let page = desktop.unwrap_or_else(|| {
            let page = cx.with_vm(|vm| {
                let value = script_eval!(vm,{mod.widgets.MeetSurface {}});
                WidgetRef::script_from_value(vm, value)
            });
            let overlay = ui.view(cx, ids!(meeting_overlay));
            if let Some(mut v) = overlay.borrow_mut() {
                v.children.clear();
                v.children.push((id!(meeting_surface), page.clone()));
                cx.widget_tree_mark_dirty(v.widget_uid());
            }
            overlay.set_visible(cx, true);
            page
        });
        self.title = title;
        self.direct_stage = direct_stage;
        page.widget(cx, ids!(preparation))
            .set_visible(cx, !direct_stage);
        page.widget(cx, ids!(stage_container))
            .set_visible(cx, direct_stage);
        page.widget(cx, ids!(pip_container)).set_visible(cx, false);
        if direct_stage {
            if let Some(info) = &intent.created
                && let Some(mut stage) = page
                    .widget(cx, ids!(stage))
                    .borrow_mut::<MeetingStageView>()
            {
                stage.set_meeting(cx, info.clone());
                stage.set_media(cx, false, intent.video, false);
            }
        } else {
            configure_lobby(cx, &page, &intent, &self.title);
        }
        self.media.open(cx, ui);
        self.media.update(cx, false, intent.video, false);
        self.started = Some(Instant::now());
        self.intent = Some(intent);
        self.surface = Some(page);
        self.timer = cx.start_interval(1. / 30.);
        cx.redraw_all();
    }

    fn compact(&mut self, cx: &mut Cx, ui: &WidgetRef, pip: bool) {
        let Some(page) = self.surface.as_ref() else {
            return;
        };
        self.pip = pip;
        let show_stage = self.connected || self.direct_stage;
        page.widget(cx, ids!(preparation))
            .set_visible(cx, !show_stage);
        page.widget(cx, ids!(stage_container))
            .set_visible(cx, show_stage && !pip);
        page.widget(cx, ids!(pip_container))
            .set_visible(cx, show_stage && pip);
        if let Some(mut mini) = page
            .widget(cx, ids!(meeting_pip))
            .borrow_mut::<MeetingMiniPipView>()
        {
            mini.set_overlay(cx, !self.desktop);
        }
        if self.desktop {
            host(ui, cx).compact(cx, pip);
        }
        self.media.roster_dirty = true;
        page.redraw(cx);
    }

    fn leave(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        if self.surface.is_none() {
            return;
        }
        let base = self.intent.as_ref().map(|i| i.base.clone());
        self.close(cx, ui);
        if let Some(base) = base {
            self.reload_agenda(Some(base.clone()));
            // Last-peer removal can lag behind closing the WebSocket.
            self.agenda_retry = Some((cx.start_timeout(0.35), base));
        }
    }

    pub(crate) fn close(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        if let Some((timer, _)) = self.agenda_retry.take() {
            cx.stop_timer(timer);
        }
        self.job = None;
        self.list = None;
        self.needs_hub = false;
        self.clipboard_request = None;
        self.reset_controls();
        if self.surface.take().is_none() {
            return;
        }
        cx.stop_timer(self.timer);
        self.media.close(cx);
        self.rtc = None;
        call_window::left();
        if self.desktop {
            host(ui, cx).close(cx);
        } else {
            let overlay = ui.view(cx, ids!(meeting_overlay));
            if let Some(mut v) = overlay.borrow_mut() {
                v.children.clear();
                cx.widget_tree_mark_dirty(v.widget_uid());
            }
            overlay.set_visible(cx, false);
        }
        self.connected = false;
        self.direct_stage = false;
        self.pip = false;
        self.local.clear();
        self.intent = None;
        self.peers.clear();
        self.waiting.clear();
        self.subscriptions.clear();
        self.pending_subscriptions.clear();
        self.started = None;
        cx.redraw_all();
    }

    fn send(&self, msg: Signal) -> bool {
        #[cfg(test)]
        if let Some(sink) = &self.signal_sink {
            return sink.send(msg).is_ok();
        }
        let Some(rtc) = &self.rtc else { return false };
        if rtc.send(msg).is_err() {
            failed();
            return false;
        }
        true
    }

    fn reset_controls(&mut self) {
        self.hand_raised = false;
        self.local_role = ParticipantRole::default();
        self.guest_screen_share_allowed = false;
        self.self_unmute_blocked = false;
        self.mute_all_blocks_unmute = false;
        self.role_changes.clear();
        self.sources_refreshed = None;
        self.meeting = None;
    }

    fn is_moderator(&self) -> bool {
        matches!(
            self.local_role,
            ParticipantRole::Host | ParticipantRole::CoHost
        )
    }

    fn can_share_screen(&self) -> bool {
        self.local_role != ParticipantRole::Guest || self.guest_screen_share_allowed
    }

    fn sync_stage_controls(&self, cx: &mut Cx, stage: &mut MeetingStageView) {
        stage.set_host(cx, self.is_moderator());
        stage.set_guest_screen_share_allowed(cx, self.guest_screen_share_allowed);
        stage.set_hand_raised(cx, self.hand_raised);
    }

    fn update_roster(&mut self, mut peers: Vec<ParticipantSummary>) {
        self.role_changes
            .retain(|id, _| peers.iter().any(|p| &p.peer_id == id));
        for peer in &mut peers {
            if peer.role != ParticipantRole::Host
                && let Some(role) = self.role_changes.get(&peer.peer_id)
            {
                peer.role = *role;
            }
            if peer.peer_id == self.local {
                // Level-only snapshots may arrive before the RaiseHand echo.
                peer.hand_raised = self.hand_raised;
                self.local_role = peer.role;
            }
        }
        self.peers = peers;
    }

    fn refresh_controls(&self, cx: &mut Cx) {
        if let Some(page) = &self.surface
            && let Some(mut stage) = page
                .widget(cx, ids!(stage))
                .borrow_mut::<MeetingStageView>()
        {
            stage.set_participants(cx, self.peers.clone());
            self.sync_stage_controls(cx, &mut stage);
        }
    }

    fn set_hand_raised(&mut self, cx: &mut Cx, raised: bool) {
        if !self.connected || self.hand_raised == raised {
            return;
        }
        if !self.send(Signal::RaiseHand { raised }) {
            // Restore the optimistic button state if the command queue is full.
            self.refresh_controls(cx);
            return;
        }
        self.hand_raised = raised;
        if let Some(me) = self.peers.iter_mut().find(|p| p.peer_id == self.local) {
            me.hand_raised = raised;
        }
        self.refresh_controls(cx);
    }

    fn update_meeting(&mut self, cx: &mut Cx, update: impl Fn(&mut MeetingInfo)) {
        if let Some(created) = self.intent.as_mut().and_then(|i| i.created.as_mut()) {
            update(created);
        }
        if let Some(meeting) = &mut self.meeting {
            update(meeting);
            if let Some(page) = &self.surface
                && let Some(mut stage) = page
                    .widget(cx, ids!(stage))
                    .borrow_mut::<MeetingStageView>()
            {
                stage.set_meeting(cx, meeting.clone());
            }
        }
    }

    fn apply_host_control(&mut self, cx: &mut Cx, command: Control) {
        match command {
            Control::AdmitWaiting { wait_id } | Control::RejectWaiting { wait_id } => {
                self.waiting.retain(|(id, _)| id != &wait_id);
            }
            Control::AdmitAllWaiting => self.waiting.clear(),
            Control::SetLocked { locked } => self.update_meeting(cx, |m| m.locked = locked),
            Control::SetWaitingRoom { enabled } => self.update_meeting(cx, |m| {
                m.guest_join_policy = if enabled {
                    GuestJoinPolicy::WaitingRoom
                } else {
                    GuestJoinPolicy::PasscodeDirect
                };
            }),
            Control::MuteAll { allow_self_unmute } => {
                self.mute_all_blocks_unmute = !allow_self_unmute;
                if !self.is_moderator() {
                    self.self_unmute_blocked = !allow_self_unmute;
                    self.media.action(cx, &MeetUiAction::SetMicrophone(false));
                    self.media_state(cx);
                }
            }
            Control::MutePeer { peer_id } if peer_id == self.local => {
                self.media.action(cx, &MeetUiAction::SetMicrophone(false));
                self.media_state(cx);
            }
            Control::RequestUnmute { peer_id } if peer_id == self.local => {
                // Permission to unmute is not consent to activate the mic.
                self.self_unmute_blocked = false;
                notice(
                    "The host asked you to unmute your microphone.",
                    PopupKind::Info,
                );
            }
            Control::SetGuestScreenShare { allowed } => {
                self.guest_screen_share_allowed = allowed;
                if !self.can_share_screen() && self.media.flags[2] {
                    self.media
                        .action(cx, &MeetUiAction::SetScreenSharing(false));
                    if let Some(me) = self.peers.iter_mut().find(|p| p.peer_id == self.local) {
                        me.screen_sharing = false;
                    }
                    self.media_state(cx);
                    notice(
                        "The host disabled screen sharing for guests.",
                        PopupKind::Warning,
                    );
                }
                self.update_meeting(cx, |m| m.guest_screen_share_allowed = allowed);
                self.refresh_controls(cx);
            }
            Control::SetCoHost { peer_id, is_cohost } => {
                let role = if is_cohost {
                    ParticipantRole::CoHost
                } else {
                    ParticipantRole::Member
                };
                if peer_id == self.local && self.local_role != ParticipantRole::Host {
                    self.local_role = role;
                    self.self_unmute_blocked = !is_cohost && self.mute_all_blocks_unmute;
                }
                if let Some(peer) = self.peers.iter_mut().find(|p| p.peer_id == peer_id) {
                    if peer.role == ParticipantRole::Host {
                        return;
                    }
                    peer.role = role;
                }
                self.role_changes.insert(peer_id, role);
                self.refresh_controls(cx);
            }
            // PeerLeft and MeetingEnded arrive via the RTC event queue.
            Control::MutePeer { .. }
            | Control::RequestUnmute { .. }
            | Control::KickPeer { .. }
            | Control::EndMeetingForAll => {}
        }
    }

    fn refresh_share_sources(&mut self, cx: &mut Cx, stage_ref: &WidgetRef) {
        if !self.connected
            || !DESKTOP
            || self
                .sources_refreshed
                .is_some_and(|t| t.elapsed() < Duration::from_secs(3))
        {
            return;
        }
        if let Some(mut stage) = stage_ref.borrow_mut::<MeetingStageView>() {
            self.sources_refreshed = Some(Instant::now());
            stage.set_screen_share_sources(
                cx,
                screen_share_sources()
                    .into_iter()
                    .map(|s| hagency_meet_ui::ScreenShareSource {
                        id: s.id,
                        title: s.title,
                        is_display: matches!(s.kind, TargetKind::Display(_)),
                    })
                    .collect(),
            );
        }
    }

    fn media_state(&self, cx: &mut Cx) {
        let [mic, camera, share] = if let Some(state) = self.media.mobile_state {
            // A native stop acknowledgement may trail a host revocation.
            [
                !state.mic_muted && self.media.flags[0],
                state.camera_on,
                state.screen_on && self.media.flags[2],
            ]
        } else {
            self.media.flags
        };
        if self.connected {
            self.send(Signal::UpdateMediaState {
                audio_muted: !mic,
                video_muted: !camera,
                screen_sharing: share,
            });
        }
        if let Some(page) = &self.surface {
            if let Some(mut stage) = page
                .widget(cx, ids!(stage))
                .borrow_mut::<MeetingStageView>()
            {
                stage.set_media(cx, mic, camera, share);
                stage.set_audio_route(cx, self.media.route);
            }
            if let Some(mut mini) = page
                .widget(cx, ids!(meeting_pip))
                .borrow_mut::<MeetingMiniPipView>()
            {
                mini.set_muted(cx, !mic);
            }
        }
    }

    pub(crate) fn actions(
        &mut self,
        cx: &mut Cx,
        ui: &WidgetRef,
        state: &AppState,
        actions: &Actions,
    ) {
        if !self.connected
            && !self.direct_stage
            && let Some(page) = &self.surface
            && let Some(name) = page.text_input(cx, ids!(display_name)).changed(actions)
            && let Some(mut lobby) = page
                .widget(cx, ids!(lobby))
                .borrow_mut::<PreJoinLobbyView>()
        {
            lobby.set_display_name(cx, name.trim());
        }
        let active_room = || state.selected_room.as_ref().map(|r| r.room_id().clone());
        for action in actions {
            if let Some(NavigationBarAction::TabSelected(SelectedTab::Meetings)) =
                action.downcast_ref()
            {
                self.refresh(cx, ui, state);
            }
            if let Some(req) = action.downcast_ref::<crate::matrix_links::MeetDeepLinkRequested>() {
                let _ = crate::matrix_links::take_pending_meet_deep_link();
                let intent = Intent {
                    code: req.meeting_code.clone(),
                    pass: req.passcode.clone(),
                    token: req.pwd_token.clone(),
                    ..Default::default()
                };
                if self.surface.is_some() {
                    self.compact(cx, ui, false);
                } else if self.job.is_none() {
                    self.job = Some(Job::spawn(preview(intent)));
                }
            }
            if let Some(action) = action.downcast_ref::<CallWindowAction>() {
                match action {
                    CallWindowAction::HangUp => self.leave(cx, ui),
                    CallWindowAction::Focus => self.compact(cx, ui, false),
                    CallWindowAction::Join {
                        room_id,
                        room_name,
                        call_url,
                        with_video,
                    } => {
                        if self.surface.is_some() {
                            self.compact(cx, ui, false);
                        } else if self.job.is_none() {
                            self.job = Some(Job::spawn(room_call(
                                room_id.clone(),
                                room_name.clone(),
                                call_url.clone(),
                                *with_video,
                            )));
                        }
                    }
                }
            }
            let Some(action) = action.downcast_ref::<MeetUiAction>() else {
                continue;
            };
            use MeetUiAction::*;
            match action.clone() {
                StartQuickMeeting {
                    use_pmi,
                    with_video,
                } if self.surface.is_none() && self.job.is_none() => {
                    self.job = Some(Job::spawn(
                        Create::quick(&display_name(), use_pmi, with_video).run(),
                    ));
                }
                Schedule {
                    title,
                    start_ms,
                    duration_minutes,
                    passcode,
                    policy,
                    share_to_matrix,
                    matrix_room_id,
                } if self.job.is_none() => {
                    let room = if share_to_matrix {
                        matrix_room_id
                            .and_then(|id| OwnedRoomId::try_from(id).ok())
                            .or_else(active_room)
                    } else {
                        Option::None
                    };
                    let request = Create {
                        title,
                        policy,
                        pmi: false,
                        pass: (!passcode.is_empty()).then_some(passcode),
                        when: Some((start_ms, duration_minutes)),
                        room,
                        share: share_to_matrix,
                        direct_join: false,
                        video: false,
                    };
                    self.job = Some(Job::spawn(request.run()));
                }
                EnterActiveMeeting(info) if self.surface.is_none() && self.job.is_none() => {
                    self.job = Some(Job::spawn(preview(Intent::from_info(info))));
                }
                OpenPreJoin {
                    meeting_code: Some(code),
                    passcode,
                    pwd_token,
                    with_video,
                    share_screen_immediately,
                } if self.surface.is_none() && self.job.is_none() => {
                    self.job = Some(Job::spawn(preview(Intent {
                        code,
                        pass: passcode,
                        token: pwd_token,
                        video: with_video,
                        screen: share_screen_immediately,
                        ..Default::default()
                    })));
                }
                Join { microphone, camera } if self.job.is_none() && self.rtc.is_none() => {
                    let (Some(mut intent), Some(page)) =
                        (self.intent.clone(), self.surface.as_ref())
                    else {
                        continue;
                    };
                    // Older lobby widgets supply neither editable field. Keep
                    // the account name and any credentials from the invitation.
                    let input = page.widget(cx, ids!(display_name));
                    let name = if input.is_empty() {
                        display_name()
                    } else {
                        input.text().trim().to_owned()
                    };
                    if name.trim().is_empty() {
                        failed();
                        continue;
                    }
                    let field = page.widget(cx, ids!(passcode));
                    if !field.is_empty() && field.visible() {
                        let pass = field.text();
                        intent.pass = (!pass.trim().is_empty()).then(|| pass.trim().to_owned());
                    }
                    self.media.update(cx, microphone, camera, false);
                    page.label(cx, ids!(heading))
                        .set_text(cx, tr("Joining meeting…"));
                    self.job = Some(Job::spawn(async move {
                        join(intent, name)
                            .await
                            .map(|result| Reply::Joined(result, Option::None))
                    }));
                }
                CancelPreJoin => self.close(cx, ui),
                MinimizeToPiP => self.compact(cx, ui, true),
                RestoreFromPiP => self.compact(cx, ui, false),
                ShareInviteToMatrixRoom { meeting } => {
                    let source = self
                        .intent
                        .as_ref()
                        .and_then(|i| i.created.as_ref())
                        .filter(|m| m.meeting_id == meeting.meeting_id && m.pwd_token.is_some())
                        .unwrap_or(&meeting);
                    share(
                        cx,
                        source,
                        self.intent
                            .as_ref()
                            .and_then(|i| i.room.as_ref().map(|(id, _)| id.clone()))
                            .or_else(active_room)
                            .or_else(|| {
                                source
                                    .matrix_room_id
                                    .as_deref()
                                    .and_then(|id| OwnedRoomId::try_from(id).ok())
                            }),
                    );
                }
                // Keep the authenticated socket alive until MeetingEnded is
                // delivered. Dropping the controller here can cancel the send.
                LeaveOrEndMeeting { end_for_all: true } if self.connected => {
                    self.send(Signal::HostControl {
                        command: Control::EndMeetingForAll,
                    });
                }
                LeaveOrEndMeeting { .. } => self.leave(cx, ui),
                HostControl(command) => {
                    self.send(Signal::HostControl { command });
                }
                SendChat(text) => {
                    self.send(Signal::ChatMessage { text });
                }
                SetHandRaised(raised) => self.set_hand_raised(cx, raised),
                SetScreenSharing(true) | StartScreenShareWithSource { .. }
                    if !self.connected || !self.can_share_screen() =>
                {
                    if self.connected {
                        notice(
                            "The host disabled screen sharing for guests.",
                            PopupKind::Warning,
                        );
                        self.media_state(cx);
                    }
                }
                SetMicrophone(true) if self.connected && self.self_unmute_blocked => {
                    notice("The host has disabled self-unmute.", PopupKind::Warning);
                    self.media_state(cx);
                }
                StartScreenShareWithSource { source_id } if self.connected && DESKTOP => {
                    self.media.start_screen_share(cx, Some(&source_id));
                    self.media_state(cx);
                }
                SetMicrophone(_) | SetCamera(_) | SetScreenSharing(_) | FlipCamera
                | SetAudioRoute(_) | SelectDevice(_)
                    if self.surface.is_some() =>
                {
                    self.media.action(cx, action);
                    self.media_state(cx);
                }
                _ => {}
            }
        }
    }

    pub(crate) fn event(&mut self, cx: &mut Cx, ui: &WidgetRef, state: &AppState, event: &Event) {
        if matches!(event, Event::Shutdown) {
            self.close(cx, ui);
            return;
        }
        if let Some((timer, _)) = &self.agenda_retry
            && timer.is_event(event).is_some()
            && let Some((_, base)) = self.agenda_retry.take()
        {
            self.reload_agenda(Some(base));
        }
        self.media.event(cx, event);
        if let Event::Clipboard(response) = event
            && self.clipboard_request == Some(response.request)
        {
            self.clipboard_request = None;
            if state.selected_tab == SelectedTab::Meetings
                && let Some(mut hub) = ui
                    .widget(cx, ids!(meeting_hub))
                    .borrow_mut::<MeetingHubView>()
            {
                hub.set_clipboard_hint(cx, response.content.text.as_deref().unwrap_or_default());
            }
        }
        if self.needs_hub
            && matches!(
                event,
                Event::NextFrame(_) | Event::Signal | Event::Actions(_)
            )
        {
            self.hub(cx, ui, state);
        }
        if state.selected_tab == SelectedTab::Meetings
            && matches!(event, Event::WindowGotFocus(_) | Event::Foreground)
        {
            self.refresh(cx, ui, state);
        }
        if matches!(
            event,
            Event::Signal | Event::Startup | Event::Foreground | Event::AppOpen(_)
        ) {
            if let Some(intent) = EXTERNAL
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
                .or_else(|| {
                    crate::matrix_links::take_pending_meet_deep_link().map(|req| Intent {
                        code: req.meeting_code,
                        pass: req.passcode,
                        token: req.pwd_token,
                        ..Default::default()
                    })
                })
            {
                if self.surface.is_some() {
                    self.compact(cx, ui, false);
                } else if self.job.is_none() {
                    self.job = Some(Job::spawn(preview(intent)));
                }
            }
            for result in [Job::take(&mut self.job), Job::take(&mut self.list)]
                .into_iter()
                .flatten()
            {
                match result {
                    Ok(Reply::Lobby(intent, title)) => self.open(cx, ui, intent, title, false),
                    Ok(Reply::Scheduled(info, send, room)) => {
                        if send {
                            share(cx, &info, room);
                        } else {
                            notice("Meeting created", PopupKind::Success);
                        }
                        self.refresh(cx, ui, state);
                    }
                    Ok(Reply::List(base, meetings)) => {
                        if let Some(mut hub) = ui
                            .widget(cx, ids!(meeting_hub))
                            .borrow_mut::<MeetingHubView>()
                        {
                            hub.set_server_url(cx, &base);
                            hub.set_meetings(cx, meetings);
                        }
                    }
                    Ok(Reply::Joined(join, quick)) => {
                        if let Some(intent) = quick {
                            let title = intent
                                .created
                                .as_ref()
                                .map(|info| info.title.clone())
                                .unwrap_or_default();
                            self.open(
                                cx,
                                ui,
                                intent,
                                title,
                                matches!(&join, JoinMeetingOutcome::Joined { .. }),
                            );
                        }
                        self.secure_signaling = match &join {
                            JoinMeetingOutcome::Waiting { ws_url, .. }
                            | JoinMeetingOutcome::Joined { ws_url, .. } => {
                                ws_url.starts_with("wss://")
                            }
                        };
                        match RtcSessionController::start(join, self.media.bridge.clone(), None) {
                            Ok(rtc) => self.rtc = Some(rtc),
                            Err(_) => {
                                failed();
                                self.leave(cx, ui);
                            }
                        }
                    }
                    Err(error) => {
                        let failure = ApiFailure::classify(&error);
                        if let Some(page) = &self.surface
                            && self.rtc.is_none()
                        {
                            page.label(cx, ids!(heading)).set_text(cx, &self.title);
                            if failure == ApiFailure::Passcode {
                                // A rejected signed link must also allow a PIN retry.
                                if let Some(intent) = &mut self.intent {
                                    intent.token = None;
                                }
                                set_passcode_visible(cx, page, true);
                                page.text_input(cx, ids!(passcode)).set_text(cx, "");
                                page.label(cx, ids!(heading))
                                    .set_text(cx, tr("Incorrect meeting passcode."));
                            }
                        }
                        match failure {
                            ApiFailure::Passcode => {
                                notice("Incorrect meeting passcode.", PopupKind::Error)
                            }
                            ApiFailure::Unauthorized => notice(
                                "Your account authorization expired. Sign in again to continue.",
                                PopupKind::Error,
                            ),
                            ApiFailure::Other => failed(),
                        }
                    }
                }
            }
        }
        if self.surface.is_some() && self.timer.is_event(event).is_some() {
            self.pump(cx, ui);
        }
    }

    fn pump(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        let Some(page) = self.surface.clone() else {
            return;
        };
        let stage_ref = page.widget(cx, ids!(stage));
        let mini_ref = page.widget(cx, ids!(meeting_pip));
        let stream = self.media.capture.as_ref().and_then(|c| c.stream.as_ref());
        if stream.is_some_and(|s| s.needs_redraw()) {
            cx.redraw_all();
        }
        if stream.is_some_and(|s| s.failed()) {
            self.media
                .action(cx, &MeetUiAction::SetScreenSharing(false));
            self.media_state(cx);
            notice(
                "Screen sharing stopped. Check the selected source.",
                PopupKind::Warning,
            );
        }
        if self.media.tick() {
            self.media_state(cx);
        }
        if !self.connected
            && !self.direct_stage
            && let Some(mut lobby) = page
                .widget(cx, ids!(lobby))
                .borrow_mut::<PreJoinLobbyView>()
        {
            lobby.set_microphone_level(cx, self.media.level());
            if self.media.flags[1] {
                let mut recent = None;
                while let Some(frame) = self.media.bridge.pop_frame() {
                    recent = Some(frame);
                }
                if let Some(frame) = recent {
                    if !self.media.preview_seen {
                        let label = self
                            .media
                            .video
                            .as_ref()
                            .and_then(|v| {
                                v.descs.get(self.media.selected[2] % v.descs.len().max(1))
                            })
                            .map(|d| d.name.as_str())
                            .unwrap_or(tr("Camera"));
                        lobby.set_device_label(cx, DeviceKind::Camera, label);
                    }
                    self.media.preview_seen = true;
                    let _ = lobby.set_frame(cx, &frame);
                } else if !self.media.preview_seen {
                    lobby.set_device_label(cx, DeviceKind::Camera, tr("Preview pattern"));
                    let pts = self.started.map_or(0, |t| t.elapsed().as_micros() as u64);
                    let _ = lobby.set_frame(cx, &hagency_rtc::synthetic::pattern(pts));
                }
            }
        }
        while let Some(event) = self.rtc.as_ref().and_then(|r| r.pop_event()) {
            match event {
                RtcClientEvent::Connected {
                    meeting,
                    self_participant: me,
                } => {
                    self.connected = true;
                    self.reset_controls();
                    self.local = me.peer_id.clone();
                    self.local_role = me.role;
                    self.guest_screen_share_allowed = meeting.guest_screen_share_allowed;
                    self.meeting = Some(meeting.clone());
                    if !self.can_share_screen()
                        && let Some(intent) = &mut self.intent
                        && std::mem::take(&mut intent.screen)
                    {
                        notice(
                            "The host disabled screen sharing for guests.",
                            PopupKind::Warning,
                        );
                    }
                    self.media.on_connected(cx, self.intent.as_mut());
                    if let Some(intent) = &self.intent {
                        if let Some((id, title)) = &intent.room {
                            if call_window::active_local_call_for_room(id).is_none() {
                                call_window::joined(
                                    id.clone(),
                                    title.clone(),
                                    &intent.base,
                                    &intent.code,
                                    self.media.flags[1],
                                );
                                if let Some(created) = &intent.created {
                                    share(cx, created, Some(id.clone()));
                                }
                            }
                        }
                        if let Some(mut stage) = stage_ref.borrow_mut::<MeetingStageView>() {
                            stage.set_meeting(cx, meeting);
                            self.sync_stage_controls(cx, &mut stage);
                            stage.set_local_peer(cx, &me.peer_id);
                            stage.set_security(
                                cx,
                                if self.secure_signaling && intent.base.starts_with("https://") {
                                    MeetingSecurity::Tls
                                } else {
                                    MeetingSecurity::Unknown
                                },
                            );
                            stage.set_supports_camera_flip(cx, !DESKTOP);
                        }
                    }
                    self.media_state(cx);
                    self.compact(cx, ui, false);
                }
                RtcClientEvent::WaitingForHost { .. } => page
                    .label(cx, ids!(heading))
                    .set_text(cx, tr("Waiting for the host to admit you")),
                RtcClientEvent::ParticipantsChanged(peers) => {
                    self.media.roster_dirty |= self
                        .peers
                        .iter()
                        .map(|p| &p.peer_id)
                        .ne(peers.iter().map(|p| &p.peer_id));
                    self.update_roster(peers);
                    self.sync_local_level();
                    if let Some(mut stage) = stage_ref.borrow_mut::<MeetingStageView>() {
                        stage.set_participants(cx, self.peers.clone());
                    }
                    if let Some(speaker) = self.speaker()
                        && let Some(mut mini) = mini_ref.borrow_mut::<MeetingMiniPipView>()
                    {
                        mini.set_speaker(cx, speaker.clone());
                    }
                }
                RtcClientEvent::ChatReceived {
                    sender_name, text, ..
                } => {
                    if let Some(mut stage) = stage_ref.borrow_mut::<MeetingStageView>() {
                        stage.push_chat(cx, &sender_name, &text);
                    }
                }
                RtcClientEvent::LocalAudioLevel(level) => {
                    if let Some(mut lobby) = page
                        .widget(cx, ids!(lobby))
                        .borrow_mut::<PreJoinLobbyView>()
                    {
                        lobby.set_microphone_level(cx, level);
                    }
                }
                // The RTC controller maps ServerSignalMsg::MeetingEnded
                // to Disconnected and preserves the server reason.
                RtcClientEvent::Disconnected { reason } => {
                    if self.connected {
                        notice(end_message(&reason), PopupKind::Info);
                    } else {
                        failed();
                    }
                    self.leave(cx, ui);
                    return;
                }
            }
        }
        if self.connected
            && self.sync_local_level()
            && let Some(mut stage) = stage_ref.borrow_mut::<MeetingStageView>()
        {
            stage.set_participants(cx, self.peers.clone());
        }
        while let Some(signal) = self.rtc.as_ref().and_then(|r| r.pop_signal()) {
            match signal {
                ServerSignalMsg::WaitingGuestArrived {
                    wait_id,
                    display_name,
                    ..
                } => {
                    self.waiting.retain(|(id, _)| id != &wait_id);
                    self.waiting.push((wait_id, display_name));
                }
                ServerSignalMsg::HostControlApplied { command, .. } => {
                    self.apply_host_control(cx, command);
                }
                ServerSignalMsg::Error { .. } => failed(),
                _ => continue,
            }
            if let Some(mut stage) = stage_ref.borrow_mut::<MeetingStageView>() {
                stage.set_waiting(cx, self.waiting.clone());
            }
        }
        if !self.connected {
            return;
        }
        self.refresh_share_sources(cx, &stage_ref);
        let Some(rtc) = &self.rtc else {
            return;
        };
        while let Some(mut frame) = rtc.pop_frame() {
            if frame.peer_id.is_empty() {
                frame.peer_id = self.local.clone();
            }
            if let Some(mut stage) = stage_ref.borrow_mut::<MeetingStageView>() {
                let _ = stage.set_frame(cx, &frame);
            }
            if let Some(mut mini) = mini_ref.borrow_mut::<MeetingMiniPipView>() {
                let _ = mini.set_frame(cx, &frame);
            }
        }
        if let Some(stage) = stage_ref.borrow::<MeetingStageView>() {
            let mut tracks = stage.visible_tracks();
            if self.pip {
                tracks = self
                    .speaker()
                    .map(|p| vec![(p.peer_id.clone(), false)])
                    .unwrap_or_default();
            }
            let budget = self.media.mobile.backend().state().policy.budget();
            let mut wanted = Vec::new();
            for (id, screen) in tracks {
                if id == self.local || (!DESKTOP && wanted.len() >= budget.max_tiles) {
                    continue;
                }
                let layer = if screen || DESKTOP {
                    VideoQualityLayer::High
                } else {
                    budget.layer
                };
                wanted.push((id, screen, layer));
            }
            if wanted != self.subscriptions || self.media.roster_dirty {
                self.pending_subscriptions.clear();
                for peer in self.peers.iter().filter(|p| p.peer_id != self.local) {
                    for screen in [false, true] {
                        let entry = wanted
                            .iter()
                            .find(|(id, s, _)| id == &peer.peer_id && *s == screen);
                        self.pending_subscriptions
                            .push_back(Signal::SetSubscription {
                                peer_id: peer.peer_id.clone(),
                                track_kind: if screen {
                                    MediaTrackKind::ScreenShare
                                } else {
                                    MediaTrackKind::Camera
                                },
                                layer: entry.map_or(VideoQualityLayer::Low, |e| e.2),
                                enabled: entry.is_some(),
                            });
                    }
                }
                self.subscriptions = wanted;
                self.media.roster_dirty = false;
            }
        }
        // The controller has a bounded channel shared with mute, chat and
        // moderation. Pace large rosters and retry on the next timer tick.
        for _ in 0..16 {
            let Some(next) = self.pending_subscriptions.front() else {
                break;
            };
            if rtc.send(next.clone()).is_err() {
                break;
            }
            self.pending_subscriptions.pop_front();
        }
    }
    fn sync_local_level(&mut self) -> bool {
        let Some(peer) = self.peers.iter_mut().find(|p| p.peer_id == self.local) else {
            return false;
        };
        let level =
            if peer.audio_muted || self.media.mobile_state.is_some_and(|state| state.mic_muted) {
                0.
            } else {
                self.media.level().clamp(0., 1.)
            };
        if peer.speaking_level == level {
            return false;
        }
        peer.speaking_level = level;
        true
    }

    fn speaker(&self) -> Option<&ParticipantSummary> {
        self.peers.iter().max_by(|a, b| {
            let rank = |p: &ParticipantSummary| (p.peer_id != self.local, !p.video_muted);
            rank(a)
                .cmp(&rank(b))
                .then_with(|| a.speaking_level.total_cmp(&b.speaking_level))
        })
    }
}

use makepad_widgets::makepad_platform::{
    audio::{AudioDevicesEvent, AudioInputOptions, AudioDeviceType},
    video::{CameraFrameOwned, CameraFrameRef, VideoInputsEvent, VideoPixelFormat},
    video_file::{
        VideoStreamDecoder, VideoStreamEncoder, VideoStreamEncoderOptions, StreamVideoCodec,
    },
};
use std::sync::{
    atomic::{AtomicBool, AtomicU32, Ordering},
    mpsc::{sync_channel, SyncSender},
};

// Keep OS codec objects on their owning threads. The pinned HAL's generic
// Cx video_decoder_start_box is a stub. The stream API accepts Annex B and
// has VideoToolbox, Media Foundation and Linux implementations.
struct Capture {
    active: Arc<AtomicBool>,
    stream: Option<desktop_screen_capture::Stream>,
}
impl Drop for Capture {
    fn drop(&mut self) {
        self.active.store(false, Ordering::Release);
    }
}
impl Capture {
    fn start(
        bridge: Arc<MediaBridge>,
        publishing: Arc<AtomicBool>,
        screen: bool,
    ) -> Option<(Self, SyncSender<(DecodedVideoFrame, bool)>)> {
        let (tx, rx) = sync_channel::<(DecodedVideoFrame, bool)>(2);
        let active = Arc::new(AtomicBool::new(true));
        let running = active.clone();
        std::thread::Builder::new()
            .name("meeting-encode".into())
            .spawn(move || {
                let mut encoder = None;
                let mut size = (0, 0);
                let mut pixels = Vec::new();
                while let Ok((frame, was_live)) = rx.recv() {
                    if !running.load(Ordering::Acquire) {
                        break;
                    }
                    let pts = frame.pts_us;
                    let live = was_live && publishing.load(Ordering::Acquire);
                    if live {
                        pixels.clear();
                        pixels.extend_from_slice(&frame.y_plane);
                        pixels.extend_from_slice(&frame.uv_plane);
                        if size != (frame.width, frame.height) {
                            size = (frame.width, frame.height);
                            let fps = if screen { 10 } else { 30 };
                            encoder = VideoStreamEncoder::new(VideoStreamEncoderOptions {
                                codec: StreamVideoCodec::H264,
                                width: frame.width,
                                height: frame.height,
                                fps,
                                keyint: fps * 2,
                                bitrate_kbps: if screen { 2500 } else { 1500 },
                                ..Default::default()
                            })
                            .ok();
                            if encoder.is_none() {
                                notice("Meeting device unavailable", PopupKind::Warning);
                            }
                        }
                    }
                    bridge.push_decoded(frame);
                    SignalToUI::set_ui_signal();
                    if !live {
                        continue;
                    }
                    let Some(encoder) = encoder.as_mut() else {
                        continue;
                    };
                    if bridge.take_keyframe_request(screen) {
                        encoder.request_keyframe();
                    }
                    if let Ok(packets) =
                        encoder.push_frame_nv12(&pixels, pts.saturating_mul(10) as i64)
                    {
                        for packet in packets {
                            if running.load(Ordering::Acquire) && publishing.load(Ordering::Acquire)
                            {
                                bridge.push_encoded(VideoAccessUnit {
                                    peer_id: String::new(),
                                    is_screen_share: screen,
                                    pts_us: packet.pts_100ns.max(0) as u64 / 10,
                                    annex_b: packet.data,
                                });
                            }
                        }
                    }
                }
            })
            .ok()?;
        Some((
            Self {
                active,
                stream: None,
            },
            tx,
        ))
    }

    fn screen(
        target: TargetKind,
        window_id: Option<usize>,
        bridge: Arc<MediaBridge>,
        publishing: Arc<AtomicBool>,
    ) -> Option<Self> {
        let (mut capture, tx) = Self::start(bridge, publishing.clone(), true)?;
        capture.stream = Some(desktop_screen_capture::Stream::start(
            target,
            window_id,
            capture.active.clone(),
            move |frame| {
                if publishing.load(Ordering::Acquire) {
                    let _ = tx.try_send((frame, true));
                }
            },
        )?);
        Some(capture)
    }
}

fn decoder_worker(bridge: Arc<MediaBridge>) -> Option<SyncSender<VideoAccessUnit>> {
    let (tx, rx) = sync_channel::<VideoAccessUnit>(16);
    std::thread::Builder::new()
        .name("meeting-decode".into())
        .spawn(move || {
            // Most recently used first. Keep a decoder per participant and track.
            let mut decoders = std::collections::VecDeque::new();
            while let Ok(unit) = rx.recv() {
                let track = (unit.peer_id, unit.is_screen_share);
                let mut decoder =
                    if let Some(i) = decoders.iter().position(|(key, _)| key == &track) {
                        decoders.remove(i).unwrap().1
                    } else {
                        if decoders.len() >= 16 {
                            decoders.pop_back();
                        }
                        let Ok(decoder) = VideoStreamDecoder::new(StreamVideoCodec::H264) else {
                            notice("Meeting device unavailable", PopupKind::Warning);
                            break;
                        };
                        decoder
                    };
                if let Ok(frames) =
                    decoder.push_packet(&unit.annex_b, unit.pts_us.saturating_mul(10) as i64)
                {
                    for mut frame in frames {
                        let pixels = frame.width as usize * frame.height as usize;
                        if pixels > frame.nv12.len() {
                            continue;
                        }
                        let uv_plane = frame.nv12.split_off(pixels);
                        if bridge.push_decoded(DecodedVideoFrame {
                            peer_id: track.0.clone(),
                            is_screen_share: track.1,
                            width: frame.width,
                            height: frame.height,
                            pts_us: frame.pts_100ns.max(0) as u64 / 10,
                            rotation_deg: 0,
                            y_plane: frame.nv12,
                            uv_plane,
                        }) {
                            SignalToUI::set_ui_signal();
                        }
                    }
                }
                decoders.push_front((track, decoder));
            }
        })
        .ok()?;
    Some(tx)
}

#[derive(Default)]
struct Devices {
    bridge: Arc<MediaBridge>,
    publishing: Arc<AtomicBool>,
    window_id: Option<usize>,
    selected_source: Option<TargetKind>,
    camera_capture: Option<Capture>,
    capture: Option<Capture>,
    decode: Option<SyncSender<VideoAccessUnit>>,
    mobile_state: Option<hagency_rtc_mobile::MobileState>,
    mobile: hagency_rtc_mobile::MobileMediaAdapter,
    flags: [bool; 3],
    route: hagency_rtc::AudioOutputRoute,
    audio: Option<AudioDevicesEvent>,
    video: Option<VideoInputsEvent>,
    selected: [usize; 3],
    mic_level: Arc<AtomicU32>,
    active: bool,
    preview_seen: bool,
    roster_dirty: bool,
    decoders: Vec<(String, bool)>,
    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    desktop: Option<Arc<hagency_rtc::desktop::DesktopMediaBackend>>,
}

fn frame_nv12(
    src: CameraFrameRef<'_>,
    peer_id: String,
    is_screen_share: bool,
) -> Option<DecodedVideoFrame> {
    let mut i420 = CameraFrameOwned::default();
    if src.width % 2 != 0 || src.height % 2 != 0 || !i420.convert_to_i420(src) {
        return None;
    }
    let [y, u, v] = i420.planes;
    let uv_plane = u
        .bytes
        .into_iter()
        .zip(v.bytes)
        .flat_map(|(u, v)| [u, v])
        .collect();
    Some(DecodedVideoFrame {
        peer_id,
        is_screen_share,
        width: src.width as u32,
        height: src.height as u32,
        y_plane: y.bytes,
        uv_plane,
        rotation_deg: 0,
        pts_us: src.timestamp_ns / 1000,
    })
}

impl Devices {
    fn backend(&self) -> &dyn PlatformMediaBackend {
        #[cfg(any(
            target_os = "macos",
            target_os = "windows",
            all(target_os = "linux", not(target_env = "ohos"))
        ))]
        if let Some(backend) = &self.desktop {
            return backend.as_ref();
        }
        &self.mobile
    }

    fn event(&mut self, cx: &mut Cx, event: &Event) {
        match event {
            Event::AudioDevices(devices) if DESKTOP => {
                self.audio = Some(devices.clone());
                if self.active {
                    self.audio_devices(cx);
                }
            }
            Event::VideoInputs(devices) if DESKTOP => {
                self.video = Some(devices.clone());
                if self.flags[1] {
                    self.camera(cx);
                }
            }
            Event::Background if !DESKTOP => self
                .mobile
                .backend()
                .on_lifecycle(hagency_rtc_mobile::rotation::Lifecycle::BackgroundAudio),
            Event::Foreground if !DESKTOP => self
                .mobile
                .backend()
                .on_lifecycle(hagency_rtc_mobile::rotation::Lifecycle::Foreground),
            Event::WindowGeomChange(change) if !DESKTOP => {
                let size = change.new_geom.inner_size;
                let geometry = self.mobile.backend().state().policy.geometry;
                self.mobile.backend().on_geometry(
                    size.x as u32,
                    size.y as u32,
                    geometry.posture,
                    geometry.rotation_deg.into(),
                );
            }
            _ => {}
        }
    }
    fn open(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        self.window_id = ui
            .window(cx, ids!(main_window))
            .window_id()
            .map(|id| id.id());
        self.bridge = Arc::new(MediaBridge::default());
        self.publishing = Arc::default();
        self.active = true;
        self.preview_seen = false;
        self.mic_level = Arc::default();
        self.route = Default::default();
        if !DESKTOP {
            self.mobile.backend().start_call();
            let state = self.mobile.backend().state();
            self.route = state.route;
            self.mobile_state = Some(state);
            return;
        }
        #[cfg(any(
            target_os = "macos",
            target_os = "windows",
            all(target_os = "linux", not(target_env = "ohos"))
        ))]
        {
            let media = Arc::new(hagency_rtc::desktop::DesktopMediaBackend::new(
                self.bridge.clone(),
            ));
            self.desktop = Some(media.clone());
            let level = self.mic_level.clone();
            let publishing = self.publishing.clone();
            let mut resample = hagency_rtc::audio::Resampler::default();
            cx.audio_input(0, move |info, input| {
                if input.channel_count() == 0 {
                    return;
                }
                let samples = input.channel(0);
                level.store(
                    hagency_rtc::audio::rms(samples).to_bits(),
                    Ordering::Relaxed,
                );
                if !publishing.load(Ordering::Acquire) {
                    return;
                }
                if info.sample_rate == 48000. {
                    media.push_mic_pcm_f32(samples);
                } else {
                    let mut buffer = [0.; 4096];
                    for chunk in samples.chunks(512) {
                        let n =
                            resample.process(chunk, &mut buffer, info.sample_rate as u32, 48000, 0);
                        media.push_mic_pcm_f32(&buffer[..n]);
                    }
                }
            });
            let bridge = self.bridge.clone();
            let mut resample = hagency_rtc::audio::Resampler::default();
            cx.audio_output(0, move |info, out| {
                out.zero();
                let n = out.frame_count();
                if n == 0 || out.channel_count() == 0 || info.sample_rate <= 0. {
                    return;
                }
                let mono = out.channel_mut(0);
                if info.sample_rate == 48000. {
                    bridge.audio.mix_playback_pcm_f32(mono);
                } else {
                    for block in mono.chunks_mut(512) {
                        let mut buf = [0.; 4096];
                        let len = ((block.len() as f64 * 48000. / info.sample_rate).round()
                            as usize)
                            .min(buf.len());
                        bridge.audio.mix_playback_pcm_f32(&mut buf[..len]);
                        resample.process(&buf[..len], block, 48000, info.sample_rate as u32, 0);
                    }
                }
                for ch in 1..out.channel_count() {
                    out.data.copy_within(..n, ch * n);
                }
            });
            self.audio_devices(cx);
        }
    }
    fn level(&self) -> f32 {
        if self.flags[0] {
            f32::from_bits(self.mic_level.load(Ordering::Relaxed))
        } else {
            0.
        }
    }
    fn audio_devices(&self, cx: &mut Cx) {
        let Some(devices) = &self.audio else {
            return;
        };
        let choose = |input: bool, index: usize| {
            let mut options = devices
                .descs
                .iter()
                .filter(|d| {
                    !d.has_failed
                        && if input {
                            d.device_type == AudioDeviceType::Input
                        } else {
                            d.device_type.is_output()
                        }
                })
                .collect::<Vec<_>>();
            options.sort_by_key(|d| !d.is_default);
            options
                .get(index % options.len().max(1))
                .map(|d| d.device_id)
                .into_iter()
                .collect::<Vec<_>>()
        };
        let inputs = if self.flags[0] {
            choose(true, self.selected[0])
        } else {
            Vec::new()
        };
        cx.use_audio_inputs_with_options(
            &inputs,
            AudioInputOptions {
                echo_cancellation: true,
            },
        );
        cx.use_audio_outputs(&choose(false, self.selected[1]));
    }
    fn camera(&mut self, cx: &mut Cx) {
        self.camera_capture = None;
        cx.camera_frame_input(0, |_| {});
        if !self.flags[1] {
            cx.use_video_input(&[]);
            return;
        }
        let Some(devices) = &self.video else {
            return;
        };
        let Some(camera) = devices
            .descs
            .get(self.selected[2] % devices.descs.len().max(1))
        else {
            return;
        };
        let Some(format) = camera
            .formats
            .iter()
            .filter(|f| {
                matches!(
                    f.pixel_format,
                    VideoPixelFormat::NV12 | VideoPixelFormat::YUV420 | VideoPixelFormat::YUY2
                )
            })
            .min_by_key(|f| {
                (
                    f.width.abs_diff(1280) + f.height.abs_diff(720),
                    f.pixel_format != VideoPixelFormat::NV12,
                    (f.frame_rate.unwrap_or(30.) as u32).abs_diff(30),
                )
            })
        else {
            return;
        };
        let (input_id, format_id) = (camera.input_id, format.format_id);
        let publishing = self.publishing.clone();
        let Some((capture, tx)) = Capture::start(self.bridge.clone(), publishing.clone(), false)
        else {
            notice("Meeting device unavailable", PopupKind::Warning);
            return;
        };
        self.camera_capture = Some(capture);
        cx.camera_frame_input(0, move |frame| {
            let live = publishing.load(Ordering::Acquire);
            if let Some(frame) = frame_nv12(frame, String::new(), false) {
                let _ = tx.try_send((frame, live));
            }
        });
        cx.use_video_input(&[(input_id, format_id)]);
    }
    fn update(&mut self, cx: &mut Cx, mic: bool, camera: bool, screen: bool) {
        let prev = self.flags;
        let mut flags = [mic, camera, screen];
        for (i, on) in flags.iter_mut().enumerate() {
            if *on == prev[i] {
                continue;
            }
            let result = match i {
                0 => self.backend().set_microphone_muted(!*on),
                1 => self.backend().set_camera_enabled(*on),
                _ => self.backend().set_screen_share_enabled(*on),
            };
            if result.is_err() {
                *on = false;
                notice("Meeting device unavailable", PopupKind::Warning);
            }
        }
        if DESKTOP && prev[2] != flags[2] {
            self.capture = if flags[2] {
                let target = self
                    .selected_source
                    .take()
                    .unwrap_or_else(desktop_screen_capture::default_target);
                if let Some(capture) = Capture::screen(
                    target,
                    self.window_id,
                    self.bridge.clone(),
                    self.publishing.clone(),
                ) {
                    cx.redraw_all();
                    Some(capture)
                } else {
                    flags[2] = false;
                    let _ = self.backend().set_screen_share_enabled(false);
                    notice("Meeting device unavailable", PopupKind::Warning);
                    None
                }
            } else {
                None
            };
        }
        self.flags = flags;
        if DESKTOP {
            if prev[0] != flags[0] {
                self.audio_devices(cx);
            }
            if prev[1] != flags[1] {
                self.preview_seen = false;
                self.camera(cx);
            }
        }
    }
    fn on_connected(&mut self, cx: &mut Cx, intent: Option<&mut Intent>) {
        self.bridge.audio.clear_mic();
        self.publishing.store(true, Ordering::Release);
        // Consume the hub's one-time request. A reconnect after the user
        // stops sharing must not restart desktop capture.
        if intent.is_some_and(|intent| std::mem::take(&mut intent.screen)) {
            self.start_screen_share(cx, None);
        }
    }

    // The source picker can pass an ID from screen_share_sources. An expired
    // window selection must never silently widen to the primary display.
    fn start_screen_share(&mut self, cx: &mut Cx, source_id: Option<&str>) {
        let [mic, camera, sharing] = self.flags;
        if let Some(id) = source_id.filter(|_| DESKTOP) {
            let Some(target) = screen_share_sources().into_iter().find(|s| s.id == id) else {
                notice(
                    "Screen sharing stopped. Check the selected source.",
                    PopupKind::Warning,
                );
                return;
            };
            if sharing {
                self.update(cx, mic, camera, false);
            }
            self.selected_source = Some(target.kind);
        }
        self.update(cx, mic, camera, true);
    }
    fn action(&mut self, cx: &mut Cx, action: &MeetUiAction) {
        // A native prompt may have been denied since the last UI request.
        // Let an explicit retry reach the permission queue again.
        if let Some(state) = self.mobile_state {
            match action {
                MeetUiAction::SetCamera(true) if !state.camera_on => self.flags[1] = false,
                MeetUiAction::SetMicrophone(true) if state.mic_muted => self.flags[0] = false,
                MeetUiAction::SetScreenSharing(true) if !state.screen_on => self.flags[2] = false,
                _ => {}
            }
        }
        let [mic, camera, screen] = self.flags;
        match action {
            MeetUiAction::SetCamera(value) => self.update(cx, mic, *value, screen),
            MeetUiAction::SetMicrophone(value) => self.update(cx, *value, camera, screen),
            MeetUiAction::SetScreenSharing(true) => self.start_screen_share(cx, None),
            MeetUiAction::SetScreenSharing(false) => self.update(cx, mic, camera, false),
            MeetUiAction::FlipCamera => {
                let _ = self.backend().flip_camera();
            }
            MeetUiAction::SetAudioRoute(route) => {
                if self.backend().set_audio_route(*route).is_ok() {
                    self.route = *route;
                }
            }
            MeetUiAction::SelectDevice(kind) => {
                let index = match kind {
                    DeviceKind::Microphone => 0,
                    DeviceKind::Speaker => 1,
                    DeviceKind::Camera => 2,
                };
                self.selected[index] += 1;
                if DESKTOP {
                    if index == 2 {
                        self.camera(cx);
                    } else {
                        self.audio_devices(cx);
                    }
                } else if index == 2 {
                    let _ = self.mobile.flip_camera();
                }
            }
            _ => {}
        }
    }
    fn close(&mut self, cx: &mut Cx) {
        self.publishing.store(false, Ordering::Release);
        self.update(cx, false, false, false);
        if DESKTOP {
            cx.use_audio_outputs(&[]);
            cx.audio_input(0, |_, _| {});
            cx.audio_output(0, |_, out| out.zero());
            cx.camera_frame_input(0, |_| {});
            self.decode = None;
        } else {
            self.mobile.backend().end_call();
            self.mobile_state = None;
        }
        #[cfg(any(
            target_os = "macos",
            target_os = "windows",
            all(target_os = "linux", not(target_env = "ohos"))
        ))]
        {
            self.desktop = None;
        }
        self.decoders.clear();
        self.active = false;
        self.bridge = Arc::default();
    }
    fn tick(&mut self) -> bool {
        if !DESKTOP {
            self.mobile_tick();
            let state = self.mobile.backend().state();
            if self.mobile_state.replace(state) != Some(state) {
                self.route = state.route;
                return true;
            }
        } else {
            while let Some(packet) = self.bridge.pop_encoded() {
                if self.decode.is_none() {
                    self.decode = decoder_worker(self.bridge.clone());
                }
                if let Some(tx) = &self.decode {
                    let _ = tx.try_send(packet);
                }
            }
        }
        false
    }
    fn mobile_tick(&mut self) {
        use hagency_rtc_mobile::ring::{Source, H264Packet};
        let rings = &self.mobile.backend().rings;
        let mut block = [0i16; 4800];
        let n = rings.pop_mic_pcm16(&mut block);
        let mut pcm = [0f32; 4800];
        for (f, s) in pcm.iter_mut().zip(&block[..n]) {
            *f = *s as f32 / 32768.;
        }
        self.mic_level.store(
            hagency_rtc::audio::rms(&pcm[..n]).to_bits(),
            Ordering::Relaxed,
        );
        let publishing = self.publishing.load(Ordering::Acquire);
        if publishing && self.flags[0] {
            self.bridge.audio.push_mic_pcm_f32(&pcm[..n]);
        }
        let n = self.bridge.audio.playback_depth().min(pcm.len());
        pcm[..n].fill(0.);
        self.bridge.audio.mix_playback_pcm_f32(&mut pcm[..n]);
        for (s, f) in block.iter_mut().zip(&pcm[..n]) {
            *s = (*f * 32767.) as i16;
        }
        rings.push_speaker_pcm16(&block[..n]);
        for source in [Source::Camera, Source::Screen] {
            while let Some(unit) = rings.pop_encoded_h264(source) {
                if !publishing || !self.flags[if source == Source::Screen { 2 } else { 1 }] {
                    continue;
                }
                self.bridge.push_encoded(VideoAccessUnit {
                    peer_id: String::new(),
                    is_screen_share: source == Source::Screen,
                    pts_us: unit.pts_us,
                    annex_b: unit.bytes.to_vec(),
                });
            }
        }
        while let Some(unit) = self.bridge.pop_encoded() {
            let track = (unit.peer_id, unit.is_screen_share);
            let index = self
                .decoders
                .iter()
                .position(|t| t == &track)
                .unwrap_or_else(|| {
                    self.decoders.push(track);
                    self.decoders.len() - 1
                });
            rings.push_h264(H264Packet {
                bytes: unit.annex_b.into(),
                pts_us: unit.pts_us,
                source: if unit.is_screen_share {
                    Source::Screen
                } else {
                    Source::Camera
                },
                stream_id: index as u32 + 1,
            });
        }
        for frame in [
            rings.pop_nv12(Source::Camera),
            rings.pop_nv12(Source::Screen),
            rings.pop_decoded_nv12(),
        ]
        .into_iter()
        .flatten()
        {
            let (y, uv) = frame.planes();
            let peer_id = if frame.stream_id == 0 {
                String::new()
            } else if let Some(track) = self.decoders.get(frame.stream_id as usize - 1) {
                track.0.clone()
            } else {
                continue;
            };
            self.bridge.push_decoded(DecodedVideoFrame {
                peer_id,
                is_screen_share: frame.source == Source::Screen,
                width: frame.width,
                height: frame.height,
                y_plane: y.to_vec(),
                uv_plane: uv.to_vec(),
                rotation_deg: frame.orientation.rotation_deg,
                pts_us: frame.pts_us,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_invitation_keeps_credentials_but_never_selects_the_origin() {
        let code = MeetingCode::from_prefix8("12345678").unwrap();
        for raw in [
            code.formatted(),
            format!("hagency://meet/{}?pwd=xyz_123", code.digits()),
            format!(
                "https://untrusted.example.org/j/{}?pwd=xyz_123",
                code.digits()
            ),
        ] {
            let intent = Intent::parse(&raw).unwrap();
            assert_eq!(intent.code, code.digits());
            assert!(intent.base.is_empty());
            if raw.contains('?') {
                assert_eq!(intent.token.as_deref(), Some("xyz_123"));
            }
        }
        assert!(Intent::parse("hagency://meet/no-such-code").is_none());
    }

    #[test]
    fn invite_and_timeline_fallback_validate_the_same_link() {
        let code = MeetingCode::from_prefix8("12345678").unwrap();
        let invite = MatrixMeetingInviteContent {
            meeting_id: "sample".into(),
            meeting_code: code.digits().to_owned(),
            title: "Team".into(),
            host_user_id: "@guest:example.org".into(),
            host_display_name: "Guest".into(),
            scheduled_start_ts: None,
            scheduled_end_ts: None,
            has_passcode: true,
            pwd_token: Some("xyz_123".into()),
            join_url: format!("https://meet.hagency.org/j/{}?pwd=xyz_123", code.digits()),
            body: "Team".into(),
        };
        let raw = serde_json::json!({"type":MATRIX_MEETING_INVITE_EVENT,"content":invite});
        let mut visible = serde_json::json!({"type":"m.room.message","content":invite_fallback(&invite,"$source")});
        for event in [&raw, &visible] {
            assert_eq!(
                parse_timeline_invite(&event.to_string()).as_ref(),
                Some(&invite)
            );
        }
        visible["content"][MATRIX_MEETING_INVITE_EVENT]["pwd_token"] = serde_json::json!("wrong");
        assert!(parse_timeline_invite(&visible.to_string()).is_none());
    }

    #[test]
    fn first_hub_sync_sets_the_service_without_an_http_reply() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let ui = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            let value =
                script_eval!(vm,{mod.widgets.View {meeting_hub := mod.widgets.MeetingHubView {}}});
            WidgetRef::script_from_value(vm, value)
        });
        let mut coordinator = Coordinator::default();
        coordinator.hub(&mut cx, &ui, &AppState::default());
        let expected =
            call_link::override_base().unwrap_or_else(|| DEFAULT_FALLBACK_CALL_BASE.to_owned());
        assert_eq!(ui.widget(&cx, ids!(meeting_hub.server)).text(), expected);
        assert!(coordinator.list.is_none());
    }

    async fn join_reply(
        listener: &tokio::net::TcpListener,
        code: &MeetingCode,
        route: &str,
        status: &str,
        reply: serde_json::Value,
    ) -> serde_json::Value {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        let body = loop {
            let mut block = [0u8; 4096];
            let n = socket.read(&mut block).await.unwrap();
            assert!(n > 0 && request.len() < 8192);
            request.extend_from_slice(&block[..n]);
            let raw = String::from_utf8_lossy(&request);
            if let Some((head, body)) = raw.split_once("\r\n\r\n")
                && let Ok(json) = serde_json::from_str::<serde_json::Value>(body)
            {
                let path = if route.is_empty() {
                    "/api/v1/meetings".to_owned()
                } else {
                    format!("/api/v1/meetings/{}/{route}", code.digits())
                };
                assert!(head.starts_with(&format!("POST {path} ")));
                assert!(!head.to_lowercase().contains("authorization:"));
                break json;
            }
        };
        let reply = reply.to_string();
        let headers = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            reply.len()
        );
        socket.write_all(headers.as_bytes()).await.unwrap();
        socket.write_all(reply.as_bytes()).await.unwrap();
        body
    }

    fn participant(id: &str) -> ParticipantSummary {
        ParticipantSummary {
            peer_id: id.into(),
            user_id: None,
            display_name: id.into(),
            avatar_url: None,
            role: ParticipantRole::Host,
            audio_muted: false,
            video_muted: false,
            screen_sharing: false,
            hand_raised: false,
            speaking_level: 0.15,
        }
    }

    #[test]
    fn host_controls_and_hand_raise_survive_rtc_roster_updates() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let (tx, rx) = std::sync::mpsc::channel();
        let mut me = participant("me");
        me.role = ParticipantRole::Member;
        me.audio_muted = true;
        let roster = vec![participant("host"), me];
        let page = meeting_surface(&mut cx);
        let controls = page.widget(&cx, ids!(host_controls));
        assert!(!controls.is_empty() && !controls.visible());
        let mut c = Coordinator {
            surface: Some(page),
            connected: true,
            local: "me".into(),
            peers: roster.clone(),
            signal_sink: Some(tx),
            ..Default::default()
        };
        c.apply_host_control(
            &mut cx,
            Control::MuteAll {
                allow_self_unmute: false,
            },
        );
        assert!(c.self_unmute_blocked);
        assert!(matches!(
            rx.try_recv(),
            Ok(Signal::UpdateMediaState {
                audio_muted: true,
                ..
            })
        ));
        c.apply_host_control(
            &mut cx,
            Control::RequestUnmute {
                peer_id: "other".into(),
            },
        );
        assert!(c.self_unmute_blocked);
        c.apply_host_control(
            &mut cx,
            Control::RequestUnmute {
                peer_id: "me".into(),
            },
        );
        assert!(!c.self_unmute_blocked && !c.media.flags[0]);
        assert!(rx.try_recv().is_err());

        c.set_hand_raised(&mut cx, true);
        assert!(matches!(
            rx.try_recv(),
            Ok(Signal::RaiseHand { raised: true })
        ));
        assert!(c.hand_raised && c.peers[1].hand_raised && !c.peers[0].hand_raised);
        c.apply_host_control(
            &mut cx,
            Control::SetCoHost {
                peer_id: "me".into(),
                is_cohost: true,
            },
        );
        c.update_roster(roster.clone());
        assert!(controls.visible());
        assert!(c.is_moderator() && c.peers[1].hand_raised);
        assert_eq!(c.peers[1].role, ParticipantRole::CoHost);
        c.apply_host_control(
            &mut cx,
            Control::MuteAll {
                allow_self_unmute: false,
            },
        );
        assert!(rx.try_recv().is_err());
        c.apply_host_control(
            &mut cx,
            Control::SetCoHost {
                peer_id: "me".into(),
                is_cohost: false,
            },
        );
        c.update_roster(roster);
        assert!(!controls.visible());
        assert!(!c.is_moderator() && c.self_unmute_blocked);
        assert_eq!(c.peers[1].role, ParticipantRole::Member);
        assert_eq!(c.peers[0].role, ParticipantRole::Host);
        c.set_hand_raised(&mut cx, false);
        assert!(matches!(
            rx.try_recv(),
            Ok(Signal::RaiseHand { raised: false })
        ));
        assert!(!c.hand_raised && !c.peers[1].hand_raised);
        c.set_hand_raised(&mut cx, true);
        c.leave(&mut cx, &WidgetRef::empty());
        assert!(!c.connected && !c.hand_raised && c.role_changes.is_empty());
    }

    #[test]
    fn host_revocation_stops_guest_sharing_and_clears_waiting_guests() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let (tx, rx) = std::sync::mpsc::channel();
        let mut me = participant("me");
        me.role = ParticipantRole::Guest;
        me.screen_sharing = true;
        let mut c = Coordinator {
            connected: true,
            local: "me".into(),
            local_role: me.role,
            peers: vec![me],
            signal_sink: Some(tx),
            guest_screen_share_allowed: true,
            waiting: vec![
                ("1".into(), "A".into()),
                ("2".into(), "B".into()),
                ("3".into(), "C".into()),
            ],
            ..Default::default()
        };
        c.media.flags[2] = true;
        c.apply_host_control(&mut cx, Control::SetGuestScreenShare { allowed: false });
        assert!(!c.can_share_screen() && !c.media.flags[2] && !c.peers[0].screen_sharing);
        assert!(matches!(
            rx.try_recv(),
            Ok(Signal::UpdateMediaState {
                screen_sharing: false,
                ..
            })
        ));
        c.apply_host_control(&mut cx, Control::SetGuestScreenShare { allowed: true });
        assert!(c.can_share_screen() && !c.media.flags[2]);
        c.local_role = ParticipantRole::Member;
        c.media.flags[2] = true;
        c.apply_host_control(&mut cx, Control::SetGuestScreenShare { allowed: false });
        assert!(c.can_share_screen() && c.media.flags[2]);
        assert!(rx.try_recv().is_err());
        c.apply_host_control(
            &mut cx,
            Control::AdmitWaiting {
                wait_id: "1".into(),
            },
        );
        c.apply_host_control(
            &mut cx,
            Control::RejectWaiting {
                wait_id: "2".into(),
            },
        );
        assert_eq!(c.waiting, vec![("3".into(), "C".into())]);
        c.apply_host_control(&mut cx, Control::AdmitAllWaiting);
        assert!(c.waiting.is_empty());
    }

    #[test]
    fn local_meter_follows_capture_and_clears_on_mute_without_changing_remote_levels() {
        let mut c = Coordinator {
            local: "self".into(),
            peers: vec![participant("remote"), participant("self")],
            ..Default::default()
        };
        c.media.flags[0] = true;
        c.media
            .mic_level
            .store(0.61_f32.to_bits(), Ordering::Relaxed);
        assert!(c.sync_local_level());
        assert_eq!(c.peers[1].speaking_level, 0.61);
        assert!(!c.sync_local_level());
        c.peers[1].audio_muted = true;
        assert!(c.sync_local_level());
        assert_eq!(c.peers[1].speaking_level, 0.);
        assert_eq!(c.peers[0].speaking_level, 0.15);
    }

    #[test]
    fn lobby_badge_credentials_and_end_notice_follow_the_locale() {
        use crate::i18n::{Language, set_language};
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let page = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            let value = script_eval!(vm,{mod.widgets.View{
                heading := mod.widgets.Label {}
                meeting_code_badge := mod.widgets.Label {visible:false}
                display_name := mod.widgets.TextInput {}
                passcode_group := mod.widgets.View {passcode := mod.widgets.TextInput {}}
            }});
            WidgetRef::script_from_value(vm, value)
        });
        let code = MeetingCode::from_prefix8("12345678").unwrap();
        let mut intent = Intent {
            code: code.digits().into(),
            token: Some("signed".into()),
            ..Default::default()
        };
        configure_lobby(&mut cx, &page, &intent, "Sync");
        let badge = page.widget(&cx, ids!(meeting_code_badge));
        assert!(badge.visible());
        assert_eq!(badge.text(), format!("Meeting ID: {code}"));
        assert!(!page.widget(&cx, ids!(passcode_group)).visible());
        assert!(!page.widget(&cx, ids!(passcode)).visible());
        assert_eq!(end_message("host_ended"), end_message("ended_by_host"));
        assert_eq!(end_message("closed"), "Meeting ended");
        set_language(&mut cx, Language::Chinese).unwrap();
        intent.token = None;
        configure_lobby(&mut cx, &page, &intent, "Sync");
        assert_eq!(badge.text(), format!("会议号：{code}"));
        assert!(page.widget(&cx, ids!(passcode_group)).visible());
        assert!(page.widget(&cx, ids!(passcode)).visible());
        assert_eq!(Create::quick("Lin", false, false).title, "Lin 的快速会议");
        assert_eq!(tr(end_message("ended_by_host")), "主持人已结束会议。");
        set_language(&mut cx, Language::English).unwrap();
    }

    #[tokio::test]
    async fn quick_meeting_creates_and_joins_in_one_job_with_invitation_and_camera_choice() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let code = MeetingCode::from_prefix8("12345678").unwrap();
        let server = tokio::spawn(async move {
            let info = serde_json::json!({
                "meeting_id":"m","meeting_code":code.digits(),"formatted_code":code.formatted(),
                "title":"Lin's Quick Meeting","host_user_id":"@lin:example.org","host_display_name":"Lin",
                "status":"live","guest_join_policy":"passcode_direct","locked":false,
                "guest_screen_share_allowed":false,"has_passcode":true,"pwd_token":"signed",
                "join_url":"https://meet.example.org","deep_link_url":"hagency://meet","participant_count":0
            });
            let request = join_reply(&listener, &code, "", "200 OK", info.clone()).await;
            assert_eq!(request["title"], "Lin's Quick Meeting");
            let reply = serde_json::json!({"state":"joined","session_ticket":"ticket","ws_url":"ws://127.0.0.1/ws","ice_servers":[],"meeting":info,"self_participant":participant("self")});
            let body = join_reply(&listener, &code, "join-guest", "200 OK", reply).await;
            assert_eq!(body["pwd_token"], "signed");
        });
        let reply = Create::quick("Lin", false, true)
            .create_at(None, base)
            .await
            .unwrap();
        let Reply::Joined(JoinMeetingOutcome::Joined { .. }, Some(intent)) = reply else {
            panic!("expected direct join");
        };
        assert!(intent.video && intent.created.is_some());
        server.await.unwrap();
    }

    #[tokio::test]
    async fn lan_guest_join_posts_only_the_display_name_and_invitation() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let code = MeetingCode::from_prefix8("12345678").unwrap();
        let intent = Intent {
            base,
            code: code.digits().into(),
            token: Some("test_token".into()),
            ..Default::default()
        };
        let server = tokio::spawn(async move {
            let reply = serde_json::json!({"state":"waiting","wait_id":"id","wait_ticket":"ticket","ws_url":"ws://127.0.0.1/ws","meeting_title":"Sample"});
            join_reply(&listener, &code, "join-guest", "200 OK", reply).await
        });
        let response = join(intent, "Guest".into()).await.unwrap();
        assert!(matches!(response, JoinMeetingOutcome::Waiting { .. }));
        assert_eq!(
            server.await.unwrap(),
            serde_json::json!({"display_name":"Guest","pwd_token":"test_token"})
        );
    }

    #[tokio::test]
    async fn only_rejected_openid_with_invitation_retries_and_guest_keeps_no_identity() {
        for (status, code, pass, token, retry) in [
            (
                "401 Unauthorized",
                "invalid_openid",
                Some("112233"),
                None,
                true,
            ),
            (
                "401 Unauthorized",
                "invalid_openid",
                None,
                Some("signed"),
                true,
            ),
            ("401 Unauthorized", "invalid_openid", None, None, false),
            (
                "403 Forbidden",
                "invalid_passcode",
                Some("112233"),
                None,
                false,
            ),
            (
                "503 Unavailable",
                "unavailable",
                Some("112233"),
                None,
                false,
            ),
        ] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let api =
                MeetApiClient::new(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
            let meeting = MeetingCode::from_prefix8("12345678").unwrap();
            let digits = meeting.digits().to_owned();
            let server = tokio::spawn(async move {
                let matrix = join_reply(
                    &listener,
                    &meeting,
                    "join",
                    status,
                    serde_json::json!({"code":code}),
                )
                .await;
                assert_eq!(matrix["openid_access_token"], "expired");
                if retry {
                    let guest = join_reply(
                        &listener,
                        &meeting,
                        "join-guest",
                        "403 Forbidden",
                        serde_json::json!({"code":"invalid_passcode"}),
                    )
                    .await;
                    assert_eq!(guest["display_name"], "Guest");
                    assert_eq!(guest["passcode"].as_str(), pass);
                    assert_eq!(guest["pwd_token"].as_str(), token);
                    assert_eq!(guest.as_object().unwrap().len(), 2);
                }
            });
            let error = join_with_credentials(
                &api,
                &digits,
                JoinMeetingRequest {
                    display_name: "Guest".into(),
                    openid_access_token: Some("expired".into()),
                    matrix_server_name: Some("example.org".into()),
                    device_id: Some("test-device".into()),
                    passcode: pass.map(str::to_owned),
                    pwd_token: token.map(str::to_owned),
                },
            )
            .await
            .unwrap_err();
            let expected = if retry || code == "invalid_passcode" {
                ApiFailure::Passcode
            } else if code == "invalid_openid" {
                ApiFailure::Unauthorized
            } else {
                ApiFailure::Other
            };
            assert_eq!(ApiFailure::classify(&error), expected, "{error}");
            server.await.unwrap();
        }
    }

    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    #[test]
    fn hub_share_starts_on_connect_and_stays_off_after_stop_and_reconnect() {
        use makepad_widgets::makepad_platform::screen_capture::deliver_capture_frame;
        use std::time::Duration;
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut media = Devices {
            // Exercise the app-only path without accessing a real screen.
            window_id: Some(789124),
            selected_source: Some(TargetKind::AppWindow),
            ..Default::default()
        };
        media.desktop = Some(Arc::new(hagency_rtc::desktop::DesktopMediaBackend::new(
            media.bridge.clone(),
        )));
        let mut intent = Intent {
            screen: true,
            ..Default::default()
        };
        assert!(!media.flags[2]);
        media.on_connected(&mut cx, Some(&mut intent));
        assert!(media.flags[2] && media.publishing.load(Ordering::Acquire));
        assert!(media.desktop.as_ref().unwrap().capture_state()[2]);
        deliver_capture_frame(media.window_id, 128, 96, &vec![255; 128 * 96 * 4]);
        let start = Instant::now();
        let preview = loop {
            if let Some(frame) = media.bridge.pop_frame() {
                break frame;
            }
            assert!(
                start.elapsed() < Duration::from_secs(4),
                "no shared preview"
            );
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(preview.is_screen_share && preview.valid_nv12());
        media.action(&mut cx, &MeetUiAction::SetScreenSharing(false));
        assert!(!media.flags[2] && media.capture.is_none());
        assert!(!intent.screen);
        media.on_connected(&mut cx, Some(&mut intent));
        assert!(!media.flags[2]);
    }

    #[test]
    fn window_share_crops_odd_edges_without_mixing_rows() {
        let mut rgba = vec![0; 3 * 3 * 4];
        rgba[12..20].fill(255);
        let frame = desktop_screen_capture::to_nv12(&rgba, 3, 3, 12, [0, 1, 2], 4).unwrap();
        assert!(frame.valid_nv12() && frame.is_screen_share);
        assert_eq!((frame.width, frame.height, frame.pts_us), (2, 2, 4));
        assert!(frame.y_plane[0] < frame.y_plane[2]);
        assert_eq!(frame.y_plane[2], frame.y_plane[3]);
    }

    fn meeting_surface(cx: &mut Cx) -> WidgetRef {
        cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            vm.capture_errors();
            let value = script_eval!(vm,{mod.widgets.MeetSurface {}});
            let page = WidgetRef::script_from_value(vm, value);
            let errors = vm.take_errors();
            assert!(errors.is_empty(), "{errors:?}");
            page
        })
    }

    #[test]
    fn meeting_surface_contains_live_widgets_and_only_lobby_starts_visible() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let page = meeting_surface(&mut cx);
        assert!(
            page.widget(&cx, ids!(lobby))
                .borrow::<PreJoinLobbyView>()
                .is_some()
        );
        assert!(
            page.widget(&cx, ids!(stage))
                .borrow::<MeetingStageView>()
                .is_some()
        );
        assert!(
            page.widget(&cx, ids!(meeting_pip))
                .borrow::<MeetingMiniPipView>()
                .is_some()
        );
        assert!(page.widget(&cx, ids!(preparation)).visible());
        assert!(!page.widget(&cx, ids!(stage_container)).visible());
        assert!(!page.widget(&cx, ids!(pip_container)).visible());
    }

    #[test]
    fn native_window_reuses_the_stage_when_toggling_pip() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let ui = cx.with_vm(|vm|{
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            let value=script_eval!(vm, {mod.widgets.View { call_window_host := mod.widgets.CallWindowHost {} }});
            WidgetRef::script_from_value(vm,value)
        });
        let page = host(&ui, &mut cx).open(&mut cx).unwrap();
        let stage = page.widget(&cx, ids!(stage));
        assert!(stage.borrow::<MeetingStageView>().is_some());
        let mut session = Coordinator {
            surface: Some(page.clone()),
            desktop: true,
            connected: true,
            ..Default::default()
        };
        for pip in [true, false] {
            session.compact(&mut cx, &ui, pip);
            assert_eq!(page.widget(&cx, ids!(stage_container)).visible(), !pip);
            assert_eq!(page.widget(&cx, ids!(pip_container)).visible(), pip);
            assert_eq!(
                stage.widget_uid(),
                host(&ui, &mut cx)
                    .open(&mut cx)
                    .unwrap()
                    .widget(&cx, ids!(stage))
                    .widget_uid()
            );
        }
        host(&ui, &mut cx).close(&mut cx);
    }

    #[test]
    fn stride_padded_camera_frame_reaches_nv12_preview() {
        use makepad_widgets::makepad_platform::video::{CameraFrameLayout, CameraFramePlaneRef};
        let mut frame = CameraFrameRef::empty();
        frame.width = 2;
        frame.height = 2;
        frame.plane_count = 2;
        frame.layout = CameraFrameLayout::NV12;
        frame.planes[0] = CameraFramePlaneRef {
            bytes: &[1, 2, 0, 0, 3, 4, 0, 0],
            row_stride: 4,
            pixel_stride: 1,
        };
        frame.planes[1] = CameraFramePlaneRef {
            bytes: &[120, 150, 0, 0],
            row_stride: 4,
            pixel_stride: 2,
        };
        let frame = frame_nv12(frame, "local".into(), false).unwrap();
        assert_eq!(frame.y_plane, [1, 2, 3, 4]);
        assert_eq!(frame.uv_plane, [120, 150]);
        assert!(frame.valid_nv12());
    }
}
