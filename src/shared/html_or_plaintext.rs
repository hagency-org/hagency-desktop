//! A `HtmlOrPlaintext` view can display either plaintext or rich HTML content.


use makepad_widgets::*;
use matrix_sdk::{ruma::{matrix_uri::MatrixId, MatrixToUri, MatrixUri, RoomOrAliasId}, OwnedServerName};

use crate::{avatar_cache::{self, AvatarCacheEntry}, profile::user_profile_cache, room_preview_cache::{self, CachedRoomPreview}, sliding_sync::current_user_id, utils};

use super::avatar::{AvatarImage, AvatarState, AvatarWidgetExt};

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*

    mod.widgets.MessagePlaintext = #(MessagePlaintext::register_widget(vm)) {
        ..mod.widgets.TextFlow
        width: Fill height: Fit
        padding: 0
        selectable: true
        draw_selection +: { color: mod.widgets.RINX_TEXT_SELECTION_BG }
    }

    // A pill-shaped widget that displays a Matrix link,
    // either a link to a user, a room, or a message in a room.
    //
    // The outer widget derefs to View (not RoundedView), so we nest a
    // RoundedView child to get the rounded background + border_radius shader.
    mod.widgets.MatrixLinkPill = #(MatrixLinkPill::register_widget(vm)) {
        width: Fit, height: Fit,
        cursor: MouseCursor.Hand,

        pill_bg := RoundedView {
            width: Fit, height: Fit,
            flow: Right,
            align: Align{ y: 0.5 }
            padding: Inset{ left: 6, right: 4, bottom: -3, top: -3 }
            margin: Inset{ right: 1 }
            spacing: 1,

            show_bg: true,
            draw_bg +: {
                color: (RBX_ACCENT_SOFT)
                border_radius: 6.0
            }

            avatar := Avatar {
                height: (MESSAGE_FONT_SIZE + 5), width: (MESSAGE_FONT_SIZE + 5),
                // White bg so transparent avatar images are visible on the
                // pill's black background.
                img_view +: {
                    show_bg: true,
                    draw_bg +: { color: mod.widgets.RINX_SURFACE }
                }
                text_view +: {
                    text +: {
                        draw_text +: {
                            text_style: TITLE_TEXT { font_size: (MESSAGE_FONT_SIZE - 2) }
                        }
                    }
                }
            }

            title := Label {
                flow: Flow.Right { wrap: false },
                width: Fit{max: FitBound.Rel{base: Base.Line, factor: 1.0}},
                max_lines: 1,
                text_overflow: Ellipsis,
                draw_text +: {
                    color: (RBX_ACCENT),
                    text_style: MESSAGE_TEXT_STYLE { font_size: (MESSAGE_FONT_SIZE), line_spacing: 1.0 },
                }
                text: #(crate::i18n::tr("Unknown")),
            }
        }
    }

    // A RobrixHtmlLink is either a regular Html link (default) or a Matrix link.
    // The Matrix link is a pill-shaped widget with an avatar and a title.
    mod.widgets.RobrixHtmlLink = #(RobrixHtmlLink::register_widget(vm)) {
        width: Fit, height: Fit,
        align: Align{ y: 0.5 },

        html_link := HtmlLink {
            hover_color: (RBX_LINK_HOVER)
            grab_key_focus: false,
            padding: Inset{left: 1.0, right: 1.5},
        }

        matrix_link_view := View {
            visible: false
            width: Fit, height: Fit,

            matrix_link := mod.widgets.MatrixLinkPill { }
        }
    }

    // This is an HTML subwidget used to handle `<font>` and `<span>` tags,
    // specifically: foreground text color, background color, and spoilers.
    mod.widgets.MatrixHtmlSpan = #(MatrixHtmlSpan::register_widget(vm)) {
        width: Fit, height: Fit,
        align: Align{x: 0., y: 0.}
    }


    // A centralized widget where we define styles and custom elements for HTML
    // message content. This is a wrapper around Makepad's built-in `Html` widget.
    mod.widgets.MessageHtml = Html {
        padding: 0.0,
        width: Fill, height: Fit, // see comment in `HtmlOrPlaintext`
        // `RowAlign.Center` vertically centers each walk on its row. With the
        // per-row FinishedWalk support in draw_walk_resumable_with, each visual
        // row of wrapped text gets its own walk entry, so centering applies
        // correctly even when a pill and multi-row text share the first line.
        flow: Flow.Right{wrap: true, row_align: RowAlign.Center},
        align: Align{ y: 0.5 }
        font_size: (MESSAGE_FONT_SIZE),
        font_color: (MESSAGE_TEXT_COLOR),
        draw_text +: { color: (MESSAGE_TEXT_COLOR) }
        draw_selection +: { color: mod.widgets.RINX_TEXT_SELECTION_BG }
        text_style_normal: mod.widgets.MESSAGE_TEXT_STYLE {
            font_size: (MESSAGE_FONT_SIZE)
            line_spacing: (MESSAGE_TEXT_LINE_SPACING)
        }
        text_style_italic: theme.font_italic {
            font_size: (MESSAGE_FONT_SIZE)
            line_spacing: (MESSAGE_TEXT_LINE_SPACING)
        }
        text_style_bold: theme.font_bold {
            font_size: (MESSAGE_FONT_SIZE)
            line_spacing: (MESSAGE_TEXT_LINE_SPACING)
        }
        text_style_bold_italic: theme.font_bold_italic {
            font_size: (MESSAGE_FONT_SIZE)
            line_spacing: (MESSAGE_TEXT_LINE_SPACING)
        }
        text_style_fixed: theme.font_code {
            font_size: (MESSAGE_FONT_SIZE)
            line_spacing: (MESSAGE_TEXT_LINE_SPACING)
        }
        draw_block +: {
            line_color: (MESSAGE_TEXT_COLOR)
            sep_color: (MESSAGE_TEXT_COLOR)
            code_color: (RBX_BG_SUNKEN)
            quote_bg_color: (RBX_BG_SUNKEN)
            quote_fg_color: (MESSAGE_TEXT_COLOR)
        }

        quote_layout: Layout{ flow: Flow.Right{wrap: true, row_align: RowAlign.Center}, spacing: 0, padding: Inset{left: 15, top: 10.0, bottom: 10.0}, }
        quote_walk: Walk{ width: Fill, height: Fit, margin: Inset{ top: 5, bottom: 5, left: 0 } }

        sep_walk: Walk{ width: Fill, height: 4., margin: Inset{ top: 10, bottom: 10 } }

        list_item_layout: Layout{ flow: Flow.Right{wrap: true, row_align: RowAlign.Center}, padding: Inset{left: 5.0, top: 1.0, bottom: 1.0}, }
        list_item_marker_pad: 8.0
        list_item_walk: Walk{ width: Fill, height: Fit, margin: Inset{ left: 0, right: 0, top: 1, bottom: 3 } }
        code_layout: Layout{ flow: Flow.Right{wrap: true}, padding: Inset{top: 15.0, bottom: 15.0, left: 15, right: 5 } }
        code_walk: Walk{ width: Fill, height: Fit, margin: Inset{ top: 10, bottom: 10, left: 0, right: 0 } }

        heading_margin: Inset{ top: 1.0, bottom: 0.1 }
        paragraph_margin: Inset{ top: 0.33, bottom: 0.33 }

        inline_code_padding: Inset{top: 2.5, bottom: 1.5, left: 5, right: 5 }
        inline_code_margin: Inset{ left: 0, right: 0, bottom: 2, top: 2 }
        fixed_font_size_scale: 0.9 // 90% of the normal font size (slightly smaller)

        font := mod.widgets.MatrixHtmlSpan { }
        span := mod.widgets.MatrixHtmlSpan { }
        a := mod.widgets.RobrixHtmlLink { }
        img := mod.widgets.InlineImage { }
        chatdiagram := #(ChatDiagram::register_widget(vm)) {
            ..mod.widgets.MarkdownDiagram
            scroll_bars: ScrollBars {
                show_scroll_x: true
                show_scroll_y: false
                scroll_bar_x: mod.widgets.ChatScrollBar {}
            }
            draw_selection +: {color: mod.widgets.RINX_TEXT_SELECTION_BG}
            // A diagram is a straight-alpha PNG whose clear texels are black,
            // and it is drawn downscaled: filtering mixes that black into the
            // edge beside it, a grey line down the right side. Undo the mix.
            image +: {draw_bg +: {pixel: fn() {
                let color = self.get_color()
                let rgb = min(color.xyz / max(color.w, 0.0001), vec3(1.0))
                return Pal.premul(vec4(rgb, color.w * self.opacity))
            }}}
        }

        body: "",
    }

    // A view container that displays either plaintext (a simple `Label`)
    // or rich HTML content (an instance of `MessageHtml`).
    //
    // Key Usage Notes:
    // * Labels need their width to be Fill *and* all of their parent views
    //   also need to have their width set to Fill. Otherwise, the label
    //   won't wrap text properly.
    // * They also need their height to be Fit along with all of their parent views,
    //   otherwise their total height will be zero (when a Fit is inside of a Fill),
    //   resulting in nothing being displayed.
    mod.widgets.HtmlOrPlaintext = #(HtmlOrPlaintext::register_widget(vm)) {
        width: Fill, height: Fit, // see above comment
        flow: Overlay

        plaintext_view := View {
            visible: true,
            width: Fill, height: Fit, // see above comment
            flow: Overlay
            pt_label := Label {
                width: Fill, height: Fit, // see above comment
                flow: Flow.Right{wrap: true},
                padding: 0,
                draw_text +: {
                    color: (MESSAGE_TEXT_COLOR),
                    text_style: mod.widgets.MESSAGE_TEXT_STYLE { font_size: (MESSAGE_FONT_SIZE) },
                }
            }
            selection_view := View {
                visible: false
                width: Fill height: Fit
                text := mod.widgets.MessagePlaintext {}
            }
        }

        html_view := View {
            visible: false,
            width: Fill, height: Fit, // see above comment
            html := mod.widgets.MessageHtml {}
        }
    }

    // Lightweight plaintext-only variant of `HtmlOrPlaintext` used by `Plain*`
    // message fast-path templates: omits `html_view` / `MessageHtml` (and its
    // TextFlow, link pills, diagrams, and 5 rich font styles) while exposing the
    // exact same `HtmlOrPlaintext` widget API, selection, and typography.
    mod.widgets.PlaintextOnly = #(HtmlOrPlaintext::register_widget(vm)) {
        width: Fill, height: Fit,
        flow: Overlay

        plaintext_view := View {
            visible: true,
            width: Fill, height: Fit,
            flow: Overlay
            pt_label := Label {
                width: Fill, height: Fit,
                flow: Flow.Right{wrap: true},
                padding: 0,
                draw_text +: {
                    color: (MESSAGE_TEXT_COLOR),
                    text_style: mod.widgets.MESSAGE_TEXT_STYLE { font_size: (MESSAGE_FONT_SIZE) },
                }
            }
            selection_view := View {
                visible: false
                width: Fill height: Fit
                text := mod.widgets.MessagePlaintext {}
            }
        }
    }
}

