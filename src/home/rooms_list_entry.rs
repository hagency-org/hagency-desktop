use crate::theme::Snapshot as ThemeSnapshot;
use std::borrow::Cow;
use makepad_widgets::*;
use makepad_widgets::event::TouchState;
use matrix_sdk::ruma::{OwnedRoomId, RoomId};

use crate::{
    room::FetchedRoomAvatar,
    shared::{
        avatar::AvatarWidgetExt, context_menu::ContextMenuClosed,
        hover_highlight::handle_hover_hit,
        unread_badge::{UnreadBadgeRef, UnreadBadgeWidgetExt as _},
    },
    utils::{self, relative_format}
};

use super::rooms_list::{InvitedRoomInfo, InviterInfo, JoinedRoomInfo};
use super::back_swipe::BackSwipe;

#[derive(Default, Debug)]
pub(crate) struct RowTimes {
    desktop: Cow<'static, str>,
    mobile: String,
}
impl RowTimes {
    pub(crate) fn new(timestamp: ruma::MilliSecondsSinceUnixEpoch) -> Self {
        let mobile = utils::unix_time_millis_to_datetime(timestamp).map(|dt| {
            let today = chrono::Local::now().date_naive();
            let date = dt.date_naive();
            if date == today { dt.format("%H:%M").to_string() }
            else if Some(date) == today.pred_opt() { crate::i18n::tr("Yesterday").to_owned() }
            else if (0..7).contains(&today.signed_duration_since(date).num_days()) { crate::i18n::tr(&dt.format("%a").to_string()).to_owned() }
            else { dt.format("%m/%d/%y").to_string() }
        }).unwrap_or_default();
        Self { desktop: relative_format(timestamp).unwrap_or_default(), mobile }
    }
}

/// Converts an HTML room preview snippet into a clean single-line plain-text
/// string in a single pass: strips HTML tags, preserves word spacing across
/// block/break tags, decodes common named and numeric HTML entities, and
/// collapses runs of whitespace/newlines into single spaces.
pub(crate) fn html_preview_to_plain_single_line(input: &str) -> String {
    fn push_space(out: &mut String, pending_space: &mut bool) {
        if !out.is_empty() {
            *pending_space = true;
        }
    }

    fn flush_char(out: &mut String, pending_space: &mut bool, ch: char) {
        if ch.is_whitespace() || ch == '\u{00A0}' {
            push_space(out, pending_space);
            return;
        }
        if *pending_space {
            out.push(' ');
            *pending_space = false;
        }
        out.push(ch);
    }

    let mut out = String::with_capacity(input.len());
    let mut pending_space = false;
    let bytes = input.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        let b = bytes[i];
        if b == b'<' {
            let after_lt = &input[i + 1..];
            if let Some(comment_rest) = after_lt.strip_prefix("!--") {
                if let Some(end) = comment_rest.find("-->") {
                    i += 4 + end + 3;
                    continue;
                }
            }
            let starts_tag = after_lt
                .as_bytes()
                .first()
                .is_some_and(|&c| c.is_ascii_alphabetic() || c == b'/' || c == b'!' || c == b'?');
            if starts_tag && let Some(gt) = after_lt.find('>') {
                let tag_inner = after_lt[..gt].trim();
                let tag_body = tag_inner.strip_prefix('/').unwrap_or(tag_inner).trim_start();
                let name_end = tag_body
                    .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
                    .unwrap_or(tag_body.len());
                let tag_name = &tag_body[..name_end];
                if tag_name.eq_ignore_ascii_case("br")
                    || tag_name.eq_ignore_ascii_case("p")
                    || tag_name.eq_ignore_ascii_case("div")
                    || tag_name.eq_ignore_ascii_case("li")
                    || tag_name.eq_ignore_ascii_case("tr")
                    || tag_name.eq_ignore_ascii_case("td")
                    || tag_name.eq_ignore_ascii_case("th")
                    || tag_name.eq_ignore_ascii_case("blockquote")
                    || tag_name.eq_ignore_ascii_case("pre")
                    || tag_name.eq_ignore_ascii_case("hr")
                    || (tag_name.len() == 2
                        && tag_name.as_bytes()[0].eq_ignore_ascii_case(&b'h')
                        && matches!(tag_name.as_bytes()[1], b'1'..=b'6'))
                {
                    push_space(&mut out, &mut pending_space);
                }
                i += 1 + gt + 1;
                continue;
            }
        } else if b == b'&'
            && let Some(semi_rel) = bytes[i + 1..].iter().take(16).position(|&c| c == b';')
        {
            let entity = &input[i + 1..i + 1 + semi_rel];
            let decoded = match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                    u32::from_str_radix(&entity[2..], 16).ok().and_then(char::from_u32)
                }
                _ if entity.starts_with('#') => {
                    entity[1..].parse::<u32>().ok().and_then(char::from_u32)
                }
                _ => None,
            };
            if let Some(ch) = decoded {
                flush_char(&mut out, &mut pending_space, ch);
                i += semi_rel + 2;
                continue;
            }
        }

        let ch = input[i..].chars().next().unwrap();
        flush_char(&mut out, &mut pending_space, ch);
        i += ch.len_utf8();
    }

    out
}

/// Formats the compact Space tag pill text shown on a room row:
/// - `[]` -> `None`
/// - `["Hagency Community"]` -> `Some("Hagency Community")`
/// - `["Hagency Community", "Design", "Eng"]` -> `Some("Hagency Community +2")`
pub(crate) fn format_space_tag_label(spaces: &[String]) -> Option<String> {
    let first = spaces.first()?.trim();
    if first.is_empty() {
        return None;
    }
    if spaces.len() > 1 {
        Some(format!("{first} +{}", spaces.len() - 1))
    } else {
        Some(first.to_owned())
    }
}

/// Formats the hover tooltip for a desktop room entry, including all parent Spaces
/// when the room name/tag is truncated or the room belongs to multiple Spaces.
pub(crate) fn format_entry_tooltip(
    room_name: &str,
    spaces: &[String],
    name_truncated: bool,
    space_truncated: bool,
) -> Option<String> {
    if room_name.is_empty() {
        return None;
    }
    if !spaces.is_empty() && (name_truncated || space_truncated || spaces.len() > 1) {
        let heading = crate::i18n::tr(if spaces.len() > 1 { "Spaces" } else { "Space" });
        return Some(format!("{room_name}\n{heading}: {}", spaces.join(", ")));
    }
    if name_truncated {
        return Some(room_name.to_owned());
    }
    None
}

#[test]
fn prepared_times_match_the_desktop_and_mobile_formats() {
    let timestamp = ruma::MilliSecondsSinceUnixEpoch::now();
    let times = RowTimes::new(timestamp);
    assert_eq!(times.desktop, relative_format(timestamp).unwrap());
    assert_eq!(times.mobile, utils::unix_time_millis_to_datetime(timestamp).unwrap().format("%H:%M").to_string());
}

#[cfg(test)]
mod avatar_reuse_tests {
    use super::*;

