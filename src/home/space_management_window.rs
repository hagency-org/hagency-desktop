//! Hosts Space & Room Management in its own native OS window on desktop.
//!
//! Makepad creates an OS window as soon as a `Window` widget is instantiated.
//! `SpaceManagementWindowHost` lives directly under `Root`, instantiates
//! `SpaceManagementWindow` on demand when `SpaceManagementAction::Open` or
//! `ProjectRoom` fires on desktop, and drops it cleanly on `WindowClosed`.

use makepad_widgets::*;

use super::space_management::{SpaceManagementAction, SpaceManagementPanelWidgetRefExt};

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*

    mod.widgets.SpaceManagementWindow = Window {
        window.inner_size: vec2(820, 720)
        window.title: #(crate::i18n::tr("Rooms and spaces"))
        pass.clear_color: #FFFFFF00
        caption_bar +: {
            draw_bg.color: mod.widgets.RINX_PAGE
            caption_label +: {
                label +: {
                    draw_text +: { color: mod.widgets.RINX_INK }
                    text: #(crate::i18n::tr("Rooms and spaces")) i18n_text: "Rooms and spaces"
                }
            }
        }
        body +: {
            space_management_panel := SpaceManagementPanel {
                width: Fill
                height: Fill
                margin: 0
                navigation +: { visible: false height: 0 }
                navigation_divider +: { visible: false height: 0 }
                body +: {
                    padding: Inset{left: 24, right: 16, top: 14, bottom: 18}
                }
                draw_bg +: {
                    border_size: 0.0
                    border_radius: 0.0
                }
            }
        }
    }

    mod.widgets.SpaceManagementWindowHost = #(SpaceManagementWindowHost::register_widget(vm)) {}
}

#[derive(Script, WidgetRef, WidgetRegister)]
pub struct SpaceManagementWindowHost {
    #[uid]
    uid: WidgetUid,
    #[source]
    source: ScriptObjectRef,
    #[rust]
    area: Area,
    #[rust]
    window: Option<WidgetRef>,
    #[rust]
    closing: bool,
    #[rust]
    focused: bool,
}

impl ScriptHook for SpaceManagementWindowHost {
    fn on_after_apply(
        &mut self,
        vm: &mut ScriptVm,
        apply: &Apply,
        scope: &mut Scope,
        _value: ScriptValue,
    ) {
        if apply.is_script_reapply() {
            if let Some(window) = &mut self.window {
                let value = script_eval!(vm, { mod.widgets.SpaceManagementWindow {} });
                window.script_apply(vm, apply, scope, value);
            }
        }
    }
}

impl WidgetNode for SpaceManagementWindowHost {
    fn widget_uid(&self) -> WidgetUid {
        self.uid
    }
    fn area(&self) -> Area {
        self.area
    }
    fn walk(&mut self, _cx: &mut Cx) -> Walk {
        Walk::default()
    }
    fn redraw(&mut self, cx: &mut Cx) {
        if let Some(window) = self.window.as_ref() {
            window.redraw(cx);
        }
    }
    fn children(&self, visit: &mut dyn FnMut(LiveId, WidgetRef)) {
        if let Some(window) = self.window.as_ref() {
            visit(id!(space_management_window), window.clone());
        }
    }
}

impl Widget for SpaceManagementWindowHost {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        let Some(window) = self.window.clone() else {
            return;
        };
        let window_id = window.as_window().window_id();
        match event {
            Event::WindowGotFocus(id) => {
                self.focused = Some(*id) == window_id;
                if self.focused {
                    window
                        .space_management_panel(cx, ids!(space_management_panel))
                        .refresh_silently(cx);
                }
            }
            Event::WindowLostFocus(id) if Some(*id) == window_id => self.focused = false,
            Event::MouseDown(e) => self.focused = Some(e.window_id) == window_id,
            Event::KeyDown(ke)
                if self.focused
                    && ke.modifiers.is_primary()
                    && !ke.modifiers.shift
                    && !ke.modifiers.alt
                    && ke.key_code == KeyCode::KeyW =>
            {
                self.close(cx);
                return;
            }
            Event::KeyDown(_)
            | Event::KeyUp(_)
            | Event::TextInput(_)
            | Event::BackPressed { .. }
                if !self.focused =>
            {
                return;
            }
            _ => {}
        }
        let closed = matches!(event, Event::WindowClosed(e) if Some(e.window_id) == window_id);
        crate::shared::secondary_window::handle_event(cx, &window, event, scope, window_id);
        if matches!(event, Event::LiveEdit) {
            sync_title(cx, &window, crate::i18n::language());
        }
        if closed {
            window
                .space_management_panel(cx, ids!(space_management_panel))
                .action(cx, ModalRef::default(), &SpaceManagementAction::Close);
            self.window = None;
            self.closing = false;
            self.focused = false;
            cx.widget_tree_mark_dirty(self.uid);
        }
    }

    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, _walk: Walk) -> DrawStep {
        if let Some(window) = self.window.as_ref() {
            crate::shared::secondary_window::draw(cx, window, scope)?;
        }
        DrawStep::done()
    }
}

impl SpaceManagementWindowHost {
    pub fn is_open(&self) -> bool {
        self.window.is_some() && !self.closing
    }

    pub fn action(&mut self, cx: &mut Cx, action: &SpaceManagementAction) {
        if matches!(action, SpaceManagementAction::Close) {
            self.close(cx);
            return;
        }
        if self.window.is_none() || self.closing {
            let window = cx.with_vm(|vm| {
                let template = vm.eval(script! { mod.widgets.SpaceManagementWindow });
                WidgetRef::script_from_value(vm, template)
            });
            sync_title(cx, &window, crate::i18n::language());
            self.window = Some(window);
            self.closing = false;
            self.focused = true;
            cx.widget_tree_mark_dirty(self.uid);
        } else if let Some(window) = self.window.as_ref() {
            window.as_window().set_visible(cx, true);
        }
        let window = self.window.clone().unwrap();
        window
            .space_management_panel(cx, ids!(space_management_panel))
            .action(cx, ModalRef::default(), action);
        window.redraw(cx);
    }

    pub fn close(&mut self, cx: &mut Cx) {
        let Some(window) = self.window.as_ref() else {
            return;
        };
        window
            .space_management_panel(cx, ids!(space_management_panel))
            .action(cx, ModalRef::default(), &SpaceManagementAction::Close);
        if !self.closing {
            if let Some(window_id) = window.as_window().window_id() {
                cx.push_unique_platform_op(CxOsOp::CloseWindow(window_id));
            }
            self.closing = true;
        }
    }
}

fn title(language: crate::i18n::Language) -> &'static str {
    crate::i18n::text_for(language, "Rooms and spaces")
}

fn sync_title(cx: &mut Cx, window: &WidgetRef, language: crate::i18n::Language) {
    window.as_window().set_title(cx, title(language));
}

impl SpaceManagementWindowHostRef {
    pub fn is_open(&self) -> bool {
        self.borrow().is_some_and(|inner| inner.is_open())
    }
    pub fn action(&self, cx: &mut Cx, action: &SpaceManagementAction) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.action(cx, action);
        }
    }
    pub fn close(&self, cx: &mut Cx) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.close(cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Language;

    #[test]
    fn space_management_window_title_follows_ui_language() {
        assert_eq!(title(Language::English), "Rooms and spaces");
        assert_eq!(title(Language::Chinese), "房间与空间");
        let source = include_str!("space_management_window.rs");
        assert!(source.contains("window.title: #(crate::i18n::tr(\"Rooms and spaces\"))"));
    }
}