/// Plain text is drawn directly into Makepad's native TextFlow, without HTML
/// escaping/parsing. The hidden Label retains the existing typography and the
/// natural-width measurement used by compact chat bubbles.
#[derive(Script, ScriptHook, Widget)]
pub struct MessagePlaintext {
    #[source] source: ScriptObjectRef,
    #[deref] flow: TextFlow,
    #[live] text: ArcStringMut,
}

impl Widget for MessagePlaintext {
    fn semantics(&self, cx: &Cx, node: &mut a11y_tree::Node) {
        let _ = cx;
        node.role = a11y_tree::Role::Document;
        makepad_platform::a11y::set_string(&mut node.name, self.text.as_ref());
    }

    fn is_interactive(&self) -> bool {
        false
    }

    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        self.flow.handle_event(cx, event, scope);
    }

    fn draw_walk(&mut self, cx: &mut Cx2d, _scope: &mut Scope, walk: Walk) -> DrawStep {
        self.flow.begin(cx, walk);
        self.flow.draw_text(cx, self.text.as_ref());
        self.flow.end(cx);
        DrawStep::done()
    }

    fn text(&self) -> String { self.text.as_ref().to_owned() }

    fn set_text(&mut self, cx: &mut Cx, text: &str) {
        if self.text.as_ref() != text {
            self.flow.clear_selection();
            self.text.set(text);
            self.redraw(cx);
        }
    }
}

#[derive(Debug, Clone, Default)]
pub enum RobrixHtmlLinkAction {
    ClickedMatrixLink {
        /// The URL of the link, which is only temporarily needed here
        /// because we don't fully handle MatrixId links directly in-app yet.
        url: String,
        matrix_id: MatrixId,
        via: Vec<OwnedServerName>,
        key_modifiers: KeyModifiers,
    },
    #[default]
    None,
}

/// A RobrixHtmlLink is either a regular `HtmlLink` (default) or a Matrix link.
///
/// Matrix links are displayed using the [`MatrixLinkPill`] widget.
#[derive(Script, Widget)]
struct RobrixHtmlLink {
    #[deref] view: View,

    /// The displayable text of the link.
    /// This should be set automatically by the Html widget
    /// when it parses and draws an Html `<a>` tag.
    #[live] pub text: ArcStringMut,
    /// The URL of the link.
    /// This is set by the `on_after_new_scoped()` hook below.
    #[live] pub url: String,

    // Matrix link details parsed from `url` one time (in `on_after_new_scoped`).
    #[rust] matrix_id: Option<MatrixId>,
    #[rust] via: Vec<OwnedServerName>,
}

impl ScriptHook for RobrixHtmlLink {
    fn on_after_new_scoped(&mut self, _vm: &mut ScriptVm, scope: &mut Scope) {
        if let Some(doc) = scope.props.get::<makepad_html::HtmlDoc>() {
            let mut walker = doc.new_walker_with_index(scope.index + 1);
            while let Some((lc, attr)) = walker.while_attr_lc() {
                match lc {
                    live_id!(href) => {
                        self.url = attr.into();
                        break;
                    }
                    _ => { }
                }
            }
        }

        (self.matrix_id, self.via) = if let Ok(uri) = MatrixToUri::parse(&self.url) {
            (Some(uri.id().to_owned()), uri.via().to_vec())
        } else if let Ok(uri) = MatrixUri::parse(&self.url) {
            (Some(uri.id().to_owned()), uri.via().to_vec())
        } else {
            (None, Vec::new())
        };
    }
}

impl Widget for RobrixHtmlLink {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        self.view.handle_event(cx, event, scope)
    }

    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        // A Matrix link renders as a pill; anything else as regular inline Html link.
        if self.matrix_id.is_some() {
            self.draw_matrix_pill(cx, scope, walk)
        } else {
            self.draw_html_link(cx, scope, walk)
        }
    }

    fn text(&self) -> String {
        self.text.as_ref().to_string()
    }

    fn set_text(&mut self, cx: &mut Cx, v: &str) {
        // Html hands each custom widget its label again on every draw. A redraw asked for
        // while drawing is drawn in the next frame, so only a changed label may ask for one.
        if self.text.as_ref() != v {
            self.text.as_mut_empty().push_str(v);
            self.redraw(cx);
        }
    }
}

impl RobrixHtmlLink {
    /// Draws the Matrix link pill as an atomic inline block.
    ///
    /// The pill is drawn via `matrix_link_view.draw_walk` directly (not
    /// `self.view.draw_walk`). Its turtle allocates the pill's natural height
    /// in the parent TextFlow. `RowAlign::Center` on the parent `MessageHtml`
    /// handles vertical centering: at each visual-row boundary, `finish_row`
    /// shifts shorter items (text) down so their vertical centers align with
    /// the tallest item (the pill) on that row.
    fn draw_matrix_pill(
        &mut self,
        cx: &mut Cx2d,
        scope: &mut Scope,
        walk: Walk,
    ) -> DrawStep {
        if let Some(matrix_id) = self.matrix_id.as_ref() {
            if let Some(mut pill) = self.matrix_link_pill(cx, ids!(matrix_link)).borrow_mut() {
                pill.populate_pill(cx, &self.url, matrix_id, &self.via, self.text.as_ref());
            }
        }
        let matrix_link_view_ref = self.view(cx, ids!(matrix_link_view));
        matrix_link_view_ref.set_visible(cx, true);
        let Some(mut matrix_link_view) = matrix_link_view_ref.borrow_mut() else {
            return DrawStep::done();
        };
        matrix_link_view.draw_walk(cx, scope, walk)
    }