    #[test]
    fn recycled_and_renamed_rooms_do_not_reuse_another_initial_or_hide_mosaics() {
        use crate::{room::RoomAvatarMember, shared::avatar::AvatarImage};
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut row = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            let value = script_eval!(vm, {mod.widgets.MobileRoomsListEntry {}});
            RoomsListEntryContent::script_from_value(vm, value)
        });
        let name = |id, name: &str| utils::RoomNameId::new(
            matrix_sdk::RoomDisplayName::Named(name.into()), id,
        );
        let a = name(ruma::room_id!("!a:test").to_owned(), "Alpha");
        let b = name(ruma::room_id!("!b:test").to_owned(), "Beta");
        let bad_image = FetchedRoomAvatar::Image(AvatarImage::from(("mxc://test/invalid-avatar", &b"invalid image"[..])));
        row.draw_common(&mut cx, &FetchedRoomAvatar::Text("Alpha".into()), &a, false);
        for room in [&b, &name(b.room_id().clone(), "Gamma")] {
            row.draw_common(&mut cx, &bad_image, room, false);
            let avatar = row.view.avatar(&cx, ids!(avatar));
            assert_eq!(avatar.label(&cx, ids!(text_view.text)).text(), &room.to_string()[..1]);
            assert!(avatar.view(&cx, ids!(text_view)).visible());
            assert!(!avatar.view(&cx, ids!(members_view)).visible());
        }
        let mosaic = FetchedRoomAvatar::Members(vec![RoomAvatarMember {
            user_id: ruma::user_id!("@alice:test").to_owned(), display_name: Some("Alice".into()), avatar_url: None,
        }]);
        row.draw_common(&mut cx, &mosaic, &a, false);
        assert!(row.view.avatar(&cx, ids!(avatar)).view(&cx, ids!(members_view)).visible());
        row.draw_common(&mut cx, &bad_image, &b, false);
        assert_eq!(row.view.avatar(&cx, ids!(avatar)).label(&cx, ids!(text_view.text)).text(), "B");
        assert!(!row.view.avatar(&cx, ids!(avatar)).view(&cx, ids!(members_view)).visible());
    }

    #[test]
    fn space_tag_label_and_tooltip_format_single_and_multi_space_rooms() {
        assert_eq!(format_space_tag_label(&[]), None);
        assert_eq!(
            format_space_tag_label(&["Hagency Community".into()]),
            Some("Hagency Community".into())
        );
        assert_eq!(
            format_space_tag_label(&[
                "Hagency Community".into(),
                "Design".into(),
                "Core".into(),
            ]),
            Some("Hagency Community +2".into())
        );
        assert_eq!(
            format_entry_tooltip("general", &[], false, false),
            None
        );
        assert_eq!(
            format_entry_tooltip("general", &[], true, false),
            Some("general".into())
        );
        assert_eq!(
            format_entry_tooltip("general", &["Hagency Community".into()], false, false),
            None
        );
        let multi = format_entry_tooltip(
            "general",
            &["Hagency Community".into(), "Design".into()],
            false,
            false,
        )
        .expect("multi-space rooms always expose full Spaces list in tooltip");
        assert!(multi.contains("general"));
        assert!(multi.contains("Hagency Community, Design"));
        let trunc = format_entry_tooltip("general", &["Very Long Space Name".into()], false, true)
            .expect("truncated space pill shows tooltip");
        assert!(trunc.contains("Very Long Space Name"));
    }

    #[test]
    fn desktop_and_mobile_entries_render_space_tag_without_clipping_at_narrow_and_regular_widths() {
        use makepad_widgets::makepad_draw::cx_draw::CxDraw;
        use matrix_sdk::ruma::events::tag::Tags;

        let make_room = |id: &str, name: &str, spaces: Vec<String>, selected: bool| JoinedRoomInfo {
            user_power_levels: None,
            notification_mode: None,
            room_name_id: utils::RoomNameId::new(
                matrix_sdk::RoomDisplayName::Named(name.into()),
                OwnedRoomId::try_from(id).unwrap(),
            ),
            num_unread_messages: 5,
            num_unread_mentions: 1,
            is_marked_unread: false,
            canonical_alias: None,
            alt_aliases: Vec::new(),
            tags: Tags::new(),
            latest: Some(super::super::rooms_list::LatestEventPreview {
                text: "Alice: Let's ship the space tags update today!".into(),
                direct_text: None,
                sender: None,
                timestamp: ruma::MilliSecondsSinceUnixEpoch::now(),
            }),
            times: RowTimes::new(ruma::MilliSecondsSinceUnixEpoch::now()),
            room_avatar: FetchedRoomAvatar::Text(name.into()),
            has_been_shown: true,
            is_selected: selected,
            is_direct: false,
            is_tombstoned: false,
            parent_space_names: spaces,
        };

        let draw_entry = |cx: &mut Cx, entry: &mut RoomsListEntry, room: &JoinedRoomInfo, width: f64| {
            cx.redraw_all();
            let pass = DrawPass::new(cx);
            pass.set_size(cx, dvec2(width, 200.0));
            let mut list = DrawList2d::new(cx);
            let overlay = Overlay { draw_list: DrawList::new(cx) };
            let event = DrawEvent { redraw_all: true, ..DrawEvent::default() };
            let mut draw = CxDraw::new(cx, &event);
            let mut cx2d = Cx2d::new(&mut draw);
            cx2d.begin_pass(&pass, None);
            list.begin_always(&mut cx2d);
            overlay.begin(&mut cx2d);
            cx2d.begin_root_turtle(dvec2(width, 200.0), Layout::flow_down());
            entry.draw_walk_all(&mut cx2d, &mut Scope::with_props(room), Walk::new(Size::Fixed(width), Size::fit()));
            overlay.end(&mut cx2d);
            cx2d.end_pass_sized_turtle();
            list.end(&mut cx2d);
            cx2d.end_pass(&pass);
        };

        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut entry = cx.with_vm(|vm| {
            crate::theme::tests::install(vm, crate::theme::Selection::default());
            crate::app::register_widgets(vm);
            vm.bx.captured_errors = Some(Vec::new());
            let value = script_eval!(vm, { mod.widgets.RoomsListEntry {} });
            let entry = RoomsListEntry::script_from_value(vm, value);
            assert!(vm.take_errors().is_empty(), "RoomsListEntry DSL evaluates cleanly");
            entry
        });

        let tagged_room = make_room(
            "!general:test",
            "general",
            vec![
                "Hagency Community · Very Long Platform Workspace".into(),
                "Engineering".into(),
            ],
            true,
        );
        let standalone_room = make_room("!solo:test", "standalone", Vec::new(), false);

        for width in [260.0, 360.0] {
            draw_entry(&mut cx, &mut entry, &tagged_room, width);
            let row_rect = entry.view.area().rect(&cx);
            let room_name = entry.view.label(&cx, ids!(FullPreview.top.room_name));
            let tag = entry.view.view(&cx, ids!(FullPreview.space_tag));
            let tag_label = entry.view.label(&cx, ids!(FullPreview.space_tag.space_tag_label));
            let timestamp = entry.view.label(&cx, ids!(FullPreview.top.timestamp));
            let preview = entry.view.view(&cx, ids!(FullPreview.bottom.preview));
            let badge = entry.view.unread_badge(&cx, ids!(FullPreview.bottom.unread_badge));
            assert!(tag.visible(), "space tag visible at width={width}");
            assert_eq!(
                tag_label.text(),
                "Hagency Community · Very Long Platform Workspace +1"
            );
            let name_rect = room_name.area().rect(&cx);
            let tag_rect = tag.area().rect(&cx);
            let ts_rect = timestamp.area().rect(&cx);
            let preview_rect = preview.area().rect(&cx);
            let badge_rect = badge.area().rect(&cx);
            assert!(
                ts_rect.pos.x + ts_rect.size.x <= width + 0.5,
                "timestamp must not be pushed outside width={width}: {ts_rect:?}"
            );
            assert!(
                tag_rect.pos.y >= name_rect.pos.y + name_rect.size.y + 4.0,
                "space tag must leave clear vertical gap below room name at width={width}: name={name_rect:?} tag={tag_rect:?}"
            );
            assert!(
                tag_rect.size.x > 0.0 && tag_rect.pos.x + tag_rect.size.x <= width + 0.5,
                "space tag must fit within width={width}: {tag_rect:?}"
            );
            assert!(
                preview_rect.pos.y >= tag_rect.pos.y + tag_rect.size.y - 1.0,
                "message preview must sit below space tag without overlap: tag={tag_rect:?} preview={preview_rect:?}"
            );
            assert!(
                preview_rect.pos.y + preview_rect.size.y <= row_rect.pos.y + row_rect.size.y + 0.5,
                "message preview must not clip past row bottom: preview={preview_rect:?} row={row_rect:?}"
            );
            assert!(
                badge_rect.pos.x + badge_rect.size.x <= width + 0.5,
                "unread badge must stay inside width={width}: {badge_rect:?}"
            );

            // Recycling the same widget for a standalone room hides the space tag cleanly.
            draw_entry(&mut cx, &mut entry, &standalone_room, width);
            assert!(!entry.view.view(&cx, ids!(FullPreview.space_tag)).visible());
        }

        // Mobile entry also shows and hides the Space tag pill without overflowing 375px width.
        let mut mobile = cx.with_vm(|vm| {
            let value = script_eval!(vm, { mod.widgets.MobileRoomsListEntry {} });
            RoomsListEntryContent::script_from_value(vm, value)
        });
        cx.redraw_all();
        let pass = DrawPass::new(&mut cx);
        pass.set_size(&mut cx, dvec2(375.0, 200.0));
        let mut list = DrawList2d::new(&mut cx);
        let overlay = Overlay { draw_list: DrawList::new(&mut cx) };
        let event = DrawEvent { redraw_all: true, ..DrawEvent::default() };
        {
            let mut draw = CxDraw::new(&mut cx, &event);
            let mut cx2d = Cx2d::new(&mut draw);
            cx2d.begin_pass(&pass, None);
            list.begin_always(&mut cx2d);
            overlay.begin(&mut cx2d);
            cx2d.begin_root_turtle(dvec2(375.0, 200.0), Layout::flow_down());
            mobile.draw_walk_all(&mut cx2d, &mut Scope::with_props(&tagged_room), Walk::new(Size::Fixed(375.0), Size::fit()));
            overlay.end(&mut cx2d);
            cx2d.end_pass_sized_turtle();
            list.end(&mut cx2d);
            cx2d.end_pass(&pass);
        }
        let mobile_name_rect = mobile.view.label(&cx, ids!(room_name)).area().rect(&cx);
        let mobile_tag = mobile.view.view(&cx, ids!(space_tag));
        assert!(mobile_tag.visible());
        let mobile_tag_rect = mobile_tag.area().rect(&cx);
        assert!(
            mobile_tag_rect.pos.y >= mobile_name_rect.pos.y + mobile_name_rect.size.y + 4.0,
            "mobile space tag must leave clear vertical gap below room name: name={mobile_name_rect:?} tag={mobile_tag_rect:?}"
        );
        assert!(mobile_tag_rect.size.x > 0.0 && mobile_tag_rect.pos.x + mobile_tag_rect.size.x <= 375.0);
        mobile.draw_joined_room(&mut cx, &standalone_room);
        assert!(!mobile.view.view(&cx, ids!(space_tag)).visible());
    }

    #[test]
    fn html_preview_to_plain_single_line_strips_tags_decodes_entities_and_collapses_whitespace() {
        assert_eq!(
            html_preview_to_plain_single_line("<b>Alice</b>: Hello<br/>world"),
            "Alice: Hello world"
        );
        assert_eq!(
            html_preview_to_plain_single_line("<p>First line</p><p>Second\n\t  line</p>"),
            "First line Second line"
        );
        assert_eq!(
            html_preview_to_plain_single_line(
                "a &amp; b &lt; c &gt; d &quot;e&quot; &#39;f&#x27;&nbsp;g"
            ),
            "a & b < c > d \"e\" 'f' g"
        );
        assert_eq!(
            html_preview_to_plain_single_line(
                "<ul><li>One</li><li>Two</li></ul><!-- hidden -->"
            ),
            "One Two"
        );
        assert_eq!(
            html_preview_to_plain_single_line("x < 5 and y > 2"),
            "x < 5 and y > 2"
        );
        assert_eq!(
            html_preview_to_plain_single_line("Invited by <b>Alice</b> (@alice:example.org)"),
            "Invited by Alice (@alice:example.org)"
        );
    }

    #[test]
    fn rooms_list_entry_renders_single_label_preview_and_recycles_cleanly() {
        use makepad_widgets::makepad_draw::cx_draw::CxDraw;
        use matrix_sdk::ruma::events::tag::Tags;

        let mut cx = Cx::new(Box::new(|_, _| {}));
        let (template_ref, mut entry_ref) = cx.with_vm(|vm| {
            crate::theme::tests::install(vm, crate::theme::Selection::default());
            crate::app::register_widgets(vm);
            vm.bx.captured_errors = Some(Vec::new());
            let value = script_eval!(vm, { mod.widgets.RoomsListEntry {} });
            let template_obj = value.as_object().expect("RoomsListEntry template");
            let template_ref = vm.new_object_ref(template_obj);
            let entry = WidgetRef::script_from_value(vm, value);
            assert!(vm.take_errors().is_empty(), "RoomsListEntry DSL errors");
            (template_ref, entry)
        });

        let draw_with_scope = |cx: &mut Cx, entry: &WidgetRef, scope: &mut Scope| {
            let width = 320.0;
            cx.redraw_all();
            let pass = DrawPass::new(cx);
            pass.set_size(cx, dvec2(width, 200.0));
            let mut list = DrawList2d::new(cx);
            let overlay = Overlay { draw_list: DrawList::new(cx) };
            let event = DrawEvent { redraw_all: true, ..DrawEvent::default() };
            let mut draw = CxDraw::new(cx, &event);
            let mut cx2d = Cx2d::new(&mut draw);
            cx2d.begin_pass(&pass, None);
            list.begin_always(&mut cx2d);
            overlay.begin(&mut cx2d);
            cx2d.begin_root_turtle(dvec2(width, 200.0), Layout::flow_down());
            entry.draw_walk_all(&mut cx2d, scope, Walk::new(Size::Fixed(width), Size::fit()));
            overlay.end(&mut cx2d);
            cx2d.end_pass_sized_turtle();
            list.end(&mut cx2d);
            cx2d.end_pass(&pass);
        };

        let html_room = JoinedRoomInfo {
            user_power_levels: None,
            notification_mode: None,
            room_name_id: utils::RoomNameId::new(
                matrix_sdk::RoomDisplayName::Named("Engineering".into()),
                OwnedRoomId::try_from("!eng:test").unwrap(),
            ),
            num_unread_messages: 2,
            num_unread_mentions: 0,
            is_marked_unread: false,
            canonical_alias: None,
            alt_aliases: Vec::new(),
            tags: Tags::new(),
            latest: Some(super::super::rooms_list::LatestEventPreview {
                text: "<b>Alice</b>: Check <a href=\"https://example.org\">this</a><br>line 2 &amp; more".into(),
                direct_text: None,
                sender: None,
                timestamp: ruma::MilliSecondsSinceUnixEpoch::now(),
            }),
            times: RowTimes::new(ruma::MilliSecondsSinceUnixEpoch::now()),
            room_avatar: FetchedRoomAvatar::Text("Engineering".into()),
            has_been_shown: true,
            is_selected: true,
            is_direct: false,
            is_tombstoned: false,
            parent_space_names: Vec::new(),
        };

        draw_with_scope(&mut cx, &entry_ref, &mut Scope::with_props(&html_room));
        assert_eq!(
            entry_ref.label(&cx, ids!(FullPreview.bottom.preview.latest_message)).text(),
            "Alice: Check this line 2 & more"
        );

        // Simulate PortalList reuse_items=true Reload recycling onto an invited room.
        cx.with_vm(|vm| {
            let val: ScriptValue = template_ref.as_object().into();
            entry_ref.script_apply(vm, &Apply::Reload, &mut Scope::empty(), val);
        });
        let invited = InvitedRoomInfo {
            room_name_id: utils::RoomNameId::new(
                matrix_sdk::RoomDisplayName::Named("Design".into()),
                OwnedRoomId::try_from("!design:test").unwrap(),
            ),
            canonical_alias: None,
            alt_aliases: Vec::new(),
            room_avatar: FetchedRoomAvatar::Text("Design".into()),
            inviter_info: Some(InviterInfo {
                user_id: ruma::user_id!("@bob:test").to_owned(),
                display_name: Some("Bob".into()),
                avatar_url: None,
            }),
            invite_state: super::super::rooms_list::InviteState::WaitingOnUserInput,
            is_selected: false,
            is_direct: false,
            is_space: false,
            parent_space_names: Vec::new(),
        };
        draw_with_scope(&mut cx, &entry_ref, &mut Scope::with_props(&invited));
        assert_eq!(
            entry_ref.label(&cx, ids!(FullPreview.bottom.preview.latest_message)).text(),
            "Invited by Bob (@bob:test)"
        );

        // Micro-benchmark RoomsListEntry instantiation vs HtmlOrPlaintext baseline.
        let iters = 30usize;
        let (entry_us, html_or_pt_us) = cx.with_vm(|vm| {
            let entry_val: ScriptValue = template_ref.as_object().into();
            let html_val = script_eval!(vm, { mod.widgets.HtmlOrPlaintext {} });
            let start = std::time::Instant::now();
            for _ in 0..iters {
                std::hint::black_box(WidgetRef::script_from_value(vm, entry_val));
            }
            let e_us = start.elapsed().as_micros() / iters as u128;
            let start = std::time::Instant::now();
            for _ in 0..iters {
                std::hint::black_box(WidgetRef::script_from_value(vm, html_val));
            }
            let h_us = start.elapsed().as_micros() / iters as u128;
            (e_us, h_us)
        });
        eprintln!(
            "[MICROBENCH] RoomsListEntry (single Label)={entry_us}us | removed HtmlOrPlaintext cost={html_or_pt_us}us/row"
        );
    }
}

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*


    // A cancel icon to be displayed in the RoomsListEntry when the room is tombstoned.
    mod.widgets.TombstoneIcon = View {
        width: Fit, height: Fit,
        visible: false,

        Icon {
            width: 19, height: 19,
            align: Align{x: 0.5, y: 0.5}
            draw_icon +: {
                svg: (ICON_TOMBSTONE)
                color: (COLOR_FG_DANGER_RED)
            }
            icon_walk: Walk{ width: 15, height: 15 }
        }
    }

    mod.widgets.RoomName = Label {
        width: Fill, height: Fit
        flow: Flow.Right{wrap: false},
        padding: 0,
        max_lines: 1
        text_overflow: Ellipsis
        draw_text +: {
            color: (RBX_FG_PRIMARY),
            text_style: RBX_TEXT_BODY_STRONG {}
        }
        text: #(crate::i18n::tr("[Room name unknown]"))
    }

    mod.widgets.RoomsListEntryTimestamp = Label {
        padding: Inset{top: 1},
        width: Fit, height: Fit
        flow: Flow.Right{wrap: false},
        draw_text +: {
            color: (RBX_FG_TERTIARY)
            text_style: RBX_TEXT_META {}
        }
    }

    mod.widgets.RoomSpaceTag = RoundedView {
        visible: false
        width: Fit{max: FitBound.Rel{base: Base.Full, factor: 1.0}}
        height: Fit
        flow: Right
        spacing: 4
        align: Align{x: 0.0, y: 0.5}
        padding: Inset{left: 6, right: 6, top: 2, bottom: 2}
        margin: Inset{top: 5, bottom: 2}
        show_bg: true
        draw_bg +: {
            color: mod.widgets.RINX_SELECTED
            border_color: mod.widgets.RINX_BORDER
            border_size: 0.75
            border_radius: mod.widgets.RINX_RADIUS_XS
        }
        space_tag_icon := Icon {
            width: 10, height: 10
            icon_walk: Walk{width: 10, height: 10}
            draw_icon +: {
                svg: (ICON_SQUARES)
                color: mod.widgets.RINX_ACCENT
            }
        }
        space_tag_label := Label {
            width: Fit{max: FitBound.Rel{base: Base.Full, factor: 1.0}}
            height: Fit
            flow: Flow.Right{wrap: false}
            padding: 0
            max_lines: 1
            text_overflow: Ellipsis
            draw_text +: {
                color: mod.widgets.RINX_ACCENT
                text_style: theme.font_regular{font_size: (8.5 * mod.widgets.RINX_TEXT_SCALE)}
            }
        }
    }

    mod.widgets.MessagePreview = View {
        width: Fill, height: Fit
        latest_message := Label {
            width: Fill, height: Fit
            flow: Flow.Right{wrap: false}
            padding: 0
            max_lines: 1
            text_overflow: Ellipsis
            draw_text +: {
                color: (RBX_FG_SECONDARY),
                text_style: REGULAR_TEXT { font_size: (9.3 * mod.widgets.RINX_TEXT_SCALE), line_spacing: 1.32 },
            }
            text: #(crate::i18n::tr("[No recent messages]"))
        }
    }

    mod.widgets.RoomsListEntryContent = set_type_default() do #(RoomsListEntryContent::register_widget(vm)) {

        flow: Right,
        spacing: 10,
        padding: 10,
        width: Fill, height: Fit
        cursor: MouseCursor.Default,

        show_bg: true
        draw_bg +: {
            active: instance(0.0)
            hover: instance(0.0)
            // Idle rows sit flat on the surface and hover is a faint wash. The
            // open chat takes a deeper accent wash that reads at a glance and
            // deepens a little on hover; the text keeps its ink in every state.
            color: instance(#0000)
            color_hover: instance(RBX_BG_HOVER)
            color_selected: instance(RBX_BG_ROW_SELECTED)
            color_selected_hover: instance(RBX_BG_ROW_SELECTED_HOVER)
            border_color: instance(#0000)
            border_size: uniform(0.0)
            border_radius: uniform(3.4)
            border_inset: uniform(vec4(0.0))

            get_color: fn() -> vec4 {
                return mix(
                    mix(self.color, self.color_hover, self.hover),
                    mix(self.color_selected, self.color_selected_hover, self.hover),
                    self.active
                )
            }

            pixel: fn() {
                let sdf = Sdf2d.viewport(self.pos * self.rect_size)
                sdf.box(
                    self.border_inset.x + self.border_size,
                    self.border_inset.y + self.border_size,
                    self.rect_size.x - (self.border_inset.x + self.border_inset.z + self.border_size * 2.0),
                    self.rect_size.y - (self.border_inset.y + self.border_inset.w + self.border_size * 2.0),
                    max(1.0, self.border_radius)
                )
                sdf.fill_keep(self.get_color())
                if self.border_size > 0.0 {
                    sdf.stroke(self.border_color, self.border_size)
                }
                return sdf.result;
            }
        }
        animator: Animator{
            selected: {
                default: @off
                off: AnimatorState{
                    from: {all: Snap}
                    apply: {
                        draw_bg: {active: 0.0}
                    }
                }
                on: AnimatorState{
                    from: {all: Snap}
                    apply: {
                        draw_bg: {active: 1.0}
                    }
                }
            }
            bg_hover: {
                default: @off
                off: AnimatorState{
                    from: {all: Snap}
                    apply: {
                        draw_bg: {hover: 0.0}
                    }
                }
                on: AnimatorState{
                    from: {all: Snap}
                    apply: {
                        draw_bg: {hover: 1.0}
                    }
                }
            }
        }
    }

    mod.widgets.MobileRoomsListEntry = mod.widgets.RoomsListEntryContent {
        mobile: true
        height: Fit{min: FitBound.Abs(72.0)} padding: 0 spacing: 0 flow: Overlay clip_x: true
        draw_bg +: {
            border_radius: 0
            color: instance(mod.widgets.RINX_SURFACE)
            color_hover: instance(mod.widgets.RINX_HOVER)
            color_selected: instance(mod.widgets.RINX_ROW_SELECTED)
            color_selected_hover: instance(mod.widgets.RINX_ROW_SELECTED_HOVER)
            divider_color: instance(mod.widgets.RINX_BORDER)
            pixel: fn() {
                let sdf = Sdf2d.viewport(self.pos * self.rect_size)
                sdf.rect(0.0, 0.0, self.rect_size.x, self.rect_size.y)
                sdf.fill(self.get_color())
                sdf.rect(76.0, self.rect_size.y - 0.5, self.rect_size.x - 76.0, 0.5)
                sdf.fill(self.divider_color)
                return sdf.result
            }
        }
        swipe_actions := View {
            visible: false width: Fill height: Fill flow: Right
            View {width: Fill height: Fill}
            swipe_unread := RobrixNeutralIconButton {
                width: 88 height: Fill padding: 4 spacing: 0 align: Align{x: 0.5 y: 0.5}
                text: #(crate::i18n::tr("Unread")) i18n_text: "Unread" icon_walk: Walk{width: 0 height: 0}
                draw_bg +: {
                    color: instance(mod.widgets.RINX_ACCENT)
                    color_down: instance(mod.widgets.RINX_ACCENT_DOWN)
                    pixel: fn() {return self.color.mix(self.color_down, self.down)}
                }
                draw_text +: {color: mod.widgets.RINX_ON_ACCENT color_hover: mod.widgets.RINX_ON_ACCENT color_down: mod.widgets.RINX_ON_ACCENT text_style.font_size: (10 * mod.widgets.RINX_TEXT_SCALE)}
            }
            swipe_hide := RobrixNeutralIconButton {
                width: 64 height: Fill padding: 4 spacing: 0 align: Align{x: 0.5 y: 0.5}
                text: #(crate::i18n::tr("Hide")) i18n_text: "Hide" icon_walk: Walk{width: 0 height: 0}
                draw_bg +: {
                    color: instance(mod.widgets.RINX_WARNING_FG)
                    color_down: instance(mod.widgets.RINX_WARNING_FG)
                    pixel: fn() {return self.color.mix(self.color_down, self.down)}
                }
                draw_text +: {color: mod.widgets.RINX_WARNING_BG color_hover: mod.widgets.RINX_WARNING_BG color_down: mod.widgets.RINX_WARNING_BG text_style.font_size: (10 * mod.widgets.RINX_TEXT_SCALE)}
            }
            swipe_delete := RobrixNeutralIconButton {
                width: 72 height: Fill padding: 4 spacing: 0 align: Align{x: 0.5 y: 0.5}
                text: #(crate::i18n::tr("Delete")) i18n_text: "Delete" icon_walk: Walk{width: 0 height: 0}
                draw_bg +: {
                    color: instance(mod.widgets.RINX_DANGER_FG)
                    color_down: instance(mod.widgets.RINX_DANGER_FG)
                    pixel: fn() {return self.color.mix(self.color_down, self.down)}
                }
                draw_text +: {color: mod.widgets.RINX_DANGER_BG color_hover: mod.widgets.RINX_DANGER_BG color_down: mod.widgets.RINX_DANGER_BG text_style.font_size: (10 * mod.widgets.RINX_TEXT_SCALE)}
            }
        }
        chat_row := SolidView {
            width: Fill height: Fit{min: FitBound.Abs(72.0)} flow: Right spacing: 12 align: Align{y: 0.5}
            padding: Inset{left: 16 right: 16 top: 12 bottom: 12}
            draw_bg +: {
                color: instance(mod.widgets.RINX_SURFACE)
                divider_color: instance(mod.widgets.RINX_BORDER)
                pixel: fn() {
                    let sdf = Sdf2d.viewport(self.pos * self.rect_size)
                    sdf.rect(0.0, 0.0, self.rect_size.x, self.rect_size.y)
                    sdf.fill(self.color)
                    sdf.rect(76.0, self.rect_size.y - 0.5, self.rect_size.x - 76.0, 0.5)
                    sdf.fill(self.divider_color)
                    return sdf.result
                }
            }
        View {
            width: 48 height: 48 flow: Overlay clip_x: false clip_y: false
            avatar := MobileAvatar {}
            View {
                width: Fill height: Fill align: Align{x: 1.0 y: 0.0}
                margin: Inset{top: -5 right: -6}
                mobile_badge := RoundedView {
                    visible: false width: Fit height: 18 padding: Inset{left: 5 right: 5}
                    align: Align{x: 0.5 y: 0.5}
                    draw_bg +: {color: mod.widgets.RINX_DANGER_FG border_radius: 9}
                    count := Label {padding: 0 draw_text +: {color: mod.widgets.RINX_DANGER_BG text_style: theme.font_regular {font_size: (9 * mod.widgets.RINX_TEXT_SCALE)}}}
                }
            }
        }
        View {
            width: Fill height: Fit flow: Down spacing: 4 padding: Inset{top: 1}
            View {
                width: Fill height: Fit flow: Right spacing: 6 align: Align{y: 0.5}
                room_name := mod.widgets.RoomName {draw_text.text_style: theme.font_regular {font_size: (12.5 * mod.widgets.RINX_TEXT_SCALE)}}
                timestamp := mod.widgets.RoomsListEntryTimestamp {draw_text.text_style.font_size: (8.5 * mod.widgets.RINX_TEXT_SCALE)}
            }
            space_tag := mod.widgets.RoomSpaceTag {margin: Inset{top: 2, bottom: 1}}
            View {
                width: Fill height: Fit flow: Right spacing: 6 align: Align{y: 0.5}
                mod.widgets.MessagePreview {
                    latest_message +: {
                        max_lines: 1
                        draw_text +: {text_style +: {font_size: (10 * mod.widgets.RINX_TEXT_SCALE)}}
                    }
                }
                muted_indicator := View {
                    visible: false width: 16 height: 16
                    Icon {
                        icon_walk: Walk{width: 16 height: 16}
                        draw_icon +: {svg: crate_resource("self://resources/icons/bell_off.svg") color: mod.widgets.RINX_DISABLED}
                    }
                }
            }
        }        }

    }

    mod.widgets.RoomsListEntry = #(RoomsListEntry::register_widget(vm)) {
        flow: Down, height: Fit

        // Wrap the RoomsListEntryContent in an AdaptiveView to change the displayed content
        // (and its layout) based on the available space in the sidebar.
        adaptive_preview := AdaptiveView {
            height: Fit

            OnlyIcon := mod.widgets.RoomsListEntryContent {
                align: Align{x: 0.5, y: 0.5}
                padding: 5.
                View {
                    height: Fit
                    flow: Overlay
                    align: Align{ x: 1.0 }
                    // Don't clip (cut-off) the unread badge's glow
                    clip_x: false, clip_y: false
                    avatar := Avatar {}
                    unread_badge := UnreadBadge {}
                    tombstone_icon := mod.widgets.TombstoneIcon {}
                }
            }
            IconAndName := mod.widgets.RoomsListEntryContent {
                padding: 5.
                align: Align{x: 0.5, y: 0.5}
                avatar := Avatar {}
                room_name := mod.widgets.RoomName {}
                unread_badge := UnreadBadge {}
                tombstone_icon := mod.widgets.TombstoneIcon {}
            }
            FullPreview := mod.widgets.RoomsListEntryContent {
                padding: 10
                avatar := Avatar {}
                View {
                    flow: Down
                    width: Fill, height: Fit{min: FitBound.Abs(56.0)}
                    align: Align{ x: 0.0, y: 0.0 }
                    // Don't clip (cut-off) the unread badge's glow
                    clip_x: false, clip_y: false
                    top := View {
                        width: Fill, height: Fit,
                        padding: Inset{bottom: 1}
                        spacing: 3,
                        flow: Right,
                        room_name := mod.widgets.RoomName {}
                        timestamp := mod.widgets.RoomsListEntryTimestamp { }
                    }
                    space_tag := mod.widgets.RoomSpaceTag {}
                    bottom := View {
                        width: Fill, height: Fit,
                        spacing: 2,
                        flow: Right,
                        // Don't clip (cut-off) the unread badge's glow
                        clip_x: false, clip_y: false
                        preview := mod.widgets.MessagePreview {
                            margin: Inset{ top: 2.5 }
                        }
                        View {
                            width: Fit, height: Fit
                            align: Align{ x: 1.0 }
                            // Don't clip the unread badge's glow off the top/bottom.
                            clip_x: false, clip_y: false
                            unread_badge := UnreadBadge {}
                            tombstone_icon := mod.widgets.TombstoneIcon {}
                        }
                    }
                }
            }
        }
    }
}

