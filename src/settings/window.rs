//! Hosts the Settings center (`SettingsScreen`) in its own native OS window on desktop.
//!
//! Opening Settings on desktop (from the account menu, caption menu, or `Cmd+,` / `Ctrl+,`)
//! spawns a dedicated native OS window so users can configure notifications, encryption,
//! devices, and appearance alongside active chat rooms without replacing the main chat view.

use makepad_widgets::*;

use crate::{app::AppState, settings::settings_screen::SettingsScreenWidgetRefExt};

#[derive(Clone, Copy, Debug, Default)]
pub struct NativeSettingsWindowFlag(pub bool);

pub fn set_uses_native_window(cx: &mut Cx, enabled: bool) {
    cx.set_global(NativeSettingsWindowFlag(enabled));
}

pub fn uses_native_window(cx: &mut Cx) -> bool {
    cx.has_global::<NativeSettingsWindowFlag>() && cx.global::<NativeSettingsWindowFlag>().0
}

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*

    mod.widgets.SettingsWindow = Window {
        window.inner_size: vec2(860, 680)
        window.title: #(crate::i18n::tr("Settings"))
        pass.clear_color: #FFFFFF00
        caption_bar +: {
            draw_bg.color: mod.widgets.RINX_PAGE
            caption_label +: {
                label +: {
                    draw_text +: { color: mod.widgets.RINX_INK }
                    text: #(crate::i18n::tr("Settings")) i18n_text: "Settings"
                }
            }
        }
        body +: {
            settings_screen := SettingsScreen {}
        }
    }

    mod.widgets.SettingsWindowHost = #(SettingsWindowHost::register_widget(vm)) {}
}

#[derive(Script, WidgetRef, WidgetRegister)]
pub struct SettingsWindowHost {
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

impl ScriptHook for SettingsWindowHost {
    fn on_after_apply(
        &mut self,
        vm: &mut ScriptVm,
        apply: &Apply,
        scope: &mut Scope,
        _value: ScriptValue,
    ) {
        if apply.is_script_reapply() {
            if let Some(window) = &mut self.window {
                let value = script_eval!(vm, { mod.widgets.SettingsWindow {} });
                window.script_apply(vm, apply, scope, value);
            }
        }
    }
}

impl WidgetNode for SettingsWindowHost {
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
            visit(id!(settings_window), window.clone());
        }
    }
}

impl Widget for SettingsWindowHost {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        let Some(window) = self.window.clone() else {
            return;
        };
        let window_id = window.as_window().window_id();
        match event {
            Event::WindowGotFocus(id) => self.focused = Some(*id) == window_id,
            Event::WindowLostFocus(id) if Some(*id) == window_id => self.focused = false,
            Event::MouseDown(e) => self.focused = Some(e.window_id) == window_id,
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

impl SettingsWindowHost {
    pub fn is_open(&self) -> bool {
        self.window.is_some() && !self.closing
    }

    pub fn open(&mut self, cx: &mut Cx, app_state: &AppState, open_personal_info: bool) {
        if self.window.is_none() || self.closing {
            let window = cx.with_vm(|vm| {
                let template = vm.eval(script! { mod.widgets.SettingsWindow });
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
        let settings = window.settings_screen(cx, ids!(settings_screen));
        settings.populate(cx, None, app_state);
        if open_personal_info {
            settings.open_personal_info(cx);
        }
        window.redraw(cx);
    }

    pub fn close(&mut self, cx: &mut Cx) {
        let Some(window) = self.window.as_ref() else {
            return;
        };
        if !self.closing {
            if let Some(window_id) = window.as_window().window_id() {
                cx.push_unique_platform_op(CxOsOp::CloseWindow(window_id));
            }
            self.closing = true;
        }
    }
}

fn title(language: crate::i18n::Language) -> &'static str {
    crate::i18n::text_for(language, "Settings")
}

fn sync_title(cx: &mut Cx, window: &WidgetRef, language: crate::i18n::Language) {
    window.as_window().set_title(cx, title(language));
}

impl SettingsWindowHostRef {
    pub fn is_open(&self) -> bool {
        self.borrow().is_some_and(|inner| inner.is_open())
    }
    pub fn open(&self, cx: &mut Cx, app_state: &AppState, open_personal_info: bool) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.open(cx, app_state, open_personal_info);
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
    fn settings_window_title_follows_ui_language() {
        assert_eq!(title(Language::English), "Settings");
        assert_eq!(title(Language::Chinese), "设置");
        let source = include_str!("window.rs");
        assert!(source.contains("window.title: #(crate::i18n::tr(\"Settings\"))"));
    }
}
