//! UI widgets for searching messages in one or more rooms.

use makepad_widgets::*;

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*


    mod.widgets.SearchMessagesButton = set_type_default() do #(SearchMessagesButton::register_widget(vm)) {
        ..mod.widgets.RobrixNeutralIconButton
        width: Fit, height: 35
        enabled: true
        draw_icon +: {svg: (ICON_SEARCH), color: mod.widgets.RINX_MUTED}
        icon_walk: Walk{width: 16, height: 16}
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
