//! Presentation-only folding and incremental reveal. The Matrix body is never modified.
use std::{
    collections::HashSet,
    time::{Duration, Instant},
};
use makepad_widgets::*;
use matrix_sdk::ruma::events::room::message::FormattedBody;
use matrix_sdk_ui::timeline::EventTimelineItem;
use unicode_segmentation::UnicodeSegmentation;
use crate::shared::html_or_plaintext::HtmlOrPlaintextWidgetExt;
use crate::shared::navigation_bar_button::NavigationBarButtonWidgetExt;

const STALL: Duration = Duration::from_secs(300);

pub fn fold_preview(body: &str) -> Option<String> {
    if body.lines().nth(8).is_none() && body.graphemes(true).nth(1200).is_none() {
        return None;
    }
    let preview = body
        .trim_start()
        .lines()
        .take(3)
        .collect::<Vec<_>>()
        .join("\n");
    if preview.is_empty() {
        return None;
    }
    Some(format!(
        "{}…",
        preview.graphemes(true).take(400).collect::<String>()
    ))
}

pub fn content_is_live(content: &serde_json::Value) -> bool {
    let content = content.get("m.new_content").unwrap_or(content);
    matches!(
        content.get("org.matrix.msc4357.live"),
        Some(serde_json::Value::Object(_)) | Some(serde_json::Value::Bool(true))
    )
}

pub fn event_is_live(event: &EventTimelineItem) -> bool {
    let edited = event.content().as_message().is_some_and(|m| m.is_edited());
    event
        .latest_edit_json()
        .or_else(|| (!edited).then(|| event.original_json()).flatten())
        .filter(|raw| raw.json().get().contains("org.matrix.msc4357.live"))
        .and_then(|raw| raw.get_field::<serde_json::Value>("content").ok())
        .flatten()
        .is_some_and(|content| content_is_live(&content))
}

#[derive(Default)]
struct CollapsedReplies {
    ids: HashSet<String>,
    generation: u64,
}

pub fn clear_session(cx: &mut Cx) {
    let state = cx.global::<CollapsedReplies>();
    state.ids.clear();
    state.generation = state.generation.wrapping_add(1);
}

pub fn event_is_fresh(event: &EventTimelineItem) -> bool {
    let timestamp = event
        .latest_edit_json()
        .and_then(|raw| raw.get_field::<u64>("origin_server_ts").ok())
        .flatten()
        .unwrap_or_else(|| u64::from(event.timestamp().0));
    super::approval::current_unix_time_millis().saturating_sub(timestamp) < 300_000
}

