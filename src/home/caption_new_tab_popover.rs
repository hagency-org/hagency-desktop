//! Discord-style `"Open in a new tab..."` quick-open popover anchored below
//! the `+` button in the window caption bar.
//!
//! Uses the same lightweight hit-testing overlay pattern as `CaptionMenu`
//! (`show_bg: false`, only the anchored card paints pixels).

use std::collections::HashSet;

use makepad_widgets::*;
use ruma::OwnedRoomId;

use crate::{
    app::SelectedRoom,
    home::{
        account_menu::is_desktop_layout,
        caption_tabs::{format_channel_or_dm_name, format_room_tab_title},
        rooms_list::{QuickOpenRoomEntry, RoomsListRef},
    },
    room::FetchedRoomAvatar,
    shared::{
        avatar::AvatarWidgetRefExt,
        context_menu::ContextMenuClosed,
    },
};

const POPOVER_WIDTH: f64 = 320.0;
const SECTION_HEADER_HEIGHT: f64 = 26.0;
const ROOM_ROW_HEIGHT: f64 = 48.0;
const EMPTY_ROW_HEIGHT: f64 = 64.0;
const MAX_LIST_HEIGHT: f64 = 340.0;
const EDGE_MARGIN: f64 = 8.0;

/// Action emitted when the user picks a room from the `+` quick-open popover.
#[derive(Clone, Debug)]
pub enum CaptionNewTabAction {
    OpenRoom(SelectedRoom),
}

#[derive(Clone, Debug)]
struct PopoverRoomItem {
    selected_room: SelectedRoom,
    title: String,
    subtitle: String,
    avatar: FetchedRoomAvatar,
    search_haystack: String,
}

#[derive(Clone, Debug)]
enum PopoverRow {
    SectionHeader(String),
    Room(PopoverRoomItem),
    Empty,
}

fn popover_scale(cx: &mut Cx) -> f64 {
    cx.with_vm(|vm| {
        let widgets = vm.module(id!(widgets));
        vm.bx
            .heap
            .value(widgets, LiveId::from_str("RINX_TEXT_SCALE").into(), NoTrap)
            .as_number()
            .unwrap_or(1.0)
    })
}

fn build_room_item_from_entry(entry: &QuickOpenRoomEntry) -> PopoverRoomItem {
    let selected_room = SelectedRoom::JoinedRoom {
        room_name_id: entry.room_name_id.clone(),
    };
    let raw_name = entry.room_name_id.to_string();
    let title = format_channel_or_dm_name(&raw_name, entry.is_direct);
    let subtitle = if entry.is_direct {
        crate::i18n::tr("Direct message").to_string()
    } else if let Some(space_name) = entry.parent_space_name.as_ref() {
        space_name.clone()
    } else if let Some(alias) = entry.canonical_alias.as_ref() {
        alias.to_string()
    } else {
        crate::i18n::tr("Room").to_string()
    };

    let mut haystack_parts = vec![
        raw_name.to_lowercase(),
        title.to_lowercase(),
        entry.room_name_id.room_id().as_str().to_lowercase(),
    ];
    if let Some(space) = entry.parent_space_name.as_ref() {
        haystack_parts.push(space.to_lowercase());
    }
    if let Some(alias) = entry.canonical_alias.as_ref() {
        haystack_parts.push(alias.as_str().to_lowercase());
    }
    for alt in &entry.alt_aliases {
        haystack_parts.push(alt.as_str().to_lowercase());
    }
    PopoverRoomItem {
        selected_room,
        title,
        subtitle,
        avatar: entry.room_avatar.clone(),
        search_haystack: haystack_parts.join(" "),
    }
}

