use makepad_widgets::*;
use ::hagency::agent_run_controls::Activity;
use crate::shared::html_or_plaintext::HtmlOrPlaintextWidgetExt;
use crate::hagency::{
    run_controls::{self, Entry},
};

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*

    let RunSecondaryButton = RinxFocusButton {
        grab_key_focus: false
        width: Fit height: 32 min_height: 0
        spacing: 0
        padding: Inset{left: 11 right: 11 top: 0 bottom: 0}
        icon_walk: Walk{width: 0 height: 0}
        draw_bg +: {
            color: mod.widgets.RINX_SURFACE
            color_hover: mod.widgets.RINX_HOVER
            color_down: mod.widgets.RINX_PRESSED
            color_focus: mod.widgets.RINX_SURFACE
            color_disabled: mod.widgets.RINX_FIELD
            color_2: vec4(-1.0, -1.0, -1.0, -1.0)
            border_radius: 3.0
            border_size: 1.0
            border_color: mod.widgets.RINX_BORDER
            border_color_hover: mod.widgets.RINX_BORDER
            border_color_down: mod.widgets.RINX_BORDER
            border_color_focus: mod.widgets.RINX_ACCENT
        }
        draw_text +: {
            color: mod.widgets.RINX_INK
            color_hover: mod.widgets.RINX_INK
            color_down: mod.widgets.RINX_INK
            color_focus: mod.widgets.RINX_INK
            color_disabled: mod.widgets.RINX_DISABLED
            text_style: theme.font_regular {font_size: (11.0 * mod.widgets.RINX_TEXT_SCALE)}
        }
    }

    let RunPrimaryButton = RunSecondaryButton {
        draw_bg +: {
            color: mod.widgets.RINX_ACCENT
            color_hover: mod.widgets.RINX_ACCENT_HOVER
            color_down: mod.widgets.RINX_ACCENT_DOWN
            color_focus: mod.widgets.RINX_ACCENT
            border_color: mod.widgets.RINX_ACCENT
            border_color_hover: mod.widgets.RINX_ACCENT_HOVER
            border_color_down: mod.widgets.RINX_ACCENT_DOWN
            border_color_focus: mod.widgets.RINX_ACCENT
        }
        draw_text +: {
            color: mod.widgets.RINX_ON_ACCENT
            color_hover: mod.widgets.RINX_ON_ACCENT
            color_down: mod.widgets.RINX_ON_ACCENT
            color_focus: mod.widgets.RINX_ON_ACCENT
            text_style: theme.font_bold {font_size: (11.0 * mod.widgets.RINX_TEXT_SCALE)}
        }
    }

    let RunDangerButton = RunSecondaryButton {
        draw_bg +: {
            color: mod.widgets.RINX_DANGER_BG
            color_hover: mod.widgets.RINX_DANGER_BG
            color_down: mod.widgets.RINX_PRESSED
            color_focus: mod.widgets.RINX_DANGER_BG
            border_color: mod.widgets.RINX_DANGER_FG
            border_color_hover: mod.widgets.RINX_DANGER_FG
            border_color_down: mod.widgets.RINX_DANGER_FG
            border_color_focus: mod.widgets.RINX_DANGER_FG
        }
        draw_text +: {
            color: mod.widgets.RINX_DANGER_FG
            color_hover: mod.widgets.RINX_DANGER_FG
            color_down: mod.widgets.RINX_DANGER_FG
            color_focus: mod.widgets.RINX_DANGER_FG
            text_style: theme.font_bold {font_size: (11.0 * mod.widgets.RINX_TEXT_SCALE)}
        }
    }

    mod.widgets.AgentRunCardBase = #(AgentRunCard::register_widget(vm))
    mod.widgets.AgentRunCard = set_type_default() do mod.widgets.AgentRunCardBase {
        ..mod.widgets.RoundedView
        visible: false
        width: Fill height: Fit flow: Down spacing: 8
        margin: Inset{top: 8 bottom: 4}
        padding: Inset{left: 12 right: 12 top: 10 bottom: 12}
        show_bg: true
        draw_bg +: {
            color: mod.widgets.RINX_FIELD
            border_radius: 4.0
            border_size: 1.0
            border_color: mod.widgets.RINX_BORDER
        }
        title := Label {
            width: Fill height: Fit flow: Flow.Right{wrap: true}
            draw_text +: {color: mod.widgets.RINX_INK text_style: theme.font_bold {font_size: (11.5 * mod.widgets.RINX_TEXT_SCALE)}}
        }
        status := Label {
            width: Fill height: Fit flow: Flow.Right{wrap: true}
            draw_text +: {color: mod.widgets.RINX_MUTED text_style: theme.font_regular {font_size: (10.5 * mod.widgets.RINX_TEXT_SCALE)}}
        }
        preview := HtmlOrPlaintext { width: Fill height: Fit selectable: true }
        activity_toggle := RunSecondaryButton {
            visible: false height: 28
            padding: Inset{left: 10 right: 10 top: 0 bottom: 0}
            draw_text +: {text_style: theme.font_regular {font_size: (10.5 * mod.widgets.RINX_TEXT_SCALE)}}
        }
        activity_log := ScrollYView {
            visible: false width: Fill height: Fit{max: FitBound.Abs(180.0)}
            activity_text := Label {
                width: Fill height: Fit flow: Flow.Right{wrap: true}
                draw_text +: {color: mod.widgets.RINX_INK text_style: theme.font_regular {font_size: (10.5 * mod.widgets.RINX_TEXT_SCALE)}}
            }
        }
        input := RobrixTextInput {
            width: Fill height: Fit min_height: 0
            padding: Inset{left: 10 right: 10 top: 7 bottom: 7}
            empty_text: #(crate::i18n::tr("Add instruction…")) i18n_empty_text: "Add instruction…"
            draw_bg +: {
                color: mod.widgets.RINX_SURFACE
                color_hover: mod.widgets.RINX_SURFACE
                color_focus: mod.widgets.RINX_SURFACE
                color_down: mod.widgets.RINX_SURFACE
                color_empty: mod.widgets.RINX_SURFACE
                border_radius: 3.0
                border_size: 1.0
                border_color: mod.widgets.RINX_BORDER
                border_color_hover: mod.widgets.RINX_ACCENT
                border_color_focus: mod.widgets.RINX_ACCENT
                border_color_down: mod.widgets.RINX_ACCENT
                border_color_empty: mod.widgets.RINX_BORDER
            }
            draw_text +: {
                text_style: theme.font_regular {font_size: (11.0 * mod.widgets.RINX_TEXT_SCALE)}
            }
        }
        buttons := View {
            width: Fill height: Fit flow: Flow.Right{wrap: true} spacing: 6
            append := RunPrimaryButton {text: #(crate::i18n::tr("Add to current run")) i18n_text: "Add to current run"}
            stop := RunDangerButton {text: #(crate::i18n::tr("Stop this run")) i18n_text: "Stop this run"}
            restore := RunSecondaryButton {text: #(crate::i18n::tr("Restore unsent instructions")) i18n_text: "Restore unsent instructions"}
        }
        hint := Label {
            width: Fill height: Fit flow: Flow.Right{wrap: true}
            draw_text +: {color: mod.widgets.RINX_MUTED text_style: theme.font_regular {font_size: (10.5 * mod.widgets.RINX_TEXT_SCALE)}}
        }
        unconfirmed_notice := Label {
            visible: false width: Fill height: Fit flow: Flow.Right{wrap: true}
            text: #(crate::i18n::tr("The result of the following instructions is unconfirmed. The original text can be copied. Check it first to avoid running it twice.")) i18n_text: "The result of the following instructions is unconfirmed. The original text can be copied. Check it first to avoid running it twice."
            draw_text +: {color: mod.widgets.RINX_MUTED text_style: theme.font_regular {font_size: (10.5 * mod.widgets.RINX_TEXT_SCALE)}}
        }
        unconfirmed := ScrollYView {
            visible: false width: Fill height: 120
            text := HtmlOrPlaintext {width: Fill height: Fit selectable: true}
        }
    }
}

#[derive(Script, Widget)]
pub struct AgentRunCard {
    #[deref]
    view: View,
    #[rust]
    key: Option<String>,
    /// The live text now on screen, so the same text is not parsed again.
    #[rust]
    shown_preview: Option<String>,
    /// Newer live text kept back while the reader selects in the shown text.
    #[rust]
    held_preview: Option<String>,
    #[rust]
    activity: Vec<Activity>,
    #[rust]
    activity_expanded: bool,
}

impl ScriptHook for AgentRunCard {
    fn on_after_reload(&mut self, _vm: &mut ScriptVm) {
        self.key = None;
        self.shown_preview = None;
        self.held_preview = None;
        self.activity.clear();
        self.activity_expanded = false;
    }
}
/// The live text to put on screen, or `None` to leave the panel as it is.
///
/// The answer grows while the Agent writes, and replacing the text drops a
/// selection. While the reader selects in a running answer the text holds
/// still; the latest text shows once the selection is released, the run ends,
/// or the panel turns to another run.
fn preview_to_show<'a>(
    shown: Option<&str>,
    latest: &'a str,
    running: bool,
    same_run: bool,
    selecting: bool,
) -> Option<&'a str> {
    if running && same_run && selecting && shown.is_some() {
        return None;
    }
    (shown != Some(latest)).then_some(latest)
}
/// An Agent writes Markdown. Show the live text formatted like the finished
/// reply, through the same parser and sanitizer; text that is not Markdown
/// stays plain.
fn show_preview(cx: &mut Cx, widget: &crate::shared::html_or_plaintext::HtmlOrPlaintextRef, text: &str) {
    #[cfg(feature = "agent_chat")]
    let rich = crate::agent_chat::presentation::markdown_body(text);
    #[cfg(not(feature = "agent_chat"))]
    let rich: Option<matrix_sdk::ruma::events::room::message::FormattedBody> = None;
    crate::home::room_screen::populate_text_message_content(
        cx, widget, text, rich.as_ref(), None, None, None, None,
    );
}
impl AgentRunCard {
    fn show_activity(&self, cx: &mut Cx) {
        let toggle = self.view.button(cx, ids!(activity_toggle));
        let expanded = self.activity_expanded && !self.activity.is_empty();
        toggle.set_visible(cx, !self.activity.is_empty());
        self.view.view(cx, ids!(activity_log)).set_visible(cx, expanded);
        toggle.set_text(cx, &format!("{} {} ({})", if expanded { "-" } else { "+" },
            crate::i18n::tr("Activity"), self.activity.len()));
        let mut text = String::new();
        if expanded {
            use std::fmt::Write;
            text.push_str(crate::i18n::tr("Recent tool calls. Results are not verified."));
            for call in &self.activity {
                let Some(at) = chrono::DateTime::from_timestamp(call.at_secs() as i64, 0) else { continue };
                let _ = write!(text, "\n{}  {}", at.with_timezone(&chrono::Local).format("%H:%M:%S"), call.summary());
            }
        }
        self.view.label(cx, ids!(activity_log.activity_text)).set_text(cx, &text);
    }
}
impl Widget for AgentRunCard {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        self.view.handle_event(cx, event, scope);
        // The selection ends with a click, a release or a move of focus. Show
        // the text kept back then, not at the Agent's next update.
        if self.held_preview.is_some()
            && matches!(event, Event::MouseDown(_) | Event::MouseUp(_) | Event::TouchUpdate(_) | Event::KeyFocusLost(_))
        {
            let preview = self.view.html_or_plaintext(cx, ids!(preview));
            if !preview.selection_active(cx)
                && let Some(text) = self.held_preview.take()
            {
                show_preview(cx, &preview, &text);
                self.shown_preview = Some(text);
                self.view.redraw(cx);
            }
        }
        let Event::Actions(actions) = event else {
            return;
        };
        let Some(key) = self.key.as_deref() else {
            return;
        };
        if !self.activity.is_empty() && self.view.button(cx, ids!(activity_toggle)).clicked(actions) {
            self.activity_expanded = !self.activity_expanded;
            self.show_activity(cx);
            self.view.redraw(cx);
        }
        if let Some(text) = self.view.text_input(cx, ids!(input)).changed(actions) {
            run_controls::draft(key, text);
        }
        let stop = self.view.button(cx, ids!(buttons.stop)).clicked(actions);
        let append = self.view.button(cx, ids!(buttons.append)).clicked(actions);
        if self.view.button(cx, ids!(buttons.restore)).clicked(actions)
            && run_controls::restore_draft(key)
        {
            cx.action(run_controls::changed(key));
        }
        if stop || append {
            if let Some(request) = run_controls::request(key, stop) {
                cx.action(request);
            }
            cx.action(run_controls::changed(key));
        }
    }
    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        self.view.draw_walk(cx, scope, walk)
    }
}
impl AgentRunCardRef {
    pub fn set_entry(&self, cx: &mut Cx, entry: Option<&Entry>) {
        let Some(mut inner) = self.borrow_mut() else {
            return;
        };
        let Some(entry) = entry else {
            inner.key = None;
            if !inner.activity.is_empty() {
                inner.activity.clear();
                inner.activity_expanded = false;
                inner.show_activity(cx);
            }
            inner.shown_preview = None;
            inner.held_preview = None;
            inner.view.set_visible(cx, false);
            return;
        };
        let changed = inner.key.as_deref() != Some(entry.key.as_str());
        inner.key = Some(entry.key.clone());
        let calls = entry.card.progress.as_ref().map_or(&[][..], |p| p.activity.as_slice());
        if changed || inner.activity != calls {
            if changed || calls.is_empty() {
                inner.activity_expanded = false;
                inner.view.view(cx, ids!(activity_log)).set_scroll_pos(cx, dvec2(0.0, 0.0));
            }
            inner.activity = calls.to_vec();
            inner.show_activity(cx);
        }
        inner.view.set_visible(cx, true);
        inner
            .view
            .label(cx, ids!(title))
            .set_text(cx, &format!("{} · {}", entry.name, entry.card.runtime));
        use ::hagency::agent_run_controls::State;
        inner.view.label(cx, ids!(status)).set_text(cx, &card_status(&entry.card));
        let preview = inner.view.html_or_plaintext(cx, ids!(preview));
        preview.set_visible(cx, !entry.card.preview.is_empty());
        let open = entry.card.state == State::Running;
        let selecting = preview.selection_active(cx);
        if let Some(text) = preview_to_show(
            inner.shown_preview.as_deref(), &entry.card.preview, open, !changed, selecting,
        ) {
            show_preview(cx, &preview, text);
            inner.shown_preview = Some(text.to_owned());
            inner.held_preview = None;
        } else {
            // Kept back for the selection; `handle_event` shows it on release.
            inner.held_preview = (inner.shown_preview.as_deref() != Some(entry.card.preview.as_str()))
                .then(|| entry.card.preview.clone());
        }
        let input = inner.view.text_input(cx, ids!(input));
        input.set_visible(cx, entry.may_append && (open || !entry.draft.is_empty() || !entry.recovered_drafts.is_empty()));
        if changed || input.text() != entry.draft {
            input.set_text(cx, &entry.draft);
        }
        let append = inner.view.button(cx, ids!(buttons.append));
        append.set_visible(cx, open && entry.may_append);
        append.set_text(cx, crate::i18n::tr("Add to current run"));
        append.set_enabled(cx, !entry.sending);
        let stop = inner.view.button(cx, ids!(buttons.stop));
        stop.set_visible(cx, open && entry.may_stop);
        stop.set_enabled(cx, !entry.sending);
        let restore = inner.view.button(cx, ids!(buttons.restore));
        restore.set_visible(cx, !entry.recovered_drafts.is_empty());
        restore.set_enabled(cx, entry.draft.is_empty());
        inner
            .view
            .view(cx, ids!(buttons))
            .set_visible(cx, (open && (entry.may_append || entry.may_stop)) || !entry.recovered_drafts.is_empty());
        let hint = inner.view.label(cx, ids!(hint));
        hint.set_visible(cx, !entry.hint.is_empty());
        hint.set_text(cx, &entry.hint);
        let unconfirmed = entry.unconfirmed_text();
        inner.view.label(cx, ids!(unconfirmed_notice)).set_visible(cx, unconfirmed.is_some());
        inner.view.view(cx, ids!(unconfirmed)).set_visible(cx, unconfirmed.is_some());
        inner.view.html_or_plaintext(cx, ids!(unconfirmed.text)).show_plaintext(cx, unconfirmed.as_deref().unwrap_or_default());
        if changed {
            inner.view.redraw(cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activity_expands_across_completion_and_resets_on_row_reuse() {
        use ::hagency::agent_run_controls::{Progress, State};
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let card = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            let value = script_eval!(vm, {mod.widgets.AgentRunCard {}});
            let widget = WidgetRef::script_from_value(vm, value);
            widget.register_as_ui_root(vm);
            widget
        });
        let _guard = run_controls::test_cards(&[("!room:test", "$start", State::Running)]);
        let mut e = run_controls::for_event(matrix_sdk::ruma::room_id!("!room:test"), "$start", false).pop().unwrap();
        let view = card.as_agent_run_card();
        view.set_entry(&mut cx, Some(&e));
        let toggle = card.button(&mut cx, ids!(activity_toggle));
        let log = card.view(&mut cx, ids!(activity_log));
        assert!(!toggle.visible() && !log.visible());
        let click = |cx: &mut Cx| {
            let actions = cx.capture_actions(|cx| cx.widget_action(toggle.widget_uid(), ButtonAction::Clicked(KeyModifiers::default())));
            card.handle_event(cx, &Event::Actions(actions), &mut Scope::empty());
        };
        e.card.progress = Some(Progress {
            steps: 1,
            activity: vec![Activity::tool("Write", &serde_json::json!({"file_path":"src/first.rs"}), &[])],
            ..Default::default()
        });
        view.set_entry(&mut cx, Some(&e));
        assert!(toggle.visible() && toggle.text().contains("(1)") && !log.visible());
        click(&mut cx);
        assert!(log.visible());
        assert!(card.label(&mut cx, ids!(activity_log.activity_text)).text().contains("src/first.rs"));
        e.card.state = State::Completed;
        view.set_entry(&mut cx, Some(&e));
        assert!(log.visible());
        assert!(!card.view(&mut cx, ids!(buttons)).visible());
        click(&mut cx);
        assert!(!log.visible());
        click(&mut cx);
        assert!(log.visible());
        e.key = "$other".into();
        view.set_entry(&mut cx, Some(&e));
        assert!(!log.visible() && toggle.visible());
        view.set_entry(&mut cx, None);
        assert!(!toggle.visible() && !log.visible());
    }

    #[test]
    fn live_text_holds_still_while_the_reader_selects_in_a_running_answer() {
        // First text, and every later one, shows when nothing is selected.
        assert_eq!(preview_to_show(None, "a", true, true, false), Some("a"));
        assert_eq!(preview_to_show(Some("a"), "ab", true, true, false), Some("ab"));
        // The same text is not parsed again.
        assert_eq!(preview_to_show(Some("ab"), "ab", true, true, false), None);
        // A selection in the running answer keeps what is on screen.
        assert_eq!(preview_to_show(Some("a"), "ab", true, true, true), None);
        // It shows again once released, when the run ends, or for another run.
        assert_eq!(preview_to_show(Some("a"), "ab", true, true, false), Some("ab"));
        assert_eq!(preview_to_show(Some("a"), "ab", false, true, true), Some("ab"));
        assert_eq!(preview_to_show(Some("a"), "other", true, false, true), Some("other"));
        // Nothing on screen yet is never held back.
        assert_eq!(preview_to_show(None, "a", true, true, true), Some("a"));
    }

    #[cfg(feature = "agent_chat")]
    #[test]
    fn live_text_is_formatted_like_the_finished_reply_and_plain_text_stays_plain() {
        use crate::shared::html_or_plaintext::HtmlOrPlaintextWidgetRefExt;
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let card = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            let value = script_eval!(vm, {mod.widgets.AgentRunCard {}});
            let widget = WidgetRef::script_from_value(vm, value);
            widget.register_as_ui_root(vm);
            widget
        });
        let preview = card.html_or_plaintext(&mut cx, ids!(preview));
        show_preview(&mut cx, &preview, "---\n\n## 一句话总结\n\n**11 月 11 日不是 A 股\"大涨\"，而是逼空。** 判断关键。\n\n> 数据来源：新浪财经");
        assert!(card.view(&mut cx, ids!(preview.html_view)).visible());
        assert!(!card.view(&mut cx, ids!(preview.plaintext_view)).visible());
        let html = card.widget(&mut cx, ids!(preview.html_view.html)).text();
        for tag in ["<hr", "<h2>", "<strong>", "<blockquote>"] {
            assert!(html.contains(tag), "{tag} missing in {html}");
        }
        assert!(!html.contains("**") && !html.contains("##"));
        show_preview(&mut cx, &preview, "正在读取文件");
        assert!(card.view(&mut cx, ids!(preview.plaintext_view)).visible());
        assert!(!card.view(&mut cx, ids!(preview.html_view)).visible());
    }

    #[test]
    fn mobile_narrow_bubble_keeps_append_and_stop_buttons_inside_card() {
        use ::hagency::agent_run_controls::State;
        use makepad_widgets::desktop_style::{self, DesktopStyle};
        use makepad_widgets::makepad_draw::cx_draw::CxDraw;

        for style in [DesktopStyle::Ios, DesktopStyle::Android] {
            for width in [235.0, 170.0] {
                let mut cx = Cx::new(Box::new(|_, _| {}));
                let mut card = cx.with_vm(|vm| {
                    desktop_style::install(vm, crate::theme::Selection::default().stylesheet(style));
                    makepad_widgets::script_mod(vm);
                    crate::app::register_widgets(vm);
                    let value = script_eval!(vm, {mod.widgets.AgentRunCard {}});
                    let widget = WidgetRef::script_from_value(vm, value);
                    widget.register_as_ui_root(vm);
                    widget
                });
                let _guard = run_controls::test_cards(&[("!room:test", "$start", State::Running)]);
                let entry = run_controls::for_event(matrix_sdk::ruma::room_id!("!room:test"), "$start", false)
                    .pop()
                    .unwrap();
                card.as_agent_run_card().set_entry(&mut cx, Some(&entry));
                card.button(&mut cx, ids!(buttons.append)).set_text(&mut cx, "追加到当前运行");
                card.button(&mut cx, ids!(buttons.stop)).set_text(&mut cx, "停止本次运行");

                cx.redraw_all();
                let pass = DrawPass::new(&mut cx);
                let win = dvec2(400.0, 600.0);
                pass.set_size(&mut cx, win);
                let mut list = DrawList2d::new(&mut cx);
                let event = std::mem::take(&mut cx.new_draw_event);
                {
                    let mut draw = CxDraw::new(&mut cx, &event);
                    let mut cx2d = Cx2d::new(&mut draw);
                    cx2d.begin_pass(&pass, None);
                    list.begin_always(&mut cx2d);
                    cx2d.begin_root_turtle(win, Layout::flow_down());
                    card.draw_walk_all(&mut cx2d, &mut Scope::empty(), Walk::new(Size::Fixed(width), Size::fit()));
                    cx2d.end_pass_sized_turtle();
                    list.end(&mut cx2d);
                    cx2d.end_pass(&pass);
                }

                let card_rect = card.area().rect(&cx);
                let input_rect = card.text_input(&mut cx, ids!(input)).area().rect(&cx);
                let append_rect = card.button(&mut cx, ids!(buttons.append)).area().rect(&cx);
                let stop_rect = card.button(&mut cx, ids!(buttons.stop)).area().rect(&cx);

                assert!(
                    (append_rect.size.y - 32.0).abs() < 0.5 && (stop_rect.size.y - 32.0).abs() < 0.5,
                    "{style:?}@{width}: compact 32pt action buttons: append={append_rect:?} stop={stop_rect:?}"
                );
                assert!(
                    input_rect.size.y < 38.0,
                    "{style:?}@{width}: compact input height without 44/48pt mobile min_height bloat: {input_rect:?}"
                );
                for (name, btn) in [("append", append_rect), ("stop", stop_rect)] {
                    assert!(
                        btn.pos.x >= card_rect.pos.x - 0.5
                            && btn.pos.x + btn.size.x <= card_rect.pos.x + card_rect.size.x + 0.5
                            && btn.pos.y + btn.size.y <= card_rect.pos.y + card_rect.size.y + 0.5,
                        "{style:?}@{width}: {name} stays inside card bounds: {btn:?} in {card_rect:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn reload_clears_cached_preview_and_activity_for_reuse() {
        use ::hagency::agent_run_controls::{Progress, State};
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let (template_ref, mut card) = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            let value = script_eval!(vm, { mod.widgets.AgentRunCard {} });
            let template_obj = value.as_object().expect("AgentRunCard template object");
            let template_ref = vm.new_object_ref(template_obj);
            let widget = WidgetRef::script_from_value(vm, value);
            widget.register_as_ui_root(vm);
            (template_ref, widget)
        });
        let _guard = run_controls::test_cards(&[("!room:test", "$start", State::Running)]);
        let mut entry =
            run_controls::for_event(matrix_sdk::ruma::room_id!("!room:test"), "$start", false)
                .pop()
                .unwrap();
        entry.card.preview = "Working on patch".into();
        entry.card.progress = Some(Progress {
            steps: 1,
            activity: vec![Activity::tool(
                "Read",
                &serde_json::json!({"file_path": "src/app.rs"}),
                &[],
            )],
            ..Default::default()
        });
        let view = card.as_agent_run_card();
        view.set_entry(&mut cx, Some(&entry));
        card.borrow_mut::<AgentRunCard>().unwrap().activity_expanded = true;

        // Simulate PortalList `reuse_items: true` reload cycle.
        cx.with_vm(|vm| {
            let val: ScriptValue = template_ref.as_object().into();
            card.script_apply(vm, &Apply::Reload, &mut Scope::empty(), val);
        });
        {
            let inner = card.borrow::<AgentRunCard>().unwrap();
            assert!(inner.key.is_none());
            assert!(inner.shown_preview.is_none());
            assert!(inner.held_preview.is_none());
            assert!(inner.activity.is_empty());
            assert!(!inner.activity_expanded);
        }

        // Re-populating the exact same entry after reload must restore preview & activity toggle.
        view.set_entry(&mut cx, Some(&entry));
        assert_eq!(
            card.label(&cx, ids!(preview.plaintext_view.pt_label)).text(),
            "Working on patch"
        );
        assert!(card.button(&cx, ids!(activity_toggle)).visible());
    }
}

pub(crate) use super::agent_run_status::{card_status, status_label};