/// An entry in the rooms list.
#[derive(Script, Widget)]
pub struct RoomsListEntry {
    #[deref] view: View,
}

impl ScriptHook for RoomsListEntry {
    fn on_after_new(&mut self, vm: &mut ScriptVm) {
        vm.with_cx_mut(|cx| {
            self.set_adaptive_variant_selector(cx);
        })
    }
}

/// Widget actions that are emitted by a RoomsListEntry.
#[derive(Clone, Default, Debug)]
pub enum RoomsListEntryAction {
    /// This RoomsListEntry was primary-clicked or tapped.
    PrimaryClicked(OwnedRoomId),
    /// This RoomsListEntry was right-clicked or long-pressed.
    SecondaryClicked(OwnedRoomId, DVec2),
    #[default]
    None,
}

impl RoomsListEntry {
    fn set_adaptive_variant_selector(&self, cx: &mut Cx) {
        self.view
            .adaptive_view(cx, ids!(adaptive_preview))
            .set_variant_selector(|_cx, parent_size| match parent_size.x {
                width if width <= 70.0 => id!(OnlyIcon),
                width if width <= 200.0 => id!(IconAndName),
                _ => id!(FullPreview),
            });
    }
}

impl Widget for RoomsListEntry {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        self.view.handle_event(cx, event, scope);
    }

    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        self.view.draw_walk(cx, scope, walk)
    }
}