fn build_popover_rows(
    query: &str,
    recently_closed: &[SelectedRoom],
    open_tab_ids: &HashSet<LiveId>,
    joined_rooms: &[QuickOpenRoomEntry],
) -> Vec<PopoverRow> {
    let trimmed = query.trim();
    if !trimmed.is_empty() {
        let tokens: Vec<String> = trimmed
            .split_whitespace()
            .map(|t| t.to_lowercase())
            .collect();
        let mut matches = Vec::new();
        for entry in joined_rooms {
            let item = build_room_item_from_entry(entry);
            if tokens.iter().all(|tok| item.search_haystack.contains(tok)) {
                matches.push(PopoverRow::Room(item));
            }
        }
        if matches.is_empty() {
            matches.push(PopoverRow::Empty);
        }
        return matches;
    }

    let joined_by_id: std::collections::HashMap<&OwnedRoomId, &QuickOpenRoomEntry> = joined_rooms
        .iter()
        .map(|entry| (entry.room_name_id.room_id(), entry))
        .collect();

    let mut rows = Vec::new();
    let mut shown_room_ids: HashSet<OwnedRoomId> = HashSet::new();

    // Group 1: Recently Closed (still joined and not currently open).
    let mut closed_items = Vec::new();
    for closed in recently_closed {
        if open_tab_ids.contains(&closed.tab_id()) {
            continue;
        }
        let room_id = closed.room_id();
        if let Some(entry) = joined_by_id.get(room_id) {
            if shown_room_ids.insert(room_id.clone()) {
                let mut item = build_room_item_from_entry(entry);
                item.selected_room = closed.clone();
                item.title = format_room_tab_title(closed, entry.is_direct);
                closed_items.push(item);
            }
        }
    }
    if !closed_items.is_empty() {
        rows.push(PopoverRow::SectionHeader(
            crate::i18n::tr("Recently Closed").to_string(),
        ));
        rows.extend(closed_items.into_iter().map(PopoverRow::Room));
    }

    // Group 2: Previous Channels (unopened rooms first, then already-open rooms).
    let mut unopened = Vec::new();
    let mut opened = Vec::new();
    for entry in joined_rooms {
        let room_id = entry.room_name_id.room_id();
        if shown_room_ids.contains(room_id) {
            continue;
        }
        let item = build_room_item_from_entry(entry);
        if open_tab_ids.contains(&item.selected_room.tab_id()) {
            opened.push(item);
        } else {
            unopened.push(item);
        }
    }
    let mut previous = unopened;
    previous.extend(opened);
    if !previous.is_empty() {
        rows.push(PopoverRow::SectionHeader(
            crate::i18n::tr("Previous Channels").to_string(),
        ));
        rows.extend(previous.into_iter().map(PopoverRow::Room));
    }

    if rows.is_empty() {
        rows.push(PopoverRow::Empty);
    }
    rows
}

