//! Application Matrix permalinks. Parsing is never permission to join or send.
//! One replaceable intent owns its original account, resolver and UI delivery.
use crate::{app::SelectedRoom, room::BasicRoomDetails, utils::RoomNameId};
use makepad_widgets::{Action, Cx, SignalToUI, WidgetActionCast, WidgetActionOptionApi};
use matrix_sdk::{
    Client, Room, RoomState,
    ruma::{
        OwnedEventId, OwnedRoomId, OwnedRoomOrAliasId, OwnedServerName, RoomId,
        matrix_uri::{MatrixId, MatrixToUri, MatrixUri, UriAction},
    },
};
use std::{
    fmt,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

const MAX_URL_BYTES: usize = 8192;
const MAX_VIA: usize = 16;
// The original SDK HTTP response is buffered before this inspection cap.
const MAX_EVENT_BYTES: usize = 512 * 1024;
const RESOLVE_TIMEOUT: Duration = Duration::from_secs(30);
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Link {
    room: OwnedRoomOrAliasId,
    event: Option<OwnedEventId>,
    via: Vec<OwnedServerName>,
    action: Option<UriAction>,
}
/// Preserve the existing in-conversation profile UI without parsing long input.
pub(crate) fn is_user_profile_link(url: &str) -> bool {
    url.len() <= MAX_URL_BYTES
        && (MatrixToUri::parse(url).is_ok_and(|uri| matches!(uri.id(), MatrixId::User(_)))
            || MatrixUri::parse(url).is_ok_and(|uri| matches!(uri.id(), MatrixId::User(_))))
}
/// None means an unrelated URL. Some(Err) is recognized and consumed natively.
pub(crate) fn parse(url: &str) -> Option<Result<Link, String>> {
    // Avoid parsing or allocating an arbitrarily long URL before admission.
    if url.len() > MAX_URL_BYTES {
        let matrix = url
            .get(..7)
            .is_some_and(|value| value.eq_ignore_ascii_case("matrix:"))
            || url.split_once("://").is_some_and(|(_, rest)| {
                let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
                let host = authority
                    .rsplit('@')
                    .next()
                    .unwrap_or_default()
                    .split(':')
                    .next()
                    .unwrap_or_default();
                host.eq_ignore_ascii_case("matrix.to")
            });
        return matrix.then(|| Err(crate::i18n::tr("This Matrix link is too long.").into()));
    }
    let recognized = url
        .get(..7)
        .is_some_and(|s| s.eq_ignore_ascii_case("matrix:"))
        || url::Url::parse(url)
            .ok()
            .is_some_and(|u| u.host_str() == Some("matrix.to"));
    if !recognized {
        return None;
    }
    Some((|| {
        if url.len() > MAX_URL_BYTES {
            return Err(crate::i18n::tr("This Matrix link is too long.").into());
        }
        let (id, via, action) = if let Ok(uri) = MatrixToUri::parse(url) {
            (uri.id().clone(), uri.via().to_vec(), None)
        } else {
            let uri = MatrixUri::parse(url)
                .map_err(|_| crate::i18n::tr("This Matrix link is invalid."))?;
            (uri.id().clone(), uri.via().to_vec(), uri.action().cloned())
        };
        if via.len() > MAX_VIA {
            return Err(crate::i18n::tr("This Matrix link has too many routing servers.").into());
        }
        let (room, event) = match id {
            MatrixId::Room(room) => (room.into(), None),
            MatrixId::RoomAlias(alias) => (alias.into(), None),
            MatrixId::Event(room, event) => (room, Some(event)),
            MatrixId::User(_) => {
                return Err(crate::i18n::tr(
                    "Open a user link from a conversation to view its profile.",
                )
                .into());
            }
            _ => return Err(crate::i18n::tr("This Matrix link target is unsupported.").into()),
        };
        if action
            .as_ref()
            .is_some_and(|action| !matches!(action, UriAction::Join))
        {
            return Err(crate::i18n::tr(
                "This Matrix link action is unsupported. No room or chat was created.",
            )
            .into());
        }
        Ok(Link {
            room,
            event,
            via,
            action,
        })
    })())
}
/// A request to display the meeting lobby. Only the server can authenticate credentials.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, PartialEq, Eq)]
pub struct MeetDeepLinkRequested {
    pub meeting_code: String,
    pub pwd_token: Option<String>,
    pub passcode: Option<String>,
    pub raw_url: String,
}

// Never expose the passcode, token or URL through action logging.
impl fmt::Debug for MeetDeepLinkRequested {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MeetDeepLinkRequested")
            .field("meeting_code", &self.meeting_code)
            .finish_non_exhaustive()
    }
}

