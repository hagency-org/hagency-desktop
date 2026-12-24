use super::*;
use crate::theme::{Appearance, Selection};
use makepad_widgets::makepad_draw::cx_draw::CxDraw;

fn fixture(appearance: Appearance, size: Vec2d) -> (Cx, RobrixPopupNotification) {
    let mut cx = Cx::new(Box::new(|_, _| {}));
    cx.display_context.screen_size = size;
    let host = cx.with_vm(|vm| {
        crate::theme::tests::install(
            vm,
            Selection {
                appearance,
                ..Default::default()
            },
        );
        crate::app::register_widgets(vm);
        vm.bx.captured_errors = Some(Vec::new());
        let value = script_eval!(vm, {mod.widgets.RobrixPopupNotificationRightToLeftProgress {}});
        let host = RobrixPopupNotification::script_from_value(vm, value);
        let errors = vm.take_errors();
        assert!(errors.is_empty(), "{errors:?}");
        host
    });
    (cx, host)
}

fn draw(cx: &mut Cx, host: &mut RobrixPopupNotification, size: Vec2d, top: f64) {
    cx.redraw_all();
    let pass = DrawPass::new(cx);
    pass.set_size(cx, size);
    let mut list = DrawList2d::new(cx);
    let overlay = Overlay {
        draw_list: DrawList::new(cx),
    };
    let event = std::mem::take(&mut cx.new_draw_event);
    let mut draw = CxDraw::new(cx, &event);
    let mut cx = Cx2d::new(&mut draw);
    cx.begin_pass(&pass, None);
    list.begin_always(&mut cx);
    overlay.begin(&mut cx);
    // Reproduce the content origin below the desktop caption or phone safe area.
    let mut body = Layout::flow_overlay();
    body.padding.top = top;
    cx.begin_root_turtle(size, body);
    host.draw_all(&mut cx, &mut Scope::empty());
    cx.end_pass_sized_turtle();
    overlay.end(&mut cx);
    list.end(&mut cx);
    cx.end_pass(&pass);
}

fn item(
    message: impl Into<Cow<'static, str>>,
    kind: PopupKind,
    duration: Option<f64>,
) -> PopupItem {
    PopupItem {
        message: message.into(),
        kind,
        auto_dismissal_duration: duration,
    }
}

#[test]
fn classification_counts_characters_and_respects_line_breaks() {
    assert!(!needs_card(&"好".repeat(48)));
    assert!(needs_card(&"好".repeat(49)));
    assert!(needs_card("Done\nDetails"));
}