#[derive(Script, Widget, Animator)]
pub struct RoomsListEntryContent {
    #[rust]
    appearance: ThemeSnapshot,
    #[source]
    source: ScriptObjectRef,
    #[deref]
    view: View,
    #[apply_default]
    animator: Animator,

    #[live] mobile: bool,

    #[rust] room_id: Option<OwnedRoomId>,
    #[rust] room_name: String,
    #[rust] space_names: Vec<String>,
    #[rust] space_tag_text: String,
    #[rust] is_name_tooltip_shown: bool,

    /// `true` while a context menu that we opened is being shown.
    #[rust] is_context_menu_open: bool,
    /// Whether this entry currently shows an invited (not joined) room.
    #[rust] is_invited: bool,
    #[rust] swipe_open: bool,
    #[rust] swipe_dragged: bool,
    #[rust] left_swipe: BackSwipe,
    #[rust] latest_timestamp: u64,
    #[rust] has_unreads: bool,

    /// The preview colors that were last drawn for this entry.
    /// * Some(true): this entry was last drawn as selected.
    /// * Some(false): this entry was last drawn as not selected.
    /// * None: this entry hasn't been drawn yet.
    #[rust] last_selection_drawn: Option<bool>,

    /// The avatar content that was last drawn for this room.
    #[rust] last_avatar: Option<FetchedRoomAvatar>,
    #[rust] last_avatar_room_name: Option<(ruma::OwnedRoomId, String)>,
    /// Last raw preview string converted into `latest_message`, avoiding
    /// repeated HTML stripping and label updates on unchanged frames.
    #[rust] last_preview_raw: Option<String>,
    /// Widgets updated for every room-list draw.
    #[rust] child_refs: Option<EntryChildRefs>,
}

