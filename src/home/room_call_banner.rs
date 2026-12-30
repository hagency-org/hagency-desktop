//! Element-style in-room active MatrixRTC / Element Call top banner (`RoomCallBanner`).
//!
//! Observes `org.matrix.msc3401.call.member` / `m.call.member` state events in the
//! currently open room alongside any active local session in [`super::call_window`],
//! rendering a live call status bar with overlapping participant avatars and
//! one-click "Join Voice", "Join Video", "Call Window", and "Hang up" controls.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use makepad_widgets::*;
use matrix_sdk::{
    Client,
    ruma::{OwnedRoomId, OwnedUserId, RoomId, events::StateEventType},
};

use crate::{
    home::{
        call_window::{
            CallSessionChanged, CallWindowAction, active_local_call_for_room,
        },
        room_read_receipt::AvatarRowWidgetExt,
    },
    matrix_context::SessionPin,
    sliding_sync::{TimelineKind, get_client, spawn_async_task},
    utils::RoomNameId,
};

pub const DEFAULT_FALLBACK_CALL_BASE: &str = "https://call.element.io";
/// How long to optimistically exclude our own user after a local hangup while
/// the async MSC3401 leave state PUT propagates back through sync.
const OPTIMISTIC_LEAVE_GRACE: Duration = Duration::from_secs(20);

/// Parsed summary of active MSC3401 / MatrixRTC call memberships in a room.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Msc3401RoomCallState {
    pub participants: Vec<OwnedUserId>,
    pub advertised_focus_url: Option<String>,
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}

/// Parses raw `org.matrix.msc3401.call.member` / `m.call.member` state event JSON objects
/// (supporting both MSC4143 per-device state keys and legacy `memberships` arrays).
pub fn parse_msc3401_state_events(
    events: &[serde_json::Value],
    now_ms: u64,
) -> Msc3401RoomCallState {
    let mut participants: Vec<OwnedUserId> = Vec::new();
    let mut advertised_focus_url: Option<String> = None;

    for ev in events {
        let Some(content) = ev.get("content").and_then(|v| v.as_object()) else {
            continue;
        };
        if content.is_empty() {
            continue;
        }
        let sender = ev
            .get("sender")
            .and_then(|v| v.as_str())
            .and_then(|s| OwnedUserId::try_from(s).ok());
        let origin_ts = ev
            .get("origin_server_ts")
            .and_then(|v| v.as_u64())
            .unwrap_or(now_ms);

        // Case 1: Legacy `memberships: [ { ... } ]` array inside `content`.
        if let Some(memberships) = content.get("memberships").and_then(|v| v.as_array()) {
            for entry in memberships {
                let Some(obj) = entry.as_object() else {
                    continue;
                };
                if is_membership_expired(obj, origin_ts, now_ms) {
                    continue;
                }
                if advertised_focus_url.is_none() {
                    advertised_focus_url = extract_focus_url(obj);
                }
                let uid = obj
                    .get("user_id")
                    .and_then(|v| v.as_str())
                    .and_then(|s| OwnedUserId::try_from(s).ok())
                    .or_else(|| sender.clone());
                if let Some(uid) = uid
                    && !participants.contains(&uid)
                {
                    participants.push(uid);
                }
            }
            continue;
        }

        // Case 2: Modern MSC4143 flat per-device membership object.
        if is_membership_expired(content, origin_ts, now_ms) {
            continue;
        }
        let is_call_app = content
            .get("application")
            .and_then(|v| v.as_str())
            .is_none_or(|app| app == "m.call");
        if !is_call_app {
            continue;
        }
        if advertised_focus_url.is_none() {
            advertised_focus_url = extract_focus_url(content);
        }
        let uid = sender.or_else(|| {
            ev.get("state_key")
                .and_then(|v| v.as_str())
                .and_then(extract_user_id_from_state_key)
        });
        if let Some(uid) = uid
            && !participants.contains(&uid)
        {
            participants.push(uid);
        }
    }

    Msc3401RoomCallState {
        participants,
        advertised_focus_url,
    }
}