#[derive(Default)]
struct Reveal {
    target: String,
    visible_bytes: usize,
    live: bool,
    stalled: bool,
    changed: Option<Instant>,
    preview: Option<String>,
}
impl Reveal {
    fn update(&mut self, body: &str, live: bool, fresh: bool, now: Instant) -> bool {
        if self.target == body && self.live == live {
            return false;
        }
        self.visible_bytes = if live && fresh {
            let shown = &self.target[..self.visible_bytes];
            // Appends can extend the last grapheme (e.g. a combining mark).
            if body.starts_with(shown) && shown.ends_with(|c: char| c.is_ascii_alphanumeric())
                && body[shown.len()..].starts_with(|c: char| c.is_ascii_alphanumeric()) {
                shown.len()
            } else {
                shown.graphemes(true)
                    .zip(body.graphemes(true))
                    .take_while(|(a, b)| a == b)
                    .map(|(a, _)| a.len())
                    .sum()
            }
        } else {
            body.len()
        };
        self.preview = if live && fresh { None } else { fold_preview(body) };
        self.target = body.to_owned();
        self.live = live;
        self.stalled = live && !fresh;
        self.changed = Some(now);
        true
    }
    fn tick(&mut self, now: Instant) {
        if self
            .changed
            .is_some_and(|time| now.duration_since(time) >= STALL)
        {
            self.stalled = self.live;
            self.preview = fold_preview(&self.target);
            self.visible_bytes = self.target.len();
            return;
        }
        let remaining = &self.target[self.visible_bytes..];
        let count = remaining.graphemes(true).count();
        // Catch up in about a second even after a large network batch.
        self.visible_bytes += remaining
            .graphemes(true)
            .take((count / if self.interval() > 0.1 { 4 } else { 8 }).max(8))
            .map(str::len)
            .sum::<usize>();
    }
    fn interval(&self) -> f64 {
        if self.target.len() >= 2048 { 0.2 } else { 0.1 }
    }
    fn active(&self) -> bool {
        self.live && !self.stalled
    }
}

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*
    let AnswerButton = NavigationBarButton {
        width: 36 height: 36 padding: 0
        tooltip_below: true
        draw_bg +: {color_hover: RINX_HOVER color_active: RINX_SELECTED border_radius: 8}
        icon := Icon {icon_walk: Walk{width: 18 height: 18} draw_icon.color: RINX_MUTED}
    }
    // The fold chevrons sit alone under a reply; keep them discreet.
    let FoldButton = AnswerButton {
        width: 24 height: 24
        draw_bg +: {border_radius: 6}
        icon := Icon {icon_walk: Walk{width: 12 height: 12} draw_icon.color: RINX_MUTED}
    }
    mod.widgets.AgentReply = #(AgentReply::register_widget(vm)) {
        ..mod.widgets.View
        visible: false width: Fill height: Fit flow: Down spacing: 4
        agent_reply_body := HtmlOrPlaintext {selectable: true}
        stream_status := Label {
            visible: false width: Fill height: Fit
            draw_text +: {color: mod.widgets.RINX_MUTED text_style: theme.font_regular{font_size: (10 * mod.widgets.RINX_TEXT_SCALE)}}
        }
        agent_reply_expand := FoldButton {visible: false icon.draw_icon.svg: ICON_CHEVRON_DOWN}
        agent_reply_collapse := FoldButton {visible: false icon.draw_icon.svg: ICON_CHEVRON_UP}
        answer_actions := View {
            width: Fill height: Fit flow: Flow.Right{wrap: true} spacing: 6
            answer_copy := AnswerButton {icon.draw_icon.svg: ICON_COPY}
            answer_forward := AnswerButton {icon.draw_icon.svg: ICON_ANSWER_FORWARD}
            answer_markdown := AnswerButton {icon.draw_icon.svg: ICON_MARKDOWN_FILE}
            answer_pdf := AnswerButton {icon.draw_icon.svg: ICON_PDF_FILE}
        }
    }
}

/// Incremental block-level HTML cache for streaming and folded Agent replies.
/// Parses completed top-level Markdown blocks once at `\n\n` boundaries outside
/// code fences and only re-parses the growing tail fragment on each reveal tick.
#[derive(Default)]
struct StreamHtmlCache {
    committed_bytes: usize,
    prefix_html: String,
    folded: Option<(String, Option<FormattedBody>)>,
}

impl StreamHtmlCache {
    fn clear(&mut self) {
        self.committed_bytes = 0;
        self.prefix_html.clear();
        self.folded = None;
    }

    fn invalidate_prefix_if_rewritten(&mut self, visible_bytes: usize) {
        if self.committed_bytes > visible_bytes {
            self.committed_bytes = 0;
            self.prefix_html.clear();
        }
    }

    fn render_streaming_fragment(&mut self, visible: &str) -> Option<FormattedBody> {
        if self.committed_bytes > visible.len() || !visible.is_char_boundary(self.committed_bytes) {
            self.committed_bytes = 0;
            self.prefix_html.clear();
        }
        let split = safe_markdown_split(visible);
        if split > self.committed_bytes {
            let chunk = &visible[self.committed_bytes..split];
            if let Some(rendered) = super::presentation::markdown_body(chunk) {
                self.prefix_html.push_str(&rendered.body);
                self.committed_bytes = split;
            } else if !self.prefix_html.is_empty() {
                push_escaped_paragraph(&mut self.prefix_html, chunk);
                self.committed_bytes = split;
            }
        }
        let tail = &visible[self.committed_bytes..];
        if self.prefix_html.is_empty() {
            return super::presentation::markdown_body(tail);
        }
        let mut combined = String::with_capacity(self.prefix_html.len() + tail.len() + 32);
        combined.push_str(&self.prefix_html);
        if !tail.trim().is_empty() {
            if let Some(rendered_tail) = super::presentation::markdown_body(tail) {
                combined.push_str(&rendered_tail.body);
            } else {
                push_escaped_paragraph(&mut combined, tail);
            }
        }
        Some(FormattedBody::html(combined))
    }

