//! Standalone native OS Call Mini-Window (`CallWindowHost`) and active MatrixRTC
//! local session coordinator.
//!
//! When the user starts or joins an audio/video call from a room's header button
//! or active-call top banner, desktop builds open a dedicated floating native OS
//! window (`520 × 680`) hosting a native call control bar above the embedded
//! MatrixRTC / Element Call webview, while keeping the main chat window interactive.

use std::{
    sync::{LazyLock, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

use makepad_widgets::*;
use matrix_sdk::ruma::OwnedRoomId;

use crate::shared::web_browser::{WebBrowserAction, WebBrowserWidgetExt};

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

static ACTIVE_CALL: LazyLock<Mutex<Option<ActiveCallSession>>> =
    LazyLock::new(|| Mutex::new(None));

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
fn publish_msc3401_call_membership(room_id: OwnedRoomId, call_url: Option<String>, with_video: bool) {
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
            Some(focus_url) => serde_json::json!({
                "application": "m.call",
                "call_id": "",
                "scope": "m.room",
                "device_id": device_id,
                "expires": 14_400_000_u64,
                "foci_preferred": [
                    {
                        "type": "livekit",
                        "livekit_service_url": focus_url,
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

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*

    mod.widgets.CallMiniPanel = #(CallMiniPanel::register_widget(vm)) {
        width: Fill
        height: Fill
        flow: Down
        show_bg: true
        draw_bg.color: mod.widgets.RINX_PAGE

        call_header := SolidView {
            width: Fill
            height: Fit
            padding: Inset{left: 14, right: 14, top: 10, bottom: 10}
            flow: Right
            align: Align{y: 0.5}
            spacing: 10
            show_bg: true
            draw_bg +: { color: instance(mod.widgets.RINX_SURFACE) }

            live_dot := RoundedView {
                width: 10
                height: 10
                show_bg: true
                draw_bg +: {
                    color: mod.widgets.RINX_SUCCESS_FG
                    border_radius: 5.0
                }
            }

            title_col := View {
                width: Fill
                height: Fit
                flow: Down
                spacing: 2

                room_title := Label {
                    width: Fill
                    height: Fit
                    max_lines: 1
                    text_overflow: Ellipsis
                    padding: 0
                    draw_text +: {
                        color: mod.widgets.RINX_INK
                        text_style: theme.font_bold { font_size: mod.widgets.RINX_FONT_MD }
                    }
                    text: ""
                }

                mode_subtitle := Label {
                    width: Fill
                    height: Fit
                    max_lines: 1
                    padding: 0
                    draw_text +: {
                        color: mod.widgets.RINX_MUTED
                        text_style: theme.font_regular { font_size: mod.widgets.RINX_FONT_XS }
                    }
                    text: ""
                }
            }

            switch_mode_btn := RinxButton {
                width: Fit
                height: 30
                padding: Inset{left: 10, right: 10, top: 0, bottom: 0}
                text: #(crate::i18n::tr("Switch to Video")) i18n_text: "Switch to Video"
            }

            open_external_btn := RinxButton {
                width: Fit
                height: 30
                padding: Inset{left: 10, right: 10, top: 0, bottom: 0}
                text: #(crate::i18n::tr("Browser")) i18n_text: "Browser"
            }

            hangup_btn := RobrixNegativeIconButton {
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

        call_browser := WebBrowser {
            padding: Inset{top: 0, bottom: 0}
        }
    }

    mod.widgets.CallWindow = Window {
        window.inner_size: vec2(520, 680)
        window.title: #(crate::i18n::tr("Audio & Video Call"))
        pass.clear_color: #FFFFFF00
        caption_bar +: {
            draw_bg.color: mod.widgets.RINX_SURFACE
            caption_label +: {
                label +: {
                    draw_text +: { color: mod.widgets.RINX_INK }
                    text: #(crate::i18n::tr("Audio & Video Call")) i18n_text: "Audio & Video Call"
                }
            }
        }
        body +: {
            call_panel := mod.widgets.CallMiniPanel {}
        }
    }

    mod.widgets.CallWindowHost = #(CallWindowHost::register_widget(vm)) {}
}

#[derive(Script, ScriptHook, Widget)]
pub struct CallMiniPanel {
    #[source]
    source: ScriptObjectRef,
    #[deref]
    view: View,
    #[rust]
    session: Option<ActiveCallSession>,
}

impl Widget for CallMiniPanel {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        self.view.handle_event(cx, event, scope);
        if let Event::Actions(actions) = event {
            if self.view.button(cx, ids!(hangup_btn)).clicked(actions) {
                cx.action(CallWindowAction::HangUp);
                return;
            }
            if self.view.button(cx, ids!(open_external_btn)).clicked(actions)
                && let Some(session) = self.session.as_ref()
            {
                let _ = robius_open::Uri::new(&session.call_url).open();
            }
            if self.view.button(cx, ids!(switch_mode_btn)).clicked(actions)
                && let Some(session) = self.session.clone()
            {
                let toggled_video = !session.with_video;
                let updated_url = with_video_intent_param(&session.call_url, toggled_video);
                cx.action(CallWindowAction::Join {
                    room_id: session.room_id,
                    room_name: session.room_name,
                    call_url: updated_url,
                    with_video: toggled_video,
                });
            }
        }
    }

    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        self.view.draw_walk(cx, scope, walk)
    }
}

impl CallMiniPanel {
    pub fn start_session(&mut self, cx: &mut Cx, session: ActiveCallSession) {
        self.view
            .label(cx, ids!(room_title))
            .set_text(cx, &session.room_name);
        let subtitle = if session.with_video {
            crate::i18n::tr("MatrixRTC Video Call · Encrypted")
        } else {
            crate::i18n::tr("MatrixRTC Voice Call · Encrypted")
        };
        self.view
            .label(cx, ids!(mode_subtitle))
            .set_text(cx, &subtitle);
        let toggle_label = if session.with_video {
            crate::i18n::tr("Switch to Voice")
        } else {
            crate::i18n::tr("Switch to Video")
        };
        self.view
            .button(cx, ids!(switch_mode_btn))
            .set_text(cx, &toggle_label);
        if let Ok(parsed_url) = url::Url::parse(&session.call_url) {
            self.view.web_browser(cx, ids!(call_browser)).action(
                cx,
                ModalRef::default(),
                &WebBrowserAction::Open(parsed_url),
            );
        }
        self.session = Some(session);
        self.view.redraw(cx);
    }

    pub fn stop_session(&mut self, cx: &mut Cx) {
        self.view.web_browser(cx, ids!(call_browser)).action(
            cx,
            ModalRef::default(),
            &WebBrowserAction::Close,
        );
        self.session = None;
    }
}

impl CallMiniPanelRef {
    pub fn start_session(&self, cx: &mut Cx, session: ActiveCallSession) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.start_session(cx, session);
        }
    }
    pub fn stop_session(&self, cx: &mut Cx) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.stop_session(cx);
        }
    }
}

pub fn with_video_intent_param(raw_url: &str, with_video: bool) -> String {
    let Ok(mut parsed) = url::Url::parse(raw_url) else {
        return raw_url.to_owned();
    };
    if let Some(frag) = parsed.fragment().map(ToOwned::to_owned) {
        let base_frag = frag
            .replace("&intent=StartCallVideo", "")
            .replace("&intent=StartCallAudio", "");
        let intent = if with_video {
            "StartCallVideo"
        } else {
            "StartCallAudio"
        };
        let sep = if base_frag.contains('?') || base_frag.contains('&') {
            "&"
        } else {
            "?"
        };
        parsed.set_fragment(Some(&format!("{base_frag}{sep}intent={intent}")));
    }
    parsed.into()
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
        if matches!(event, Event::LiveEdit) {
            sync_title(cx, &window, crate::i18n::language());
        }
        if closed {
            if let Some(prev) = active_local_call() {
                publish_msc3401_call_membership(prev.room_id, None, false);
            }
            set_active_local_call(None);
            window
                .call_mini_panel(cx, ids!(call_panel))
                .stop_session(cx);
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

impl CallWindowHost {
    pub fn is_open(&self) -> bool {
        self.window.is_some() && !self.closing
    }

    pub fn action(&mut self, cx: &mut Cx, action: &CallWindowAction) {
        match action {
            CallWindowAction::HangUp => {
                self.close(cx);
            }
            CallWindowAction::Focus => {
                if let Some(window) = self.window.as_ref() {
                    window.redraw(cx);
                } else if let Some(active) = active_local_call() {
                    self.open_with_session(cx, active);
                }
            }
            CallWindowAction::Join {
                room_id,
                room_name,
                call_url,
                with_video,
            } => {
                let final_url = with_video_intent_param(call_url, *with_video);
                let session = ActiveCallSession {
                    room_id: room_id.clone(),
                    room_name: room_name.clone(),
                    call_url: final_url.clone(),
                    with_video: *with_video,
                    started_at_unix_secs: now_unix_secs(),
                };
                set_active_local_call(Some(session.clone()));
                publish_msc3401_call_membership(room_id.clone(), Some(final_url), *with_video);
                self.open_with_session(cx, session);
            }
        }
    }

    fn open_with_session(&mut self, cx: &mut Cx, session: ActiveCallSession) {
        if self.window.is_none() || self.closing {
            let window = cx.with_vm(|vm| {
                let template = vm.eval(script! { mod.widgets.CallWindow });
                WidgetRef::script_from_value(vm, template)
            });
            sync_title(cx, &window, crate::i18n::language());
            self.window = Some(window);
            self.closing = false;
            self.focused = true;
            cx.widget_tree_mark_dirty(self.uid);
        }
        let window = self.window.clone().unwrap();
        let window_title = format!("{} · {}", title(crate::i18n::language()), session.room_name);
        window.as_window().set_title(cx, &window_title);
        window
            .call_mini_panel(cx, ids!(call_panel))
            .start_session(cx, session);
        window.redraw(cx);
    }

    pub fn close(&mut self, cx: &mut Cx) {
        if let Some(prev) = active_local_call() {
            publish_msc3401_call_membership(prev.room_id, None, false);
        }
        set_active_local_call(None);
        let Some(window) = self.window.as_ref() else {
            return;
        };
        window
            .call_mini_panel(cx, ids!(call_panel))
            .stop_session(cx);
        if !self.closing {
            if let Some(window_id) = window.as_window().window_id() {
                cx.push_unique_platform_op(CxOsOp::CloseWindow(window_id));
            }
            self.closing = true;
        }
    }
}

fn title(language: crate::i18n::Language) -> &'static str {
    crate::i18n::text_for(language, "Audio & Video Call")
}

fn sync_title(cx: &mut Cx, window: &WidgetRef, language: crate::i18n::Language) {
    window.as_window().set_title(cx, title(language));
}

impl CallWindowHostRef {
    pub fn is_open(&self) -> bool {
        self.borrow().is_some_and(|inner| inner.is_open())
    }
    pub fn action(&self, cx: &mut Cx, action: &CallWindowAction) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.action(cx, action);
        }
    }
    pub fn close(&self, cx: &mut Cx) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.close(cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Language;

    #[test]
    fn call_window_title_and_intent_fragment_work_cleanly() {
        assert_eq!(title(Language::English), "Audio & Video Call");
        assert_eq!(title(Language::Chinese), "音视频通话");
        let base = "https://call.example.org/room/#?roomId=!abc:example.org";
        let video = with_video_intent_param(base, true);
        assert!(video.ends_with("&intent=StartCallVideo"), "got {video}");
        let voice = with_video_intent_param(&video, false);
        assert!(voice.ends_with("&intent=StartCallAudio") && !voice.contains("StartCallVideo"), "got {voice}");
    }
}
