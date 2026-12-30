//! Global navigation dropdown menu anchored under the top-left caption bar
//! menu button (`☰`).
//!
//! Uses the same lightweight hit-testing overlay pattern as `SidebarActionMenu`
//! and `AccountMenu` (`show_bg: false`, only the anchored card paints pixels).

use makepad_widgets::*;

use crate::{
    home::{
        account_menu::{is_desktop_layout, AccountMenuAction},
        navigation_tab_bar::{NavigationBarAction, SelectedTab},
    },
    moments::ui::MomentsAction,
    octoscript_apps::MiniAppsAction,
    shared::context_menu::{
        BUTTON_HEIGHT, ContextMenuClosed, expected_menu_size, menu_position_margin,
    },
};

const CAPTION_MENU_WIDTH: f64 = 220.0;
const CAPTION_MENU_ROW_HEIGHT: f64 = 36.0;
const CAPTION_MENU_ITEMS: usize = 8;
const CAPTION_MENU_DIVIDERS: usize = 1;

fn caption_menu_size(cx: &mut Cx) -> DVec2 {
    let scale = cx.with_vm(|vm| {
        let widgets = vm.module(id!(widgets));
        vm.bx
            .heap
            .value(widgets, LiveId::from_str("RINX_TEXT_SCALE").into(), NoTrap)
            .as_number()
            .unwrap_or(1.0)
    });
    let base = expected_menu_size(CAPTION_MENU_ITEMS, CAPTION_MENU_DIVIDERS);
    let row_delta = CAPTION_MENU_ROW_HEIGHT * scale - BUTTON_HEIGHT;
    dvec2(
        CAPTION_MENU_WIDTH * scale,
        base.y + CAPTION_MENU_ITEMS as f64 * row_delta,
    )
}

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*

    mod.widgets.CaptionMenuItem = mod.widgets.ContextMenuButton {
        height: (#(CAPTION_MENU_ROW_HEIGHT) * mod.widgets.RINX_TEXT_SCALE)
        icon_walk: Walk{width: 18, height: 18}
        draw_bg +: {
            color: mod.widgets.RINX_SURFACE
            color_hover: mod.widgets.RINX_HOVER
            color_down: mod.widgets.RINX_PRESSED
            border_radius: 4.0
        }
        draw_icon.color: mod.widgets.RINX_ACCENT
    }

    mod.widgets.CaptionMenu = set_type_default() do #(CaptionMenu::register_widget(vm)) {
        ..mod.widgets.View

        visible: false
        width: Fill
        height: Fill
        flow: Overlay
        // Hit-testing overlay only; do not paint a full-window backdrop.
        show_bg: false
        padding: 0
        margin: 0
        spacing: 0
        cursor: MouseCursor.Default
        align: Align{x: 0, y: 0}

        main_content := mod.widgets.ContextMenuContent {
            width: (#(CAPTION_MENU_WIDTH) * mod.widgets.RINX_TEXT_SCALE)
            height: Fit
            flow: Down
            align: Align{x: 0, y: 0}
            padding: 6
            spacing: 2
            show_bg: true
            draw_bg +: {
                color: mod.widgets.RINX_SURFACE
                border_radius: 6.0
                border_size: 1.0
                border_color: mod.widgets.RINX_MUTED
            }

            chats_item := mod.widgets.CaptionMenuItem {
                draw_icon.svg: ICON_THREADS
                text: #(crate::i18n::tr("Chats")) i18n_text: "Chats"
            }
            agents_item := mod.widgets.CaptionMenuItem {
                draw_icon.svg: ICON_ROBOT
                text: #(crate::i18n::tr("Agents")) i18n_text: "Agents"
            }
            contacts_item := mod.widgets.CaptionMenuItem {
                draw_icon.svg: ICON_PEOPLE
                text: #(crate::i18n::tr("Contacts")) i18n_text: "Contacts"
            }
            moments_item := mod.widgets.CaptionMenuItem {
                draw_icon.svg: ICON_GLOBE
                text: #(crate::i18n::tr("Moments")) i18n_text: "Moments"
            }
            mini_apps_item := mod.widgets.CaptionMenuItem {
                draw_icon.svg: ICON_SQUARES
                text: #(crate::i18n::tr("Mini apps")) i18n_text: "Mini apps"
            }
            file_transfer_item := mod.widgets.CaptionMenuItem {
                draw_icon.svg: ICON_FILE
                text: #(crate::i18n::tr("File Transfer")) i18n_text: "File Transfer"
            }

            divider := mod.widgets.ContextMenuDivider {
                margin: Inset{top: 4, bottom: 4, left: 8, right: 8}
                draw_bg.color: (mod.widgets.RBX_DIVIDER)
            }

            settings_item := mod.widgets.CaptionMenuItem {
                draw_icon.svg: ICON_SETTINGS
                text: #(crate::i18n::tr("Settings")) i18n_text: "Settings"
            }
            account_item := mod.widgets.CaptionMenuItem {
                draw_icon.svg: ICON_PERSON
                text: #(crate::i18n::tr("Account")) i18n_text: "Account"
            }
        }
    }
}