    fn render_folded(&mut self, preview: &str) -> Option<FormattedBody> {
        if let Some((cached_preview, cached_html)) = &self.folded
            && cached_preview == preview
        {
            return cached_html.clone();
        }
        let rendered = super::presentation::markdown_body(preview);
        self.folded = Some((preview.to_owned(), rendered.clone()));
        rendered
    }
}

fn push_escaped_paragraph(out: &mut String, text: &str) {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return;
    }
    out.push_str("<p>");
    for ch in trimmed.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\n' => out.push_str("<br />"),
            other => out.push(other),
        }
    }
    out.push_str("</p>\n");
}

/// Finds the largest byte index `<= text.len()` where a top-level Markdown block
/// cleanly ends before a new top-level paragraph or ATX heading outside code fences.
fn safe_markdown_split(text: &str) -> usize {
    let mut fence: Option<(u8, usize)> = None;
    let mut prev_blank = false;
    let mut last_safe = 0usize;
    let mut offset = 0usize;

    for raw_line in text.split_inclusive('\n') {
        let line = raw_line.strip_suffix('\n').unwrap_or(raw_line);
        let line = line.strip_suffix('\r').unwrap_or(line);
        let trimmed_start = line.trim_start_matches(' ');
        let leading_spaces = line.len() - trimmed_start.len();

        if let Some((fence_ch, fence_len)) = fence {
            if leading_spaces <= 3 {
                let run = trimmed_start.bytes().take_while(|&b| b == fence_ch).count();
                if run >= fence_len && trimmed_start[run..].trim().is_empty() {
                    fence = None;
                }
            }
            prev_blank = false;
            offset += raw_line.len();
            continue;
        }

        if line.trim().is_empty() {
            prev_blank = true;
            offset += raw_line.len();
            continue;
        }

        if prev_blank && offset > 0 && starts_clean_top_level_block(line) {
            last_safe = offset;
        }

        if leading_spaces <= 3 {
            let first = trimmed_start.as_bytes().first().copied();
            if matches!(first, Some(b'`' | b'~')) {
                let ch = first.unwrap();
                let run = trimmed_start.bytes().take_while(|&b| b == ch).count();
                if run >= 3 && (ch == b'~' || !trimmed_start[run..].contains('`')) {
                    fence = Some((ch, run));
                }
            }
        }
        prev_blank = false;
        offset += raw_line.len();
    }
    last_safe
}

fn starts_clean_top_level_block(line: &str) -> bool {
    let bytes = line.as_bytes();
    let Some(&first) = bytes.first() else {
        return false;
    };
    // Indented lines, blockquotes, tables, list items, setext underlines, and
    // link reference definitions may depend on or continue a preceding block.
    if matches!(first, b' ' | b'\t' | b'>' | b'|' | b'[' | b'-' | b'*' | b'+' | b'=') {
        return false;
    }
    // Reject ordered list markers (`1. `, `2) `).
    if first.is_ascii_digit() {
        let digits = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
        if matches!(bytes.get(digits), Some(b'.' | b')'))
            && bytes.get(digits + 1).is_none_or(|b| *b == b' ' || *b == b'\t')
        {
            return false;
        }
    }
    true
}

#[derive(Script, Widget)]
pub struct AgentReply {
    #[deref]
    view: View,
    #[rust]
    identity: String,
    #[rust]
    reveal: Reveal,
    #[rust]
    formatted: Option<FormattedBody>,
    #[rust]
    timer: Timer,
    #[rust]
    phase: usize,
    #[rust]
    rendered: Option<(usize, bool, bool)>,
    #[rust]
    stream_cache: StreamHtmlCache,
    #[rust]
    applied_collapsed_gen: Option<u64>,
    #[rust]
    applied_language: Option<crate::i18n::Language>,
}

