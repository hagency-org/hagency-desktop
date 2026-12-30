//! Discord-style room tabs in the standalone desktop window caption bar,
//! paired with the trailing `+` button that opens the `"Open in a new tab..."`
//! quick-open popover.
//!
//! ## Window Drag Safety
//! Makepad's `Window::caption_app_rects()` treats every non-`View` widget in
//! `caption_bar` / `caption_label` as a client control (`WindowDragQueryResponse::Client`)
//! covering its entire `area().rect(cx)`. Therefore both `CaptionTabBar` and
//! `CaptionTabStrip` are strictly `width: Fit` (capped to leave right-hand drag
//! and window-chrome room when many tabs are open), keeping all empty caption
//! space to the right of `+` draggable (`WindowDragQueryResponse::Caption`).

use std::collections::HashMap;

use makepad_widgets::*;

use crate::{
    app::SelectedRoom,
    home::rooms_list::RoomsListRef,
    room::FetchedRoomAvatar,
    shared::{
        avatar::AvatarWidgetExt,
        navigation_bar_button::NavigationBarButtonWidgetExt,
    },
    widget_ref_from_live_ptr, LivePtr,
};

const TAB_HEIGHT: f64 = 28.0;
const TAB_IDEAL_WIDTH: f64 = 172.0;
const TAB_MIN_WIDTH: f64 = 96.0;
const TAB_SPACING: f64 = 4.0;
const NEW_TAB_BUTTON_SLOT: f64 = 32.0;
const RIGHT_DRAG_RESERVE: f64 = if cfg!(target_os = "windows") { 188.0 } else { 108.0 };

/// A single room tab entry synchronized from `MainDesktopUI` to the caption bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaptionTabEntry {
    pub tab_id: LiveId,
    pub room: SelectedRoom,
    pub display_name: String,
}

impl CaptionTabEntry {
    pub fn from_room(room: SelectedRoom) -> Self {
        let tab_id = room.tab_id();
        let display_name = room.display_name();
        Self { tab_id, room, display_name }
    }
}

/// Snapshot of open room tabs and recently closed rooms published by `MainDesktopUI`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CaptionTabsSnapshot {
    pub tabs: Vec<CaptionTabEntry>,
    pub active_tab: Option<LiveId>,
    pub recently_closed: Vec<SelectedRoom>,
}

/// Actions emitted by `CaptionTabBar` / `CaptionTabStrip` / `CaptionTabPill`.
#[derive(Clone, Debug)]
pub enum CaptionTabBarAction {
    SelectTab(LiveId),
    CloseTab(LiveId),
    ToggleNewTabPopover { anchor_rect: Rect },
}

/// Formats a room tab title for the caption bar or quick-open list:
/// - Direct messages show the peer/room name directly.
/// - Regular channels prefix `# ` unless the room name already starts with `#`.
/// - Spaces and threads show clear, concise names.
pub fn format_room_tab_title(room: &SelectedRoom, is_direct: bool) -> String {
    match room {
        SelectedRoom::JoinedRoom { room_name_id } | SelectedRoom::InvitedRoom { room_name_id } => {
            format_channel_or_dm_name(&room_name_id.to_string(), is_direct)
        }
        SelectedRoom::Space { space_name_id } => space_name_id.to_string(),
        SelectedRoom::Thread { room_name_id, .. } => format!("↳ {}", room_name_id),
    }
}