#[derive(Script, ScriptHook, Widget)]
pub struct CaptionMenu {
    #[deref]
    view: View,
    #[source]
    source: ScriptObjectRef,
    #[rust(true)]
    opened_is_desktop: bool,
    #[rust]
    focus_after_draw: bool,
    #[rust]
    anchor_pos: DVec2,
}

impl Widget for CaptionMenu {
    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        let step = self.view.draw_walk(cx, scope, walk);
        if self.visible {
            let area = self.view.view(cx, ids!(main_content)).area();
            cx.block_scrolling_except_within(area);
            if step.is_done() && self.focus_after_draw {
                cx.set_key_focus(self.view.area());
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
        self.view.handle_event(cx, event, scope);

        let area = self.view.area();
        let close_menu = event.back_pressed()
            || matches!(
                event,
                Event::KeyDown(KeyEvent { key_code: KeyCode::Escape, .. })
                    | Event::KeyUp(KeyEvent { key_code: KeyCode::Escape, .. })
            )
            || match event.hits_with_capture_overload(cx, area, true) {
                Hit::FingerUp(fue) if fue.is_over => {
                    !self.view(cx, ids!(main_content)).area().rect(cx).contains(fue.abs)
                }
                _ => false,
            };
        if close_menu {
            self.close(cx);
            return;
        }

        self.widget_match_event(cx, event, scope);
    }
}

impl WidgetMatchEvent for CaptionMenu {
    fn handle_actions(&mut self, cx: &mut Cx, actions: &Actions, _scope: &mut Scope) {
        if self.button(cx, ids!(chats_item)).clicked(actions) {
            self.close(cx);
            cx.action(NavigationBarAction::GoToHome);
        } else if self.button(cx, ids!(agents_item)).clicked(actions) {
            self.close(cx);
            cx.action(MiniAppsAction::OpenAgent);
        } else if self.button(cx, ids!(contacts_item)).clicked(actions) {
            self.close(cx);
            cx.action(NavigationBarAction::GoToTab(SelectedTab::Contacts));
        } else if self.button(cx, ids!(moments_item)).clicked(actions) {
            self.close(cx);
            cx.action(MomentsAction::Open { author: None });
        } else if self.button(cx, ids!(mini_apps_item)).clicked(actions) {
            self.close(cx);
            cx.action(MiniAppsAction::Open);
        } else if self.button(cx, ids!(file_transfer_item)).clicked(actions) {
            self.close(cx);
            cx.action(MomentsAction::FileTransfer);
        } else if self.button(cx, ids!(settings_item)).clicked(actions) {
            self.close(cx);
            cx.action(NavigationBarAction::OpenSettings);
        } else if self.button(cx, ids!(account_item)).clicked(actions) {
            let anchor = self.anchor_pos;
            self.close(cx);
            cx.action(AccountMenuAction::OpenDown { pos: anchor });
        }
    }
}

impl CaptionMenu {
    pub fn show(&mut self, cx: &mut Cx, pos: DVec2, container: Rect) {
        self.opened_is_desktop = is_desktop_layout(cx);
        self.anchor_pos = pos;
        for id in [
            ids!(chats_item),
            ids!(agents_item),
            ids!(contacts_item),
            ids!(moments_item),
            ids!(mini_apps_item),
            ids!(file_transfer_item),
            ids!(settings_item),
            ids!(account_item),
        ] {
            self.button(cx, id).reset_hover(cx);
        }
        let margin = menu_position_margin(container, pos, caption_menu_size(cx));
        let mut content = self.view.view(cx, ids!(main_content));
        script_apply_eval!(cx, content, { margin: #(margin) });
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
}

impl CaptionMenuRef {
    pub fn show(&self, cx: &mut Cx, pos: DVec2, container: Rect) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.show(cx, pos, container);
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
    use makepad_widgets::makepad_draw::cx_draw::CxDraw;

    fn make_menu() -> (Cx, CaptionMenu) {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let menu = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            vm.bx.captured_errors = Some(Vec::new());
            let value = script_eval!(vm, { mod.widgets.CaptionMenu {} });
            let menu = CaptionMenu::script_from_value(vm, value);
            assert!(vm.take_errors().is_empty());
            menu
        });
        (cx, menu)
    }

    fn draw_menu(cx: &mut Cx, menu: &mut CaptionMenu, size: DVec2) {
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
        menu.draw_walk_all(
            &mut cx2d,
            &mut Scope::empty(),
            Walk::new(Size::Fixed(size.x), Size::Fixed(size.y)),
        );
        cx2d.end_pass_sized_turtle();
        list.end(&mut cx2d);
        cx2d.end_pass(&pass);
    }

    fn click_button(cx: &mut Cx, menu: &mut CaptionMenu, id: &[LiveId]) -> ActionsBuf {
        let rect = menu.button(cx, id).area().rect(cx);
        assert!(rect.size.x > 0.0 && rect.size.y > 0.0, "button {id:?} must be drawn");
        let pos = rect.pos + rect.size * 0.5;
        let down = Event::MouseDown(MouseDownEvent {
            button: MouseButton::PRIMARY,
            abs: pos,
            window_id: WindowId(0, 0),
            modifiers: KeyModifiers::default(),
            time: 0.0,
            handled: std::cell::Cell::new(Area::Empty),
        });
        let up = Event::MouseUp(MouseUpEvent {
            button: MouseButton::PRIMARY,
            abs: pos,
            window_id: WindowId(0, 0),
            modifiers: KeyModifiers::default(),
            time: 0.05,
        });
        let mut emitted = ActionsBuf::new();
        for event in [down, up] {
            let widget_actions = cx.capture_actions(|cx| {
                menu.handle_event(cx, &event, &mut Scope::empty());
            });
            if !widget_actions.is_empty() {
                let follow_up = cx.capture_actions(|cx| {
                    menu.handle_event(cx, &Event::Actions(widget_actions), &mut Scope::empty());
                });
                emitted.extend(follow_up);
            }
        }
        emitted
    }

    #[test]
    fn caption_menu_items_emit_expected_actions_and_close() {
        let (mut cx, mut menu) = make_menu();
        let container = Rect { pos: dvec2(0.0, 36.0), size: dvec2(1280.0, 764.0) };
        let anchor = dvec2(112.0, 40.0);

        let check = |cx: &mut Cx,
                     menu: &mut CaptionMenu,
                     id: &[LiveId],
                     predicate: fn(&Action) -> bool| {
            menu.show(cx, anchor, container);
            draw_menu(cx, menu, dvec2(1280.0, 800.0));
            assert!(menu.visible);
            let card = menu.view.view(cx, ids!(main_content)).area().rect(cx);
            assert!(card.pos.x >= 0.0 && card.pos.y >= 0.0, "card must stay in bounds: {card:?}");
            let actions = click_button(cx, menu, id);
            assert!(!menu.visible, "clicking {id:?} must close caption menu");
            assert!(
                actions.iter().any(predicate),
                "clicking {id:?} did not emit expected action"
            );
        };

        check(&mut cx, &mut menu, ids!(chats_item), |a| {
            matches!(a.downcast_ref(), Some(NavigationBarAction::GoToHome))
        });
        check(&mut cx, &mut menu, ids!(agents_item), |a| {
            matches!(a.downcast_ref(), Some(MiniAppsAction::OpenAgent))
        });
        check(&mut cx, &mut menu, ids!(contacts_item), |a| {
            matches!(a.downcast_ref(), Some(NavigationBarAction::GoToTab(SelectedTab::Contacts)))
        });
        check(&mut cx, &mut menu, ids!(moments_item), |a| {
            matches!(a.downcast_ref(), Some(MomentsAction::Open { author: None }))
        });
        check(&mut cx, &mut menu, ids!(mini_apps_item), |a| {
            matches!(a.downcast_ref(), Some(MiniAppsAction::Open))
        });
        check(&mut cx, &mut menu, ids!(file_transfer_item), |a| {
            matches!(a.downcast_ref(), Some(MomentsAction::FileTransfer))
        });
        check(&mut cx, &mut menu, ids!(settings_item), |a| {
            matches!(a.downcast_ref(), Some(NavigationBarAction::OpenSettings))
        });
        check(&mut cx, &mut menu, ids!(account_item), |a| {
            matches!(a.downcast_ref(), Some(AccountMenuAction::OpenDown { .. }))
        });
    }

    #[test]
    fn caption_menu_closes_on_outside_click_and_escape() {
        let (mut cx, mut menu) = make_menu();
        let container = Rect { pos: dvec2(0.0, 36.0), size: dvec2(1280.0, 764.0) };

        menu.show(&mut cx, dvec2(112.0, 40.0), container);
        draw_menu(&mut cx, &mut menu, dvec2(1280.0, 800.0));
        assert!(menu.visible);

        // Outside click closes menu.
        let outside = dvec2(900.0, 500.0);
        let down = Event::MouseDown(MouseDownEvent {
            button: MouseButton::PRIMARY,
            abs: outside,
            window_id: WindowId(0, 0),
            modifiers: KeyModifiers::default(),
            time: 0.0,
            handled: std::cell::Cell::new(Area::Empty),
        });
        let up = Event::MouseUp(MouseUpEvent {
            button: MouseButton::PRIMARY,
            abs: outside,
            window_id: WindowId(0, 0),
            modifiers: KeyModifiers::default(),
            time: 0.05,
        });
        menu.handle_event(&mut cx, &down, &mut Scope::empty());
        menu.handle_event(&mut cx, &up, &mut Scope::empty());
        assert!(!menu.visible, "outside click must close caption menu");

        // Escape closes menu.
        menu.show(&mut cx, dvec2(112.0, 40.0), container);
        draw_menu(&mut cx, &mut menu, dvec2(1280.0, 800.0));
        let esc = Event::KeyUp(KeyEvent {
            key_code: KeyCode::Escape,
            is_repeat: false,
            modifiers: KeyModifiers::default(),
            time: 0.1,
        });
        menu.handle_event(&mut cx, &esc, &mut Scope::empty());
        assert!(!menu.visible, "Escape must close caption menu");
    }
}
