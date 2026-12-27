use crate::home::room_screen::RoomScreenTooltipActions;
use crate::profile::user_profile_cache::get_user_display_name_for_room;
use crate::settings::app_preferences::AppPreferencesGlobal;
use crate::shared::avatar::{AvatarRef, AvatarWidgetRefExt};
use crate::sliding_sync::TimelineKind;
use crate::utils::human_readable_list;
use crate::{LivePtr, widget_ref_from_live_ptr};
use indexmap::IndexMap;
use makepad_widgets::*;
use matrix_sdk::ruma::{OwnedRoomId, OwnedUserId, events::receipt::Receipt};
use matrix_sdk_ui::timeline::EventTimelineItem;

use std::cmp;

/// The default maximum number of member avatars to display in the read receipts
/// `AvatarRow` and its accompanying tooltip before collapsing into a `+N` badge.
pub const MAX_VISIBLE_AVATARS_IN_READ_RECEIPT: usize = 4;

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*

    mod.widgets.AvatarRow = #(AvatarRow::register_widget(vm)) {
        align: Align{y: 0.5},
        always_show: false,
        max_visible: 4,
        avatar_template: Avatar {
            width: 17.0,
            height: 17.0,
            text_view +: {
                draw_bg +: {
                    ring_color: uniform(mod.widgets.RINX_PAGE)
                    pixel: fn() {
                        let sdf = Sdf2d.viewport(self.pos * self.rect_size)
                        let c = self.rect_size * 0.5
                        let r = min(self.rect_size.x, self.rect_size.y) * 0.5 - 0.75
                        sdf.circle(c.x, c.y, r)
                        sdf.fill_keep(self.color)
                        sdf.stroke(self.ring_color, 1.3)
                        return sdf.result
                    }
                }
                text +: {
                    draw_text +: {
                        text_style: TITLE_TEXT { font_size: (6.5 * mod.widgets.RINX_TEXT_SCALE) }
                    }
                }
            }
            img_view +: {
                img +: {
                    draw_bg +: {
                        ring_color: uniform(mod.widgets.RINX_PAGE)
                        pixel: fn() {
                            let sdf = Sdf2d.viewport(self.pos * self.rect_size)
                            let c = self.rect_size * 0.5
                            let r = min(self.rect_size.x, self.rect_size.y) * 0.5 - 0.75
                            sdf.circle(c.x, c.y, r)
                            sdf.fill_keep(self.get_color())
                            sdf.stroke(self.ring_color, 1.3)
                            return sdf.result
                        }
                    }
                }
            }
        }
        margin: Inset{top: 4, right: 0},
        width: Fit,
        height: 17.0,
        plus_template: RoundedView {
            width: Fit,
            height: 16.0,
            margin: Inset{left: 3.0},
            padding: Inset{left: 5.0, right: 5.0, top: 0.0, bottom: 0.0},
            align: Align{x: 0.5, y: 0.5},
            show_bg: true,
            draw_bg +: {
                color: mod.widgets.RINX_FIELD
                border_color: mod.widgets.RINX_BORDER
                border_size: 0.75
                border_radius: mod.widgets.RINX_RADIUS_PILL
            }
            plus_label := Label {
                width: Fit,
                height: Fit,
                padding: 0,
                margin: 0,
                flow: Flow.Right { wrap: false },
                draw_text +: {
                    color: mod.widgets.RINX_INK_SECONDARY,
                    text_style: TITLE_TEXT { font_size: (8.5 * mod.widgets.RINX_TEXT_SCALE) }
                }
                text: ""
            }
        }
    }
}

/// Displays an Element-style overlapping member avatar stack (used for message
/// read receipts as well as folded timeline actor summaries).
#[derive(Script, Widget)]
pub struct AvatarRow {
    #[redraw]
    #[live]
    draw_text: DrawText,
    #[deref]
    deref: View,
    #[walk]
    walk: Walk,
    /// When true (e.g. actor avatar stack on folded timeline summaries), render
    /// regardless of the `show_read_receipts` user preference and suppress
    /// read-receipt hover popovers.
    #[live]
    always_show: bool,
    /// Maximum visible overlapping avatars before showing `+N`.
    #[live]
    max_visible: usize,
    /// The template for individual circular halo-ringed avatars.
    #[live]
    avatar_template: Option<LivePtr>,
    #[layout]
    layout: Layout,
    /// Rounded pill template for the `+N` overflow counter.
    #[live]
    plus_template: Option<LivePtr>,
    /// Avatar instances paired with whether their profile/image finished loading.
    #[rust]
    buttons: Vec<(AvatarRef, bool)>,
    #[rust]
    plus_pill: Option<WidgetRef>,
    #[redraw]
    #[area]
    #[rust]
    area: Area,
    /// Read receipts keyed by user id (when used for read receipts).
    #[rust]
    read_receipts: Option<IndexMap<OwnedUserId, Receipt>>,
    /// Ordered actor user IDs (when used for folded state/actor summaries).
    #[rust]
    actor_users: Vec<OwnedUserId>,
    #[rust]
    timeline_kind: Option<TimelineKind>,
}