/// Formats a room display name as `# name` for regular channels (without
/// duplicating a leading `#`) or plain `name` for direct messages.
pub fn format_channel_or_dm_name(raw_name: &str, is_direct: bool) -> String {
    let trimmed = raw_name.trim();
    if trimmed.is_empty() {
        return raw_name.to_string();
    }
    if is_direct {
        trimmed.to_string()
    } else if let Some(rest) = trimmed.strip_prefix('#') {
        let rest = rest.trim_start();
        if rest.is_empty() {
            "#".to_string()
        } else {
            format!("# {rest}")
        }
    } else {
        format!("# {trimmed}")
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct TabStripLayout {
    tab_width: f64,
    content_width: f64,
    viewport_width: f64,
    overflows: bool,
}

fn compute_tab_strip_layout(
    tab_count: usize,
    pass_width: f64,
    start_x: f64,
    right_reserve: f64,
) -> TabStripLayout {
    if tab_count == 0 {
        return TabStripLayout {
            tab_width: 0.0,
            content_width: 0.0,
            viewport_width: 0.0,
            overflows: false,
        };
    }
    let total_spacing = (tab_count.saturating_sub(1) as f64) * TAB_SPACING;
    let ideal_total = tab_count as f64 * TAB_IDEAL_WIDTH + total_spacing;
    if !pass_width.is_finite() || pass_width <= 0.0 {
        return TabStripLayout {
            tab_width: TAB_IDEAL_WIDTH,
            content_width: ideal_total,
            viewport_width: ideal_total,
            overflows: false,
        };
    }
    let max_tabs_width = (pass_width - start_x - right_reserve - NEW_TAB_BUTTON_SLOT).max(TAB_MIN_WIDTH);
    let available_per_tab = (max_tabs_width - total_spacing) / tab_count as f64;
    let tab_width = available_per_tab.clamp(TAB_MIN_WIDTH, TAB_IDEAL_WIDTH);
    let content_width = tab_count as f64 * tab_width + total_spacing;
    let overflows = content_width > max_tabs_width + 0.5;
    let viewport_width = if overflows { max_tabs_width } else { content_width };
    TabStripLayout {
        tab_width,
        content_width,
        viewport_width,
        overflows,
    }
}

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*

    mod.widgets.CaptionTabPill = set_type_default() do #(CaptionTabPill::register_widget(vm)) {
        ..mod.widgets.View

        width: #(TAB_IDEAL_WIDTH)
        height: #(TAB_HEIGHT)
        flow: Right
        align: Align{x: 0.0, y: 0.5}
        padding: Inset{left: 7, right: 4, top: 0, bottom: 0}
        spacing: 6
        cursor: MouseCursor.Hand
        show_bg: true

        draw_bg +: {
            active: instance(0.0)
            hover: instance(0.0)
            color_active: uniform(mod.widgets.RINX_SURFACE)
            color_hover: uniform(mod.widgets.RINX_HOVER)
            border_color_active: uniform(mod.widgets.RINX_BORDER)
            border_radius: uniform(3.2)

            pixel: fn() {
                let sdf = Sdf2d.viewport(self.pos * self.rect_size)
                let border = self.active
                sdf.box(
                    border * 0.5,
                    border * 0.5,
                    self.rect_size.x - border,
                    self.rect_size.y - border,
                    max(1.0, self.border_radius)
                )
                let inactive_bg = vec4(self.color_hover.xyz, self.color_hover.w * self.hover)
                let bg = mix(inactive_bg, self.color_active, self.active)
                sdf.fill_keep(bg)
                if self.active > 0.5 {
                    sdf.stroke(self.border_color_active, 1.0)
                }
                return sdf.result
            }
        }

        avatar := Avatar {
            width: 18
            height: 18
            text_view +: {
                draw_bg +: {
                    pixel: fn() {
                        let sdf = Sdf2d.viewport(self.pos * self.rect_size)
                        sdf.box(0.0, 0.0, self.rect_size.x, self.rect_size.y, 2.5)
                        sdf.fill(self.color)
                        return sdf.result
                    }
                }
                text +: {
                    draw_text +: {
                        text_style: theme.font_bold { font_size: 8.5 }
                    }
                }
            }
            img_view +: {
                img +: {
                    draw_bg +: {
                        pixel: fn() {
                            let sdf = Sdf2d.viewport(self.pos * self.rect_size)
                            sdf.box(0.0, 0.0, self.rect_size.x, self.rect_size.y, 2.5)
                            sdf.fill(self.get_color())
                            return sdf.result
                        }
                    }
                }
            }
            members_view +: {
                draw_bg +: { border_radius: 2.5 }
            }
        }

        title := Label {
            width: Fill
            height: Fit
            padding: 0
            margin: 0
            max_lines: 1
            text_overflow: Ellipsis
            draw_text +: {
                active: instance(0.0)
                hover: instance(0.0)
                color: mod.widgets.RINX_MUTED
                color_active: uniform(mod.widgets.RINX_INK)
                text_style: theme.font_regular { font_size: (10.5 * mod.widgets.RINX_TEXT_SCALE) }
                get_color: fn() -> vec4 {
                    return mix(self.color, self.color_active, max(self.active, self.hover))
                }
            }
            text: ""
        }

        close_button := View {
            visible: false
            width: 18
            height: 18
            align: Align{x: 0.5, y: 0.5}
            padding: 0
            margin: 0
            show_bg: true
            draw_bg +: {
                hover: instance(0.0)
                color_hover: uniform(mod.widgets.RINX_PRESSED)
                border_radius: uniform(3.0)
                pixel: fn() {
                    let sdf = Sdf2d.viewport(self.pos * self.rect_size)
                    sdf.box(0.0, 0.0, self.rect_size.x, self.rect_size.y, max(1.0, self.border_radius))
                    sdf.fill(vec4(self.color_hover.xyz, self.color_hover.w * self.hover))
                    return sdf.result
                }
            }

            close_icon := Icon {
                icon_walk: Walk{width: 9, height: 9}
                draw_icon +: {
                    svg: mod.widgets.ICON_CLOSE
                    hover: instance(0.0)
                    color: mod.widgets.RINX_MUTED
                    color_hover: uniform(mod.widgets.RINX_INK)
                    get_color: fn() -> vec4 {
                        return mix(self.color, self.color_hover, self.hover)
                    }
                }
            }
        }
    }

    mod.widgets.CaptionTabStrip = set_type_default() do #(CaptionTabStrip::register_widget(vm)) {
        width: Fit
        height: #(TAB_HEIGHT)
        tab_template: mod.widgets.CaptionTabPill {}
    }

    mod.widgets.CaptionTabBar = set_type_default() do #(CaptionTabBar::register_widget(vm)) {
        ..mod.widgets.View

        width: Fit
        height: Fill
        flow: Right
        align: Align{x: 0.0, y: 0.5}
        spacing: #(TAB_SPACING)
        padding: 0
        margin: 0

        tabs_strip_wrap := View {
            visible: false
            width: Fit
            height: Fit
            tabs_strip := mod.widgets.CaptionTabStrip {}
        }

        new_tab_button := mod.widgets.RinxCaptionIconButton {
            tooltip_text: #(crate::i18n::tr("Open in a new tab"))
            icon +: {
                icon_walk: Walk{width: 15, height: 15}
                draw_icon +: { svg: mod.widgets.ICON_ADD color: mod.widgets.RINX_INK }
            }
        }
    }
}

