use makepad_widgets::*;
use crate::home::navigation_tab_bar::NavigationBarAction;

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*

    let WelcomeCommandTile = mod.widgets.RobrixNeutralIconButton {
        width: Fill
        height: 38
        min_height: 0
        flow: Flow.Right{wrap: false, row_align: RowAlign.Top}
        align: Align{x: 0.0, y: 0.5}
        padding: Inset{left: 14, right: 14, top: 0, bottom: 0}
        spacing: 10
        draw_bg +: {
            border_size: 1.0
            border_radius: mod.widgets.RINX_RADIUS_SM
            color: mod.widgets.RINX_SURFACE
            color_hover: mod.widgets.RINX_HOVER
            color_down: mod.widgets.RINX_PRESSED
            border_color: mod.widgets.RINX_BORDER
            border_color_hover: mod.widgets.RINX_BORDER_STRONG
            border_color_down: mod.widgets.RINX_BORDER_STRONG
        }
        draw_icon.color: mod.widgets.RINX_INK_SECONDARY
        icon_walk: Walk{width: mod.widgets.RINX_ICON_SM, height: mod.widgets.RINX_ICON_SM, margin: 0}
        draw_text +: {
            ink_centered: false
            color: mod.widgets.RINX_INK
            color_hover: mod.widgets.RINX_INK
            color_down: mod.widgets.RINX_INK
            text_style: mod.widgets.REGULAR_TEXT {font_size: mod.widgets.RINX_FONT_MD}
        }
    }

    mod.widgets.WelcomeScreen = #(WelcomeScreen::register_widget(vm)) {
        width: Fill height: Fill flow: Down
        align: Align{x: 0.5 y: 0.45}
        padding: Inset{left: 32, right: 32, top: 24, bottom: 24}
        spacing: 0
        show_bg: true
        draw_bg.color: mod.widgets.RINX_PAGE

        hero_shell := View {
            width: Fill { max: 368 }
            height: Fit
            flow: Down
            align: Align{x: 0.5}
            spacing: 22

            header_group := View {
                width: Fill height: Fit flow: Down align: Align{x: 0.5} spacing: 10

                RoundedView {
                    width: 38 height: 38 align: Align{x: 0.5 y: 0.5}
                    draw_bg +: {
                        color: mod.widgets.RINX_SURFACE
                        border_color: mod.widgets.RINX_BORDER
                        border_size: 1.0
                        border_radius: mod.widgets.RINX_RADIUS_MD
                    }
                    Icon {
                        icon_walk: Walk{width: 18 height: 18}
                        draw_icon +: {svg: ICON_ROBOT color: mod.widgets.RINX_ACCENT}
                    }
                }

                title := Label {
                    width: Fit height: Fit
                    align: Align{x: 0.5}
                    text: #(crate::i18n::tr("Welcome to Hagency")) i18n_text: "Welcome to Hagency"
                    draw_text +: {color: mod.widgets.RINX_INK text_style: theme.font_bold {font_size: mod.widgets.RINX_FONT_XL}}
                }

                description := Label {
                    width: Fill height: Fit flow: Flow.Right{wrap: true}
                    align: Align{x: 0.5}
                    text: "Select a conversation on the left, or choose an action below."
                    draw_text +: {color: mod.widgets.RINX_INK_TERTIARY text_style: theme.font_regular {font_size: mod.widgets.RINX_FONT_MD, line_spacing: 1.4}}
                }
            }

            actions_grid := View {
                width: Fill height: Fit flow: Down spacing: 8
                View {
                    width: Fill height: Fit flow: Right spacing: 8
                    open_agent := WelcomeCommandTile {
                        draw_icon +: {svg: ICON_ROBOT color: mod.widgets.RINX_ACCENT}
                        text: #(crate::i18n::tr("Open Agent")) i18n_text: "Open Agent"
                    }
                    new_chat := WelcomeCommandTile {
                        draw_icon.svg: ICON_ADD_USER
                        text: #(crate::i18n::tr("New chat")) i18n_text: "New chat"
                    }
                }
                View {
                    width: Fill height: Fit flow: Right spacing: 8
                    explore := WelcomeCommandTile {
                        draw_icon.svg: ICON_GLOBE
                        text: #(crate::i18n::tr("Explore rooms")) i18n_text: "Explore rooms"
                    }
                    search_messages := mod.widgets.SearchMessagesButton {
                        width: Fill
                        height: 38
                        align: Align{x: 0.0, y: 0.5}
                    }
                }
            }

            create_agent := mod.widgets.CreateAgentCta {}
        }
    }
}

#[derive(Script, ScriptHook, Widget)]
pub struct WelcomeScreen {
    #[source] source: ScriptObjectRef,
    #[deref] view: View,
}
impl Widget for WelcomeScreen {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        self.view.handle_event(cx, event, scope);
        if let Event::Actions(actions) = event {
            if self.view.button(cx, ids!(open_agent)).clicked(actions) {
                cx.action(crate::miniapps::MiniAppsAction::OpenAgent);
            }
            if self.view.button(cx, ids!(new_chat)).clicked(actions) {
                cx.action(NavigationBarAction::NewChat);
            }
            if self.view.button(cx, ids!(explore)).clicked(actions) {
                cx.action(NavigationBarAction::GoToAddRoom);
            }
        }
    }
    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        // Learn once whether this account has an Agent, so "Open Agent" can lead a first-timer to Create agent.
        crate::hagency::agent_presence::refresh();
        let zh = crate::i18n::language() == crate::i18n::Language::Chinese;
        self.view.label(cx, ids!(description)).set_text(
            cx,
            if zh {
                "选择左侧会话开始聊天，或使用下方快捷操作"
            } else {
                "Select a conversation on the left, or choose an action below"
            },
        );
        self.view.draw_walk(cx, scope, walk)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chat_empty_state_has_real_new_chat_and_explore_actions() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut screen = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm); crate::app::register_widgets(vm);
            vm.bx.captured_errors = Some(Vec::new());
            let value = script_eval!(vm, {mod.widgets.WelcomeScreen {}});
            let screen = WelcomeScreen::script_from_value(vm, value);
            assert!(vm.take_errors().is_empty()); screen
        });
        assert_eq!(screen.view.label(&mut cx, ids!(title)).text(), crate::i18n::tr("Welcome to Hagency"));
        let uid = screen.view.button(&mut cx, ids!(open_agent)).widget_uid();
        let actions = cx.capture_actions(|cx| cx.widget_action(uid, ButtonAction::Clicked(KeyModifiers::default())));
        let emitted = cx.capture_actions(|cx| screen.handle_event(cx, &Event::Actions(actions), &mut Scope::empty()));
        assert!(emitted.iter().any(|a| matches!(a.downcast_ref::<crate::miniapps::MiniAppsAction>(), Some(crate::miniapps::MiniAppsAction::OpenAgent))));
        for (button, contacts) in [(id!(new_chat), true), (id!(explore), false)] {
            let uid = screen.view.button(&mut cx, &[button]).widget_uid();
            let actions = cx.capture_actions(|cx| cx.widget_action(uid, ButtonAction::Clicked(KeyModifiers::default())));
            let emitted = cx.capture_actions(|cx| screen.handle_event(cx, &Event::Actions(actions), &mut Scope::empty()));
            assert!(emitted.iter().any(|a| match a.downcast_ref::<NavigationBarAction>() {
                Some(NavigationBarAction::NewChat) => contacts,
                Some(NavigationBarAction::GoToAddRoom) => !contacts,
                _ => false,
            }));
        }
    }
}