impl ScriptHook for AvatarRow {
    fn on_after_apply(
        &mut self,
        vm: &mut ScriptVm,
        apply: &Apply,
        scope: &mut Scope,
        _value: ScriptValue,
    ) {
        if !apply.is_script_reapply() {
            return;
        }
        if let Some(template) = self.avatar_template {
            for (avatar_ref, drawn) in &mut self.buttons {
                avatar_ref.script_apply(vm, apply, scope, template);
                *drawn = false;
            }
        }
        let total = self.total_users();
        let cap = self.visible_cap();
        if let Some(template) = self.plus_template
            && let Some(pill) = &mut self.plus_pill
        {
            pill.script_apply(vm, apply, scope, template);
            if total > cap {
                let overflow_text = format!("+{}", total - cap);
                vm.with_cx_mut(|cx| {
                    pill.label(cx, ids!(plus_label))
                        .set_text(cx, &overflow_text);
                });
            }
        }
    }
}

impl AvatarRow {
    #[inline]
    fn visible_cap(&self) -> usize {
        if self.max_visible == 0 {
            MAX_VISIBLE_AVATARS_IN_READ_RECEIPT
        } else {
            self.max_visible
        }
    }

    #[inline]
    fn total_users(&self) -> usize {
        if !self.actor_users.is_empty() {
            self.actor_users.len()
        } else {
            self.read_receipts.as_ref().map_or(0, IndexMap::len)
        }
    }
}

impl Widget for AvatarRow {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        if let Event::Actions(_) = event {
            for (avatar_ref, _) in self.buttons.iter() {
                avatar_ref.handle_event(cx, event, scope);
            }
        }

        if self.always_show {
            return;
        }
        let Some(read_receipts) = &self.read_receipts else {
            return;
        };
        if read_receipts.is_empty() {
            return;
        }
        let uid: WidgetUid = self.widget_uid();
        let widget_rect = self.area.rect(cx);

        let should_hover_in = match event.hits(cx, self.area) {
            Hit::FingerLongPress(_) | Hit::FingerHoverIn(..) => true,
            Hit::FingerUp(fue) if fue.is_over && fue.is_primary_hit() => true,
            Hit::FingerHoverOut(_) => {
                cx.widget_action(uid, RoomScreenTooltipActions::HoverOut);
                false
            }
            _ => false,
        };
        if should_hover_in {
            cx.widget_action(
                uid,
                RoomScreenTooltipActions::HoverInReadReceipt {
                    widget_rect,
                    read_receipts: read_receipts.clone(),
                },
            );
        }
    }

    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        if !self.always_show && !cx.global::<AppPreferencesGlobal>().0.show_read_receipts {
            self.area = Area::Empty;
            return DrawStep::done();
        }
        let total = self.total_users();
        if total == 0 {
            self.area = Area::Empty;
            return DrawStep::done();
        }
        self.update_undrawn_avatars(cx);
        let layout = Layout {
            align: Align { x: 0.0, y: 0.5 },
            ..Layout::default()
        };
        cx.begin_turtle(walk, layout);
        crate::shared::avatar::draw_stacked_avatars(
            cx,
            scope,
            self.buttons.iter().map(|(avatar, _)| avatar),
        );
        let cap = self.visible_cap();
        if total > cap {
            if let Some(pill) = &mut self.plus_pill {
                let _ = pill.draw_all(cx, scope);
            }
        }
        cx.end_turtle_with_area(&mut self.area);
        DrawStep::done()
    }
}