#[derive(Clone)]
struct EntryChildRefs {
    room_name: LabelRef,
    timestamp: LabelRef,
    space_tag: ViewRef,
    space_tag_label: LabelRef,
    latest_message: LabelRef,
    unread_badge: UnreadBadgeRef,
    tombstone_icon: ViewRef,
}

impl ScriptHook for RoomsListEntryContent {
    fn on_after_apply(&mut self, vm: &mut ScriptVm, apply: &Apply, _: &mut Scope, _: ScriptValue) {
        // The selection toggle in `update_latest_event_colors` applies its
        // animator state through this hook. That is not a style change: resetting
        // here re-ran the toggle and re-snapshotted the theme on every draw.
        if apply.is_animate() {
            return;
        }
        self.appearance = crate::theme::snapshot_for_vm(vm);
        self.last_selection_drawn = None;
        if apply.is_reload() {
            self.child_refs = None;
            self.last_preview_raw = None;
        }
    }

    fn on_after_reload(&mut self, _vm: &mut ScriptVm) {
        self.room_id = None;
        self.room_name.clear();
        self.space_names.clear();
        self.space_tag_text.clear();
        self.is_name_tooltip_shown = false;
        self.is_context_menu_open = false;
        self.is_invited = false;
        self.swipe_open = false;
        self.swipe_dragged = false;
        self.left_swipe = Default::default();
        self.latest_timestamp = 0;
        self.has_unreads = false;
        self.last_selection_drawn = None;
        self.last_avatar = None;
        self.last_avatar_room_name = None;
        self.last_preview_raw = None;
        self.child_refs = None;
    }
}