impl ScriptHook for AgentReply {
    fn on_after_reload(&mut self, vm: &mut ScriptVm) {
        vm.with_cx_mut(|cx| {
            cx.stop_timer(self.timer);
        });
        self.timer = Timer::empty();
        self.identity.clear();
        self.reveal = Reveal::default();
        self.formatted = None;
        self.phase = 0;
        self.rendered = None;
        self.stream_cache.clear();
        self.applied_collapsed_gen = None;
        self.applied_language = None;
    }
}
impl AgentReply {
    fn render(&mut self, cx: &mut Cx) {
        let active = self.reveal.active();
        // Keep the message body clean at rest: Copy, Forward, Markdown, and PDF actions
        // are surfaced progressively via the floating hover toolbar and message context menu.
        self.view.view(cx, ids!(answer_actions)).set_visible(cx, false);
        for (path, label) in [
            (ids!(answer_actions.answer_copy), "Copy"),
            (ids!(answer_actions.answer_forward), "Forward answer"),
            (ids!(answer_actions.answer_markdown), "View as Markdown"),
            // Where this computer shows no PDF, the button saves one, as it always did.
            (ids!(answer_actions.answer_pdf), if crate::shared::attachment_download::DownloadKind::Pdf.can_preview() { "View as PDF" } else { "Export PDF" }),
        ] {
            if let Some(mut button) = self.view.navigation_bar_button(cx, path).borrow_mut() {
                button.set_tooltip_text(crate::i18n::tr(label));
            }
        }
        let preview = &self.reveal.preview;
        let collapsed_state = cx.global::<CollapsedReplies>();
        let collapsed = collapsed_state.ids.contains(&self.identity);
        self.applied_collapsed_gen = Some(collapsed_state.generation);
        self.applied_language = Some(crate::i18n::language());
        let folded = preview.is_some() && collapsed;
        let body = if active {
            &self.reveal.target[..self.reveal.visible_bytes]
        } else if folded {
            preview.as_deref().unwrap()
        } else {
            &self.reveal.target
        };
        let rich = !active && !folded;
        // Avoid reparsing the same HTML on every frame.
        let key = (body.len(), rich, folded);
        if self.rendered.as_ref() != Some(&key) {
            let content = self.view.html_or_plaintext(cx, ids!(agent_reply_body));
            // Folded and incrementally revealed bodies are Markdown fragments,
            // not raw text. Reuse the authoritative HTML when caught up to the
            // full target, cache folded previews, and parse streaming fragments
            // incrementally at safe block boundaries (never slicing HTML).
            let use_full_formatted = rich || (active && body.len() == self.reveal.target.len());
            let fragment = if !use_full_formatted && self.formatted.is_some() {
                if folded {
                    self.stream_cache.render_folded(body)
                } else {
                    self.stream_cache.render_streaming_fragment(body)
                }
            } else {
                None
            };
            crate::home::room_screen::populate_text_message_content(
                cx,
                &content,
                body,
                if use_full_formatted { self.formatted.as_ref() } else { fragment.as_ref() },
                None,
                None,
                None,
                None,
            );
            self.rendered = Some(key);
        }
        for (path, visible, label) in [
            (ids!(agent_reply_expand), folded, "Show more"),
            (ids!(agent_reply_collapse), preview.is_some() && !folded, "Show less"),
        ] {
            let toggle = self.view.navigation_bar_button(cx, path);
            if toggle.visible() != visible {
                if let Some(mut button) = toggle.borrow_mut() {
                    button.animator_play(cx, ids!(hover.off));
                    cx.widget_action(button.widget_uid(), TooltipAction::HoverOut);
                }
                toggle.set_visible(cx, visible);
            }
            if let Some(mut button) = toggle.borrow_mut() {
                button.set_tooltip_text(crate::i18n::tr(label));
            }
        }
        let status = self.view.label(cx, ids!(stream_status));
        let show_status = active || self.reveal.stalled;
        status.set_visible(cx, show_status);
        if show_status {
            status.set_text(
                cx,
                &if self.reveal.stalled {
                    crate::i18n::tr("Response paused; waiting for an update").to_owned()
                } else {
                    format!(
                        "{}{}",
                        crate::i18n::tr("Receiving response"),
                        ".".repeat(self.phase % 3 + 1)
                    )
                },
            );
        }
    }
}
impl Widget for AgentReply {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        self.view.handle_event(cx, event, scope);
        if self.timer.is_event(event).is_some() {
            self.reveal.tick(Instant::now());
            self.phase += 1;
            self.timer = if self.reveal.active() {
                cx.start_timeout(self.reveal.interval())
            } else {
                Timer::empty()
            };
            self.render(cx);
            self.redraw(cx);
        }
        if let Event::Actions(actions) = event {
            if self.view.visible() && [ids!(agent_reply_expand), ids!(agent_reply_collapse)]
                .into_iter().any(|path| {
                    let button = self.view.navigation_bar_button(cx, path);
                    button.visible() && button.clicked(actions)
                })
            {
                let collapsed_state = cx.global::<CollapsedReplies>();
                if !collapsed_state.ids.remove(&self.identity) {
                    if collapsed_state.ids.len() >= 2048 {
                        collapsed_state.ids.clear();
                    }
                    collapsed_state.ids.insert(self.identity.clone());
                }
                collapsed_state.generation = collapsed_state.generation.wrapping_add(1);
                self.render(cx);
                self.redraw(cx);
            }
        }
    }
    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        if self.view.visible() {
            let collapsed_gen = cx.global::<CollapsedReplies>().generation;
            let lang = crate::i18n::language();
            if self.applied_collapsed_gen != Some(collapsed_gen)
                || self.applied_language != Some(lang)
            {
                self.render(cx);
            }
        }
        self.view.draw_walk(cx, scope, walk)
    }
}
impl AgentReplyRef {
    /// Actions use the parent Message's current event binding, never the folded preview.
    pub fn clicked_action(&self, cx: &mut Cx, actions: &Actions) -> Option<AnswerAction> {
        let inner = self.borrow()?;
        if !inner.view.visible() || inner.identity.is_empty() || inner.reveal.live || inner.reveal.target.is_empty() { return None; }
        [
            (ids!(answer_actions.answer_copy), AnswerAction::Copy),
            (ids!(answer_actions.answer_forward), AnswerAction::Forward),
            (ids!(answer_actions.answer_markdown), AnswerAction::Markdown),
            (ids!(answer_actions.answer_pdf), AnswerAction::Pdf),
        ].into_iter().find_map(|(path, action)| inner.view.navigation_bar_button(cx, path).clicked(actions).then_some(action))
    }
    pub fn populate(
        &self,
        cx: &mut Cx,
        identity: String,
        body: &str,
        formatted: Option<&FormattedBody>,
        live: bool,
        fresh: bool,
    ) {
        let Some(mut inner) = self.borrow_mut() else {
            return;
        };
        inner.view.set_visible(cx, true);
        if inner.identity != identity {
            // PortalList can reuse a row for an identical answer in another
            // room. Text equality alone must not preserve the old selection.
            inner.view.html_or_plaintext(cx, ids!(agent_reply_body)).clear_selection(cx);
            cx.stop_timer(inner.timer);
            inner.timer = Timer::empty();
            inner.identity = identity;
            inner.reveal = Reveal::default();
            inner.rendered = None;
            inner.stream_cache.clear();
        }
        if inner.formatted.as_ref().map(|f| (&f.body, &f.format))
            != formatted.map(|f| (&f.body, &f.format))
        {
            // Live fragments use their own Markdown. A changed HTML suffix
            // cannot affect the visible prefix unless formatting toggles.
            if inner.formatted.is_some() != formatted.is_some() || !inner.reveal.active() {
                inner.rendered = None;
            }
            inner.formatted = formatted.cloned();
        }
        let was_active = inner.reveal.active();
        if inner.reveal.update(body, live, fresh, Instant::now()) {
            let visible_bytes = inner.reveal.visible_bytes;
            inner.stream_cache.invalidate_prefix_if_rewritten(visible_bytes);
            // update retains only identical graphemes. A rewrite that cuts
            // into the rendered prefix must also invalidate equal-length edits.
            if !was_active || !inner.reveal.active()
                || inner.rendered.is_some_and(|(len, _, _)| len > inner.reveal.visible_bytes)
            {
                inner.rendered = None;
            }
        }
        if inner.reveal.active() && inner.timer.0 == 0 {
            inner.timer = cx.start_timeout(inner.reveal.interval());
        }
        if !inner.reveal.active() {
            cx.stop_timer(inner.timer);
            inner.timer = Timer::empty();
        }
        inner.render(cx);
    }
    pub fn hide(&self, cx: &mut Cx) {
        if let Some(mut inner) = self.borrow_mut() {
            if !inner.view.visible()
                && inner.identity.is_empty()
                && inner.timer.0 == 0
                && inner.rendered.is_none()
            {
                return;
            }
            inner.view.html_or_plaintext(cx, ids!(agent_reply_body)).clear_selection(cx);
            cx.stop_timer(inner.timer);
            inner.timer = Timer::empty();
            inner.view.set_visible(cx, false);
            inner.identity.clear();
            inner.reveal = Reveal::default();
            inner.rendered = None;
            inner.stream_cache.clear();
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnswerAction { Copy, Forward, Markdown, Pdf }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn answer_actions_survive_folding_and_stop_for_hidden_or_streaming_rows() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let reply = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            let value = script_eval!(vm, {mod.widgets.AgentReply {}});
            let widget = WidgetRef::script_from_value(vm, value);
            widget.register_as_ui_root(vm);
            widget.as_agent_reply()
        });
        let body = format!("# 长答案\n{}\nFULL-END", "正文\n".repeat(100));
        reply.populate(&mut cx, "account|room|first".into(), &body, None, false, false);
        for (path, expected) in [
            (ids!(answer_actions.answer_copy), AnswerAction::Copy),
            (ids!(answer_actions.answer_forward), AnswerAction::Forward),
            (ids!(answer_actions.answer_markdown), AnswerAction::Markdown),
            (ids!(answer_actions.answer_pdf), AnswerAction::Pdf),
        ] {
            let uid = reply.borrow().unwrap().view.navigation_bar_button(&mut cx, path).widget_uid();
            let actions = cx.capture_actions(|cx| cx.widget_action(uid, crate::shared::navigation_bar_button::NavigationBarButtonAction::Clicked));
            assert_eq!(reply.clicked_action(&mut cx, &actions), Some(expected));
        }
        assert_eq!(reply.borrow().unwrap().reveal.target, body);
        assert!(!reply.borrow().unwrap().view.view(&mut cx, ids!(answer_actions)).visible());
        let uid = reply.borrow().unwrap().view.navigation_bar_button(&mut cx, ids!(answer_actions.answer_pdf)).widget_uid();
        let actions = cx.capture_actions(|cx| cx.widget_action(uid, crate::shared::navigation_bar_button::NavigationBarButtonAction::Clicked));
        reply.populate(&mut cx, "account|other-room|stream".into(), "partial", None, true, true);
        assert_eq!(reply.clicked_action(&mut cx, &actions), None);
        assert!(!reply.borrow().unwrap().view.view(&mut cx, ids!(answer_actions)).visible());
        reply.hide(&mut cx);
        assert_eq!(reply.clicked_action(&mut cx, &actions), None);
        reply.populate(&mut cx, "other-account|room|final".into(), "new answer", None, false, false);
        assert_eq!(reply.borrow().unwrap().reveal.target, "new answer");
        assert!(!reply.borrow().unwrap().view.view(&mut cx, ids!(answer_actions)).visible());
    }
    #[test]
    fn folded_and_expanded_agent_reply_both_use_rich_text() {
        let mut cx=Cx::new(Box::new(|_,_|{}));
        let reply=cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            let value=script_eval!(vm,{mod.widgets.AgentReply {}});
            let widget=WidgetRef::script_from_value(vm,value);
            widget.register_as_ui_root(vm);
            widget.as_agent_reply()
        });
        let body=format!("## 调研\n\n**结论**\n\n{}", "正文\n".repeat(12));
        let rich=super::super::presentation::markdown_body(&body).unwrap();
        reply.populate(&mut cx,"fixture".into(),&body,Some(&rich),false,false);
        let mut inner=reply.borrow_mut().unwrap();
        assert!(inner.view.navigation_bar_button(&mut cx,ids!(agent_reply_collapse)).visible());
        assert!(!inner.view.navigation_bar_button(&mut cx,ids!(agent_reply_expand)).visible());
        assert!(inner.view.view(&mut cx,ids!(agent_reply_body.html_view)).visible());
        assert!(!inner.view.view(&mut cx,ids!(agent_reply_body.plaintext_view)).visible());
        for (path, collapsed) in [(ids!(agent_reply_collapse), true), (ids!(agent_reply_expand), false)] {
            let uid = inner.view.navigation_bar_button(&mut cx, path).widget_uid();
            let actions = cx.capture_actions(|cx| cx.widget_action(uid, crate::shared::navigation_bar_button::NavigationBarButtonAction::Clicked));
            inner.handle_event(&mut cx, &Event::Actions(actions), &mut Scope::empty());
            assert_eq!(cx.global::<CollapsedReplies>().ids.contains("fixture"), collapsed);
            assert_eq!(inner.view.navigation_bar_button(&mut cx, ids!(agent_reply_expand)).visible(), collapsed);
            assert_eq!(inner.view.navigation_bar_button(&mut cx, ids!(agent_reply_collapse)).visible(), !collapsed);
            assert!(inner.view.view(&mut cx,ids!(agent_reply_body.html_view)).visible());
            assert_eq!(inner.reveal.target,body);
        }
    }
    #[test]
    fn folding_is_bounded_and_preserves_graphemes() {
        assert!(fold_preview("short 中文").is_none());
        let body = "👨‍👩‍👧‍👦中文".repeat(500);
        let preview = fold_preview(&body).unwrap();
        assert_eq!(preview.graphemes(true).count(), 401);
        assert!(body.starts_with(preview.trim_end_matches('…')));
        assert_eq!(
            fold_preview(&"line\n".repeat(10)).unwrap(),
            "line\nline\nline…"
        );
    }
    #[test]
    fn reveal_handles_rewrites_completion_stalls_and_historical_messages() {
        let now = Instant::now();
        let mut r = Reveal::default();
        r.update("Hello 👨‍👩‍👧‍👦 中文", true, true, now);
        r.tick(now);
        r.update("Hi 中文", true, true, now);
        r.tick(now);
        assert!(r.target.is_char_boundary(r.visible_bytes));
        r.update("Final answer 中文", false, true, now);
        assert_eq!(r.visible_bytes, r.target.len());
        assert!(!r.active());
        r.update("unfinished", true, true, now);
        r.tick(now + STALL);
        assert!(r.stalled);
        assert!(!r.active());
        r.update("old live text", true, false, now);
        assert_eq!(r.visible_bytes, r.target.len());
        assert!(!r.active());
    }
    #[test]
    fn long_stream_keeps_graphemes_and_immediately_settles_with_the_original_preview() {
        let now = Instant::now();
        let mut r = Reveal::default();
        let body = "**中文**👨‍👩‍👧‍👦\n".repeat(180);
        r.update(&body, true, true, now);
        assert_eq!(r.interval(), 0.2);
        r.tick(now);
        let shown = r.visible_bytes;
        assert!(shown > 0 && shown < body.len());
        assert!(r.preview.is_none());
        let appended = format!("{body}more");
        r.update(&appended, true, true, now);
        assert_eq!(r.visible_bytes, shown);
        let edited = appended.replacen("中文", "正文", 1);
        r.update(&edited, true, true, now);
        assert_eq!(r.visible_bytes, 2);
        r.update(&edited, false, true, now);
        assert_eq!(r.preview, fold_preview(&edited));
        assert_eq!(r.visible_bytes, edited.len());
        assert_eq!(r.target, edited);
    }
    #[test]
    fn final_edit_removes_the_live_marker() {
        assert!(content_is_live(
            &serde_json::json!({"org.matrix.msc4357.live": {}})
        ));
        assert!(!content_is_live(
            &serde_json::json!({"org.matrix.msc4357.live": true, "m.new_content": {"body":"done"}})
        ));
        assert!(!content_is_live(
            &serde_json::json!({"org.matrix.msc4357.live": "invalid"})
        ));
    }
    #[test]
    fn hiding_an_already_hidden_reply_schedules_no_redraw() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let reply = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            let value = script_eval!(vm, {mod.widgets.AgentReply {}});
            let widget = WidgetRef::script_from_value(vm, value);
            widget.register_as_ui_root(vm);
            widget.as_agent_reply()
        });
        reply.populate(&mut cx, "account|room|ev1".into(), "hello", None, false, false);
        reply.hide(&mut cx);
        cx.new_draw_event = DrawEvent::default();
        // Repeating hide() on an already-hidden reply (as RoomScreen does for non-agent rows)
        // must not schedule a follow-up frame.
        reply.hide(&mut cx);
        assert!(!cx.new_draw_event.will_redraw());
        // Clearing selection on an unselected HtmlOrPlaintext must also schedule no redraw.
        if let Some(inner) = reply.borrow() {
            inner.view.html_or_plaintext(&mut cx, ids!(agent_reply_body)).clear_selection(&mut cx);
        }
        assert!(!cx.new_draw_event.will_redraw());
    }

    #[test]
    fn incremental_stream_cache_splits_blocks_safely_and_sanitizes_html() {
        let mut cache = StreamHtmlCache::default();
        let part1 = "## 标题\n\n**时间点很重要：**截至\n\n```rust\nlet x = 1;\n\nlet y = 2;\n```\n\n第二段正文";
        // Inside the fenced code block, `\n\n` must NOT be treated as a split boundary.
        let inside_fence = "## 标题\n\n**时间点很重要：**截至\n\n```rust\nlet x = 1;\n\nlet y = 2;";
        let split_in_fence = safe_markdown_split(inside_fence);
        assert!(
            !inside_fence[..split_in_fence].contains("```rust"),
            "must not split inside an unclosed code fence"
        );
        let html1 = cache.render_streaming_fragment(part1).unwrap();
        assert!(cache.committed_bytes > 0);
        assert!(html1.body.contains("<h2>标题</h2>"));
        assert!(html1.body.contains("<strong>时间点很重要：</strong>截至"));
        assert!(html1.body.contains("<pre>"));
        assert!(html1.body.contains("第二段正文"));

        // Growing the tail reuses committed prefix without dropping content, and still sanitizes XSS.
        let part2 = format!("{part1}\n\n**第三段**\n\n<script>evil()</script>");
        let prev_committed = cache.committed_bytes;
        let html2 = cache.render_streaming_fragment(&part2).unwrap();
        assert!(cache.committed_bytes >= prev_committed);
        assert!(!html2.body.contains("<script"));
        assert!(html2.body.contains("<strong>第三段</strong>"));

        // Rewrite invalidates committed prefix cleanly.
        cache.invalidate_prefix_if_rewritten(4);
        assert_eq!(cache.committed_bytes, 0);
        assert!(cache.prefix_html.is_empty());
    }

    #[test]
    fn reload_stops_streaming_timer_and_resets_cached_render_state() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let (template_ref, mut widget) = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            let value = script_eval!(vm, { mod.widgets.AgentReply {} });
            let template_obj = value.as_object().expect("AgentReply template object");
            let template_ref = vm.new_object_ref(template_obj);
            let widget = WidgetRef::script_from_value(vm, value);
            widget.register_as_ui_root(vm);
            (template_ref, widget)
        });
        let reply = widget.as_agent_reply();
        reply.populate(
            &mut cx,
            "account|room|stream".into(),
            "Streaming reply body",
            None,
            true,
            true,
        );
        {
            let inner = reply.borrow().unwrap();
            assert_ne!(inner.timer.0, 0, "live reply must arm reveal timer");
            assert_eq!(inner.identity, "account|room|stream");
            assert!(inner.rendered.is_some());
        }

        // Simulate PortalList `reuse_items: true` reload cycle.
        cx.with_vm(|vm| {
            let val: ScriptValue = template_ref.as_object().into();
            widget.script_apply(vm, &Apply::Reload, &mut Scope::empty(), val);
        });
        {
            let inner = reply.borrow().unwrap();
            assert_eq!(inner.timer.0, 0, "reload must stop and clear reveal timer");
            assert!(inner.identity.is_empty());
            assert!(inner.reveal.target.is_empty());
            assert!(inner.formatted.is_none());
            assert!(inner.rendered.is_none());
            assert!(inner.applied_collapsed_gen.is_none());
            assert!(inner.applied_language.is_none());
        }

        // Re-populating the same identity after reload must repopulate the cleared body.
        reply.populate(
            &mut cx,
            "account|room|stream".into(),
            "Streaming reply body",
            None,
            false,
            false,
        );
        let inner = reply.borrow().unwrap();
        assert_eq!(
            inner
                .view
                .label(&cx, ids!(agent_reply_body.plaintext_view.pt_label))
                .text(),
            "Streaming reply body"
        );
    }
}