fn compute_list_height(rows: &[PopoverRow], scale: f64) -> f64 {
    let raw: f64 = rows
        .iter()
        .map(|row| match row {
            PopoverRow::SectionHeader(_) => SECTION_HEADER_HEIGHT * scale,
            PopoverRow::Room(_) => ROOM_ROW_HEIGHT * scale,
            PopoverRow::Empty => EMPTY_ROW_HEIGHT * scale,
        })
        .sum();
    raw.min(MAX_LIST_HEIGHT * scale).max(EMPTY_ROW_HEIGHT * scale)
}

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*

    mod.widgets.NewTabSectionHeader = View {
        width: Fill
        height: (#(SECTION_HEADER_HEIGHT) * mod.widgets.RINX_TEXT_SCALE)
        flow: Right
        align: Align{x: 0.0, y: 0.5}
        padding: Inset{left: 8, right: 8, top: 4, bottom: 2}

        label := Label {
            width: Fill
            height: Fit
            padding: 0
            max_lines: 1
            text_overflow: Ellipsis
            draw_text +: {
                color: mod.widgets.RINX_MUTED
                text_style: theme.font_bold { font_size: (9.5 * mod.widgets.RINX_TEXT_SCALE) }
            }
            text: ""
        }
    }

    mod.widgets.NewTabRoomRow = RoundedView {
        width: Fill
        height: (#(ROOM_ROW_HEIGHT) * mod.widgets.RINX_TEXT_SCALE)
        flow: Right
        align: Align{x: 0.0, y: 0.5}
        padding: Inset{left: 8, right: 8, top: 4, bottom: 4}
        spacing: 10
        cursor: MouseCursor.Hand
        show_bg: true
        draw_bg +: {
            color: #0000
            border_radius: 4.0
        }

        avatar := Avatar {
            width: 30
            height: 30
            text_view +: {
                draw_bg +: {
                    pixel: fn() {
                        let sdf = Sdf2d.viewport(self.pos * self.rect_size)
                        sdf.box(0.0, 0.0, self.rect_size.x, self.rect_size.y, 5.5)
                        sdf.fill(self.color)
                        return sdf.result
                    }
                }
                text +: {
                    draw_text +: {
                        text_style: theme.font_bold { font_size: 12.0 }
                    }
                }
            }
            img_view +: {
                img +: {
                    draw_bg +: {
                        pixel: fn() {
                            let sdf = Sdf2d.viewport(self.pos * self.rect_size)
                            sdf.box(0.0, 0.0, self.rect_size.x, self.rect_size.y, 5.5)
                            sdf.fill(self.get_color())
                            return sdf.result
                        }
                    }
                }
            }
            members_view +: {
                draw_bg +: { border_radius: 5.5 }
            }
        }

        info := View {
            width: Fill
            height: Fit
            flow: Down
            spacing: 2

            title := Label {
                width: Fill
                height: Fit
                padding: 0
                max_lines: 1
                text_overflow: Ellipsis
                draw_text +: {
                    color: mod.widgets.RINX_INK
                    text_style: theme.font_bold { font_size: (11.0 * mod.widgets.RINX_TEXT_SCALE), line_spacing: 1.0 }
                }
                text: ""
            }

            subtitle := Label {
                width: Fill
                height: Fit
                padding: 0
                max_lines: 1
                text_overflow: Ellipsis
                draw_text +: {
                    color: mod.widgets.RINX_MUTED
                    text_style: theme.font_regular { font_size: (9.5 * mod.widgets.RINX_TEXT_SCALE), line_spacing: 1.0 }
                }
                text: ""
            }
        }
    }

    mod.widgets.NewTabEmptyRow = View {
        width: Fill
        height: (#(EMPTY_ROW_HEIGHT) * mod.widgets.RINX_TEXT_SCALE)
        align: Align{x: 0.5, y: 0.5}
        padding: Inset{left: 12, right: 12}

        label := Label {
            width: Fill
            height: Fit
            align: Align{x: 0.5, y: 0.5}
            max_lines: 2
            text_overflow: Ellipsis
            draw_text +: {
                color: mod.widgets.RINX_MUTED
                text_style: theme.font_regular { font_size: (10.5 * mod.widgets.RINX_TEXT_SCALE) }
            }
            text: #(crate::i18n::tr("No matching rooms")) i18n_text: "No matching rooms"
        }
    }

    mod.widgets.CaptionNewTabPopover = set_type_default() do #(CaptionNewTabPopover::register_widget(vm)) {
        ..mod.widgets.View

        visible: false
        width: Fill
        height: Fill
        flow: Overlay
        // Hit-testing overlay only; never paint a full-window scrim.
        show_bg: false
        padding: 0
        margin: 0
        spacing: 0
        cursor: MouseCursor.Default
        align: Align{x: 0.0, y: 0.0}

        color_highlight: mod.widgets.RINX_HOVER

        main_content := RoundedShadowView {
            width: (#(POPOVER_WIDTH) * mod.widgets.RINX_TEXT_SCALE)
            height: Fit
            flow: Down
            align: Align{x: 0.0, y: 0.0}
            padding: 10
            spacing: 8
            show_bg: true
            draw_bg +: {
                color: mod.widgets.RINX_SURFACE
                border_radius: 6.0
                border_size: 1.0
                border_color: mod.widgets.RINX_BORDER
                shadow_color: #0004
                shadow_radius: 14.0
                shadow_offset: vec2(0.0, 4.0)
            }

            search_box := RoundedView {
                width: Fill
                height: (38.0 * mod.widgets.RINX_TEXT_SCALE)
                flow: Right
                align: Align{x: 0.0, y: 0.5}
                padding: Inset{left: 10, right: 8, top: 2, bottom: 2}
                spacing: 8
                show_bg: true
                draw_bg +: {
                    color: mod.widgets.RINX_FIELD
                    border_radius: 4.5
                    border_size: 1.5
                    border_color: mod.widgets.RINX_ACCENT
                }

                Icon {
                    icon_walk: Walk{width: 15, height: 15}
                    draw_icon +: {
                        svg: mod.widgets.ICON_SEARCH
                        color: mod.widgets.RINX_MUTED
                    }
                }

                search_input := RobrixTextInput {
                    width: Fill
                    height: Fit
                    flow: Flow.Right { wrap: false }
                    padding: Inset{top: 4, bottom: 4, left: 0, right: 0}
                    empty_text: #(crate::i18n::tr("Open in a new tab...")) i18n_empty_text: "Open in a new tab..."
                    autocapitalize: None
                    draw_bg +: {
                        border_size: 0.0
                        color: #0000
                        color_hover: #0000
                        color_focus: #0000
                        color_down: #0000
                        color_empty: #0000
                    }
                    draw_text +: {
                        text_style: REGULAR_TEXT { font_size: (11.5 * mod.widgets.RINX_TEXT_SCALE) }
                    }
                }
            }

            results_list := PortalList {
                scroll_bar: mod.widgets.ChatListScrollBar {}
                keep_invisible: false
                emit_scroll_actions: false
                auto_tail: false
                width: Fill
                height: 200
                flow: Down
                spacing: 2

                section_header := mod.widgets.NewTabSectionHeader {}
                room_row := mod.widgets.NewTabRoomRow {}
                empty_row := mod.widgets.NewTabEmptyRow {}
            }
        }
    }
}

#[derive(Script, ScriptHook, Widget)]
pub struct CaptionNewTabPopover {
    #[deref]
    view: View,
    #[source]
    source: ScriptObjectRef,
    #[live]
    color_highlight: Vec4f,
    #[rust(true)]
    opened_is_desktop: bool,
    #[rust]
    focus_after_draw: bool,
    #[rust]
    query: String,
    #[rust]
    recently_closed: Vec<SelectedRoom>,
    #[rust]
    open_tab_ids: HashSet<LiveId>,
    #[rust]
    joined_rooms: Vec<QuickOpenRoomEntry>,
    #[rust]
    rows: Vec<PopoverRow>,
    #[rust]
    highlighted_index: Option<usize>,
    #[rust]
    last_list_height: f64,
    #[rust]
    row_bg_colors: rustc_hash::FxHashMap<WidgetUid, [u32; 4]>,
    #[rust]
    row_avatar_keys: rustc_hash::FxHashMap<WidgetUid, (OwnedRoomId, String, Option<FetchedRoomAvatar>)>,
}

impl CaptionNewTabPopover {
    pub fn show(
        &mut self,
        cx: &mut Cx,
        anchor_rect: Rect,
        container: Rect,
        recently_closed: &[SelectedRoom],
        open_tab_ids: &HashSet<LiveId>,
    ) {
        let joined_rooms = cx
            .get_global_ref::<RoomsListRef>()
            .map(|rooms| rooms.joined_rooms_for_quick_open())
            .unwrap_or_default();
        self.show_with_rooms(cx, anchor_rect, container, recently_closed, open_tab_ids, joined_rooms);
    }

    pub fn show_with_rooms(
        &mut self,
        cx: &mut Cx,
        anchor_rect: Rect,
        container: Rect,
        recently_closed: &[SelectedRoom],
        open_tab_ids: &HashSet<LiveId>,
        joined_rooms: Vec<QuickOpenRoomEntry>,
    ) {
        self.opened_is_desktop = is_desktop_layout(cx);
        self.query.clear();
        self.recently_closed = recently_closed.to_vec();
        self.open_tab_ids = open_tab_ids.clone();
        self.joined_rooms = joined_rooms;
        self.row_bg_colors.clear();
        self.row_avatar_keys.clear();

        let input = self.view.text_input(cx, ids!(main_content.search_box.search_input));
        input.set_text(cx, "");
        input.set_empty_text(cx, crate::i18n::tr("Open in a new tab...").to_string());

        self.rebuild_rows(cx);

        let scale = popover_scale(cx);
        let card_width = POPOVER_WIDTH * scale;
        let max_left = (container.size.x - card_width - EDGE_MARGIN).max(EDGE_MARGIN);
        let left = (anchor_rect.pos.x - container.pos.x).clamp(EDGE_MARGIN, max_left);
        let top = 4.0;
        let margin = Inset { left, top, right: 0.0, bottom: 0.0 };
        let mut content = self.view.view(cx, ids!(main_content));
        script_apply_eval!(cx, content, { margin: #(margin) });

        self.view
            .portal_list(cx, ids!(main_content.results_list))
            .set_first_id_and_scroll(0, 0.0);

        self.visible = true;
        self.focus_after_draw = true;
        self.redraw(cx);
    }

    pub fn close(&mut self, cx: &mut Cx) {
        if !self.visible {
            return;
        }
        self.visible = false;
        self.focus_after_draw = false;
        cx.revert_key_focus();
        cx.unblock_scrolling();
        cx.clear_all_hovers();
        cx.action(ContextMenuClosed);
        self.redraw(cx);
    }

    fn rebuild_rows(&mut self, cx: &mut Cx) {
        self.rows = build_popover_rows(
            &self.query,
            &self.recently_closed,
            &self.open_tab_ids,
            &self.joined_rooms,
        );
        self.highlighted_index = self
            .rows
            .iter()
            .position(|row| matches!(row, PopoverRow::Room(_)));

        let scale = popover_scale(cx);
        let desired_height = compute_list_height(&self.rows, scale);
        if (desired_height - self.last_list_height).abs() > 0.5 {
            self.last_list_height = desired_height;
            let mut list = self.view.portal_list(cx, ids!(main_content.results_list));
            script_apply_eval!(cx, list, { height: #(desired_height) });
        }
    }

    fn move_highlight(&mut self, cx: &mut Cx, forward: bool) {
        let room_indices: Vec<usize> = self
            .rows
            .iter()
            .enumerate()
            .filter_map(|(idx, row)| matches!(row, PopoverRow::Room(_)).then_some(idx))
            .collect();
        if room_indices.is_empty() {
            self.highlighted_index = None;
            return;
        }
        let next = match self.highlighted_index.and_then(|cur| room_indices.iter().position(|&i| i == cur)) {
            Some(pos) => {
                if forward {
                    room_indices[(pos + 1) % room_indices.len()]
                } else {
                    room_indices[(pos + room_indices.len() - 1) % room_indices.len()]
                }
            }
            None => room_indices[0],
        };
        self.highlighted_index = Some(next);
        let list = self.view.portal_list(cx, ids!(main_content.results_list));
        if next < list.first_id() {
            list.set_first_id_and_scroll(next, 0.0);
        } else {
            let approx_visible = ((self.last_list_height / ROOM_ROW_HEIGHT).floor() as usize).max(1);
            if next >= list.first_id() + approx_visible {
                list.set_first_id_and_scroll(next.saturating_sub(approx_visible - 1), 0.0);
            }
        }
        self.redraw(cx);
    }

    fn open_row_index(&mut self, cx: &mut Cx, index: usize) {
        let Some(PopoverRow::Room(item)) = self.rows.get(index) else {
            return;
        };
        let selected_room = item.selected_room.clone();
        self.close(cx);
        cx.action(CaptionNewTabAction::OpenRoom(selected_room));
    }
}

impl Widget for CaptionNewTabPopover {
    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        if !self.visible {
            return DrawStep::done();
        }
        let step = loop {
            match self.view.draw_walk(cx, scope, walk).step() {
                Some(widget_to_draw) => {
                    if let Some(mut list) = widget_to_draw.borrow_mut::<PortalList>() {
                        list.set_item_range(cx, 0, self.rows.len());
                        while let Some(index) = list.next_visible_item(cx) {
                            let Some(row) = self.rows.get(index) else { continue };
                            match row {
                                PopoverRow::SectionHeader(title) => {
                                    let item = list.item(cx, index, id!(section_header));
                                    item.label(cx, ids!(label)).set_text(cx, title);
                                    item.draw_all(cx, scope);
                                }
                                PopoverRow::Empty => {
                                    let item = list.item(cx, index, id!(empty_row));
                                    item.label(cx, ids!(label))
                                        .set_text(cx, crate::i18n::tr("No matching rooms"));
                                    item.draw_all(cx, scope);
                                }
                                PopoverRow::Room(room) => {
                                    let mut item = list.item(cx, index, id!(room_row));
                                    item.label(cx, ids!(info.title)).set_text(cx, &room.title);
                                    item.label(cx, ids!(info.subtitle))
                                        .set_text(cx, &room.subtitle);

                                    let uid = item.widget_uid();
                                    let room_id = room.selected_room.room_id().clone();
                                    let fallback_name = room.selected_room.room_name().to_string();
                                    let cached = self.row_avatar_keys.get(&uid);
                                    let avatar_changed = cached.is_none_or(|(id, name, av)| {
                                        id != &room_id
                                            || name != &fallback_name
                                            || av.as_ref() != Some(&room.avatar)
                                    });
                                    if avatar_changed {
                                        let avatar = item.avatar(cx, ids!(avatar));
                                        avatar.show_text(cx, None, None, &fallback_name);
                                        avatar.show_room_avatar(cx, &room.avatar);
                                        let store_avatar = match &room.avatar {
                                            FetchedRoomAvatar::Image(image)
                                                if image.data.strong_count() == 0
                                                    && !matches!(
                                                        crate::avatar_cache::get_or_fetch_avatar(
                                                            cx,
                                                            &image.uri
                                                        ),
                                                        crate::avatar_cache::AvatarCacheEntry::Loaded(
                                                            _
                                                        )
                                                    ) =>
                                            {
                                                None
                                            }
                                            other => Some(other.clone()),
                                        };
                                        self.row_avatar_keys.insert(
                                            uid,
                                            (room_id, fallback_name, store_avatar),
                                        );
                                    }

                                    let bg_color = if self.highlighted_index == Some(index) {
                                        self.color_highlight
                                    } else {
                                        vec4(0.0, 0.0, 0.0, 0.0)
                                    };
                                    let color_bits = [
                                        bg_color.x.to_bits(),
                                        bg_color.y.to_bits(),
                                        bg_color.z.to_bits(),
                                        bg_color.w.to_bits(),
                                    ];
                                    if self.row_bg_colors.get(&uid) != Some(&color_bits) {
                                        self.row_bg_colors.insert(uid, color_bits);
                                        script_apply_eval!(cx, item, {
                                            draw_bg +: { color: #(bg_color) }
                                        });
                                    }
                                    item.draw_all(cx, scope);
                                }
                            }
                        }
                    }
                }
                None => break DrawStep::done(),
            }
        };

        if self.visible {
            let area = self.view.view(cx, ids!(main_content)).area();
            cx.block_scrolling_except_within(area);
            if step.is_done() && self.focus_after_draw {
                self.view
                    .text_input(cx, ids!(main_content.search_box.search_input))
                    .set_key_focus(cx);
                self.focus_after_draw = false;
            }
        }
        step
    }

    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        if !self.visible {
            return;
        }
        if is_desktop_layout(cx) != self.opened_is_desktop {
            self.close(cx);
            return;
        }

        // Intercept keyboard navigation before forwarding to the TextInput so
        // Up/Down/Enter/Escape operate directly on the quick-open list.
        if event.back_pressed() {
            self.close(cx);
            return;
        }
        match event {
            Event::KeyDown(KeyEvent { key_code: KeyCode::Escape, .. })
            | Event::KeyUp(KeyEvent { key_code: KeyCode::Escape, .. }) => {
                self.close(cx);
                return;
            }
            Event::KeyDown(KeyEvent { key_code: KeyCode::ArrowDown, .. }) => {
                self.move_highlight(cx, true);
                return;
            }
            Event::KeyDown(KeyEvent { key_code: KeyCode::ArrowUp, .. }) => {
                self.move_highlight(cx, false);
                return;
            }
            Event::KeyDown(KeyEvent {
                key_code: KeyCode::ReturnKey,
                is_repeat: false,
                ..
            }) => {
                if let Some(idx) = self.highlighted_index {
                    self.open_row_index(cx, idx);
                }
                return;
            }
            _ => {}
        }

        self.view.handle_event(cx, event, scope);

        let area = self.view.area();
        if let Hit::FingerUp(fue) = event.hits_with_capture_overload(cx, area, true)
            && fue.is_over
            && !self
                .view
                .view(cx, ids!(main_content))
                .area()
                .rect(cx)
                .contains(fue.abs)
        {
            self.close(cx);
            return;
        }

        self.widget_match_event(cx, event, scope);
    }
}

impl WidgetMatchEvent for CaptionNewTabPopover {
    fn handle_actions(&mut self, cx: &mut Cx, actions: &Actions, _scope: &mut Scope) {
        let input = self.view.text_input(cx, ids!(main_content.search_box.search_input));
        if let Some(text) = input.changed(actions) {
            if self.query != text {
                self.query = text;
                self.rebuild_rows(cx);
                self.view
                    .portal_list(cx, ids!(main_content.results_list))
                    .set_first_id_and_scroll(0, 0.0);
                self.redraw(cx);
            }
        }

        let list = self.view.portal_list(cx, ids!(main_content.results_list));
        let mut clicked_idx = None;
        let mut hover_changed = false;
        for (index, widget) in list.items_with_actions(actions) {
            if !matches!(self.rows.get(index), Some(PopoverRow::Room(_))) {
                continue;
            }
            let row_view = widget.as_view();
            if !list.was_scrolling()
                && let Some(fe) = row_view.finger_up(actions)
                && fe.is_over
                && fe.is_primary_hit()
            {
                clicked_idx = Some(index);
            }
            if row_view.finger_hover_in(actions).is_some()
                && self.highlighted_index != Some(index)
            {
                self.highlighted_index = Some(index);
                hover_changed = true;
            }
        }
        if let Some(idx) = clicked_idx {
            self.open_row_index(cx, idx);
        } else if hover_changed {
            self.redraw(cx);
        }
    }
}

impl CaptionNewTabPopoverRef {
    pub fn show(
        &self,
        cx: &mut Cx,
        anchor_rect: Rect,
        container: Rect,
        recently_closed: &[SelectedRoom],
        open_tab_ids: &HashSet<LiveId>,
    ) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.show(cx, anchor_rect, container, recently_closed, open_tab_ids);
        }
    }

    pub fn close(&self, cx: &mut Cx) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.close(cx);
        }
    }

    pub fn is_currently_shown(&self) -> bool {
        self.borrow().is_some_and(|inner| inner.visible)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::RoomNameId;
    use makepad_widgets::makepad_draw::cx_draw::CxDraw;

    fn make_popover() -> (Cx, CaptionNewTabPopover) {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        cx.display_context.screen_size = dvec2(1280.0, 800.0);
        crate::home::home_screen::set_effective_is_desktop_for_test(&mut cx, Some(true));
        let popover = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            vm.bx.captured_errors = Some(Vec::new());
            let value = script_eval!(vm, { mod.widgets.CaptionNewTabPopover {} });
            let popover = CaptionNewTabPopover::script_from_value(vm, value);
            assert!(vm.take_errors().is_empty());
            popover
        });
        (cx, popover)
    }

    fn draw_popover(cx: &mut Cx, popover: &mut CaptionNewTabPopover, size: DVec2) {
        cx.redraw_all();
        let pass = DrawPass::new(cx);
        pass.set_size(cx, size);
        let mut list = DrawList2d::new(cx);
        let event = std::mem::take(&mut cx.new_draw_event);
        let mut draw = CxDraw::new(cx, &event);
        let mut cx2d = Cx2d::new(&mut draw);
        cx2d.begin_pass(&pass, None);
        list.begin_always(&mut cx2d);
        cx2d.begin_root_turtle(size, Layout::flow_overlay());
        popover.draw_walk_all(
            &mut cx2d,
            &mut Scope::empty(),
            Walk::new(Size::Fixed(size.x), Size::Fixed(size.y)),
        );
        cx2d.end_pass_sized_turtle();
        list.end(&mut cx2d);
        cx2d.end_pass(&pass);
    }

    fn quick_entry(name: &str, is_direct: bool, space: Option<&str>) -> QuickOpenRoomEntry {
        let room_name_id = RoomNameId::new(
            matrix_sdk::RoomDisplayName::Named(name.into()),
            format!("!{name}:example.org").try_into().unwrap(),
        );
        QuickOpenRoomEntry {
            room_name_id,
            room_avatar: FetchedRoomAvatar::Text(name.into()),
            is_direct,
            parent_space_name: space.map(str::to_string),
            canonical_alias: None,
            alt_aliases: Vec::new(),
        }
    }

    #[test]
    fn groups_recently_closed_and_previous_channels_and_filters_by_query() {
        let pkg = quick_entry("packaging-distribution", false, Some("Robius · Topics"));
        let off = quick_entry("off-topic-random", false, Some("Robius · Topics"));
        let robrix = quick_entry("robrix", false, Some("Robius · Projects"));
        let alice = quick_entry("Alice", true, None);
        let joined = vec![pkg.clone(), off.clone(), robrix.clone(), alice.clone()];

        let recently_closed = vec![SelectedRoom::JoinedRoom {
            room_name_id: pkg.room_name_id.clone(),
        }];
        let mut open = HashSet::new();
        open.insert(SelectedRoom::JoinedRoom { room_name_id: robrix.room_name_id.clone() }.tab_id());

        let rows = build_popover_rows("", &recently_closed, &open, &joined);
        assert!(matches!(&rows[0], PopoverRow::SectionHeader(h) if h == crate::i18n::tr("Recently Closed")));
        assert!(matches!(&rows[1], PopoverRow::Room(r) if r.title == "# packaging-distribution" && r.subtitle == "Robius · Topics"));
        assert!(matches!(&rows[2], PopoverRow::SectionHeader(h) if h == crate::i18n::tr("Previous Channels")));
        // Unopened rooms appear before already-open rooms in Previous Channels.
        assert!(matches!(&rows[3], PopoverRow::Room(r) if r.title == "# off-topic-random"));
        assert!(matches!(&rows[4], PopoverRow::Room(r) if r.title == "Alice" && r.subtitle == crate::i18n::tr("Direct message")));
        assert!(matches!(&rows[5], PopoverRow::Room(r) if r.title == "# robrix"));

        // Case-insensitive query matches both room name and parent space name.
        let by_space = build_popover_rows("projects", &recently_closed, &open, &joined);
        assert_eq!(by_space.len(), 1);
        assert!(matches!(&by_space[0], PopoverRow::Room(r) if r.title == "# robrix"));

        // Non-matching query yields Empty row.
        let none = build_popover_rows("zzz-does-not-exist", &recently_closed, &open, &joined);
        assert_eq!(none.len(), 1);
        assert!(matches!(&none[0], PopoverRow::Empty));
    }

    #[test]
    fn keyboard_navigation_enter_escape_and_outside_click_work() {
        let (mut cx, mut popover) = make_popover();
        let container = Rect { pos: dvec2(0.0, 36.0), size: dvec2(1280.0, 764.0) };
        let anchor = Rect { pos: dvec2(480.0, 4.0), size: dvec2(28.0, 28.0) };
        let r1 = quick_entry("packaging-distribution", false, Some("Robius · Topics"));
        let r2 = quick_entry("off-topic-random", false, Some("Robius · Topics"));
        let r3 = quick_entry("robrix", false, Some("Robius · Projects"));
        let joined = vec![r1.clone(), r2.clone(), r3.clone()];
        let closed = vec![SelectedRoom::JoinedRoom { room_name_id: r1.room_name_id.clone() }];

        popover.show_with_rooms(&mut cx, anchor, container, &closed, &HashSet::new(), joined.clone());
        draw_popover(&mut cx, &mut popover, dvec2(1280.0, 800.0));
        assert!(popover.visible);
        // First room row is index 1 (after Recently Closed header).
        assert_eq!(popover.highlighted_index, Some(1));

        // ArrowDown skips the "Previous Channels" header and lands on r2 (index 3).
        let down_key = Event::KeyDown(KeyEvent {
            key_code: KeyCode::ArrowDown,
            is_repeat: false,
            modifiers: KeyModifiers::default(),
            time: 0.1,
        });
        popover.handle_event(&mut cx, &down_key, &mut Scope::empty());
        assert_eq!(popover.highlighted_index, Some(3));

        // ArrowUp moves back to r1 (index 1).
        let up_key = Event::KeyDown(KeyEvent {
            key_code: KeyCode::ArrowUp,
            is_repeat: false,
            modifiers: KeyModifiers::default(),
            time: 0.12,
        });
        popover.handle_event(&mut cx, &up_key, &mut Scope::empty());
        assert_eq!(popover.highlighted_index, Some(1));

        // Move down to r2 and press Enter -> emits OpenRoom(r2) and closes.
        popover.handle_event(&mut cx, &down_key, &mut Scope::empty());
        let enter = Event::KeyDown(KeyEvent {
            key_code: KeyCode::ReturnKey,
            is_repeat: false,
            modifiers: KeyModifiers::default(),
            time: 0.15,
        });
        let actions = cx.capture_actions(|cx| {
            popover.handle_event(cx, &enter, &mut Scope::empty());
        });
        assert!(!popover.visible);
        assert!(actions.iter().any(|a| matches!(
            a.downcast_ref(),
            Some(CaptionNewTabAction::OpenRoom(room)) if room.room_id() == r2.room_name_id.room_id()
        )));

        // Reopen and press Escape -> closes without emitting OpenRoom.
        popover.show_with_rooms(&mut cx, anchor, container, &closed, &HashSet::new(), joined.clone());
        draw_popover(&mut cx, &mut popover, dvec2(1280.0, 800.0));
        let esc = Event::KeyDown(KeyEvent {
            key_code: KeyCode::Escape,
            is_repeat: false,
            modifiers: KeyModifiers::default(),
            time: 0.2,
        });
        let esc_actions = cx.capture_actions(|cx| {
            popover.handle_event(cx, &esc, &mut Scope::empty());
        });
        assert!(!popover.visible);
        assert!(!esc_actions.iter().any(|a| a.downcast_ref::<CaptionNewTabAction>().is_some()));

        // Reopen and click outside -> closes.
        popover.show_with_rooms(&mut cx, anchor, container, &closed, &HashSet::new(), joined);
        draw_popover(&mut cx, &mut popover, dvec2(1280.0, 800.0));
        let outside = dvec2(50.0, 600.0);
        let mdown = Event::MouseDown(MouseDownEvent {
            button: MouseButton::PRIMARY,
            abs: outside,
            window_id: WindowId(0, 0),
            modifiers: KeyModifiers::default(),
            time: 0.3,
            handled: std::cell::Cell::new(Area::Empty),
        });
        let mup = Event::MouseUp(MouseUpEvent {
            button: MouseButton::PRIMARY,
            abs: outside,
            window_id: WindowId(0, 0),
            modifiers: KeyModifiers::default(),
            time: 0.35,
        });
        popover.handle_event(&mut cx, &mdown, &mut Scope::empty());
        popover.handle_event(&mut cx, &mup, &mut Scope::empty());
        assert!(!popover.visible);
    }
}