    /// Draws the inner `HtmlLink` as inline wrapping text.
    ///
    /// We invoke `HtmlLink::draw_walk` directly rather than going through
    /// `self.view.draw_walk`. Going through the outer View would open a new
    /// turtle, which in turn would become the turtle that `tf.draw_text()`
    /// reads inside `HtmlLink::draw_walk` — that turtle has `width: Fit` and
    /// therefore no wrap bound, so the link text would refuse to break across
    /// lines. By calling `draw_walk` directly on the `HtmlLink`, the current
    /// turtle remains the parent Html widget's `TextFlow` turtle, which has
    /// the full message width and wraps correctly.
    fn draw_html_link(
        &mut self,
        cx: &mut Cx2d,
        scope: &mut Scope,
        walk: Walk,
    ) -> DrawStep {
        // Hide the pill view in case we're switching away from pill mode.
        // (No-op if it was already hidden.) `HtmlLink` has no `visible` field
        // so there's nothing analogous to set on it.
        self.view(cx, ids!(matrix_link_view)).set_visible(cx, false);

        let mut html_link_ref = self.html_link(cx, ids!(html_link));
        html_link_ref.set_url(&self.url);
        html_link_ref.set_text(cx, self.text.as_ref());

        let Some(mut html_link) = html_link_ref.borrow_mut() else {
            return DrawStep::done();
        };
        html_link.draw_walk(cx, scope, walk)
    }
}

/// A pill-shaped widget that shows a Matrix link as an avatar and a title.
///
/// This can be a link to a user, a room, or an event in a room.
#[derive(Script, Widget)]
struct MatrixLinkPill {
    #[deref] view: View,

    #[rust] matrix_id: Option<MatrixId>,
    #[rust] via: Vec<OwnedServerName>,
    #[rust] url: String,
    #[rust] link_text: String,
    #[rust] refresh_pending: bool,
    #[rust] cache_revision: u64,
    #[rust] preview_expires_at: Option<std::time::Instant>,
    /// The mention style the pill wears now: `Some(true)` filled (you or @room),
    /// `Some(false)` soft, `None` not styled since it was last applied from script.
    #[rust] filled_style: Option<bool>,
}

impl ScriptHook for MatrixLinkPill {
    fn on_after_apply(&mut self, _vm: &mut ScriptVm, _apply: &Apply, _scope: &mut Scope, _value: ScriptValue) {
        // Applying the pill itself (creation, a style reload) puts the template's
        // colours back, so the mention style has to be put on again.
        self.filled_style = None;
        self.refresh_pending = true;
    }
}

impl Widget for MatrixLinkPill {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, _scope: &mut Scope) {
        // Handle hover (to set the cursor) and click in a single hit-test,
        // avoiding the overhead of event-propagation to all child widgets.
        match event.hits(cx, self.area()) {
            Hit::FingerHoverIn(_) | Hit::FingerHoverOver(_) => {
                if let Some(cursor) = self.cursor {
                    cx.set_cursor(cursor);
                }
            }
            Hit::FingerUp(fe) if fe.is_over && fe.is_primary_hit() && fe.was_tap() => {
                if let Some(matrix_id) = self.matrix_id.clone() {
                    cx.widget_action(
                        self.widget_uid(),
                        RobrixHtmlLinkAction::ClickedMatrixLink {
                            matrix_id,
                            via: self.via.clone(),
                            key_modifiers: fe.modifiers,
                            url: self.url.clone(),
                        }
                    );
                }
            }
            _ => (),
        }
    }

    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        self.view.draw_walk(cx, scope, walk)
    }

    fn set_text(&mut self, cx: &mut Cx, v: &str) {
        self.label(cx, ids!(title)).set_text(cx, v);
    }
}

impl MatrixLinkPill {
    /// Populates this pill's info based on the given Matrix ID and via servers.
    fn populate_pill(&mut self, cx: &mut Cx, url: &str, matrix_id: &MatrixId, via: &[OwnedServerName], link_text: &str) {
        let same_link = self.url == url && self.matrix_id.as_ref() == Some(matrix_id)
            && self.via == via && self.link_text == link_text;
        let revision = crate::profile::display_cache_revision();
        if same_link && !self.refresh_pending && self.cache_revision == revision
            && self.preview_expires_at.is_none_or(|t| std::time::Instant::now() < t)
        {
            return;
        }
        if !same_link {
            url.clone_into(&mut self.url);
            self.matrix_id = Some(matrix_id.clone());
            via.clone_into(&mut self.via);
            link_text.clone_into(&mut self.link_text);
        }
        self.cache_revision = revision;
        self.refresh_pending = false;
        self.preview_expires_at = None;

        let is_room_mention = link_text == "@room";
        let is_self_mention = matches!(matrix_id, MatrixId::User(uid) if current_user_id().is_some_and(|u| &u == uid));

        // Two tiers drawn from the accent pair: a mention of someone else is a
        // quiet soft chip, while a mention of *you* (or @room) is filled.
        // A recycled pill is restyled when its tier differs, so it never keeps a
        // stale style after a message edit. Applying a style requests a redraw.
        let filled = is_room_mention || is_self_mention;
        if self.filled_style != Some(filled) {
            self.filled_style = Some(filled);
            let mut pill_bg = self.view(cx, ids!(pill_bg));
            let mut title = pill_bg.label(cx, ids!(title));
            if filled {
                script_apply_eval!(cx, pill_bg, { draw_bg +: { color: mod.widgets.RBX_ACCENT } });
                script_apply_eval!(cx, title, { draw_text +: { color: mod.widgets.RBX_FG_ON_ACCENT } });
            } else {
                script_apply_eval!(cx, pill_bg, { draw_bg +: { color: mod.widgets.RBX_ACCENT_SOFT } });
                script_apply_eval!(cx, title, { draw_text +: { color: mod.widgets.RBX_ACCENT } });
            }
        }

        // Handle a user ID link by querying the user profile cache.
        if let MatrixId::User(user_id) = matrix_id {
            let profile_pair = user_profile_cache::with_user_profile(
                cx,
                user_id.clone(),
                None,
                true,
                |profile, _| { (profile.username.clone(), profile.avatar_state.clone()) }
            );
            let (profile_name, avatar_state) = profile_pair.unwrap_or((None, AvatarState::Unknown));
            // Keep the room-specific name carried by the mention while profile
            // data loads; never flash the full ID in its place.
            let label = if link_text.trim().is_empty() || link_text == user_id.as_str() || link_text.starts_with("https://matrix.to/") {
                profile_name.as_deref()
            } else { Some(link_text) };
            let name = super::mention_text::user_label(user_id, label).to_owned();
            self.set_text(cx, &name);
            self.populate_avatar(cx, &avatar_state, &name);
            return;
        }

        // Handle a room ID, alias, or event link by querying the room preview cache.
        let room_or_alias_id: Option<&RoomOrAliasId> = match matrix_id {
            MatrixId::Room(room_id) => Some((&**room_id).into()),
            MatrixId::RoomAlias(alias) => Some((&**alias).into()),
            MatrixId::Event(room_or_alias, _) => Some(room_or_alias),
            _ => None,
        };
        if let Some(room_or_alias_id) = room_or_alias_id {
            if let CachedRoomPreview::Loaded { room_name_id, room_avatar, expires_at } =
                room_preview_cache::get_or_fetch_room_preview(cx, room_or_alias_id, via)
            {
                // `RoomNameId::Display` would print "Room ID !xyz:server" for
                // empty names; the pill should show just the bare room ID
                // instead, matching the pre-cache behavior.
                let resolved_name = if room_name_id.is_empty() {
                    room_name_id.room_id().as_str().to_owned()
                } else {
                    room_name_id.to_string()
                };
                // For @room mentions, show "@room" as the title, not the room name.
                let display_name = if is_room_mention { "@room" } else { resolved_name.as_str() };
                self.label(cx, ids!(title)).set_text(cx, display_name);
                self.populate_avatar(cx, &room_avatar, display_name);
                self.preview_expires_at = Some(expires_at);
                return;
            }
        }
        // While waiting for the async request to complete, show "@room" or the room ID/alias.
        let fallback_name = if is_room_mention {
            "@room".to_owned()
        } else {
            match matrix_id {
                MatrixId::Room(room_id) => room_id.as_str().to_owned(),
                MatrixId::RoomAlias(alias) => alias.as_str().to_owned(),
                MatrixId::Event(room_or_alias, _) => format!("Message in {}", room_or_alias.as_str()),
                _ => String::new(),
            }
        };
        self.set_text(cx, &fallback_name);
        self.populate_avatar(cx, &AvatarState::Unknown, &fallback_name);
    }