#[derive(Script, ScriptHook, Widget)]
pub struct CaptionTabPill {
    #[deref]
    view: View,
    #[source]
    source: ScriptObjectRef,
    #[rust]
    tab_id: LiveId,
    #[rust]
    is_active: bool,
    #[rust]
    is_hovered: bool,
    #[rust]
    close_hovered: bool,
    #[rust]
    down_on_close: bool,
    #[rust]
    last_visual_state: Option<(bool, bool, bool)>,
    #[rust]
    last_title: String,
    #[rust]
    last_avatar: Option<FetchedRoomAvatar>,
    #[rust]
    last_avatar_key: Option<(ruma::OwnedRoomId, String)>,
}

impl CaptionTabPill {
    fn sync_entry(
        &mut self,
        cx: &mut Cx,
        entry: &CaptionTabEntry,
        is_active: bool,
    ) {
        self.tab_id = entry.tab_id;
        let is_direct = cx
            .get_global_ref::<RoomsListRef>()
            .and_then(|rooms| rooms.is_direct_room(entry.room.room_id()))
            .unwrap_or(false);
        let title_text = format_room_tab_title(&entry.room, is_direct);
        if self.last_title != title_text {
            self.last_title = title_text.clone();
            self.view.label(cx, ids!(title)).set_text(cx, &title_text);
        }

        let fetched_avatar = cx
            .get_global_ref::<RoomsListRef>()
            .and_then(|rooms| rooms.get_room_avatar(entry.room.room_id()));
        let room_id = entry.room.room_id().clone();
        let fallback_name = entry.room.room_name().to_string();
        let avatar_changed = self.last_avatar != fetched_avatar
            || self
                .last_avatar_key
                .as_ref()
                .is_none_or(|(id, name)| id != &room_id || name != &fallback_name);
        if avatar_changed {
            let avatar = self.view.avatar(cx, ids!(avatar));
            avatar.show_text(cx, None, None, &fallback_name);
            if let Some(room_avatar) = fetched_avatar.as_ref() {
                avatar.show_room_avatar(cx, room_avatar);
            }
            self.last_avatar = match fetched_avatar {
                Some(FetchedRoomAvatar::Image(image))
                    if image.data.strong_count() == 0
                        && !matches!(
                            crate::avatar_cache::get_or_fetch_avatar(cx, &image.uri),
                            crate::avatar_cache::AvatarCacheEntry::Loaded(_)
                        ) =>
                {
                    None
                }
                other => other,
            };
            self.last_avatar_key = Some((room_id, fallback_name));
        }

        self.is_active = is_active;
        self.sync_visual_state(cx);
    }