fn is_membership_expired(
    obj: &serde_json::Map<String, serde_json::Value>,
    origin_ts: u64,
    now_ms: u64,
) -> bool {
    const DEFAULT_MSC3401_EXPIRES_MS: u64 = 4 * 60 * 60 * 1000;
    if let Some(expires_ts) = obj.get("expires_ts").and_then(|v| v.as_u64()) {
        return expires_ts <= now_ms;
    }
    let expires_delta = obj
        .get("expires")
        .and_then(|v| v.as_u64())
        .unwrap_or(DEFAULT_MSC3401_EXPIRES_MS);
    let created = obj
        .get("created_ts")
        .and_then(|v| v.as_u64())
        .unwrap_or(origin_ts);
    created.saturating_add(expires_delta) <= now_ms
}

/// Validates a peer-advertised Element Call base URL from untrusted room state:
/// requires HTTPS (never loopback HTTP), rejects credentials/queries/fragments via
/// [`crate::home::room_screen::call_link::call_base_from`], and refuses arbitrary
/// non-root peer paths.
fn validated_advertised_call_base(raw: Option<&str>) -> Option<String> {
    let base = crate::home::room_screen::call_link::call_base_from(raw)?;
    let parsed = url::Url::parse(&base).ok()?;
    let clean_path = parsed.path().is_empty() || parsed.path() == "/";
    (parsed.scheme() == "https" && clean_path).then_some(base)
}

fn extract_focus_url(obj: &serde_json::Map<String, serde_json::Value>) -> Option<String> {
    if let Some(foci) = obj.get("foci_preferred").and_then(|v| v.as_array()) {
        for f in foci {
            for key in ["element_call_url", "widget_url", "call_url"] {
                if let Some(valid) =
                    validated_advertised_call_base(f.get(key).and_then(|v| v.as_str()))
                {
                    return Some(valid);
                }
            }
        }
    }
    None
}

fn extract_user_id_from_state_key(state_key: &str) -> Option<OwnedUserId> {
    let trimmed = state_key.strip_prefix('_').unwrap_or(state_key);
    if !trimmed.starts_with('@') {
        return None;
    }
    // State key shape: `_@user:server_DEVICEID_m.call` or `@user:server`
    if let Ok(exact) = OwnedUserId::try_from(trimmed) {
        return Some(exact);
    }
    let mut end = trimmed.len();
    while let Some(pos) = trimmed[..end].rfind('_') {
        if let Ok(uid) = OwnedUserId::try_from(&trimmed[..pos]) {
            return Some(uid);
        }
        end = pos;
    }
    None
}

async fn read_room_msc3401_state(client: &Client, room_id: &RoomId) -> Msc3401RoomCallState {
    let Some(room) = client.get_room(room_id) else {
        return Msc3401RoomCallState::default();
    };
    let mut raw_json = Vec::new();
    for ty in ["org.matrix.msc3401.call.member", "m.call.member"] {
        if let Ok(events) = room.get_state_events(StateEventType::from(ty)).await {
            for raw in events {
                let raw_str = match &raw {
                    matrix_sdk::deserialized_responses::RawAnySyncOrStrippedState::Sync(r) => r.json().get(),
                    matrix_sdk::deserialized_responses::RawAnySyncOrStrippedState::Stripped(r) => r.json().get(),
                };
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(raw_str) {
                    raw_json.push(val);
                }
            }
        }
    }
    parse_msc3401_state_events(&raw_json, now_unix_ms())
}