impl Widget for RoomsListEntryContent {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        if matches!(event, Event::ClearHover | Event::Scroll(_)) {
            self.hide_name_tooltip(cx);
        }
        if self.animator_handle_event(cx, event).must_redraw() {
            self.redraw(cx);
        }
        if self.mobile && !self.is_invited {
            if let Event::Actions(actions) = event {
                if actions.iter().any(|a| a.downcast_ref::<super::chat_actions::ChatSwipeOpened>()
                    .is_some_and(|opened| self.room_id.as_ref() != Some(&opened.0))) {
                    self.set_swipe_open(cx, false);
                }
            }
            if let Event::Scroll(scroll) = event {
                if self.view.area().rect(cx).contains(scroll.abs) {
                    if self.left_swipe.update_left(scroll) { self.set_swipe_open(cx, true); }
                }
            }
            if self.swipe_open {
                let generated = cx.capture_actions(|cx| self.view.handle_event(cx, event, scope));
                // Complete the capture that began on the row before it slid.
                // Otherwise the release never reaches that area and subsequent
                // taps cannot be captured by the revealed action buttons.
                if let Hit::FingerUp(_) = event.hits(cx, self.view.area()) {
                    self.swipe_dragged = false;
                }
                {
                    let actions = if let Event::Actions(actions) = event { actions } else { &generated };
                    if let Some(room_id) = self.room_id.clone() {
                        if self.button(cx, ids!(swipe_unread)).clicked(actions) {
                            use crate::sliding_sync::{submit_async_request, MatrixRequest};
                            if self.has_unreads {
                                submit_async_request(MatrixRequest::MarkRoomAsRead { room_id, receipt_type: crate::settings::app_preferences::preferred_receipt_type() });
                            } else {
                                submit_async_request(MatrixRequest::SetUnreadFlag { room_id, mark_as_unread: true });
                            }
                            self.set_swipe_open(cx, false);
                        } else if self.button(cx, ids!(swipe_hide)).clicked(actions) {
                            super::chat_actions::hide(cx, room_id, self.latest_timestamp, false);
                            self.set_swipe_open(cx, false);
                        } else if self.button(cx, ids!(swipe_delete)).clicked(actions) {
                            super::chat_actions::confirm_delete(cx, room_id, self.latest_timestamp);
                            self.set_swipe_open(cx, false);
                        }
                    }
                }
                let down = match event {
                    Event::MouseDown(e) => Some(e.abs),
                    Event::TouchUpdate(e) => e.touches.iter().find(|t| t.state == TouchState::Start).map(|t| t.abs),
                    _ => None,
                };
                if let Some(abs) = down {
                    let rect = self.view.area().rect(cx);
                    if !rect.contains(abs) || abs.x < rect.pos.x + rect.size.x - 224.0 {
                        self.set_swipe_open(cx, false);
                        self.swipe_dragged = true;
                        return;
                    }
                }
                return;
            }
        }