    fn sync_visual_state(&mut self, cx: &mut Cx) {
        let state = (self.is_active, self.is_hovered, self.close_hovered);
        if self.last_visual_state == Some(state) {
            return;
        }
        self.last_visual_state = Some(state);

        let active_val = if self.is_active { 1.0 } else { 0.0 };
        let hover_val = if self.is_hovered { 1.0 } else { 0.0 };
        let close_hover_val = if self.close_hovered { 1.0 } else { 0.0 };
        let show_close = self.is_active || self.is_hovered;

        script_apply_eval!(cx, self.view, {
            draw_bg +: {
                active: #(active_val)
                hover: #(hover_val)
            }
        });
        let mut title = self.view.label(cx, ids!(title));
        script_apply_eval!(cx, title, {
            draw_text +: {
                active: #(active_val)
                hover: #(hover_val)
            }
        });
        let mut close_btn = self.view.view(cx, ids!(close_button));
        close_btn.set_visible(cx, show_close);
        script_apply_eval!(cx, close_btn, {
            draw_bg +: {
                hover: #(close_hover_val)
            }
        });
        let mut close_icon = self.view.icon(cx, ids!(close_button.close_icon));
        script_apply_eval!(cx, close_icon, {
            draw_icon +: {
                hover: #(close_hover_val)
            }
        });
    }

    fn close_button_rect(&self, cx: &Cx) -> Option<Rect> {
        if !(self.is_active || self.is_hovered) {
            return None;
        }
        let rect = self.view.view(cx, ids!(close_button)).area().rect(cx);
        (rect.size.x > 0.0 && rect.size.y > 0.0).then_some(rect)
    }
}

impl Widget for CaptionTabPill {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        // Run hit testing on the pill area BEFORE forwarding to children so
        // hovering over the avatar/label/close_button never triggers FingerHoverOut.
        let area = self.view.area();
        match event.hits(cx, area) {
            Hit::FingerHoverIn(fhe) => {
                cx.set_cursor(MouseCursor::Hand);
                self.is_hovered = true;
                self.close_hovered = self
                    .close_button_rect(cx)
                    .is_some_and(|r| r.contains(fhe.abs));
                self.sync_visual_state(cx);
            }
            Hit::FingerHoverOver(fhe) => {
                cx.set_cursor(MouseCursor::Hand);
                let over_close = self
                    .close_button_rect(cx)
                    .is_some_and(|r| r.contains(fhe.abs));
                if !self.is_hovered || self.close_hovered != over_close {
                    self.is_hovered = true;
                    self.close_hovered = over_close;
                    self.sync_visual_state(cx);
                }
            }
            Hit::FingerHoverOut(_) => {
                self.is_hovered = false;
                self.close_hovered = false;
                self.down_on_close = false;
                self.sync_visual_state(cx);
            }
            Hit::FingerDown(fde) => {
                if fde.is_primary_hit() {
                    self.down_on_close = self
                        .close_button_rect(cx)
                        .is_some_and(|r| r.contains(fde.abs));
                }
            }
            Hit::FingerUp(fue) => {
                let was_down_on_close = std::mem::take(&mut self.down_on_close);
                if fue.is_over {
                    let is_middle = matches!(
                        fue.device,
                        DigitDevice::Mouse { button } if button == MouseButton::MIDDLE
                    );
                    if is_middle {
                        cx.action(CaptionTabBarAction::CloseTab(self.tab_id));
                    } else if fue.is_primary_hit() {
                        let over_close = self
                            .close_button_rect(cx)
                            .is_some_and(|r| r.contains(fue.abs));
                        if was_down_on_close && over_close {
                            cx.action(CaptionTabBarAction::CloseTab(self.tab_id));
                        } else if !was_down_on_close {
                            cx.action(CaptionTabBarAction::SelectTab(self.tab_id));
                        }
                    }
                }
            }
            _ => {}
        }

