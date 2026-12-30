//! UI widgets for searching messages in one or more rooms.

use makepad_widgets::*;

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*


    mod.widgets.SearchMessagesButton = set_type_default() do #(SearchMessagesButton::register_widget(vm)) {
        ..mod.widgets.RobrixNeutralIconButton
        width: Fit, height: mod.widgets.RINX_CTRL_MD
        min_height: 0
        flow: Flow.Right{wrap: false, row_align: RowAlign.Top}
        align: Align{x: 0.5, y: 0.5}
        margin: 0
        padding: Inset{left: 14, right: 14, top: 0, bottom: 0}
        spacing: 10
        grab_key_focus: false
        enabled: true
        draw_bg +: {
            border_size: 1.0
            border_radius: mod.widgets.RINX_RADIUS_SM
            color: mod.widgets.RINX_SURFACE
            color_hover: mod.widgets.RINX_HOVER
            color_down: mod.widgets.RINX_PRESSED
            color_disabled: mod.widgets.RINX_FIELD
            border_color: mod.widgets.RINX_BORDER
            border_color_hover: mod.widgets.RINX_BORDER_STRONG
            border_color_down: mod.widgets.RINX_BORDER_STRONG
            border_color_disabled: mod.widgets.RINX_BORDER
            color_2_hover: vec4(-1.0, -1.0, -1.0, -1.0)
            color_2_down: vec4(-1.0, -1.0, -1.0, -1.0)
            color_2_focus: vec4(-1.0, -1.0, -1.0, -1.0)
            color_2: vec4(-1.0, -1.0, -1.0, -1.0)
            border_color_2: vec4(-1.0, -1.0, -1.0, -1.0)
        }
        draw_icon +: {svg: (ICON_SEARCH), color: mod.widgets.RINX_INK_SECONDARY}
        icon_walk: Walk{width: mod.widgets.RINX_ICON_SM, height: mod.widgets.RINX_ICON_SM, margin: 0}
        label_walk: Walk{width: Fit, height: Fit}
        draw_text +: {
            ink_centered: false
            color: mod.widgets.RINX_INK
            color_hover: mod.widgets.RINX_INK
            color_down: mod.widgets.RINX_INK
            color_disabled: mod.widgets.RINX_DISABLED
            text_style: mod.widgets.REGULAR_TEXT {font_size: mod.widgets.RINX_FONT_MD}
        }
        text: #(crate::i18n::tr("Search Messages")) i18n_text: "Search Messages"
    }
}

use super::room_history::{HistoryFilter, RoomHistoryAction, opens_in_room};
use crate::app::SelectedRoom;

#[derive(Clone, Debug)]
pub struct FocusRoomSearch;

fn history_action(desktop: bool, selected: Option<&SelectedRoom>) -> RoomHistoryAction {
    let filter = HistoryFilter::Messages;
    match selected {
        Some(SelectedRoom::JoinedRoom { room_name_id })
        | Some(SelectedRoom::Thread { room_name_id, .. }) => {
            let room = room_name_id.clone();
            if opens_in_room(desktop, selected, &room) {
                RoomHistoryAction::OpenInRoom { room, filter }
            } else {
                RoomHistoryAction::Open { room, filter }
            }
        }
        _ => RoomHistoryAction::OpenGlobal { filter },
    }
}

#[derive(Script, ScriptHook, Widget)]
pub struct SearchMessagesButton {
    #[live]
    i18n_text: String,
    #[deref]
    button: Button,
}

impl Widget for SearchMessagesButton {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        self.button.handle_event(cx, event, scope);

        if let Event::Actions(actions) = event {
            if self.button.clicked(actions) {
                let selected = scope
                    .data
                    .get::<crate::app::AppState>()
                    .and_then(|app| app.selected_room.as_ref());
                let action = history_action(
                    super::home_screen::effective_is_desktop(cx),
                    selected,
                );
                cx.action(action);
            }
        }
    }
    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        self.button.draw_walk(cx, scope, walk)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_messages_button_opens_global_search_without_a_room() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut button = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            vm.bx.captured_errors = Some(Vec::new());
            let value = script_eval!(vm, {mod.widgets.SearchMessagesButton {}});
            let button = SearchMessagesButton::script_from_value(vm, value);
            assert!(vm.take_errors().is_empty());
            button
        });
        assert!(button.button.enabled());
        let actions = cx.capture_actions(|cx| {
            cx.widget_action(
                button.button.widget_uid(),
                ButtonAction::Clicked(Default::default()),
            )
        });
        let output = cx.capture_actions(|cx| {
            button.handle_event(cx, &Event::Actions(actions), &mut Scope::empty())
        });
        assert!(output.iter().any(|a| matches!(
            a.downcast_ref::<RoomHistoryAction>(),
            Some(RoomHistoryAction::OpenGlobal {
                filter: HistoryFilter::Messages
            })
        )));
    }

    #[test]
    fn search_messages_routes_by_layout_and_selection() {
        let room_name_id =
            crate::utils::RoomNameId::empty(matrix_sdk::ruma::owned_room_id!("!a:example.org"));
        let joined = SelectedRoom::JoinedRoom {
            room_name_id: room_name_id.clone(),
        };
        let thread = SelectedRoom::Thread {
            room_name_id,
            thread_root_event_id: matrix_sdk::ruma::owned_event_id!("$a"),
        };
        assert!(matches!(
            history_action(true, Some(&joined)),
            RoomHistoryAction::OpenInRoom {
                filter: HistoryFilter::Messages,
                ..
            }
        ));
        for (desktop, room) in [(false, &joined), (true, &thread)] {
            assert!(matches!(
                history_action(desktop, Some(room)),
                RoomHistoryAction::Open {
                    filter: HistoryFilter::Messages,
                    ..
                }
            ));
        }
        assert!(matches!(
            history_action(false, None),
            RoomHistoryAction::OpenGlobal {
                filter: HistoryFilter::Messages
            }
        ));
        assert!(matches!(
            history_action(true, None),
            RoomHistoryAction::OpenGlobal {
                filter: HistoryFilter::Messages
            }
        ));
    }
}