static PENDING_MEET: Mutex<Option<MeetDeepLinkRequested>> = Mutex::new(None);

/// Consume once when the UI is ready, including on cold launch before a Cx exists.
#[cfg_attr(not(test), allow(dead_code))]
pub fn take_pending_meet_deep_link() -> Option<MeetDeepLinkRequested> {
    PENDING_MEET
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
}

// The OS entry point is also built without the RTC feature. Match the wire
// format here without linking the meeting stack into that configuration.
fn meeting_code(path: &str) -> Option<String> {
    let digits = match path.as_bytes() {
        [_, _, _, b'-', _, _, _, b'-', _, _, _] => path.replace('-', ""),
        bytes if bytes.len() == 9 => path.to_owned(),
        _ => return None,
    };
    if digits.len() != 9 || digits.starts_with('0') || !digits.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let sum: u8 = digits
        .bytes()
        .enumerate()
        .map(|(i, c)| {
            let n = c - b'0';
            if i % 2 == 0 {
                n
            } else if n < 5 {
                n * 2
            } else {
                n * 2 - 9
            }
        })
        .sum();
    (sum % 10 == 0).then_some(digits)
}

fn is_meeting_web_host(host: &str) -> bool {
    [
        "meeting.hagency.org",
        "us-west.meeting.hagency.org",
        "cn.meeting.hagency.org",
        "meet.hagency.org",
    ]
    .iter()
    .any(|candidate| host.eq_ignore_ascii_case(candidate))
}

fn meeting_path(raw: &str) -> Option<&str> {
    let (scheme, rest) = raw.split_once("://")?;
    let (host, path) = rest.split_once('/')?;
    if scheme.eq_ignore_ascii_case("https") && is_meeting_web_host(host) {
        path.strip_prefix("j/")
    } else if ["hagency", "org.hagency.hagency", "rinx"]
        .iter()
        .any(|s| scheme.eq_ignore_ascii_case(s))
        && host.eq_ignore_ascii_case("meet")
    {
        Some(path)
    } else {
        None
    }
}

pub fn parse_meet_deep_link(raw: &str) -> Option<MeetDeepLinkRequested> {
    // Match the original authority and path before any URL normalization.
    if raw.len() > MAX_URL_BYTES
        || raw.contains(['#', '\\'])
        || raw.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return None;
    }
    let path = meeting_path(raw)?;
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    let meeting_code = meeting_code(path)?;
    let mut pwd_token = None;
    let mut passcode = None;
    for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
        match key.as_ref() {
            "pwd"
                if pwd_token.is_none()
                    && (12..=16).contains(&value.len())
                    && value
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')) =>
            {
                pwd_token = Some(value.into_owned());
            }
            "passcode"
                if passcode.is_none()
                    && value.len() == 6
                    && value.bytes().all(|c| c.is_ascii_digit()) =>
            {
                passcode = Some(value.into_owned());
            }
            _ => return None,
        }
    }
    Some(MeetDeepLinkRequested {
        meeting_code,
        pwd_token,
        passcode,
        raw_url: raw.to_owned(),
    })
}