        // Forward non-pointer events (e.g. AsyncImageLoad for avatar decodes) to children.
        if !matches!(
            event,
            Event::MouseDown(_) | Event::MouseMove(_) | Event::MouseUp(_)
        ) {
            self.view.handle_event(cx, event, scope);
        }
    }

    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        self.view.draw_walk(cx, scope, walk)
    }
}

#[derive(Script, ScriptHook, Widget)]
pub struct CaptionTabStrip {
    #[uid]
    uid: WidgetUid,
    #[source]
    source: ScriptObjectRef,
    #[walk]
    walk: Walk,
    #[layout]
    layout: Layout,
    #[redraw]
    #[area]
    #[rust]
    area: Area,
    #[live]
    tab_template: Option<LivePtr>,
    #[rust]
    tabs: Vec<CaptionTabEntry>,
    #[rust]
    active_tab: Option<LiveId>,
    #[rust]
    tab_widgets: HashMap<LiveId, WidgetRef>,
    #[rust]
    scroll_x: f64,
    #[rust]
    last_layout: Option<TabStripLayout>,
    #[rust]
    pending_scroll_active_into_view: bool,
}

impl CaptionTabStrip {
    fn set_tabs(&mut self, cx: &mut Cx, snapshot: &CaptionTabsSnapshot) {
        let active_changed = self.active_tab != snapshot.active_tab;
        let tabs_changed = self.tabs != snapshot.tabs;
        if !tabs_changed && !active_changed {
            return;
        }
        self.tabs = snapshot.tabs.clone();
        self.active_tab = snapshot.active_tab;
        if active_changed || tabs_changed {
            self.pending_scroll_active_into_view = true;
        }
        let open_ids: std::collections::HashSet<LiveId> =
            self.tabs.iter().map(|t| t.tab_id).collect();
        self.tab_widgets.retain(|id, _| open_ids.contains(id));
        cx.redraw_area(self.area);
    }

    fn ensure_active_tab_visible(&mut self, layout: TabStripLayout) {
        if !layout.overflows {
            self.scroll_x = 0.0;
            return;
        }
        let max_scroll = (layout.content_width - layout.viewport_width).max(0.0);
        self.scroll_x = self.scroll_x.clamp(0.0, max_scroll);
        if !self.pending_scroll_active_into_view {
            return;
        }
        self.pending_scroll_active_into_view = false;
        let Some(active_id) = self.active_tab else {
            return;
        };
        let Some(idx) = self.tabs.iter().position(|t| t.tab_id == active_id) else {
            return;
        };
        let tab_left = idx as f64 * (layout.tab_width + TAB_SPACING);
        let tab_right = tab_left + layout.tab_width;
        if tab_left < self.scroll_x {
            self.scroll_x = tab_left;
        } else if tab_right > self.scroll_x + layout.viewport_width {
            self.scroll_x = (tab_right - layout.viewport_width).clamp(0.0, max_scroll);
        }
    }
}

