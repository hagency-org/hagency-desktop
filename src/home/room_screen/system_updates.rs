//! Fold only ordinary, reviewable state rows. Message-like events (including
//! undecryptable messages, calls and polls) always retain their normal rows.
use super::*;

pub(super) struct SystemUpdateGroup {
    pub range: Range<usize>,
    pub expanded: bool,
}

pub(super) struct SystemUpdateGroups {
    pub cleared_through: Option<u64>,
    groups: Vec<SystemUpdateGroup>,
    pub skipped: Vec<Range<usize>>,
}

impl SystemUpdateGroups {
    pub(super) fn new(
        cleared_through: Option<u64>,
        items: impl IntoIterator<Item = bool>,
        is_expanded: impl Fn(usize) -> bool,
    ) -> Self {
        let mut skipped = Vec::new();
        let groups = system_update_ranges(items)
            .into_iter()
            .map(|range| {
                let expanded = is_expanded(range.start);
                if !expanded {
                    skipped.push(range.start + 1..range.end);
                }
                SystemUpdateGroup { range, expanded }
            })
            .collect();
        Self { cleared_through, groups, skipped }
    }

    pub(super) fn group_at(&self, index: usize) -> Option<&SystemUpdateGroup> {
        let candidate = self.groups.partition_point(|group| group.range.end <= index);
        self.groups.get(candidate).filter(|group| group.range.contains(&index))
    }
}

fn system_update_ranges(items: impl IntoIterator<Item = bool>) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut start = None;
    let mut end = 0;
    for (index, is_state) in items.into_iter().enumerate() {
        end = index + 1;
        if is_state { start.get_or_insert(index); }
        else if let Some(first) = start.take() { if index - first >= 3 { ranges.push(first..index); } }
    }
    if let Some(first) = start { if end - first >= 3 { ranges.push(first..end); } }
    ranges
}

pub(super) fn is_groupable_system_update(content: &TimelineItemContent) -> bool {
    match content {
        TimelineItemContent::MembershipChange(change) => !(change.change() == Some(timeline::MembershipChange::None)
            && matches!(change.content(), StateEventContentChange::Original {content, ..}
                if content.membership == MembershipState::Join || (content.membership == MembershipState::Leave && content.reason.is_none()))),
        TimelineItemContent::ProfileChange(_) => true,
        TimelineItemContent::OtherState(other) => !matches!(other.content(),
            timeline::AnyOtherStateEventContentChange::PolicyRuleRoom(_)
            | timeline::AnyOtherStateEventContentChange::PolicyRuleServer(_)
            | timeline::AnyOtherStateEventContentChange::PolicyRuleUser(_)
            | timeline::AnyOtherStateEventContentChange::RoomServerAcl(_)
            | timeline::AnyOtherStateEventContentChange::SpaceChild(_)
            | timeline::AnyOtherStateEventContentChange::SpaceParent(_)
            | timeline::AnyOtherStateEventContentChange::_Custom {..}),
        _ => false,
    }
}

#[cfg(any(test, feature = "onboarding-test-support"))]
pub(super) fn present_system_update_group(cx: &mut Cx, item: &WidgetRef, group: Option<(usize, bool)>) {
    present_system_update_group_with_label(cx, item, group, None);
}