#[test]
fn desktop_and_phone_stack_mixed_messages_below_the_content_inset() {
    let text = "任务未完成，请检查网络连接。\n".repeat(50);
    for (os, phone, top) in [
        (OsType::Macos, false, 36.),
        (OsType::Ios(Default::default()), true, 47.),
        (OsType::Android(Default::default()), true, 28.),
    ] {
        for card_first in [false, true] {
            let size = dvec2(1280., 800.);
            let theme = if card_first {
                Appearance::Dark
            } else {
                Appearance::Light
            };
            let (mut cx, mut host) = fixture(theme, size);
            host.row_alignment = notification_alignment(&os);
            if phone {
                cx.display_context.safe_area_insets.top = top;
            }
            let short = item("已复制", PopupKind::Success, Some(2.));
            let long = item(text.clone(), PopupKind::Error, None);
            for entry in if card_first {
                [long, short]
            } else {
                [short, long]
            } {
                host.push(&mut cx, entry);
            }
            assert_eq!(host.popups[0].card, card_first);
            assert_eq!(host.popups[1].card, !card_first);
            for width in [1280., 320., 1280.] {
                draw(&mut cx, &mut host, dvec2(width, size.y), top);
                let mut next_y = top + 16.;
                for entry in &host.popups {
                    let view = &entry.view;
                    let panel = view.view(&mut cx, ids!(popup_content)).area().rect(&cx);
                    let button = view.button(&mut cx, ids!(close_button)).area().rect(&cx);
                    assert!(
                        panel.size.x > 80. && panel.pos.x >= 15.,
                        "{width}: {panel:?}"
                    );
                    let right = panel.pos.x + panel.size.x;
                    assert!(right <= width - 15., "{width}: {panel:?}");
                    if phone {
                        assert!(
                            (panel.pos.x + panel.size.x / 2. - width / 2.).abs() <= 1.,
                            "{width}: {panel:?}"
                        );
                    } else {
                        assert!((right - (width - 16.)).abs() <= 1., "{width}: {panel:?}");
                    }
                    assert!(
                        (panel.pos.y - next_y).abs() <= 1. && panel.size.y < 260.,
                        "expected y={next_y}: {panel:?}"
                    );
                    assert!(
                        button.size.x >= 24.
                            && button.size.y >= 24.
                            && button.pos.x + button.size.x <= right
                            && button.pos.y >= panel.pos.y,
                        "{button:?}"
                    );
                    next_y = panel.pos.y + panel.size.y + 10.;
                    if entry.card {
                        assert_eq!(view.label(&mut cx, ids!(popup_label)).text(), text);
                    }
                }
            }
            let uid = host.popups[0]
                .view
                .button(&mut cx, ids!(close_button))
                .widget_uid();
            let click = cx.capture_actions(|cx| {
                cx.widget_action(uid, ButtonAction::Clicked(Default::default()))
            });
            host.handle_actions(&mut cx, &click, &mut Scope::empty());
            draw(&mut cx, &mut host, size, top);
            assert_eq!(host.popups.len(), 1);
            assert_eq!(host.popups[0].card, !card_first);
            let remaining = host.popups[0]
                .view
                .view(&mut cx, ids!(popup_content))
                .area()
                .rect(&cx);
            assert!((remaining.pos.y - top - 16.).abs() <= 1., "{remaining:?}");
        }
    }
}

#[test]
fn independent_close_and_timeout_promote_only_current_account_items() {
    let (mut cx, mut host) = fixture(Appearance::Light, dvec2(1024., 720.));
    host.push(&mut cx, item("First", PopupKind::Success, Some(4.)));
    host.push(&mut cx, item("Second", PopupKind::Blank, None));
    host.pending.push_back((
        Some(crate::account_session::epoch().wrapping_add(1)),
        item("Stale", PopupKind::Error, None),
    ));
    host.push(&mut cx, item("Third\nDetails", PopupKind::Warning, None));
    let timer_id = host.popups[0].close_timer.0;
    let uid = host.popups[1]
        .view
        .button(&mut cx, ids!(close_button))
        .widget_uid();
    let clicks =
        cx.capture_actions(|cx| cx.widget_action(uid, ButtonAction::Clicked(Default::default())));
    host.handle_actions(&mut cx, &clicks, &mut Scope::empty());
    assert_eq!(host.popups.len(), 2);
    assert_eq!(host.popups[0].close_timer.0, timer_id);
    assert!(host.popups[1].card && host.pending.is_empty());
    host.handle_event(
        &mut cx,
        &Event::Timer(TimerEvent {
            timer_id,
            time: None,
        }),
        &mut Scope::empty(),
    );
    assert_eq!(host.popups.len(), 1);
    assert!(host.progress_timer.is_empty());
    assert_eq!(
        host.popups[0].view.label(&mut cx, ids!(popup_label)).text(),
        "Third\nDetails"
    );
}

#[test]
fn logout_clears_visible_items_queued_cards_and_timers() {
    let (mut cx, mut host) = fixture(Appearance::Dark, dvec2(360., 480.));
    host.push(&mut cx, item("Saving", PopupKind::Info, Some(600.)));
    host.push(&mut cx, item("A\nB", PopupKind::Warning, None));
    assert_eq!(host.popups[0].progress.as_ref().unwrap().duration, 180.);
    assert_eq!(host.pending.len(), 1);
    let clear = crate::logout::logout_confirm_modal::LogoutAction::ClearAppState {
        on_clear_appstate: Default::default(),
    };
    host.handle_event(
        &mut cx,
        &Event::Actions(vec![Box::new(clear)]),
        &mut Scope::empty(),
    );
    assert!(host.popups.is_empty() && host.pending.is_empty() && host.progress_timer.is_empty());
}