    /// Renders the pill avatar from the given [`AvatarState`], falling back to
    /// a text avatar built from `display_name` when no image is available.
    ///
    /// Handles all paths the pill needs:
    /// * `Loaded(bytes)` — paint bytes directly (room link cache).
    /// * `Known(Some(uri))` — fetch bytes via [`avatar_cache`] (user link).
    /// * `Known(None)` / `Unknown` / `Failed` — text fallback.
    fn populate_avatar(&self, cx: &mut Cx, avatar: &AvatarState, display_name: &str) {
        let avatar_ref = self.avatar(cx, ids!(avatar));
        let image: Option<AvatarImage> = match avatar {
            AvatarState::Loaded(image) => Some(image.clone()),
            AvatarState::Known(Some(uri)) => match avatar_cache::get_or_fetch_avatar(cx, uri) {
                AvatarCacheEntry::Loaded(data) => Some((uri.clone(), data).into()),
                _ => None,
            },
            _ => None,
        };
        if let Some(image) = image {
            let res = avatar_ref.show_image(
                cx,
                None, // Don't make this avatar clickable
                |cx, img_ref| utils::load_avatar_image(&img_ref, cx, &image),
            );
            if res.is_ok() {
                return;
            }
        }
        if let Some(MatrixId::User(user_id)) = &self.matrix_id {
            avatar_ref.show_user_text(cx, user_id, display_name);
        } else {
            avatar_ref.show_text(cx, None, None, display_name);
        }
    }
}


/// A widget used to display a single HTML `<span>` tag or a `<font>` tag.
#[derive(Script, Widget)]
struct MatrixHtmlSpan {
    #[uid] uid: WidgetUid,
    // TODO: this is unused; just here to invalidly satisfy the area provider.
    //       I'm not sure how to implement `fn area()` given that it has multiple area rects.
    #[redraw] #[area] area: Area,

    // TODO: remove these if they're unneeded
    #[walk] walk: Walk,
    #[layout] layout: Layout,

    #[rust] drawn_areas: SmallVec<[Area; 2]>,

    /// Whether to grab key focus when pressed.
    #[live(true)] grab_key_focus: bool,

    /// The text content within the `<span>` tag.
    #[live] text: ArcStringMut,
    /// The current display state of the spoiler.
    #[rust] spoiler: SpoilerDisplay,
    /// Foreground (text) color: the `data-mx-color` or `color` attributes.
    #[rust] fg_color: Option<Vec4>,
    /// Background color: the `data-mx-bg-color` attribute.
    #[rust] bg_color: Option<Vec4>,
}

impl ScriptHook for MatrixHtmlSpan {
    // After an MatrixHtmlSpan instance has been instantiated, we must
    // populate its struct fields from the `<span>` or `<font>` tag's attributes.
    fn on_after_new_scoped(&mut self, _vm: &mut ScriptVm, scope: &mut Scope) {
        // The attributes we care about (we allow all attributes in both tags):
        // * in `<font>` tags: `color`
        // * in `<span>` tags: `data-mx-color`, `data-mx-bg-color`, `data-mx-spoiler`
        if let Some(doc) = scope.props.get::<makepad_html::HtmlDoc>() {
            let mut walker = doc.new_walker_with_index(scope.index + 1);
            while let Some((lc, attr)) = walker.while_attr_lc() {
                match lc {
                    id!(color)
                    | id!(data-mx-color) => self.fg_color = utils::vec4_from_hex_str(attr),
                    id!(data-mx-bg-color) => self.bg_color = utils::vec4_from_hex_str(attr),
                    id!(data-mx-spoiler) => self.spoiler = SpoilerDisplay::Hidden { reason: attr.into() },
                    _ => ()
                }
            }
        }
    }
}




/// The possible states that a spoiler can be in: hidden or revealed.
///
/// The enclosed `reason` string is an optional reason given for why
/// the text is hidden; if empty, then no reason was given.
#[derive(Default, Debug)]
enum SpoilerDisplay {
    /// There is no spoiler at all.
    #[default]
    None,
    /// The spoiler text is hidden, with an optional reason given.
    Hidden { reason: String },
    /// The spoiler text is revealed, with an optional reason given.
    Revealed { reason: String },
}
impl SpoilerDisplay {
    /// Toggles the spoiler's display state.
    fn toggle(&mut self) {
        match self {
            SpoilerDisplay::Hidden { reason } => {
                let s = std::mem::take(reason);
                *self = SpoilerDisplay::Revealed { reason: s };
            }
            SpoilerDisplay::Revealed { reason } => {
                let s = std::mem::take(reason);
                *self = SpoilerDisplay::Hidden { reason: s };
            }
            SpoilerDisplay::None => { }
        }
    }

    /// Returns `true` if this spoiler is not `None`, i.e., if it's `Hidden` or `Revealed`.
    fn is_some(&self) -> bool {
        !matches!(self, SpoilerDisplay::None)
    }
}

impl Widget for MatrixHtmlSpan {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, _scope: &mut Scope) {
        let mut needs_redraw = false;
        for area in &self.drawn_areas {
            match event.hits(cx, *area) {
                Hit::FingerDown(..) if self.grab_key_focus => {
                    cx.set_key_focus(self.area);
                }
                Hit::FingerHoverIn(..) if self.spoiler.is_some() => {
                    cx.set_cursor(MouseCursor::Hand);
                }
                Hit::FingerUp(fe) if fe.is_over && fe.is_primary_hit() && fe.was_tap() => {
                    self.spoiler.toggle();
                    needs_redraw = true;
                }
                _ => (),
            }
        }
        if needs_redraw {
            for area in &self.drawn_areas {
                cx.redraw_area(*area);
            }
        }
    }

    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, _walk: Walk) -> DrawStep {
        let Some(tf) = scope.data.get_mut::<TextFlow>() else {
            return DrawStep::done();
        };

        // Here: the text flow has already began drawing,
        // so we just need to tweak the formatting and draw the text.
        tf.areas_tracker.push_tracker();
        let mut pushed_color = false;
        let mut pushed_inline_code = false;
        let mut old_code_color = None;

        if let Some(fg_color) = self.fg_color {
            tf.font_colors.push(fg_color);
            pushed_color = true;
        }

        if let Some(bg_color) = self.bg_color {
            // Reuse the inline code drawblock to set the background color.
            tf.inline_code.push();
            pushed_inline_code = true;
            old_code_color = Some(tf.draw_block.code_color);
            tf.draw_block.code_color = bg_color;
        }

        match &self.spoiler {
            SpoilerDisplay::Hidden { reason } | SpoilerDisplay::Revealed { reason } => {
                // Draw the spoiler reason text in the inherited italic font.
                tf.font_colors.push(tf.font_color);
                tf.italic.push();
                // tf.push_size_rel_scale(0.8);
                if reason.is_empty() {
                    tf.draw_text(cx, " [Spoiler]  ");
                } else {
                    tf.draw_text(cx, &format!(" [Spoiler: {}]  ", reason));
                }
                // tf.font_sizes.pop();
                tf.italic.pop();
                tf.font_colors.pop();

                // Now, draw the spoiler context text itself, either hidden or revealed.
                if matches!(self.spoiler, SpoilerDisplay::Hidden {..}) {
                    // Use a background color that is the same as the foreground color,
                    // which is a hacky way to make the spoiled text non-readable.
                    // In the future, we should use a proper blur effect.
                    let spoiler_bg_color = self.fg_color
                        .or_else(|| tf.font_colors.last().copied())
                        .unwrap_or(tf.font_color);

                    tf.inline_code.push();
                    let old_bg_color = tf.draw_block.code_color;
                    tf.draw_block.code_color = spoiler_bg_color;

                    tf.draw_text(cx, self.text.as_ref());

                    tf.draw_block.code_color = old_bg_color;
                    tf.inline_code.pop();

                } else {
                    tf.draw_text(cx, self.text.as_ref());
                }
            }
            SpoilerDisplay::None => {
                tf.draw_text(cx, self.text.as_ref());
            }
        }

        if pushed_color {
            tf.font_colors.pop();
        }
        if pushed_inline_code {
            tf.inline_code.pop();
        }
        if let Some(old_code_color) = old_code_color {
            tf.draw_block.code_color = old_code_color;
        }

        let (start, end) = tf.areas_tracker.pop_tracker();
        self.drawn_areas = SmallVec::from(
            &tf.areas_tracker.areas[start..end]
        );

        DrawStep::done()
    }

    fn text(&self) -> String {
        self.text.as_ref().to_string()
    }

    fn set_text(&mut self, cx: &mut Cx, v: &str) {
        // See RobrixHtmlLink::set_text: only a changed label asks for a redraw.
        if self.text.as_ref() != v {
            self.text.as_mut_empty().push_str(v);
            self.area.redraw(cx);
        }
    }
}