impl Widget for CaptionTabStrip {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        if self.tabs.is_empty() {
            return;
        }
        if let Event::Scroll(se) = event
            && let Some(layout) = self.last_layout
            && layout.overflows
            && self.area.rect(cx).contains(se.abs)
        {
            let delta = if se.scroll.x.abs() > 0.01 {
                se.scroll.x
            } else {
                se.scroll.y
            };
            let max_scroll = (layout.content_width - layout.viewport_width).max(0.0);
            let next = (self.scroll_x - delta).clamp(0.0, max_scroll);
            if (next - self.scroll_x).abs() > 0.1 {
                self.scroll_x = next;
                se.handled_x.set(true);
                cx.redraw_area(self.area);
            }
        }
        for entry in &self.tabs {
            if let Some(widget) = self.tab_widgets.get(&entry.tab_id) {
                widget.handle_event(cx, event, scope);
            }
        }
    }

    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, _walk: Walk) -> DrawStep {
        if self.tabs.is_empty() {
            self.last_layout = None;
            return DrawStep::done();
        }
        let start_x = cx.turtle().pos().x;
        let pass_width = cx.current_pass_size().x;
        let layout = compute_tab_strip_layout(
            self.tabs.len(),
            pass_width,
            start_x,
            RIGHT_DRAG_RESERVE,
        );
        self.ensure_active_tab_visible(layout);
        self.last_layout = Some(layout);

        let strip_walk = Walk::fixed(layout.viewport_width, TAB_HEIGHT);
        let strip_layout = Layout {
            flow: Flow::right(),
            spacing: TAB_SPACING,
            align: Align { x: 0.0, y: 0.5 },
            clip_x: layout.overflows,
            clip_y: false,
            scroll: dvec2(self.scroll_x, 0.0),
            ..Layout::default()
        };
        cx.begin_turtle(strip_walk, strip_layout);
        for entry in &self.tabs {
            let widget = self
                .tab_widgets
                .entry(entry.tab_id)
                .or_insert_with(|| widget_ref_from_live_ptr(cx, self.tab_template))
                .clone();
            let is_active = self.active_tab == Some(entry.tab_id);
            if let Some(mut pill) = widget.borrow_mut::<CaptionTabPill>() {
                pill.sync_entry(cx, entry, is_active);
            }
            let _ = widget.draw_walk(cx, scope, Walk::fixed(layout.tab_width, TAB_HEIGHT));
        }
        cx.end_turtle_with_area(&mut self.area);
        DrawStep::done()
    }
}

#[derive(Script, ScriptHook, Widget)]
pub struct CaptionTabBar {
    #[deref]
    view: View,
    #[source]
    source: ScriptObjectRef,
}

impl Widget for CaptionTabBar {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        self.view.handle_event(cx, event, scope);
        self.widget_match_event(cx, event, scope);
    }

    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        self.view.draw_walk(cx, scope, walk)
    }
}

impl WidgetMatchEvent for CaptionTabBar {
    fn handle_actions(&mut self, cx: &mut Cx, actions: &Actions, _scope: &mut Scope) {
        let new_tab_btn = self.view.navigation_bar_button(cx, ids!(new_tab_button));
        if new_tab_btn.clicked(actions) {
            let anchor_rect = new_tab_btn.area().rect(cx);
            cx.action(CaptionTabBarAction::ToggleNewTabPopover { anchor_rect });
        }
    }
}

impl CaptionTabBarRef {
    pub fn set_tabs(&self, cx: &mut Cx, snapshot: &CaptionTabsSnapshot) {
        let Some(mut inner) = self.borrow_mut() else { return };
        inner
            .view
            .view(cx, ids!(tabs_strip_wrap))
            .set_visible(cx, !snapshot.tabs.is_empty());
        let strip_widget = inner.view.widget(cx, ids!(tabs_strip_wrap.tabs_strip));
        if let Some(mut strip) = strip_widget.borrow_mut::<CaptionTabStrip>() {
            strip.set_tabs(cx, snapshot);
        }
        inner.view.redraw(cx);
    }

    pub fn set_new_tab_selected(&self, cx: &mut Cx, selected: bool) {
        let Some(inner) = self.borrow() else { return };
        let btn = inner.view.navigation_bar_button(cx, ids!(new_tab_button));
        btn.set_selected(cx, selected);
        if let Some(mut btn_inner) = btn.borrow_mut() {
            btn_inner.set_tooltip_text(crate::i18n::tr("Open in a new tab"));
        }
    }

    pub fn new_tab_button_rect(&self, cx: &Cx) -> Rect {
        let Some(inner) = self.borrow() else {
            return Rect::default();
        };
        inner
            .view
            .widget(cx, ids!(new_tab_button))
            .area()
            .rect(cx)
    }

    #[cfg(test)]
    pub(crate) fn tab_count(&self, cx: &Cx) -> usize {
        let Some(inner) = self.borrow() else { return 0 };
        inner
            .view
            .widget(cx, ids!(tabs_strip_wrap.tabs_strip))
            .borrow::<CaptionTabStrip>()
            .map(|s| s.tabs.len())
            .unwrap_or(0)
    }