#[derive(Clone, Debug)]
struct RoomCallStateLoaded {
    pin: Option<SessionPin>,
    room_id: OwnedRoomId,
    state: Msc3401RoomCallState,
}

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*

    mod.widgets.RoomCallBanner = #(RoomCallBanner::register_widget(vm)) {
        visible: false
        width: Fill
        height: Fit
        flow: Down
        show_bg: true
        draw_bg.color: mod.widgets.RINX_SUCCESS_BG

        View {
            width: Fill
            height: Fit
            padding: Inset{left: 16, right: 16, top: 8, bottom: 8}
            flow: Right
            align: Align{y: 0.5}
            spacing: 10

            RoundedView {
                width: 9
                height: 9
                show_bg: true
                draw_bg +: {
                    color: mod.widgets.RINX_SUCCESS_FG
                    border_radius: 4.5
                }
            }

            banner_title := Label {
                width: Fit
                height: Fit
                padding: 0
                draw_text +: {
                    color: mod.widgets.RINX_INK
                    text_style: theme.font_bold { font_size: mod.widgets.RINX_FONT_MD }
                }
                text: ""
            }

            banner_avatars := mod.widgets.AvatarRow {
                always_show: true
                max_visible: 4
                margin: Inset{top: 0, right: 4}
            }

            View { width: Fill, height: 1 }

            join_voice_btn := RinxButton {
                width: Fit
                height: 30
                padding: Inset{left: 12, right: 12, top: 0, bottom: 0}
                text: #(crate::i18n::tr("Join voice")) i18n_text: "Join voice"
            }

            join_video_btn := RinxPrimaryButton {
                width: Fit
                height: 30
                padding: Inset{left: 12, right: 12, top: 0, bottom: 0}
                text: #(crate::i18n::tr("Join video")) i18n_text: "Join video"
            }

            focus_window_btn := RinxButton {
                visible: false
                width: Fit
                height: 30
                padding: Inset{left: 12, right: 12, top: 0, bottom: 0}
                text: #(crate::i18n::tr("Call window")) i18n_text: "Call window"
            }

            hangup_banner_btn := RobrixNegativeIconButton {
                visible: false
                width: Fit
                height: 30
                padding: Inset{left: 12, right: 12, top: 0, bottom: 0}
                spacing: 0
                icon_walk: Walk{width: 0, height: 0}
                text: #(crate::i18n::tr("Hang up")) i18n_text: "Hang up"
            }
        }

        SolidView {
            width: Fill
            height: 1
            draw_bg +: { color: instance(mod.widgets.RINX_BORDER) }
        }
    }
}

#[derive(Script, ScriptHook, Widget)]
pub struct RoomCallBanner {
    #[source]
    source: ScriptObjectRef,
    #[deref]
    view: View,
    #[rust]
    room_name_id: Option<RoomNameId>,
    #[rust]
    remote_state: Msc3401RoomCallState,
    #[rust]
    poll_timer: Timer,
    #[rust]
    resolved_call_url: Option<String>,
    #[rust]
    was_locally_joined: bool,
    #[rust]
    optimistic_left_user: Option<(OwnedUserId, Instant)>,
}

impl Widget for RoomCallBanner {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        self.view.handle_event(cx, event, scope);

        if self.poll_timer.is_event(event).is_some() {
            self.refresh_remote_state();
        }

        let Event::Actions(actions) = event else {
            return;
        };

        for action in actions {
            if let Some(loaded) = action.downcast_ref::<RoomCallStateLoaded>()
                && loaded.pin.as_ref().is_some_and(SessionPin::is_current)
                && self
                    .room_name_id
                    .as_ref()
                    .is_some_and(|r| r.room_id() == &loaded.room_id)
            {
                let mut state = loaded.state.clone();
                self.apply_optimistic_leave_filter(&mut state.participants);
                self.remote_state = state;
                self.sync_banner_ui(cx);
            }
            if action.downcast_ref::<CallSessionChanged>().is_some() {
                let joined_now = self
                    .room_name_id
                    .as_ref()
                    .is_some_and(|r| active_local_call_for_room(r.room_id()).is_some());
                if joined_now {
                    self.was_locally_joined = true;
                    self.optimistic_left_user = None;
                } else if self.was_locally_joined {
                    self.was_locally_joined = false;
                    if let Some(me) = crate::sliding_sync::current_user_id() {
                        self.optimistic_left_user = Some((me.clone(), Instant::now()));
                        self.remote_state.participants.retain(|u| u != &me);
                    }
                }
                self.refresh_remote_state();
                self.sync_banner_ui(cx);
            }
        }

        if !self.visible {
            return;
        }
        let Some(room) = self.room_name_id.clone() else {
            return;
        };
        if self.view.button(cx, ids!(join_voice_btn)).clicked(actions) {
            self.emit_join(cx, &room, false);
        } else if self.view.button(cx, ids!(join_video_btn)).clicked(actions) {
            self.emit_join(cx, &room, true);
        } else if self.view.button(cx, ids!(focus_window_btn)).clicked(actions) {
            cx.action(CallWindowAction::Focus);
        } else if self.view.button(cx, ids!(hangup_banner_btn)).clicked(actions) {
            cx.action(CallWindowAction::HangUp);
        }
    }

    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        if !self.visible {
            return DrawStep::done();
        }
        self.view.draw_walk(cx, scope, walk)
    }
}