fn route_meeting(raw: &str) -> bool {
    let Some(request) = parse_meet_deep_link(raw) else {
        // Invalid meeting URLs must not bounce back to the OS or a browser log.
        if meeting_path(raw).is_some() {
            return true;
        }
        return raw.len() <= MAX_URL_BYTES
            && url::Url::parse(raw).is_ok_and(|url| {
                let host = url.host_str().unwrap_or_default().trim_end_matches('.');
                host == "call.element.io"
                    || (is_meeting_web_host(host) && url.path().starts_with("/j/"))
                    || (matches!(url.scheme(), "hagency" | "org.hagency.hagency" | "rinx")
                        && host.eq_ignore_ascii_case("meet"))
            });
    };
    PENDING_MEET
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .replace(request.clone());
    Cx::post_action(request);
    SignalToUI::set_ui_signal();
    true
}

// The existing HarmonyOS OAuth/Matrix queue only admits its own schemes.
#[cfg(target_env = "ohos")]
#[napi_derive_ohos::napi]
pub fn rinx_deliver_meet_url(uri: String) -> bool {
    route_meeting(&uri)
}

/// Common URL entry; recognized failures never fall through to an external app.
pub(crate) fn open(url: &str) -> bool {
    if route_meeting(url) {
        return true;
    }
    let Some(link) = parse(url) else {
        return false;
    };
    Cx::post_action(opening(link));
    true
}

/// Route URLs delivered by the operating system or a subsequent app launch.
pub(crate) fn handle_app_open(
    cx: &mut Cx,
    event: &makepad_widgets::makepad_platform::event::AppOpenEvent,
) {
    for item in &event.items {
        let Some(raw) = item.url() else {
            continue;
        };
        if crate::login::homeserver::try_consume_mobile_oauth_callback(raw) || route_meeting(raw) {
            continue;
        }
        if let Some(link) = parse(raw) {
            cx.action(opening(link));
        }
    }
}

fn opening(link: Result<Link, String>) -> LinkAction {
    let epoch = crate::account_session::epoch();
    let ticket = crate::sliding_sync::get_client().map(|client| Ticket::new(&client));
    LinkAction::Open(link, ticket, epoch)
}

pub(crate) fn publish_error(epoch: u64, message: String) {
    crate::shared::popup_list::enqueue_scoped_popup_notification(
        epoch,
        message,
        crate::shared::popup_list::PopupKind::Error,
        None,
    );
}

type Current = Arc<dyn Fn() -> bool + Send + Sync>;
#[derive(Clone)]
pub struct Ticket(Arc<TicketInner>);
struct TicketInner {
    current: Current,
    epoch: u64,
    original: Client,
    live: AtomicBool,
}
impl fmt::Debug for Ticket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MatrixLinkTicket")
            .field("live", &self.is_current())
            .finish_non_exhaustive()
    }
}
impl Ticket {
    fn new(client: &Client) -> Self {
        let epoch = crate::account_session::epoch();
        let original = client.clone();
        let owner = client.clone();
        let revision = crate::sliding_sync::client_revision();
        let current: Current = Arc::new(move || {
            epoch == crate::account_session::epoch()
                && !crate::sliding_sync::account_changing()
                && !crate::logout::logout_state_machine::is_logout_in_progress()
                && revision == crate::sliding_sync::client_revision()
                && crate::matrix_context::is_current(&owner)
        });
        Self(Arc::new(TicketInner {
            current,
            epoch,
            original,
            live: AtomicBool::new(true),
        }))
    }
    pub fn is_current(&self) -> bool {
        self.0.live.load(Ordering::Acquire) && (self.0.current)()
    }
    fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
    pub(crate) fn cancel(&self) {
        self.0.live.store(false, Ordering::Release);
    }
    fn check(&self) -> Result<(), String> {
        self.is_current().then_some(()).ok_or_else(|| {
            crate::i18n::tr("Matrix navigation was cancelled or the account changed.").into()
        })
    }
}
#[derive(Clone, Debug)]
pub(crate) struct Navigation {
    pub ticket: Ticket,
    pub selected: SelectedRoom,
    pub event: Option<OwnedEventId>,
}
impl Navigation {
    pub fn is_current(&self) -> bool {
        self.ticket.is_current()
    }
}
#[derive(Clone, Debug)]
pub(crate) enum LinkAction {
    Open(Result<Link, String>, Option<Ticket>, u64),
    Confirm(Ticket),
    Dismiss(Ticket),
    Finished(Ticket, Result<Outcome, String>),
    EnterHome(Navigation),
    Navigate(Navigation),
}