/// Chat diagrams use the same cached image as promotion and expose the
/// decoded Mermaid source to TextFlow selection, including on PNG failure.
#[derive(Script, ScriptHook, Widget)]
struct ChatDiagram {
    #[uid] uid: WidgetUid,
    #[source] source: ScriptObjectRef,
    #[walk] walk: Walk,
    #[live] scroll_bars: ScrollBars,
    #[redraw] #[live] image: Image,
    #[live] fallback: Label,
    #[live] draw_selection: DrawQuad,
    #[rust] selection: article_makepad::selection_slot::SelectionSlot,
    #[rust] payload: String,
    #[rust] plain: String,
    #[rust] dimensions: Option<(f64, f64)>,
    #[rust] scrollable_x: bool,
    #[rust] zoom_full: bool,
}
impl Widget for ChatDiagram {
    fn set_text(&mut self, cx: &mut Cx, text: &str) {
        if text == self.payload { return; }
        self.dimensions = None;
        self.scrollable_x = false;
        self.zoom_full = false;
        self.scroll_bars.set_scroll_x(cx, 0.0);
        self.payload.clear();
        self.plain.clear();
        self.fallback.set_text(cx, "Invalid diagram payload");
        if text.len() > 33 * 1024 { return; }
        self.payload.push_str(text);
        let Some((language, source)) = text.split_once(':') else { return };
        if article_makepad::content::unhex(language).as_deref() != Some("mermaid") { return; }
        let Some(source) = article_makepad::content::unhex(source) else { return };
        self.plain = source;
        if let Some(raster) = super::chat_mermaid::raster_cached_or_blocking(&self.plain) {
            let texture = super::chat_mermaid::upload_texture(cx, &raster);
            makepad_widgets::image_cache::ImageCacheImpl::set_texture(
                &mut self.image,
                Some(texture),
                0,
            );
            self.dimensions = Some((raster.preview.width as f64, raster.preview.height as f64));
        } else {
            makepad_widgets::image_cache::ImageCacheImpl::set_texture(&mut self.image, None, 0);
            self.fallback.set_text(cx, &self.plain);
        }
    }
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        if self.dimensions.is_none() {
            return;
        }
        if self.scrollable_x && !self.scroll_bars.handle_event(cx, event, scope).is_empty() {
            self.redraw(cx);
        }
        let hit_area = if self.scrollable_x {
            self.scroll_bars.area()
        } else {
            self.image.area()
        };
        match event.hits(cx, hit_area) {
            Hit::FingerHoverIn(_) => {
                if self.scrollable_x || self.zoom_full {
                    cx.set_cursor(MouseCursor::Hand);
                }
            }
            Hit::FingerUp(fe) if fe.is_over && fe.was_tap() && fe.is_primary_hit() => {
                self.zoom_full = !self.zoom_full;
                self.scroll_bars.set_scroll_x(cx, 0.0);
                self.redraw(cx);
            }
            _ => {}
        }
    }
    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, mut walk: Walk) -> DrawStep {
        let (step, area) = if let Some((width, height)) = self.dimensions {
            let available = cx.turtle().inner_rect().size.x;
            let layout = super::chat_mermaid::compute_viewport_layout(
                width,
                height,
                available,
                self.zoom_full,
            );
            self.scrollable_x = layout.scrollable_x;
            if layout.scrollable_x {
                let viewport_walk = Walk {
                    width: Size::Fixed(layout.viewport_width),
                    height: Size::Fixed(
                        layout.content_height + super::chat_mermaid::SCROLLBAR_CLEARANCE,
                    ),
                    ..walk
                };
                self.scroll_bars.begin(cx, viewport_walk, Layout::flow_right());
                let image_walk = Walk::fixed(layout.content_width, layout.content_height);
                let step = self.image.draw_walk(cx, scope, image_walk);
                self.scroll_bars.end(cx);
                (step, self.scroll_bars.area())
            } else {
                walk.width = Size::Fixed(layout.content_width);
                walk.height = Size::Fixed(layout.content_height);
                (self.image.draw_walk(cx, scope, walk), self.image.area())
            }
        } else {
            self.scrollable_x = false;
            (self.fallback.draw_walk(cx, scope, walk), self.fallback.area())
        };
        self.selection.register(scope, area, &self.plain);
        if self.selection.selected(0, self.plain.len()) {
            self.draw_selection.draw_abs(cx, area.rect(cx));
        }
        step
    }
}

#[derive(Script, Widget)]
pub struct HtmlOrPlaintext {
    #[source] source: ScriptObjectRef,
    #[deref] view: View,
    /// Only full chat bodies opt in; previews remain non-interactive labels.
    #[live] selectable: bool,
    #[rust] mouse_selection: Option<MessageSelection>,
    #[rust] scanned_doc: std::rc::Weak<makepad_html::HtmlDoc>,
    /// `chat_mermaid::raster_generation()` captured while this widget has an
    /// unpromoted Mermaid block rasterizing off-thread; triggers a redraw once
    /// `Event::Signal` arrives after the worker finishes.
    #[rust] pending_mermaid_gen: Option<u64>,
}

impl ScriptHook for HtmlOrPlaintext {
    fn on_after_reload(&mut self, vm: &mut ScriptVm) {
        vm.with_cx_mut(|cx| {
            self.reset_for_recycle(cx);
        });
    }
}

struct MessageSelection {
    origin: DVec2,
    anchor: usize,
    cursor: usize,
    dragging: bool,
    whole_message: bool,
}

impl Widget for HtmlOrPlaintext {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        if matches!(event, Event::Signal)
            && let Some(since_gen) = self.pending_mermaid_gen
            && super::chat_mermaid::raster_generation() != since_gen
        {
            self.pending_mermaid_gen = None;
            self.redraw(cx);
        }
        let claim_before = event.pointer_claimed_area();
        if let Event::MouseUp(e) = event {
            if e.button.is_primary() {
                self.update_mouse_selection(cx, e.abs);
            }
        }
        // One selection controller handles movement, including drags that began
        // over an inline link. Let children receive events, but don't also let
        // TextFlow move its cursor (or collapse a double-click selection).
        let selecting = self.selectable && self.mouse_selection.is_some()
            && matches!(event, Event::MouseMove(_));
        if selecting {
            self.with_flow(cx, |flow, _| flow.selectable = false);
        }
        if matches!(event, Event::MouseUp(_))
            && self.mouse_selection.as_ref().is_some_and(|s| s.dragging || s.whole_message)
        {
            let mut actions = cx.capture_actions(|cx| self.view.handle_event(cx, event, scope));
            // A short drag can still satisfy HtmlLink::was_tap(). Selection owns
            // this gesture even when it returns to its original position.
            actions.retain(|action| {
                !matches!(action.as_widget_action().cast::<HtmlLinkAction>(), HtmlLinkAction::Clicked { .. })
                    && !matches!(action.as_widget_action().cast::<RobrixHtmlLinkAction>(), RobrixHtmlLinkAction::ClickedMatrixLink { .. })
            });
            cx.extend_actions(actions);
        } else {
            self.view.handle_event(cx, event, scope);
        }
        if selecting {
            self.with_flow(cx, |flow, _| flow.selectable = true);
        }
        if !self.selectable { return; }