pub(super) fn present_system_update_group_with_label(
    cx: &mut Cx,
    item: &WidgetRef,
    group: Option<(usize, bool)>,
    summary_label: Option<&str>,
) {
    let toggle = item.button(cx, ids!(system_updates));
    let show_toggle = group.is_some();
    if toggle.visible() != show_toggle {
        toggle.set_visible(cx, show_toggle);
    }
    let body = item.view(cx, ids!(body));
    let show_body = group.is_none_or(|(_, open)| open);
    if body.visible() != show_body {
        body.set_visible(cx, show_body);
    }
    if let Some((count, open)) = group {
        let fallback;
        let label = match summary_label {
            Some(text) => text,
            None => {
                fallback = crate::i18n::format(
                    if open { "Hide {count} room updates" } else { "Show {count} room updates" },
                    &[("count", count.to_string())],
                );
                &fallback
            }
        };
        if toggle.text() != label {
            toggle.set_text(cx, label);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::jump_to_bottom_button::JumpToBottomButtonWidgetRefExt;
    use makepad_widgets::{
        makepad_draw::cx_2d::TextRun,
        ui_checks::UiCheckTarget,
    };

    fn register_widgets_for_layout_test(
        vm: &mut ScriptVm,
        selection: crate::theme::Selection,
        text_scale: f32,
    ) {
        desktop_style::install(vm, selection.stylesheet(desktop_style::DesktopStyle::Macos));
        makepad_widgets::theme_mod(vm);
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        crate::apple_fonts::install_over_theme_builds(vm);
        makepad_widgets::widgets_mod(vm);
        desktop_style::apply_widgets(vm);
        vm.bx.captured_errors = Some(Vec::new());
        crate::app::register_widgets(vm);
        if (text_scale - 1.0).abs() > 1e-3 {
            script_eval!(vm, {
                mod.widgets.RINX_TEXT_SCALE = #(text_scale)
                mod.widgets.RINX_BODY_SIZE = #(11.0 * text_scale)
                mod.widgets.RINX_META_SIZE = #(9.5 * text_scale)
                mod.widgets.RINX_CONTROL_HEIGHT = #(44.0_f32.max(24.0 * text_scale + 20.0))
            });
            crate::theme::reapply_controls(vm);
            crate::shared::styles::script_mod(vm);
            crate::shared::icon_button::script_mod(vm);
            crate::home::room_read_receipt::script_mod(vm);
            crate::home::room_screen::script_mod(vm);
        }
        let errors = vm.take_errors();
        assert!(errors.is_empty(), "timeline layout test registration errors: {errors:?}");
    }

    fn draw_in_pane(cx: &mut Cx, root: &WidgetRef, pane: DVec2) -> Vec<TextRun> {
        let mut target = UiCheckTarget::new(cx);
        let _ = target.draw(cx, root, pane);
        target.draw(cx, root, pane)
    }

    fn text_run_for(cx: &Cx, runs: &[TextRun], widget: &WidgetRef) -> TextRun {
        let uid = widget.widget_uid().0;
        *runs
            .iter()
            .find(|run| run.owner == uid && run.area.is_valid(cx))
            .or_else(|| runs.iter().find(|run| run.owner == uid))
            .unwrap_or_else(|| panic!("expected a drawn TextRun for widget {uid}"))
    }

    #[test]
    fn folding_keeps_original_indices_and_never_crosses_messages_or_virtual_rows() {
        // false: messages, errors, date/read markers, already-cleared or non-reviewable events.
        assert_eq!(system_update_ranges([false,true,true,true,true,false,true,true,false,true,true,true]), vec![1..5,9..12]);
        assert!(system_update_ranges([true,true,false,true,true]).is_empty());
        assert_eq!(system_update_ranges(std::iter::repeat_n(true,16).chain([false,false])), vec![0..16]);
    }
    #[test]
    fn lookup_preserves_expanded_and_collapsed_group_boundaries() {
        let groups = SystemUpdateGroups::new(
            Some(500),
            [false, true, true, true, false, true, true, true],
            |start| start == 5,
        );
        assert_eq!(groups.skipped, vec![2..4]);
        assert_eq!(groups.group_at(1).unwrap().range, 1..4);
        assert!(!groups.group_at(3).unwrap().expanded);
        assert!(groups.group_at(4).is_none());
        assert!(groups.group_at(7).unwrap().expanded);
        assert!(groups.group_at(8).is_none());
    }

    #[test]
    fn collapsed_and_expanded_rows_keep_original_event_body_available() {
        let mut cx = Cx::new(Box::new(|_,_|{}));
        let item = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            vm.bx.captured_errors = Some(Vec::new());
            let v = script_eval!(vm, {mod.widgets.SmallStateEvent {}});
            let item = WidgetRef::script_from_value(vm,v);
            assert!(vm.take_errors().is_empty());
            item
        });
        item.label(&mut cx,ids!(content)).set_text(&mut cx,"Original membership event");
        present_system_update_group(&mut cx,&item,Some((16,false)));
        assert!(!item.view(&mut cx,ids!(body)).visible());
        assert!(item.button(&mut cx,ids!(system_updates)).visible());
        present_system_update_group(&mut cx,&item,Some((16,true)));
        assert!(item.view(&mut cx,ids!(body)).visible());
        assert_eq!(item.label(&mut cx,ids!(content)).text(),"Original membership event");
        present_system_update_group(&mut cx,&item,None);
        assert!(item.view(&mut cx,ids!(body)).visible());
        assert!(!item.button(&mut cx,ids!(system_updates)).visible());
    }

    #[test]
    fn system_updates_pill_wraps_within_symmetric_bounds_across_narrow_widths_and_scales() {
        let pane_width = 360.0;
        let pane = DVec2 { x: pane_width, y: 600.0 };
        let collapsed_label = "\u{25B8} \u{5C55}\u{5F00} 8 \u{6761}\u{4F1A}\u{8BDD}\u{66F4}\u{65B0} (1 \u{4EBA}\u{52A0}\u{5165}, 7 \u{9879}\u{8BBE}\u{7F6E}\u{53D8}\u{66F4})";
        let expanded_label = "\u{25BE} \u{6536}\u{8D77} 8 \u{6761}\u{4F1A}\u{8BDD}\u{66F4}\u{65B0}";

        for (template_name, expected_margin) in [("SmallStateEvent", 12.0), ("MobileStateEvent", 16.0)] {
            for text_scale in [1.0_f32, 1.5_f32] {
                let mut cx = Cx::new(Box::new(|_, _| {}));
                cx.init_cx_os();
                let root = cx.with_vm(|vm| {
                    register_widgets_for_layout_test(vm, crate::theme::Selection::default(), text_scale);
                    vm.bx.captured_errors = Some(Vec::new());
                    let value = match template_name {
                        "SmallStateEvent" => script_eval!(vm, {
                            use mod.prelude.widgets.*
                            use mod.widgets.*
                            View {
                                width: Fill height: Fill flow: Down
                                row := mod.widgets.SmallStateEvent {}
                            }
                        }),
                        "MobileStateEvent" => script_eval!(vm, {
                            use mod.prelude.widgets.*
                            use mod.widgets.*
                            View {
                                width: Fill height: Fill flow: Down
                                row := mod.widgets.MobileStateEvent {}
                            }
                        }),
                        _ => unreachable!(),
                    };
                    let root = WidgetRef::script_from_value(vm, value);
                    let errors = vm.take_errors();
                    assert!(errors.is_empty(), "{template_name} scale={text_scale} errors: {errors:?}");
                    root
                });

                let row = root.widget(&cx, ids!(row));
                row.label(&mut cx, ids!(content)).set_text(&mut cx, "Original membership event");
                present_system_update_group_with_label(
                    &mut cx,
                    &row,
                    Some((8, false)),
                    Some(collapsed_label),
                );
                let runs = draw_in_pane(&mut cx, &root, pane);

                let pill_btn = row.button(&cx, ids!(system_updates));
                let pill_widget = row.widget(&cx, ids!(system_updates));
                let pill_rect = pill_btn.area().rect(&cx);
                let left_margin = pill_rect.pos.x;
                let right_margin = pane_width - (pill_rect.pos.x + pill_rect.size.x);
                assert!(
                    (left_margin - right_margin).abs() <= 0.5,
                    "{template_name} scale={text_scale}: pill left/right margins must be symmetric \
                     (left={left_margin:.2}, right={right_margin:.2}, rect={pill_rect:?})"
                );
                assert!(
                    (left_margin - expected_margin).abs() <= 0.5,
                    "{template_name} scale={text_scale}: expected {expected_margin}pt side margin, \
                     got {left_margin:.2} (rect={pill_rect:?})"
                );
                assert!(
                    pill_rect.size.y >= 35.5,
                    "{template_name} scale={text_scale}: pill height must meet minimum tap target ({pill_rect:?})"
                );

                let run = text_run_for(&cx, &runs, &pill_widget);
                assert!(
                    !run.truncated,
                    "{template_name} scale={text_scale}: wrapped pill summary must not truncate"
                );
                assert!(
                    run.area.is_valid(&cx),
                    "{template_name} scale={text_scale}: expected valid glyph area"
                );
                let glyph_union = run.area.rect_union(&cx);
                assert!(
                    glyph_union.size.x > 0.0 && glyph_union.size.y > 0.0,
                    "{template_name} scale={text_scale}: empty glyph bounds {glyph_union:?}"
                );
                assert!(
                    glyph_union.pos.x >= pill_rect.pos.x + 4.0
                        && glyph_union.pos.x + glyph_union.size.x
                            <= pill_rect.pos.x + pill_rect.size.x - 4.0,
                    "{template_name} scale={text_scale}: text overflows pill horizontally \
                     (glyphs={glyph_union:?}, pill={pill_rect:?})"
                );
                assert!(
                    glyph_union.pos.y >= pill_rect.pos.y + 1.0
                        && glyph_union.pos.y + glyph_union.size.y
                            <= pill_rect.pos.y + pill_rect.size.y - 1.0,
                    "{template_name} scale={text_scale}: text overflows pill vertically \
                     (glyphs={glyph_union:?}, pill={pill_rect:?})"
                );
                assert!(
                    run.rect.pos.x >= pill_rect.pos.x
                        && run.rect.pos.x + run.rect.size.x
                            <= pill_rect.pos.x + pill_rect.size.x + 0.5
                        && run.rect.pos.y >= pill_rect.pos.y
                        && run.rect.pos.y + run.rect.size.y
                            <= pill_rect.pos.y + pill_rect.size.y + 0.5,
                    "{template_name} scale={text_scale}: laid-out text run exceeds pill bounds \
                     (run={:?}, pill={pill_rect:?})",
                    run.rect
                );

                // Verify clicking the pill still emits a standard ButtonAction::Clicked
                // and toggles the folded event body cleanly.
                let uid = pill_btn.widget_uid();
                let actions = cx.capture_actions(|cx| {
                    cx.widget_action(uid, ButtonAction::Clicked(KeyModifiers::default()));
                });
                assert!(
                    pill_btn.clicked(&actions),
                    "{template_name} scale={text_scale}: system_updates must remain clickable via ButtonRef"
                );
                present_system_update_group_with_label(
                    &mut cx,
                    &row,
                    Some((8, true)),
                    Some(expanded_label),
                );
                assert!(row.view(&cx, ids!(body)).visible());
                assert_eq!(pill_btn.text(), expanded_label);
                present_system_update_group_with_label(
                    &mut cx,
                    &row,
                    Some((8, false)),
                    Some(collapsed_label),
                );
                assert!(!row.view(&cx, ids!(body)).visible());
            }
        }
    }

    #[test]
    fn mobile_state_event_stacks_read_receipts_below_centered_content_without_squeezing() {
        let pane = DVec2 { x: 360.0, y: 600.0 };
        let mut cx = Cx::new(Box::new(|_, _| {}));
        cx.init_cx_os();
        let root = cx.with_vm(|vm| {
            register_widgets_for_layout_test(vm, crate::theme::Selection::default(), 1.0);
            vm.bx.captured_errors = Some(Vec::new());
            let value = script_eval!(vm, {
                use mod.prelude.widgets.*
                use mod.widgets.*
                View {
                    width: Fill height: Fill flow: Down
                    row := mod.widgets.MobileStateEvent {}
                }
            });
            let root = WidgetRef::script_from_value(vm, value);
            let errors = vm.take_errors();
            assert!(errors.is_empty(), "MobileStateEvent errors: {errors:?}");
            root
        });

        let row = root.widget(&cx, ids!(row));
        row.label(&mut cx, ids!(content)).set_text(
            &mut cx,
            "Tyrese: \u{65E0}\u{6CD5}\u{89E3}\u{5BC6}\u{FF1A}\u{65E0}\u{6CD5}\u{8BFB}\u{53D6}\u{5386}\u{53F2}\u{6D88}\u{606F}\u{FF0C}\u{8BF7}\u{5148}\u{9A8C}\u{8BC1}\u{6B64}\u{8BBE}\u{5907}\u{3002}",
        );

        let _ = draw_in_pane(&mut cx, &root, pane);
        let content_without = row.label(&cx, ids!(content)).area().rect(&cx);
        assert!(content_without.size.x > 0.0 && content_without.size.y > 0.0);

        let mut receipts = indexmap::IndexMap::new();
        let user_id: OwnedUserId = "@reader:example.org".try_into().unwrap();
        let receipt: Receipt = serde_json::from_value(serde_json::json!({})).unwrap();
        receipts.insert(user_id, receipt);
        let room_id: OwnedRoomId = "!state-row:example.org".try_into().unwrap();
        let kind = TimelineKind::MainRoom { room_id };
        row.avatar_row(&cx, ids!(avatar_row)).set_avatar_row(&mut cx, &kind, &receipts);

        let _ = draw_in_pane(&mut cx, &root, pane);
        let content_with = row.label(&cx, ids!(content)).area().rect(&cx);
        let receipt_rect = row.avatar_row(&cx, ids!(avatar_row)).area().rect(&cx);

        assert!(
            (content_with.size.x - content_without.size.x).abs() <= 0.5
                && (content_with.pos.x - content_without.pos.x).abs() <= 0.5,
            "read receipts must not squeeze or shift MobileStateEvent content \
             (without={content_without:?}, with={content_with:?})"
        );
        assert!(
            receipt_rect.size.x > 0.0 && receipt_rect.size.y > 0.0,
            "expected visible read receipt row, got {receipt_rect:?}"
        );
        assert!(
            receipt_rect.pos.y >= content_with.pos.y + content_with.size.y - 0.5,
            "read receipt must stack below centered notice text instead of beside it \
             (content={content_with:?}, receipt={receipt_rect:?})"
        );
    }

    #[test]
    fn jump_to_bottom_button_renders_elevated_disc_in_light_and_dark_themes() {
        let pane = DVec2 { x: 360.0, y: 600.0 };
        for appearance in [crate::theme::Appearance::Light, crate::theme::Appearance::Dark] {
            let mut cx = Cx::new(Box::new(|_, _| {}));
            cx.init_cx_os();
            let selection = crate::theme::Selection {
                appearance,
                accent: crate::theme::Accent::default(),
            };
            let root = cx.with_vm(|vm| {
                register_widgets_for_layout_test(vm, selection, 1.0);
                vm.bx.captured_errors = Some(Vec::new());
                let value = script_eval!(vm, {
                    use mod.prelude.widgets.*
                    use mod.widgets.*
                    View {
                        width: Fill height: Fill flow: Overlay
                        jump := mod.widgets.JumpToBottomButton {}
                    }
                });
                let root = WidgetRef::script_from_value(vm, value);
                let errors = vm.take_errors();
                assert!(errors.is_empty(), "JumpToBottomButton {appearance:?} errors: {errors:?}");
                root
            });

            let jump = root.jump_to_bottom_button(&cx, ids!(jump));
            jump.update_visibility(&mut cx, false);
            let _ = draw_in_pane(&mut cx, &root, pane);
            let inner = root.button(&cx, ids!(jump.inner_button));
            let rect = inner.area().rect(&cx);
            assert!(
                rect.size.x >= 44.0 && rect.size.y >= 44.0,
                "JumpToBottomButton ({appearance:?}) inner button must draw a full circular target: {rect:?}"
            );
            assert!(
                rect.pos.x + rect.size.x <= pane.x + 0.5 && rect.pos.y + rect.size.y <= pane.y + 0.5,
                "JumpToBottomButton ({appearance:?}) must remain inside viewport: {rect:?}"
            );
        }
    }
}

#[cfg(test)]
mod native_routing_tests {
    use super::*;
    #[test]
    fn room_lookup_reaches_timeline_beside_detached_status_and_recovers_an_empty_cache() {
        let mut cx = Cx::new(Box::new(|_,_|{}));
        let root = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);crate::app::register_widgets(vm);
            vm.bx.captured_errors=Some(Vec::new());
            let value=script_eval!(vm,{mod.widgets.RoomScreen {}});
            let root=WidgetRef::script_from_value(vm,value);
            assert!(vm.take_errors().is_empty());root
        });
        let mut screen=root.borrow_mut::<RoomScreen>().unwrap();
        let mut stale=screen.cached_widget_refs(&mut cx);
        assert!(!stale.portal_list.is_empty(), "detached status must not exclude the main room view from widget lookup");
        assert!(!stale.loading_pane.is_empty());
        assert!(!stale.user_profile_sliding_pane.is_empty());
        assert!(!stale.room_input_popup_menu.is_empty());
        let expected=stale.portal_list.widget_uid();
        stale.portal_list=WidgetRef::empty().as_portal_list();
        screen.cached_refs=Some(stale);
        assert_eq!(screen.cached_widget_refs(&mut cx).portal_list.widget_uid(),expected);
    }
}