impl AvatarRow {
    /// Populates the avatar stack from a message's read receipts map.
    pub fn set_avatar_row(
        &mut self,
        cx: &mut Cx,
        timeline_kind: &TimelineKind,
        receipts_map: &IndexMap<OwnedUserId, Receipt>,
    ) {
        self.actor_users.clear();
        let cap = self.visible_cap();
        let visible_changed = self.read_receipts.as_ref().is_none_or(|existing| {
            existing.len() != receipts_map.len()
                || !existing
                    .keys()
                    .rev()
                    .take(cap)
                    .eq(receipts_map.keys().rev().take(cap))
        });
        let full_keys_changed = visible_changed
            || self.read_receipts.as_ref().is_none_or(|existing| {
                !existing.keys().eq(receipts_map.keys())
            });
        if visible_changed {
            self.buttons.clear();
            for _ in 0..cmp::min(cap, receipts_map.len()) {
                self.buttons.push((
                    widget_ref_from_live_ptr(cx, self.avatar_template).as_avatar(),
                    false,
                ));
            }
            let pill = widget_ref_from_live_ptr(cx, self.plus_template);
            if receipts_map.len() > cap {
                pill.label(cx, ids!(plus_label))
                    .set_text(cx, &format!("+{}", receipts_map.len() - cap));
            }
            self.plus_pill = Some(pill);
        }
        if full_keys_changed {
            self.read_receipts = Some(receipts_map.clone());
        }
        self.timeline_kind = Some(timeline_kind.clone());
        self.update_undrawn_avatars(cx);
    }

    /// Populates the avatar stack from an ordered list of actor user IDs
    /// (e.g. for Element-style folded room update rows).
    pub fn set_actor_avatars(
        &mut self,
        cx: &mut Cx,
        timeline_kind: &TimelineKind,
        actors: &[OwnedUserId],
    ) {
        self.read_receipts = None;
        let cap = self.visible_cap();
        let visible_changed = self.actor_users.len() != actors.len()
            || !self
                .actor_users
                .iter()
                .take(cap)
                .eq(actors.iter().take(cap));
        let full_changed = visible_changed || self.actor_users.as_slice() != actors;
        if visible_changed {
            self.buttons.clear();
            for _ in 0..cmp::min(cap, actors.len()) {
                self.buttons.push((
                    widget_ref_from_live_ptr(cx, self.avatar_template).as_avatar(),
                    false,
                ));
            }
            let pill = widget_ref_from_live_ptr(cx, self.plus_template);
            if actors.len() > cap {
                pill.label(cx, ids!(plus_label))
                    .set_text(cx, &format!("+{}", actors.len() - cap));
            }
            self.plus_pill = Some(pill);
        }
        if full_changed {
            self.actor_users = actors.to_vec();
        }
        self.timeline_kind = Some(timeline_kind.clone());
        self.update_undrawn_avatars(cx);
    }

