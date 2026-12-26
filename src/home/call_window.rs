//! Native meeting surface and room-scoped MatrixRTC presence.
//! The same stage stays mounted across compact and full-window transitions.

use std::{
    sync::{LazyLock, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

use makepad_widgets::*;
use matrix_sdk::ruma::OwnedRoomId;

/// UI action emitted to open, focus, or end a MatrixRTC call in the standalone call window.
#[derive(Clone, Debug)]
pub enum CallWindowAction {
    Join {
        room_id: OwnedRoomId,
        room_name: String,
        call_url: String,
        with_video: bool,
    },
    Focus,
    HangUp,
}

/// Broadcast posted whenever the local call session starts, switches rooms, or ends,
/// so `RoomScreen` immediately refreshes its top active-call banner.
#[derive(Clone, Debug)]
pub struct CallSessionChanged;

/// Snapshot of the currently joined local call session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveCallSession {
    pub room_id: OwnedRoomId,
    pub room_name: String,
    pub call_url: String,
    pub with_video: bool,
    pub started_at_unix_secs: u64,
}

static ACTIVE_CALL: LazyLock<Mutex<Option<ActiveCallSession>>> = LazyLock::new(|| Mutex::new(None));

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn active_local_call() -> Option<ActiveCallSession> {
    ACTIVE_CALL
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

pub fn active_local_call_for_room(room_id: &matrix_sdk::ruma::RoomId) -> Option<ActiveCallSession> {
    active_local_call().filter(|session| session.room_id == room_id)
}

pub fn clear_active_local_call() {
    let had_some = ACTIVE_CALL
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
        .is_some();
    if had_some {
        Cx::post_action(CallSessionChanged);
        SignalToUI::set_ui_signal();
    }
}

fn set_active_local_call(session: Option<ActiveCallSession>) {
    let mut guard = ACTIVE_CALL.lock().unwrap_or_else(|e| e.into_inner());
    if *guard != session {
        *guard = session;
        drop(guard);
        Cx::post_action(CallSessionChanged);
        SignalToUI::set_ui_signal();
    }
}

/// Best-effort MSC3401 (`org.matrix.msc3401.call.member`) membership publication
/// so peers in the room see the active call banner immediately.
fn publish_msc3401_call_membership(
    room_id: OwnedRoomId,
    call_url: Option<(String, String)>,
    with_video: bool,
) {
    let Some(client) = crate::sliding_sync::get_client() else {
        return;
    };
    let epoch = crate::account_session::epoch();
    crate::account_session::spawn(async move {
        if crate::account_session::epoch() != epoch {
            return;
        }
        let Some(room) = client.get_room(&room_id) else {
            return;
        };
        let Some(user_id) = client.user_id().map(ToOwned::to_owned) else {
            return;
        };
        let device_id = client
            .device_id()
            .map(|d| d.as_str().to_owned())
            .unwrap_or_else(|| "HAGENCY_DESKTOP".to_owned());
        let state_key = format!("_{user_id}_{device_id}_m.call");
        let payload = match call_url {
            Some((base, widget_url)) => serde_json::json!({
                "application": "m.call",
                "call_id": "",
                "scope": "m.room",
                "device_id": device_id,
                "expires": 14_400_000_u64,
                "foci_preferred": [
                    {
                        "type": "livekit",
                        "livekit_service_url": format!("{base}/matrix-rtc"),
                        "widget_url": widget_url,
                    }
                ],
                "m.call.intent": if with_video { "video" } else { "audio" }
            }),
            None => serde_json::json!({}),
        };
        let _ = room
            .send_state_event_raw("org.matrix.msc3401.call.member", &state_key, payload)
            .await;
    });
}

pub(crate) fn joined(
    room_id: OwnedRoomId,
    room_name: String,
    base: &str,
    code: &str,
    with_video: bool,
) {
    // Matrix room state is public to the room. Keep passwords and signed
    // invitation tokens exclusively in the message event.
    let url = format!("{base}/j/{code}");
    set_active_local_call(Some(ActiveCallSession {
        room_id: room_id.clone(),
        room_name,
        call_url: url.clone(),
        with_video,
        started_at_unix_secs: now_unix_secs(),
    }));
    publish_msc3401_call_membership(room_id, Some((base.to_owned(), url)), with_video);
}

pub(crate) fn left() {
    if let Some(prev) = active_local_call() {
        publish_msc3401_call_membership(prev.room_id, None, false);
    }
    clear_active_local_call();
}

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*

    mod.widgets.MeetSurface = View {
        width: Fill height: Fill flow: Overlay
        preparation := SolidView {
            width: Fill height: Fill flow: Down align: Align{x: 0.5}
            draw_bg +: {color: instance(mod.widgets.RINX_PAGE)}
            heading := Label { text: #(crate::i18n::tr("Meetings")) draw_text.color: mod.widgets.RINX_INK }
            View {
                width: Fill height: Fit padding: 8 spacing: 8
                display_name := TextInput { width: Fill empty_text: #(crate::i18n::tr("Your name")) }
                passcode := TextInput { is_password: true width: Fill empty_text: #(crate::i18n::tr("Meeting passcode")) }
            }
            lobby := PreJoinLobbyView {}
        }
        stage_container := SolidView {
            visible: false width: Fill height: Fill
            draw_bg +: {color: instance(mod.widgets.RINX_PAGE)}
            stage := MeetingStageView {}
        }
        pip_container := View {
            visible: false width: Fill height: Fill
            meeting_pip := MeetingMiniPipView {}
        }
    }

    mod.widgets.CallWindow = Window {
        window.inner_size: vec2(1120, 720)
        window.title: #(crate::i18n::tr("Meetings"))
        pass +: {clear_color: mod.widgets.RINX_PAGE}
        body +: { meeting_surface := mod.widgets.MeetSurface {} }
    }
    mod.widgets.CallWindowHost = #(CallWindowHost::register_widget(vm)) {}
}

#[derive(Script, WidgetRef, WidgetRegister)]
pub struct CallWindowHost {
    #[uid]
    uid: WidgetUid,
    #[source]
    source: ScriptObjectRef,
    #[rust]
    area: Area,
    #[rust]
    window: Option<WidgetRef>,
    #[rust]
    closing: bool,
    #[rust]
    focused: bool,
}

impl ScriptHook for CallWindowHost {
    fn on_after_apply(
        &mut self,
        vm: &mut ScriptVm,
        apply: &Apply,
        scope: &mut Scope,
        _value: ScriptValue,
    ) {
        if apply.is_script_reapply() {
            if let Some(window) = &mut self.window {
                let value = script_eval!(vm, { mod.widgets.CallWindow {} });
                window.script_apply(vm, apply, scope, value);
            }
        }
    }
}

impl WidgetNode for CallWindowHost {
    fn widget_uid(&self) -> WidgetUid {
        self.uid
    }
    fn area(&self) -> Area {
        self.area
    }
    fn walk(&mut self, _cx: &mut Cx) -> Walk {
        Walk::default()
    }
    fn redraw(&mut self, cx: &mut Cx) {
        if let Some(window) = self.window.as_ref() {
            window.redraw(cx);
        }
    }
    fn children(&self, visit: &mut dyn FnMut(LiveId, WidgetRef)) {
        if let Some(window) = self.window.as_ref() {
            visit(id!(call_window), window.clone());
        }
    }
}

impl Widget for CallWindowHost {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        let Some(window) = self.window.clone() else {
            return;
        };
        let window_id = window.as_window().window_id();
        match event {
            Event::WindowGotFocus(id) if Some(*id) == window_id => self.focused = true,
            Event::WindowLostFocus(id) if Some(*id) == window_id => self.focused = false,
            Event::KeyDown(_)
            | Event::KeyUp(_)
            | Event::TextInput(_)
            | Event::BackPressed { .. }
                if !self.focused =>
            {
                return;
            }
            _ => {}
        }
        let closed = matches!(event, Event::WindowClosed(e) if Some(e.window_id) == window_id);
        crate::shared::secondary_window::handle_event(cx, &window, event, scope, window_id);
        if closed {
            if !self.closing {
                cx.action(CallWindowAction::HangUp);
            }
            self.window = None;
            self.closing = false;
            self.focused = false;
            cx.widget_tree_mark_dirty(self.uid);
        }
    }

    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, _walk: Walk) -> DrawStep {
        if let Some(window) = self.window.as_ref() {
            crate::shared::secondary_window::draw(cx, window, scope)?;
        }
        DrawStep::done()
    }
}

impl CallWindowHostRef {
    pub(crate) fn open(&self, cx: &mut Cx) -> Option<WidgetRef> {
        let mut host = self.borrow_mut()?;
        if host.window.is_none() || host.closing {
            let window = cx.with_vm(|vm| {
                let value = script_eval!(vm, {mod.widgets.CallWindow {}});
                WidgetRef::script_from_value(vm, value)
            });
            host.window = Some(window);
            host.closing = false;
            host.focused = true;
            cx.widget_tree_mark_dirty(host.uid);
        }
        let window = host.window.as_ref()?;
        window.redraw(cx);
        Some(window.widget(cx, ids!(meeting_surface)))
    }

    pub(crate) fn compact(&self, cx: &mut Cx, compact: bool) {
        if let Some(host) = self.borrow()
            && let Some(window) = host.window.as_ref()
            && let Some(id) = window.as_window().window_id()
        {
            let size = if compact {
                dvec2(320., 200.)
            } else {
                dvec2(1120., 720.)
            };
            cx.push_unique_platform_op(CxOsOp::RestoreWindow(id));
            cx.push_unique_platform_op(CxOsOp::ResizeWindow(id, size));
            cx.push_unique_platform_op(CxOsOp::SetTopmost(id, compact));
            window.redraw(cx);
        }
    }

    pub(crate) fn close(&self, cx: &mut Cx) {
        if let Some(mut host) = self.borrow_mut()
            && !host.closing
            && let Some(window) = host.window.as_ref()
            && let Some(id) = window.as_window().window_id()
        {
            cx.push_unique_platform_op(CxOsOp::CloseWindow(id));
            host.closing = true;
        }
    }
}
