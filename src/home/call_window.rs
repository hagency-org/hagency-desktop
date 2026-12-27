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
            width: Fill height: Fill
            draw_bg +: {color: instance(#xEEF2F7)} // theme-content: match fixed PreJoinLobbyView canvas
            lobby := PreJoinLobbyView {}
        }
        stage_container := SolidView {
            visible: false width: Fill height: Fill
            draw_bg +: {color: #x101722} // theme-content: match Hagency dark video stage canvas
            stage := MeetingStageView {}
        }
        pip_container := View {
            visible: false width: Fill height: Fill
            meeting_pip := MeetingMiniPipView {}
        }
    }

    mod.widgets.MeetDialogs = set_type_default() do #(MeetDialogs::register_widget(vm)) {
        ..mod.widgets.View
        width: Fill height: Fill flow: Overlay
        join_dialog := JoinMeetingDialogView {}
        schedule_dialog := ScheduleMeetingDialogView {visible: false}
    }
    mod.widgets.MeetDialogWindow = Window {
        window.inner_size: vec2(408, 536)
        window.title: #(crate::i18n::tr("Join Meeting"))
        pass +: {clear_color: #xFFFFFF} // theme-content: match the meeting dialog canvas
        body +: { dialogs := mod.widgets.MeetDialogs {} }
    }
    mod.widgets.PipWindow = Window {
        show_caption_bar: false
        chrome: WindowChrome.None
        drag: WindowDrag.Window
        window.inner_size: vec2(320, 180)
        window.topmost: true
        window.title: #(crate::i18n::tr("Meetings"))
        pass +: {clear_color: #x101722} // theme-content: match Hagency dark video stage canvas
        body +: { meeting_pip := MeetingMiniPipView {} }
    }
    mod.widgets.CallWindow = Window {
        caption_bar +: {
            draw_bg +: {color: instance(#xEEF2F7)} // theme-content: match fixed PreJoinLobbyView canvas
            caption_label +: {label +: {draw_text +: {color: #x334155}}} // theme-content: contrasting caption on PreJoinLobbyView canvas
        }
        window.inner_size: vec2(1180, 760)
        window.title: #(crate::i18n::tr("Meetings"))
        pass +: {clear_color: #xEEF2F7} // theme-content: match fixed PreJoinLobbyView canvas
        body +: { meeting_surface := mod.widgets.MeetSurface {} }
    }
    mod.widgets.CallWindowHost = #(CallWindowHost::register_widget(vm)) {}
}

// Desktop windows and mobile overlays dispatch through the same form guard.
#[derive(Script, ScriptHook, Widget)]
pub struct MeetDialogs {
    #[deref]
    view: View,
    #[rust]
    join_pending: bool,
}

impl MeetDialogs {
    pub(super) fn set_join_pending(&mut self, cx: &mut Cx, pending: bool, label: &str) {
        let join = self.view.widget(cx, ids!(join_dialog));
        if !join.visible() {
            return;
        }
        self.join_pending = pending;
        if pending
            && let Some(mut form) = join.borrow_mut::<hagency_meet_ui::JoinMeetingDialogView>()
        {
            form.set_error(cx, "");
        }
        for id in [id!(connect_audio), id!(mic_on), id!(camera_on)] {
            join.widget(cx, &[id]).set_disabled(cx, pending);
        }
        for id in [id!(code), id!(display_name), id!(passcode)] {
            join.widget(cx, &[id]).set_disabled(cx, pending);
            join.text_input(cx, &[id]).set_is_read_only(cx, pending);
        }
        join.button(cx, ids!(fill_code)).set_enabled(cx, !pending);
        let submit = join.button(cx, ids!(submit));
        submit.set_text(cx, label);
        submit.set_enabled(
            cx,
            !pending
                && hagency_meet_proto::MeetingCode::parse(&join.widget(cx, ids!(code)).text())
                    .is_ok()
                && !join.widget(cx, ids!(display_name)).text().trim().is_empty(),
        );
    }
}

impl Widget for MeetDialogs {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        // Disabled checkbox styling alone does not block pointer or keyboard hits.
        if self.join_pending
            && !matches!(
                event,
                Event::Actions(_) | Event::NextFrame(_) | Event::Timer(_)
            )
        {
            self.view
                .widget(cx, ids!(join_dialog.cancel))
                .handle_event(cx, event, scope);
            return;
        }
        self.view.handle_event(cx, event, scope);
        if self.join_pending && matches!(event, Event::Actions(_)) {
            // JoinMeetingDialogView validates (and may enable submit) after
            // Coordinator::actions. Keep cancel live but veto re-submission.
            self.view
                .button(cx, ids!(join_dialog.submit))
                .set_enabled(cx, false);
        }
    }

    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        self.view.draw_walk(cx, scope, walk)
    }
}

struct ClosingWindow {
    widget: WidgetRef,
    id: WindowId,
    close_retried_after_geom: bool,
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
    dialog: Option<WidgetRef>,
    #[rust]
    pip: Option<WidgetRef>,
    #[rust]
    is_compact: bool,
    #[rust]
    hide_main_when_created: bool,
    #[rust]
    finalizing: Option<WidgetRef>,
    #[rust]
    focused: Option<WindowId>,
    #[rust]
    closing: Vec<ClosingWindow>,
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
        for w in [self.visible_call(), &self.dialog].into_iter().flatten() {
            w.redraw(cx);
        }
    }
    fn children(&self, visit: &mut dyn FnMut(LiveId, WidgetRef)) {
        for (id, w) in [
            (id!(call_window), &self.window),
            (id!(meet_dialog), &self.dialog),
            (id!(pip_window), &self.pip),
        ] {
            if let Some(w) = w {
                visit(id, w.clone());
            }
        }
    }
}

impl CallWindowHost {
    fn visible_call(&self) -> &Option<WidgetRef> {
        if self.is_compact {
            &self.pip
        } else {
            &self.window
        }
    }

    fn finish_pending_hide(&mut self, cx: &mut Cx) {
        if self.hide_main_when_created
            && self.is_compact
            && let Some(main) = &self.window
            && let Some(id) = main.as_window().window_id()
            && cx.windows[id].is_created
        {
            main.as_window().set_visible(cx, false);
            self.hide_main_when_created = false;
        }
    }

    // Closing is asynchronous. Retain the native window ID until the OS
    // confirms closure so a new stage cannot reuse its dialog's ID.
    fn retire(&mut self, cx: &mut Cx, window: WidgetRef) {
        let handle = window.as_window();
        // Even a queued CreateWindow can still be followed by CloseWindow
        // in this frame. Keep its ID alive across a rapid PiP round trip.
        handle.set_visible(cx, false);
        handle.close(cx);
        if let Some(id) = handle.window_id() {
            self.closing.push(ClosingWindow {
                widget: window,
                id,
                close_retried_after_geom: false,
            });
        }
    }
}

impl Widget for CallWindowHost {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        self.finish_pending_hide(cx);
        let retiring_id = match event {
            Event::WindowGeomChange(e) => Some(e.window_id),
            Event::WindowGotFocus(id) => Some(*id),
            Event::WindowClosed(e) => Some(e.window_id),
            _ => None,
        };
        if let Some(id) = retiring_id
            && let Some(index) = self.closing.iter().position(|w| w.id == id)
        {
            if matches!(event, Event::WindowClosed(_)) {
                let w = self.closing.swap_remove(index);
                crate::shared::secondary_window::handle_event(
                    cx,
                    &w.widget,
                    event,
                    scope,
                    Some(id),
                );
            } else {
                let w = &mut self.closing[index];
                let handle = w.widget.as_window();
                handle.set_visible(cx, false);
                // HAL can drop a close between CreateWindow and the first
                // geometry confirmation, even when is_created is already true.
                if matches!(event, Event::WindowGeomChange(_)) && !w.close_retried_after_geom {
                    handle.close(cx);
                    w.close_retried_after_geom = true;
                }
            }
            return;
        }
        for (index, slot) in [
            &mut self.window,
            &mut self.dialog,
            &mut self.pip,
            &mut self.finalizing,
        ]
        .into_iter()
        .enumerate()
        {
            let Some(window) = slot.as_ref() else {
                continue;
            };
            let id = window.as_window().window_id();
            match event {
                Event::WindowGotFocus(w) if Some(*w) == id && index == 0 && self.is_compact => {
                    window.as_window().set_visible(cx, false);
                    continue;
                }
                Event::WindowGotFocus(w) if Some(*w) == id => self.focused = id,
                Event::WindowLostFocus(w) if Some(*w) == self.focused => self.focused = None,
                Event::KeyDown(_)
                | Event::KeyUp(_)
                | Event::TextInput(_)
                | Event::BackPressed { .. }
                    if self.focused != id =>
                {
                    continue;
                }
                Event::WindowCloseRequested(e) if Some(e.window_id) == id => {
                    e.accept_close.set(false);
                    match index {
                        0 => cx.action(CallWindowAction::HangUp),
                        1 => cx.action(hagency_meet_ui::MeetUiAction::CloseModalDialog),
                        2 => cx.action(hagency_meet_ui::MeetUiAction::RestoreFromPiP),
                        _ => {}
                    }
                    continue;
                }
                _ => {}
            }
            crate::shared::secondary_window::handle_event(cx, window, event, scope, id);
            if matches!(event, Event::WindowClosed(e) if Some(e.window_id)==id) {
                *slot = None;
                if index == 0 {
                    cx.action(CallWindowAction::HangUp);
                }
                if index == 1 {
                    cx.action(hagency_meet_ui::MeetUiAction::CloseModalDialog);
                }
                if index == 2 && self.is_compact {
                    cx.action(hagency_meet_ui::MeetUiAction::RestoreFromPiP);
                }
                cx.widget_tree_mark_dirty(self.uid);
            }
        }
    }
    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, _walk: Walk) -> DrawStep {
        self.finish_pending_hide(cx);
        for w in [self.visible_call(), &self.dialog].into_iter().flatten() {
            crate::shared::secondary_window::draw(cx, w, scope)?;
        }
        DrawStep::done()
    }
}

impl CallWindowHostRef {
    pub(crate) fn window_widget(&self) -> Option<WidgetRef> {
        self.borrow()?.window.clone()
    }
    pub(crate) fn open(&self, cx: &mut Cx) -> Option<WidgetRef> {
        let mut host = self.borrow_mut()?;
        // Lookup while compact must not reactivate the parked window.
        // Explicit Focus goes through compact(false) on the coordinator.
        if host.is_compact {
            let pip = host.pip.as_ref()?;
            pip.as_window().set_visible(cx, true);
            pip.redraw(cx);
            return Some(host.window.as_ref()?.widget(cx, ids!(meeting_surface)));
        }
        if host.window.is_none() {
            host.window = Some(cx.with_vm(|vm| {
                let value = script_eval!(vm,{mod.widgets.CallWindow {}});
                WidgetRef::script_from_value(vm, value)
            }));
            host.focused = host.window.as_ref()?.as_window().window_id();
            cx.widget_tree_mark_dirty(host.uid);
        }
        let window = host.window.as_ref()?;
        window.redraw(cx);
        Some(window.widget(cx, ids!(meeting_surface)))
    }
    // A new CallWindow starts on the lobby canvas. Apply the stage colors
    // before the first draw, including when promoting an existing lobby.
    pub(crate) fn use_stage_canvas(&self, cx: &mut Cx) {
        if let Some(mut window) = self.window_widget() {
            script_apply_eval!(cx, window, {
                pass.clear_color: #x101722 // theme-content: match Hagency dark video stage canvas
            });
            // The stock caption and its label are child widgets, not Window fields.
            let mut caption = window.widget(cx, ids!(caption_bar));
            script_apply_eval!(cx, caption, {
                draw_bg.color: #x101722 // theme-content: match Hagency dark video stage canvas
            });
            let mut label = caption.widget(cx, ids!(caption_label.label));
            script_apply_eval!(cx, label, {
                draw_text.color: #x94A3B8 // theme-content: video stage caption
            });
            window.redraw(cx);
        }
    }

    pub(crate) fn open_dialog(&self, cx: &mut Cx) -> Option<WidgetRef> {
        let mut host = self.borrow_mut()?;
        let w = host
            .dialog
            .get_or_insert_with(|| {
                cx.with_vm(|vm| {
                    let v = script_eval!(vm,{mod.widgets.MeetDialogWindow {}});
                    WidgetRef::script_from_value(vm, v)
                })
            })
            .clone();
        host.focused = w.as_window().window_id();
        cx.widget_tree_mark_dirty(host.uid);
        w.as_window().set_visible(cx, true);
        w.redraw(cx);
        Some(w.widget(cx, ids!(dialogs)))
    }
    pub(crate) fn close_dialog(&self, cx: &mut Cx) {
        if let Some(mut h) = self.borrow_mut()
            && let Some(w) = h.dialog.take()
        {
            h.retire(cx, w);
            cx.widget_tree_mark_dirty(h.uid);
        }
    }
    pub(crate) fn compact(&self, cx: &mut Cx, compact: bool) -> Option<WidgetRef> {
        let mut h = self.borrow_mut()?;
        let window = h.window.clone()?;
        h.is_compact = compact;
        if !compact {
            h.hide_main_when_created = false;
            if let Some(pip) = h.pip.take() {
                h.retire(cx, pip);
                cx.widget_tree_mark_dirty(h.uid);
            }
            window.as_window().set_visible(cx, true);
            h.focused = window.as_window().window_id();
            window.redraw(cx);
            return None;
        }
        h.hide_main_when_created = window
            .as_window()
            .window_id()
            .is_some_and(|id| !cx.windows[id].is_created);
        window.as_window().set_visible(cx, false);
        if h.pip.is_none() {
            let pip = cx.with_vm(|vm| {
                let value = script_eval!(vm,{mod.widgets.PipWindow {}});
                WidgetRef::script_from_value(vm, value)
            });
            #[cfg(target_os = "macos")]
            {
                use makepad_widgets::makepad_platform::{
                    MacosWindowConfig, MacosWindowKind, MacosWindowChrome, MacosWindowLevel,
                };
                pip.as_window().configure_macos_window(
                    cx,
                    MacosWindowConfig {
                        kind: MacosWindowKind::FloatingPanel,
                        chrome: MacosWindowChrome::Borderless,
                        level: MacosWindowLevel::Floating,
                        closable: false,
                        miniaturizable: false,
                        resizable: false,
                        join_all_spaces: true,
                        full_screen_auxiliary: true,
                        ..Default::default()
                    },
                );
            }
            h.pip = Some(pip);
            cx.widget_tree_mark_dirty(h.uid);
        }
        let pip = h.pip.clone()?;
        h.focused = pip.as_window().window_id();
        pip.as_window().set_visible(cx, true);
        pip.redraw(cx);
        Some(pip.widget(cx, ids!(meeting_pip)))
    }
    pub(crate) fn finish_recording(&self, cx: &mut Cx) {
        if let Some(mut h) = self.borrow_mut()
            && let Some(w) = h.finalizing.take()
        {
            h.retire(cx, w);
        }
    }
    pub(crate) fn park_recording(&self, cx: &mut Cx) {
        if let Some(mut h) = self.borrow_mut()
            && let Some(w) = h.window.take()
        {
            w.as_window().set_visible(cx, false);
            h.finalizing = Some(w);
            cx.widget_tree_mark_dirty(h.uid);
        }
    }
    pub(crate) fn close(&self, cx: &mut Cx) {
        if let Some(mut h) = self.borrow_mut() {
            for w in [h.window.take(), h.pip.take()].into_iter().flatten() {
                h.retire(cx, w);
            }
            h.is_compact = false;
            h.hide_main_when_created = false;
            h.focused = None;
            cx.widget_tree_mark_dirty(h.uid);
        }
    }
}

#[cfg(test)]
impl CallWindowHostRef {
    pub(crate) fn assert_canvas(&self, cx: &mut Cx, stage: bool) {
        let window = self.window_widget().unwrap();
        let id = window.as_window().window_id().unwrap();
        // Attach the real render pass without waiting for a draw.
        window.handle_event(cx, &Event::Signal, &mut Scope::empty());
        let pass = cx.windows[id].main_pass_id.unwrap();
        let expected = if stage {
            0xff101722 // theme-content: match Hagency dark video stage canvas
        } else {
            0xffeef2f7 // theme-content: match fixed PreJoinLobbyView canvas
        };
        assert_eq!(crate::theme::argb(cx.passes[pass].clear_color), expected);
        let mut bg = [0.; 4];
        let caption = window.view(cx, ids!(caption_bar));
        caption
            .borrow()
            .unwrap()
            .draw_bg
            .draw_vars
            .get_instance(cx, id!(color), &mut bg);
        assert_eq!(
            crate::theme::argb(vec4(bg[0], bg[1], bg[2], bg[3])),
            expected
        );
        let ink = window
            .label(cx, ids!(caption_bar.caption_label.label))
            .borrow()
            .unwrap()
            .draw_text
            .color;
        assert_eq!(
            crate::theme::argb(ink),
            if stage {
                0xff94a3b8 // theme-content: video stage caption
            } else {
                0xff334155 // theme-content: contrasting caption on PreJoinLobbyView canvas
            }
        );
        assert_eq!(window.widget(cx, ids!(preparation)).visible(), !stage);
        assert_eq!(window.widget(cx, ids!(stage_container)).visible(), stage);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lobby_and_stage_canvas_match_their_content_in_both_appearances() {
        use crate::theme::{Appearance, Selection};
        for appearance in [Appearance::Light, Appearance::Dark] {
            let mut cx = Cx::new(Box::new(|_, _| {}));
            let ui = cx.with_vm(|vm| {
                crate::theme::tests::install(
                    vm,
                    Selection {
                        appearance,
                        ..Default::default()
                    },
                );
                crate::app::register_widgets(vm);
                let v =
                    script_eval!(vm, {mod.widgets.View { host := mod.widgets.CallWindowHost {} }});
                WidgetRef::script_from_value(vm, v)
            });
            let host = ui.call_window_host(&cx, ids!(host));
            let page = host.open(&mut cx).unwrap();
            host.assert_canvas(&mut cx, false);
            host.use_stage_canvas(&mut cx);
            page.widget(&cx, ids!(preparation))
                .set_visible(&mut cx, false);
            page.widget(&cx, ids!(stage_container))
                .set_visible(&mut cx, true);
            host.assert_canvas(&mut cx, true);
        }
    }

    #[test]
    fn compact_before_native_creation_hides_main_and_retires_panel_on_restore() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let ui = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            let value =
                script_eval!(vm, {mod.widgets.View { host := mod.widgets.CallWindowHost {} }});
            WidgetRef::script_from_value(vm, value)
        });
        let host = ui.call_window_host(&cx, ids!(host));
        let surface = host.open(&mut cx).unwrap();
        let main = host
            .window_widget()
            .unwrap()
            .as_window()
            .window_id()
            .unwrap();
        assert!(!cx.windows[main].is_created);
        host.compact(&mut cx, true).unwrap();
        assert_eq!(
            host.open(&mut cx).unwrap().widget_uid(),
            surface.widget_uid()
        );
        {
            let mut h = host.borrow_mut().unwrap();
            assert!(h.is_compact && h.hide_main_when_created);
            let panel = h.pip.as_ref().unwrap().as_window().window_id();
            assert_ne!(panel, Some(main));
            assert_eq!(h.focused, panel);
            assert_eq!(
                h.visible_call().as_ref().unwrap().as_window().window_id(),
                panel
            );
            cx.windows[main].is_created = true;
            h.finish_pending_hide(&mut cx);
            assert!(!h.hide_main_when_created);
        }
        assert!(host.compact(&mut cx, false).is_none());
        {
            let h = host.borrow().unwrap();
            assert!(!h.is_compact && h.pip.is_none());
            assert_eq!(h.focused, Some(main));
            assert_eq!(
                h.visible_call().as_ref().unwrap().as_window().window_id(),
                Some(main)
            );
        }
        let actions = cx.capture_actions(|cx| {
            let mut h = host.borrow_mut().unwrap();
            assert_eq!(h.closing.len(), 1);
            let id = h.closing[0].id;
            cx.windows[id].is_created = true;
            let mut scope = Scope::empty();
            h.handle_event(cx, &Event::WindowGotFocus(id), &mut scope);
            assert_eq!(h.focused, Some(main));
            assert!(!h.closing[0].close_retried_after_geom);
            let geom = Event::WindowGeomChange(WindowGeomChangeEvent {
                window_id: id,
                old_geom: WindowGeom::default(),
                new_geom: WindowGeom::default(),
            });
            h.handle_event(cx, &geom, &mut scope);
            assert!(h.closing[0].close_retried_after_geom);
            h.handle_event(cx, &geom, &mut scope);
            assert_eq!(h.closing.len(), 1);
            cx.windows[id].is_created = false;
            h.handle_event(
                cx,
                &Event::WindowClosed(WindowClosedEvent { window_id: id }),
                &mut scope,
            );
            assert!(h.closing.is_empty());
        });
        assert!(!actions.iter().any(|a| matches!(
            a.downcast_ref::<CallWindowAction>(),
            Some(CallWindowAction::HangUp)
        )));
        cx.windows[main].is_created = false;
        host.close(&mut cx);
    }
}
