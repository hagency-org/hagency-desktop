//! A context menu that appears when the user right-clicks
//! or long-presses on a room in the room list.

use makepad_widgets::*;
use matrix_sdk::{ruma::{OwnedRoomId, RoomVersionId}, notification_settings::RoomNotificationMode};
use super::rooms_list::RoomNotificationModeUpdated;
use crate::{
    home::invite_modal::InviteModalAction,
    settings::app_preferences::preferred_receipt_type,
    shared::{
        context_menu::{ContextMenuClosed, expected_menu_size},
        slash_commands::{RoomSlashCommand, execute_room_slash_command},
    },
    sliding_sync::{MatrixRequest, submit_async_request},
    utils::RoomNameId,
};

/// Nothing here is conditionally shown, so keep these matching the DSL below.
const NUM_BUTTONS: usize = 15;
const NUM_DIVIDERS: usize = 3;

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*

    mod.widgets.RoomContextMenu = set_type_default() do #(RoomContextMenu::register_widget(vm)) {
        ..mod.widgets.SolidView

        visible: false,
        flow: Overlay,
        width: Fill,
        height: Fill,
        cursor: MouseCursor.Default,
        align: Align{x: 0, y: 0}

        show_bg: true
        draw_bg +: {
            color: #0000004d
        }

        main_content := mod.widgets.ContextMenuContent {
            mark_unread_button := mod.widgets.ContextMenuButton {
                draw_icon +: { svg: (ICON_CHECKMARK) }
                text: #(crate::i18n::tr("Mark as Unread")) i18n_text: "Mark as Unread"
            }

            favorite_button := mod.widgets.ContextMenuButton {
                draw_icon +: { svg: (ICON_PIN) }
                text: #(crate::i18n::tr("Favorite")) i18n_text: "Favorite"
            }
            hide_chat_button := mod.widgets.ContextMenuButton {text: #(crate::i18n::tr("Hide Chat")) i18n_text: "Hide Chat" draw_icon.svg: ICON_FORBIDDEN}
            delete_chat_button := mod.widgets.ContextMenuDangerButton {text: #(crate::i18n::tr("Delete Chat")) i18n_text: "Delete Chat" draw_icon.svg: ICON_TRASH}

            priority_button := mod.widgets.ContextMenuButton {
                draw_icon +: { svg: (ICON_TOMBSTONE) }
                text: #(crate::i18n::tr("Set Low Priority")) i18n_text: "Set Low Priority"
            }

            copy_link_button := mod.widgets.ContextMenuButton {
                draw_icon +: { svg: (ICON_LINK) }
                text: #(crate::i18n::tr("Copy Link to Room")) i18n_text: "Copy Link to Room"
            }

            divider1 := mod.widgets.ContextMenuDivider { }

            room_settings_button := mod.widgets.ContextMenuButton {
                draw_icon +: { svg: (ICON_SETTINGS) }
                text: #(crate::i18n::tr("Settings")) i18n_text: "Settings"
            }
            search_history_button := mod.widgets.ContextMenuButton {text: #(crate::i18n::tr("Search Chat History")) i18n_text: "Search Chat History" draw_icon.svg: ICON_SEARCH}
            shared_attachments_button := mod.widgets.ContextMenuButton {text: #(crate::i18n::tr("Shared Attachments")) i18n_text: "Shared Attachments" draw_icon.svg: ICON_COPY}

            notifications_button := mod.widgets.ContextMenuButton {
                draw_icon +: { svg: (ICON_BELL) }
                text: #(crate::i18n::tr("Notifications")) i18n_text: "Notifications"
            }

            invite_button := mod.widgets.ContextMenuButton {
                draw_icon +: { svg: (ICON_ADD_USER) }
                text: #(crate::i18n::tr("Invite")) i18n_text: "Invite"
            }

            toggle_direct_button := mod.widgets.ContextMenuButton {
                draw_icon +: { svg: (ICON_PEOPLE) }
                text: #(crate::i18n::tr("Convert to Direct Message")) i18n_text: "Convert to Direct Message"
            }

            upgrade_room_button := mod.widgets.ContextMenuButton {
                draw_icon +: { svg: (ICON_TOMBSTONE) }
                text: #(crate::i18n::tr("Upgrade Room Version…")) i18n_text: "Upgrade Room Version…"
            }

            divider2 := mod.widgets.ContextMenuDivider { }

            diagnostics_button := mod.widgets.ContextMenuButton {
                draw_icon +: { svg: (ICON_COPY) }
                text: #(crate::i18n::tr("Copy Room Diagnostics")) i18n_text: "Copy Room Diagnostics"
            }

            divider3 := mod.widgets.ContextMenuDivider { }

            leave_button := mod.widgets.ContextMenuDangerButton {
                draw_icon.svg: (ICON_LOGOUT)
                text: #(crate::i18n::tr("Leave Room")) i18n_text: "Leave Room"
            }

            notify_all := mod.widgets.ContextMenuButton {visible: false text: #(crate::i18n::tr("All Messages")) i18n_text: "All Messages"}
            notify_mentions := mod.widgets.ContextMenuButton {visible: false text: #(crate::i18n::tr("Mentions and Keywords")) i18n_text: "Mentions and Keywords"}
            notify_mute := mod.widgets.ContextMenuButton {visible: false text: #(crate::i18n::tr("Mute Notifications")) i18n_text: "Mute Notifications"}
            notify_default := mod.widgets.ContextMenuButton {visible: false text: #(crate::i18n::tr("Use Account Defaults")) i18n_text: "Use Account Defaults"}
            notify_back := mod.widgets.ContextMenuButton {visible: false text: #(crate::i18n::tr("Back")) i18n_text: "Back"}

            upgrade_v11 := mod.widgets.ContextMenuDangerButton {visible: false draw_icon.svg: (ICON_TOMBSTONE) text: #(crate::i18n::tr("Upgrade to Version 11")) i18n_text: "Upgrade to Version 11"}
            upgrade_v12 := mod.widgets.ContextMenuDangerButton {visible: false draw_icon.svg: (ICON_TOMBSTONE) text: #(crate::i18n::tr("Upgrade to Version 12")) i18n_text: "Upgrade to Version 12"}
            upgrade_back := mod.widgets.ContextMenuButton {visible: false text: #(crate::i18n::tr("Back")) i18n_text: "Back"}
        }
    }
}

/// Details needed to populate the room context menu.
#[derive(Clone, Debug)]
pub struct RoomContextMenuDetails {
    pub can_invite: bool,
    pub can_upgrade: bool,
    pub room_version: Option<RoomVersionId>,
    pub notification_mode: Option<RoomNotificationMode>,
    pub room_name_id: RoomNameId,
    pub is_favorite: bool,
    pub is_low_priority: bool,
    /// Whether the room has any unreads:
    /// messages, mentions, or the marked-unread state.
    pub has_unreads: bool,
}

/// Actions emitted from the RoomContextMenu widget, as they must be handled
/// by other widgets with more information (e.g., the RoomsList).
#[derive(Clone, Default, Debug)]
pub enum RoomContextMenuAction {
    Notifications(OwnedRoomId),
    OpenRoomSettings(RoomNameId),
    #[default]
    None,
}

#[derive(Script, ScriptHook, Widget)]
pub struct RoomContextMenu {
    #[deref] view: View,
    #[source] source: ScriptObjectRef,
    #[rust] details: Option<RoomContextMenuDetails>,
    #[rust] focus_after_draw: bool,
    #[rust] showing_notification_choices: bool,
    #[rust] showing_upgrade_choices: bool,
    #[rust] is_direct: bool,
}

impl Widget for RoomContextMenu {
    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        if self.details.is_none() {
            self.visible = false;
        };
        let step = self.view.draw_walk(cx, scope, walk);
        if self.visible {
            let main_content_area = self.view(cx, ids!(main_content)).area();
            cx.block_scrolling_except_within(main_content_area);
            if step.is_done() && self.focus_after_draw {
                cx.set_key_focus(self.view.area());
                self.focus_after_draw = false;
            }
        }
        step
    }

    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        if !self.visible { return; }
        self.view.handle_event(cx, event, scope);

        // Close logic similar to NewMessageContextMenu
        let area = self.view.area();
        let close_menu = {
            event.back_pressed()
            || matches!(event, Event::KeyDown(KeyEvent {key_code: KeyCode::Escape, ..}))
            || match event.hits_with_capture_overload(cx, area, true) {
                Hit::FingerUp(fue) if fue.is_over => {
                     !self.view(cx, ids!(main_content)).area().rect(cx).contains(fue.abs)
                }
                _ => false,
            }
        };

        if close_menu {
            self.close(cx);
            return;
        }

        self.widget_match_event(cx, event, scope);
    }
}

impl WidgetMatchEvent for RoomContextMenu {
    fn handle_actions(&mut self, cx: &mut Cx, actions: &Actions, _scope: &mut Scope) {
        for action in actions {
            if let Some(update) = action.downcast_ref::<crate::sliding_sync::UserPowerLevelsUpdated>() {
                if let Some(details) = self.details.as_mut()
                    && update.is_current_for(details.room_name_id.room_id())
                {
                    details.can_invite = update.power_levels.can_invite();
                    details.can_upgrade = update.power_levels.can_upgrade_room();
                    self.update_permission_gated_visibility(cx);
                }
            }
            if let Some(update) = action.downcast_ref::<RoomNotificationModeUpdated>() {
                if let Some(details) = self.details.as_mut() {
                    if details.room_name_id.room_id() == &update.room_id {
                        details.notification_mode = update.mode;
                        let details = details.clone();
                        self.update_buttons(cx, &details);
                    }
                }
            }
        }
        let Some(details) = self.details.as_ref() else { return };
        let mut close_menu = false;

        for (id, mode) in [
            (ids!(notify_all), Some(RoomNotificationMode::AllMessages)),
            (ids!(notify_mentions), Some(RoomNotificationMode::MentionsAndKeywordsOnly)),
            (ids!(notify_mute), Some(RoomNotificationMode::Mute)),
            (ids!(notify_default), None),
        ] {
            if self.button(cx, id).clicked(actions) {
                submit_async_request(MatrixRequest::SetRoomNotificationMode {room_id: details.room_name_id.room_id().clone(), mode});
                self.close(cx);
                return;
            }
        }
        if self.button(cx, ids!(notify_back)).clicked(actions) {
            self.show_notification_choices(cx, false);
            return;
        }
        for (id, version) in [
            (ids!(upgrade_v11), RoomVersionId::V11),
            (ids!(upgrade_v12), RoomVersionId::V12),
        ] {
            if self.button(cx, id).clicked(actions) {
                if !self.can_upgrade_to(&version) {
                    self.close(cx);
                    return;
                }
                let room_id = details.room_name_id.room_id().clone();
                let room_name = details.room_name_id.display().into_owned();
                let version_str = version.to_string();
                let target_version = version.clone();
                crate::shared::confirmation_modal::confirm_removal(
                    cx,
                    crate::shared::confirmation_modal::ConfirmationModalContent {
                        title_text: crate::i18n::tr("Upgrade Room Version?").into(),
                        body_text: crate::i18n::format(
                            "Upgrading \"{room}\" to Matrix room version {version} will permanently archive this room with a tombstone event and create a replacement room. This cannot be undone.",
                            &[("room", room_name), ("version", version_str)],
                        )
                        .into(),
                        accept_button_text: Some(crate::i18n::tr("Upgrade Room").into()),
                        on_accept_clicked: Some(Box::new(move |_cx| {
                            execute_room_slash_command(
                                room_id,
                                RoomSlashCommand::UpgradeRoom(target_version),
                            );
                        })),
                        ..Default::default()
                    },
                );
                self.close(cx);
                return;
            }
        }
        if self.button(cx, ids!(upgrade_back)).clicked(actions) {
            self.show_upgrade_choices(cx, false);
            return;
        }
        
        if self.button(cx, ids!(mark_unread_button)).clicked(actions) {
            if details.has_unreads {
                // Send a read receipt for the latest event to clear the unread counts.
                submit_async_request(MatrixRequest::MarkRoomAsRead {
                    room_id: details.room_name_id.room_id().clone(),
                    receipt_type: preferred_receipt_type(),
                });
            } else {
                submit_async_request(MatrixRequest::SetUnreadFlag {
                    room_id: details.room_name_id.room_id().clone(),
                    mark_as_unread: true,
                });
            }
            close_menu = true;
        }
        else if self.button(cx, ids!(favorite_button)).clicked(actions) {
            submit_async_request(MatrixRequest::SetIsFavorite {
                room_id: details.room_name_id.room_id().clone(),
                is_favorite: !details.is_favorite,
            });
            close_menu = true;
        }
        else if self.button(cx, ids!(search_history_button)).clicked(actions)
            || self.button(cx, ids!(shared_attachments_button)).clicked(actions)
        {
            let room = details.room_name_id.clone();
            let filter = if self.button(cx, ids!(search_history_button)).clicked(actions) {super::room_history::HistoryFilter::Messages} else {super::room_history::HistoryFilter::Media};
            // The room that is open shows its history itself, beside this list.
            let in_room = super::room_history::opens_in_room(
                super::home_screen::effective_is_desktop(cx),
                _scope.data.get::<crate::app::AppState>().and_then(|app| app.selected_room.as_ref()),
                &room,
            );
            cx.action(if in_room {
                super::room_history::RoomHistoryAction::OpenInRoom {room, filter}
            } else {
                super::room_history::RoomHistoryAction::Open {room, filter}
            });
            close_menu = true;
        }
        else if self.button(cx, ids!(hide_chat_button)).clicked(actions)
            || self.button(cx, ids!(delete_chat_button)).clicked(actions)
        {
            let room = details.room_name_id.room_id().clone();
            let timestamp = cx.get_global::<super::rooms_list::RoomsListRef>().latest_timestamp(&room);
            if self.button(cx, ids!(delete_chat_button)).clicked(actions) {
                super::chat_actions::confirm_delete(cx, room, timestamp);
            } else {
                super::chat_actions::hide(cx, room, timestamp, false);
            }
            close_menu = true;
        }
        else if self.button(cx, ids!(priority_button)).clicked(actions) {
            submit_async_request(MatrixRequest::SetIsLowPriority {
                room_id: details.room_name_id.room_id().clone(),
                is_low_priority: !details.is_low_priority,
            });
            close_menu = true;
        }
        else if self.button(cx, ids!(copy_link_button)).clicked(actions) {
            submit_async_request(MatrixRequest::GenerateMatrixLink {
                room_id: details.room_name_id.room_id().clone(),
                event_id: None,
                use_matrix_scheme: false,
                join_on_click: false,
            });
            close_menu = true;
        }
        else if self.button(cx, ids!(room_settings_button)).clicked(actions) {
            cx.action(RoomContextMenuAction::OpenRoomSettings(
                details.room_name_id.clone(),
            ));
            close_menu = true;
        }
        else if self.button(cx, ids!(notifications_button)).clicked(actions) {
            self.show_notification_choices(cx, true);
            return;
        }
        else if details.can_invite && self.button(cx, ids!(invite_button)).clicked(actions) {
            cx.action(InviteModalAction::Open(details.room_name_id.clone()));
            close_menu = true;
        }
        else if self.button(cx, ids!(toggle_direct_button)).clicked(actions) {
            let cmd = if self.is_direct {
                RoomSlashCommand::ConvertToRoom
            } else {
                RoomSlashCommand::ConvertToDm
            };
            execute_room_slash_command(details.room_name_id.room_id().clone(), cmd);
            close_menu = true;
        }
        else if self.can_upgrade_any() && self.button(cx, ids!(upgrade_room_button)).clicked(actions) {
            self.show_upgrade_choices(cx, true);
            return;
        }
        else if self.button(cx, ids!(diagnostics_button)).clicked(actions) {
            submit_async_request(MatrixRequest::GetRoomDiagnostics {
                room_id: details.room_name_id.room_id().clone(),
            });
            close_menu = true;
        }
        else if self.button(cx, ids!(leave_button)).clicked(actions) {
            use crate::join_leave_room_modal::{JoinLeaveRoomModalAction, JoinLeaveModalKind};
            use crate::room::BasicRoomDetails;
            let room_details = BasicRoomDetails::Name(details.room_name_id.clone());
            cx.action(JoinLeaveRoomModalAction::Open {
                kind: JoinLeaveModalKind::LeaveRoom(room_details),
                show_tip: false,
            });
            close_menu = true;
        }

        if close_menu {
            self.close(cx);
        }
    }
}

impl RoomContextMenu {
    pub fn is_currently_shown(&self, _cx: &mut Cx) -> bool {
        self.visible
    }

    pub fn show(&mut self, cx: &mut Cx, mut details: RoomContextMenuDetails) -> DVec2 {
        if details.room_version.is_none() {
            details.room_version = crate::sliding_sync::get_client()
                .and_then(|client| client.get_room(details.room_name_id.room_id()))
                .and_then(|room| room.create_content())
                .map(|create| create.room_version);
        }
        self.is_direct = if cx.has_global::<super::rooms_list::RoomsListRef>() {
            cx.get_global::<super::rooms_list::RoomsListRef>()
                .is_direct_room(details.room_name_id.room_id())
                .unwrap_or(false)
        } else {
            false
        };
        self.update_buttons(cx, &details);
        submit_async_request(MatrixRequest::GetRoomPowerLevels {room_id: details.room_name_id.room_id().clone()});
        self.details = Some(details);
        self.showing_upgrade_choices = false;
        self.show_notification_choices(cx, false);
        self.visible = true;
        self.focus_after_draw = true;
        let can_invite = self.details.as_ref().is_some_and(|d| d.can_invite);
        let can_upgrade = self.can_upgrade_any();
        let visible_buttons = NUM_BUTTONS
            .saturating_sub(usize::from(!can_invite))
            .saturating_sub(usize::from(!can_upgrade));
        expected_menu_size(visible_buttons, NUM_DIVIDERS)
    }

    fn can_upgrade_to(&self, target: &RoomVersionId) -> bool {
        self.details.as_ref().is_some_and(|details| {
            details.can_upgrade
                && crate::shared::slash_commands::is_valid_room_version_upgrade(
                    details.room_version.as_ref(),
                    target,
                )
        })
    }

    fn can_upgrade_any(&self) -> bool {
        self.can_upgrade_to(&RoomVersionId::V11) || self.can_upgrade_to(&RoomVersionId::V12)
    }

    fn set_main_items_visible(&mut self, cx: &mut Cx, visible: bool) {
        for id in [ids!(hide_chat_button), ids!(delete_chat_button)] {
            self.button(cx, id).set_visible(cx, visible);
        }
        for id in [
            ids!(mark_unread_button),
            ids!(favorite_button),
            ids!(priority_button),
            ids!(copy_link_button),
            ids!(room_settings_button),
            ids!(search_history_button),
            ids!(shared_attachments_button),
            ids!(notifications_button),
            ids!(invite_button),
            ids!(toggle_direct_button),
            ids!(upgrade_room_button),
            ids!(diagnostics_button),
            ids!(leave_button),
            ids!(divider1),
            ids!(divider2),
            ids!(divider3),
        ] {
            self.view.widget(cx, id).set_visible(cx, visible);
        }
    }

    fn show_notification_choices(&mut self, cx: &mut Cx, shown: bool) {
        self.showing_notification_choices = shown;
        if shown {
            self.showing_upgrade_choices = false;
        }
        self.focus_after_draw = true;
        self.set_main_items_visible(cx, !shown && !self.showing_upgrade_choices);
        for id in [ids!(notify_all), ids!(notify_mentions), ids!(notify_mute), ids!(notify_default), ids!(notify_back)] {
            self.view.button(cx, id).set_visible(cx, shown);
            self.view.button(cx, id).reset_hover(cx);
        }
        for id in [ids!(upgrade_v11), ids!(upgrade_v12), ids!(upgrade_back)] {
            self.view.button(cx, id).set_visible(cx, self.showing_upgrade_choices);
            self.view.button(cx, id).reset_hover(cx);
        }
        self.update_permission_gated_visibility(cx);
        self.redraw(cx);
    }

    fn show_upgrade_choices(&mut self, cx: &mut Cx, shown: bool) {
        self.showing_upgrade_choices = shown && self.can_upgrade_any();
        if self.showing_upgrade_choices {
            self.showing_notification_choices = false;
        }
        self.focus_after_draw = true;
        self.set_main_items_visible(cx, !self.showing_upgrade_choices && !self.showing_notification_choices);
        for id in [ids!(notify_all), ids!(notify_mentions), ids!(notify_mute), ids!(notify_default), ids!(notify_back)] {
            self.view.button(cx, id).set_visible(cx, self.showing_notification_choices);
            self.view.button(cx, id).reset_hover(cx);
        }
        for id in [ids!(upgrade_v11), ids!(upgrade_v12), ids!(upgrade_back)] {
            self.view.button(cx, id).set_visible(cx, self.showing_upgrade_choices);
            self.view.button(cx, id).reset_hover(cx);
        }
        self.update_permission_gated_visibility(cx);
        self.redraw(cx);
    }

    fn update_permission_gated_visibility(&mut self, cx: &mut Cx) {
        let can_invite = self.details.as_ref().is_some_and(|details| details.can_invite);
        let can_upgrade_v11 = self.can_upgrade_to(&RoomVersionId::V11);
        let can_upgrade_v12 = self.can_upgrade_to(&RoomVersionId::V12);
        let can_upgrade = can_upgrade_v11 || can_upgrade_v12;
        if self.showing_upgrade_choices && !can_upgrade {
            self.showing_upgrade_choices = false;
            self.set_main_items_visible(cx, !self.showing_notification_choices);
            self.view.button(cx, ids!(upgrade_back)).set_visible(cx, false);
        }
        let in_submenu = self.showing_notification_choices || self.showing_upgrade_choices;
        self.button(cx, ids!(invite_button)).set_visible(cx, can_invite && !in_submenu);
        self.button(cx, ids!(upgrade_room_button))
            .set_visible(cx, can_upgrade && !in_submenu);
        self.button(cx, ids!(upgrade_v11))
            .set_visible(cx, self.showing_upgrade_choices && can_upgrade_v11);
        self.button(cx, ids!(upgrade_v12))
            .set_visible(cx, self.showing_upgrade_choices && can_upgrade_v12);
        self.redraw(cx);
    }

    fn update_buttons(&mut self, cx: &mut Cx, details: &RoomContextMenuDetails) {
        for (id, mode, text) in [
            (ids!(notify_all), Some(RoomNotificationMode::AllMessages), crate::i18n::tr("All Messages")),
            (ids!(notify_mentions), Some(RoomNotificationMode::MentionsAndKeywordsOnly), crate::i18n::tr("Mentions and Keywords")),
            (ids!(notify_mute), Some(RoomNotificationMode::Mute), crate::i18n::tr("Mute Notifications")),
            (ids!(notify_default), None, crate::i18n::tr("Use Account Defaults")),
        ] {
            let label = if details.notification_mode == mode { format!("✓ {text}") } else { text.to_owned() };
            self.button(cx, id).set_text(cx, &label);
        }
        let mark_unread_button = self.button(cx, ids!(mark_unread_button));
        if details.has_unreads {
            mark_unread_button.set_text(cx, crate::i18n::tr("Mark as Read"));
        } else {
            mark_unread_button.set_text(cx, crate::i18n::tr("Mark as Unread"));
        }
        
        let favorite_button = self.button(cx, ids!(favorite_button));
        if details.is_favorite {
            favorite_button.set_text(cx, crate::i18n::tr("Un-favorite"));
        } else {
             favorite_button.set_text(cx, crate::i18n::tr("Favorite"));
        }

        let priority_button = self.button(cx, ids!(priority_button));
        if details.is_low_priority {
            priority_button.set_text(cx, crate::i18n::tr("Un-set Low Priority"));
        } else {
            priority_button.set_text(cx, crate::i18n::tr("Set Low Priority"));
        }
        
        let toggle_direct_button = self.button(cx, ids!(toggle_direct_button));
        if self.is_direct {
            toggle_direct_button.set_text(cx, crate::i18n::tr("Convert to Regular Room"));
        } else {
            toggle_direct_button.set_text(cx, crate::i18n::tr("Convert to Direct Message"));
        }

        // Reset hover states
        mark_unread_button.reset_hover(cx);
        favorite_button.reset_hover(cx);
        priority_button.reset_hover(cx);
        toggle_direct_button.reset_hover(cx);
        self.button(cx, ids!(upgrade_room_button)).reset_hover(cx);
        self.button(cx, ids!(copy_link_button)).reset_hover(cx);
        self.button(cx, ids!(room_settings_button)).reset_hover(cx);
        self.button(cx, ids!(notifications_button)).reset_hover(cx);
        self.button(cx, ids!(invite_button)).reset_hover(cx);
        self.button(cx, ids!(diagnostics_button)).reset_hover(cx);
        self.button(cx, ids!(leave_button)).reset_hover(cx);

        self.redraw(cx);
    }

    fn close(&mut self, cx: &mut Cx) {
        self.visible = false;
        self.details = None;
        self.focus_after_draw = false;
        self.showing_notification_choices = false;
        self.showing_upgrade_choices = false;
        cx.revert_key_focus();
        cx.unblock_scrolling();
        cx.action(ContextMenuClosed);
        cx.clear_all_hovers();
        self.redraw(cx);
    }
}

#[cfg(test)]
mod invite_permission_tests {
    use super::*;
    use crate::sliding_sync::{UserPowerLevels, UserPowerLevelsUpdated};

    #[test]
    fn denied_and_revoked_invites_stay_hidden_after_notification_submenus() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut menu = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            let value = script_eval!(vm, {mod.widgets.RoomContextMenu {}});
            RoomContextMenu::script_from_value(vm, value)
        });
        let room = ruma::room_id!("!room:test").to_owned();
        menu.show(&mut cx, RoomContextMenuDetails {
            room_name_id: RoomNameId::empty(room.clone()), can_invite: false,
            can_upgrade: false, room_version: Some(RoomVersionId::V10),
            notification_mode: None, is_favorite: false, is_low_priority: false, has_unreads: false,
        });
        assert!(!menu.button(&cx, ids!(upgrade_room_button)).visible());
        for shown in [true, false] {
            menu.show_notification_choices(&mut cx, shown);
            assert!(!menu.button(&cx, ids!(invite_button)).visible());
            assert!(!menu.button(&cx, ids!(upgrade_room_button)).visible());
        }
        let epoch = crate::account_session::epoch();
        for (room_id, event_epoch, powers, visible) in [
            (ruma::room_id!("!other:test").to_owned(), epoch, UserPowerLevels::Invite, false),
            (room.clone(), epoch.wrapping_add(1), UserPowerLevels::Invite, false),
            (room.clone(), epoch, UserPowerLevels::Invite, true),
            (room.clone(), epoch, UserPowerLevels::empty(), false),
        ] {
            let actions = cx.capture_actions(|cx| cx.action(UserPowerLevelsUpdated {room_id, epoch: event_epoch, power_levels: powers}));
            menu.handle_actions(&mut cx, &actions, &mut Scope::empty());
            menu.show_notification_choices(&mut cx, true);
            menu.show_notification_choices(&mut cx, false);
            assert_eq!(menu.button(&cx, ids!(invite_button)).visible(), visible);
        }
    }

    #[test]
    fn clicking_settings_emits_open_room_settings_action_and_closes_menu() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut menu = cx.with_vm(|vm| {
            crate::theme::tests::install(vm, crate::theme::Selection::default());
            crate::app::register_widgets(vm);
            vm.bx.captured_errors = Some(Vec::new());
            let value = script_eval!(vm, {mod.widgets.RoomContextMenu {}});
            let menu = RoomContextMenu::script_from_value(vm, value);
            assert!(vm.take_errors().is_empty(), "RoomContextMenu DSL (including ICON_BELL) evaluates cleanly");
            menu
        });
        let room_name_id = RoomNameId::new(
            matrix_sdk::RoomDisplayName::Named("General".into()),
            ruma::room_id!("!settings-target:test").to_owned(),
        );
        menu.show(&mut cx, RoomContextMenuDetails {
            room_name_id: room_name_id.clone(),
            can_invite: true,
            can_upgrade: false,
            room_version: Some(RoomVersionId::V11),
            notification_mode: None,
            is_favorite: false,
            is_low_priority: false,
            has_unreads: false,
        });
        assert!(menu.is_currently_shown(&mut cx));
        let settings_uid = menu.button(&cx, ids!(room_settings_button)).widget_uid();
        let clicked = cx.capture_actions(|cx| {
            cx.widget_action(settings_uid, ButtonAction::Clicked(KeyModifiers::default()));
        });
        let emitted = cx.capture_actions(|cx| {
            menu.handle_actions(cx, &clicked, &mut Scope::empty());
        });
        assert!(!menu.is_currently_shown(&mut cx), "clicking Settings closes the context menu");
        assert!(
            emitted.iter().any(|action| matches!(
                action.downcast_ref::<RoomContextMenuAction>(),
                Some(RoomContextMenuAction::OpenRoomSettings(target)) if target.room_id() == room_name_id.room_id()
            )),
            "clicking Settings must emit RoomContextMenuAction::OpenRoomSettings with the target room"
        );
    }

    #[test]
    fn direct_toggle_label_and_upgrade_submenu_preserve_permissions() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut menu = cx.with_vm(|vm| {
            crate::theme::tests::install(vm, crate::theme::Selection::default());
            crate::app::register_widgets(vm);
            vm.bx.captured_errors = Some(Vec::new());
            let value = script_eval!(vm, { mod.widgets.RoomContextMenu {} });
            let menu = RoomContextMenu::script_from_value(vm, value);
            assert!(vm.take_errors().is_empty());
            menu
        });

        let details = RoomContextMenuDetails {
            room_name_id: RoomNameId::empty(ruma::room_id!("!manage:test").to_owned()),
            can_invite: false,
            can_upgrade: true,
            room_version: Some(RoomVersionId::V10),
            notification_mode: None,
            is_favorite: false,
            is_low_priority: false,
            has_unreads: false,
        };
        menu.show(&mut cx, details.clone());
        assert!(menu.button(&cx, ids!(upgrade_room_button)).visible());
        assert_eq!(
            menu.button(&cx, ids!(toggle_direct_button)).text(),
            crate::i18n::tr("Convert to Direct Message")
        );

        // When marked as DM, button label flips to "Convert to Regular Room".
        menu.is_direct = true;
        menu.update_buttons(&mut cx, &details);
        assert_eq!(
            menu.button(&cx, ids!(toggle_direct_button)).text(),
            crate::i18n::tr("Convert to Regular Room")
        );

        // Clicking Upgrade Room Version opens submenu and hides main items.
        let upgrade_uid = menu.button(&cx, ids!(upgrade_room_button)).widget_uid();
        let click_upgrade = cx.capture_actions(|cx| {
            cx.widget_action(upgrade_uid, ButtonAction::Clicked(KeyModifiers::default()));
        });
        menu.handle_actions(&mut cx, &click_upgrade, &mut Scope::empty());
        assert!(menu.is_currently_shown(&mut cx));
        assert!(menu.button(&cx, ids!(upgrade_v11)).visible());
        assert!(menu.button(&cx, ids!(upgrade_v12)).visible());
        assert!(menu.button(&cx, ids!(upgrade_back)).visible());
        assert!(!menu.button(&cx, ids!(toggle_direct_button)).visible());
        assert!(!menu.button(&cx, ids!(invite_button)).visible());

        // Clicking Back restores main menu and keeps invite_button hidden since can_invite == false.
        let back_uid = menu.button(&cx, ids!(upgrade_back)).widget_uid();
        let click_back = cx.capture_actions(|cx| {
            cx.widget_action(back_uid, ButtonAction::Clicked(KeyModifiers::default()));
        });
        menu.handle_actions(&mut cx, &click_back, &mut Scope::empty());
        assert!(!menu.button(&cx, ids!(upgrade_v11)).visible());
        assert!(menu.button(&cx, ids!(toggle_direct_button)).visible());
        assert!(menu.button(&cx, ids!(upgrade_room_button)).visible());
        assert!(!menu.button(&cx, ids!(invite_button)).visible());

        // Clicking an upgrade target routes through confirmation instead of immediately tombstoning.
        menu.handle_actions(&mut cx, &click_upgrade, &mut Scope::empty());
        let v12_uid = menu.button(&cx, ids!(upgrade_v12)).widget_uid();
        let click_v12 = cx.capture_actions(|cx| {
            cx.widget_action(v12_uid, ButtonAction::Clicked(KeyModifiers::default()));
        });
        let emitted = cx.capture_actions(|cx| {
            menu.handle_actions(cx, &click_v12, &mut Scope::empty());
        });
        assert!(!menu.is_currently_shown(&mut cx));
        assert!(
            emitted
                .iter()
                .any(|a| a.downcast_ref::<crate::app::ConfirmDeleteAction>().is_some()),
            "room upgrade must open confirmation modal before tombstoning"
        );

        // Room at v11 hides v11 downgrade/re-upgrade and only offers v12.
        menu.show(
            &mut cx,
            RoomContextMenuDetails {
                room_version: Some(RoomVersionId::V11),
                ..details.clone()
            },
        );
        assert!(menu.button(&cx, ids!(upgrade_room_button)).visible());
        menu.handle_actions(&mut cx, &click_upgrade, &mut Scope::empty());
        assert!(!menu.button(&cx, ids!(upgrade_v11)).visible());
        assert!(menu.button(&cx, ids!(upgrade_v12)).visible());

        // Room already at v12 hides Upgrade Room Version completely.
        menu.show(
            &mut cx,
            RoomContextMenuDetails {
                room_version: Some(RoomVersionId::V12),
                ..details
            },
        );
        assert!(!menu.button(&cx, ids!(upgrade_room_button)).visible());
    }
}

impl RoomContextMenuRef {
    pub fn is_currently_shown(&self, cx: &mut Cx) -> bool {
        let Some(inner) = self.borrow() else { return false };
        inner.is_currently_shown(cx)
    }

    pub fn show(&self, cx: &mut Cx, details: RoomContextMenuDetails) -> DVec2 {
        let Some(mut inner) = self.borrow_mut() else { return DVec2::default()};
        inner.show(cx, details)
    }
}