        if self.is_context_menu_open
            && let Event::Actions(actions) = event
            && actions.iter().any(|a| a.downcast_ref::<ContextMenuClosed>().is_some())
        {
            self.is_context_menu_open = false;
        }

        // We handle hits on this widget first to ensure that any clicks on it
        // will just select the room, rather than resulting in a click on any child view
        // within the RoomsListEntry content itself, such as links or avatars.
        if let Some(room_id) = self.room_id.clone() {
            let uid = self.widget_uid();
            let area = self.view.area();
            let claim_before = event.pointer_claimed_area();
            let hit = handle_hover_hit(self, cx, event, area, claim_before, self.is_context_menu_open);
            // TODO: Invited rooms have no context menu, so don't emit secondary clicks.
            //       We should add a context menu for invited rooms.
            match hit {
                Hit::FingerHoverIn(_) if !self.mobile && !self.room_name.is_empty() && !self.is_context_menu_open => {
                    let refs = self.child_refs(cx).clone();
                    let name_truncated = refs.room_name.borrow().is_none_or(|label| {
                        utils::unwrapped_text_width(cx, &label.draw_text, &self.room_name)
                            > label.area().rect(cx).size.x + 1.0
                    });
                    let space_truncated = !self.space_tag_text.is_empty()
                        && refs.space_tag.visible()
                        && refs.space_tag_label.borrow().is_some_and(|label| {
                            let width = label.area().rect(cx).size.x;
                            width > 0.0
                                && utils::unwrapped_text_width(cx, &label.draw_text, &self.space_tag_text)
                                    > width + 1.0
                        });
                    if let Some(text) = format_entry_tooltip(
                        &self.room_name,
                        &self.space_names,
                        name_truncated,
                        space_truncated,
                    ) {
                        cx.widget_action(uid, TooltipAction::HoverIn {
                            text,
                            widget_rect: area.rect(cx),
                            options: CalloutTooltipOptions {
                                position: TooltipPosition::Right,
                                ..Default::default()
                            },
                        });
                        self.is_name_tooltip_shown = true;
                    }
                }
                Hit::FingerHoverOut(_) => self.hide_name_tooltip(cx),
                Hit::FingerDown(fe) => {
                    self.hide_name_tooltip(cx);
                    self.swipe_dragged = false;
                    cx.set_key_focus(area);
                    if !self.is_invited && fe.device.mouse_button().is_some_and(|b| b.is_secondary()) {
                        self.is_context_menu_open = true;
                        cx.widget_action(
                            uid,
                            RoomsListEntryAction::SecondaryClicked(room_id, fe.abs),
                        );
                    }
                }
                Hit::FingerMove(fe) if self.mobile && !self.is_invited => {
                    let delta = fe.abs - fe.abs_start;
                    if delta.x < -48.0 && -delta.x > delta.y.abs() * 2.0 {
                        self.swipe_dragged = true;
                        self.set_swipe_open(cx, true);
                    }
                }
                Hit::FingerLongPress(fe) if !self.is_invited => {
                    self.is_context_menu_open = true;
                    cx.widget_action(
                        uid,
                        RoomsListEntryAction::SecondaryClicked(room_id, fe.abs),
                    );
                }
                Hit::FingerUp(fe) if !self.swipe_dragged && fe.is_over && fe.is_primary_hit() && fe.was_tap() => {
                    cx.widget_action(uid, RoomsListEntryAction::PrimaryClicked(room_id));
                }
                _ => { }
            }
        }

        self.view.handle_event(cx, event, scope);
    }

    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        if let Some(joined_room_info) = scope.props.get::<JoinedRoomInfo>() {
            self.set_room(cx, joined_room_info.room_name_id.room_id(), false);
            self.draw_joined_room(cx, joined_room_info);
        } else if let Some(invited_room_info) = scope.props.get::<InvitedRoomInfo>() {
            self.set_room(cx, invited_room_info.room_name_id.room_id(), true);
            self.draw_invited_room(cx, invited_room_info);
        }

        self.view.draw_walk(cx, scope, walk)
    }
}

impl RoomsListEntryContent {
    fn set_room_name(&mut self, cx: &mut Cx, name: &str) {
        self.child_refs(cx).room_name.set_text(cx, name);
        if self.room_name != name {
            self.hide_name_tooltip(cx);
            self.room_name.clear();
            self.room_name.push_str(name);
        }
    }

    fn set_space_names(&mut self, cx: &mut Cx, spaces: &[String]) {
        if self.space_names.as_slice() != spaces {
            self.hide_name_tooltip(cx);
            self.space_names.clear();
            self.space_names.extend_from_slice(spaces);
        }
        let refs = self.child_refs(cx).clone();
        match format_space_tag_label(spaces) {
            Some(label) => {
                self.space_tag_text = label.clone();
                refs.space_tag_label.set_text(cx, &label);
                refs.space_tag.set_visible(cx, true);
            }
            None => {
                self.space_tag_text.clear();
                refs.space_tag_label.set_text(cx, "");
                refs.space_tag.set_visible(cx, false);
            }
        }
    }

    fn hide_name_tooltip(&mut self, cx: &mut Cx) {
        if self.is_name_tooltip_shown {
            self.is_name_tooltip_shown = false;
            cx.widget_action(self.widget_uid(), TooltipAction::HoverOut);
        }
    }

    fn child_refs(&mut self, cx: &mut Cx) -> &EntryChildRefs {
        self.child_refs.get_or_insert_with(|| EntryChildRefs {
            room_name: self.view.label(cx, ids!(room_name)),
            timestamp: self.view.label(cx, ids!(timestamp)),
            space_tag: self.view.view(cx, ids!(space_tag)),
            space_tag_label: self.view.label(cx, ids!(space_tag_label)),
            latest_message: self.view.label(cx, ids!(latest_message)),
            unread_badge: self.view.unread_badge(cx, ids!(unread_badge)),
            tombstone_icon: self.view.view(cx, ids!(tombstone_icon)),
        })
    }

    fn set_latest_message_preview(&mut self, cx: &mut Cx, raw_preview: &str, is_html: bool) {
        if self.last_preview_raw.as_deref() == Some(raw_preview) {
            return;
        }
        self.last_preview_raw = Some(raw_preview.to_owned());
        let plain = if is_html {
            Cow::Owned(html_preview_to_plain_single_line(raw_preview))
        } else {
            Cow::Borrowed(raw_preview)
        };
        self.child_refs(cx).latest_message.set_text(cx, &plain);
    }

    fn set_swipe_open(&mut self, cx: &mut Cx, open: bool) {
        if open && !self.swipe_open {
            if let Some(room) = &self.room_id { cx.action(super::chat_actions::ChatSwipeOpened(room.clone())); }
        }
        self.swipe_open = open;
        self.view.view(cx, ids!(swipe_actions)).set_visible(cx, open);
        let shift = if open {224.0} else {0.0};
        if let Some(mut row) = self.view.view(cx, ids!(chat_row)).borrow_mut() {
            row.walk.margin = Inset {left: -shift, right: shift, ..Default::default()};
        }
        self.redraw(cx);
    }
    fn set_room(&mut self, cx: &mut Cx, room_id: &RoomId, is_invited: bool) {
        // If the room ID changed, reset any UI state that belongs to the previous room.
        if self.room_id.as_deref() != Some(room_id) {
            self.hide_name_tooltip(cx);
            self.set_swipe_open(cx, false);
            self.left_swipe = Default::default();
            self.is_context_menu_open = false;
            self.animator_cut(cx, ids!(bg_hover.off));
            self.room_id = Some(room_id.to_owned());
        }
        self.is_invited = is_invited;
    }