    #[cfg(test)]
    pub(crate) fn tab_rect(&self, cx: &Cx, tab_id: LiveId) -> Option<Rect> {
        let inner = self.borrow()?;
        let strip = inner.view.widget(cx, ids!(tabs_strip_wrap.tabs_strip));
        let strip = strip.borrow::<CaptionTabStrip>()?;
        let pill = strip.tab_widgets.get(&tab_id)?;
        Some(pill.area().rect(cx))
    }

    #[cfg(test)]
    pub(crate) fn tab_close_rect(&self, cx: &Cx, tab_id: LiveId) -> Option<Rect> {
        let inner = self.borrow()?;
        let strip = inner.view.widget(cx, ids!(tabs_strip_wrap.tabs_strip));
        let strip = strip.borrow::<CaptionTabStrip>()?;
        let pill = strip.tab_widgets.get(&tab_id)?;
        let pill_inner = pill.borrow::<CaptionTabPill>()?;
        pill_inner.close_button_rect(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::RoomNameId;
    use makepad_widgets::makepad_draw::cx_draw::CxDraw;

    fn make_bar() -> (Cx, CaptionTabBarRef) {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let bar = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            vm.bx.captured_errors = Some(Vec::new());
            let value = script_eval!(vm, { mod.widgets.CaptionTabBar {} });
            let bar = WidgetRef::script_from_value(vm, value).as_caption_tab_bar();
            assert!(vm.take_errors().is_empty());
            bar
        });
        (cx, bar)
    }

    fn draw_bar(cx: &mut Cx, bar: &CaptionTabBarRef, size: DVec2) {
        cx.redraw_all();
        let pass = DrawPass::new(cx);
        pass.set_size(cx, size);
        let mut list = DrawList2d::new(cx);
        let walk = bar.walk(cx);
        let event = std::mem::take(&mut cx.new_draw_event);
        let mut draw = CxDraw::new(cx, &event);
        let mut cx2d = Cx2d::new(&mut draw);
        cx2d.begin_pass(&pass, None);
        list.begin_always(&mut cx2d);
        cx2d.begin_root_turtle(size, Layout::flow_right());
        bar.draw_walk_all(&mut cx2d, &mut Scope::empty(), walk);
        cx2d.end_pass_sized_turtle();
        list.end(&mut cx2d);
        cx2d.end_pass(&pass);
    }

    fn room(name: &str) -> SelectedRoom {
        SelectedRoom::JoinedRoom {
            room_name_id: RoomNameId::new(
                matrix_sdk::RoomDisplayName::Named(name.into()),
                format!("!{name}:example.org").try_into().unwrap(),
            ),
        }
    }

    #[test]
    fn formats_channel_names_without_double_hash_and_keeps_dms_plain() {
        assert_eq!(format_channel_or_dm_name("general", false), "# general");
        assert_eq!(format_channel_or_dm_name("#general", false), "# general");
        assert_eq!(format_channel_or_dm_name("# general", false), "# general");
        assert_eq!(format_channel_or_dm_name("Alice", true), "Alice");
    }

    #[test]
    fn tab_strip_layout_keeps_width_fit_and_caps_on_overflow() {
        let two = compute_tab_strip_layout(2, 1280.0, 150.0, 108.0);
        assert!(!two.overflows);
        assert_eq!(two.tab_width, TAB_IDEAL_WIDTH);
        assert!((two.viewport_width - (2.0 * TAB_IDEAL_WIDTH + TAB_SPACING)).abs() < 0.01);

        let many = compute_tab_strip_layout(20, 1280.0, 150.0, 108.0);
        assert!(many.overflows);
        assert_eq!(many.tab_width, TAB_MIN_WIDTH);
        assert!(many.viewport_width <= 1280.0 - 150.0 - 108.0 - NEW_TAB_BUTTON_SLOT + 0.5);
    }