        // Html's inline links receive events before TextFlow. Remember the text
        // position even if a link captured the press, so dragging from that link
        // still selects text. A stationary click keeps the link's normal action.
        match event {
            Event::MouseDown(e) if e.button.is_primary() && claim_before.is_empty()
                && self.area().clipped_rect(cx).contains(e.abs) => {
                // Reuse the captured child's native tap count, including links.
                let whole_message = matches!(event.hits(cx, event.pointer_claimed_area()),
                    Hit::FingerDown(fe) if fe.tap_count >= 2);
                self.mouse_selection = self.with_flow(cx, |flow, cx| {
                    let index = flow.selection_point_to_char_index(cx, e.abs)?;
                    cx.set_key_focus(flow.area());
                    if whole_message {
                        flow.clear_selection();
                        flow.select_all();
                    } else {
                        flow.set_selection(index, index);
                    }
                    flow.redraw(cx);
                    Some(MessageSelection {
                        origin: e.abs, anchor: index, cursor: index,
                        dragging: false, whole_message,
                    })
                }).flatten();
            }
            Event::MouseMove(e) => {
                if self.mouse_selection.is_some() {
                    cx.set_cursor(MouseCursor::Text);
                    self.update_mouse_selection(cx, e.abs);
                }
            }
            Event::MouseUp(e) if e.button.is_primary() => {
                self.mouse_selection = None;
            }
            Event::KeyFocusLost(e) => {
                if self.with_flow(cx, |flow, _| flow.area() == e.prev).unwrap_or(false) {
                    self.mouse_selection = None;
                }
            }
            _ => {}
        }
    }

    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        if self.html_view_visible(cx) {
            if let Some(mut html) = self.html(cx, ids!(html_view.html)).borrow_mut() {
                let gen_before = super::chat_mermaid::raster_generation();
                if super::chat_mermaid::promote_once(&mut self.scanned_doc, &mut html.doc)
                    .is_some_and(|n| n > 0)
                {
                    html.text_flow.clear_items();
                }
                self.pending_mermaid_gen = (self.scanned_doc.as_ptr()
                    != std::rc::Rc::as_ptr(&html.doc))
                .then_some(gen_before);
            }
        } else {
            self.pending_mermaid_gen = None;
        }
        // Keep all existing per-message font overrides, including mobile bubble
        // size and notice italics, in sync with the selectable plain-text draw.
        if self.selectable && self.view(cx, ids!(plaintext_view)).visible() {
            let label = self.label(cx, ids!(plaintext_view.pt_label));
            let text = self.widget(cx, ids!(plaintext_view.selection_view.text));
            if let (Some(label), Some(mut text)) = (label.borrow(), text.borrow_mut::<MessagePlaintext>()) {
                text.flow.font_size = label.draw_text.text_style.font_size;
                text.flow.font_color = label.draw_text.color;
                text.flow.text_style_normal = label.draw_text.text_style.clone();
                text.flow.draw_text.font_scale = label.draw_text.font_scale;
            }
        }
        self.view.draw_walk(cx, scope, walk)
    }
}

impl HtmlOrPlaintext {
    #[inline]
    fn html_view_visible(&self, cx: &mut Cx) -> bool {
        let view = self.view(cx, ids!(html_view));
        !view.is_empty() && view.visible()
    }

    fn update_mouse_selection(&mut self, cx: &mut Cx, position: DVec2) {
        let Some(mut selection) = self.mouse_selection.take() else { return };
        let moved = (position - selection.origin).length() >= 4.0;
        // Preserve a whole-message selection through normal double-click jitter.
        // A deliberate drag starts a new range at the clicked character.
        if selection.dragging || moved || !selection.whole_message {
            self.with_flow(cx, |flow, cx| {
                if let Some(cursor) = flow.selection_point_to_char_index(cx, position) {
                    selection.dragging |= moved || cursor != selection.anchor;
                    if cursor != selection.cursor || (selection.whole_message && moved) {
                        flow.set_selection(selection.anchor, cursor);
                        selection.cursor = cursor;
                        selection.whole_message = false;
                        flow.redraw(cx);
                    }
                }
            });
        }
        self.mouse_selection = Some(selection);
    }

    /// Resets all transient text, HTML/TextFlow layout stacks, selection, and
    /// visibility flags so a recycled widget never leaks list indentation,
    /// cached areas, or stale content from a previous message.
    pub fn reset_for_recycle(&mut self, cx: &mut Cx) {
        self.mouse_selection = None;
        self.scanned_doc = std::rc::Weak::new();
        self.pending_mermaid_gen = None;

        let pt_label = self.label(cx, ids!(plaintext_view.pt_label));
        pt_label.set_text(cx, "");
        pt_label.set_visible(cx, !self.selectable);

        let selection_text = self.widget(cx, ids!(plaintext_view.selection_view.text));
        if let Some(mut pt) = selection_text.borrow_mut::<MessagePlaintext>() {
            pt.flow.clear_selection();
            pt.flow.clear_stacks();
            pt.flow.clear_items();
            pt.text.as_mut_empty();
        }

        let html_view = self.view(cx, ids!(html_view));
        if !html_view.is_empty() {
            let mut html_ref = self.html(cx, ids!(html_view.html));
            if let Some(mut html) = html_ref.borrow_mut() {
                html.text_flow.clear_selection();
                html.text_flow.clear_stacks();
                html.text_flow.clear_items();
            }
            html_ref.set_text(cx, "");
            html_view.set_visible(cx, false);
        }

        self.view(cx, ids!(plaintext_view)).set_visible(cx, true);
        self.view(cx, ids!(plaintext_view.selection_view)).set_visible(cx, self.selectable);
    }

    /// Sets the plaintext content and makes it visible, hiding the rich HTML content.
    pub fn show_plaintext<T: AsRef<str>>(&mut self, cx: &mut Cx, text: T) {
        let text_str = text.as_ref();
        let was_html = self.html_view_visible(cx);
        let pt_label = self.label(cx, ids!(plaintext_view.pt_label));
        if was_html || pt_label.text() != text_str {
            self.clear_selection(cx);
            if was_html {
                self.scanned_doc = std::rc::Weak::new();
                self.pending_mermaid_gen = None;
                let html = self.html(cx, ids!(html_view.html));
                if let Some(mut inner) = html.borrow_mut() {
                    inner.text_flow.clear_selection();
                    inner.text_flow.clear_stacks();
                }
            }
        }
        let html_view = self.view(cx, ids!(html_view));
        if !html_view.is_empty() {
            html_view.set_visible(cx, false);
        }
        self.view(cx, ids!(plaintext_view)).set_visible(cx, true);
        pt_label.set_text(cx, text_str);
        pt_label.set_visible(cx, !self.selectable);
        self.view(cx, ids!(plaintext_view.selection_view)).set_visible(cx, self.selectable);
        self.widget(cx, ids!(plaintext_view.selection_view.text)).set_text(cx, text_str);
    }

    /// Sets the HTML content, making the HTML visible and the plaintext invisible.
    pub fn show_html<T: AsRef<str>>(&mut self, cx: &mut Cx, html_body: T) {
        let html_str = html_body.as_ref();
        let html_view = self.view(cx, ids!(html_view));
        if html_view.is_empty() {
            self.show_plaintext(cx, html_str);
            return;
        }
        let was_plaintext = self.view(cx, ids!(plaintext_view)).visible();
        let mut html = self.html(cx, ids!(html_view.html));
        let body_changed = html
            .borrow()
            .is_none_or(|inner| inner.body.as_ref() != html_str);
        if was_plaintext || body_changed {
            self.clear_selection(cx);
            self.scanned_doc = std::rc::Weak::new();
            self.pending_mermaid_gen = None;
        }
        if let Some(mut inner) = html.borrow_mut() {
            inner.text_flow.selectable = self.selectable;
            if was_plaintext || body_changed {
                inner.text_flow.clear_selection();
                inner.text_flow.clear_stacks();
            }
        }
        html.set_text(cx, html_str);
        html_view.set_visible(cx, true);
        self.view(cx, ids!(plaintext_view)).set_visible(cx, false);
    }