/// Both queued UI steps retain the original intent, including their root switch.
pub(crate) fn publish_navigation(cx: &mut Cx, navigation: Navigation) {
    cx.action(LinkAction::EnterHome(navigation));
}
#[derive(Clone, Debug)]
pub(crate) struct ResolvedRoom {
    room: OwnedRoomId,
    via: Vec<OwnedServerName>,
    event: Option<OwnedEventId>,
}
#[derive(Clone, Debug)]
pub(crate) enum Outcome {
    Ready(Navigation),
    Confirmation {
        ticket: Ticket,
        details: Box<BasicRoomDetails>,
        is_space: bool,
        room: ResolvedRoom,
    },
}
#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Resolving,
    Consent,
    Joining,
    Delivering,
}
struct Pending {
    ticket: Ticket,
    phase: Phase,
    room: Option<ResolvedRoom>,
}
#[derive(Default)]
pub(crate) struct Controller {
    pending: Option<Pending>,
    job: Option<tokio::task::JoinHandle<()>>,
}
pub(crate) enum Effect {
    CloseJoin,
    Join {
        ticket: Ticket,
        details: Box<BasicRoomDetails>,
        is_space: bool,
    },
    Navigate(Navigation),
    Error(u64, String),
}
impl Controller {
    pub fn cancel(&mut self) -> bool {
        if let Some(job) = self.job.take() {
            job.abort();
        }
        self.pending.take().is_some_and(|pending| {
            pending.ticket.cancel();
            matches!(pending.phase, Phase::Consent | Phase::Joining)
        })
    }
    fn matches(&self, ticket: &Ticket) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|pending| pending.ticket.same(ticket) && ticket.is_current())
    }
    pub fn cancel_loading(&mut self) -> bool {
        if self
            .pending
            .as_ref()
            .is_some_and(|pending| pending.phase == Phase::Resolving)
        {
            self.cancel();
            return true;
        }
        false
    }
    pub fn poll(&mut self) -> Vec<Effect> {
        if self
            .pending
            .as_ref()
            .is_some_and(|pending| !pending.ticket.is_current())
        {
            return if self.cancel() {
                vec![Effect::CloseJoin]
            } else {
                Vec::new()
            };
        }
        Vec::new()
    }
    pub fn observe_navigation(&mut self, action: &Action) -> Vec<Effect> {
        let Some(pending) = self.pending.as_ref() else {
            return Vec::new();
        };
        let is_navigation = crate::app::workspace_navigation(action)
            || matches!(
                action.downcast_ref(),
                Some(crate::join_leave_room_modal::JoinLeaveRoomModalAction::Open { .. })
            )
            || matches!(
                action.as_widget_action().cast(),
                crate::home::rooms_list::RoomsListAction::Selected(_)
            );
        // Ordinary navigation is always a replacement intent. Internal root
        // switches and delivery carry the original Ticket in LinkAction instead.
        if !pending.ticket.is_current() || is_navigation {
            return if self.cancel() {
                vec![Effect::CloseJoin]
            } else {
                Vec::new()
            };
        }
        Vec::new()
    }
    pub fn action(&mut self, action: &LinkAction) -> Vec<Effect> {
        match action {
            LinkAction::Open(link, original, epoch) => {
                // Refuse stale input before it can even cancel a newer intent.
                if *epoch != crate::account_session::epoch()
                    || original.as_ref().is_some_and(|ticket| !ticket.is_current())
                    || original.is_none() && crate::sliding_sync::get_client().is_some()
                {
                    return Vec::new();
                }
                let close = self.cancel();
                let mut effects = if close {
                    vec![Effect::CloseJoin]
                } else {
                    Vec::new()
                };
                let link = match link {
                    Ok(link) => link.clone(),
                    Err(error) => {
                        effects.push(Effect::Error(*epoch, error.clone()));
                        return effects;
                    }
                };
                let Some(ticket) = original.clone() else {
                    effects.push(Effect::Error(
                        *epoch,
                        crate::i18n::tr("Sign in before opening this Matrix link.").into(),
                    ));
                    return effects;
                };
                let client = ticket.0.original.clone();
                if !ticket.is_current() {
                    effects.push(Effect::Error(
                        *epoch,
                        crate::i18n::tr("The Matrix account changed. Reopen the link.").into(),
                    ));
                    return effects;
                }
                self.pending = Some(Pending {
                    ticket: ticket.clone(),
                    phase: Phase::Resolving,
                    room: None,
                });
                self.spawn(client, ticket, async move |client, ticket| {
                    resolve(&client, link, ticket).await
                });
                effects
            }
            LinkAction::Finished(ticket, result) if self.matches(ticket) => {
                let mut effects = Vec::new();
                let pending = self.pending.as_mut().unwrap();
                if !matches!(pending.phase, Phase::Resolving | Phase::Joining) {
                    return effects;
                }
                if pending.phase == Phase::Joining {
                    effects.push(Effect::CloseJoin);
                }
                match result {
                    Ok(Outcome::Ready(navigation)) => {
                        pending.phase = Phase::Delivering;
                        effects.push(Effect::Navigate(navigation.clone()));
                    }
                    Ok(Outcome::Confirmation {
                        ticket,
                        details,
                        is_space,
                        room,
                    }) => {
                        pending.phase = Phase::Consent;
                        pending.room = Some(room.clone());
                        effects.push(Effect::Join {
                            ticket: ticket.clone(),
                            details: details.clone(),
                            is_space: *is_space,
                        });
                    }
                    Err(error) => {
                        let error = error.clone();
                        self.cancel();
                        effects.push(Effect::Error(ticket.0.epoch, error));
                    }
                }
                effects
            }
            LinkAction::Confirm(ticket) if self.matches(ticket) => {
                let pending = self.pending.as_mut().unwrap();
                if pending.phase != Phase::Consent {
                    return Vec::new();
                }
                let Some(room) = pending.room.clone() else {
                    return Vec::new();
                };
                let client = ticket.0.original.clone();
                pending.phase = Phase::Joining;
                self.spawn(client, ticket.clone(), async move |client, ticket| {
                    join(&client, room, ticket).await
                });
                Vec::new()
            }
            LinkAction::Dismiss(ticket) if self.matches(ticket) => {
                let joining = self
                    .pending
                    .as_ref()
                    .is_some_and(|pending| pending.phase == Phase::Joining);
                self.cancel();
                let mut effects = vec![Effect::CloseJoin];
                if joining {
                    effects.push(Effect::Error(ticket.0.epoch,crate::i18n::tr("Navigation cancelled. A join already sent to the homeserver may still complete.").into()));
                }
                effects
            }
            _ => Vec::new(),
        }
    }
    fn spawn<F, Fut>(&mut self, client: Client, ticket: Ticket, operation: F)
    where
        F: FnOnce(Client, Ticket) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<Outcome, String>> + Send + 'static,
    {
        if let Some(job) = self.job.take() {
            job.abort();
        }
        self.job = Some(crate::account_session::spawn(async move {
            let result = tokio::time::timeout(RESOLVE_TIMEOUT, operation(client, ticket.clone()))
                .await
                .unwrap_or_else(|_| Err(crate::i18n::tr("Opening this Matrix link timed out. A join already sent may still complete.").into()));
            if ticket.is_current() {
                Cx::post_action(LinkAction::Finished(ticket, result));
            }
        }));
    }
}
impl Drop for Controller {
    fn drop(&mut self) {
        self.cancel();
    }
}