    #[test]
    fn caption_tab_bar_select_close_and_middle_click_work_and_stays_fit_width() {
        let (mut cx, bar) = make_bar();
        assert_eq!(bar.walk(&mut cx).width, Size::fit());

        let r1 = room("dioxus");
        let r2 = room("general");
        let snapshot = CaptionTabsSnapshot {
            tabs: vec![
                CaptionTabEntry::from_room(r1.clone()),
                CaptionTabEntry::from_room(r2.clone()),
            ],
            active_tab: Some(r2.tab_id()),
            recently_closed: Vec::new(),
        };
        bar.set_tabs(&mut cx, &snapshot);
        draw_bar(&mut cx, &bar, dvec2(1280.0, 36.0));

        let bar_rect = bar.area().rect(&cx);
        assert!(bar_rect.size.x > 0.0 && bar_rect.size.x < 500.0, "bar must stay Fit: {bar_rect:?}");

        // Clicking inactive tab r1 emits SelectTab(r1).
        let r1_rect = bar.tab_rect(&cx, r1.tab_id()).unwrap();
        let click_pos = dvec2(r1_rect.pos.x + 24.0, r1_rect.pos.y + r1_rect.size.y * 0.5);
        let down = Event::MouseDown(MouseDownEvent {
            button: MouseButton::PRIMARY,
            abs: click_pos,
            window_id: WindowId(0, 0),
            modifiers: KeyModifiers::default(),
            time: 0.0,
            handled: std::cell::Cell::new(Area::Empty),
        });
        let up = Event::MouseUp(MouseUpEvent {
            button: MouseButton::PRIMARY,
            abs: click_pos,
            window_id: WindowId(0, 0),
            modifiers: KeyModifiers::default(),
            time: 0.05,
        });
        let actions = cx.capture_actions(|cx| {
            bar.handle_event(cx, &down, &mut Scope::empty());
            bar.handle_event(cx, &up, &mut Scope::empty());
        });
        assert!(actions.iter().any(|a| matches!(
            a.downcast_ref(),
            Some(CaptionTabBarAction::SelectTab(id)) if *id == r1.tab_id()
        )));

        // Clicking close button on active tab r2 emits CloseTab(r2), not SelectTab.
        let close_rect = bar.tab_close_rect(&cx, r2.tab_id()).expect("active tab shows close button");
        let close_pos = close_rect.pos + close_rect.size * 0.5;
        let close_down = Event::MouseDown(MouseDownEvent {
            button: MouseButton::PRIMARY,
            abs: close_pos,
            window_id: WindowId(0, 0),
            modifiers: KeyModifiers::default(),
            time: 0.1,
            handled: std::cell::Cell::new(Area::Empty),
        });
        let close_up = Event::MouseUp(MouseUpEvent {
            button: MouseButton::PRIMARY,
            abs: close_pos,
            window_id: WindowId(0, 0),
            modifiers: KeyModifiers::default(),
            time: 0.15,
        });
        let close_actions = cx.capture_actions(|cx| {
            bar.handle_event(cx, &close_down, &mut Scope::empty());
            bar.handle_event(cx, &close_up, &mut Scope::empty());
        });
        assert!(close_actions.iter().any(|a| matches!(
            a.downcast_ref(),
            Some(CaptionTabBarAction::CloseTab(id)) if *id == r2.tab_id()
        )));
        assert!(!close_actions.iter().any(|a| matches!(
            a.downcast_ref(),
            Some(CaptionTabBarAction::SelectTab(_))
        )));

        // Middle clicking r1 emits CloseTab(r1).
        let mid_down = Event::MouseDown(MouseDownEvent {
            button: MouseButton::MIDDLE,
            abs: click_pos,
            window_id: WindowId(0, 0),
            modifiers: KeyModifiers::default(),
            time: 0.2,
            handled: std::cell::Cell::new(Area::Empty),
        });
        let mid_up = Event::MouseUp(MouseUpEvent {
            button: MouseButton::MIDDLE,
            abs: click_pos,
            window_id: WindowId(0, 0),
            modifiers: KeyModifiers::default(),
            time: 0.25,
        });
        let mid_actions = cx.capture_actions(|cx| {
            bar.handle_event(cx, &mid_down, &mut Scope::empty());
            bar.handle_event(cx, &mid_up, &mut Scope::empty());
        });
        assert!(mid_actions.iter().any(|a| matches!(
            a.downcast_ref(),
            Some(CaptionTabBarAction::CloseTab(id)) if *id == r1.tab_id()
        )));
    }
}