    fn with_flow<R>(&self, cx: &mut Cx, f: impl FnOnce(&mut TextFlow, &mut Cx) -> R) -> Option<R> {
        if self.view(cx, ids!(plaintext_view)).visible() {
            self.widget(cx, ids!(plaintext_view.selection_view.text)).borrow_mut::<MessagePlaintext>()
                .map(|mut text| f(&mut text.flow, cx))
        } else {
            self.html(cx, ids!(html_view.html)).borrow_mut().map(|mut html| f(&mut html.text_flow, cx))
        }
    }

    pub fn selected_text(&self, cx: &mut Cx) -> String {
        if !self.selectable { return String::new(); }
        self.with_flow(cx, |flow, _| flow.selected_text()).unwrap_or_default()
    }

    /// Whether the reader is selecting text here now, or has text selected.
    pub fn selection_active(&self, cx: &mut Cx) -> bool {
        self.selectable && (self.mouse_selection.is_some() || !self.selected_text(cx).is_empty())
    }

    pub fn clear_selection(&mut self, cx: &mut Cx) {
        let had_mouse = self.mouse_selection.take().is_some();
        self.with_flow(cx, |flow, cx| {
            let had_selection = flow.has_selection();
            flow.clear_selection();
            // Avoid scheduling a follow-up frame when called on an already-unselected
            // widget during draw_walk (e.g. hiding/repopulating cached timeline rows).
            if had_mouse || had_selection {
                flow.redraw(cx);
            }
        });
    }
}

impl HtmlOrPlaintext {
    /// Sets the color of all links in the HTML content.
    ///
    /// This modifies the cached `HtmlLink` widget instances inside the inner
    /// `Html` widget's `TextFlow` items.
    /// This does nothing on the very first draw (before items are created),
    /// but future draws will have the given color.
    pub fn set_link_color(&mut self, cx: &mut Cx, color: Option<Vec4>) {
        let html_ref = self.html(cx, ids!(html_view.html));
        let Some(html) = html_ref.borrow() else { return };
        // Visit all of the TextFlow's cached items to see if any are RobrixHtmlLinks.
        html.text_flow.children(&mut |_id, item| {
            if let Some(link) = item.borrow_mut::<RobrixHtmlLink>() {
                link.html_link(cx, ids!(html_link)).set_color(cx, color);
            }
        });
    }

}

impl HtmlOrPlaintextRef {
    pub fn selected_text(&self, cx: &mut Cx) -> String {
        self.borrow().map(|inner| inner.selected_text(cx)).unwrap_or_default()
    }

    /// See [`HtmlOrPlaintext::selection_active()`].
    pub fn selection_active(&self, cx: &mut Cx) -> bool {
        self.borrow().is_some_and(|inner| inner.selection_active(cx))
    }

    pub fn clear_selection(&self, cx: &mut Cx) {
        if let Some(mut inner) = self.borrow_mut() { inner.clear_selection(cx); }
    }