async fn resolve(client: &Client, link: Link, ticket: Ticket) -> Result<Outcome, String> {
    ticket.check()?;
    let mut via = link.via;
    let room = match <&RoomId>::try_from(&*link.room) {
        Ok(room) => room.to_owned(),
        Err(alias) => {
            let response = client
                .resolve_room_alias(alias)
                .await
                .map_err(|error| error.to_string())?;
            ticket.check()?;
            for server in response.servers {
                if via.len() < MAX_VIA && !via.contains(&server) {
                    via.push(server);
                }
            }
            response.room_id
        }
    };
    let resolved = ResolvedRoom {
        room: room.clone(),
        via,
        event: link.event,
    };
    if let Some(room) = client
        .get_room(&room)
        .filter(|room| room.state() == RoomState::Joined)
    {
        return conversation(&room, resolved.event, ticket)
            .await
            .map(Outcome::Ready);
    }
    let preview = crate::sliding_sync::fetch_room_preview_with_avatar(
        client,
        (&*room).into(),
        resolved.via.clone(),
    )
    .await
    .map_err(|error| error.to_string())?;
    ticket.check()?;
    if preview.room_name_id.room_id() != &room {
        return Err(crate::i18n::tr("The room preview did not match this Matrix link.").into());
    }
    let is_space = matches!(
        preview.room_type,
        Some(matrix_sdk::ruma::room::RoomType::Space)
    );
    if is_space && resolved.event.is_some() {
        return Err(crate::i18n::tr("A Space does not have a message timeline.").into());
    }
    Ok(Outcome::Confirmation {
        ticket,
        details: Box::new(preview.into()),
        is_space,
        room: resolved,
    })
}
async fn join(client: &Client, resolved: ResolvedRoom, ticket: Ticket) -> Result<Outcome, String> {
    ticket.check()?;
    let room = if let Some(room) = client
        .get_room(&resolved.room)
        .filter(|room| room.state() == RoomState::Joined)
    {
        room
    } else {
        client
            .join_room_by_id_or_alias((&*resolved.room).into(), &resolved.via)
            .await
            .map_err(|error| error.to_string())?
    };
    ticket.check()?;
    if room.room_id() != resolved.room {
        return Err(crate::i18n::tr(
            "The homeserver joined a different room. Navigation was stopped.",
        )
        .into());
    }
    conversation(&room, resolved.event, ticket)
        .await
        .map(Outcome::Ready)
}
async fn conversation(
    room: &Room,
    event: Option<OwnedEventId>,
    ticket: Ticket,
) -> Result<Navigation, String> {
    ticket.check()?;
    if room.state() != RoomState::Joined {
        return Err(crate::i18n::tr("Join this room before opening its messages.").into());
    }
    let thread = if let Some(event) = &event {
        verified_thread(room, event, &ticket).await?
    } else {
        None
    };
    ticket.check()?;
    let name = RoomNameId::from_room(room).await;
    ticket.check()?;
    let selected = if room.is_space() {
        if event.is_some() {
            return Err(crate::i18n::tr("A Space does not have a message timeline.").into());
        }
        SelectedRoom::Space {
            space_name_id: name,
        }
    } else if let Some(root) = thread {
        SelectedRoom::Thread {
            room_name_id: name,
            thread_root_event_id: root,
        }
    } else {
        SelectedRoom::JoinedRoom { room_name_id: name }
    };
    Ok(Navigation {
        ticket,
        selected,
        event,
    })
}
async fn verified_thread(
    room: &Room,
    event: &OwnedEventId,
    ticket: &Ticket,
) -> Result<Option<OwnedEventId>, String> {
    use matrix_sdk::ruma::{
        api::client::room::get_room_event,
        events::{AnySyncTimelineEvent, room::encrypted::OriginalSyncRoomEncryptedEvent},
        serde::Raw,
    };
    ticket.check()?;
    let response = room
        .client()
        .send(get_room_event::v3::Request::new(
            room.room_id().to_owned(),
            event.clone(),
        ))
        .await
        .map_err(|error| {
            if error.client_api_error_kind()
                == Some(&matrix_sdk::ruma::api::error::ErrorKind::NotFound)
            {
                crate::i18n::tr(
                    "Your homeserver could not find this message for your account (M_NOT_FOUND).",
                )
                .to_owned()
            } else {
                error.to_string()
            }
        })?;
    ticket.check()?;
    if response.event.json().get().len() > MAX_EVENT_BYTES {
        return Err(crate::i18n::tr("The linked event is too large to inspect.").into());
    }
    let mut value: serde_json::Value =
        serde_json::from_str(response.event.json().get()).map_err(|error| error.to_string())?;
    if value.get("event_id").and_then(|v| v.as_str()) != Some(event.as_str())
        || value
            .get("room_id")
            .is_some_and(|id| id.as_str() != Some(room.room_id().as_str()))
    {
        return Err(
            crate::i18n::tr("The returned event did not match this room and message.").into(),
        );
    }
    if value["type"] == "m.room.encrypted" {
        // SDK compatibility can copy an unencrypted outer relation into missing
        // inner content. Inspect only the authenticated inner relationship.
        let outer_thread = value["content"]["m.relates_to"]["rel_type"] == "m.thread";
        if let Some(content) = value.get_mut("content").and_then(|v| v.as_object_mut()) {
            content.remove("m.relates_to");
        }
        let raw: Raw<OriginalSyncRoomEncryptedEvent> =
            serde_json::from_value(value).map_err(|error| error.to_string())?;
        let decrypted = room
            .decrypt_event(&raw, None)
            .await
            .map_err(|error| error.to_string())?;
        ticket.check()?;
        if !matches!(
            decrypted.kind,
            matrix_sdk_base::deserialized_responses::TimelineEventKind::Decrypted(_)
        ) {
            return Err(crate::i18n::tr(
                "This encrypted message cannot be decrypted on this device.",
            )
            .into());
        }
        value = serde_json::from_str(decrypted.raw().json().get())
            .map_err(|error| error.to_string())?;
        if outer_thread && value["content"]["m.relates_to"]["rel_type"] != "m.thread" {
            return Err(crate::i18n::tr("The encrypted thread relationship could not be authenticated. Navigation was stopped.").into());
        }
    }
    let typed: Raw<AnySyncTimelineEvent> =
        serde_json::from_value(value.clone()).map_err(|error| error.to_string())?;
    typed
        .deserialize()
        .map_err(|_| crate::i18n::tr("The linked event is invalid."))?;
    if value["unsigned"].get("redacted_because").is_some() {
        return Err(crate::i18n::tr("The linked message was removed.").into());
    }
    match value["content"].get("m.relates_to") {
        Some(relation) if relation["rel_type"] == "m.thread" => {
            let root = relation
                .get("event_id")
                .and_then(|value| value.as_str())
                .ok_or(crate::i18n::tr("The thread relationship is invalid."))?;
            let root = OwnedEventId::try_from(root)
                .map_err(|_| crate::i18n::tr("The thread relationship is invalid."))?;
            if &root == event {
                return Err(crate::i18n::tr("The message cannot be its own thread reply.").into());
            }
            let root_event = room
                .event(&root, None)
                .await
                .map_err(|error| error.to_string())?;
            ticket.check()?;
            if root_event.event_id() != Some(root.as_ref())
                || root_event
                    .raw()
                    .get_field::<serde_json::Value>("room_id")
                    .map_err(|_| {
                        crate::i18n::tr("The thread root did not match this conversation.")
                    })?
                    .is_some_and(|id| id.as_str() != Some(room.room_id().as_str()))
            {
                return Err(
                    crate::i18n::tr("The thread root did not match this conversation.").into(),
                );
            }
            Ok(Some(root))
        }
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod meet_tests {
    use super::*;

    #[test]
    fn supported_meeting_links_normalize_and_redact_credentials() {
        for prefix in [
            "hagency://meet/",
            "rinx://meet/",
            "org.hagency.hagency://meet/",
            "https://meeting.hagency.org/j/",
            "https://us-west.meeting.hagency.org/j/",
            "https://meet.hagency.org/j/",
        ] {
            for code in ["839204518", "839-204-518"] {
                let url = format!("{prefix}{code}?passcode=001234&pwd=Abcd_1234567-Wxy");
                let req = parse_meet_deep_link(&url).unwrap();
                assert_eq!(req.meeting_code, "839204518");
                assert_eq!(req.pwd_token.as_deref(), Some("Abcd_1234567-Wxy"));
                assert_eq!(req.passcode.as_deref(), Some("001234"));
                assert_eq!(req.raw_url, url);
                let debug = format!("{req:?}");
                assert!(!debug.contains("001234") && !debug.contains("Abcd_"));
            }
        }
    }

    #[test]
    fn rejects_ambiguous_or_invalid_meeting_links() {
        for url in [
            "hagency://meet/839-204-517",
            "hagency://meet/000000000",
            "hagency://meet/839 204 518",
            "hagency://meet/839%20204%20518",
            "hagency://meet/839204518 ",
            "hagency://meet/83920-4518",
            "hagency://user:pw@meet/839204518",
            "hagency://@meet/839204518",
            "hagency://meet:88/839204518",
            "hagency://meet/a/../839204518",
            "https://call.element.io/j/839204518",
            "http://meet.hagency.org/j/839204518",
            "https://meet.hagency.org.evil/j/839204518",
            "https://evil@meet.hagency.org/j/839204518",
            "hagency://meet/839204518?pwd=abc",
            "hagency://meet/839204518?pwd=abc45678901%2F",
            "hagency://meet/839204518?pwd=Abcd_1234567&pwd=Abcd_1234567",
            "hagency://meet/839204518?passcode=123456&passcode=654321",
            "hagency://meet/839204518?passcode=12345",
            "hagency://meet/839204518?passcode=12345x",
            "hagency://meet/839204518#passcode=123456",
            "matrix:r/alias:test",
            "org.hagency.hagency:/oauth/callback?state=xyz",
        ] {
            assert!(parse_meet_deep_link(url).is_none(), "{url}");
        }
        assert!(
            parse_meet_deep_link(&format!(
                "hagency://meet/839204518?pwd={}",
                "A".repeat(MAX_URL_BYTES)
            ))
            .is_none()
        );
    }

    #[test]
    fn invalid_meeting_urls_do_not_escape_to_the_browser() {
        assert!(open("https://call.element.io/j/839204518"));
        assert!(open("https://name:pw@meet.hagency.org/j/839204518"));
        assert!(open("hagency://meet/839-204-517"));
        assert!(!open("https://example.org/"));
    }

    #[test]
    fn latest_meeting_survives_cold_start_and_is_consumed_once() {
        use makepad_widgets::makepad_platform::event::{AppOpenEvent, AppOpenItem, AppOpenSource};
        assert!(open("hagency://meet/839204518"));
        let url = "https://meet.hagency.org/j/900-000-001?passcode=001234";
        let event = AppOpenEvent {
            source: AppOpenSource::System,
            items: vec![
                AppOpenItem::Url(url.into()),
                AppOpenItem::Url("rinx://meet/839204517".into()),
            ],
        };
        let mut cx = Cx::new(Box::new(|_, _| {}));
        handle_app_open(&mut cx, &event);
        let pending = take_pending_meet_deep_link().unwrap();
        assert_eq!(pending.meeting_code, "900000001");
        assert_eq!(pending.raw_url, url);
        assert_eq!(pending.passcode.as_deref(), Some("001234"));
        assert_eq!(pending.pwd_token, None);
        assert_eq!(take_pending_meet_deep_link(), None);
    }
}