impl RoomCallBanner {
    pub fn set_preferred_call_url(&mut self, call_url: Option<String>) {
        self.resolved_call_url = call_url;
    }

    pub fn load_for_room(&mut self, cx: &mut Cx, room_name_id: RoomNameId, call_url: Option<String>) {
        self.was_locally_joined = active_local_call_for_room(room_name_id.room_id()).is_some();
        self.optimistic_left_user = None;
        self.room_name_id = Some(room_name_id);
        self.resolved_call_url = call_url;
        self.remote_state = Msc3401RoomCallState::default();
        if self.poll_timer.is_empty() {
            self.poll_timer = cx.start_interval(12.0);
        }
        self.refresh_remote_state();
        self.sync_banner_ui(cx);
    }

    pub fn clear(&mut self, cx: &mut Cx) {
        self.room_name_id = None;
        self.remote_state = Msc3401RoomCallState::default();
        self.resolved_call_url = None;
        self.was_locally_joined = false;
        self.optimistic_left_user = None;
        if !self.poll_timer.is_empty() {
            cx.stop_timer(self.poll_timer);
            self.poll_timer = Timer::empty();
        }
        self.visible = false;
        self.view.set_visible(cx, false);
        self.view.redraw(cx);
    }

    fn apply_optimistic_leave_filter(&mut self, participants: &mut Vec<OwnedUserId>) {
        let Some((ref left_user, left_at)) = self.optimistic_left_user else {
            return;
        };
        if !participants.contains(left_user) || left_at.elapsed() >= OPTIMISTIC_LEAVE_GRACE {
            self.optimistic_left_user = None;
            return;
        }
        participants.retain(|u| u != left_user);
    }

    fn refresh_remote_state(&self) {
        let Some(room) = self.room_name_id.as_ref() else {
            return;
        };
        let Some(client) = get_client() else {
            return;
        };
        let pin = SessionPin::capture(&client);
        let room_id = room.room_id().clone();
        spawn_async_task(async move {
            let state = read_room_msc3401_state(&client, &room_id).await;
            Cx::post_action(RoomCallStateLoaded {
                pin,
                room_id,
                state,
            });
        });
    }

    fn effective_call_url(&self, room_id: &RoomId) -> String {
        if let Some(local) = active_local_call_for_room(room_id) {
            return local.call_url;
        }
        if let Some(url) = crate::home::room_screen::call_link::room_call_url(Some(room_id)) {
            return url;
        }
        if let Some(ref url) = self.resolved_call_url {
            return url.clone();
        }
        let base = validated_advertised_call_base(self.remote_state.advertised_focus_url.as_deref())
            .unwrap_or_else(|| DEFAULT_FALLBACK_CALL_BASE.to_owned());
        crate::home::room_screen::call_link::element_call_room_url(&base, room_id)
    }

    fn emit_join(&self, cx: &mut Cx, room: &RoomNameId, with_video: bool) {
        let call_url = self.effective_call_url(room.room_id());
        cx.action(CallWindowAction::Join {
            room_id: room.room_id().clone(),
            room_name: room.display().into_owned(),
            call_url,
            with_video,
        });
    }

    fn sync_banner_ui(&mut self, cx: &mut Cx) {
        let Some(room) = self.room_name_id.clone() else {
            self.visible = false;
            self.view.set_visible(cx, false);
            return;
        };
        let room_id = room.room_id().clone();
        let local_call = active_local_call_for_room(&room_id);
        if local_call.is_some() {
            self.was_locally_joined = true;
            self.optimistic_left_user = None;
        }
        let mut participants = self.remote_state.participants.clone();
        if local_call.is_some()
            && let Some(me) = crate::sliding_sync::current_user_id()
            && !participants.contains(&me)
        {
            participants.insert(0, me);
        }

        let active = local_call.is_some() || !participants.is_empty();
        self.visible = active;
        self.view.set_visible(cx, active);
        if !active {
            self.view.redraw(cx);
            return;
        }

        let count = participants.len().max(1);
        let zh = crate::i18n::language() == crate::i18n::Language::Chinese;
        let title = if local_call.is_some() {
            if zh {
                format!("通话进行中（已加入 · {count} 人）")
            } else {
                format!("Call in progress (Joined · {count})")
            }
        } else if zh {
            format!("通话进行中 · {count} 人正在通话")
        } else {
            format!("Call in progress · {count} in call")
        };
        self.view.label(cx, ids!(banner_title)).set_text(cx, &title);

        let kind = TimelineKind::MainRoom { room_id };
        let show_avatars = !participants.is_empty();
        self.view
            .widget(cx, ids!(banner_avatars))
            .set_visible(cx, show_avatars);
        if show_avatars {
            self.view
                .avatar_row(cx, ids!(banner_avatars))
                .set_actor_avatars(cx, &kind, &participants);
        }

        let joined = local_call.is_some();
        self.view.button(cx, ids!(join_voice_btn)).set_visible(cx, !joined);
        self.view.button(cx, ids!(join_video_btn)).set_visible(cx, !joined);
        self.view.button(cx, ids!(focus_window_btn)).set_visible(cx, joined);
        self.view.button(cx, ids!(hangup_banner_btn)).set_visible(cx, joined);
        self.view.redraw(cx);
    }
}