    /// See [`HtmlOrPlaintext::reset_for_recycle()`].
    pub fn reset_for_recycle(&self, cx: &mut Cx) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.reset_for_recycle(cx);
        }
    }
    /// See [`HtmlOrPlaintext::show_plaintext()`].
    pub fn show_plaintext<T: AsRef<str>>(&self, cx: &mut Cx, text: T) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.show_plaintext(cx, text);
        }
    }

    /// See [`HtmlOrPlaintext::show_html()`].
    pub fn show_html<T: AsRef<str>>(&self, cx: &mut Cx, html_body: T) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.show_html(cx, html_body);
        }
    }

    /// See [`HtmlOrPlaintext::set_link_color()`].
    pub fn set_link_color(&self, cx: &mut Cx, color: Option<Vec4>) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.set_link_color(cx, color);
        }
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matrix_link_pill_refreshes_only_after_input_cache_or_style_changes() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut pill = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            let value = script_eval!(vm, { mod.widgets.MatrixLinkPill {} });
            MatrixLinkPill::script_from_value(vm, value)
        });
        let uid = ruma::user_id!("@pill:example.org").to_owned();
        let id = MatrixId::User(uid.clone());
        let url = "https://matrix.to/#/@pill:example.org";
        let deliver = |cx: &mut Cx, name: &str| {
            user_profile_cache::enqueue_user_profile_update(user_profile_cache::UserProfileUpdate::UserProfileOnly(
                crate::profile::user_profile::UserProfile {
                    user_id: uid.clone(), username: Some(name.into()), avatar_state: AvatarState::Known(None),
                }
            ));
            user_profile_cache::process_user_profile_updates(cx);
        };
        deliver(&mut cx, "Alice");
        pill.populate_pill(&mut cx, url, &id, &[], "");
        let title = pill.label(&mut cx, ids!(title));
        assert_eq!(title.text(), "Alice");

        // A sentinel detects a redundant label write even when set_text would
        // otherwise get the same string as the previous draw.
        title.set_text(&mut cx, "sentinel");
        pill.handle_event(&mut cx, &Event::Signal, &mut Scope::empty());
        pill.populate_pill(&mut cx, url, &id, &[], "");
        assert_eq!(title.text(), "sentinel");
        deliver(&mut cx, "Alicia");
        pill.populate_pill(&mut cx, url, &id, &[], "");
        assert_eq!(title.text(), "Alicia");
        pill.populate_pill(&mut cx, url, &id, &[], "Room nickname");
        assert_eq!(title.text(), "Room nickname");

        cx.with_vm(|vm| vm.bx.captured_errors = Some(Vec::new()));
        script_apply_eval!(cx, pill, { width: 64.0 });
        assert!(cx.with_vm(|vm| vm.take_errors()).is_empty());
        assert_eq!(pill.filled_style, None);
        pill.populate_pill(&mut cx, url, &id, &[], "Room nickname");
        assert_eq!(pill.filled_style, Some(false));
    }

    #[test]
    fn chat_diagram_template_loads_the_promoted_image_and_keeps_selectable_source() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut html = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            vm.bx.captured_errors = Some(Vec::new());
            let value = script_eval!(vm, { mod.widgets.MessageHtml {} });
            let html = Html::script_from_value(vm, value);
            assert!(vm.take_errors().is_empty());
            html
        });
        let item = html.text_flow.item(&mut cx, id!(graph), id!(chatdiagram));
        let source = "graph TD; A-->B; B-->C;";
        let text = format!("{}:{}", article_makepad::content::hex("mermaid"), article_makepad::content::hex(source));
        item.set_text(&mut cx, &text);
        let diagram = item.borrow::<ChatDiagram>().expect("chat diagram template");
        assert_eq!(diagram.plain, source);
        assert!(diagram.dimensions.is_some());
    }

    #[test]
    fn plaintext_widget_exposes_document_semantics() {
        makepad_widgets::test_cx::on_test_cx(|| {
            let mut cx = makepad_widgets::test_cx::checkout_test_cx(|vm| {
                makepad_widgets::script_mod(vm);
                crate::app::register_widgets(vm);
            });
            let widget = cx.with_vm(|vm| {
                let value = makepad_widgets::script_eval!(vm, {
                    use mod.widgets.*
                    mod.widgets.MessagePlaintext {}
                });
                WidgetRef::script_from_value(vm, value)
            });
            widget.set_text(&mut cx, "verify-plaintext-a11y-12345");
            let inner = widget
                .borrow::<MessagePlaintext>()
                .expect("MessagePlaintext widget");
            let mut node = a11y_tree::Node::default();
            inner.semantics(&cx, &mut node);
            assert_eq!(node.role, a11y_tree::Role::Document);
            assert_eq!(node.name, "verify-plaintext-a11y-12345");
            assert!(!inner.is_interactive());
        });
    }

    #[test]
    fn html_list_to_plaintext_to_html_list_recycling_resets_state_without_whitespace_leak() {
        use makepad_widgets::makepad_draw::cx_draw::CxDraw;

        let mut cx = Cx::new(Box::new(|_, _| {}));
        let (template_value, baseline, mut recycled) = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            vm.bx.captured_errors = Some(Vec::new());
            let value = script_eval!(vm, {
                mod.widgets.HtmlOrPlaintext { selectable: true }
            });
            let template_obj = value.as_object().expect("HtmlOrPlaintext template object");
            let template_ref = vm.new_object_ref(template_obj);
            let baseline = WidgetRef::script_from_value(vm, value);
            let recycled = WidgetRef::script_from_value(vm, value);
            let errors = vm.take_errors();
            assert!(errors.is_empty(), "script errors: {errors:?}");
            (template_ref, baseline, recycled)
        });

        let draw_widget = |cx: &mut Cx, widget: &WidgetRef, width: f64| -> Rect {
            let size = dvec2(width, 800.0);
            cx.redraw_all();
            let pass = DrawPass::new(cx);
            pass.set_size(cx, size);
            let mut list = DrawList2d::new(cx);
            let event = std::mem::take(&mut cx.new_draw_event);
            {
                let mut draw = CxDraw::new(cx, &event);
                let mut cx2d = Cx2d::new(&mut draw);
                cx2d.begin_pass(&pass, None);
                list.begin_always(&mut cx2d);
                cx2d.begin_root_turtle(size, Layout::flow_down());
                widget.draw_walk_all(
                    &mut cx2d,
                    &mut Scope::empty(),
                    Walk::new(Size::Fixed(width), Size::fit()),
                );
                cx2d.end_pass_sized_turtle();
                list.end(&mut cx2d);
                cx2d.end_pass(&pass);
            }
            widget.area().rect(cx)
        };

        let list_html = "<ul><li>First bullet item</li><li>Second bullet item</li><li>Third bullet item</li></ul>";

        // Measure fresh baseline height for the HTML <ul><li> list.
        baseline.as_html_or_plaintext().show_html(&mut cx, list_html);
        let baseline_rect = draw_widget(&mut cx, &baseline, 420.0);
        assert!(
            baseline_rect.size.y > 20.0 && baseline_rect.size.y < 200.0,
            "baseline list height should be compact, got {:?}",
            baseline_rect
        );

        // Cycle 1: render HTML <ul><li> on the recycled widget and seed selection state.
        recycled.as_html_or_plaintext().show_html(&mut cx, list_html);
        let first_rect = draw_widget(&mut cx, &recycled, 420.0);
        assert!((first_rect.size.y - baseline_rect.size.y).abs() <= 1.0);
        if let Some(mut html) = recycled.html(&cx, ids!(html_view.html)).borrow_mut() {
            html.text_flow.set_selection(0, 5);
            assert!(html.text_flow.has_selection());
        }

        // Simulate PortalList reuse_items=true reload cycle -> plaintext message.
        cx.with_vm(|vm| {
            let template_val: ScriptValue = template_value.as_object().into();
            recycled.script_apply(vm, &Apply::Reload, &mut Scope::empty(), template_val);
        });
        assert!(!recycled.view(&cx, ids!(html_view)).visible());
        assert!(recycled.view(&cx, ids!(plaintext_view)).visible());
        assert!(recycled.view(&cx, ids!(plaintext_view.selection_view)).visible());
        assert!(recycled.as_html_or_plaintext().selected_text(&mut cx).is_empty());

        recycled
            .as_html_or_plaintext()
            .show_plaintext(&mut cx, "Plain text message between HTML lists");
        let plain_rect = draw_widget(&mut cx, &recycled, 420.0);
        assert!(
            plain_rect.size.y > 10.0 && plain_rect.size.y < baseline_rect.size.y,
            "plain text height should be single-line compact, got {:?}",
            plain_rect
        );

        // Simulate another PortalList reload cycle -> back to HTML <ul><li> list.
        cx.with_vm(|vm| {
            let template_val: ScriptValue = template_value.as_object().into();
            recycled.script_apply(vm, &Apply::Reload, &mut Scope::empty(), template_val);
        });
        recycled.as_html_or_plaintext().show_html(&mut cx, list_html);
        let after_reload_rect = draw_widget(&mut cx, &recycled, 420.0);
        assert!(
            (after_reload_rect.size.y - baseline_rect.size.y).abs() <= 1.0,
            "HTML <ul><li> height leaked whitespace after Reload recycling: baseline={:?}, after_reload={:?}",
            baseline_rect,
            after_reload_rect
        );

        // Also test direct in-place transition (HTML -> plaintext -> HTML) without Reload.
        recycled
            .as_html_or_plaintext()
            .show_plaintext(&mut cx, "In-place plain text");
        let _ = draw_widget(&mut cx, &recycled, 420.0);
        recycled.as_html_or_plaintext().show_html(&mut cx, list_html);
        let after_inplace_rect = draw_widget(&mut cx, &recycled, 420.0);
        assert!(
            (after_inplace_rect.size.y - baseline_rect.size.y).abs() <= 1.0,
            "HTML <ul><li> height leaked whitespace after in-place reuse: baseline={:?}, after_inplace={:?}",
            baseline_rect,
            after_inplace_rect
        );
    }

    #[test]
    fn mermaid_async_completion_signal_triggers_redraw_and_promotion() {
        use makepad_widgets::makepad_draw::cx_draw::CxDraw;

        let mut cx = Cx::new(Box::new(|_, _| {}));
        let widget = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            let value = script_eval!(vm, {
                mod.widgets.HtmlOrPlaintext { selectable: true }
            });
            WidgetRef::script_from_value(vm, value)
        });
        let draw_widget = |cx: &mut Cx, widget: &WidgetRef| {
            let size = dvec2(420.0, 800.0);
            cx.redraw_all();
            let pass = DrawPass::new(cx);
            pass.set_size(cx, size);
            let mut list = DrawList2d::new(cx);
            let event = std::mem::take(&mut cx.new_draw_event);
            let mut draw = CxDraw::new(cx, &event);
            let mut cx2d = Cx2d::new(&mut draw);
            cx2d.begin_pass(&pass, None);
            list.begin_always(&mut cx2d);
            cx2d.begin_root_turtle(size, Layout::flow_down());
            widget.draw_walk_all(
                &mut cx2d,
                &mut Scope::empty(),
                Walk::new(Size::Fixed(420.0), Size::fit()),
            );
            cx2d.end_pass_sized_turtle();
            list.end(&mut cx2d);
            cx2d.end_pass(&pass);
        };

        let html_body = "<pre><code class=\"language-mermaid\">flowchart LR\n  SignalStart[Pending] --&gt; SignalDone[Promoted]\n</code></pre>";
        widget.as_html_or_plaintext().show_html(&mut cx, html_body);
        draw_widget(&mut cx, &widget);

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut signal_triggered_redraw = false;
        loop {
            let Some(since_gen) = widget
                .borrow::<HtmlOrPlaintext>()
                .unwrap()
                .pending_mermaid_gen
            else {
                break;
            };
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for async Mermaid raster worker"
            );
            if super::super::chat_mermaid::raster_generation() == since_gen {
                std::thread::sleep(std::time::Duration::from_millis(5));
                continue;
            }
            cx.new_draw_event = DrawEvent::default();
            widget.handle_event(&mut cx, &Event::Signal, &mut Scope::empty());
            assert!(
                cx.new_draw_event.will_redraw(),
                "Event::Signal after async Mermaid raster must schedule redraw"
            );
            assert!(
                widget
                    .borrow::<HtmlOrPlaintext>()
                    .unwrap()
                    .pending_mermaid_gen
                    .is_none()
            );
            signal_triggered_redraw = true;
            draw_widget(&mut cx, &widget);
        }
        assert!(
            signal_triggered_redraw,
            "cold Mermaid diagram must trigger redraw via Event::Signal"
        );

        let html = widget.html(&cx, ids!(html_view.html));
        assert!(
            !super::super::chat_mermaid::has_mermaid_block(&html.borrow().unwrap().doc),
            "Mermaid block must be promoted after Signal-driven redraw"
        );
        assert!(
            widget
                .borrow::<HtmlOrPlaintext>()
                .unwrap()
                .pending_mermaid_gen
                .is_none()
        );
    }
}