    /// Populates this RoomsListEntry with info about a joined room.
    pub fn draw_joined_room(
        &mut self,
        cx: &mut Cx,
        room_info: &JoinedRoomInfo,
    ) {
        self.latest_timestamp = room_info.latest.as_ref().map(|e| e.timestamp.0.into()).unwrap_or(0);
        self.has_unreads = room_info.is_marked_unread || room_info.num_unread_messages > 0 || room_info.num_unread_mentions > 0;
        self.button(cx, ids!(swipe_unread)).set_text(cx, if self.has_unreads {"Read"} else {crate::i18n::tr("Unread")});
        // Note: in general, we must always set all fields in case a rooms list entry widget
        // was re-used by the portal list, to avoid showing any old content for a different entry.
        let refs = self.child_refs(cx).clone();
        self.set_room_name(cx, &room_info.room_name_id.display());
        self.set_space_names(cx, &room_info.parent_space_names);
        if let Some(latest) = room_info.latest.as_ref().filter(|e| super::chat_actions::cleared_through(room_info.room_name_id.room_id()).is_none_or(|t| u64::from(e.timestamp.0) > t)) {
            refs.timestamp.set_text(cx, if self.mobile { &room_info.times.mobile } else { &room_info.times.desktop });
            let preview = if self.mobile && room_info.is_direct {
                latest.direct_text.as_deref().unwrap_or(&latest.text)
            } else { &latest.text };
            self.set_latest_message_preview(cx, preview, true);
        } else {
            refs.timestamp.set_text(cx, "");
            self.set_latest_message_preview(cx, crate::i18n::tr("[No recent messages]"), false);
        }

        // A permission request waiting for this account counts like a mention:
        // the Agent is blocked until someone decides, usually within two minutes.
        let pending_approvals = crate::hagency::pending_approvals::count_for_room(room_info.room_name_id.room_id());
        let mentions = room_info.num_unread_mentions.saturating_add(pending_approvals);
        refs.unread_badge.update_counts(
            room_info.is_marked_unread || pending_approvals > 0,
            mentions,
            room_info.num_unread_messages,
        );
        if self.mobile {
            self.view.view(cx, ids!(muted_indicator)).set_visible(cx, room_info.notification_mode == Some(matrix_sdk::notification_settings::RoomNotificationMode::Mute));
            let count = room_info.num_unread_messages.max(mentions);
            self.view.view(cx, ids!(mobile_badge)).set_visible(cx, room_info.is_marked_unread || count > 0);
            let text = if count > 99 { "99+".into() } else if count == 0 { "•".into() } else { count.to_string() };
            self.view.label(cx, ids!(count)).set_text(cx, &text);
        }
        self.draw_common(cx, &room_info.room_avatar, &room_info.room_name_id, room_info.is_selected);
        // Show tombstone icon if the room is tombstoned
        refs.tombstone_icon.set_visible(cx, room_info.is_tombstoned);
    }

    /// Populates this RoomsListEntry with info about an invited room.
    pub fn draw_invited_room(
        &mut self,
        cx: &mut Cx,
        room_info: &InvitedRoomInfo,
    ) {
        self.view.view(cx, ids!(muted_indicator)).set_visible(cx, false);
        let name = room_info.room_name_id.display();
        let name = match room_info.is_space {
            true => Cow::Owned(crate::i18n::format("[Space] {name}", &[("name", (name).to_string())])),
            false => name,
        };
        let refs = self.child_refs(cx).clone();
        self.set_room_name(cx, &name);
        if room_info.is_space {
            self.set_space_names(cx, &[]);
        } else {
            self.set_space_names(cx, &room_info.parent_space_names);
        }
        // Hide the timestamp field, and use the latest message field to show the inviter.
        refs.timestamp.set_text(cx, "");
        let inviter_string = match &room_info.inviter_info {
            Some(InviterInfo { user_id, display_name: Some(dn), .. }) => crate::i18n::format("Invited by <b>{0}</b> ({1})", &[("0", (htmlize::escape_text(dn)).to_string()), ("1", (htmlize::escape_text(user_id.as_str())).to_string())]),
            Some(InviterInfo { user_id, .. }) => crate::i18n::format("Invited by {0}", &[("0", (htmlize::escape_text(user_id.as_str())).to_string())]),
            None => String::from("You were invited"),
        };
        self.set_latest_message_preview(cx, &inviter_string, true);
        // an invite cannot ever be tombstoned
        refs.tombstone_icon.set_visible(cx, false);
        refs.unread_badge.update_counts(false, 1, 0);
        if self.mobile {
            self.view.view(cx, ids!(mobile_badge)).set_visible(cx, true);
            self.view.label(cx, ids!(count)).set_text(cx, "!");
        }

        self.draw_common(cx, &room_info.room_avatar, &room_info.room_name_id, room_info.is_selected);
    }

    /// Populates the widgets common to both invited and joined rooms list entries.
    pub fn draw_common(
        &mut self,
        cx: &mut Cx,
        room_avatar: &FetchedRoomAvatar,
        room_name_id: &utils::RoomNameId,
        is_selected: bool,
    ) {
        if self.last_avatar.as_ref() != Some(room_avatar)
            || self.last_avatar_room_name.as_ref().is_none_or(|(id, name)| id != room_name_id.room_id() || name != room_name_id.display().as_ref())
        {
            // A recycled row must show this room's initial while its photo decodes,
            // including when two rooms share a photo or a room was renamed.
            let avatar = self.view.avatar(cx, ids!(avatar));
            avatar.show_text(cx, None, None, room_name_id.to_string());
            avatar.show_room_avatar(cx, room_avatar);
            // Do not cache the initial while an evicted photo is being fetched again.
            self.last_avatar = match room_avatar {
                FetchedRoomAvatar::Image(image) if image.data.strong_count() == 0
                    && !matches!(crate::avatar_cache::get_or_fetch_avatar(cx, &image.uri), crate::avatar_cache::AvatarCacheEntry::Loaded(_)) => None,
                _ => Some(room_avatar.clone()),
            };
            self.last_avatar_room_name = Some((room_name_id.room_id().clone(), room_name_id.to_string()));
        }

        self.update_latest_event_colors(cx, is_selected);
    }

    /// Updates styling of the latest event preview based on whether the room is selected or not.
    pub fn update_latest_event_colors(&mut self, cx: &mut Cx, is_selected: bool) {
        // Skip redrawing if nothing changed.
        if self.last_selection_drawn == Some(is_selected) {
            return;
        }
        self.last_selection_drawn = Some(is_selected);

        // The selected row signals the active room with its accent wash (see the
        // draw_bg shader). The name keeps its ink; the last message and time take
        // the row's deeper secondary ink, which keeps its contrast on the wash.
        let row = self.appearance.row_selected();
        let secondary = if is_selected { row.muted } else { self.appearance.muted };
        let message_text_color = secondary;
        let room_name_color = self.appearance.ink;
        let timestamp_color = secondary;

        // Toggle the background color via the animator (handles selected/deselected bg).
        self.animator_toggle(cx, is_selected, Animate::No, ids!(selected.on), ids!(selected.off));

        // Update the text colors for the room name, timestamp, and space tag pill.
        let space_tag_bg = if is_selected { self.appearance.surface } else { self.appearance.selected };
        let space_tag_fg = if is_selected { row.link } else { self.appearance.accent };
        let space_tag_border = self.appearance.border;
        let refs = self.child_refs(cx).clone();
        refs.room_name.set_text_color(cx, room_name_color);
        refs.timestamp.set_text_color(cx, timestamp_color);
        refs.latest_message.set_text_color(cx, message_text_color);
        refs.space_tag_label.set_text_color(cx, space_tag_fg);
        let mut space_tag = refs.space_tag;
        script_apply_eval!(cx, space_tag, {
            draw_bg +: {
                color: #(space_tag_bg)
                border_color: #(space_tag_border)
            }
        });
        let mut space_tag_icon = self.view.icon(cx, ids!(space_tag_icon));
        script_apply_eval!(cx, space_tag_icon, {
            draw_icon +: {
                color: #(space_tag_fg)
            }
        });
    }
}