impl RoomCallBannerRef {
    pub fn set_preferred_call_url(&self, call_url: Option<String>) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.set_preferred_call_url(call_url);
        }
    }
    pub fn load_for_room(&self, cx: &mut Cx, room_name_id: RoomNameId, call_url: Option<String>) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.load_for_room(cx, room_name_id, call_url);
        }
    }
    pub fn clear(&self, cx: &mut Cx) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.clear(cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_msc4143_and_legacy_msc3401_memberships_and_ignores_left_or_expired() {
        let now = 1_700_000_000_000_u64;
        let events = vec![
            // Active flat MSC4143 event
            serde_json::json!({
                "sender": "@alice:example.org",
                "state_key": "_@alice:example.org_DEV1_m.call",
                "origin_server_ts": now - 10_000,
                "content": {
                    "application": "m.call",
                    "expires": 3_600_000,
                    "foci_preferred": [
                        { "type": "livekit", "element_call_url": "https://rtc.example.org/" }
                    ]
                }
            }),
            // Left call (empty content)
            serde_json::json!({
                "sender": "@left_user:example.org",
                "state_key": "_@left_user:example.org_DEV2_m.call",
                "origin_server_ts": now - 5_000,
                "content": {}
            }),
            // Expired legacy membership
            serde_json::json!({
                "sender": "@stale:example.org",
                "state_key": "@stale:example.org",
                "origin_server_ts": now - 500_000,
                "content": {
                    "memberships": [
                        {
                            "user_id": "@stale:example.org",
                            "created_ts": now - 500_000,
                            "expires": 60_000
                        }
                    ]
                }
            }),
            // Active legacy membership
            serde_json::json!({
                "sender": "@bob:example.org",
                "state_key": "@bob:example.org",
                "origin_server_ts": now - 2_000,
                "content": {
                    "memberships": [
                        {
                            "user_id": "@bob:example.org",
                            "created_ts": now - 2_000,
                            "expires": 3_600_000
                        }
                    ]
                }
            }),
        ];

        let parsed = parse_msc3401_state_events(&events, now);
        assert_eq!(parsed.participants.len(), 2);
        assert_eq!(parsed.participants[0].as_str(), "@alice:example.org");
        assert_eq!(parsed.participants[1].as_str(), "@bob:example.org");
        assert_eq!(parsed.advertised_focus_url.as_deref(), Some("https://rtc.example.org"));
    }

    #[test]
    fn advertised_peer_focus_url_rejects_paths_queries_fragments_and_non_https() {
        assert_eq!(
            validated_advertised_call_base(Some("https://rtc.example.org/")).as_deref(),
            Some("https://rtc.example.org")
        );
        assert_eq!(
            validated_advertised_call_base(Some("https://evil.example.org/phish/path")),
            None
        );
        assert_eq!(
            validated_advertised_call_base(Some("https://evil.example.org/?redirect=1")),
            None
        );
        assert_eq!(
            validated_advertised_call_base(Some("https://evil.example.org/#frag")),
            None
        );
        assert_eq!(
            validated_advertised_call_base(Some("https://user:pw@evil.example.org")),
            None
        );
        assert_eq!(
            validated_advertised_call_base(Some("http://127.0.0.1:8080")),
            None
        );
    }
}
