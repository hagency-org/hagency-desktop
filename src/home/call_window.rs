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

    let CopilotButton = ButtonFlat {
        width: Fit height: 30 margin: 0 padding: Inset{left: 10 right: 10}
        draw_text +: {color: #xEDF2FA color_hover: #xFFFFFF color_down: #xFFFFFF text_style +: {font_size: 10.5}} // theme-content: desktop control overlay
        draw_bg +: {border_radius: 15 border_size: 0 color: #x09616F color_default: #x09616F color_hover: #x0B7987 color_down: #x075260} // theme-content: desktop control overlay
    }
    let CopilotLabel = Label {
        width: Fill padding: 0 max_lines: 1 text_overflow: TextOverflow.Ellipsis
        draw_text +: {color: #xEDF2FA text_style +: {font_size: 10.5}} // theme-content: desktop control overlay
    }
    mod.widgets.MeetStageLayer = set_type_default() do #(MeetStageLayer::register_widget(vm)) {
        ..mod.widgets.SolidView
    }
    mod.widgets.MeetSurface = View {
        width: Fill height: Fill flow: Overlay
        preparation := SolidView {
            width: Fill height: Fill
            draw_bg +: {color: instance(mod.widgets.RINX_PAGE)}
            lobby := PreJoinLobbyView {}
        }
        stage_container := mod.widgets.MeetStageLayer {
            visible: false width: Fill height: Fill
            draw_bg +: {color: #x101722} // theme-content: match Hagency dark video stage canvas
            flow: Overlay
            stage := MeetingStageView {}
            place_copilot := TurtleStep {}
            copilot_entry := View {
                width: Fit height: Fit margin: Inset{top: 68 left: 20}
                open_copilot := CopilotButton {text: #(crate::i18n::tr("Remote desktop · Freefall"))}
            }
            copilot_container := SolidView {
                visible: false width: Fill height: Fill flow: Down
                draw_bg +: {color: #x101722} // theme-content: video stage canvas
                copilot_header := SolidView {
                    width: Fill height: 38 flow: Right align: Align{y: 0.5} spacing: 8 padding: Inset{left: 10 right: 8}
                    draw_bg +: {color: #x1B2636} // theme-content: desktop control overlay
                    View {
                        width: Fill height: Fit flow: Down spacing: 1
                        copilot_title := CopilotLabel {text: #(crate::i18n::tr("Remote desktop · Freefall co-pilot"))}
                        copilot_hint := CopilotLabel {text: #(crate::i18n::tr("Local desktop preview")) draw_text +: {color: #x94A3B8 text_style +: {font_size: 9.}}} // theme-content: desktop control overlay
                    }
                    close_copilot := CopilotButton {text: #(crate::i18n::tr("Back to meeting"))}
                }
                copilot_notice := CopilotLabel {
                    visible: false max_lines: 4 padding: Inset{left: 10 right: 10 top: 6 bottom: 6}
                }
                control_prompt := SolidView {
                    visible: false width: Fill height: 38 flow: Right align: Align{y: 0.5} spacing: 5 padding: Inset{left: 10 right: 8}
                    draw_bg +: {color: #x1B2636} // theme-content: desktop control overlay
                    control_requester := CopilotLabel {}
                    approve_control := CopilotButton {text: #(crate::i18n::tr("Allow control"))}
                    deny_control := CopilotButton {text: #(crate::i18n::tr("Deny"))}
                }
                copilot := RemoteDesktopCopilotView {width: Fill height: Fill}
            }
        }
        pip_container := View {
            visible: false width: Fill height: Fill
            meeting_pip := MeetingMiniPipView {}
        }
    }

    mod.widgets.MeetDialogs = View {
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
            draw_bg +: {color: #x101722} // theme-content: match Hagency dark video stage canvas
            caption_label +: {label +: {draw_text +: {color: #x94A3B8}}} // theme-content: video stage caption
        }
        window.inner_size: vec2(1180, 760)
        window.title: #(crate::i18n::tr("Meetings"))
        pass +: {clear_color: #x101722} // theme-content: match Hagency dark video stage canvas
        body +: { meeting_surface := mod.widgets.MeetSurface {} }
    }
    mod.widgets.CallWindowHost = #(CallWindowHost::register_widget(vm)) {}
}

// The stage decides whether its drawer replaces the video canvas during
// layout. Position the entry after that decision, in the same draw pass.
#[derive(Script, ScriptHook, Widget)]
pub struct MeetStageLayer {
    #[deref]
    view: View,
}

impl Widget for MeetStageLayer {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        self.view.handle_event(cx, event, scope);
    }

    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        while let Some(step) = self.view.draw_walk(cx, scope, walk).step() {
            if step != self.view.widget(cx, ids!(place_copilot)) {
                return DrawStep::make_step_here(step);
            }
            let stage = self.view.widget(cx, ids!(stage));
            let entry = self.view.view(cx, ids!(copilot_entry));
            let show = stage.visible()
                && stage.widget(cx, ids!(canvas)).visible()
                && !self.view.widget(cx, ids!(copilot_container)).visible();
            entry.set_visible(cx, show);
            if show && let Some(mut entry) = entry.borrow_mut() {
                let safe = cx.display_context.safe_area_insets;
                // Compact and narrow headers grow beyond the desktop's 44pt.
                let header = stage.widget(cx, ids!(header)).walk(cx).height;
                let extra = match header {
                    Size::Fixed(height) => (height - 44.).max(0.),
                    _ => 0.,
                };
                let sharing = stage.widget(cx, ids!(share_banner)).visible();
                entry.walk.margin.left = safe.left + 20.;
                entry.walk.margin.top = safe.top + extra + if sharing { 118. } else { 68. };
            }
        }
        DrawStep::done()
    }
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
    finalizing: Option<WidgetRef>,
    #[rust]
    focused: Option<WindowId>,
    #[rust]
    closing: Vec<WidgetRef>,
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
        for w in [&self.window, &self.dialog, &self.pip]
            .into_iter()
            .flatten()
        {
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
    // Closing is asynchronous. Retain the native window ID until the OS
    // confirms closure so a new stage cannot reuse its dialog's ID.
    fn retire(&mut self, cx: &mut Cx, window: WidgetRef) {
        let handle = window.as_window();
        let created = handle
            .window_id()
            .is_some_and(|id| cx.windows[id].is_created);
        handle.close(cx);
        if created {
            self.closing.push(window);
        }
    }
}

impl Widget for CallWindowHost {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        if let Event::WindowClosed(e) = event
            && let Some(index) = self
                .closing
                .iter()
                .position(|w| w.as_window().window_id() == Some(e.window_id))
        {
            let w = self.closing.swap_remove(index);
            crate::shared::secondary_window::handle_event(cx, &w, event, scope, Some(e.window_id));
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
                cx.widget_tree_mark_dirty(self.uid);
            }
        }
    }
    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, _walk: Walk) -> DrawStep {
        for w in [&self.window, &self.dialog, &self.pip]
            .into_iter()
            .flatten()
        {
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
        if compact && h.pip.is_none() {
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
        window.as_window().set_visible(cx, !compact);
        if !compact {
            window.redraw(cx);
        }
        let pip = h.pip.as_ref()?;
        pip.as_window().set_visible(cx, compact);
        if compact {
            pip.redraw(cx);
        }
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
            h.focused = None;
            cx.widget_tree_mark_dirty(h.uid);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use makepad_widgets::makepad_draw::cx_draw::CxDraw;

    #[test]
    fn copilot_entry_tracks_the_canvas_below_the_header_and_share_banner() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let page = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            let value = script_eval!(vm, { mod.widgets.MeetSurface {} });
            WidgetRef::script_from_value(vm, value)
        });
        page.widget(&cx, ids!(preparation))
            .set_visible(&mut cx, false);
        page.widget(&cx, ids!(stage_container))
            .set_visible(&mut cx, true);
        let stage = page.widget(&cx, ids!(stage));
        let entry = page.widget(&cx, ids!(copilot_entry));
        let pass = DrawPass::new(&mut cx);
        let mut list = DrawList2d::new(&mut cx);
        let mut draw = |cx: &mut Cx, width| {
            let size = dvec2(width, 760.);
            cx.redraw_all();
            pass.set_size(cx, size);
            let event = std::mem::take(&mut cx.new_draw_event);
            let mut draw = CxDraw::new(cx, &event);
            let mut cx = Cx2d::new(&mut draw);
            cx.begin_pass(&pass, None);
            list.begin_always(&mut cx);
            cx.begin_root_turtle(size, Layout::flow_overlay());
            page.draw_all(&mut cx, &mut Scope::empty());
            cx.end_pass_sized_turtle();
            list.end(&mut cx);
            cx.end_pass(&pass);
        };
        let click = |cx: &mut Cx, id| {
            let uid = stage.button(cx, &[id]).widget_uid();
            let actions = cx.capture_actions(|cx| {
                cx.widget_action(uid, ButtonAction::Clicked(KeyModifiers::default()))
            });
            stage.handle_event(cx, &Event::Actions(actions), &mut Scope::empty());
        };
        draw(&mut cx, 1180.);
        for id in [id!(advisor_btn), id!(members), id!(chat)] {
            click(&mut cx, id);
            draw(&mut cx, 1180.);
            assert!(entry.visible() && stage.widget(&cx, ids!(drawer)).visible());
            let button = entry.area().rect(&cx);
            assert_eq!(button.pos, dvec2(20., 68.));
            assert!(
                button.pos.x + button.size.x
                    < stage.widget(&cx, ids!(close_panel)).area().rect(&cx).pos.x
            );
            draw(&mut cx, 375.);
            assert!(!entry.visible());
            click(&mut cx, id!(close_panel));
            draw(&mut cx, 375.);
            let header = stage.widget(&cx, ids!(header)).area().rect(&cx);
            assert!(
                entry.visible() && entry.area().rect(&cx).pos.y >= header.pos.y + header.size.y
            );
        }
        stage
            .borrow_mut::<hagency_meet_ui::MeetingStageView>()
            .unwrap()
            .set_media(&mut cx, false, false, true);
        for width in [1180., 740., 375.] {
            draw(&mut cx, width);
            let banner = stage.widget(&cx, ids!(share_banner)).area().rect(&cx);
            let button = entry.area().rect(&cx);
            assert!(banner.size.y > 0. && button.pos.y >= banner.pos.y + banner.size.y);
            if width == 1180. {
                assert_eq!(button.pos, dvec2(20., 118.));
            }
        }
        page.widget(&cx, ids!(copilot_container))
            .set_visible(&mut cx, true);
        draw(&mut cx, 1180.);
        assert!(!entry.visible());
    }
}