    /// Populates avatars whose profile/image has not finished loading yet.
    fn update_undrawn_avatars(&mut self, cx: &mut Cx) {
        let Some(timeline_kind) = self.timeline_kind.as_ref() else {
            return;
        };
        if !self.actor_users.is_empty() {
            for ((avatar_ref, drawn), user_id) in
                self.buttons.iter_mut().zip(self.actor_users.iter())
            {
                if !*drawn {
                    let (_, drawn_status) = avatar_ref.set_avatar_and_get_username(
                        cx,
                        timeline_kind,
                        user_id,
                        None,
                        None,
                        false,
                    );
                    *drawn = drawn_status;
                }
            }
            return;
        }
        let Some(read_receipts) = self.read_receipts.as_ref() else {
            return;
        };
        for ((avatar_ref, drawn), (user_id, _)) in
            self.buttons.iter_mut().zip(read_receipts.iter().rev())
        {
            if !*drawn {
                let (_, drawn_status) = avatar_ref.set_avatar_and_get_username(
                    cx,
                    timeline_kind,
                    user_id,
                    None,
                    None,
                    true,
                );
                *drawn = drawn_status;
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn visible_button_count(&self) -> usize {
        self.buttons.len()
    }
}

impl AvatarRowRef {
    /// Handles hover in action
    pub fn hover_in(&self, actions: &Actions) -> RoomScreenTooltipActions {
        if let Some(item) = actions.find_widget_action(self.widget_uid()) {
            item.cast()
        } else {
            RoomScreenTooltipActions::None
        }
    }
    /// Returns true if the action is a hover out
    pub fn hover_out(&self, actions: &Actions) -> bool {
        if let Some(item) = actions.find_widget_action(self.widget_uid()) {
            matches!(item.cast(), RoomScreenTooltipActions::HoverOut)
        } else {
            false
        }
    }
    /// See [`AvatarRow::set_avatar_row()`].
    pub fn set_avatar_row(
        &mut self,
        cx: &mut Cx,
        timeline_kind: &TimelineKind,
        receipts_map: &IndexMap<OwnedUserId, Receipt>,
    ) {
        if let Some(ref mut inner) = self.borrow_mut() {
            inner.set_avatar_row(cx, timeline_kind, receipts_map);
        }
    }
    /// See [`AvatarRow::set_actor_avatars()`].
    pub fn set_actor_avatars(
        &mut self,
        cx: &mut Cx,
        timeline_kind: &TimelineKind,
        actors: &[OwnedUserId],
    ) {
        if let Some(ref mut inner) = self.borrow_mut() {
            inner.set_actor_avatars(cx, timeline_kind, actors);
        }
    }
}

/// Populates the read receipts avatar stack in a message item.
pub fn populate_read_receipts(
    item: &WidgetRef,
    cx: &mut Cx,
    timeline_kind: &TimelineKind,
    event_tl_item: &EventTimelineItem,
) {
    item.avatar_row(cx, ids!(avatar_row)).set_avatar_row(
        cx,
        timeline_kind,
        event_tl_item.read_receipts(),
    );
}

/// Builds localized tooltip text for a read-receipts avatar stack.
pub fn populate_tooltip(
    cx: &mut Cx,
    read_receipts: IndexMap<OwnedUserId, Receipt>,
    room_id: &OwnedRoomId,
) -> String {
    let mut display_names: Vec<String> = read_receipts
        .iter()
        .rev()
        .take(MAX_VISIBLE_AVATARS_IN_READ_RECEIPT)
        .map(|(user_id, _)| {
            get_user_display_name_for_room(cx, user_id.clone(), Some(room_id), true)
                .into_option()
                .unwrap_or_else(|| user_id.to_string())
        })
        .collect();
    for _ in display_names.len()..read_receipts.len() {
        display_names.push(String::new());
    }
    let names = human_readable_list(&display_names, MAX_VISIBLE_AVATARS_IN_READ_RECEIPT);
    if crate::i18n::language() == crate::i18n::Language::Chinese {
        format!("已读（{}人）：\n{}", read_receipts.len(), names)
    } else {
        format!("Seen by {}:\n{}", read_receipts.len(), names)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn avatar_row_caps_visible_stack_at_four_and_formats_overflow_pill_and_bilingual_tooltip() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut row = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            vm.bx.captured_errors = Some(Vec::new());
            let value = script_eval!(vm, { mod.widgets.AvatarRow {} });
            let row = AvatarRow::script_from_value(vm, value);
            assert!(vm.take_errors().is_empty());
            row
        });

        let room_id: OwnedRoomId = "!receipts:example.org".try_into().unwrap();
        let kind = TimelineKind::MainRoom {
            room_id: room_id.clone(),
        };
        let mut receipts = IndexMap::new();
        for idx in 1..=6 {
            let uid: OwnedUserId = format!("@reader{idx}:example.org").try_into().unwrap();
            let receipt: Receipt = serde_json::from_value(serde_json::json!({})).unwrap();
            receipts.insert(uid, receipt);
        }
        row.set_avatar_row(&mut cx, &kind, &receipts);
        assert_eq!(row.visible_button_count(), 4);
        assert_eq!(
            row.plus_pill
                .as_ref()
                .unwrap()
                .label(&cx, ids!(plus_label))
                .text(),
            "+2"
        );

        let tooltip = populate_tooltip(&mut cx, receipts, &room_id);
        assert!(tooltip.contains('6'), "tooltip should include count: {tooltip}");

        // Replacing an overflow reader (outside the top-4 visible stack) must still
        // update `self.read_receipts` without rebuilding the existing 4 avatar widgets.
        let before_first_uid = row.buttons[0].0.widget_uid();
        let mut updated = IndexMap::new();
        for idx in [7, 2, 3, 4, 5, 6] {
            let uid: OwnedUserId = format!("@reader{idx}:example.org").try_into().unwrap();
            let receipt: Receipt = serde_json::from_value(serde_json::json!({})).unwrap();
            updated.insert(uid, receipt);
        }
        row.set_avatar_row(&mut cx, &kind, &updated);
        assert_eq!(row.buttons[0].0.widget_uid(), before_first_uid);
        let stored_keys: Vec<&str> = row
            .read_receipts
            .as_ref()
            .unwrap()
            .keys()
            .map(|u| u.as_str())
            .collect();
        assert_eq!(stored_keys[0], "@reader7:example.org");
    }
}
