//! Mobile room information backed by the current Matrix room and push rules.

use makepad_widgets::*;
use crate::home::room_memory::panel::RoomMemoryPanelWidgetExt;
use crate::home::room_skills::panel::RoomSkillsPanelWidgetExt;
use rustc_hash::FxHashMap;
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use matrix_sdk::{
    notification_settings::RoomNotificationMode,
    ruma::{events::{room::power_levels::RoomPowerLevels, StateEventType}, OwnedMxcUri, OwnedRoomId, OwnedUserId, UserId},
    RoomMemberships,
};

use crate::{
    home::{invite_modal::InviteModalAction, rooms_list::RoomNotificationModeUpdated},
    logout::logout_confirm_modal::LogoutAction,
    moderation::{MemberAbilitiesInvalidated, MemberAction, MemberModeration},
    moderation_modal::{ModerationModalAction, ModerationRequest},
    profile::user_profile::{ShowUserProfileAction, UserProfile, UserProfileAndRoomId},
    shared::{
        avatar::{AvatarState, AvatarWidgetRefExt},
        navigation_bar_button::{NavigationBarButton, NavigationBarButtonWidgetRefExt, NavigationBarButtonWidgetExt},
        popup_list::{enqueue_popup_notification, PopupKind},
    },
    sliding_sync::{
        current_user_id, get_client, spawn_async_task, submit_async_request, MatrixRequest,
    },
    utils::RoomNameId,
};
// TODO(R4): over budget; the Add agent picker (request_agents, finish_agent_request,
// the agent_picker_modal) belongs in add_agent_picker, split along that seam.
pub(super) mod add_agent_picker;
mod encryption;
pub mod room_admin;
// Mounted here so parallel Wave 1 work stays conflict-free without touching `src/home/mod.rs`.
// Top-level Wave 1 integration can relocate these `pub mod` items into `src/home/mod.rs`.
#[path = "pinned_messages_bar.rs"]
pub mod pinned_messages_bar;
#[path = "room_threads_panel.rs"]
pub mod room_threads_panel;

use self::room_threads_panel::RoomThreadsPanelWidgetExt;

pub fn script_mod(vm: &mut ScriptVm) {
    pinned_messages_bar::script_mod(vm);
    room_threads_panel::script_mod(vm);
    dsl::script_mod(vm);
}

mod dsl {
    use super::MobileChatInfo;
    use makepad_widgets::*;

    script_mod! {
        use mod.prelude.widgets.*
        use mod.widgets.*

        let InfoMemberCell = NavigationBarButton {
            width: 64 height: 84 flow: Down spacing: 2
            padding: Inset{top: 4 bottom: 4 left: 2 right: 2}
            align: Align{x: 0.5 y: 0.0}
            draw_bg +: {color_hover: mod.widgets.RINX_HOVER color_active: mod.widgets.RINX_HOVER border_radius: 6}
            face := View {width: 48 height: 46 flow: Overlay
                photo := View {width: 40 height: 40 margin: Inset{left: 4 top: 6}
                    avatar := mod.widgets.MobileAvatar {width: 40 height: 40}
                }
                tile := RoundedView {visible: false width: 40 height: 40 margin: Inset{left: 4 top: 6}
                    flow: Overlay align: Align{x: 0.5 y: 0.5}
                    draw_bg +: {color: mod.widgets.RINX_SURFACE border_radius: 5.0 border_size: 1.0 border_color: mod.widgets.RINX_DISABLED}
                    SolidView {width: 16 height: 2 draw_bg +: {color: instance(mod.widgets.RINX_MUTED)}}
                    upright := SolidView {width: 2 height: 16 draw_bg +: {color: instance(mod.widgets.RINX_MUTED)}}
                }
                badge := RoundedView {visible: false width: 16 height: 16 align: Align{x: 0.5 y: 0.5}
                    draw_bg +: {color: mod.widgets.RINX_DANGER_FG border_radius: 8.0}
                    SolidView {width: 8 height: 2 draw_bg +: {color: instance(mod.widgets.RINX_ON_ACCENT)}}
                }
            }
            name := Label {width: Fill height: Fit padding: 0 align: Align{x: 0.5} max_lines: 1 text_overflow: Ellipsis
                draw_text +: {color: mod.widgets.RINX_INK text_style: theme.font_regular {font_size: (10 * mod.widgets.RINX_TEXT_SCALE)}}}
            note := Label {width: Fill height: Fit padding: 0 align: Align{x: 0.5} max_lines: 1 text_overflow: Ellipsis
                draw_text +: {color: mod.widgets.RINX_MUTED text_style: theme.font_regular {font_size: (8 * mod.widgets.RINX_TEXT_SCALE)}}}
        }

        mod.widgets.MobileChatInfo = #(MobileChatInfo::register_widget(vm)) {
            ..mod.widgets.SolidView
            width: Fill height: Fill flow: Down
            draw_bg +: {color: instance(mod.widgets.MOBILE_BG)}
            summary := View {width: Fill height: Fit flow: Down
                summary_details := View {width: Fill height: Fit flow: Down spacing: 8 padding: Inset{left: 16 right: 16 top: 16 bottom: 4}
                    summary_name := Label {width: Fill height: Fit max_lines: 2 text_overflow: Ellipsis
                        draw_text +: {color: mod.widgets.RINX_INK text_style: theme.font_bold{font_size: (15 * mod.widgets.RINX_TEXT_SCALE)}}}
                    View {width: Fill height: 32 flow: Right spacing: 8 align: Align{y: 0.5}
                        summary_count := Label {width: Fill height: Fit draw_text +: {color: mod.widgets.RINX_MUTED text_style: theme.font_regular{font_size: (11 * mod.widgets.RINX_TEXT_SCALE)}}}
                        history_search := NavigationBarButton {width: 32 height: 32 padding: 7 tooltip_text: #(crate::i18n::tr("Search Chat History"))
                            Icon {icon_walk: Walk{width: 16 height: 16} draw_icon +: {svg: ICON_SEARCH color: mod.widgets.RINX_MUTED}}}
                        history_media := NavigationBarButton {width: 32 height: 32 padding: 7 tooltip_text: #(crate::i18n::tr("Shared Attachments"))
                            Icon {icon_walk: Walk{width: 16 height: 16} draw_icon +: {svg: ICON_ADD_ATTACHMENT color: mod.widgets.RINX_MUTED}}}
                    }
                }
            }
            status := Label {
                width: Fill height: Fit margin: 16
                flow: Flow.Right{wrap: true}
                draw_text +: {color: mod.widgets.RINX_MUTED text_style: theme.font_regular {font_size: (11 * mod.widgets.RINX_TEXT_SCALE)}}
            }
            retry := RobrixNeutralIconButton {visible: false text: #(crate::i18n::tr("Retry")) i18n_text: "Retry" height: 44 margin: 12}
            rename_panel := View {visible: false width: Fill height: Fit flow: Down padding: Inset{left: 16 right: 16 top: 12 bottom: 12} spacing: 10
                rename_back := RinxBackButton {}
                Label {width: Fill height: Fit text: #(crate::i18n::tr("Room name")) i18n_text: "Room name"
                    draw_text +: {color: mod.widgets.RINX_INK text_style: theme.font_bold{font_size: (12 * mod.widgets.RINX_TEXT_SCALE)}}}
                rename_input := RinxInput {width: Fill height: (44 * mod.widgets.RINX_TEXT_SCALE) padding: Inset{left: 12 right: 12 top: 10 bottom: 10}
                    draw_bg +: {border_size: 0 border_radius: 5} draw_text.text_style.font_size: (12 * mod.widgets.RINX_TEXT_SCALE)
                    empty_text: #(crate::i18n::tr("Room name")) i18n_empty_text: "Room name"}
                rename_status := Label {width: Fill height: Fit flow: Flow.Right{wrap: true} draw_text.color: mod.widgets.RINX_MUTED}
                rename_save := RobrixPositiveIconButton {text: #(crate::i18n::tr("Save")) i18n_text: "Save" width: Fill height: 40 padding: 10 spacing: 0 icon_walk: Walk{width: 0 height: 0}}
            }
            topic_panel := View {visible: false width: Fill height: Fit flow: Down padding: Inset{left: 16 right: 16 top: 12 bottom: 12} spacing: 10
                topic_back := RinxBackButton {}
                topic_panel_title := Label {width: Fill height: Fit text: #(crate::i18n::tr("Topic")) i18n_text: "Topic"
                    draw_text +: {color: mod.widgets.RINX_INK text_style: theme.font_bold{font_size: (12 * mod.widgets.RINX_TEXT_SCALE)}}}
                topic_input := RinxInput {width: Fill height: (88 * mod.widgets.RINX_TEXT_SCALE) padding: Inset{left: 12 right: 12 top: 10 bottom: 10}
                    is_multiline: true
                    draw_bg +: {border_size: 0 border_radius: 5} draw_text.text_style.font_size: (12 * mod.widgets.RINX_TEXT_SCALE)
                    empty_text: #(crate::i18n::tr("Topic")) i18n_empty_text: "Topic"}
                topic_status := Label {width: Fill height: Fit flow: Flow.Right{wrap: true} draw_text.color: mod.widgets.RINX_MUTED}
                topic_save := RobrixPositiveIconButton {text: #(crate::i18n::tr("Save")) i18n_text: "Save" width: Fill height: 40 padding: 10 spacing: 0 icon_walk: Walk{width: 0 height: 0}}
            }
            avatar_panel := View {visible: false width: Fill height: Fit flow: Down padding: Inset{left: 16 right: 16 top: 12 bottom: 12} spacing: 10
                avatar_back := RinxBackButton {}
                avatar_panel_title := Label {width: Fill height: Fit text: "Room photo"
                    draw_text +: {color: mod.widgets.RINX_INK text_style: theme.font_bold{font_size: (12 * mod.widgets.RINX_TEXT_SCALE)}}}
                View {width: Fill height: Fit align: Align{x: 0.5 y: 0.5} padding: Inset{top: 6 bottom: 6}
                    room_avatar_preview := mod.widgets.MobileAvatar {width: 72 height: 72}
                }
                avatar_status := Label {width: Fill height: Fit flow: Flow.Right{wrap: true} draw_text.color: mod.widgets.RINX_MUTED}
                avatar_upload := RobrixPositiveIconButton {text: "Upload photo" width: Fill height: 40 padding: 10 icon_walk: Walk{width: 14 height: 14} draw_icon.svg: ICON_UPLOAD}
                avatar_remove := RobrixNegativeIconButton {visible: false text: "Remove photo" width: Fill height: 38 padding: 10 spacing: 0 icon_walk: Walk{width: 0 height: 0}}
            }
            access_panel := View {visible: false width: Fill height: Fit flow: Down padding: Inset{left: 16 right: 16 top: 12 bottom: 12} spacing: 10
                access_back := RinxBackButton {}
                access_panel_title := Label {width: Fill height: Fit text: "Access & History"
                    draw_text +: {color: mod.widgets.RINX_INK text_style: theme.font_bold{font_size: (12 * mod.widgets.RINX_TEXT_SCALE)}}}
                join_rule_title := Label {width: Fill height: Fit text: "Join rules"
                    draw_text +: {color: mod.widgets.RINX_MUTED text_style: theme.font_bold{font_size: (10.5 * mod.widgets.RINX_TEXT_SCALE)}}}
                join_rule_dropdown := RobrixSettingsDropDown {width: Fill height: 40 margin: 0 labels: ["Invite only", "Knock (request to join)", "Public"]
                    popup_menu_position: PopupMenuPosition.BelowInput
                    popup_menu: RobrixSettingsPopupMenu {width: 248 menu_item: RobrixSettingsPopupMenuItem {height: 36}}}
                join_rule_save := RobrixPositiveIconButton {text: "Save join rule" width: Fill height: 36 padding: 8 spacing: 0 icon_walk: Walk{width: 0 height: 0}}
                history_title := Label {width: Fill height: Fit text: "History visibility"
                    draw_text +: {color: mod.widgets.RINX_MUTED text_style: theme.font_bold{font_size: (10.5 * mod.widgets.RINX_TEXT_SCALE)}}}
                history_visibility_dropdown := RobrixSettingsDropDown {width: Fill height: 40 margin: 0 labels: ["Shared (all members)", "Since invited", "Since joined", "World readable (public)"]
                    popup_menu_position: PopupMenuPosition.BelowInput
                    popup_menu: RobrixSettingsPopupMenu {width: 248 menu_item: RobrixSettingsPopupMenuItem {height: 36}}}
                history_visibility_save := RobrixPositiveIconButton {text: "Save history visibility" width: Fill height: 36 padding: 8 spacing: 0 icon_walk: Walk{width: 0 height: 0}}
                access_status := Label {width: Fill height: Fit flow: Flow.Right{wrap: true} draw_text.color: mod.widgets.RINX_MUTED}
            }
            roles_panel := View {visible: false width: Fill height: Fill flow: Down padding: Inset{left: 16 right: 16 top: 12 bottom: 16} spacing: 8
                roles_back := RinxBackButton {}
                roles_panel_title := Label {width: Fill height: Fit text: "Roles & Permissions"
                    draw_text +: {color: mod.widgets.RINX_INK text_style: theme.font_bold{font_size: (12 * mod.widgets.RINX_TEXT_SCALE)}}}
                roles_status := Label {width: Fill height: Fit flow: Flow.Right{wrap: true} draw_text.color: mod.widgets.RINX_MUTED}
                roles_list := PortalList {
                    width: Fill height: Fill flow: Down
                    RoleItem := mod.widgets.MobileSection {
                        row := NavigationBarButton {
                            width: Fill height: 48 flow: Right spacing: 8
                            padding: Inset{left: 12 right: 12} align: Align{y: 0.5}
                            draw_bg +: {color_hover: mod.widgets.RINX_HOVER color_active: mod.widgets.RINX_HOVER border_radius: 0}
                            member_name := Label {
                                width: Fill max_lines: 1 text_overflow: Ellipsis
                                draw_text +: {color: mod.widgets.RINX_INK text_style: theme.font_regular{font_size: (11.5 * mod.widgets.RINX_TEXT_SCALE)}}
                            }
                            role_badge := Label {
                                width: Fit max_lines: 1
                                draw_text +: {color: mod.widgets.RINX_ACCENT text_style: theme.font_bold{font_size: (10 * mod.widgets.RINX_TEXT_SCALE)}}
                            }
                        }
                        mod.widgets.MobileDivider {margin: Inset{left: 12}}
                    }
                    Filler := View {width: Fill height: 24}
                }
                role_editor := RoundedView {visible: false width: Fill height: Fit flow: Down spacing: 8
                    padding: Inset{left: 12 right: 12 top: 10 bottom: 10}
                    draw_bg +: {color: mod.widgets.RINX_SURFACE border_radius: 6.0 border_size: 1.0 border_color: mod.widgets.RINX_BORDER}
                    role_target_label := Label {width: Fill height: Fit flow: Flow.Right{wrap: true}
                        draw_text +: {color: mod.widgets.RINX_INK text_style: theme.font_bold{font_size: (11 * mod.widgets.RINX_TEXT_SCALE)}}}
                    role_presets_row := View {width: Fill height: Fit flow: Flow.Right{wrap: true} spacing: 6 wrap_spacing: 6
                        role_preset_admin := RobrixNeutralIconButton {width: Fit height: 30 padding: Inset{left: 10 right: 10 top: 0 bottom: 0} spacing: 0 icon_walk: Walk{width: 0 height: 0} text: "Admin (100)"}
                        role_preset_mod := RobrixNeutralIconButton {width: Fit height: 30 padding: Inset{left: 10 right: 10 top: 0 bottom: 0} spacing: 0 icon_walk: Walk{width: 0 height: 0} text: "Moderator (50)"}
                        role_preset_default := RobrixNeutralIconButton {width: Fit height: 30 padding: Inset{left: 10 right: 10 top: 0 bottom: 0} spacing: 0 icon_walk: Walk{width: 0 height: 0} text: "Member (0)"}
                    }
                    role_custom_row := View {width: Fill height: Fit flow: Right spacing: 6 align: Align{y: 0.5}
                        role_custom_input := RinxInput {width: Fill height: 34 padding: Inset{left: 8 right: 8 top: 6 bottom: 6}
                            draw_bg +: {border_size: 0 border_radius: 4} draw_text.text_style.font_size: (11 * mod.widgets.RINX_TEXT_SCALE)
                            empty_text: "Custom level (0-100)"}
                        role_custom_apply := RobrixPositiveIconButton {width: Fit height: 34 padding: Inset{left: 12 right: 12 top: 0 bottom: 0} spacing: 0 icon_walk: Walk{width: 0 height: 0} text: #(crate::i18n::tr("Apply")) i18n_text: "Apply"}
                    }
                }
            }
            knocks_panel := View {visible: false width: Fill height: Fill flow: Down padding: Inset{left: 16 right: 16 top: 12 bottom: 12} spacing: 8
                knocks_back := RinxBackButton {}
                knocks_panel_title := Label {width: Fill height: Fit text: "Pending Join Requests"
                    draw_text +: {color: mod.widgets.RINX_INK text_style: theme.font_bold{font_size: (12 * mod.widgets.RINX_TEXT_SCALE)}}}
                knocks_status := Label {width: Fill height: Fit flow: Flow.Right{wrap: true} draw_text.color: mod.widgets.RINX_MUTED}
                knocks_list := PortalList {
                    width: Fill height: Fill flow: Down
                    KnockItem := mod.widgets.MobileSection {
                        flow: Down padding: Inset{left: 12 right: 12 top: 10 bottom: 10} spacing: 6
                        knock_name := Label {width: Fill height: Fit max_lines: 1 text_overflow: Ellipsis
                            draw_text +: {color: mod.widgets.RINX_INK text_style: theme.font_bold{font_size: (11.5 * mod.widgets.RINX_TEXT_SCALE)}}}
                        knock_user_id := Label {width: Fill height: Fit max_lines: 1 text_overflow: Ellipsis
                            draw_text +: {color: mod.widgets.RINX_MUTED text_style: theme.font_regular{font_size: (9.5 * mod.widgets.RINX_TEXT_SCALE)}}}
                        knock_reason := Label {visible: false width: Fill height: Fit flow: Flow.Right{wrap: true}
                            draw_text +: {color: mod.widgets.RINX_INK text_style: theme.font_regular{font_size: (10.5 * mod.widgets.RINX_TEXT_SCALE)}}}
                        View {width: Fill height: Fit flow: Right spacing: 8
                            knock_approve := RobrixPositiveIconButton {width: Fill height: 32 padding: 6 icon_walk: Walk{width: 12 height: 12} draw_icon.svg: ICON_CHECKMARK text: "Approve"}
                            knock_reject := RobrixNegativeIconButton {width: Fill height: 32 padding: 6 icon_walk: Walk{width: 12 height: 12} draw_icon.svg: ICON_CLOSE text: "Reject"}
                        }
                        mod.widgets.MobileDivider {margin: Inset{left: 0 top: 4}}
                    }
                    Filler := View {width: Fill height: 24}
                }
            }
            nick_panel := View {visible: false width: Fill height: Fit flow: Down padding: Inset{left: 16 right: 16 top: 12 bottom: 12} spacing: 10
                nick_back := RinxBackButton {}
                Label {width: Fill height: Fit text: #(crate::i18n::tr("My nickname in this room")) i18n_text: "My nickname in this room"
                    draw_text +: {color: mod.widgets.RINX_INK text_style: theme.font_bold{font_size: (12 * mod.widgets.RINX_TEXT_SCALE)}}}
                Label {width: Fill height: Fit flow: Flow.Right{wrap: true}
                    text: #(crate::i18n::tr("Only this room shows this name. Leave it empty to use your account's name."))
                    i18n_text: "Only this room shows this name. Leave it empty to use your account's name."
                    draw_text +: {color: mod.widgets.RINX_MUTED text_style: theme.font_regular{font_size: (10 * mod.widgets.RINX_TEXT_SCALE)}}}
                nick_input := RinxInput {width: Fill height: (44 * mod.widgets.RINX_TEXT_SCALE) padding: Inset{left: 12 right: 12 top: 10 bottom: 10}
                    draw_bg +: {border_size: 0 border_radius: 5} draw_text.text_style.font_size: (12 * mod.widgets.RINX_TEXT_SCALE)
                    empty_text: #(crate::i18n::tr("Nickname")) i18n_empty_text: "Nickname"}
                nick_status := Label {width: Fill height: Fit flow: Flow.Right{wrap: true} draw_text.color: mod.widgets.RINX_MUTED}
                nick_save := RobrixPositiveIconButton {text: #(crate::i18n::tr("Save")) i18n_text: "Save" width: Fill height: 40 padding: 10 spacing: 0 icon_walk: Walk{width: 0 height: 0}}
            }
            services_panel := View {visible: false width: Fill height: Fit flow: Down padding: Inset{left: 16 right: 16 top: 12 bottom: 12} spacing: 10
                services_back := RinxBackButton {}
                Label {width: Fill height: Fit text: #(crate::i18n::tr("Room Agent services")) i18n_text: "Room Agent services"
                    draw_text +: {color: mod.widgets.RINX_INK text_style: theme.font_bold{font_size: (12 * mod.widgets.RINX_TEXT_SCALE)}}}
                Label {width: Fill height: Fit flow: Flow.Right{wrap: true}
                    text: #(crate::i18n::tr("Only your Agents connected to this Room are shown. Service settings apply to the selected Agent across its connected Rooms."))
                    i18n_text: "Only your Agents connected to this Room are shown. Service settings apply to the selected Agent across its connected Rooms."
                    draw_text +: {color: mod.widgets.RINX_MUTED text_style: theme.font_regular{font_size: (10 * mod.widgets.RINX_TEXT_SCALE)}}}
                services_status := Label {width: Fill height: Fit flow: Flow.Right{wrap: true} draw_text.color: mod.widgets.RINX_MUTED}
                room_services := RobrixSettingsDropDown {width: Fill height: 40 margin: 0 labels: ["Choose an Agent"]
                    popup_menu_position: PopupMenuPosition.BelowInput
                    popup_menu: RobrixSettingsPopupMenu {width: 256 menu_item: RobrixSettingsPopupMenuItem {height: 36}}}
                View {width: Fill height: 36 flow: Right spacing: 8
                    configure_service := RobrixNeutralIconButton {text: #(crate::i18n::tr("Open Service")) i18n_text: "Open Service" height: 36 padding: Inset{left: 10 right: 10 top: 0 bottom: 0} spacing: 0 width: Fill icon_walk: Walk{width: 0 height: 0}}
                    refresh_services := RobrixNeutralIconButton {text: #(crate::i18n::tr("Refresh")) i18n_text: "Refresh" height: 36 padding: Inset{left: 10 right: 10 top: 0 bottom: 0} spacing: 0 icon_walk: Walk{width: 0 height: 0}}
                }
            }
            memory_view := View {visible: false width: Fill height: Fill flow: Down
                View {width: Fill height: Fit padding: Inset{left: 16 right: 16 top: 12 bottom: 4}
                    memory_back := RinxBackButton {}
                }
                memory_panel := mod.widgets.RoomMemoryPanel {visible: true}
            }
            skills_view := View {visible: false width: Fill height: Fill flow: Down
                View {width: Fill height: Fit padding: Inset{left: 16 right: 16 top: 12 bottom: 4}
                    skills_back := RinxBackButton {}
                }
                skills_panel := mod.widgets.RoomSkillsPanel {visible: true}
            }
            threads_view := View {visible: false width: Fill height: Fill flow: Down
                View {width: Fill height: Fit padding: Inset{left: 16 right: 16 top: 12 bottom: 4}
                    threads_back := RinxBackButton {}
                }
                threads_panel := mod.widgets.RoomThreadsPanel {visible: true}
            }
            information_list := View {width: Fill height: Fill
                list := PortalList {
                    width: Fill height: Fill flow: Down
                    MemberRow := mod.widgets.MobileSection {
                        flow: Right padding: Inset{left: 12 right: 12}
                        c0 := InfoMemberCell {} c1 := InfoMemberCell {} c2 := InfoMemberCell {}
                        c3 := InfoMemberCell {} c4 := InfoMemberCell {} c5 := InfoMemberCell {}
                    }
                    AddChoice := mod.widgets.MobileSection {
                        flow: Right spacing: 6 padding: Inset{left: 12 right: 12 top: 4 bottom: 10}
                        invite_people := RobrixNeutralIconButton {text: #(crate::i18n::tr("Invite people")) i18n_text: "Invite people" width: Fill height: 32 padding: 6 spacing: 5
                            icon_walk: Walk{width: 14 height: 14} draw_icon.svg: ICON_ADD_USER}
                        invite_my_agent := RobrixNeutralIconButton {text: #(crate::i18n::tr("Add agent")) i18n_text: "Add agent" width: Fill height: 32 padding: 6 spacing: 5
                            icon_walk: Walk{width: 14 height: 14} draw_icon.svg: ICON_ROBOT}
                    }
                    Gap := View {width: Fill height: 8}
                    Encryption := mod.widgets.MobileSection {
                        flow: Down padding: Inset{left: 16 right: 16 top: 12 bottom: 12} spacing: 6
                        explanation := Label {width: Fill height: Fit flow: Flow.Right{wrap: true}
                            draw_text +: {color: mod.widgets.RINX_INK text_style: theme.font_regular{font_size: (11 * mod.widgets.RINX_TEXT_SCALE)}}}
                        enable := RobrixNeutralIconButton {width: Fill height: 34}
                        confirm := RobrixNeutralIconButton {width: Fill height: 34}
                        cancel := RobrixNeutralIconButton {width: Fill height: 34}
                        check := RobrixNeutralIconButton {width: Fill height: 34}
                    }
                    Topic := mod.widgets.MobileSection {
                        row := NavigationBarButton {
                            width: Fill height: Fit flow: Down
                            padding: Inset{left: 20 right: 20 top: 12 bottom: 12} spacing: 6 margin: 0
                            draw_bg +: {color_hover: mod.widgets.RINX_HOVER color_active: mod.widgets.RINX_HOVER border_radius: 0}
                            View {width: Fill height: Fit flow: Right spacing: 6 align: Align{y: 0.5}
                                Label {width: Fill text: #(crate::i18n::tr("Topic")) i18n_text: "Topic"
                                    draw_text +: {color: mod.widgets.RINX_MUTED text_style: theme.font_regular{font_size: (10 * mod.widgets.RINX_TEXT_SCALE)}}}
                                topic_chevron := View {visible: false width: Fit height: Fit
                                    Icon {
                                        icon_walk: Walk{width: 8 height: 13}
                                        draw_icon +: {color: mod.widgets.RINX_DISABLED svg: ICON_CHEVRON_RIGHT}
                                    }
                                }
                            }
                            topic := Label {width: Fill height: Fit flow: Flow.Right{wrap: true}
                                draw_text +: {color: mod.widgets.RINX_INK text_style: theme.font_regular{font_size: (11 * mod.widgets.RINX_TEXT_SCALE)}}}
                        }
                        mod.widgets.MobileDivider {margin: Inset{left: 20}}
                    }
                    Back := mod.widgets.MobileSection {
                        padding: Inset{left: 16 right: 16 top: 8 bottom: 8}
                        row := RinxBackButton {}
                    }
                    Action := mod.widgets.MobileSection {
                        row := NavigationBarButton {
                            width: Fill height: 56 flow: Right spacing: 10
                            padding: Inset{left: 20 right: 20} align: Align{y: 0.5}
                            draw_bg +: {color_hover: mod.widgets.RINX_HOVER color_active: mod.widgets.RINX_HOVER border_radius: 0}
                            title := Label {
                                width: Fill max_lines: 1 text_overflow: Ellipsis
                                draw_text +: {color: mod.widgets.RINX_INK text_style: theme.font_regular {font_size: (12.5 * mod.widgets.RINX_TEXT_SCALE)}}
                            }
                            value := Label {
                                max_lines: 1
                                draw_text +: {color: mod.widgets.RINX_MUTED text_style: theme.font_regular {font_size: (10 * mod.widgets.RINX_TEXT_SCALE)}}
                            }
                            chevron := View {width: Fit height: Fit
                                Icon {
                                    icon_walk: Walk{width: 8 height: 13}
                                    draw_icon +: {color: mod.widgets.RINX_DISABLED svg: ICON_CHEVRON_RIGHT}
                                }
                            }
                        }
                        mod.widgets.MobileDivider {margin: Inset{left: 20}}
                    }
                    Filler := View {height: 100 width: Fill}
                }
            }
            agent_picker_modal := Modal {
                content := SmallModal {
                    width: Fill { max: 480 }
                    title := ModalTitle {text: #(crate::i18n::tr("Add agent")) i18n_text: "Add agent"}
                    agent_room := ModalBody {margin: Inset{bottom: 12}}
                    my_agents := RobrixSettingsDropDown {width: Fill height: 40 margin: 0 labels: ["Choose my Agent"]
                        draw_bg.border_radius: 4
                        popup_menu_position: PopupMenuPosition.BelowInput
                        draw_text.text_style: theme.font_regular{font_size: (12 * mod.widgets.RINX_TEXT_SCALE)}
                        popup_max_height: 288.0
                    }
                    ModalBody {margin: Inset{top: 12}
                        text: #(crate::i18n::tr("Only available Agents are listed. If a pool Agent is missing, check its resource authorization in Agent → My Agents."))
                        i18n_text: "Only available Agents are listed. If a pool Agent is missing, check its resource authorization in Agent → My Agents."
                        draw_text.color: mod.widgets.RINX_MUTED
                    }
                    buttons_view := ModalButtonsRow {
                        close_agent_picker := RinxModalNeutralButton {
                            width: Fit{min: FitBound.Abs(108.0)}
                            text: #(crate::i18n::tr("Cancel")) i18n_text: "Cancel"
                            draw_icon.svg: ICON_FORBIDDEN
                        }
                        invite_selected_agent := RinxModalPositiveButton {
                            width: Fit{min: FitBound.Abs(108.0)}
                            text: #(crate::i18n::tr("Add agent")) i18n_text: "Add agent"
                            draw_icon.svg: ICON_ROBOT
                        }
                    }
                    agent_status := ModalBody {}
                    resume_agent_requests := RobrixNeutralIconButton {visible: false text: #(crate::i18n::tr("Resume original request in Agents")) i18n_text: "Resume original request in Agents" height: 40 margin: Inset{top: 12} icon_walk: Walk{width: 0 height: 0}}
                }
            }
        }
    }
}

/// The most member cells one row of the grid can hold: the `MemberRow` template has this many.
const MAX_COLUMNS: usize = 6;
/// The fewest cells in a row, however narrow the panel is.
const MIN_COLUMNS: usize = 4;
/// The narrowest and the widest a member cell may be.
const CELL_WIDTHS: (f64, f64) = (62.0, 84.0);
/// The grid's padding on each side, as in the `MemberRow` template.
const GRID_SIDE_PADDING: f64 = 12.0;

/// The cells of a `MemberRow`, left to right.
macro_rules! cell_ids {
    () => { [ids!(c0), ids!(c1), ids!(c2), ids!(c3), ids!(c4), ids!(c5)] };
}

/// How many member cells fit side by side in a panel this wide, and how wide each one is.
fn grid_columns(panel_width: f64) -> (usize, f64) {
    let available = (panel_width - 2.0 * GRID_SIDE_PADDING).max(MIN_COLUMNS as f64 * CELL_WIDTHS.0);
    let columns = ((available / CELL_WIDTHS.0) as usize).clamp(MIN_COLUMNS, MAX_COLUMNS);
    (columns, (available / columns as f64).min(CELL_WIDTHS.1).floor())
}

/// One cell of the member grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InfoCell { Member(usize), Add, Remove }

/// What a tap on a drawn grid cell acts on. A member is kept by profile, not by position,
/// so that a list that changed after the draw can't turn the tap to somebody else.
#[derive(Clone, Debug)]
enum CellTarget { Member(UserProfile), Add, Remove }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InfoRow {
    /// A row of the member grid, by the position of its first cell.
    Members(usize),
    AddChoice,
    Gap,
    Name,
    Topic,
    Notifications,
    Nickname,
    Memory,
    Skills,
    Mode(usize),
    Back,
    AgentServices,
    RoomAvatar,
    RoomAccess,
    MemberRoles,
    KnockRequests,
    Threads,
    Encryption,
    Filler,
}

/// The one page of room information, top to bottom: the member grid, which ends in the tile
/// that adds and, for a viewer who may remove members, the tile that removes; then the
/// room's name, its topic when it has one (or can be edited), and its settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct InfoPage {
    members: usize,
    /// Whether the viewer may remove at least one of the members.
    can_remove: bool,
    columns: usize,
    /// Whether the choice between inviting a person and adding an Agent is open.
    adding: bool,
    /// Whether the room has a topic to show (or the viewer may add one).
    topic: bool,
    /// Whether the notification modes are listed in place of the settings.
    choosing: bool,
    /// Whether one of the members is an Agent of the viewer's own.
    agents: bool,
    /// Whether room administration rows (avatar, access/history, roles, threads) are active.
    room_admin: bool,
    /// Whether pending knock join requests exist for this room.
    knock_requests: bool,
}
impl InfoPage {
    fn cells(&self) -> usize {
        self.members + 1 + usize::from(self.can_remove)
    }
    fn cell(&self, index: usize) -> Option<InfoCell> {
        if index < self.members {Some(InfoCell::Member(index))}
        else if index == self.members {Some(InfoCell::Add)}
        else if index == self.members + 1 && self.can_remove {Some(InfoCell::Remove)}
        else {None}
    }
    fn grid_rows(&self) -> usize {
        self.cells().div_ceil(self.columns.max(1))
    }
    fn admin_rows(&self) -> usize {
        if self.room_admin {
            4 + usize::from(self.knock_requests)
        } else {
            0
        }
    }
    fn rows(&self) -> usize {
        self.grid_rows() + usize::from(self.adding) + 2 + usize::from(self.topic)
            + if self.choosing {
                5
            } else {
                5 + usize::from(self.agents) + self.admin_rows()
            }
    }
    fn row(&self, index: usize) -> InfoRow {
        let grid = self.grid_rows();
        if index < grid {return InfoRow::Members(index * self.columns.max(1));}
        let mut index = index - grid;
        if self.adding {
            if index == 0 {return InfoRow::AddChoice;}
            index -= 1;
        }
        match index {
            0 => return InfoRow::Gap,
            1 => return InfoRow::Name,
            _ => index -= 2,
        }
        if self.topic {
            if index == 0 {return InfoRow::Topic;}
            index -= 1;
        }
        if self.choosing {
            return match index {
                0..=3 => InfoRow::Mode(index),
                4 => InfoRow::Back,
                _ => InfoRow::Filler,
            };
        }
        match index {
            0 => return InfoRow::Notifications,
            1 => return InfoRow::Nickname,
            2 => return InfoRow::Memory,
            3 => return InfoRow::Skills,
            _ => index -= 4,
        }
        if self.agents {
            if index == 0 {return InfoRow::AgentServices;}
            index -= 1;
        }
        if self.room_admin {
            match index {
                0 => return InfoRow::RoomAvatar,
                1 => return InfoRow::RoomAccess,
                2 => return InfoRow::MemberRoles,
                _ => index -= 3,
            }
            if self.knock_requests {
                if index == 0 {return InfoRow::KnockRequests;}
                index -= 1;
            }
            if index == 0 {return InfoRow::Threads;}
            index -= 1;
        }
        if index == 0 { InfoRow::Encryption } else { InfoRow::Filler }
    }
}

/// The members `viewer` may remove from the room: those in it whose power level is below the
/// viewer's, when the viewer's own level allows removing at all. The Hagency service is
/// never offered, because the room's Agents are invited through it.
fn removable_members(
    levels: &RoomPowerLevels, viewer: &UserId, members: &[UserProfile], banned: &HashSet<OwnedUserId>,
) -> HashSet<OwnedUserId> {
    members.iter().map(|member| &member.user_id)
        .filter(|user| !banned.contains(*user) && !is_hagency_service(user, viewer) && levels.user_can_kick_user(viewer, user))
        .cloned().collect()
}

/// Whether one of `members` is an Agent of `viewer`'s own, by what is known of who owns whom.
fn has_own_agent(members: &[UserProfile], owners: &HashMap<OwnedUserId, OwnedUserId>, viewer: &UserId) -> bool {
    members.iter().any(|member| owners.get(&member.user_id).is_some_and(|owner| owner == viewer))
}

/// The name `viewer` goes by in the room, when the room's member list gives one.
fn own_nickname<'a>(members: &'a [UserProfile], viewer: &UserId) -> &'a str {
    members.iter().find(|member| member.user_id == viewer).and_then(|member| member.username.as_deref()).unwrap_or("")
}

/// The room a row has for the room's name beside its title in the narrowest panel,
/// in half widths: a Latin letter takes about one, a Chinese character two.
const NAME_SHOWN: usize = 12;
/// `name`, cut to what a row has room for. The whole name is in the field that changes it.
fn shown_name(name: &str) -> String {
    let wide = |c: char| if c.is_ascii() {1} else {2};
    if name.chars().map(wide).sum::<usize>() <= NAME_SHOWN {return name.to_owned();}
    let mut room = NAME_SHOWN - 1;
    name.chars().take_while(|c| match room.checked_sub(wide(*c)) {
        Some(left) => {room = left; true}
        None => false,
    }).chain(['…']).collect()
}
#[derive(Clone, Debug)]
pub(crate) struct ChatMembershipChanged {
    pub room_id: OwnedRoomId,
    pub epoch: u64,
}

#[derive(Clone, Debug)]
struct ChatInfoData {
    room: RoomNameId,
    can_invite: bool,
    can_add_agent: bool,
    topic: String,
    members: Vec<UserProfile>,
    banned_members: HashSet<OwnedUserId>,
    /// The members the viewer may remove from the room.
    removable: HashSet<OwnedUserId>,
    /// Whether the viewer may change the room's name.
    can_rename: bool,
    /// Members who were invited but have not joined yet.
    invited: HashSet<OwnedUserId>,
    mode: Option<RoomNotificationMode>,
}


#[derive(Debug)]
struct MemberOwnershipLoaded {
    owner: OwnedUserId, origin: String, epoch: u64, room_id: OwnedRoomId, request: u64,
    result: Result<(HashMap<OwnedUserId, OwnedUserId>, bool), String>,
}
fn add_member_owners(owners: &mut HashMap<OwnedUserId, OwnedUserId>, conflicts: &mut HashSet<OwnedUserId>, rows: &serde_json::Value, fallback_owner: Option<&OwnedUserId>) {
    for row in rows.as_array().into_iter().flatten() {
        let Some(agent) = row["puppetMxid"].as_str().and_then(|id| OwnedUserId::try_from(id).ok()) else {continue;};
        let owner = row["ownerMxid"].as_str().and_then(|id| OwnedUserId::try_from(id).ok()).or_else(|| fallback_owner.cloned());
        let Some(owner) = owner else {continue;};
        if agent == owner || agent.localpart() == "_hagency_service" || conflicts.contains(&agent) {continue;}
        if owners.get(&agent).is_some_and(|old| old != &owner) {
            owners.remove(&agent);conflicts.insert(agent);
        } else {owners.insert(agent,owner);}
    }
}
/// "N members", plus how many invitations are still waiting.
fn member_count(data: &ChatInfoData) -> String {
    let invited = data.members.iter().filter(|p| data.invited.contains(&p.user_id)).count();
    let banned = data.members.iter().filter(|p| data.banned_members.contains(&p.user_id)).count();
    let joined = crate::i18n::format("{0} members", &[("0", data.members.len().saturating_sub(invited + banned).to_string())]);
    if invited == 0 {
        joined
    } else {
        format!("{joined} · {}", crate::i18n::format("{0} invited", &[("0", invited.to_string())]))
    }
}
/// Maximum number of rooms retained in the optimistic Stale-While-Revalidate cache.
const MAX_CACHED_ROOMS: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
struct AccountCachePin {
    owner: OwnedUserId,
    origin: String,
    epoch: u64,
}

#[derive(Clone, Debug)]
struct CachedChatInfo {
    data: ChatInfoData,
    admin: Option<room_admin::RoomAdminData>,
}

#[derive(Default)]
struct SharedChatInfoCache {
    pin: Option<AccountCachePin>,
    rooms: FxHashMap<OwnedRoomId, CachedChatInfo>,
}

fn shared_chat_info_cache() -> &'static Mutex<SharedChatInfoCache> {
    static CACHE: OnceLock<Mutex<SharedChatInfoCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(SharedChatInfoCache::default()))
}

fn clear_shared_chat_info_cache() {
    if let Ok(mut guard) = shared_chat_info_cache().lock() {
        guard.pin = None;
        guard.rooms.clear();
    }
}

fn lookup_shared_chat_info(pin: &AccountCachePin, room_id: &OwnedRoomId) -> Option<CachedChatInfo> {
    let mut guard = shared_chat_info_cache().lock().ok()?;
    if guard.pin.as_ref() != Some(pin) {
        guard.pin = Some(pin.clone());
        guard.rooms.clear();
        return None;
    }
    guard.rooms.get(room_id).cloned()
}

fn store_shared_chat_info(pin: &AccountCachePin, room_id: OwnedRoomId, entry: CachedChatInfo) {
    if let Ok(mut guard) = shared_chat_info_cache().lock() {
        if guard.pin.as_ref() != Some(pin) {
            guard.pin = Some(pin.clone());
            guard.rooms.clear();
        }
        if guard.rooms.len() >= MAX_CACHED_ROOMS && !guard.rooms.contains_key(&room_id) {
            if let Some(evict) = guard.rooms.keys().next().cloned() {
                guard.rooms.remove(&evict);
            }
        }
        guard.rooms.insert(room_id, entry);
    }
}

fn avatar_state_uri(state: &AvatarState) -> Option<&matrix_sdk::ruma::MxcUri> {
    match state {
        AvatarState::Known(Some(uri)) => Some(uri.as_ref()),
        AvatarState::Loaded(img) => Some(img.uri.as_ref()),
        _ => None,
    }
}

/// Structural equality check for diff-only UI refresh after background SWR revalidation.
fn chat_info_data_eq(a: &ChatInfoData, b: &ChatInfoData) -> bool {
    a.room.room_id() == b.room.room_id()
        && a.room.display() == b.room.display()
        && a.can_invite == b.can_invite
        && a.can_add_agent == b.can_add_agent
        && a.topic == b.topic
        && a.can_rename == b.can_rename
        && a.mode == b.mode
        && a.banned_members == b.banned_members
        && a.removable == b.removable
        && a.invited == b.invited
        && a.members.len() == b.members.len()
        && a.members.iter().zip(b.members.iter()).all(|(x, y)| {
            x.user_id == y.user_id
                && x.username == y.username
                && avatar_state_uri(&x.avatar_state) == avatar_state_uri(&y.avatar_state)
        })
}

/// Precomputes lowercase sort keys once (Schwartzian transform) to avoid O(N log N) allocations.
fn sort_members_fast(members: &mut Vec<UserProfile>, service_last: bool) {
    let mut keyed: Vec<(bool, String, usize)> = members
        .iter()
        .enumerate()
        .map(|(idx, p)| {
            (
                service_last && p.user_id.localpart() == "_hagency_service",
                p.displayable_name().to_lowercase(),
                idx,
            )
        })
        .collect();
    keyed.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| members[a.2].user_id.as_str().cmp(members[b.2].user_id.as_str()))
    });
    let mut slots: Vec<Option<UserProfile>> = members.drain(..).map(Some).collect();
    members.extend(keyed.into_iter().filter_map(|(_, _, idx)| slots[idx].take()));
}

fn group_members(members: &mut Vec<UserProfile>, owners: &HashMap<OwnedUserId, OwnedUserId>) -> HashSet<OwnedUserId> {
    // The Hagency service takes no part in the room's talk: it comes after everyone else.
    sort_members_fast(members, true);
    let present: HashSet<_> = members.iter().map(|p|p.user_id.clone()).collect();
    let grouped: HashSet<_> = members.iter().filter(|p|p.user_id.localpart() != "_hagency_service" && owners.get(&p.user_id).is_some_and(|owner| present.contains(owner) && !owners.contains_key(owner) && owner.localpart() != "_hagency_service" && *owner != p.user_id)).map(|p|p.user_id.clone()).collect();
    let mut ordered = Vec::with_capacity(members.len());
    for member in members.iter().filter(|p|!grouped.contains(&p.user_id)) {
        ordered.push(member.clone());
        ordered.extend(members.iter().filter(|p|grouped.contains(&p.user_id) && owners.get(&p.user_id) == Some(&member.user_id)).cloned());
    }
    *members = ordered;
    grouped
}
pub(crate) async fn fetch_member_owners(room: &str, owner: &OwnedUserId) -> Result<(HashMap<OwnedUserId, OwnedUserId>, bool), String> {
    use crate::hagency::{backend::Service,model::Command};
    let service = Service::for_current()?;
    let roster = service.execute(Command::Agents).await?;
    if roster["ownerMxid"].as_str() != Some(owner.as_str()) {return Err("matrix_account_changed".into());}
    let rows=roster["agents"].as_array().ok_or("room_discovery_unavailable")?;
    if rows.len()>128 {return Err("room_discovery_incomplete".into());}
    // TODO(R4): split member ownership loading (add_member_owners, group_members,
    // fetch_member_owners) out into home/chat_info_members.rs; this file is over budget.
    let mut owners = HashMap::new();let mut conflicts = HashSet::new();
    add_member_owners(&mut owners, &mut conflicts, &roster["agents"], Some(owner));
    // That roster holds the personal Agents only. The pool Agents this owner may place in
    // rooms are the owner's own as well, and are listed with the Agents that can join a room.
    let placeable = service.execute(Command::RoomAgents).await;
    if let Ok(placeable) = &placeable {add_member_owners(&mut owners, &mut conflicts, &placeable["agents"], Some(owner));}
    let incomplete = placeable.is_err() | match service.agents_for_registered_room(room).await {
        Ok(context) => {
            let project = context["projectId"].as_str().filter(|id|!id.is_empty()).ok_or("room_discovery_unavailable")?;
            match service.execute(Command::RoomRoster {project_id:project.into(),room_id:room.into()}).await {
                Ok(roster) if roster["agents"].as_array().is_some_and(|rows|rows.len()<=128) => {add_member_owners(&mut owners,&mut conflicts,&roster["agents"],None);false},
                Ok(_) => {makepad_widgets::warning!("Room roster too large to match Agent owners");true},
                Err(error) => {makepad_widgets::warning!("Room roster unavailable: {error}");true},
            }
        },
        // Private/non-project Rooms can still group this owner's known Agents.
        Err(error) if error == "room_project_registration_required" => false,
        Err(error) => {makepad_widgets::warning!("Room Agents unavailable: {error}");true},
    };
    if !conflicts.is_empty() {makepad_widgets::warning!("Agents claimed by two owners: {}", conflicts.len());}
    Ok((owners,incomplete || !conflicts.is_empty()))
}

#[derive(Debug)]
struct RoomAgentsLoaded {
    owner: OwnedUserId,
    origin: String,
    epoch: u64,
    room_id: OwnedRoomId,
    request: u64,
    binding: bool,
    result: Result<serde_json::Value, String>,
}
#[derive(Debug)]
struct RoomAgentsSlow {
    owner: OwnedUserId, origin: String, epoch: u64, room_id: OwnedRoomId,
    request: u64, binding: bool,
}
impl RoomAgentsSlow {
    fn call(&self) -> RoomAgentsLoaded {
        RoomAgentsLoaded {owner:self.owner.clone(),origin:self.origin.clone(),epoch:self.epoch,
            room_id:self.room_id.clone(),request:self.request,binding:self.binding,result:Err(String::new())}
    }
}

pub(crate) fn service_invitation_error(code: &str) -> Option<&'static str> {
    Some(match code {
        "service_invitation_denied" | "agent_service_invite_permission_required" => "The Hagency service needs permission to invite Agents. Ask a room administrator to allow it to invite members, then retry.",
        "agent_service_banned" => "The Hagency service is banned from this room. Ask a room administrator to unban it, then retry.",
        "matrix_permission_denied" => "You do not have permission to invite members to this room. Ask a room administrator to enable invitations.",
        _ => return None,
    })
}

pub(crate) fn agent_binding_error(code: &str) -> &'static str {
    if let Some(message) = service_invitation_error(code) { return message; }
    match code {
        "room_project_registration_required" => "This room could not be registered for your Agents: create an Agent first (Agent → Create agent), then add it here again.",
        crate::home::room_registration::SPACE_LINK_FAILED => "This room could not be linked under your Agent space. Make sure you are joined and retry Add agent.",
        crate::home::room_registration::DIRECT_CHAT => "Agents join group rooms, not direct chats. To work with your Agent privately, open its chat from My Agents.",
        "room_join_required" | "room_membership_required" => "Join this room and its Agent space before adding an Agent.",
        "agent_creation_denied" => "This space or room does not allow you to add Agents. Ask its owner to update the Agent permissions.",
        "agent_owner_binding_required" => "This Agent is not available to add. Check that it belongs to you and its resource authorization is still valid in Agent → My Agents.",
        "private_agent_owner_direct_only" => "This Agent is private and could not be made available to this Room yet. Adding it lets members of this Room @ it; retry Add agent.",
        "agent_retired" => "This Agent has been retired and cannot join another room.",
        "agent_command_recovery_required" => "An original binding request needs confirmation. Resume it in Agents.",
        "sign_in_required" | "matrix_account_changed" => "Your account session changed. Reopen this room after signing in.",
        "invalid_server_response" => "The server returned an invalid binding result. Retry to check the original request.",
        "agent_binding_suspended" => "The Agent could not join this room. Check its membership and room permissions, then check the request again.",
        _ => "Could not confirm the binding. Retry to check the original request; no duplicate Agent will be created.",
    }
}
/// The answer to a request to change the room's name: the new name, or why it wasn't set.
#[derive(Debug)]
struct RoomRenamed {
    owner: OwnedUserId,
    origin: String,
    epoch: u64,
    room_id: OwnedRoomId,
    request: u64,
    result: Result<String, String>,
}

/// The answer to a request to change the viewer's nickname in the room: the name the room
/// now shows for them, if any, or why it wasn't set.
#[derive(Debug)]
struct NicknameSet {
    owner: OwnedUserId,
    origin: String,
    epoch: u64,
    room_id: OwnedRoomId,
    request: u64,
    result: Result<Option<String>, String>,
}

#[derive(Debug)]
struct ChatInfoLoaded {
    owner: OwnedUserId,
    origin: String,
    epoch: u64,
    room_id: OwnedRoomId,
    request: u64,
    is_local_snapshot: bool,
    admin: Option<room_admin::RoomAdminData>,
    result: Result<ChatInfoData, String>,
}

#[derive(Debug)]
struct TopicUpdated {
    owner: OwnedUserId,
    origin: String,
    epoch: u64,
    room_id: OwnedRoomId,
    request: u64,
    result: Result<String, String>,
}

#[derive(Debug)]
struct RoomAvatarFilePicked {
    owner: OwnedUserId,
    origin: String,
    epoch: u64,
    room_id: OwnedRoomId,
    request: u64,
    result: Result<(String, String, Vec<u8>), String>,
}

#[derive(Debug)]
struct RoomAvatarUpdated {
    owner: OwnedUserId,
    origin: String,
    epoch: u64,
    room_id: OwnedRoomId,
    request: u64,
    result: Result<Option<OwnedMxcUri>, String>,
}

#[derive(Debug)]
enum AccessUpdateKind {
    JoinRule(room_admin::RoomJoinRuleOption),
    HistoryVisibility(room_admin::RoomHistoryVisibilityOption),
}

#[derive(Debug)]
struct RoomAccessUpdated {
    owner: OwnedUserId,
    origin: String,
    epoch: u64,
    room_id: OwnedRoomId,
    request: u64,
    result: Result<AccessUpdateKind, String>,
}

#[derive(Debug)]
struct MemberRoleUpdated {
    owner: OwnedUserId,
    origin: String,
    epoch: u64,
    room_id: OwnedRoomId,
    request: u64,
    target_user_id: OwnedUserId,
    result: Result<i64, String>,
}

#[derive(Clone, Debug)]
struct ConfirmedSelfDemotion {
    panel_uid: WidgetUid,
    owner: OwnedUserId,
    origin: String,
    epoch: u64,
    room_id: OwnedRoomId,
    target_user_id: OwnedUserId,
    new_level: i64,
}

#[derive(Debug)]
struct KnockDecisionCompleted {
    owner: OwnedUserId,
    origin: String,
    epoch: u64,
    room_id: OwnedRoomId,
    request: u64,
    user_id: OwnedUserId,
    approved: bool,
    result: Result<(), String>,
}

#[derive(Debug)]
struct RoomServicesLoaded {
    owner: OwnedUserId,
    origin: String,
    epoch: u64,
    room_id: OwnedRoomId,
    request: u64,
    result: Result<serde_json::Value, String>,
}

/// The Agent and the binding of a listed Agent whose service this owner's devices run, which
/// is what the page of a service shows. A pool Agent has neither a binding of that kind nor
/// such a page: the pool runs it.
fn openable_service(service: &serde_json::Value) -> Option<(&str, &str)> {
    Some((service["agentId"].as_str()?, service["bindingId"].as_str()?))
}

fn room_service_status(service: &serde_json::Value) -> String {
    if service["pool"] == true {return crate::i18n::tr("Runs on a shared resource pool.").into();}
    if service["ownerServicePaused"] == true {return crate::i18n::tr("Paused in this Room. Requests receive a pause notice.").into();}
    if service["bindingState"] == "suspended" {return crate::i18n::tr("Room access unavailable. Check membership and permissions.").into();}
    if service["bindingState"] == "pending" {return crate::i18n::tr("Joining this Room…").into();}
    if service["thisDevice"] != true {return crate::i18n::tr("Not assigned to this device.").into();}
    if service["statusAvailable"] != true {return crate::i18n::tr("Could not verify this Room's service. Refresh to retry.").into();}
    crate::hagency::ui::runtime_summary(&service["runtime"], service["agentId"].as_str().unwrap_or(""), service["bindingId"].as_str())
}

// Data shared by the full and compact layouts. Column count and editing
// state still select cells at draw time, without re-reading the registry.
struct MemberRows {
    language: crate::i18n::Language,
    count: String,
    nickname: String,
    agents: bool,
    labels: Vec<(String, &'static str)>,
}
impl MemberRows {
    fn new(data: &ChatInfoData, owner: Option<&OwnedUserId>, owners: &HashMap<OwnedUserId, OwnedUserId>) -> Self {
        let framework_label = crate::agent_access::framework_labels();
        Self {
            language: crate::i18n::language(),
            count: member_count(data),
            nickname: shown_name(owner.map_or("", |owner| own_nickname(&data.members, owner))),
            agents: owner.is_some_and(|owner| has_own_agent(&data.members, owners, owner)),
            labels: data.members.iter().map(|profile| {
                let name = service_label(&profile.user_id, owner).unwrap_or_else(|| profile.displayable_name().to_owned());
                let note = if data.banned_members.contains(&profile.user_id) {crate::i18n::tr("Banned")}
                    else if data.invited.contains(&profile.user_id) {crate::i18n::tr("Invited, not joined yet")}
                    else {framework_label(&profile.user_id).unwrap_or("")};
                (name, note)
            }).collect(),
        }
    }
}

#[derive(Script, Widget)]
pub struct MobileChatInfo {
    #[rust] encryption: encryption::Control,
    #[source]
    source: ScriptObjectRef,
    #[deref]
    view: View,
    /// Set by a room's screen that shows the room's history itself, over its timeline:
    /// a request for the history then goes to that screen, not to the app, whose view of
    /// it covers the whole window.
    #[live]
    history_in_room: bool,
    #[rust]
    owner: Option<OwnedUserId>,
    #[rust]
    origin: String,
    #[rust]
    epoch: u64,
    #[rust]
    room: Option<RoomNameId>,
    #[rust]
    request: u64,
    #[rust]
    load_deadline: Option<std::time::Instant>,
    #[rust] load_timer: Timer,
    #[rust]
    data: Option<ChatInfoData>,
    #[rust]
    admin_data: Option<room_admin::RoomAdminData>,
    /// Optimistic Stale-While-Revalidate cache of recently opened rooms (cleared on account change).
    #[rust]
    info_cache: FxHashMap<OwnedRoomId, CachedChatInfo>,
    #[rust]
    cache_pin: Option<AccountCachePin>,
    #[cfg(test)]
    #[rust]
    diff_skips: usize,
    #[rust] member_owners: HashMap<OwnedUserId, OwnedUserId>,
    #[rust]
    status: String,
    #[rust]
    failed: bool,
    #[rust]
    choosing_notifications: bool,
    /// Whether the choice between inviting a person and adding an Agent is open under the grid.
    #[rust] adding: bool,
    /// Whether the grid marks the members who can be removed, for one of them to be picked.
    #[rust] removing: bool,
    /// Whether the page is replaced by the field that changes the room's name.
    #[rust] renaming: bool,
    #[rust] rename_busy: bool,
    #[rust] rename_request: u64,
    /// Room topic editor sub-panel state.
    #[rust] editing_topic: bool,
    #[rust] topic_busy: bool,
    #[rust] topic_request: u64,
    /// Room avatar upload/removal sub-panel state.
    #[rust] editing_avatar: bool,
    #[rust] avatar_busy: bool,
    #[rust] avatar_request: u64,
    #[rust] room_avatar_state: AvatarState,
    /// Room join rules & history visibility sub-panel state.
    #[rust] editing_access: bool,
    #[rust] access_busy: bool,
    #[rust] access_request: u64,
    /// Member roles & power levels sub-panel state.
    #[rust] editing_roles: bool,
    #[rust] roles_busy: bool,
    #[rust] roles_request: u64,
    #[rust] selected_role_user: Option<OwnedUserId>,
    /// Knock requests approval queue sub-panel state.
    #[rust] managing_knocks: bool,
    #[rust] knocks_busy: bool,
    #[rust] knocks_request: u64,
    /// All room threads sub-panel state.
    #[rust] threads_open: bool,
    /// Whether the page is replaced by the field that changes the viewer's nickname in the room.
    #[rust] nicknaming: bool,
    #[rust] nick_busy: bool,
    #[rust] nick_request: u64,
    /// The field that was just opened and is to take the keys once it has been drawn.
    #[rust] focus_input: Option<LiveId>,
    #[rust] rendered_rows: HashMap<WidgetUid, InfoRow>,
    /// What each cell of a drawn grid row stood for, by the row's widget and in cell order.
    #[rust] rendered_cells: HashMap<WidgetUid, Vec<Option<InfoCell>>>,
    #[rust] member_rows: Option<MemberRows>,
    #[rust] last_avatar: HashMap<WidgetUid, (usize, Option<super::space_lobby::LobbyAvatar>)>,
    #[rust] agent_request: u64,
    #[rust] agent_busy: bool,
    #[rust] agent_added: bool,
    #[rust] agent_pending: bool,
    #[rust] agent_slow: bool,
    #[rust] agent_project: String,
    #[rust] agents: Vec<serde_json::Value>,
    #[rust] agent_command: Option<(String, String)>,
    #[rust] agent_picker_open: bool,
    #[rust] agent_menu_width: f64,
    #[rust] services_open: bool,
    #[rust] memory_open: bool,
    #[rust] skills_open: bool,
    #[rust] services_busy: bool,
    #[rust] services_request: u64,
    #[rust] services: Vec<serde_json::Value>,
    #[cfg(feature = "onboarding-test-support")]
    #[rust] review_mode: bool,
}

pub(crate) fn is_hagency_service(user: &matrix_sdk::ruma::UserId, owner: &matrix_sdk::ruma::UserId) -> bool {
    user.localpart() == "_hagency_service" && user.server_name() == owner.server_name()
}

/// Names a Hagency service account: plain on the viewer's own server, with its server
/// otherwise, so a remote account named `_hagency_service` cannot pass for the local one.
fn service_label(user: &matrix_sdk::ruma::UserId, owner: Option<&matrix_sdk::ruma::OwnedUserId>) -> Option<String> {
    if user.localpart() != "_hagency_service" {return None;}
    let label = crate::i18n::tr("Hagency service");
    Some(if owner.is_some_and(|owner| owner.server_name() == user.server_name()) {label.to_string()} else {format!("{label} ({})", user.server_name())})
}

fn modes() -> [(Option<RoomNotificationMode>, &'static str); 4] {
    [
        (None, crate::i18n::tr("Use Account Defaults")),
        (
            Some(RoomNotificationMode::AllMessages),
            crate::i18n::tr("All Messages"),
        ),
        (
            Some(RoomNotificationMode::MentionsAndKeywordsOnly),
            crate::i18n::tr("Mentions and Keywords"),
        ),
        (
            Some(RoomNotificationMode::Mute),
            crate::i18n::tr("Mute Notifications"),
        ),
    ]
}

const INFO_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

impl MobileChatInfo {
    fn expire_pending_load(&mut self, cx: &mut Cx, now: std::time::Instant) {
        if self.load_deadline.is_some_and(|deadline| now >= deadline) {
            self.fail_load(cx, crate::i18n::tr("The chat information request timed out."));
        }
    }

    fn finish_load(&mut self, cx: &mut Cx) {
        self.load_deadline = None;
        cx.stop_timer(std::mem::take(&mut self.load_timer));
    }

    fn fail_load(&mut self, cx: &mut Cx, error: &str) {
        self.finish_load(cx);
        self.data = None;
        self.invalidate_members();
        self.close_agent_picker(cx);
        self.failed = true;
        self.status = crate::i18n::format(
            "Could not load chat information: {error}", &[("error", error.to_owned())],
        );
        self.view.redraw(cx);
    }

    fn services_response_matches(&self, loaded: &RoomServicesLoaded) -> bool {
        self.owner.as_ref() == Some(&loaded.owner) && self.origin == loaded.origin
            && self.epoch == loaded.epoch && self.services_request == loaded.request
            && self.room.as_ref().is_some_and(|room|room.room_id() == &loaded.room_id)
            && loaded.result.as_ref().map_or(true, |v|v["roomId"] == loaded.room_id.as_str())
    }
    fn load_services(&mut self, cx: &mut Cx) {
        if self.services_busy || !self.pin_is_current() {return;}
        let (Some(owner), Some(room)) = (self.owner.clone(), self.room.clone()) else {return;};
        let Ok(service) = crate::hagency::backend::Service::for_current() else {
            self.services.clear();
            self.view.drop_down(cx, ids!(room_services)).set_labels(cx, vec![crate::i18n::tr("Choose an Agent").into()]);
            self.view.drop_down(cx, ids!(room_services)).set_selected_item(cx, 0);
            self.view.label(cx, ids!(services_status)).set_text(cx, crate::i18n::tr("Could not load Agent services. Refresh to retry."));
            self.view.redraw(cx);
            return;
        };
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let request = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.services_request = request;
        self.services_busy = true;
        self.services_open = true;
        self.memory_open = false;
        self.skills_open = false;
        self.services.clear();
        self.view.drop_down(cx, ids!(room_services)).set_labels(cx, vec![crate::i18n::tr("Choose an Agent").into()]);
        self.view.drop_down(cx, ids!(room_services)).set_selected_item(cx, 0);
        self.view.label(cx, ids!(services_status)).set_text(cx, crate::i18n::tr("Checking Agent services in this Room…"));
        let origin = self.origin.clone(); let epoch = self.epoch; let room_id = room.room_id().clone();
        spawn_async_task(async move {
            let result = service.room_agent_services(room_id.as_str()).await;
            Cx::post_action(RoomServicesLoaded {owner, origin, epoch, room_id, request, result});
        });
        self.view.redraw(cx);
    }
    /// Acts on a tap on the room's name: opens the field that changes it, or says who can.
    fn tap_name(&mut self, cx: &mut Cx) {
        let Some(data) = self.data.as_ref() else {return;};
        if !data.can_rename {
            enqueue_popup_notification(
                crate::i18n::tr("Only the room's administrators can change its name.").to_owned(), PopupKind::Info, Some(4.0),
            );
            return;
        }
        let name = data.room.display().into_owned();
        self.renaming = true;
        self.rename_busy = false;
        self.nicknaming = false;
        self.services_open = false;
        self.memory_open = false;
        self.skills_open = false;
        self.adding = false;
        self.removing = false;
        self.view.text_input(cx, ids!(rename_input)).set_text(cx, &name);
        self.focus_input = Some(live_id!(rename_input));
        let mut status = self.view.label(cx, ids!(rename_status));
        status.set_text(cx, "");
        script_apply_eval!(cx, status, {draw_text +: {color: mod.widgets.RINX_MUTED}});
    }
    /// Sends the name in the field to the homeserver, unless there is nothing to change.
    fn save_name(&mut self, cx: &mut Cx) {
        if self.rename_busy {return;}
        let Some(data) = self.data.as_ref().filter(|data| data.can_rename) else {return;};
        let name = self.view.text_input(cx, ids!(rename_input)).text().trim().to_owned();
        if name.is_empty() {
            self.view.label(cx, ids!(rename_status)).set_text(cx, crate::i18n::tr("Enter a room name."));
            self.view.redraw(cx);
            return;
        }
        if name == data.room.display() {
            self.renaming = false;
            self.view.redraw(cx);
            return;
        }
        let room_id = data.room.room_id().clone();
        if !self.pin_is_current() {return;}
        let (Some(owner), Some(client)) = (self.owner.clone(), get_client()) else {return;};
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let request = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.rename_request = request;
        self.rename_busy = true;
        self.view.label(cx, ids!(rename_status)).set_text(cx, crate::i18n::tr("Saving…"));
        let origin = self.origin.clone();
        let epoch = self.epoch;
        spawn_async_task(async move {
            let result = tokio::time::timeout(INFO_TIMEOUT, async {
                let room = client.get_room(&room_id).ok_or_else(|| crate::i18n::tr("This chat is no longer available.").to_owned())?;
                room.set_name(name.clone()).await.map_err(|e| e.to_string())?;
                Ok(name)
            }).await.unwrap_or_else(|_| Err(crate::i18n::tr("The chat information request timed out.").into()));
            Cx::post_action(RoomRenamed {owner, origin, epoch, room_id, request, result});
        });
        self.view.redraw(cx);
    }
    fn rename_response_matches(&self, renamed: &RoomRenamed) -> bool {
        self.owner.as_ref() == Some(&renamed.owner) && self.origin == renamed.origin
            && self.epoch == renamed.epoch && self.rename_request == renamed.request
            && self.room.as_ref().is_some_and(|room| room.room_id() == &renamed.room_id)
    }
    /// Takes the answer to this panel's own request: the page shows the new name at once,
    /// or the field stays open with the reason the name wasn't set.
    fn finish_rename(&mut self, cx: &mut Cx, renamed: &RoomRenamed) {
        self.rename_busy = false;
        match &renamed.result {
            Ok(name) => {
                let room = RoomNameId::new(matrix_sdk::RoomDisplayName::Named(name.clone()), renamed.room_id.clone());
                if let Some(data) = self.data.as_mut() {data.room = room.clone();}
                self.room = Some(room);
                self.renaming = false;
            }
            Err(error) => {
                let mut status = self.view.label(cx, ids!(rename_status));
                status.set_text(cx, &crate::i18n::format("Could not change the room's name: {error}", &[("error", error.clone())]));
                script_apply_eval!(cx, status, {draw_text +: {color: mod.widgets.RINX_DANGER_FG}});
            }
        }
        self.view.redraw(cx);
    }
    /// Opens the field that changes the name the viewer goes by in this room.
    fn tap_nickname(&mut self, cx: &mut Cx) {
        let (Some(owner), Some(data)) = (self.owner.as_ref(), self.data.as_ref()) else {return;};
        let name = own_nickname(&data.members, owner).to_owned();
        self.nicknaming = true;
        self.nick_busy = false;
        self.renaming = false;
        self.services_open = false;
        self.memory_open = false;
        self.skills_open = false;
        self.adding = false;
        self.removing = false;
        self.view.text_input(cx, ids!(nick_input)).set_text(cx, &name);
        self.focus_input = Some(live_id!(nick_input));
        let mut status = self.view.label(cx, ids!(nick_status));
        status.set_text(cx, "");
        script_apply_eval!(cx, status, {draw_text +: {color: mod.widgets.RINX_MUTED}});
    }
    /// Sends the nickname in the field to the homeserver, unless there is nothing to change.
    /// An empty field asks for the name of the viewer's account.
    fn save_nickname(&mut self, cx: &mut Cx) {
        if self.nick_busy {return;}
        let (Some(owner), Some(data)) = (self.owner.clone(), self.data.as_ref()) else {return;};
        let name = self.view.text_input(cx, ids!(nick_input)).text().trim().to_owned();
        if !name.is_empty() && name == own_nickname(&data.members, &owner) {
            self.nicknaming = false;
            self.view.redraw(cx);
            return;
        }
        let room_id = data.room.room_id().clone();
        if !self.pin_is_current() {return;}
        let Some(client) = get_client() else {return;};
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let request = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.nick_request = request;
        self.nick_busy = true;
        self.view.label(cx, ids!(nick_status)).set_text(cx, crate::i18n::tr("Saving…"));
        let origin = self.origin.clone();
        let epoch = self.epoch;
        spawn_async_task(async move {
            let result = tokio::time::timeout(INFO_TIMEOUT, async {
                let room = client.get_room(&room_id).ok_or_else(|| crate::i18n::tr("This chat is no longer available.").to_owned())?;
                // Matrix keeps one name per room in the person's own membership of it.
                let name = if name.is_empty() {
                    client.account().get_display_name().await.map_err(|e| e.to_string())?
                } else {Some(name)};
                room.set_own_member_display_name(name.clone()).await.map_err(|e| e.to_string())?;
                Ok(name)
            }).await.unwrap_or_else(|_| Err(crate::i18n::tr("The chat information request timed out.").into()));
            Cx::post_action(NicknameSet {owner, origin, epoch, room_id, request, result});
        });
        self.view.redraw(cx);
    }
    fn nick_response_matches(&self, set: &NicknameSet) -> bool {
        self.owner.as_ref() == Some(&set.owner) && self.origin == set.origin
            && self.epoch == set.epoch && self.nick_request == set.request
            && self.room.as_ref().is_some_and(|room| room.room_id() == &set.room_id)
    }
    /// Takes the answer to this panel's own request: the page and the grid show the new
    /// nickname at once, or the field stays open with the reason it wasn't set.
    fn finish_nickname(&mut self, cx: &mut Cx, set: &NicknameSet) {
        self.nick_busy = false;
        match &set.result {
            Ok(name) => {
                self.invalidate_members();
                if let Some(data) = self.data.as_mut() {
                    if let Some(own) = data.members.iter_mut().find(|member| member.user_id == set.owner) {
                        own.username = name.clone();
                    }
                    group_members(&mut data.members, &self.member_owners);
                }
                self.nicknaming = false;
            }
            Err(error) => {
                let mut status = self.view.label(cx, ids!(nick_status));
                status.set_text(cx, &crate::i18n::format("Could not change your nickname: {error}", &[("error", error.clone())]));
                script_apply_eval!(cx, status, {draw_text +: {color: mod.widgets.RINX_DANGER_FG}});
            }
        }
        self.view.redraw(cx);
    }
    fn open_agent_picker(&mut self, cx: &mut Cx) {
        if self.agent_busy {
            self.agent_picker_open = true;
            self.view.modal(cx, ids!(agent_picker_modal)).open(cx);
            self.view.redraw(cx);
        } else {
            self.request_agents(cx, false);
        }
    }
    /// Acts on a tap on a cell of the member grid.
    fn tap_cell(&mut self, cx: &mut Cx, target: CellTarget) {
        let Some(data) = self.data.as_ref() else {return;};
        match target {
            // While members are being removed, a tap picks one of those who can be.
            // Nothing is sent before the dialog it opens is confirmed.
            CellTarget::Member(profile) if self.removing => {
                if !data.removable.contains(&profile.user_id) {return;}
                cx.action(ModerationModalAction::Open(ModerationRequest::Member(MemberModeration {
                    room_id: data.room.room_id().clone(),
                    room_name: data.room.to_string(),
                    user_name: profile.displayable_name().to_owned(),
                    user_id: profile.user_id,
                    action: MemberAction::Kick,
                })));
            }
            CellTarget::Member(profile) => cx.widget_action(self.widget_uid(), ShowUserProfileAction::ShowUserProfile(
                UserProfileAndRoomId {user_profile: profile, room_id: data.room.room_id().clone()},
            )),
            CellTarget::Add => {
                // Inviting a person takes the right to invite; an Agent is added through
                // the Hagency service, so without that right only the Agent picker is left.
                let choose = data.can_invite && !self.adding;
                let agent_only = !data.can_invite;
                self.removing = false;
                self.adding = choose;
                if !data.can_add_agent {
                    enqueue_popup_notification(crate::i18n::tr(super::agent_service::HELP), PopupKind::Info, Some(6.0));
                } else if agent_only {self.open_agent_picker(cx);}
            }
            CellTarget::Remove => {
                self.removing = !self.removing && !data.removable.is_empty();
                self.adding = false;
            }
        }
    }
    fn close_subpanels(&mut self) {
        self.renaming = false;
        self.nicknaming = false;
        self.editing_topic = false;
        self.editing_avatar = false;
        self.editing_access = false;
        self.editing_roles = false;
        self.managing_knocks = false;
        self.services_open = false;
        self.memory_open = false;
        self.skills_open = false;
        self.threads_open = false;
        self.selected_role_user = None;
    }

    fn any_subpanel_open(&self) -> bool {
        self.renaming
            || self.nicknaming
            || self.editing_topic
            || self.editing_avatar
            || self.editing_access
            || self.editing_roles
            || self.managing_knocks
            || self.services_open
            || self.memory_open
            || self.skills_open
            || self.threads_open
    }

    fn step_back_subpanel(&mut self, cx: &mut Cx) -> bool {
        if !self.any_subpanel_open() {
            return false;
        }
        if self.editing_access {
            if let Some(mut dd) = self.view.drop_down(cx, ids!(join_rule_dropdown)).borrow_mut() {
                dd.set_closed(cx);
            }
            if let Some(mut dd) = self
                .view
                .drop_down(cx, ids!(history_visibility_dropdown))
                .borrow_mut()
            {
                dd.set_closed(cx);
            }
        }
        if self.services_open {
            if let Some(mut dd) = self.view.drop_down(cx, ids!(room_services)).borrow_mut() {
                dd.set_closed(cx);
            }
        }
        self.close_subpanels();
        self.view.redraw(cx);
        true
    }

    fn current_cache_pin(&self) -> Option<AccountCachePin> {
        Some(AccountCachePin {
            owner: self.owner.clone()?,
            origin: self.origin.clone(),
            epoch: self.epoch,
        })
    }

    fn clear_account_cache(&mut self) {
        self.info_cache.clear();
        self.cache_pin = None;
        clear_shared_chat_info_cache();
    }

    fn cache_current_snapshot(&mut self) {
        let (Some(pin), Some(data)) = (self.current_cache_pin(), self.data.clone()) else {
            return;
        };
        let room_id = data.room.room_id().clone();
        if self.cache_pin.as_ref() != Some(&pin) {
            self.info_cache.clear();
            self.cache_pin = Some(pin.clone());
        }
        if self.info_cache.len() >= MAX_CACHED_ROOMS && !self.info_cache.contains_key(&room_id) {
            if let Some(evict) = self.info_cache.keys().next().cloned() {
                self.info_cache.remove(&evict);
            }
        }
        let entry = CachedChatInfo {
            data,
            admin: self.admin_data.clone(),
        };
        self.info_cache.insert(room_id.clone(), entry.clone());
        store_shared_chat_info(&pin, room_id, entry);
    }

    fn lookup_cached_room(
        &mut self,
        pin: &AccountCachePin,
        room_id: &OwnedRoomId,
    ) -> Option<CachedChatInfo> {
        if self.cache_pin.as_ref() != Some(pin) {
            self.info_cache.clear();
            self.cache_pin = Some(pin.clone());
        }
        if let Some(hit) = self.info_cache.get(room_id).cloned() {
            return Some(hit);
        }
        let shared = lookup_shared_chat_info(pin, room_id)?;
        self.info_cache.insert(room_id.clone(), shared.clone());
        Some(shared)
    }

    fn can_edit_topic(&self) -> bool {
        self.admin_data
            .as_ref()
            .is_some_and(|a| a.permissions.can_edit_topic)
    }

    /// Opens the room topic editor (`m.room.topic`) when permitted, or informs read-only viewers.
    fn tap_topic(&mut self, cx: &mut Cx) {
        let Some(data) = self.data.as_ref() else { return };
        if !self.can_edit_topic() {
            enqueue_popup_notification(
                room_admin::bilingual(
                    "Only room administrators can edit the topic.",
                    "只有房间管理员可以编辑房间简介。",
                )
                .to_owned(),
                PopupKind::Info,
                Some(4.0),
            );
            return;
        }
        let topic = data.topic.clone();
        self.close_subpanels();
        self.editing_topic = true;
        self.topic_busy = false;
        self.adding = false;
        self.removing = false;
        self.view.text_input(cx, ids!(topic_input)).set_text(cx, &topic);
        self.focus_input = Some(live_id!(topic_input));
        let mut status = self.view.label(cx, ids!(topic_status));
        status.set_text(cx, "");
        script_apply_eval!(cx, status, {draw_text +: {color: mod.widgets.RINX_MUTED}});
    }

    fn save_topic(&mut self, cx: &mut Cx) {
        if self.topic_busy || !self.can_edit_topic() {
            return;
        }
        let Some(data) = self.data.as_ref() else { return };
        let topic = self.view.text_input(cx, ids!(topic_input)).text().trim().to_owned();
        if topic == data.topic.trim() {
            self.editing_topic = false;
            self.view.redraw(cx);
            return;
        }
        let room_id = data.room.room_id().clone();
        if !self.pin_is_current() {
            return;
        }
        let (Some(owner), Some(client)) = (self.owner.clone(), get_client()) else { return };
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let request = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.topic_request = request;
        self.topic_busy = true;
        self.view.label(cx, ids!(topic_status)).set_text(cx, crate::i18n::tr("Saving…"));
        let origin = self.origin.clone();
        let epoch = self.epoch;
        spawn_async_task(async move {
            let result = tokio::time::timeout(INFO_TIMEOUT, async {
                let room = client
                    .get_room(&room_id)
                    .ok_or_else(|| crate::i18n::tr("This chat is no longer available.").to_owned())?;
                room_admin::update_room_topic(&room, &topic).await
            })
            .await
            .unwrap_or_else(|_| Err(crate::i18n::tr("The chat information request timed out.").into()));
            Cx::post_action(TopicUpdated {
                owner,
                origin,
                epoch,
                room_id,
                request,
                result,
            });
        });
        self.view.redraw(cx);
    }

    fn topic_response_matches(&self, updated: &TopicUpdated) -> bool {
        self.owner.as_ref() == Some(&updated.owner)
            && self.origin == updated.origin
            && self.epoch == updated.epoch
            && self.topic_request == updated.request
            && self.room.as_ref().is_some_and(|r| r.room_id() == &updated.room_id)
    }

    fn finish_topic(&mut self, cx: &mut Cx, updated: &TopicUpdated) {
        self.topic_busy = false;
        match &updated.result {
            Ok(topic) => {
                if let Some(data) = self.data.as_mut() {
                    data.topic = topic.clone();
                }
                self.cache_current_snapshot();
                self.editing_topic = false;
            }
            Err(error) => {
                let mut status = self.view.label(cx, ids!(topic_status));
                status.set_text(
                    cx,
                    &format!(
                        "{}: {error}",
                        room_admin::bilingual("Could not update topic", "更新房间简介失败")
                    ),
                );
                script_apply_eval!(cx, status, {draw_text +: {color: mod.widgets.RINX_DANGER_FG}});
            }
        }
        self.view.redraw(cx);
    }

    fn open_avatar_panel(&mut self, cx: &mut Cx) {
        let Some(admin) = self.admin_data.as_ref() else { return };
        let avatar_url = admin.avatar_url.clone();
        let can_edit = admin.permissions.can_edit_avatar;
        self.close_subpanels();
        self.editing_avatar = true;
        self.avatar_busy = false;
        self.adding = false;
        self.removing = false;
        self.room_avatar_state = AvatarState::Known(avatar_url);
        let mut status = self.view.label(cx, ids!(avatar_status));
        status.set_text(
            cx,
            if can_edit {
                ""
            } else {
                room_admin::bilingual(
                    "Only room administrators can change the room photo.",
                    "只有房间管理员可以更换房间头像。",
                )
            },
        );
        script_apply_eval!(cx, status, {draw_text +: {color: mod.widgets.RINX_MUTED}});
    }

    fn pick_room_avatar(&mut self, cx: &mut Cx) {
        if self.avatar_busy || !self.admin_data.as_ref().is_some_and(|a| a.permissions.can_edit_avatar) {
            return;
        }
        if !self.pin_is_current() {
            return;
        }
        let (Some(owner), Some(room)) = (self.owner.clone(), self.room.clone()) else { return };
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let request = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.avatar_request = request;
        let origin = self.origin.clone();
        let epoch = self.epoch;
        let room_id = room.room_id().clone();
        let launch = robius_file_picker::FileDialog::new()
            .add_filter("Images", crate::utils::AVATAR_IMAGE_EXTENSIONS)
            .set_media_representation(robius_file_picker::MediaRepresentation::Compatible)
            .pick_image(move |picked| {
                let result = match picked {
                    Ok(Some(file)) => {
                        let name = file.file_name().unwrap_or("avatar.png").to_owned();
                        let mime = file
                            .mime_type()
                            .map(ToOwned::to_owned)
                            .unwrap_or_else(|| {
                                mime_guess::from_path(&name)
                                    .first_or_octet_stream()
                                    .essence_str()
                                    .to_owned()
                            });
                        file.read_bytes()
                            .map(|bytes| (name, mime, bytes))
                            .map_err(|e| e.to_string())
                    }
                    Ok(None) => return,
                    Err(e) => Err(e.to_string()),
                };
                Cx::post_action(RoomAvatarFilePicked {
                    owner,
                    origin,
                    epoch,
                    room_id,
                    request,
                    result,
                });
            });
        if let Err(err) = launch {
            let mut status = self.view.label(cx, ids!(avatar_status));
            status.set_text(cx, &err.to_string());
            script_apply_eval!(cx, status, {draw_text +: {color: mod.widgets.RINX_DANGER_FG}});
            self.view.redraw(cx);
        }
    }

    fn upload_picked_avatar(&mut self, cx: &mut Cx, picked: &RoomAvatarFilePicked) {
        if self.owner.as_ref() != Some(&picked.owner)
            || self.origin != picked.origin
            || self.epoch != picked.epoch
            || self.avatar_request != picked.request
            || !self.room.as_ref().is_some_and(|r| r.room_id() == &picked.room_id)
        {
            return;
        }
        let (name, mime_str, bytes) = match &picked.result {
            Ok(v) => v.clone(),
            Err(err) => {
                let mut status = self.view.label(cx, ids!(avatar_status));
                status.set_text(cx, err);
                script_apply_eval!(cx, status, {draw_text +: {color: mod.widgets.RINX_DANGER_FG}});
                self.view.redraw(cx);
                return;
            }
        };
        let mime = match room_admin::validate_room_avatar_bytes(&name, &mime_str, &bytes) {
            Ok(m) => m,
            Err(err) => {
                let mut status = self.view.label(cx, ids!(avatar_status));
                status.set_text(cx, &err);
                script_apply_eval!(cx, status, {draw_text +: {color: mod.widgets.RINX_DANGER_FG}});
                self.view.redraw(cx);
                return;
            }
        };
        let Some(client) = get_client() else { return };
        self.avatar_busy = true;
        let mut status = self.view.label(cx, ids!(avatar_status));
        status.set_text(cx, room_admin::bilingual("Uploading photo…", "正在上传房间头像…"));
        script_apply_eval!(cx, status, {draw_text +: {color: mod.widgets.RINX_MUTED}});
        let owner = picked.owner.clone();
        let origin = picked.origin.clone();
        let epoch = picked.epoch;
        let room_id = picked.room_id.clone();
        let request = picked.request;
        spawn_async_task(async move {
            let result = tokio::time::timeout(INFO_TIMEOUT, async {
                let room = client
                    .get_room(&room_id)
                    .ok_or_else(|| crate::i18n::tr("This chat is no longer available.").to_owned())?;
                room_admin::upload_and_set_room_avatar(&room, &mime, bytes)
                    .await
                    .map(Some)
            })
            .await
            .unwrap_or_else(|_| Err(crate::i18n::tr("The chat information request timed out.").into()));
            Cx::post_action(RoomAvatarUpdated {
                owner,
                origin,
                epoch,
                room_id,
                request,
                result,
            });
        });
        self.view.redraw(cx);
    }

    fn remove_room_avatar(&mut self, cx: &mut Cx) {
        if self.avatar_busy
            || !self.admin_data.as_ref().is_some_and(|a| a.permissions.can_edit_avatar)
            || !self.pin_is_current()
        {
            return;
        }
        let (Some(owner), Some(room), Some(client)) =
            (self.owner.clone(), self.room.clone(), get_client())
        else {
            return;
        };
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let request = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.avatar_request = request;
        self.avatar_busy = true;
        self.view
            .label(cx, ids!(avatar_status))
            .set_text(cx, room_admin::bilingual("Removing photo…", "正在移除房间头像…"));
        let origin = self.origin.clone();
        let epoch = self.epoch;
        let room_id = room.room_id().clone();
        spawn_async_task(async move {
            let result = tokio::time::timeout(INFO_TIMEOUT, async {
                let room = client
                    .get_room(&room_id)
                    .ok_or_else(|| crate::i18n::tr("This chat is no longer available.").to_owned())?;
                room_admin::remove_room_avatar(&room).await.map(|()| None)
            })
            .await
            .unwrap_or_else(|_| Err(crate::i18n::tr("The chat information request timed out.").into()));
            Cx::post_action(RoomAvatarUpdated {
                owner,
                origin,
                epoch,
                room_id,
                request,
                result,
            });
        });
        self.view.redraw(cx);
    }

    fn finish_avatar(&mut self, cx: &mut Cx, updated: &RoomAvatarUpdated) {
        if self.owner.as_ref() != Some(&updated.owner)
            || self.origin != updated.origin
            || self.epoch != updated.epoch
            || self.avatar_request != updated.request
            || !self.room.as_ref().is_some_and(|r| r.room_id() == &updated.room_id)
        {
            return;
        }
        self.avatar_busy = false;
        match &updated.result {
            Ok(url) => {
                if let Some(admin) = self.admin_data.as_mut() {
                    admin.avatar_url = url.clone();
                }
                self.room_avatar_state = AvatarState::Known(url.clone());
                self.cache_current_snapshot();
                let mut status = self.view.label(cx, ids!(avatar_status));
                status.set_text(
                    cx,
                    room_admin::bilingual("Room photo updated.", "房间头像已更新。"),
                );
                script_apply_eval!(cx, status, {draw_text +: {color: mod.widgets.RINX_SUCCESS_FG}});
            }
            Err(err) => {
                let mut status = self.view.label(cx, ids!(avatar_status));
                status.set_text(
                    cx,
                    &format!(
                        "{}: {err}",
                        room_admin::bilingual("Could not update room photo", "更新房间头像失败")
                    ),
                );
                script_apply_eval!(cx, status, {draw_text +: {color: mod.widgets.RINX_DANGER_FG}});
            }
        }
        self.view.redraw(cx);
    }

    fn open_access_panel(&mut self, cx: &mut Cx) {
        let Some(admin) = self.admin_data.as_ref() else { return };
        let join_labels = admin.join_rule.dropdown_labels_for();
        let join_idx = admin.join_rule.dropdown_index();
        let hist_idx = admin.history_visibility.dropdown_index();
        let read_only = !admin.permissions.can_edit_access_or_history();
        self.close_subpanels();
        self.editing_access = true;
        self.access_busy = false;
        self.adding = false;
        self.removing = false;
        let jr = self.view.drop_down(cx, ids!(join_rule_dropdown));
        jr.set_labels(cx, join_labels);
        jr.set_selected_item(cx, join_idx);
        let hv = self.view.drop_down(cx, ids!(history_visibility_dropdown));
        hv.set_labels(cx, room_admin::RoomHistoryVisibilityOption::dropdown_labels());
        hv.set_selected_item(cx, hist_idx);
        let mut status = self.view.label(cx, ids!(access_status));
        status.set_text(
            cx,
            if read_only {
                room_admin::bilingual(
                    "Read-only: only administrators can change join rules or history visibility.",
                    "只读模式：只有房间管理员可以修改加入规则或历史可见性。",
                )
            } else {
                ""
            },
        );
        script_apply_eval!(cx, status, {draw_text +: {color: mod.widgets.RINX_MUTED}});
    }

    fn save_join_rule(&mut self, cx: &mut Cx) {
        if self.access_busy
            || !self.admin_data.as_ref().is_some_and(|a| a.permissions.can_edit_join_rules)
        {
            return;
        }
        let idx = self.view.drop_down(cx, ids!(join_rule_dropdown)).selected_item();
        let Some(option) = room_admin::RoomJoinRuleOption::from_dropdown_index(idx) else {
            // Preserved 4th entry ("Current (<raw>)") for restricted / knock_restricted rules:
            // never overwrite the room's join rule unless the admin explicitly picks a new option.
            let mut status = self.view.label(cx, ids!(access_status));
            status.set_text(
                cx,
                room_admin::bilingual(
                    "Current join rule preserved. Select Invite, Knock, or Public to change it.",
                    "已保留当前加入规则。如需更改，请选择仅邀请、敲门或公开。",
                ),
            );
            script_apply_eval!(cx, status, {draw_text +: {color: mod.widgets.RINX_MUTED}});
            self.view.redraw(cx);
            return;
        };
        if self
            .admin_data
            .as_ref()
            .is_some_and(|a| a.join_rule == option)
        {
            let mut status = self.view.label(cx, ids!(access_status));
            status.set_text(
                cx,
                room_admin::bilingual("Join rule is unchanged.", "加入规则未变更。"),
            );
            script_apply_eval!(cx, status, {draw_text +: {color: mod.widgets.RINX_MUTED}});
            self.view.redraw(cx);
            return;
        }
        if !self.pin_is_current() {
            return;
        }
        let (Some(owner), Some(room), Some(client)) =
            (self.owner.clone(), self.room.clone(), get_client())
        else {
            return;
        };
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let request = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.access_request = request;
        self.access_busy = true;
        self.view.label(cx, ids!(access_status)).set_text(cx, crate::i18n::tr("Saving…"));
        let origin = self.origin.clone();
        let epoch = self.epoch;
        let room_id = room.room_id().clone();
        spawn_async_task(async move {
            let result = tokio::time::timeout(INFO_TIMEOUT, async {
                let room = client
                    .get_room(&room_id)
                    .ok_or_else(|| crate::i18n::tr("This chat is no longer available.").to_owned())?;
                room_admin::update_room_join_rule(&room, &option)
                    .await
                    .map(AccessUpdateKind::JoinRule)
            })
            .await
            .unwrap_or_else(|_| Err(crate::i18n::tr("The chat information request timed out.").into()));
            Cx::post_action(RoomAccessUpdated {
                owner,
                origin,
                epoch,
                room_id,
                request,
                result,
            });
        });
        self.view.redraw(cx);
    }

    fn save_history_visibility(&mut self, cx: &mut Cx) {
        if self.access_busy
            || !self
                .admin_data
                .as_ref()
                .is_some_and(|a| a.permissions.can_edit_history_visibility)
            || !self.pin_is_current()
        {
            return;
        }
        let idx = self
            .view
            .drop_down(cx, ids!(history_visibility_dropdown))
            .selected_item();
        let Some(option) = room_admin::RoomHistoryVisibilityOption::from_dropdown_index(idx) else {
            return;
        };
        let (Some(owner), Some(room), Some(client)) =
            (self.owner.clone(), self.room.clone(), get_client())
        else {
            return;
        };
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let request = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.access_request = request;
        self.access_busy = true;
        self.view.label(cx, ids!(access_status)).set_text(cx, crate::i18n::tr("Saving…"));
        let origin = self.origin.clone();
        let epoch = self.epoch;
        let room_id = room.room_id().clone();
        spawn_async_task(async move {
            let result = tokio::time::timeout(INFO_TIMEOUT, async {
                let room = client
                    .get_room(&room_id)
                    .ok_or_else(|| crate::i18n::tr("This chat is no longer available.").to_owned())?;
                room_admin::update_room_history_visibility(&room, option)
                    .await
                    .map(AccessUpdateKind::HistoryVisibility)
            })
            .await
            .unwrap_or_else(|_| Err(crate::i18n::tr("The chat information request timed out.").into()));
            Cx::post_action(RoomAccessUpdated {
                owner,
                origin,
                epoch,
                room_id,
                request,
                result,
            });
        });
        self.view.redraw(cx);
    }

    fn finish_access(&mut self, cx: &mut Cx, updated: &RoomAccessUpdated) {
        if self.owner.as_ref() != Some(&updated.owner)
            || self.origin != updated.origin
            || self.epoch != updated.epoch
            || self.access_request != updated.request
            || !self.room.as_ref().is_some_and(|r| r.room_id() == &updated.room_id)
        {
            return;
        }
        self.access_busy = false;
        match &updated.result {
            Ok(AccessUpdateKind::JoinRule(rule)) => {
                if let Some(admin) = self.admin_data.as_mut() {
                    admin.join_rule = rule.clone();
                }
                let jr = self.view.drop_down(cx, ids!(join_rule_dropdown));
                jr.set_labels(cx, rule.dropdown_labels_for());
                jr.set_selected_item(cx, rule.dropdown_index());
                self.cache_current_snapshot();
                let mut status = self.view.label(cx, ids!(access_status));
                status.set_text(
                    cx,
                    room_admin::bilingual("Join rule saved.", "加入规则已保存。"),
                );
                script_apply_eval!(cx, status, {draw_text +: {color: mod.widgets.RINX_SUCCESS_FG}});
            }
            Ok(AccessUpdateKind::HistoryVisibility(vis)) => {
                if let Some(admin) = self.admin_data.as_mut() {
                    admin.history_visibility = *vis;
                }
                self.cache_current_snapshot();
                let mut status = self.view.label(cx, ids!(access_status));
                status.set_text(
                    cx,
                    room_admin::bilingual("History visibility saved.", "历史可见性已保存。"),
                );
                script_apply_eval!(cx, status, {draw_text +: {color: mod.widgets.RINX_SUCCESS_FG}});
            }
            Err(err) => {
                let mut status = self.view.label(cx, ids!(access_status));
                status.set_text(
                    cx,
                    &format!(
                        "{}: {err}",
                        room_admin::bilingual("Could not save room setting", "保存房间设置失败")
                    ),
                );
                script_apply_eval!(cx, status, {draw_text +: {color: mod.widgets.RINX_DANGER_FG}});
            }
        }
        self.view.redraw(cx);
    }

    fn open_roles_panel(&mut self, cx: &mut Cx) {
        let Some(admin) = self.admin_data.as_ref() else { return };
        let can_edit = admin.permissions.can_edit_power_levels;
        self.close_subpanels();
        self.editing_roles = true;
        self.roles_busy = false;
        self.adding = false;
        self.removing = false;
        let mut status = self.view.label(cx, ids!(roles_status));
        status.set_text(
            cx,
            if can_edit {
                room_admin::bilingual(
                    "Select a member below your power level to adjust their role.",
                    "点击权限等级低于你的成员以调整其角色。",
                )
            } else {
                room_admin::bilingual(
                    "Read-only: only administrators can change member roles.",
                    "只读模式：只有管理员可以修改成员角色等级。",
                )
            },
        );
        script_apply_eval!(cx, status, {draw_text +: {color: mod.widgets.RINX_MUTED}});
    }

    fn select_role_member(&mut self, cx: &mut Cx, entry: &room_admin::MemberRoleEntry) {
        if !entry.can_edit {
            let mut status = self.view.label(cx, ids!(roles_status));
            status.set_text(
                cx,
                room_admin::bilingual(
                    "You cannot modify this member's power level.",
                    "无法修改该成员的权限等级。",
                ),
            );
            script_apply_eval!(cx, status, {draw_text +: {color: mod.widgets.RINX_MUTED}});
            self.view.redraw(cx);
            return;
        }
        self.selected_role_user = Some(entry.user_id.clone());
        let current_text = match entry.power_level {
            room_admin::ViewerPowerLevel::Int(pl) => pl.to_string(),
            room_admin::ViewerPowerLevel::Infinite => String::new(),
        };
        self.view
            .text_input(cx, ids!(role_custom_input))
            .set_text(cx, &current_text);
        self.view.redraw(cx);
    }

    fn apply_role_level(&mut self, cx: &mut Cx, new_level: i64) {
        if self.roles_busy {
            return;
        }
        let Some(target_user_id) = self.selected_role_user.clone() else { return };
        let Some(admin) = self.admin_data.as_ref() else { return };
        if !admin.permissions.can_edit_power_levels {
            return;
        }
        if !admin.permissions.viewer_power_level.allows_assigning(new_level) {
            let mut status = self.view.label(cx, ids!(roles_status));
            status.set_text(cx, room_admin::RoleChangeError::NewLevelExceedsViewer.message());
            script_apply_eval!(cx, status, {draw_text +: {color: mod.widgets.RINX_DANGER_FG}});
            self.view.redraw(cx);
            return;
        }
        let (Some(owner), Some(room)) = (self.owner.clone(), self.room.clone()) else {
            return;
        };
        let is_self_demotion = target_user_id == owner
            && match admin.permissions.viewer_power_level {
                room_admin::ViewerPowerLevel::Int(current) => new_level < current,
                room_admin::ViewerPowerLevel::Infinite => false,
            };
        if is_self_demotion {
            let sole_admin = !room_admin::has_other_admin(&admin.member_roles, &owner);
            let body_text = if sole_admin {
                if crate::i18n::language() == crate::i18n::Language::Chinese {
                    format!(
                        "你即将把自己的权限等级降为 {new_level}。当前房间没有其他管理员，降权后你将永久失去管理权限且无法恢复。"
                    )
                } else {
                    format!(
                        "You are about to lower your own power level to {new_level}. No other administrator remains in this room — you will permanently lose admin control and may not be able to undo this."
                    )
                }
            } else if crate::i18n::language() == crate::i18n::Language::Chinese {
                format!(
                    "你即将把自己的权限等级降为 {new_level}。降权后你可能失去管理房间设置或恢复自身角色的权限。"
                )
            } else {
                format!(
                    "You are about to lower your own power level to {new_level}. You may lose permission to manage room settings or restore your role."
                )
            };
            let panel_uid = self.widget_uid();
            let confirm_owner = owner;
            let confirm_origin = self.origin.clone();
            let confirm_epoch = self.epoch;
            let confirm_room_id = room.room_id().clone();
            let confirm_target = target_user_id;
            crate::shared::confirmation_modal::confirm_removal(
                cx,
                crate::shared::confirmation_modal::ConfirmationModalContent {
                    title_text: room_admin::bilingual("Demote yourself?", "确认降低自身权限？")
                        .into(),
                    body_text: body_text.into(),
                    accept_button_text: Some(
                        room_admin::bilingual("Demote myself", "确认降权").into(),
                    ),
                    on_accept_clicked: Some(Box::new(move |cx| {
                        cx.action(ConfirmedSelfDemotion {
                            panel_uid,
                            owner: confirm_owner,
                            origin: confirm_origin,
                            epoch: confirm_epoch,
                            room_id: confirm_room_id,
                            target_user_id: confirm_target,
                            new_level,
                        });
                    })),
                    ..Default::default()
                },
            );
            return;
        }
        self.execute_role_level_update(cx, target_user_id, new_level);
    }

    fn execute_role_level_update(
        &mut self,
        cx: &mut Cx,
        target_user_id: OwnedUserId,
        new_level: i64,
    ) {
        if self.roles_busy || !self.pin_is_current() {
            return;
        }
        let (Some(owner), Some(room), Some(client)) =
            (self.owner.clone(), self.room.clone(), get_client())
        else {
            return;
        };
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let request = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.roles_request = request;
        self.roles_busy = true;
        self.view.label(cx, ids!(roles_status)).set_text(cx, crate::i18n::tr("Saving…"));
        let origin = self.origin.clone();
        let epoch = self.epoch;
        let room_id = room.room_id().clone();
        let target_clone = target_user_id.clone();
        spawn_async_task(async move {
            let result = tokio::time::timeout(INFO_TIMEOUT, async {
                let room = client
                    .get_room(&room_id)
                    .ok_or_else(|| crate::i18n::tr("This chat is no longer available.").to_owned())?;
                room_admin::update_member_power_level(&room, &owner, &target_clone, new_level).await
            })
            .await
            .unwrap_or_else(|_| Err(crate::i18n::tr("The chat information request timed out.").into()));
            Cx::post_action(MemberRoleUpdated {
                owner,
                origin,
                epoch,
                room_id,
                request,
                target_user_id,
                result,
            });
        });
        self.view.redraw(cx);
    }

    fn finish_role(&mut self, cx: &mut Cx, updated: &MemberRoleUpdated) {
        if self.owner.as_ref() != Some(&updated.owner)
            || self.origin != updated.origin
            || self.epoch != updated.epoch
            || self.roles_request != updated.request
            || !self.room.as_ref().is_some_and(|r| r.room_id() == &updated.room_id)
        {
            return;
        }
        self.roles_busy = false;
        match &updated.result {
            Ok(level) => {
                if let Some(admin) = self.admin_data.as_mut() {
                    admin.apply_role_update(&updated.owner, &updated.target_user_id, *level);
                    if let Some(data) = self.data.as_mut() {
                        let can_kick = admin.permissions.can_kick;
                        let viewer_pl = admin.permissions.viewer_power_level;
                        if !can_kick {
                            data.removable.clear();
                        } else if updated.target_user_id == updated.owner {
                            data.removable.retain(|uid| {
                                admin
                                    .member_roles
                                    .iter()
                                    .find(|e| &e.user_id == uid)
                                    .is_some_and(|e| viewer_pl.strictly_exceeds(e.power_level))
                            });
                        } else if !viewer_pl
                            .strictly_exceeds(room_admin::ViewerPowerLevel::Int(*level))
                        {
                            data.removable.remove(&updated.target_user_id);
                        } else if !is_hagency_service(&updated.target_user_id, &updated.owner)
                            && !data.banned_members.contains(&updated.target_user_id)
                        {
                            data.removable.insert(updated.target_user_id.clone());
                        }
                        self.removing &= !data.removable.is_empty();
                    }
                    if let Some(selected) = self.selected_role_user.as_ref() {
                        let still_editable = admin
                            .member_roles
                            .iter()
                            .find(|e| &e.user_id == selected)
                            .is_some_and(|e| e.can_edit);
                        if !still_editable {
                            self.selected_role_user = None;
                        }
                    }
                }
                self.cache_current_snapshot();
                let mut status = self.view.label(cx, ids!(roles_status));
                status.set_text(
                    cx,
                    room_admin::bilingual("Member role updated.", "成员角色等级已更新。"),
                );
                script_apply_eval!(cx, status, {draw_text +: {color: mod.widgets.RINX_SUCCESS_FG}});
                if let Some(room) = self.room.clone() {
                    self.fetch_info(cx, room);
                }
            }
            Err(err) => {
                let mut status = self.view.label(cx, ids!(roles_status));
                status.set_text(
                    cx,
                    &format!(
                        "{}: {err}",
                        room_admin::bilingual("Could not update role", "更新角色失败")
                    ),
                );
                script_apply_eval!(cx, status, {draw_text +: {color: mod.widgets.RINX_DANGER_FG}});
            }
        }
        self.view.redraw(cx);
    }

    fn open_knocks_panel(&mut self, cx: &mut Cx) {
        self.close_subpanels();
        self.managing_knocks = true;
        self.knocks_busy = false;
        self.adding = false;
        self.removing = false;
        let mut status = self.view.label(cx, ids!(knocks_status));
        status.set_text(cx, "");
        script_apply_eval!(cx, status, {draw_text +: {color: mod.widgets.RINX_MUTED}});
    }

    fn decide_knock(&mut self, cx: &mut Cx, user_id: OwnedUserId, approved: bool) {
        if self.knocks_busy || !self.pin_is_current() {
            return;
        }
        let (Some(owner), Some(room), Some(client)) =
            (self.owner.clone(), self.room.clone(), get_client())
        else {
            return;
        };
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let request = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.knocks_request = request;
        self.knocks_busy = true;
        self.view.label(cx, ids!(knocks_status)).set_text(
            cx,
            if approved {
                room_admin::bilingual("Approving request…", "正在批准入群申请…")
            } else {
                room_admin::bilingual("Rejecting request…", "正在拒绝入群申请…")
            },
        );
        let origin = self.origin.clone();
        let epoch = self.epoch;
        let room_id = room.room_id().clone();
        let target = user_id.clone();
        spawn_async_task(async move {
            let result = tokio::time::timeout(INFO_TIMEOUT, async {
                let room = client
                    .get_room(&room_id)
                    .ok_or_else(|| crate::i18n::tr("This chat is no longer available.").to_owned())?;
                if approved {
                    room_admin::approve_knock_request(&room, &target).await
                } else {
                    room_admin::reject_knock_request(&room, &target, None).await
                }
            })
            .await
            .unwrap_or_else(|_| Err(crate::i18n::tr("The chat information request timed out.").into()));
            Cx::post_action(KnockDecisionCompleted {
                owner,
                origin,
                epoch,
                room_id,
                request,
                user_id,
                approved,
                result,
            });
        });
        self.view.redraw(cx);
    }

    fn finish_knock(&mut self, cx: &mut Cx, done: &KnockDecisionCompleted) {
        if self.owner.as_ref() != Some(&done.owner)
            || self.origin != done.origin
            || self.epoch != done.epoch
            || self.knocks_request != done.request
            || !self.room.as_ref().is_some_and(|r| r.room_id() == &done.room_id)
        {
            return;
        }
        self.knocks_busy = false;
        match &done.result {
            Ok(()) => {
                if let Some(admin) = self.admin_data.as_mut() {
                    admin.knock_requests.retain(|k| k.user_id != done.user_id);
                }
                self.cache_current_snapshot();
                let mut status = self.view.label(cx, ids!(knocks_status));
                status.set_text(
                    cx,
                    if done.approved {
                        room_admin::bilingual("Invitation sent to requester.", "已批准并发送入群邀请。")
                    } else {
                        room_admin::bilingual("Join request rejected.", "已拒绝该入群申请。")
                    },
                );
                script_apply_eval!(cx, status, {draw_text +: {color: mod.widgets.RINX_SUCCESS_FG}});
            }
            Err(err) => {
                let mut status = self.view.label(cx, ids!(knocks_status));
                status.set_text(
                    cx,
                    &format!(
                        "{}: {err}",
                        room_admin::bilingual("Could not process join request", "处理入群申请失败")
                    ),
                );
                script_apply_eval!(cx, status, {draw_text +: {color: mod.widgets.RINX_DANGER_FG}});
            }
        }
        self.view.redraw(cx);
    }

    fn update_room(&mut self, cx: &mut Cx, room: RoomNameId, opening: bool) {
        if !self.pin_is_current()
            || self.room.as_ref().is_none_or(|current| current.room_id() != room.room_id())
        {
            self.load(cx, room);
        } else if opening {
            // Telegram-style Stale-While-Revalidate: keep current cached data visible at 0ms
            // while kicking off a silent background revalidation of the roster and permissions.
            self.adding = false;
            self.removing = false;
            self.close_subpanels();
            self.fetch_info(cx, room);
        }
    }
    fn load(&mut self, cx: &mut Cx, room: RoomNameId) {
        if self.owner.is_some() && !self.pin_is_current() {
            self.clear_account_cache();
        }
        self.clear();
        self.fetch_info(cx, room);
    }
    // Refresh metadata with 0ms optimistic cache hit + two-phase local/remote SWR revalidation
    // without clearing an in-flight Agent invitation or its original key.
    fn fetch_info(&mut self, cx: &mut Cx, room: RoomNameId) {
        self.room = Some(room.clone());
        let epoch = crate::account_session::epoch();
        let Some(client) = get_client() else { return };
        let Some(owner) = client.user_id().map(ToOwned::to_owned) else {
            return;
        };
        if epoch != crate::account_session::epoch() || crate::sliding_sync::account_changing() {
            return;
        }
        let origin = client.homeserver().to_string();
        let pin = AccountCachePin {
            owner: owner.clone(),
            origin: origin.clone(),
            epoch,
        };
        // Restore cached data immediately (0ms optimistic open) if available for this account pin.
        if self.data.as_ref().is_none_or(|d| d.room.room_id() != room.room_id()) {
            if let Some(cached) = self.lookup_cached_room(&pin, room.room_id()) {
                self.data = Some(cached.data);
                self.admin_data = cached.admin;
                self.invalidate_members();
            }
        }
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        self.request = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.owner = Some(owner.clone());
        let request = self.request;
        self.origin = origin.clone();
        self.epoch = epoch;
        let room_id = room.room_id().clone();
        self.encryption.load(&client, &room_id);
        self.member_owners.clear();
        self.invalidate_members();
        if let Some(data)=self.data.as_mut() {group_members(&mut data.members,&self.member_owners);}
        let ownership_owner=owner.clone();let ownership_origin=origin.clone();let ownership_room=room_id.clone();
        spawn_async_task(async move {
            let result=tokio::time::timeout(std::time::Duration::from_secs(30),fetch_member_owners(ownership_room.as_str(),&ownership_owner)).await.unwrap_or_else(|_|Err("room_discovery_unavailable".into()));
            Cx::post_action(MemberOwnershipLoaded {owner:ownership_owner,origin:ownership_origin,epoch,room_id:ownership_room,request,result});
        });
        cx.stop_timer(self.load_timer);
        self.load_timer = cx.start_timeout(INFO_TIMEOUT.as_secs_f64());
        self.load_deadline = Some(std::time::Instant::now() + INFO_TIMEOUT);
        self.failed = false;
        let had_cached_data = self.data.is_some();
        if had_cached_data {
            self.status.clear();
        } else {
            self.status = crate::i18n::tr("Loading chat information…").into();
            self.view
                .portal_list(cx, ids!(list))
                .set_first_id_and_scroll(0, 0.0);
        }
        self.view.redraw(cx);
        spawn_async_task(async move {
            async fn collect_snapshot(
                room: &matrix_sdk::Room,
                owner: &OwnedUserId,
            ) -> Result<(ChatInfoData, room_admin::RoomAdminData), String> {
                let (members_res, knocks_res, levels_res, mode, room_name_id) = tokio::join!(
                    room.members_no_sync(
                        RoomMemberships::JOIN | RoomMemberships::BAN | RoomMemberships::INVITE
                    ),
                    room.members_no_sync(RoomMemberships::KNOCK),
                    room.power_levels(),
                    room.user_defined_notification_mode(),
                    RoomNameId::from_room(room),
                );
                let raw_members = members_res.map_err(|e| e.to_string())?;
                let knock_members = knocks_res.unwrap_or_default();
                let banned_members: HashSet<OwnedUserId> = raw_members
                    .iter()
                    .filter(|m| *m.membership() == ruma::events::room::member::MembershipState::Ban)
                    .map(|m| m.user_id().to_owned())
                    .collect();
                let invited: HashSet<OwnedUserId> = raw_members
                    .iter()
                    .filter(|m| {
                        *m.membership() == ruma::events::room::member::MembershipState::Invite
                    })
                    .map(|m| m.user_id().to_owned())
                    .collect();
                let mut members: Vec<UserProfile> = raw_members
                    .into_iter()
                    .map(|member| UserProfile {
                        user_id: member.user_id().to_owned(),
                        username: member.display_name().map(ToOwned::to_owned),
                        avatar_state: AvatarState::Known(
                            member.avatar_url().map(ToOwned::to_owned),
                        ),
                    })
                    .collect();
                sort_members_fast(&mut members, false);

                let levels = levels_res.ok();
                let removable = levels
                    .as_ref()
                    .map(|l| removable_members(l, owner, &members, &banned_members))
                    .unwrap_or_default();
                let can_rename = levels
                    .as_ref()
                    .is_some_and(|l| l.user_can_send_state(owner, StateEventType::RoomName));
                let admin = room_admin::RoomAdminData::build(
                    room.avatar_url(),
                    room.join_rule(),
                    room.history_visibility_or_default(),
                    levels.as_ref(),
                    owner,
                    &members,
                    &banned_members,
                    &invited,
                    &knock_members,
                );
                let data = ChatInfoData {
                    room: room_name_id,
                    can_invite: levels.as_ref().is_some_and(|l| l.user_can_invite(owner)),
                    can_add_agent: levels.as_ref().is_some_and(|l| {
                        super::agent_service::Access::for_levels(l, owner).allowed(
                            members.iter().any(|m| is_hagency_service(&m.user_id, owner)),
                            banned_members.iter().any(|m| is_hagency_service(m, owner)),
                            l.user_can_invite(owner),
                        )
                    }),
                    topic: room.topic().unwrap_or_default(),
                    members,
                    banned_members,
                    removable,
                    can_rename,
                    invited,
                    mode,
                };
                Ok((data, admin))
            }

            let Some(sdk_room) = client.get_room(room.room_id()) else {
                Cx::post_action(ChatInfoLoaded {
                    owner,
                    origin,
                    epoch,
                    room_id,
                    request,
                    is_local_snapshot: false,
                    admin: None,
                    result: Err(crate::i18n::tr("This chat is no longer available.").to_owned()),
                });
                return;
            };

            // Phase 1: if the room was not already rendered from memory cache, immediately emit
            // the local SDK store snapshot (0 network round-trips) for instant member grid render.
            if !had_cached_data {
                if let Ok((local_data, local_admin)) = collect_snapshot(&sdk_room, &owner).await {
                    if !local_data.members.is_empty() || !local_data.topic.is_empty() {
                        Cx::post_action(ChatInfoLoaded {
                            owner: owner.clone(),
                            origin: origin.clone(),
                            epoch,
                            room_id: room_id.clone(),
                            request,
                            is_local_snapshot: true,
                            admin: Some(local_admin),
                            result: Ok(local_data),
                        });
                    }
                }
            }

            // Phase 2: revalidate roster & permissions against the homeserver concurrently.
            let final_res = tokio::time::timeout(INFO_TIMEOUT, async {
                crate::room_members::reload(&sdk_room).await;
                collect_snapshot(&sdk_room, &owner).await
            })
            .await
            .unwrap_or_else(|_| Err(crate::i18n::tr("The chat information request timed out.").into()));

            let (result, admin) = match final_res {
                Ok((data, admin)) => (Ok(data), Some(admin)),
                Err(err) => (Err(err), None),
            };
            Cx::post_action(ChatInfoLoaded {
                owner,
                origin,
                epoch,
                room_id,
                request,
                is_local_snapshot: false,
                admin,
                result,
            });
        });
    }

    fn pin_is_current(&self) -> bool {
        #[cfg(feature = "onboarding-test-support")]
        if self.review_mode {return get_client().is_none();}
        self.owner == current_user_id()
            && self.encryption.current()
            && self.epoch == crate::account_session::epoch()
            && !crate::sliding_sync::account_changing()
            && get_client().is_some_and(|client| client.homeserver().as_str() == self.origin)
    }
    fn accepts(&self, loaded: &ChatInfoLoaded) -> bool {
        self.pin_is_current() && self.matches_response(loaded)
    }
    fn matches_response(&self, loaded: &ChatInfoLoaded) -> bool {
        self.owner.as_ref() == Some(&loaded.owner)
            && self.origin == loaded.origin
            && self.epoch == loaded.epoch
            && self.request == loaded.request
            && self
                .room
                .as_ref()
                .is_some_and(|room| room.room_id() == &loaded.room_id)
            && match &loaded.result {
                Ok(data) => data.room.room_id() == &loaded.room_id,
                Err(_) => true,
            }
    }
    fn ownership_response_matches(&self, loaded: &MemberOwnershipLoaded) -> bool {
        self.owner.as_ref()==Some(&loaded.owner) && self.origin==loaded.origin && self.epoch==loaded.epoch && self.request==loaded.request
            && self.room.as_ref().is_some_and(|room|room.room_id()==&loaded.room_id)
    }
    fn agent_call_matches(&self, loaded: &RoomAgentsLoaded) -> bool {
        self.owner.as_ref() == Some(&loaded.owner) && self.origin == loaded.origin && self.epoch == loaded.epoch && self.agent_request == loaded.request
            && self.room.as_ref().is_some_and(|room| room.room_id() == &loaded.room_id)
    }
    fn agent_response_matches(&self, loaded: &RoomAgentsLoaded) -> bool {
        self.agent_call_matches(loaded)
            && loaded.result.as_ref().map_or(true, |value| if loaded.binding {value["creation"]["binding"]["roomId"] == loaded.room_id.as_str()} else {value["roomId"] == loaded.room_id.as_str()})
    }
    fn close_agent_picker(&mut self, cx: &mut Cx) {
        let modal = self.view.modal(cx, ids!(agent_picker_modal));
        if self.agent_picker_open || modal.is_open() {
            self.agent_picker_open = false;
            // Modal dismissal does not close a dropdown's separate popup.
            // Release its sweep lock before hiding the containing modal.
            if let Some(mut dropdown) = self.view.drop_down(cx, ids!(my_agents)).borrow_mut() {
                dropdown.set_closed(cx);
            }
            modal.close(cx);
            cx.redraw_all();
        }
    }
    fn show_agent_slow(&mut self, cx: &mut Cx, binding: bool) {
        self.agent_slow=true;
        self.view.label(cx,ids!(agent_status)).set_text(cx,crate::i18n::tr(if binding {
            "Still waiting for the server. You can close this panel; the original request will continue."
        } else {"Checking is taking longer than expected. You can close this panel and return later."}));
        self.view.redraw(cx);
    }
    fn finish_agent_request(&mut self, cx: &mut Cx, loaded: &RoomAgentsLoaded) {
        // A response for this exact call always releases its waiting state.
        // A malformed/cross-room payload is an error, not an ignored completion.
        self.agent_busy=false;
        self.agent_slow=false;
        self.agent_added=false;
        self.agent_pending=false;
        self.view.button(cx,ids!(resume_agent_requests)).set_visible(cx,false);
        let result = if self.agent_response_matches(loaded) {loaded.result.clone()}
            else {Err("invalid_server_response".into())};
        self.log_bind_outcome(cx, loaded);
        let mut error = None;
        let message = match &result {
            Ok(value) if loaded.binding => match value["commandState"].as_str() {
                Some("active") if value["creation"]["binding"]["state"] == "active" => {
                    self.agent_added=true;
                    "Agent added. In a group, @ the Agent to request a reply."
                }
                Some("pending") => {
                    self.agent_pending=true;
                    "The request is saved. The Agent is still joining. You can close this panel or check its status."
                }
                Some("suspended") => {error=Some("agent_binding_suspended");agent_binding_error("agent_binding_suspended")}
                _ => {error=Some("invalid_server_response");agent_binding_error("invalid_server_response")}
            },
            Ok(value) => {
                self.agent_project=value["projectId"].as_str().unwrap_or("").into();
                // An Agent already in this Room (a joined member, or this is its own
                // private chat with its owner) has nothing left to add.
                let active: Vec<serde_json::Value> = value["agents"].as_array().map(|rows|rows.iter().filter(|a|a["state"] == "active").cloned().collect()).unwrap_or_default();
                let (here, rest): (Vec<_>, Vec<_>) = active.into_iter().partition(|a| self.agent_here(a));
                let already_here = here.len();
                self.agents=rest;
                let labels=std::iter::once(crate::i18n::tr("Choose my Agent").to_owned()).chain(self.agents.iter().map(|a|a["displayName"].as_str().filter(|name|!name.is_empty()).unwrap_or("Agent").to_owned())).collect();
                self.view.drop_down(cx,ids!(my_agents)).set_labels(cx,labels);
                self.view.drop_down(cx,ids!(my_agents)).set_selected_item(cx,0);
                if self.agents.is_empty() && already_here > 0 {"All of your active Agents are already in this Room."}
                else if self.agents.is_empty() {"No active Agents owned by you are available."}
                else if self.agent_project.is_empty() {"Choose an Agent you own to bind to this Room. Adding it also links this Room under your Agent space. Members of this Room can then @ it; it does not contribute its resources to a pool."}
                else {"Choose an Agent you own to bind to this Room. Adding it lets members of this Room @ it; it does not contribute its resources to a pool."}
            },
            Err(code) => {error=Some(code.as_str());agent_binding_error(code)},
        };
        let text=self.bind_error_text(cx,error).unwrap_or_else(||crate::i18n::tr(message).to_owned());
        let mut label=self.view.label(cx,ids!(agent_status));
        label.set_text(cx,&text);
        if error.is_some() {script_apply_eval!(cx,label,{draw_text +: {color: mod.widgets.RINX_DANGER_FG}});}
        else if self.agent_added {script_apply_eval!(cx,label,{draw_text +: {color: mod.widgets.RINX_SUCCESS_FG}});}
        else {script_apply_eval!(cx,label,{draw_text +: {color: mod.widgets.RINX_MUTED}});}
        self.view.button(cx,ids!(resume_agent_requests)).set_visible(cx,error==Some("agent_command_recovery_required"));
        cx.redraw_all();
    }
    fn request_agents(&mut self, cx: &mut Cx, binding: bool) {
        if self.agent_busy || !self.pin_is_current() {return;}
        if self.data.as_ref().is_some_and(|data| !data.can_add_agent) {
            enqueue_popup_notification(crate::i18n::tr(super::agent_service::HELP), PopupKind::Info, Some(6.0));
            return;
        }
        let (Some(owner),Some(room)) = (self.owner.clone(),self.room.clone()) else {return;};
        let service = crate::hagency::backend::Service::for_current().ok();
        #[cfg(feature = "onboarding-test-support")]
        let offline_review = self.review_mode && get_client().is_none();
        #[cfg(not(feature = "onboarding-test-support"))]
        let offline_review = false;
        if service.is_none() && !offline_review {return;}
        let command = if binding {
            let Some(index) = self.view.drop_down(cx,ids!(my_agents)).selected_item().checked_sub(1) else {return;};
            if self.selected_agent_in_room(cx) {return;}
            let Some(agent) = self.agents.get(index).and_then(|a| a["id"].as_str()) else {return;};
            // One key per Agent and Room: a retry after registering the Room
            // (the Project is then known) repeats the same request.
            let fingerprint = serde_json::to_string(&(agent,room.room_id())).unwrap_or_default();
            if self.agent_command.as_ref().is_none_or(|(old,_)|old != &fingerprint) {self.agent_command=Some((fingerprint,uuid::Uuid::new_v4().to_string()));}
            let key = self.agent_command.as_ref().map(|(_,key)|key.clone()).unwrap_or_default();
            Some((agent.to_owned(), self.agent_project.clone(), key))
        } else {None};
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        self.agent_request=NEXT.fetch_add(1,std::sync::atomic::Ordering::Relaxed);
        let request=self.agent_request;
        let origin=self.origin.clone();
        let epoch=self.epoch;
        let room_id=room.room_id().clone();
        self.agent_busy=true;
        self.agent_slow=false;
        self.agent_added=false;
        self.agent_pending=false;
        self.agent_picker_open=true;
        self.view.label(cx, ids!(agent_room)).set_text(cx, &room.to_string());
        self.view.modal(cx, ids!(agent_picker_modal)).open(cx);
        self.view.label(cx,ids!(agent_status)).set_text(cx,crate::i18n::tr(if binding {"Adding Agent to this Room…"} else {"Checking this Room and your Agents…"}));
        let mut status = self.view.label(cx,ids!(agent_status));
        script_apply_eval!(cx,status,{draw_text +: {color: mod.widgets.RINX_MUTED}});
        self.view.button(cx,ids!(resume_agent_requests)).set_visible(cx,false);
        if !binding {self.view.button(cx, ids!(resume_agent_requests)).set_visible(cx, false);self.agents.clear(); self.agent_project.clear(); self.view.drop_down(cx,ids!(my_agents)).set_labels(cx,vec![crate::i18n::tr("Choose my Agent").into()]);}
        if let Some(service) = service {spawn_async_task(async move {
            let future = async {
                // Listing writes nothing; only Add registers a Room no Project lists.
                if let Some((agent,project,key))=command {crate::home::room_registration::bind_registering(&service, room_id.as_str(), &agent, &project, &key).await}
                else {crate::home::room_registration::agents_to_add(&service, room_id.as_str()).await}
            };
            tokio::pin!(future);
            let result = tokio::select! {
                result = &mut future => result,
                _ = tokio::time::sleep(std::time::Duration::from_secs(15)) => {
                    Cx::post_action(RoomAgentsSlow {owner:owner.clone(),origin:origin.clone(),epoch,room_id:room_id.clone(),request,binding});
                    future.await
                }
            };
            Cx::post_action(RoomAgentsLoaded {owner,origin,epoch,room_id:room_id.clone(),request,binding,result});
        });}
        cx.redraw_all();
    }
    fn clear(&mut self) {
        self.encryption = Default::default();
        self.owner = None;
        self.origin.clear();
        self.epoch = 0;
        self.room = None;
        self.request = 0;
        self.load_deadline = None;
        self.data = None;
        self.admin_data = None;
        self.invalidate_members();
        self.member_owners.clear();
        self.status.clear();
        self.failed = false;
        self.choosing_notifications = false;
        self.adding = false;
        self.removing = false;
        self.renaming = false;
        self.rename_busy = false;
        self.rename_request = 0;
        self.editing_topic = false;
        self.topic_busy = false;
        self.topic_request = 0;
        self.editing_avatar = false;
        self.avatar_busy = false;
        self.avatar_request = 0;
        self.room_avatar_state = AvatarState::Unknown;
        self.editing_access = false;
        self.access_busy = false;
        self.access_request = 0;
        self.editing_roles = false;
        self.roles_busy = false;
        self.roles_request = 0;
        self.selected_role_user = None;
        self.managing_knocks = false;
        self.knocks_busy = false;
        self.knocks_request = 0;
        self.threads_open = false;
        self.nicknaming = false;
        self.nick_busy = false;
        self.nick_request = 0;
        self.focus_input = None;
        self.rendered_rows.clear(); self.rendered_cells.clear();
        self.agent_request = 0;
        self.agent_busy = false;
        self.agent_added = false;
        self.agent_pending = false;
        self.agent_slow = false;
        self.agent_project.clear();
        self.agents.clear();
        self.agent_command = None;
        self.agent_picker_open = false;
        self.services_open = false;
        self.memory_open = false;
        self.skills_open = false;
        self.services_busy = false;
        self.services_request = 0;
        self.services.clear();
    }
}

impl ScriptHook for MobileChatInfo {
    fn on_after_apply(&mut self, _: &mut ScriptVm, apply: &Apply, _: &mut Scope, _: ScriptValue) {
        if !apply.is_animate() { self.invalidate_members(); }
    }
    fn on_after_reload(&mut self, _: &mut ScriptVm) { self.invalidate_members(); }
}
impl MobileChatInfo {
    fn invalidate_members(&mut self) {
        self.member_rows = None;
        self.rendered_cells.clear();
        self.last_avatar.clear();
    }
}

impl Widget for MobileChatInfo {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        if self.owner.is_some() && !self.pin_is_current() {
            self.clear_account_cache();
            self.clear();
        }
        if self.load_timer.is_event(event).is_some() && self.load_deadline.is_some() {
            self.fail_load(cx, crate::i18n::tr("The chat information request timed out."));
        }
        if matches!(event, Event::Signal) && self.encryption.observe_sync() {
            self.view.redraw(cx);
        }
        if !self.agent_picker_open {
            self.close_agent_picker(cx);
        }
        // Let the overlay consume input before the underlying members panel.
        if self.agent_picker_open && !matches!(event, Event::Actions(_) | Event::Signal) {
            let picker = self.view.drop_down(cx, ids!(my_agents));
            crate::shared::dropdown::fit_agent_menu(cx, picker, &mut self.agent_menu_width);
            self.view.modal(cx, ids!(agent_picker_modal)).handle_event(cx, event, scope);
        } else {
            if self.any_subpanel_open()
                && (event.back_pressed()
                    || matches!(
                        event,
                        Event::KeyDown(KeyEvent {
                            key_code: KeyCode::Escape,
                            ..
                        })
                    ))
            {
                self.step_back_subpanel(cx);
                return;
            }
            self.view.handle_event(cx, event, scope);
        }
        if let Event::Actions(actions) = event {
            for action in actions {
                if let Some(reply) = action.downcast_ref::<encryption::Reply>() && self.encryption.finish(reply) {
                    self.view.redraw(cx);
                }
                #[cfg(feature = "agent_chat")]
                let roster_changed = action.downcast_ref::<crate::agent_access::room_roster::RoomRosterChanged>()
                    .is_some_and(|update| update.epoch == self.epoch && self.room.as_ref().is_some_and(|r| &update.room == r.room_id()));
                #[cfg(not(feature = "agent_chat"))]
                let roster_changed = false;
                if roster_changed || matches!(action.downcast_ref::<crate::agent_access::AgentAccessAction>(),
                    Some(crate::agent_access::AgentAccessAction::Changed(id)) if id.as_ref().is_none_or(|id| self.room.as_ref().is_some_and(|r| id == r.room_id())))
                {
                    self.invalidate_members();
                    self.view.redraw(cx);
                }
                if let Some(verified) = action.downcast_ref::<crate::verification::VerificationStateAction>()
                    && verified.state == matrix_sdk::encryption::VerificationState::Verified
                    && verified.pin.is_current() && self.pin_is_current()
                    && (self.failed || self.load_deadline.is_some())
                    && let Some(room) = self.room.clone()
                { self.fetch_info(cx, room); }
                if let Some(loaded) = action.downcast_ref::<RoomServicesLoaded>()
                    && self.pin_is_current() && self.services_response_matches(loaded) {
                    self.services_busy = false;
                    match &loaded.result {
                        Ok(value) => {
                            self.services = value["services"].as_array().cloned().unwrap_or_default();
                            let labels = std::iter::once(crate::i18n::tr("Choose an Agent").to_owned()).chain(self.services.iter().map(|s|s["displayName"].as_str().filter(|n|!n.is_empty()).unwrap_or("Agent").to_owned())).collect();
                            self.view.drop_down(cx, ids!(room_services)).set_labels(cx, labels);
                            let selected = usize::from(!self.services.is_empty());
                            self.view.drop_down(cx, ids!(room_services)).set_selected_item(cx, selected);
                            let status = self.services.first().map(room_service_status).unwrap_or_else(||crate::i18n::tr("None of your Agents is bound to this Room. Add one with + among the members.").into());
                            self.view.label(cx, ids!(services_status)).set_text(cx, &status);
                        }
                        Err(_) => {self.view.label(cx, ids!(services_status)).set_text(cx, crate::i18n::tr("Could not load Agent services. Refresh to retry."));}
                    }
                    self.view.redraw(cx);
                }
                if let Some(update) = action.downcast_ref::<crate::sliding_sync::UserPowerLevelsUpdated>()
                    && self.pin_is_current() && update.epoch == self.epoch
                    && let Some(data) = self.data.as_mut()
                    && update.is_current_for(data.room.room_id())
                {
                    data.can_invite = update.power_levels.can_invite();
                    data.can_add_agent = self.owner.as_ref().is_some_and(|owner| update.power_levels.agent_access().allowed(
                        data.members.iter().any(|m| is_hagency_service(&m.user_id, owner)),
                        data.banned_members.iter().any(|m| is_hagency_service(m, owner)), data.can_invite));
                    self.view.redraw(cx);
                }
                if let Some(update) = action.downcast_ref::<ChatMembershipChanged>()
                    && update.epoch == self.epoch && self.pin_is_current()
                    && self.room.as_ref().is_some_and(|room| room.room_id() == &update.room_id)
                    && let Some(room) = self.room.clone()
                { self.fetch_info(cx, room); }
                // The viewer's rights in the room changed, or a member was just removed:
                // either changes who is listed and who can be removed.
                if let Some(changed) = action.downcast_ref::<MemberAbilitiesInvalidated>()
                    && changed.epoch == self.epoch && self.pin_is_current()
                    && self.room.as_ref().is_some_and(|room| room.room_id() == &changed.room_id)
                    && let Some(room) = self.room.clone()
                { self.fetch_info(cx, room); }
                if matches!(
                    action.downcast_ref::<LogoutAction>(),
                    Some(LogoutAction::ClearAppState { .. })
                ) {
                    self.clear_account_cache();
                    self.clear();
                }
                if let Some(slow) = action.downcast_ref::<RoomAgentsSlow>() {
                    let call = slow.call();
                    if self.pin_is_current() && self.agent_call_matches(&call) && self.agent_busy {
                        self.show_agent_slow(cx, slow.binding);
                    }
                }
                if let Some(loaded)=action.downcast_ref::<RoomAgentsLoaded>() {
                    if self.pin_is_current() && self.agent_call_matches(loaded) {
                        self.finish_agent_request(cx, loaded);
                    }
                }
                if let Some(loaded) = action.downcast_ref::<MemberOwnershipLoaded>() {
                    if self.pin_is_current() && self.ownership_response_matches(loaded) {
                        self.invalidate_members();
                        self.member_owners = loaded.result.as_ref().map(|(owners, _)| owners.clone()).unwrap_or_default();
                        if let Some(data)=self.data.as_mut() {group_members(&mut data.members,&self.member_owners);}
                        self.view.redraw(cx);
                    }
                }
                if let Some(loaded) = action.downcast_ref::<ChatInfoLoaded>() {
                    if self.accepts(loaded) {
                        if !loaded.is_local_snapshot {
                            self.finish_load(cx);
                        }
                        match &loaded.result {
                            Ok(data) => {
                                let mut data = data.clone();
                                group_members(&mut data.members, &self.member_owners);
                                let unchanged = self
                                    .data
                                    .as_ref()
                                    .is_some_and(|old| chat_info_data_eq(old, &data))
                                    && self.admin_data == loaded.admin
                                    && !self.failed
                                    && self.status.is_empty();
                                self.removing &= !data.removable.is_empty();
                                self.adding &= data.can_invite;
                                self.renaming &= data.can_rename;
                                self.data = Some(data);
                                if loaded.admin.is_some() {
                                    self.admin_data = loaded.admin.clone();
                                }
                                self.editing_topic &= self.can_edit_topic();
                                self.failed = false;
                                self.status.clear();
                                self.cache_current_snapshot();
                                if unchanged {
                                    #[cfg(test)]
                                    {
                                        self.diff_skips += 1;
                                    }
                                } else {
                                    self.invalidate_members();
                                    self.view.redraw(cx);
                                }
                            }
                            Err(error) => {
                                if !loaded.is_local_snapshot {
                                    if self.data.is_some() {
                                        enqueue_popup_notification(
                                            crate::i18n::format(
                                                "Could not load chat information: {error}",
                                                &[("error", error.clone())],
                                            ),
                                            PopupKind::Error,
                                            Some(5.0),
                                        );
                                    } else {
                                        self.fail_load(cx, error);
                                    }
                                }
                            }
                        }
                    }
                }
                if let Some(renamed) = action.downcast_ref::<RoomRenamed>()
                    && self.pin_is_current() && self.rename_response_matches(renamed)
                { self.finish_rename(cx, renamed); }
                if let Some(updated) = action.downcast_ref::<TopicUpdated>()
                    && self.pin_is_current() && self.topic_response_matches(updated)
                { self.finish_topic(cx, updated); }
                if let Some(picked) = action.downcast_ref::<RoomAvatarFilePicked>()
                    && self.pin_is_current()
                { self.upload_picked_avatar(cx, picked); }
                if let Some(updated) = action.downcast_ref::<RoomAvatarUpdated>()
                    && self.pin_is_current()
                { self.finish_avatar(cx, updated); }
                if let Some(updated) = action.downcast_ref::<RoomAccessUpdated>()
                    && self.pin_is_current()
                { self.finish_access(cx, updated); }
                if let Some(updated) = action.downcast_ref::<MemberRoleUpdated>()
                    && self.pin_is_current()
                { self.finish_role(cx, updated); }
                if let Some(confirmed) = action.downcast_ref::<ConfirmedSelfDemotion>()
                    && confirmed.panel_uid == self.widget_uid()
                    && self.pin_is_current()
                    && self.owner.as_ref() == Some(&confirmed.owner)
                    && self.origin == confirmed.origin
                    && self.epoch == confirmed.epoch
                    && self.room.as_ref().is_some_and(|r| r.room_id() == &confirmed.room_id)
                {
                    self.execute_role_level_update(
                        cx,
                        confirmed.target_user_id.clone(),
                        confirmed.new_level,
                    );
                }
                if let Some(done) = action.downcast_ref::<KnockDecisionCompleted>()
                    && self.pin_is_current()
                { self.finish_knock(cx, done); }
                if let Some(set) = action.downcast_ref::<NicknameSet>()
                    && self.pin_is_current() && self.nick_response_matches(set)
                { self.finish_nickname(cx, set); }
                if let Some(update) = action.downcast_ref::<RoomNotificationModeUpdated>() {
                    if let Some(data) = self.data.as_mut() {
                        if data.room.room_id() == &update.room_id {
                            data.mode = update.mode;
                            self.cache_current_snapshot();
                            self.view.redraw(cx);
                        }
                    }
                }
            }
            if self.view.button(cx, ids!(services_back)).clicked(actions) {self.services_open=false;self.view.redraw(cx);return;}
            if self.view.button(cx, ids!(memory_back)).clicked(actions) {self.memory_open=false;self.view.redraw(cx);return;}
            if self.view.button(cx, ids!(skills_back)).clicked(actions) {self.skills_open=false;self.view.redraw(cx);return;}
            if self.view.button(cx, ids!(threads_back)).clicked(actions) {self.threads_open=false;self.view.redraw(cx);return;}
            if self.view.button(cx, ids!(rename_back)).clicked(actions) {self.renaming=false;self.view.redraw(cx);return;}
            if self.renaming && (self.view.button(cx, ids!(rename_save)).clicked(actions)
                || self.view.text_input(cx, ids!(rename_input)).returned(actions).is_some()) {self.save_name(cx);return;}
            if self.view.button(cx, ids!(topic_back)).clicked(actions) {self.editing_topic=false;self.view.redraw(cx);return;}
            if self.editing_topic && self.view.button(cx, ids!(topic_save)).clicked(actions) {self.save_topic(cx);return;}
            if self.view.button(cx, ids!(avatar_back)).clicked(actions) {self.editing_avatar=false;self.view.redraw(cx);return;}
            if self.editing_avatar && self.view.button(cx, ids!(avatar_upload)).clicked(actions) {self.pick_room_avatar(cx);return;}
            if self.editing_avatar && self.view.button(cx, ids!(avatar_remove)).clicked(actions) {self.remove_room_avatar(cx);return;}
            if self.view.button(cx, ids!(access_back)).clicked(actions) {self.editing_access=false;self.view.redraw(cx);return;}
            if self.editing_access && self.view.button(cx, ids!(join_rule_save)).clicked(actions) {self.save_join_rule(cx);return;}
            if self.editing_access && self.view.button(cx, ids!(history_visibility_save)).clicked(actions) {self.save_history_visibility(cx);return;}
            if self.view.button(cx, ids!(roles_back)).clicked(actions) {self.editing_roles=false;self.selected_role_user=None;self.view.redraw(cx);return;}
            if self.editing_roles {
                if self.view.button(cx, ids!(role_preset_admin)).clicked(actions) {self.apply_role_level(cx, room_admin::ROLE_ADMIN_LEVEL);return;}
                if self.view.button(cx, ids!(role_preset_mod)).clicked(actions) {self.apply_role_level(cx, room_admin::ROLE_MODERATOR_LEVEL);return;}
                if self.view.button(cx, ids!(role_preset_default)).clicked(actions) {
                    let default_pl = self.admin_data.as_ref().map_or(room_admin::ROLE_DEFAULT_LEVEL, |a| a.permissions.users_default);
                    self.apply_role_level(cx, default_pl);
                    return;
                }
                if self.view.button(cx, ids!(role_custom_apply)).clicked(actions)
                    || self.view.text_input(cx, ids!(role_custom_input)).returned(actions).is_some()
                {
                    let raw = self.view.text_input(cx, ids!(role_custom_input)).text();
                    match room_admin::parse_power_level_input(&raw) {
                        Ok(level) => self.apply_role_level(cx, level),
                        Err(err) => {
                            let mut status = self.view.label(cx, ids!(roles_status));
                            status.set_text(cx, err.message());
                            script_apply_eval!(cx, status, {draw_text +: {color: mod.widgets.RINX_DANGER_FG}});
                            self.view.redraw(cx);
                        }
                    }
                    return;
                }
                let roles_list = self.view.portal_list(cx, ids!(roles_list));
                for (index, widget) in roles_list.items_with_actions(actions) {
                    if roles_list.was_scrolling() { continue; }
                    if widget.navigation_bar_button(cx, ids!(row)).clicked(actions) {
                        if let Some(entry) = self.admin_data.as_ref().and_then(|a| a.member_roles.get(index)).cloned() {
                            self.select_role_member(cx, &entry);
                        }
                        return;
                    }
                }
            }
            if self.view.button(cx, ids!(knocks_back)).clicked(actions) {self.managing_knocks=false;self.view.redraw(cx);return;}
            if self.managing_knocks {
                let knocks_list = self.view.portal_list(cx, ids!(knocks_list));
                for (index, widget) in knocks_list.items_with_actions(actions) {
                    if knocks_list.was_scrolling() { continue; }
                    let Some(req) = self.admin_data.as_ref().and_then(|a| a.knock_requests.get(index)).cloned() else { continue; };
                    if req.can_approve && widget.button(cx, ids!(knock_approve)).clicked(actions) {
                        self.decide_knock(cx, req.user_id, true);
                        return;
                    }
                    if req.can_reject && widget.button(cx, ids!(knock_reject)).clicked(actions) {
                        self.decide_knock(cx, req.user_id, false);
                        return;
                    }
                }
            }
            if self.view.button(cx, ids!(nick_back)).clicked(actions) {self.nicknaming=false;self.view.redraw(cx);return;}
            if self.nicknaming && (self.view.button(cx, ids!(nick_save)).clicked(actions)
                || self.view.text_input(cx, ids!(nick_input)).returned(actions).is_some()) {self.save_nickname(cx);return;}
            if self.services_open && self.view.button(cx, ids!(refresh_services)).clicked(actions) {self.load_services(cx);return;}
            if self.view.drop_down(cx, ids!(room_services)).changed(actions).is_some()
                && let Some(index) = self.view.drop_down(cx, ids!(room_services)).selected_item().checked_sub(1)
                && let Some(service) = self.services.get(index) {
                self.view.label(cx, ids!(services_status)).set_text(cx, &room_service_status(service));
            }
            if self.services_open && self.view.button(cx, ids!(configure_service)).clicked(actions) && self.pin_is_current() && !self.services_busy
                && let Some(index) = self.view.drop_down(cx, ids!(room_services)).selected_item().checked_sub(1)
                && let Some((agent, binding)) = self.services.get(index).and_then(openable_service) {
                cx.action(crate::hagency::ui::HagencyAction::AgentRun {agent_id:agent.into(),binding_id:binding.into()});
                return;
            }
            if self.view.navigation_bar_button(cx, ids!(history_search)).clicked(actions) || self.view.navigation_bar_button(cx, ids!(history_media)).clicked(actions) {
                if self.pin_is_current() && let Some(data) = self.data.as_ref() {
                    let request = super::room_history::RoomHistoryAction::Open {room: data.room.clone(), filter: if self.view.navigation_bar_button(cx, ids!(history_search)).clicked(actions) {super::room_history::HistoryFilter::Messages} else {super::room_history::HistoryFilter::Media}};
                    if self.history_in_room {cx.widget_action(self.widget_uid(), request);} else {cx.action(request);}
                }
                return;
            }
            if self.view.button(cx, ids!(close_agent_picker)).clicked(actions)
                || self.view.modal(cx, ids!(agent_picker_modal)).dismissed(actions) {
                self.close_agent_picker(cx);
                return;
            }
            if self.view.drop_down(cx,ids!(my_agents)).changed(actions).is_some() && !self.agent_busy {
                self.agent_added=false;self.agent_pending=false;
                let status=self.selected_agent_status(cx);
                self.view.label(cx,ids!(agent_status)).set_text(cx,&status);
                cx.redraw_all();
            }
            if self.view.button(cx,ids!(invite_selected_agent)).clicked(actions) {self.request_agents(cx,true);return;}
            if self.view.button(cx,ids!(resume_agent_requests)).clicked(actions) {self.close_agent_picker(cx);cx.action(crate::hagency::ui::HagencyAction::OpenAgents);return;}
            if self.view.button(cx, ids!(retry)).clicked(actions) {
                if let Some(room) = self.room.clone() {
                    self.load(cx, room);
                }
                return;
            }
            let list = self.view.portal_list(cx, ids!(list));
            for (_index, widget) in list.items_with_actions(actions) {
                if list.was_scrolling() || !self.pin_is_current() {continue;}
                let Some(row) = self.rendered_rows.get(&widget.widget_uid()).copied() else {continue;};
                match row {
                    InfoRow::Members(_) => {
                        let Some(target) = self.rendered_cells.get(&widget.widget_uid()).and_then(|cells| {
                            cell_ids!().into_iter().zip(cells).find_map(|(id, target)| {
                                target.as_ref().filter(|_| widget.navigation_bar_button(cx, id).clicked(actions)).cloned()
                            })
                        }) else {continue;};
                        let target = match target {
                            InfoCell::Add => CellTarget::Add,
                            InfoCell::Remove => CellTarget::Remove,
                            InfoCell::Member(index) => {
                                let Some(member) = self.data.as_ref().and_then(|d| d.members.get(index)) else {continue};
                                CellTarget::Member(member.clone())
                            }
                        };
                        self.tap_cell(cx, target);
                    }
                    InfoRow::Encryption => {
                        if !self.encryption.click(cx, &widget, actions) {continue;}
                    }
                    InfoRow::AddChoice => {
                        let Some(data) = self.data.as_ref() else {continue;};
                        if data.can_invite && widget.button(cx, ids!(invite_people)).clicked(actions) {
                            cx.action(InviteModalAction::Open(data.room.clone()));
                            self.adding = false;
                        } else if widget.button(cx, ids!(invite_my_agent)).clicked(actions) {
                            self.adding = false;
                            self.open_agent_picker(cx);
                        } else {
                            continue;
                        }
                    }
                    _ => {
                        if !(widget.navigation_bar_button(cx, ids!(row)).clicked(actions) || widget.button(cx, ids!(row)).clicked(actions)) {continue;}
                        let Some(data) = self.data.as_ref() else {continue;};
                        match row {
                            InfoRow::Name => self.tap_name(cx),
                            InfoRow::Topic => self.tap_topic(cx),
                            InfoRow::Nickname => self.tap_nickname(cx),
                            InfoRow::Memory => {
                                let room_id = data.room.room_id().clone();
                                self.close_subpanels();
                                self.memory_open = true;
                                self.view.room_memory_panel(cx, ids!(memory_panel)).show(cx, &room_id);
                            }
                            InfoRow::Skills => {
                                let room_id = data.room.room_id().clone();
                                self.close_subpanels();
                                self.skills_open = true;
                                self.view.room_skills_panel(cx, ids!(skills_panel)).show(cx, &room_id);
                            }
                            InfoRow::RoomAvatar => self.open_avatar_panel(cx),
                            InfoRow::RoomAccess => self.open_access_panel(cx),
                            InfoRow::MemberRoles => self.open_roles_panel(cx),
                            InfoRow::KnockRequests => self.open_knocks_panel(cx),
                            InfoRow::Threads => {
                                let room = data.room.clone();
                                self.close_subpanels();
                                self.threads_open = true;
                                self.view.room_threads_panel(cx, ids!(threads_panel)).show(cx, room);
                            }
                            InfoRow::Notifications => self.choosing_notifications = true,
                            InfoRow::Mode(mode) => {
                                if let Some((mode, _))=modes().get(mode) {submit_async_request(MatrixRequest::SetRoomNotificationMode {room_id:data.room.room_id().clone(),mode:*mode});}
                            }
                            InfoRow::Back => self.choosing_notifications = false,
                            InfoRow::AgentServices => {
                                let opening = !self.services_open;
                                self.close_subpanels();
                                self.services_open = opening;
                                if self.services_open {self.load_services(cx);}
                            }
                            _ => continue,
                        }
                    }
                }
                self.view.redraw(cx);
                // PortalList returns an item once per grouped child action.
                // A single pointer event can include hover/focus and click;
                // handle its click only once, especially for Matrix writes.
                break;
            }
        }
    }

    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        if self.owner.is_some() && !self.pin_is_current() {
            self.clear_account_cache();
            self.clear();
        }
        // A covered tab can miss the one-shot result. When it next draws it
        // must still leave the loading state and offer a new request.
        self.expire_pending_load(cx, std::time::Instant::now());
        self.view.view(cx, ids!(rename_panel)).set_visible(cx, self.renaming);
        self.view.button(cx, ids!(rename_save)).set_enabled(cx, !self.rename_busy);
        self.view.view(cx, ids!(nick_panel)).set_visible(cx, self.nicknaming);
        self.view.button(cx, ids!(nick_save)).set_enabled(cx, !self.nick_busy);
        self.view.view(cx, ids!(topic_panel)).set_visible(cx, self.editing_topic);
        self.view.button(cx, ids!(topic_save)).set_enabled(cx, !self.topic_busy && self.can_edit_topic());
        self.view.view(cx, ids!(avatar_panel)).set_visible(cx, self.editing_avatar);
        if self.editing_avatar {
            let can_edit_avatar = self.admin_data.as_ref().is_some_and(|a| a.permissions.can_edit_avatar);
            let has_avatar = self.admin_data.as_ref().is_some_and(|a| a.avatar_url.is_some());
            self.view.label(cx, ids!(avatar_panel_title)).set_text(cx, room_admin::bilingual("Room photo", "房间头像"));
            let upload_btn = self.view.button(cx, ids!(avatar_upload));
            upload_btn.set_text(cx, room_admin::bilingual("Upload photo", "上传新头像"));
            upload_btn.set_enabled(cx, can_edit_avatar && !self.avatar_busy);
            let remove_btn = self.view.button(cx, ids!(avatar_remove));
            remove_btn.set_text(cx, room_admin::bilingual("Remove photo", "移除头像"));
            remove_btn.set_visible(cx, can_edit_avatar && has_avatar);
            remove_btn.set_enabled(cx, !self.avatar_busy);
            let avatar = crate::shared::avatar::AvatarWidgetExt::avatar(&self.view, cx, ids!(room_avatar_preview));
            self.room_avatar_state.update_from_cache(cx);
            if let Some(image) = self.room_avatar_state.image() {
                let _ = avatar.show_image(cx, None, |cx, img| crate::utils::load_avatar_image(&img, cx, image));
            } else {
                let fallback = self.data.as_ref().map(|d| d.room.display().into_owned()).unwrap_or_else(|| "R".into());
                avatar.show_text(cx, None, None, &fallback);
            }
        }
        self.view.view(cx, ids!(access_panel)).set_visible(cx, self.editing_access);
        if self.editing_access {
            let can_jr = self.admin_data.as_ref().is_some_and(|a| a.permissions.can_edit_join_rules);
            let can_hv = self.admin_data.as_ref().is_some_and(|a| a.permissions.can_edit_history_visibility);
            self.view.label(cx, ids!(access_panel_title)).set_text(cx, room_admin::bilingual("Access & History", "加入规则与历史可见性"));
            self.view.label(cx, ids!(join_rule_title)).set_text(cx, room_admin::bilingual("Join rules", "加入规则"));
            self.view.drop_down(cx, ids!(join_rule_dropdown)).set_disabled(cx, !can_jr || self.access_busy);
            let jr_save = self.view.button(cx, ids!(join_rule_save));
            jr_save.set_text(cx, room_admin::bilingual("Save join rule", "保存加入规则"));
            jr_save.set_visible(cx, can_jr);
            jr_save.set_enabled(cx, can_jr && !self.access_busy);
            self.view.label(cx, ids!(history_title)).set_text(cx, room_admin::bilingual("History visibility", "历史消息可见性"));
            self.view.drop_down(cx, ids!(history_visibility_dropdown)).set_disabled(cx, !can_hv || self.access_busy);
            let hv_save = self.view.button(cx, ids!(history_visibility_save));
            hv_save.set_text(cx, room_admin::bilingual("Save history visibility", "保存历史可见性"));
            hv_save.set_visible(cx, can_hv);
            hv_save.set_enabled(cx, can_hv && !self.access_busy);
        }
        self.view.view(cx, ids!(roles_panel)).set_visible(cx, self.editing_roles);
        if self.editing_roles {
            self.view.label(cx, ids!(roles_panel_title)).set_text(cx, room_admin::bilingual("Roles & Permissions", "成员角色与权限"));
            let selected_entry = self.selected_role_user.as_ref().and_then(|uid| {
                self.admin_data.as_ref()?.member_roles.iter().find(|r| &r.user_id == uid)
            });
            let show_editor = selected_entry.is_some_and(|e| e.can_edit);
            self.view.view(cx, ids!(role_editor)).set_visible(cx, show_editor);
            if let Some(entry) = selected_entry {
                self.view.label(cx, ids!(role_target_label)).set_text(
                    cx,
                    &format!("{} ({})", entry.display_name, entry.user_id),
                );
            }
            let viewer_pl = self.admin_data.as_ref().map_or(room_admin::ViewerPowerLevel::Int(0), |a| a.permissions.viewer_power_level);
            let default_pl = self.admin_data.as_ref().map_or(room_admin::ROLE_DEFAULT_LEVEL, |a| a.permissions.users_default);
            let admin_btn = self.view.button(cx, ids!(role_preset_admin));
            admin_btn.set_text(cx, &room_admin::RolePreset::Admin.badge_label());
            admin_btn.set_enabled(cx, !self.roles_busy && viewer_pl.allows_assigning(room_admin::ROLE_ADMIN_LEVEL));
            let mod_btn = self.view.button(cx, ids!(role_preset_mod));
            mod_btn.set_text(cx, &room_admin::RolePreset::Moderator.badge_label());
            mod_btn.set_enabled(cx, !self.roles_busy && viewer_pl.allows_assigning(room_admin::ROLE_MODERATOR_LEVEL));
            let default_btn = self.view.button(cx, ids!(role_preset_default));
            default_btn.set_text(cx, &format!("{} ({default_pl})", room_admin::bilingual("Member", "成员")));
            default_btn.set_enabled(cx, !self.roles_busy);
            self.view.text_input(cx, ids!(role_custom_input)).set_empty_text(
                cx,
                room_admin::bilingual("Custom level (0-100)", "自定义等级 (0-100)").to_owned(),
            );
            let apply_btn = self.view.button(cx, ids!(role_custom_apply));
            apply_btn.set_text(cx, crate::i18n::tr("Apply"));
            apply_btn.set_enabled(cx, !self.roles_busy);
        }
        self.view.view(cx, ids!(knocks_panel)).set_visible(cx, self.managing_knocks);
        if self.managing_knocks {
            self.view.label(cx, ids!(knocks_panel_title)).set_text(cx, room_admin::bilingual("Pending Join Requests", "待审批入群申请"));
        }
        let editing = self.renaming
            || self.nicknaming
            || self.editing_topic
            || self.editing_avatar
            || self.editing_access
            || self.editing_roles
            || self.managing_knocks;
        self.view.view(cx, ids!(services_panel)).set_visible(cx, self.services_open && !editing);
        self.view.view(cx, ids!(memory_view)).set_visible(cx, self.memory_open && !editing);
        self.view.view(cx, ids!(skills_view)).set_visible(cx, self.skills_open && !editing);
        self.view.view(cx, ids!(threads_view)).set_visible(cx, self.threads_open && !editing);
        self.view.view(cx, ids!(information_list)).set_visible(cx, !self.any_subpanel_open());
        let selected = self.view.drop_down(cx, ids!(room_services)).selected_item().checked_sub(1).and_then(|i| self.services.get(i));
        // The button is there to be pressed once an Agent is picked, and is gone for a picked
        // Agent that has no service to open.
        let openable = selected.is_some_and(|service| openable_service(service).is_some());
        self.view.button(cx, ids!(configure_service)).set_visible(cx, selected.is_none() || openable);
        self.view.button(cx, ids!(configure_service)).set_enabled(cx, openable && !self.services_busy && self.pin_is_current());
        self.view.button(cx, ids!(refresh_services)).set_enabled(cx, !self.services_busy);
        if !self.agent_picker_open {
            self.close_agent_picker(cx);
        }
        let summary_room = self.data.as_ref().map(|data|&data.room).or(self.room.as_ref());
        self.view.label(cx, ids!(summary_name)).set_text(cx, &summary_room.map_or_else(|| crate::i18n::tr("Chat information").to_owned(), |room|room.display().into_owned()));
        if self.member_rows.as_ref().is_none_or(|rows| rows.language != crate::i18n::language()) {
            self.member_rows = self.data.as_ref().map(|data| MemberRows::new(data, self.owner.as_ref(), &self.member_owners));
            self.last_avatar.clear();
        }
        let count = self.member_rows.as_ref().map_or(crate::i18n::tr("Loading members…"), |rows| rows.count.as_str());
        let summary_count = self.view.label(cx, ids!(summary_count));
        summary_count.set_text(cx, count);
        summary_count.set_visible(cx, self.data.is_some() || (self.request != 0 && !self.failed));
        let selected=self.view.drop_down(cx,ids!(my_agents)).selected_item().checked_sub(1).is_some_and(|i|i<self.agents.len()) && !self.selected_agent_in_room(cx);
        self.view.button(cx,ids!(invite_selected_agent)).set_enabled(cx,selected && !self.agent_busy && !self.agent_added);
        self.view.drop_down(cx,ids!(my_agents)).set_disabled(cx,self.agent_busy);
        self.view.button(cx,ids!(invite_selected_agent)).set_text(cx,crate::i18n::tr(if self.agent_added {"Added"} else if self.agent_pending {"Check status"} else {"Add agent"}));
        self.view.button(cx,ids!(close_agent_picker)).set_text(cx,crate::i18n::tr(if self.agent_added {"Done"} else {"Close"}));
        self.view.label(cx, ids!(status)).set_text(cx, &self.status);
        self.view
            .label(cx, ids!(status))
            .set_visible(cx, !self.status.is_empty());
        self.view
            .button(cx, ids!(retry))
            .set_visible(cx, self.failed);
        let (columns, cell_width) = grid_columns(cx.peek_walk_turtle(walk).size.x);
        let can_edit_topic = self.can_edit_topic();
        let room_admin_active = self.admin_data.is_some();
        let has_knocks = self.admin_data.as_ref().is_some_and(|a| !a.knock_requests.is_empty());
        let page = self.data.as_ref().map(|data| InfoPage {
            members: data.members.len(), can_remove: !data.removable.is_empty(), columns,
            adding: self.adding, topic: !data.topic.is_empty() || can_edit_topic, choosing: self.choosing_notifications,
            agents: self.member_rows.as_ref().is_some_and(|rows| rows.agents),
            room_admin: room_admin_active,
            knock_requests: has_knocks,
        });
        let info_list_uid = self.view.portal_list(cx, ids!(list)).widget_uid();
        let roles_list_uid = self.view.portal_list(cx, ids!(roles_list)).widget_uid();
        let knocks_list_uid = self.view.portal_list(cx, ids!(knocks_list)).widget_uid();
        self.rendered_rows.clear(); self.rendered_cells.clear();
        let mut previous = std::mem::take(&mut self.last_avatar);
        while let Some(item) = self.view.draw_walk(cx, scope, walk).step() {
            let item_uid = item.widget_uid();
            if item_uid == roles_list_uid {
                if let Some(mut list) = item.borrow_mut::<PortalList>() {
                    let roles = self.admin_data.as_ref().map(|a| (a.member_roles.as_slice(), a.permissions.users_default));
                    let count = roles.map_or(0, |(r, _)| r.len());
                    list.set_item_range(cx, 0, count);
                    while let Some(index) = list.next_visible_item(cx) {
                        if let Some((entries, default_pl)) = roles
                            && let Some(entry) = entries.get(index)
                        {
                            let row = list.item(cx, index, id!(RoleItem));
                            row.label(cx, ids!(member_name)).set_text(cx, &entry.display_name);
                            row.label(cx, ids!(role_badge)).set_text(cx, &entry.role_badge(default_pl));
                            row.draw_all(cx, scope);
                        } else {
                            list.item(cx, index, id!(Filler)).draw_all(cx, scope);
                        }
                    }
                }
                continue;
            }
            if item_uid == knocks_list_uid {
                if let Some(mut list) = item.borrow_mut::<PortalList>() {
                    let knocks = self.admin_data.as_ref().map(|a| a.knock_requests.as_slice());
                    let count = knocks.map_or(0, |k| k.len());
                    list.set_item_range(cx, 0, count);
                    while let Some(index) = list.next_visible_item(cx) {
                        if let Some(entries) = knocks
                            && let Some(req) = entries.get(index)
                        {
                            let row = list.item(cx, index, id!(KnockItem));
                            row.label(cx, ids!(knock_name)).set_text(cx, &req.display_name);
                            row.label(cx, ids!(knock_user_id)).set_text(cx, req.user_id.as_str());
                            let reason_lbl = row.label(cx, ids!(knock_reason));
                            if let Some(reason) = req.reason.as_deref().filter(|s| !s.is_empty()) {
                                reason_lbl.set_visible(cx, true);
                                reason_lbl.set_text(cx, reason);
                            } else {
                                reason_lbl.set_visible(cx, false);
                            }
                            let approve = row.button(cx, ids!(knock_approve));
                            approve.set_text(cx, room_admin::bilingual("Approve", "批准"));
                            approve.set_visible(cx, req.can_approve);
                            approve.set_enabled(cx, !self.knocks_busy);
                            let reject = row.button(cx, ids!(knock_reject));
                            reject.set_text(cx, room_admin::bilingual("Reject", "拒绝"));
                            reject.set_visible(cx, req.can_reject);
                            reject.set_enabled(cx, !self.knocks_busy);
                            row.draw_all(cx, scope);
                        } else {
                            list.item(cx, index, id!(Filler)).draw_all(cx, scope);
                        }
                    }
                }
                continue;
            }
            if item_uid == info_list_uid
                && let Some(mut list) = item.borrow_mut::<PortalList>()
            {
                let count = page.map_or(0, |page| page.rows());
                list.set_item_range(cx, 0, count);
                while let Some(index) = list.next_visible_item(cx) {
                    let (Some(page), Some(data)) = (page.filter(|_| index < count), self.data.as_mut()) else {
                        list.item(cx, index, id!(Filler)).draw_all(cx, scope);
                        continue;
                    };
                    let row = page.row(index);
                    let widget = match row {
                        InfoRow::Members(first) => {
                            let widget = list.item(cx, index, id!(MemberRow));
                            let mut targets = Vec::with_capacity(MAX_COLUMNS);
                            for (slot, id) in cell_ids!().into_iter().enumerate() {
                                let cell = widget.widget(cx, id);
                                let kind = (slot < page.columns).then(|| page.cell(first + slot)).flatten();
                                if let Some(mut button) = cell.borrow_mut::<NavigationBarButton>() {
                                    button.view.set_visible(cx, kind.is_some());
                                    button.view.walk.width = Size::Fixed(cell_width);
                                }
                                let member = match kind {
                                    Some(InfoCell::Member(member)) => data.members.get_mut(member),
                                    _ => None,
                                };
                                cell.view(cx, ids!(photo)).set_visible(cx, member.is_some());
                                cell.view(cx, ids!(tile)).set_visible(cx, matches!(kind, Some(InfoCell::Add | InfoCell::Remove)));
                                cell.view(cx, ids!(upright)).set_visible(cx, kind == Some(InfoCell::Add));
                                let (name, note, marked) = match (kind, member) {
                                    (Some(InfoCell::Member(index)), Some(profile)) => {
                                        let (name, note) = &self.member_rows.as_ref().unwrap().labels[index];
                                        let avatar = cell.avatar(cx, ids!(avatar));
                                        let uid = cell.widget_uid();
                                        let mut last = previous.remove(&uid).filter(|(old, _)| *old == index).and_then(|(_, key)| key);
                                        profile.avatar_state.update_from_cache(cx);
                                        let image = profile.avatar_state.image();
                                        super::space_lobby::LobbyAvatar::bind_with(&mut last, &avatar, cx, image, "", |cx| {
                                            avatar.show_user_text(cx, &profile.user_id, profile.displayable_name());
                                        });
                                        self.last_avatar.insert(uid, (index, last));
                                        (name.as_str(), *note, self.removing && data.removable.contains(&profile.user_id))
                                    }
                                    (Some(InfoCell::Add), _) => (crate::i18n::tr("Add"), "", false),
                                    (Some(InfoCell::Remove), _) => (crate::i18n::tr(if self.removing {"Done"} else {"Kick"}), "", false),
                                    _ => ("", "", false),
                                };
                                cell.view(cx, ids!(badge)).set_visible(cx, marked);
                                cell.label(cx, ids!(name)).set_text(cx, name);
                                cell.label(cx, ids!(note)).set_text(cx, note);
                                targets.push(kind);
                            }
                            self.rendered_cells.insert(widget.widget_uid(), targets);
                            widget
                        }
                        InfoRow::AddChoice => {
                            let widget = list.item(cx, index, id!(AddChoice));
                            widget.button(cx, ids!(invite_people)).set_visible(cx, data.can_invite);
                            widget.button(cx, ids!(invite_my_agent)).set_enabled(cx, self.owner.is_some() && data.can_add_agent);
                            widget
                        }
                        InfoRow::Gap => list.item(cx, index, id!(Gap)),
                        InfoRow::Encryption => {
                            let widget = list.item(cx, index, id!(Encryption));
                            self.encryption.draw(cx, &widget);
                            widget
                        }
                        InfoRow::Topic => {
                            let widget = list.item(cx, index, id!(Topic));
                            let topic_display = if data.topic.is_empty() && can_edit_topic {
                                room_admin::bilingual("Add a topic…", "添加房间简介…")
                            } else {
                                data.topic.as_str()
                            };
                            widget.label(cx, ids!(topic)).set_text(cx, topic_display);
                            widget.view(cx, ids!(topic_chevron)).set_visible(cx, can_edit_topic);
                            widget
                        }
                        InfoRow::Back => list.item(cx, index, id!(Back)),
                        InfoRow::Filler => list.item(cx, index, id!(Filler)),
                        _ => {
                            let widget = list.item(cx, index, id!(Action));
                            let name = shown_name(&data.room.display());
                            let nick = &self.member_rows.as_ref().unwrap().nickname;
                            let access_summary = self.admin_data.as_ref().map(|a| a.access_summary()).unwrap_or_default();
                            let knock_badge = self.admin_data.as_ref().map(|a| a.knock_count().to_string()).unwrap_or_default();
                            let avatar_val = if self.admin_data.as_ref().is_some_and(|a| a.avatar_url.is_some()) {
                                room_admin::bilingual("Set", "已设置")
                            } else {
                                room_admin::bilingual("None", "未设置")
                            };
                            let roles_val = self.admin_data.as_ref().map(|a| a.member_roles.len().to_string()).unwrap_or_default();
                            // The arrow promises that a tap leads somewhere.
                            widget.view(cx, ids!(chevron)).set_visible(cx, row != InfoRow::Name || data.can_rename);
                            let (title, value): (&str, &str) = match row {
                                InfoRow::Name => (crate::i18n::tr("Room name"), name.as_str()),
                                InfoRow::Mode(mode) => modes().get(mode).map(|(mode, title)|(*title, if *mode == data.mode {"✓"} else {""})).unwrap_or(("", "")),
                                InfoRow::Notifications => (crate::i18n::tr("Notifications"), match data.mode {
                                    Some(RoomNotificationMode::Mute) => crate::i18n::tr("Muted"),
                                    Some(RoomNotificationMode::AllMessages) => crate::i18n::tr("All"),
                                    Some(RoomNotificationMode::MentionsAndKeywordsOnly) => crate::i18n::tr("Mentions"),
                                    None => crate::i18n::tr("Default"),
                                }),
                                InfoRow::Nickname => (crate::i18n::tr("My nickname in this room"), nick.as_str()),
                                InfoRow::Memory => (crate::i18n::tr("Memory"), ""),
                                InfoRow::Skills => (crate::i18n::tr("Skills"), ""),
                                InfoRow::AgentServices => (crate::i18n::tr("Room Agent services"), ""),
                                InfoRow::RoomAvatar => (room_admin::bilingual("Room photo", "房间头像"), avatar_val),
                                InfoRow::RoomAccess => (room_admin::bilingual("Access & History", "加入规则与历史"), access_summary.as_str()),
                                InfoRow::MemberRoles => (room_admin::bilingual("Roles & Permissions", "成员角色与权限"), roles_val.as_str()),
                                InfoRow::KnockRequests => (room_admin::bilingual("Pending join requests", "待审批入群申请"), knock_badge.as_str()),
                                InfoRow::Threads => (room_admin::bilingual("Threads", "全部话题线程"), ""),
                                _ => ("", ""),
                            };
                            widget.label(cx, ids!(title)).set_text(cx, title);
                            widget.label(cx, ids!(value)).set_text(cx, value);
                            widget
                        }
                    };
                    self.rendered_rows.insert(widget.widget_uid(), row);
                    widget.draw_all(cx, scope);
                }
            }
        }
        // A field is hidden until this draw, and what was never drawn can't take the keys:
        // it gets them now, with its text selected so that typing replaces it.
        if let Some(id) = self.focus_input.take() {
            let input = self.view.text_input(cx, &[id]);
            input.set_key_focus(cx);
            if let Some(mut input) = input.borrow_mut() {input.select_all(cx);}
        }
        DrawStep::done()
    }
}

impl MobileChatInfoRef {
    /// Isolated native UX fixtures: no signed-in client or network commands.
    #[cfg(feature = "onboarding-test-support")]
    pub fn review_agent_picker(&self, cx: &mut Cx, scenario: &str) {
        assert!(get_client().is_none(), "Agent picker review requires an offline profile");
        let Some(mut panel) = self.borrow_mut() else {return;};
        panel.review_mode=true;
        panel.owner=Some("@review:example.invalid".try_into().unwrap());
        panel.origin="https://example.invalid/".into();
        let room: OwnedRoomId="!review:example.invalid".try_into().unwrap();
        panel.room=Some(RoomNameId::new(matrix_sdk::RoomDisplayName::Named("Team room".into()),room.clone()));
        if scenario=="members" {
            panel.data=Some(ChatInfoData {can_add_agent:true,can_invite:true,room:panel.room.clone().unwrap(),topic:String::new(),members:Vec::new(),banned_members:HashSet::new(),removable:HashSet::new(),can_rename:false,invited:HashSet::new(),mode:None});
            panel.view.redraw(cx);
            return;
        }
        panel.agent_picker_open=true;
        panel.view.modal(cx,ids!(agent_picker_modal)).open(cx);
        panel.view.label(cx,ids!(agent_room)).set_text(cx,"Team room");
        if scenario=="slow" {panel.show_agent_slow(cx,true);return;}
        let result=match scenario {
            "ready" => Ok(serde_json::json!({"roomId":room,"projectId":"review-project","agents":[{"id":"review-agent","displayName":"小白菜","state":"active"}]})),
            "success" => Ok(serde_json::json!({"commandState":"active","creation":{"binding":{"roomId":room,"state":"active"}}})),
            "pending" => Ok(serde_json::json!({"commandState":"pending","creation":{"binding":{"roomId":room,"state":"pending"}}})),
            "malformed" => Ok(serde_json::json!({"commandState":"active"})),
            error => Err(error.to_owned()),
        };
        let loaded=RoomAgentsLoaded {owner:panel.owner.clone().unwrap(),origin:panel.origin.clone(),epoch:panel.epoch,
            room_id:room,request:panel.agent_request,binding:scenario!="ready",result};
        panel.finish_agent_request(cx,&loaded);
        if scenario=="ready" {panel.view.drop_down(cx,ids!(my_agents)).set_selected_item(cx,1);}
        panel.view.redraw(cx);
    }
    #[cfg(test)]
    pub(crate) fn displayed_room_id(&self) -> Option<OwnedRoomId> {
        self.borrow()
            .and_then(|inner| inner.room.as_ref().map(|room| room.room_id().clone()))
    }
    pub fn update_room(&self, cx: &mut Cx, room: RoomNameId, opening: bool) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.update_room(cx, room, opening);
        }
    }

    pub fn close_picker(&self, cx: &mut Cx) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.close_agent_picker(cx);
        }
    }
    /// If a Chat Info subpanel (topic, avatar, access, roles, knocks, threads, etc.) is open,
    /// steps back to the Chat Info overview and returns `true`.
    pub fn step_back_subpanel(&self, cx: &mut Cx) -> bool {
        self.borrow_mut()
            .is_some_and(|mut inner| inner.step_back_subpanel(cx))
    }
    pub fn show(&self, cx: &mut Cx, room: RoomNameId) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.load(cx, room);
        }
    }

    pub fn clear(&self) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.clear();
        }
    }
}

#[cfg(test)]
mod information_target_tests {
    use super::*;
    fn member(id: &str, name: &str) -> UserProfile {
        UserProfile {user_id:OwnedUserId::try_from(id).unwrap(),username:Some(name.into()),avatar_state:AvatarState::Known(None)}
    }
    #[test]
    fn member_count_names_pending_invitations() {
        let room=RoomNameId::empty(OwnedRoomId::try_from("!r:s").unwrap());
        let members=vec![member("@a:s","A"),member("@b:s","B"),member("@c:s","C")];
        let mut data=ChatInfoData {can_add_agent:true,can_invite:true,room,topic:String::new(),members,banned_members:HashSet::new(),invited:HashSet::new(),removable:HashSet::new(),can_rename:false,mode:None};
        assert_eq!(member_count(&data),"3 members");
        data.invited.insert(OwnedUserId::try_from("@c:s").unwrap());
        assert_eq!(member_count(&data),"2 members · 1 invited");
    }
    #[test]
    fn agents_follow_only_their_present_human_owner_without_losing_members() {
        let mut members=vec![member("@alice:s","Alice"),member("@bob:s","Bob"),member("@a:s","Z agent"),member("@b:s","A agent"),member("@orphan:s","Orphan"),member("@external:s","External"),member("@_hagency_service:s","Hagency service")];
        let mut owners=HashMap::new();let mut conflicts=HashSet::new();
        add_member_owners(&mut owners,&mut conflicts,&serde_json::json!([
            {"puppetMxid":"@a:s","ownerMxid":"@alice:s"},
            {"puppetMxid":"@b:s","ownerMxid":"@bob:s"},
            {"puppetMxid":"@orphan:s","ownerMxid":"@missing:s"},
            {"puppetMxid":"@_hagency_service:s","ownerMxid":"@alice:s"}
        ]),None);
        let indented=group_members(&mut members,&owners);
        let ids:Vec<_>=members.iter().map(|p|p.user_id.as_str()).collect();
        assert_eq!(ids,vec!["@alice:s","@a:s","@bob:s","@b:s","@external:s","@orphan:s","@_hagency_service:s"],"the service comes last");
        assert_eq!(indented.len(),2);
        assert!(indented.contains(&OwnedUserId::try_from("@a:s").unwrap()));
        assert!(!indented.contains(&OwnedUserId::try_from("@orphan:s").unwrap()));
        assert_eq!(group_members(&mut members,&owners),indented,"refresh preserves grouping");
    }
    fn new_panel(cx: &mut Cx) -> MobileChatInfo {
        cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);vm.bx.captured_errors=Some(Vec::new());crate::app::register_widgets(vm);
            let value=script_eval!(vm,{mod.widgets.MobileChatInfo {}});
            let info=MobileChatInfo::script_from_value(vm,value);assert!(vm.take_errors().is_empty());info
        })
    }
    fn user(id: &str) -> OwnedUserId {OwnedUserId::try_from(id).unwrap()}
    #[test]
    fn members_fill_a_grid_that_ends_in_the_add_tile_and_for_a_remover_the_remove_tile() {
        let mut members=vec![member("@alice:s","Alice"),member("@a:s","Z agent"),member("@bob:s","Bob"),member("@b:s","A agent"),member("@carol:s","Carol")];
        group_members(&mut members,&HashMap::new());
        let mut cx=Cx::new(Box::new(|_,_|{}));
        let mut info=new_panel(&mut cx);
        info.data=Some(ChatInfoData {can_add_agent:true,can_invite:true,room:RoomNameId::empty(OwnedRoomId::try_from("!r:s").unwrap()),topic:String::new(),members,banned_members:HashSet::from([user("@carol:s")]),removable:HashSet::new(),can_rename:false,invited:HashSet::new(),mode:None});
        draw_information(&mut info,&mut cx);
        let names = info.member_rows.as_ref().unwrap().labels.as_ptr();
        assert_eq!(info.last_avatar.len(), 5);
        draw_information(&mut info,&mut cx);
        assert_eq!(info.member_rows.as_ref().unwrap().labels.as_ptr(), names);
        assert_eq!(info.last_avatar.len(), 5);
        info.invalidate_members();
        assert!(info.last_avatar.is_empty() && info.rendered_cells.is_empty());
        draw_information(&mut info,&mut cx);
        let list=info.view.portal_list(&mut cx,ids!(list));
        // What a cell shows: (shown at all, photo, tile, the tile's upright bar, badge, name, note).
        let cell=|cx:&mut Cx,row:usize,slot:usize| {
            let cell=list.item(cx,row,id!(MemberRow)).widget(cx,cell_ids!()[slot]);
            let shown=cell.borrow::<NavigationBarButton>().unwrap().view.visible();
            (shown,cell.view(cx,ids!(photo)).visible(),cell.view(cx,ids!(tile)).visible(),cell.view(cx,ids!(upright)).visible(),
                cell.view(cx,ids!(badge)).visible(),cell.label(cx,ids!(name)).text(),cell.label(cx,ids!(note)).text())
        };
        let rect=|cx:&mut Cx,row:usize,slot:usize| list.item(cx,row,id!(MemberRow)).widget(cx,cell_ids!()[slot]).area().rect(cx);
        // A 280 wide panel holds four cells to a row: five members and the tile that adds.
        for (slot,name) in ["A agent","Alice","Bob","Carol"].into_iter().enumerate() {
            let note=if name=="Carol" {"Banned"} else {""};
            assert_eq!(cell(&mut cx,0,slot),(true,true,false,false,false,name.to_owned(),note.to_owned()));
            let here=rect(&mut cx,0,slot);
            assert_eq!((here.pos.x,here.size.x,here.size.y),(12.0+64.0*slot as f64,64.0,84.0));
        }
        for slot in [4,5] {assert!(!cell(&mut cx,0,slot).0,"a row holds no more than its columns");}
        let avatar=list.item(&mut cx,0,id!(MemberRow)).widget(&mut cx,ids!(c0)).avatar(&mut cx,ids!(avatar)).area().rect(&cx);
        assert_eq!(avatar.size,dvec2(40.0,40.0));
        assert_eq!(cell(&mut cx,1,0),(true,true,false,false,false,"Z agent".to_owned(),String::new()));
        assert_eq!(cell(&mut cx,1,1),(true,false,true,true,false,"Add".to_owned(),String::new()));
        assert!(!cell(&mut cx,1,2).0,"nobody here can be removed, so no tile offers it");
        assert_eq!(rect(&mut cx,1,0).pos.y-rect(&mut cx,0,0).pos.y,84.0);
        assert_eq!(info.rendered_rows.values().filter(|row|matches!(row,InfoRow::Members(_))).count(),2);

        // The viewer may remove Bob and the Agent: the tile that removes follows the tile that adds.
        info.data.as_mut().unwrap().removable=HashSet::from([user("@bob:s"),user("@a:s")]);
        draw_information(&mut info,&mut cx);
        assert_eq!(cell(&mut cx,1,2),(true,false,true,false,false,"Kick".to_owned(),String::new()));
        assert!(!cell(&mut cx,0,2).4,"nobody is marked before the tile is tapped");
        // A tap on a member opens their profile; nothing is asked of the homeserver.
        let bob=member("@bob:s","Bob");
        let opened=cx.capture_actions(|cx|info.tap_cell(cx,CellTarget::Member(bob.clone())));
        assert!(opened.iter().all(|action|action.downcast_ref::<ModerationModalAction>().is_none()));

        info.tap_cell(&mut cx,CellTarget::Remove);
        assert!(info.removing && !info.adding);
        draw_information(&mut info,&mut cx);
        let marked:Vec<_>=[(0,0),(0,1),(0,2),(0,3),(1,0)].into_iter().map(|(row,slot)|cell(&mut cx,row,slot).4).collect();
        assert_eq!(marked,[false,false,true,false,true],"only the members who can be removed are marked");
        assert_eq!(cell(&mut cx,1,2).5,"Done");
        // Now a tap on a marked member asks for confirmation, naming that member and this room.
        let asked=cx.capture_actions(|cx|info.tap_cell(cx,CellTarget::Member(bob)));
        let asked:Vec<_>=asked.iter().filter_map(|action|action.downcast_ref::<ModerationModalAction>()).collect();
        assert!(matches!(asked.as_slice(),[ModerationModalAction::Open(ModerationRequest::Member(MemberModeration {room_id,user_id,action:MemberAction::Kick,..}))]
            if room_id.as_str()=="!r:s" && user_id.as_str()=="@bob:s"),"{asked:?}");
        // A tap on anyone else does nothing while members are being removed.
        let ignored=cx.capture_actions(|cx|info.tap_cell(cx,CellTarget::Member(member("@alice:s","Alice"))));
        assert!(ignored.is_empty());
        info.tap_cell(&mut cx,CellTarget::Remove);
        assert!(!info.removing);
        cx.with_vm(|vm|assert!(vm.take_errors().is_empty()));
    }
    #[test]
    fn only_members_below_the_viewer_can_be_removed_and_never_the_service() {
        use matrix_sdk::ruma::{events::room::power_levels::RoomPowerLevelsEventContent, int, user_id};
        use ruma::room_version_rules::AuthorizationRules;
        let mut content=RoomPowerLevelsEventContent::new(&AuthorizationRules::V1);
        content.users.insert(user_id!("@owner:s").to_owned(),int!(100));
        content.users.insert(user_id!("@peer:s").to_owned(),int!(100));
        let levels=RoomPowerLevels::new(content.into(),&AuthorizationRules::V1,[]);
        let members=vec![member("@owner:s","Owner"),member("@peer:s","Peer"),member("@bob:s","Bob"),member("@agent:s","Agent"),
            member("@gone:s","Gone"),member("@_hagency_service:s","Hagency service")];
        let banned=HashSet::from([user("@gone:s")]);
        let sorted=|users:HashSet<OwnedUserId>| {let mut users:Vec<_>=users.into_iter().map(String::from).collect();users.sort();users};
        // The room's owner: people and Agents alike, but not an equal, not themselves,
        // not someone already out of the room, and not the service that invites Agents.
        assert_eq!(sorted(removable_members(&levels,user_id!("@owner:s"),&members,&banned)),["@agent:s","@bob:s"]);
        // Anyone else in the room: nobody.
        assert!(removable_members(&levels,user_id!("@bob:s"),&members,&banned).is_empty());
        assert!(removable_members(&levels,user_id!("@agent:s"),&members,&banned).is_empty());
    }
    #[test]
    fn conflicting_ownership_and_cycles_never_create_false_grouping() {
        let mut owners=HashMap::new();let mut conflicts=HashSet::new();
        add_member_owners(&mut owners,&mut conflicts,&serde_json::json!([
            {"puppetMxid":"@agent:s","ownerMxid":"@alice:s"},
            {"puppetMxid":"@agent:s","ownerMxid":"@bob:s"},
            {"puppetMxid":"@agent:s","ownerMxid":"@alice:s"},
            {"puppetMxid":"@a:s","ownerMxid":"@b:s"},
            {"puppetMxid":"@b:s","ownerMxid":"@a:s"},
            {"puppetMxid":"invalid","ownerMxid":"@alice:s"}
        ]),None);
        assert!(!owners.contains_key(&OwnedUserId::try_from("@agent:s").unwrap()));
        let mut members=vec![member("@a:s","Same"),member("@b:s","Same"),member("@agent:s","Same")];
        assert!(group_members(&mut members,&owners).is_empty());assert_eq!(members.len(),3);
    }
    #[test]
    fn owner_grouping_rejects_stale_room_account_and_request_results() {
        let mut cx=Cx::new(Box::new(|_,_|{}));
        let mut info=cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);crate::app::register_widgets(vm);
            let value=script_eval!(vm,{mod.widgets.MobileChatInfo {}});
            MobileChatInfo::script_from_value(vm,value)
        });
        info.owner=Some(OwnedUserId::try_from("@alice:s").unwrap());info.origin="https://s".into();info.epoch=4;info.request=8;
        info.room=Some(RoomNameId::empty(OwnedRoomId::try_from("!r:s").unwrap()));
        let mut result=MemberOwnershipLoaded{owner:info.owner.clone().unwrap(),origin:info.origin.clone(),epoch:4,request:8,room_id:OwnedRoomId::try_from("!r:s").unwrap(),result:Ok((HashMap::new(),false))};
        assert!(info.ownership_response_matches(&result));
        result.request=7;assert!(!info.ownership_response_matches(&result));result.request=8;
        result.epoch=3;assert!(!info.ownership_response_matches(&result));result.epoch=4;
        result.room_id=OwnedRoomId::try_from("!other:s").unwrap();assert!(!info.ownership_response_matches(&result));result.room_id=OwnedRoomId::try_from("!r:s").unwrap();
        result.owner=OwnedUserId::try_from("@bob:s").unwrap();assert!(!info.ownership_response_matches(&result));
    }
    #[test]
    fn explicit_room_pause_and_membership_loss_have_different_service_messages() {
        assert!(room_service_status(&serde_json::json!({"bindingState":"suspended","ownerServicePaused":true})).contains("pause notice"));
        assert!(room_service_status(&serde_json::json!({"bindingState":"suspended","ownerServicePaused":false})).contains("access unavailable"));
    }
    #[test]
    fn room_service_status_never_substitutes_a_running_private_chat() {
        let service = serde_json::json!({"agentId":"agent","bindingId":"project-room","thisDevice":true,"statusAvailable":true,"runtime":{"agentId":"agent","bindingId":"private-chat","phase":"online","bindings":[{"bindingId":"private-chat","phase":"online"}]}});
        assert!(room_service_status(&service).starts_with("This Room is not running"));
        let mut running = service.clone();
        running["runtime"]["bindings"][0]["bindingId"] = "project-room".into();
        assert!(room_service_status(&running).starts_with("Responding in this Room"));
        running["thisDevice"] = false.into();
        assert_eq!(room_service_status(&running), "Not assigned to this device.");
        running["thisDevice"] = true.into();running["statusAvailable"] = false.into();
        assert!(room_service_status(&running).starts_with("Could not verify"));
    }
    #[test]
    fn service_results_cannot_cross_room_or_account_or_request() {
        let mut cx = Cx::new(Box::new(|_,_|{}));
        let mut info = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);crate::app::register_widgets(vm);
            let value = script_eval!(vm, {mod.widgets.MobileChatInfo {}});
            MobileChatInfo::script_from_value(vm, value)
        });
        let owner = matrix_sdk::ruma::user_id!("@owner:server").to_owned();
        let room = matrix_sdk::ruma::room_id!("!target:server").to_owned();
        info.owner = Some(owner.clone());info.origin = "https://server/".into();info.epoch = 4;info.room = Some(RoomNameId::empty(room.clone()));info.services_request = 8;
        let mut result = RoomServicesLoaded {owner,origin:info.origin.clone(),epoch:4,room_id:room,request:8,result:Ok(serde_json::json!({"roomId":"!target:server"}))};
        assert!(info.services_response_matches(&result));
        result.result = Ok(serde_json::json!({"roomId":"!other:server"}));assert!(!info.services_response_matches(&result));
        result.result = Err("offline".into());result.request = 7;assert!(!info.services_response_matches(&result));
        result.request = 8;result.epoch = 3;assert!(!info.services_response_matches(&result));
        result.epoch = 4;result.owner = matrix_sdk::ruma::user_id!("@other:server").to_owned();assert!(!info.services_response_matches(&result));
        info.clear();assert!(!info.services_response_matches(&result));
    }
    #[test]
    fn every_cell_and_row_of_the_page_has_one_meaning() {
        assert_eq!(grid_columns(280.0),(4,64.0));
        assert_eq!(grid_columns(390.0),(5,73.0));
        assert_eq!(grid_columns(1000.0),(6,84.0));
        assert_eq!(grid_columns(0.0),(4,62.0),"a panel not laid out yet still gets a usable grid");
        for members in [0, 1, 3, 4, 5, 200] {
            for variant in 0..96 {
                let (can_remove, adding, choosing, topic, columns, agents) = (variant & 1 == 1, variant & 2 == 2, variant & 4 == 4, variant & 8 == 8, 4 + variant % 48 / 16, variant >= 48);
                let page = InfoPage {members, can_remove, columns, adding, topic, choosing, agents, room_admin: false, knock_requests: false};
                // Members in their order, then the tile that adds, then the tile that removes.
                for index in 0..members {assert_eq!(page.cell(index), Some(InfoCell::Member(index)));}
                assert_eq!(page.cell(members), Some(InfoCell::Add));
                assert_eq!(page.cell(members + 1), can_remove.then_some(InfoCell::Remove));
                assert_eq!(page.cell(members + 2), None);
                // The grid's rows hold every cell once and no row is empty.
                let grid = page.grid_rows();
                assert!(grid * columns >= page.cells() && (grid - 1) * columns < page.cells());
                for row in 0..grid {assert_eq!(page.row(row), InfoRow::Members(row * columns));}
                let mut next = grid;
                if adding {assert_eq!(page.row(next), InfoRow::AddChoice);next += 1;}
                assert_eq!(page.row(next), InfoRow::Gap);
                assert_eq!(page.row(next + 1), InfoRow::Name);
                next += 2;
                if topic {assert_eq!(page.row(next), InfoRow::Topic);next += 1;}
                if choosing {
                    for mode in 0..4 {assert_eq!(page.row(next + mode), InfoRow::Mode(mode));}
                    assert_eq!(page.row(next + 4), InfoRow::Back);
                    assert_eq!(page.rows(), next + 5);
                } else {
                    assert_eq!(page.row(next), InfoRow::Notifications);
                    assert_eq!(page.row(next + 1), InfoRow::Nickname);
                    assert_eq!(page.row(next + 2), InfoRow::Memory);
                    assert_eq!(page.row(next + 3), InfoRow::Skills);
                    // The row of the viewer's own Agents is there only for a viewer who has one in the room.
                    if agents {assert_eq!(page.row(next + 4), InfoRow::AgentServices);}
                    assert_eq!(page.row(next + 4 + usize::from(agents)), InfoRow::Encryption);
                    assert_eq!(page.rows(), next + 5 + usize::from(agents));
                }
                assert_eq!(page.row(page.rows()), InfoRow::Filler);
            }
        }
    }
    #[test]
    fn service_label_identifies_only_exact_service_identity_on_owner_server() {
        let owner=matrix_sdk::ruma::user_id!("@alice:server");
        assert!(is_hagency_service(matrix_sdk::ruma::user_id!("@_hagency_service:server"),owner));
        assert!(!is_hagency_service(matrix_sdk::ruma::user_id!("@_hagency_service:other"),owner));
        assert!(!is_hagency_service(matrix_sdk::ruma::user_id!("@agent:server"),owner));
    }
    #[test]
    fn service_label_names_local_plainly_and_remote_with_its_server() {
        let owner=matrix_sdk::ruma::user_id!("@alice:server").to_owned();
        assert_eq!(service_label(matrix_sdk::ruma::user_id!("@_hagency_service:server"),Some(&owner)).as_deref(),Some("Hagency service"));
        assert_eq!(service_label(matrix_sdk::ruma::user_id!("@_hagency_service:other:8452"),Some(&owner)).as_deref(),Some("Hagency service (other:8452)"));
        assert_eq!(service_label(matrix_sdk::ruma::user_id!("@agent:server"),Some(&owner)),None);
    }
    fn draw_information(info: &mut MobileChatInfo, cx: &mut Cx) {
        use makepad_widgets::makepad_draw::cx_draw::CxDraw;
        cx.redraw_all();let pass=DrawPass::new(cx);pass.set_size(cx,dvec2(280.0,775.0));
        let mut list=DrawList2d::new(cx);let overlay=Overlay{draw_list:DrawList::new(cx)};
        let event=DrawEvent::default();let mut draw=CxDraw::new(cx,&event);let mut cx2d=Cx2d::new(&mut draw);
        cx2d.begin_pass(&pass,None);list.begin_always(&mut cx2d);overlay.begin(&mut cx2d);
        cx2d.begin_root_turtle(dvec2(280.0,775.0),Layout::flow_overlay());
        info.draw_walk_all(&mut cx2d,&mut Scope::empty(),Walk{width:Size::Fixed(280.0),height:Size::Fixed(775.0),..Walk::default()});
        overlay.end(&mut cx2d);cx2d.end_pass_sized_turtle();list.end(&mut cx2d);cx2d.end_pass(&pass);
    }
    #[test]
    fn verified_session_reloads_room_information_and_ignores_previous_device() {
        use crate::matrix_context::SessionPin;
        use crate::settings::crypto_settings::test_support::{Server, install_link_client};
        use crate::verification::VerificationStateAction;
        use std::{cell::RefCell, rc::Rc};

        const TEST: &str = "home::mobile_chat_info::information_target_tests::verified_session_reloads_room_information_and_ignores_previous_device";
        if std::env::var_os("HAGENCY_INFO_VERIFY_TEST").is_none() {
            let profile = tempfile::tempdir().unwrap();
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", TEST, "--test-threads=1"])
                .env("HAGENCY_INFO_VERIFY_TEST", "1")
                .env("HAGENCY_DESKTOP_DATA_DIR", profile.path())
                .env("HAGENCY_NATIVE_CREDENTIAL_IO", "deny")
                .output().unwrap();
            assert!(result.status.success(), "{}\n{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
            assert!(String::from_utf8_lossy(&result.stdout).contains("1 passed"));
            return;
        }

        crate::sliding_sync::backend_runtime().block_on(async {
            let server = Server::with_handler(false, std::sync::Arc::new(|_| None));
            let old = server.room().await.client();
            install_link_client(Some(old.clone()));
            let old_pin = SessionPin::capture(&old).unwrap();
            let room = server.room().await;
            let current = room.client();
            install_link_client(Some(current.clone()));

            let panel = Rc::new(RefCell::new(None::<MobileChatInfo>));
            let listener = Rc::clone(&panel);
            let mut cx = Cx::new(Box::new(move |cx, event| {
                if matches!(event, Event::Actions(_)) && let Some(info) = listener.borrow_mut().as_mut() {
                    info.handle_event(cx, event, &mut Scope::empty());
                }
            }));
            cx.mark_started();
            let mut info = cx.with_vm(|vm| {
                makepad_widgets::script_mod(vm);
                crate::app::register_widgets(vm);
                let value = script_eval!(vm, {mod.widgets.MobileChatInfo {}});
                MobileChatInfo::script_from_value(vm, value)
            });
            info.room = Some(RoomNameId::empty(room.room_id().to_owned()));
            info.owner = current.user_id().map(ToOwned::to_owned);
            info.epoch = crate::account_session::epoch();
            info.origin = current.homeserver().to_string();
            info.fail_load(&mut cx, "offline");
            let verified = |pin| Event::Actions(vec![Box::new(VerificationStateAction {
                pin, state: matrix_sdk::encryption::VerificationState::Verified,
            })]);
            info.handle_event(&mut cx, &verified(old_pin), &mut Scope::empty());
            assert!(info.failed && info.load_deadline.is_none());
            info.handle_event(&mut cx, &verified(SessionPin::capture(&current).unwrap()), &mut Scope::empty());
            assert!(!info.failed && info.load_deadline.is_some());
            *panel.borrow_mut() = Some(info);
            async fn wait_for_info(cx: &mut Cx, panel: &RefCell<Option<MobileChatInfo>>) {
                tokio::time::timeout(INFO_TIMEOUT, async {
                    loop {
                        cx.handle_action_receiver();
                        if panel.borrow().as_ref().unwrap().load_deadline.is_none() { break; }
                        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                    }
                }).await.expect("the current room must receive a terminal response");
            }
            wait_for_info(&mut cx, &panel).await;
            {
                let mut loaded = panel.borrow_mut();
                let info = loaded.as_mut().unwrap();
                assert!(!info.failed, "{}", info.status);
                assert_eq!(info.data.as_ref().unwrap().room.room_id(), room.room_id());
                let selected = info.room.clone().unwrap();
                info.data.as_mut().unwrap().members.push(member("@stale:example.org", "Stale"));
                let previous = info.request;
                let command = ("agent".to_owned(), "original-key".to_owned());
                info.agent_command = Some(command.clone());
                info.update_room(&mut cx, selected.clone(), false);
                assert_eq!(info.request, previous);
                assert!(info.data.as_ref().unwrap().members.iter().any(|m| m.user_id.as_str() == "@stale:example.org"));
                info.update_room(&mut cx, selected.clone(), true);
                assert!(info.data.is_some() && info.load_deadline.is_some());
                assert_ne!(info.request, previous);
                assert_eq!(info.agent_command, Some(command));
                let refresh = info.request;
                info.update_room(&mut cx, selected, false);
                assert_eq!(info.request, refresh);
            }
            wait_for_info(&mut cx, &panel).await;
            assert!(panel.borrow().as_ref().unwrap().data.as_ref().unwrap().members
                .iter().all(|m| m.user_id.as_str() != "@stale:example.org"));
            install_link_client(None);
        });
    }

    #[test]
    fn returning_to_a_pane_that_missed_its_reply_shows_retry_and_ends_loading() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut info = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            let value = script_eval!(vm, {mod.widgets.MobileChatInfo {}});
            MobileChatInfo::script_from_value(vm, value)
        });
        info.room = Some(RoomNameId::empty(ruma::owned_room_id!("!room:example.org")));
        info.request = 1;
        info.load_deadline = Some(std::time::Instant::now());
        draw_information(&mut info, &mut cx);
        assert!(info.failed && info.load_deadline.is_none());
        assert!(info.view.button(&cx, ids!(retry)).visible());
        assert!(!info.view.label(&cx, ids!(summary_count)).visible());
        assert!(info.status.contains(crate::i18n::tr("The chat information request timed out.")));
    }

    #[test]
    fn one_page_keeps_the_summary_fixed_and_the_original_invitation_intent() {
        let mut cx=Cx::new(Box::new(|_,_|{}));
        let mut info=new_panel(&mut cx);
        let room=RoomNameId::new(matrix_sdk::RoomDisplayName::Named("Room A".into()),matrix_sdk::ruma::room_id!("!a:server").to_owned());
        info.room=Some(room.clone());info.data=Some(ChatInfoData{can_add_agent:true,room,topic:"A topic".into(),members:vec![],banned_members:HashSet::new(),removable:HashSet::new(),can_rename:false,invited:HashSet::new(),mode:None,can_invite:true});
        info.agent_command=Some(("exact-original-input".into(),"original-key".into()));
        draw_information(&mut info,&mut cx);
        assert_eq!(info.view.label(&mut cx,ids!(summary_name)).text(),"Room A");
        assert!(!info.view.modal(&mut cx,ids!(agent_picker_modal)).is_open());
        assert!(!info.view.navigation_bar_button(&mut cx,ids!(history_search)).is_empty());
        let summary=info.view.view(&mut cx,ids!(summary)).area().rect(&cx);
        let page=info.view.portal_list(&mut cx,ids!(list)).area().rect(&cx);
        assert!(page.pos.y>=summary.pos.y+summary.size.y-1.0,"the page follows the fixed summary");
        assert!(page.size.y>200.0,"the summary must leave space for the page");
        // Members, room details and settings are on the one page: no tab hides any of them.
        let rows:Vec<_>=(0..5).map(|index|InfoPage {members:0,can_remove:false,columns:4,adding:false,topic:true,choosing:false,agents:false,room_admin:false,knock_requests:false}.row(index)).collect();
        assert_eq!(rows,[InfoRow::Members(0),InfoRow::Gap,InfoRow::Name,InfoRow::Topic,InfoRow::Notifications]);
        let mut drawn:Vec<_>=info.rendered_rows.values().copied().collect();
        drawn.sort_by_key(|row|format!("{row:?}"));
        assert_eq!(drawn,[InfoRow::Encryption,InfoRow::Gap,InfoRow::Members(0),InfoRow::Memory,InfoRow::Name,InfoRow::Nickname,InfoRow::Notifications,InfoRow::Skills,InfoRow::Topic],
            "nobody's Agent is in the room: no row for the viewer's own Agents");

        // The tile that adds opens the choice between a person and an Agent, right under the grid.
        info.tap_cell(&mut cx,CellTarget::Add);
        assert!(info.adding);
        draw_information(&mut info,&mut cx);
        let list=info.view.portal_list(&mut cx,ids!(list));
        let choice=list.item(&mut cx,1,id!(AddChoice));
        let invite=choice.button(&mut cx,ids!(invite_people)).area().rect(&cx);
        let agent=choice.button(&mut cx,ids!(invite_my_agent)).area().rect(&cx);
        assert!((invite.pos.y-agent.pos.y).abs()<1.0,"the two ways to add share a compact row");
        assert!(invite.size.y<=32.1 && agent.size.y<=32.1);
        assert!(invite.pos.x+invite.size.x<=agent.pos.x && agent.pos.x+agent.size.x<=280.0);
        let grid=list.item(&mut cx,0,id!(MemberRow)).area().rect(&cx);
        assert!((invite.pos.y-(grid.pos.y+grid.size.y)).abs()<=5.0,"the choice sits right under the grid");
        info.tap_cell(&mut cx,CellTarget::Add);
        assert!(!info.adding,"a second tap puts the choice away");
        // Without the right to invite people there is no choice to show: only an Agent can be added.
        info.data.as_mut().unwrap().can_invite=false;
        info.tap_cell(&mut cx,CellTarget::Add);
        assert!(!info.adding);
        info.data.as_mut().unwrap().can_invite=true;
        // With nobody the viewer may remove, the tile that removes does nothing.
        info.tap_cell(&mut cx,CellTarget::Remove);
        assert!(!info.removing);
        info.data.as_mut().unwrap().removable=HashSet::from([user("@bob:server")]);
        info.tap_cell(&mut cx,CellTarget::Remove);
        assert!(info.removing);
        info.tap_cell(&mut cx,CellTarget::Add);
        assert!(info.adding && !info.removing,"adding and removing are never open together");
        assert_eq!(info.agent_command,Some(("exact-original-input".into(),"original-key".into())),"moving about the page doesn't duplicate or discard the invitation key");

        draw_information(&mut info,&mut cx);
        let members_list = info.view.portal_list(&mut cx, ids!(list)).area().rect(&cx);
        info.agent_picker_open = true;
        info.view.modal(&mut cx, ids!(agent_picker_modal)).open(&mut cx);
        draw_information(&mut info, &mut cx);
        assert!(info.view.modal(&mut cx, ids!(agent_picker_modal)).is_open());
        assert_eq!(info.view.portal_list(&mut cx, ids!(list)).area().rect(&cx), members_list,
            "opening the overlay must not move or shrink the page");
        let dialog = info.view.view(&mut cx, ids!(agent_picker_modal.content)).area().rect(&cx);
        assert!(dialog.size.x > 200.0 && dialog.size.x <= 400.0);
        assert!((dialog.pos.y + dialog.size.y * 0.5 - 775.0 * 0.5).abs() <= 1.0,
            "dialog is centered in the window: {dialog:?}");
        assert!(dialog.pos.y >= 0.0 && dialog.pos.y + dialog.size.y <= 775.0);
        info.close_agent_picker(&mut cx);
        assert_eq!(info.view.view(&mut cx,ids!(summary)).area().rect(&cx),summary);
        cx.with_vm(|vm|assert!(vm.take_errors().is_empty()));

        info.services_open=true;draw_information(&mut info,&mut cx);
        assert!(info.view.view(&mut cx,ids!(services_panel)).visible());
        assert!(!info.view.view(&mut cx,ids!(information_list)).visible());
        assert_eq!(info.view.button(&mut cx,ids!(services_back)).text(),"");
        // The button that opens a service is there before an Agent is picked and for an Agent
        // with a service on this owner's devices, and gone for one a pool runs.
        assert!(info.view.button(&mut cx,ids!(configure_service)).visible());
        info.services=vec![serde_json::json!({"agentId":"own","bindingId":"b","displayName":"Own"}),serde_json::json!({"agentId":"pool","displayName":"Pool","pool":true})];
        let picker=info.view.drop_down(&mut cx,ids!(room_services));
        picker.set_labels(&mut cx,vec!["Choose an Agent".into(),"Own".into(),"Pool".into()]);
        picker.set_selected_item(&mut cx,1);draw_information(&mut info,&mut cx);
        assert!(info.view.button(&mut cx,ids!(configure_service)).visible());
        picker.set_selected_item(&mut cx,2);draw_information(&mut info,&mut cx);
        assert!(!info.view.button(&mut cx,ids!(configure_service)).visible());
        picker.set_selected_item(&mut cx,0);draw_information(&mut info,&mut cx);
        assert!(info.view.button(&mut cx,ids!(configure_service)).visible());
        info.services.clear();
        info.services_open=false;draw_information(&mut info,&mut cx);
        assert!(!info.view.view(&mut cx,ids!(services_panel)).visible());
        assert!(info.view.view(&mut cx,ids!(information_list)).visible());
        info.memory_open=true;draw_information(&mut info,&mut cx);
        assert!(info.view.view(&mut cx,ids!(memory_view)).visible());
        assert!(!info.view.view(&mut cx,ids!(information_list)).visible());
        assert_eq!(info.view.button(&mut cx,ids!(memory_back)).text(),"");
        info.memory_open=false;draw_information(&mut info,&mut cx);
        assert!(!info.view.view(&mut cx,ids!(memory_view)).visible());
        assert!(info.view.view(&mut cx,ids!(information_list)).visible());
        info.skills_open=true;draw_information(&mut info,&mut cx);
        assert!(info.view.view(&mut cx,ids!(skills_view)).visible());
        assert!(!info.view.view(&mut cx,ids!(information_list)).visible());
        assert_eq!(info.view.button(&mut cx,ids!(skills_back)).text(),"");
        info.skills_open=false;draw_information(&mut info,&mut cx);
        assert!(!info.view.view(&mut cx,ids!(skills_view)).visible());
        assert!(info.view.view(&mut cx,ids!(information_list)).visible());
        info.removing=true;
        info.clear();
        assert!(!info.adding && !info.removing && info.agent_command.is_none());
    }
    #[test]
    fn a_panel_inside_a_rooms_screen_asks_that_screen_for_the_history_and_not_the_app() {
        use super::super::room_history::{HistoryFilter, RoomHistoryAction};
        use crate::shared::navigation_bar_button::NavigationBarButtonAction;
        let mut cx=Cx::new(Box::new(|_,_|{}));
        let mut info=new_panel(&mut cx);
        let room=RoomNameId::new(matrix_sdk::RoomDisplayName::Named("Room A".into()),matrix_sdk::ruma::room_id!("!a:server").to_owned());
        info.room=Some(room.clone());info.data=Some(ChatInfoData{can_add_agent:true,room,topic:String::new(),members:vec![],banned_members:HashSet::new(),removable:HashSet::new(),can_rename:false,invited:HashSet::new(),mode:None,can_invite:true});
        #[cfg(feature = "onboarding-test-support")]
        {info.review_mode=true;}
        if !info.pin_is_current() {return;}
        let uid=info.widget_uid();
        for (id,filter) in [(ids!(history_search),HistoryFilter::Messages),(ids!(history_media),HistoryFilter::Media)] {
            let button=info.view.navigation_bar_button(&mut cx,id).widget_uid();
            for in_room in [false,true] {
                info.history_in_room=in_room;
                let click=cx.capture_actions(|cx|cx.widget_action(button,NavigationBarButtonAction::Clicked));
                let out=cx.capture_actions(|cx|info.handle_event(cx,&Event::Actions(click),&mut Scope::empty()));
                let to_app=out.iter().any(|action|matches!(action.downcast_ref(),Some(RoomHistoryAction::Open{filter:actual,..}) if *actual==filter));
                let to_screen=out.iter().filter_map(|action|action.as_widget_action()).any(|action|action.widget_uid==uid
                    && matches!(action.action.downcast_ref(),Some(RoomHistoryAction::Open{filter:actual,..}) if *actual==filter));
                assert_eq!((to_app,to_screen),(!in_room,in_room),"{filter:?} in a room's screen: {in_room}");
            }
        }
    }
    #[test]
    fn the_row_of_own_agents_is_for_a_viewer_with_an_agent_in_the_room() {
        let me=user("@me:server");
        let members=vec![member("@me:server","Me"),member("@_hagency_agt_mine:server","Mine"),member("@_hagency_agt_theirs:server","Theirs"),member("@zed:server","Zed")];
        let mut owners=HashMap::new();
        assert!(!has_own_agent(&members,&owners,&me),"nothing is known of who owns whom");
        owners.insert(user("@_hagency_agt_theirs:server"),user("@zed:server"));
        assert!(!has_own_agent(&members,&owners,&me));
        owners.insert(user("@_hagency_agt_gone:server"),me.clone());
        assert!(!has_own_agent(&members,&owners,&me),"an Agent of the viewer's that is not in this room");
        owners.insert(user("@_hagency_agt_mine:server"),me.clone());
        assert!(has_own_agent(&members,&owners,&me));
        assert!(!has_own_agent(&members,&owners,&user("@other:server")));
        // A pool Agent has no service of the personal kind to report.
        let pool=serde_json::json!({"agentId":"a","displayName":"Pool","pool":true});
        assert_eq!(room_service_status(&pool),crate::i18n::tr("Runs on a shared resource pool."));
        assert_eq!(openable_service(&pool),None,"the pool runs it: no service of this owner's devices to open");
        assert_eq!(openable_service(&serde_json::json!({"agentId":"a","bindingId":"b"})),Some(("a","b")));
        assert_eq!(openable_service(&serde_json::json!({"bindingId":"b"})),None);
    }
    #[test]
    fn a_person_sets_the_name_they_go_by_in_one_room() {
        let mut cx=Cx::new(Box::new(|_,_|{}));
        let mut info=new_panel(&mut cx);
        let room_id=matrix_sdk::ruma::room_id!("!a:server").to_owned();
        let room=RoomNameId::new(matrix_sdk::RoomDisplayName::Named("Room A".into()),room_id.clone());
        let me=user("@me:server");
        info.room=Some(room.clone());
        info.data=Some(ChatInfoData{can_add_agent:true,room,topic:String::new(),members:vec![member("@me:server","Me"),member("@zed:server","Zed")],banned_members:HashSet::new(),removable:HashSet::new(),can_rename:false,invited:HashSet::new(),mode:None,can_invite:true});
        assert_eq!(own_nickname(&info.data.as_ref().unwrap().members,&me),"Me");
        assert_eq!(own_nickname(&info.data.as_ref().unwrap().members,&user("@nobody:server")),"");
        draw_information(&mut info,&mut cx);
        let list=info.view.portal_list(&mut cx,ids!(list));
        // Under the grid's one row, the gap, the room's name and the notifications.
        let row=list.item(&mut cx,4,id!(Action));
        assert_eq!(info.rendered_rows.get(&row.widget_uid()),Some(&InfoRow::Nickname));
        assert_eq!(row.label(&mut cx,ids!(title)).text(),"My nickname in this room");
        assert!(row.view(&mut cx,ids!(chevron)).visible());
        info.tap_nickname(&mut cx);
        assert!(!info.nicknaming,"without a signed-in viewer there is nobody to name");

        info.owner=Some(me.clone());info.origin="https://server/".into();info.epoch=4;
        info.renaming=true;
        info.tap_nickname(&mut cx);
        assert!(info.nicknaming && !info.renaming,"one field at a time");
        assert_eq!(info.view.text_input(&mut cx,ids!(nick_input)).text(),"Me","the field starts from the present name");
        assert_eq!(info.focus_input,Some(live_id!(nick_input)),"the field takes the keys once it is drawn");
        // The present name closes the field without a request.
        info.view.text_input(&mut cx,ids!(nick_input)).set_text(&mut cx," Me ");
        info.save_nickname(&mut cx);
        assert!(!info.nicknaming && !info.nick_busy && info.nick_request==0);

        // Only the answer to this panel's own request ends a change.
        info.tap_nickname(&mut cx);info.nick_request=8;info.nick_busy=true;
        let mut set=NicknameSet{owner:me.clone(),origin:"https://server/".into(),epoch:4,room_id:room_id.clone(),request:8,result:Err("not allowed".into())};
        assert!(info.nick_response_matches(&set));
        set.request=7;assert!(!info.nick_response_matches(&set));set.request=8;
        set.epoch=3;assert!(!info.nick_response_matches(&set));set.epoch=4;
        set.origin="https://other/".into();assert!(!info.nick_response_matches(&set));set.origin="https://server/".into();
        set.room_id=matrix_sdk::ruma::room_id!("!other:server").to_owned();assert!(!info.nick_response_matches(&set));set.room_id=room_id;
        set.owner=user("@other:server");assert!(!info.nick_response_matches(&set));set.owner=me.clone();
        info.finish_nickname(&mut cx,&set);
        assert!(info.nicknaming && !info.nick_busy,"a refused change keeps the field open");
        assert!(info.view.label(&mut cx,ids!(nick_status)).text().contains("not allowed"));
        set.result=Ok(Some("阿明".into()));
        info.finish_nickname(&mut cx,&set);
        assert!(!info.nicknaming);
        let members=&info.data.as_ref().unwrap().members;
        assert_eq!(own_nickname(members,&me),"阿明");
        assert_eq!(members.iter().map(|m|m.displayable_name().to_owned()).collect::<Vec<_>>(),["Zed","阿明"],"the grid is in order by the new name");
        // An account without a name leaves this person without one in the room.
        set.result=Ok(None);
        info.finish_nickname(&mut cx,&set);
        assert_eq!(own_nickname(&info.data.as_ref().unwrap().members,&me),"");
        // The field replaces the page while it is open.
        info.owner=None;info.nicknaming=true;info.focus_input=Some(live_id!(nick_input));
        info.view.text_input(&mut cx,ids!(nick_input)).set_text(&mut cx,"Me");
        draw_information(&mut info,&mut cx);
        assert!(info.focus_input.is_none());
        let field=info.view.text_input(&mut cx,ids!(nick_input));
        assert_eq!(field.borrow().unwrap().selected_text(),"Me","typing replaces the name that is there");
        assert!(info.view.view(&mut cx,ids!(nick_panel)).visible());
        assert!(!info.view.view(&mut cx,ids!(information_list)).visible());
        info.nicknaming=false;
        draw_information(&mut info,&mut cx);
        assert!(!info.view.view(&mut cx,ids!(nick_panel)).visible());
        assert!(info.view.view(&mut cx,ids!(information_list)).visible());
        cx.with_vm(|vm|assert!(vm.take_errors().is_empty()));
    }
    #[test]
    fn the_room_is_shown_by_its_name_which_only_those_allowed_can_change() {
        let mut cx=Cx::new(Box::new(|_,_|{}));
        let mut info=new_panel(&mut cx);
        let room_id=matrix_sdk::ruma::room_id!("!a:server").to_owned();
        let room=RoomNameId::new(matrix_sdk::RoomDisplayName::Named("Room A".into()),room_id.clone());
        info.room=Some(room.clone());info.data=Some(ChatInfoData{can_add_agent:true,room,topic:String::new(),members:vec![],banned_members:HashSet::new(),removable:HashSet::new(),can_rename:false,invited:HashSet::new(),mode:None,can_invite:true});
        draw_information(&mut info,&mut cx);
        let list=info.view.portal_list(&mut cx,ids!(list));
        // Under the grid's one row and the gap: the room by its name, not by its Matrix ID.
        let name=list.item(&mut cx,2,id!(Action));
        assert_eq!(name.label(&mut cx,ids!(title)).text(),"Room name");
        assert_eq!(name.label(&mut cx,ids!(value)).text(),"Room A");
        assert!(!name.view(&mut cx,ids!(chevron)).visible(),"no arrow for someone who can't change the name");
        assert!(!info.rendered_rows.values().any(|row|*row==InfoRow::Topic),"a room without a topic has no topic row");
        info.tap_name(&mut cx);
        assert!(!info.renaming,"a tap only says who can change the name");

        info.data.as_mut().unwrap().can_rename=true;
        draw_information(&mut info,&mut cx);
        assert!(list.item(&mut cx,2,id!(Action)).view(&mut cx,ids!(chevron)).visible());
        info.tap_name(&mut cx);
        assert!(info.renaming);
        assert_eq!(info.view.text_input(&mut cx,ids!(rename_input)).text(),"Room A","the field starts from the present name");
        draw_information(&mut info,&mut cx);
        assert!(info.view.view(&mut cx,ids!(rename_panel)).visible());
        assert!(!info.view.view(&mut cx,ids!(information_list)).visible());
        // A name of spaces is not sent.
        info.view.text_input(&mut cx,ids!(rename_input)).set_text(&mut cx,"   ");
        info.save_name(&mut cx);
        assert!(info.renaming && !info.rename_busy);
        assert_eq!(info.view.label(&mut cx,ids!(rename_status)).text(),"Enter a room name.");
        // The present name closes the field without a request.
        info.view.text_input(&mut cx,ids!(rename_input)).set_text(&mut cx," Room A ");
        info.save_name(&mut cx);
        assert!(!info.renaming && !info.rename_busy && info.rename_request==0);

        // Only the answer to this panel's own request ends a change.
        info.owner=Some(user("@owner:server"));info.origin="https://server/".into();info.epoch=4;
        info.tap_name(&mut cx);info.rename_request=8;info.rename_busy=true;
        let mut renamed=RoomRenamed{owner:user("@owner:server"),origin:"https://server/".into(),epoch:4,room_id:room_id.clone(),request:8,result:Err("not allowed".into())};
        assert!(info.rename_response_matches(&renamed));
        renamed.request=7;assert!(!info.rename_response_matches(&renamed));renamed.request=8;
        renamed.epoch=3;assert!(!info.rename_response_matches(&renamed));renamed.epoch=4;
        renamed.origin="https://other/".into();assert!(!info.rename_response_matches(&renamed));renamed.origin="https://server/".into();
        renamed.room_id=matrix_sdk::ruma::room_id!("!other:server").to_owned();assert!(!info.rename_response_matches(&renamed));renamed.room_id=room_id;
        renamed.owner=user("@other:server");assert!(!info.rename_response_matches(&renamed));renamed.owner=user("@owner:server");
        info.finish_rename(&mut cx,&renamed);
        assert!(info.renaming && !info.rename_busy,"a refused change keeps the field open");
        assert!(info.view.label(&mut cx,ids!(rename_status)).text().contains("not allowed"));
        renamed.result=Ok("Room B".into());
        info.finish_rename(&mut cx,&renamed);
        assert!(!info.renaming);
        assert_eq!(info.data.as_ref().unwrap().room.display(),"Room B");
        assert_eq!(info.room.as_ref().unwrap().display(),"Room B");
        // A panel of a signed-in account draws only while that sign-in is the current one.
        info.owner=None;
        draw_information(&mut info,&mut cx);
        assert_eq!(list.item(&mut cx,2,id!(Action)).label(&mut cx,ids!(value)).text(),"Room B","the page shows the new name at once");
        assert_eq!(shown_name("一二三四五六"),"一二三四五六");
        assert_eq!(shown_name("一二三四五六七"),"一二三四五…");
        assert_eq!(shown_name("Project room"),"Project room");
        assert_eq!(shown_name("Project rooms"),"Project roo…");
        assert_eq!(shown_name("A一二三四五六"),"A一二三四五…");
        cx.with_vm(|vm|assert!(vm.take_errors().is_empty()));
    }
    #[test]
    fn room_agent_picker_results_cannot_cross_room_account_or_original_call() {
        let mut cx=Cx::new(Box::new(|_,_|{}));
        let mut info=cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);vm.bx.captured_errors=Some(Vec::new());crate::app::register_widgets(vm);
            let value=script_eval!(vm,{mod.widgets.MobileChatInfo {}});
            let info=MobileChatInfo::script_from_value(vm,value);assert!(vm.take_errors().is_empty());info
        });
        let owner=matrix_sdk::ruma::user_id!("@owner:server").to_owned();
        let room=matrix_sdk::ruma::room_id!("!target:server").to_owned();
        info.owner=Some(owner.clone());info.origin="https://server/".into();info.epoch=4;info.room=Some(RoomNameId::empty(room.clone()));info.agent_request=8;
        let mut result=RoomAgentsLoaded {owner,origin:"https://server/".into(),epoch:4,room_id:room,request:8,binding:false,result:Ok(serde_json::json!({"roomId":"!target:server","projectId":"project"}))};
        assert!(info.agent_response_matches(&result));
        result.result=Ok(serde_json::json!({"roomId":"!other:server"}));assert!(!info.agent_response_matches(&result));
        result.binding=true;result.result=Ok(serde_json::json!({"creation":{"binding":{"roomId":"!target:server"}}}));assert!(info.agent_response_matches(&result));
        result.result=Ok(serde_json::json!({"creation":{"binding":{"roomId":"!other:server"}}}));assert!(!info.agent_response_matches(&result));
        assert!(info.agent_call_matches(&result));
        info.agent_busy=true;
        info.finish_agent_request(&mut cx,&result);
        assert!(!info.agent_busy, "a malformed completion must release its exact call");
        assert!(!info.agent_added);
        assert!(info.view.label(&mut cx,ids!(agent_status)).text().contains("invalid binding result"));
        result.result=Ok(serde_json::json!({"commandState":"pending","creation":{"binding":{"roomId":"!target:server","state":"pending"}}}));
        info.finish_agent_request(&mut cx,&result);
        assert!(info.agent_pending && !info.agent_added && !info.agent_busy);
        result.result=Ok(serde_json::json!({"commandState":"active","creation":{"binding":{"roomId":"!target:server","state":"active"}}}));
        info.finish_agent_request(&mut cx,&result);
        assert!(info.agent_added && !info.agent_pending && !info.agent_busy);
        result.result=Err("agent_service_invite_permission_required".into());
        info.finish_agent_request(&mut cx,&result);
        assert!(!info.agent_added && !info.agent_busy);
        assert!(info.view.label(&mut cx,ids!(agent_status)).text().contains("permission to invite"));
        result.result=Err("offline".into());assert!(info.agent_response_matches(&result));
        result.epoch=3;assert!(!info.agent_response_matches(&result));result.epoch=4;
        result.origin="https://other/".into();assert!(!info.agent_response_matches(&result));result.origin="https://server/".into();
        result.request=7;assert!(!info.agent_response_matches(&result));result.request=8;
        result.owner=matrix_sdk::ruma::user_id!("@other:server").to_owned();assert!(!info.agent_response_matches(&result));
        info.clear();assert!(!info.agent_response_matches(&result));
    }
    #[test]
    fn the_agent_picker_leaves_out_agents_already_in_the_room() {
        let mut cx=Cx::new(Box::new(|_,_|{}));
        let mut info=cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);vm.bx.captured_errors=Some(Vec::new());crate::app::register_widgets(vm);
            let value=script_eval!(vm,{mod.widgets.MobileChatInfo {}});
            let info=MobileChatInfo::script_from_value(vm,value);assert!(vm.take_errors().is_empty());info
        });
        let owner=matrix_sdk::ruma::user_id!("@owner:server").to_owned();
        let room=matrix_sdk::ruma::room_id!("!target:server").to_owned();
        info.owner=Some(owner.clone());info.origin="https://server/".into();info.epoch=4;info.room=Some(RoomNameId::empty(room.clone()));info.agent_request=8;
        info.data=Some(ChatInfoData {can_add_agent:true,can_invite:true,room:RoomNameId::empty(room.clone()),topic:String::new(),members:vec![member("@owner:server","Owner"),member("@reviewer:server","Reviewer")],banned_members:HashSet::new(),invited:HashSet::new(),removable:HashSet::new(),can_rename:false,mode:None});
        let agents=serde_json::json!([
            {"id":"a-review","displayName":"Reviewer","state":"active","puppetMxid":"@reviewer:server"},
            {"id":"a-impl","displayName":"Implementer","state":"active","puppetMxid":"@implementer:server"}
        ]);
        let mut result=RoomAgentsLoaded {owner,origin:"https://server/".into(),epoch:4,room_id:room,request:8,binding:false,
            result:Ok(serde_json::json!({"roomId":"!target:server","projectId":"project","agents":agents}))};
        info.agent_busy=true;
        info.finish_agent_request(&mut cx,&result);
        let ids:Vec<_>=info.agents.iter().map(|a|a["id"].as_str().unwrap()).collect();
        assert_eq!(ids,vec!["a-impl"],"the Reviewer is already a member");
        info.data.as_mut().unwrap().members.push(member("@implementer:server","Implementer"));
        info.agent_busy=true;
        info.finish_agent_request(&mut cx,&result);
        assert!(info.agents.is_empty());
        assert!(info.view.label(&mut cx,ids!(agent_status)).text().contains("already in this Room"), "{}", info.view.label(&mut cx,ids!(agent_status)).text());
        result.result=Ok(serde_json::json!({"roomId":"!target:server","projectId":"project","agents":[]}));
        info.agent_busy=true;
        info.finish_agent_request(&mut cx,&result);
        assert!(info.view.label(&mut cx,ids!(agent_status)).text().contains("No active Agents"));
    }
    #[test]
    fn late_members_cannot_cross_room_server_or_account_epoch() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut info = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            let value = script_eval!(vm, {mod.widgets.MobileChatInfo {}});
            MobileChatInfo::script_from_value(vm, value)
        });
        let owner = matrix_sdk::ruma::user_id!("@alice:server").to_owned();
        let room_a = matrix_sdk::ruma::room_id!("!a:server").to_owned();
        let room_b = matrix_sdk::ruma::room_id!("!b:server").to_owned();
        info.owner = Some(owner.clone());
        info.origin = "https://a.test/".into();
        info.epoch = 11;
        info.request = 10;
        info.room = Some(RoomNameId::empty(room_a.clone()));
        let mut result = ChatInfoLoaded {
            owner,
            origin: "https://a.test/".into(),
            epoch: 11,
            room_id: room_a.clone(),
            request: 10,
            is_local_snapshot: false,
            admin: None,
            result: Ok(ChatInfoData {
                can_add_agent: true, can_invite: true,
                room: RoomNameId::empty(room_a),
                topic: String::new(),
                members: vec![], banned_members: HashSet::new(), removable: HashSet::new(), can_rename: false, invited: HashSet::new(),
                mode: None,
            }),
        };
        assert!(info.matches_response(&result));
        info.room = Some(RoomNameId::empty(room_b.clone()));
        assert!(
            !info.matches_response(&result),
            "same request cannot fill another Room"
        );
        result.room_id = room_b.clone();
        assert!(
            !info.matches_response(&result),
            "payload must agree with requested Room"
        );
        result.result = Err("offline".into());
        assert!(info.matches_response(&result));
        info.epoch = 12;
        assert!(!info.matches_response(&result));
        info.epoch = 11;
        info.origin = "https://b.test/".into();
        assert!(!info.matches_response(&result));
        info.origin = "https://a.test/".into();
        info.clear();
        assert!(!info.matches_response(&result));
    }

    #[test]
    fn optimistic_swr_cache_and_diff_skip_and_account_switch_isolation() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut info = new_panel(&mut cx);
        let owner_a = user("@alice:server");
        let owner_b = user("@bob:server");
        let room_id = matrix_sdk::ruma::room_id!("!cache:server").to_owned();
        let room = RoomNameId::new(matrix_sdk::RoomDisplayName::Named("Cached Room".into()), room_id.clone());

        info.owner = Some(owner_a.clone());
        info.origin = "https://cache-test.invalid/".into();
        info.epoch = 77;
        info.room = Some(room.clone());
        let data = ChatInfoData {
            can_add_agent: true,
            can_invite: true,
            room: room.clone(),
            topic: "Sprint notes".into(),
            members: vec![member("@alice:server", "Alice"), member("@zed:server", "Zed")],
            banned_members: HashSet::new(),
            removable: HashSet::new(),
            can_rename: true,
            invited: HashSet::new(),
            mode: Some(RoomNotificationMode::AllMessages),
        };
        let mut data_copy = data.clone();
        assert!(chat_info_data_eq(&data, &data_copy));
        data_copy.topic = "Updated".into();
        assert!(!chat_info_data_eq(&data, &data_copy));

        info.data = Some(data.clone());
        info.cache_current_snapshot();

        let pin_a = AccountCachePin {
            owner: owner_a.clone(),
            origin: "https://cache-test.invalid/".into(),
            epoch: 77,
        };
        let hit = info.lookup_cached_room(&pin_a, &room_id);
        assert!(hit.is_some(), "same account pin must get 0ms cache hit");
        assert_eq!(hit.unwrap().data.topic, "Sprint notes");

        // Switching account pin clears cache and never leaks Account A's room to Account B.
        let pin_b = AccountCachePin {
            owner: owner_b,
            origin: "https://cache-test.invalid/".into(),
            epoch: 78,
        };
        assert!(info.lookup_cached_room(&pin_b, &room_id).is_none());
        assert!(info.info_cache.is_empty());

        // Logout clears account cache.
        info.owner = Some(owner_a);
        info.data = Some(data);
        info.cache_current_snapshot();
        assert!(!info.info_cache.is_empty());
        info.clear_account_cache();
        assert!(info.info_cache.is_empty());
    }

    #[test]
    fn schwartzian_member_sort_orders_deterministically_with_service_last() {
        let mut members = vec![
            member("@_hagency_service:s", "AAA Service"),
            member("@z:s", "beta"),
            member("@a:s", "Beta"),
            member("@m:s", "alpha"),
        ];
        sort_members_fast(&mut members, true);
        let ids: Vec<_> = members.iter().map(|m| m.user_id.as_str()).collect();
        assert_eq!(ids, vec!["@m:s", "@a:s", "@z:s", "@_hagency_service:s"]);
    }

    #[test]
    fn room_admin_subpanels_and_info_page_rows_work_with_permission_gating() {
        use matrix_sdk::ruma::{
            events::room::{
                history_visibility::HistoryVisibility,
                join_rules::JoinRule,
                power_levels::RoomPowerLevelsEventContent,
            },
            int, mxc_uri, user_id,
        };
        use ruma::room_version_rules::AuthorizationRules;

        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut info = new_panel(&mut cx);
        let room_id = matrix_sdk::ruma::room_id!("!admin:server").to_owned();
        let room = RoomNameId::new(matrix_sdk::RoomDisplayName::Named("Admin Room".into()), room_id.clone());
        let owner = user("@admin:server");
        let members = vec![
            member("@admin:server", "Admin"),
            member("@bob:server", "Bob"),
        ];

        let mut pl = RoomPowerLevelsEventContent::new(&AuthorizationRules::V10);
        pl.users.insert(user_id!("@admin:server").to_owned(), int!(100));
        pl.users.insert(user_id!("@bob:server").to_owned(), int!(0));
        let levels = RoomPowerLevels::new(pl.into(), &AuthorizationRules::V10, []);

        let mut admin_data = room_admin::RoomAdminData::build(
            None,
            Some(JoinRule::Knock),
            HistoryVisibility::Shared,
            Some(&levels),
            user_id!("@admin:server"),
            &members,
            &HashSet::new(),
            &HashSet::new(),
            &[],
        );
        admin_data.knock_requests.push(room_admin::KnockRequest {
            user_id: user("@knocker:server"),
            display_name: "Knocker".into(),
            reason: Some("Please let me in".into()),
            avatar_url: None,
            can_approve: true,
            can_reject: true,
        });

        info.owner = Some(owner.clone());
        info.origin = "https://server/".into();
        info.epoch = 5;
        info.room = Some(room.clone());
        info.data = Some(ChatInfoData {
            can_add_agent: true,
            can_invite: true,
            room,
            topic: String::new(),
            members,
            banned_members: HashSet::new(),
            removable: HashSet::from([user("@bob:server")]),
            can_rename: true,
            invited: HashSet::new(),
            mode: None,
        });
        info.admin_data = Some(admin_data);

        // InfoPage exposes Topic (even when empty because admin can edit), RoomAvatar,
        // RoomAccess, MemberRoles, KnockRequests, Threads, and Encryption.
        let page = InfoPage {
            members: 2,
            can_remove: true,
            columns: 4,
            adding: false,
            topic: true,
            choosing: false,
            agents: false,
            room_admin: true,
            knock_requests: true,
        };
        let rows: Vec<_> = (0..page.rows()).map(|i| page.row(i)).collect();
        assert!(rows.contains(&InfoRow::Topic));
        assert!(rows.contains(&InfoRow::RoomAvatar));
        assert!(rows.contains(&InfoRow::RoomAccess));
        assert!(rows.contains(&InfoRow::MemberRoles));
        assert!(rows.contains(&InfoRow::KnockRequests));
        assert!(rows.contains(&InfoRow::Threads));
        assert_eq!(rows.last(), Some(&InfoRow::Encryption));

        // Topic edit & completion
        info.tap_topic(&mut cx);
        assert!(info.editing_topic);
        info.topic_request = 1;
        info.topic_busy = true;
        info.finish_topic(
            &mut cx,
            &TopicUpdated {
                owner: owner.clone(),
                origin: "https://server/".into(),
                epoch: 5,
                room_id: room_id.clone(),
                request: 1,
                result: Ok("New room topic".into()),
            },
        );
        assert!(!info.editing_topic);
        assert_eq!(info.data.as_ref().unwrap().topic, "New room topic");

        // Avatar update completion
        info.open_avatar_panel(&mut cx);
        assert!(info.editing_avatar);
        info.avatar_request = 2;
        info.avatar_busy = true;
        let mxc = mxc_uri!("mxc://server/room-photo").to_owned();
        info.finish_avatar(
            &mut cx,
            &RoomAvatarUpdated {
                owner: owner.clone(),
                origin: "https://server/".into(),
                epoch: 5,
                room_id: room_id.clone(),
                request: 2,
                result: Ok(Some(mxc.clone())),
            },
        );
        assert_eq!(info.admin_data.as_ref().unwrap().avatar_url, Some(mxc));

        // Access & history completion
        info.open_access_panel(&mut cx);
        assert!(info.editing_access);
        info.access_request = 3;
        info.access_busy = true;
        info.finish_access(
            &mut cx,
            &RoomAccessUpdated {
                owner: owner.clone(),
                origin: "https://server/".into(),
                epoch: 5,
                room_id: room_id.clone(),
                request: 3,
                result: Ok(AccessUpdateKind::JoinRule(room_admin::RoomJoinRuleOption::Public)),
            },
        );
        assert_eq!(
            info.admin_data.as_ref().unwrap().join_rule,
            room_admin::RoomJoinRuleOption::Public
        );

        // Role update completion
        info.open_roles_panel(&mut cx);
        assert!(info.editing_roles);
        info.roles_request = 4;
        info.roles_busy = true;
        info.finish_role(
            &mut cx,
            &MemberRoleUpdated {
                owner: owner.clone(),
                origin: "https://server/".into(),
                epoch: 5,
                room_id: room_id.clone(),
                request: 4,
                target_user_id: user("@bob:server"),
                result: Ok(50),
            },
        );
        let bob_role = info
            .admin_data
            .as_ref()
            .unwrap()
            .member_roles
            .iter()
            .find(|r| r.user_id.as_str() == "@bob:server")
            .unwrap();
        assert_eq!(bob_role.power_level, room_admin::ViewerPowerLevel::Int(50));

        // Knock decision completion removes processed request from queue
        info.open_knocks_panel(&mut cx);
        assert!(info.managing_knocks);
        info.knocks_request = 5;
        info.knocks_busy = true;
        info.finish_knock(
            &mut cx,
            &KnockDecisionCompleted {
                owner,
                origin: "https://server/".into(),
                epoch: 5,
                room_id,
                request: 5,
                user_id: user("@knocker:server"),
                approved: true,
                result: Ok(()),
            },
        );
        assert!(info.admin_data.as_ref().unwrap().knock_requests.is_empty());

        // Draw panels cleanly with 0 script errors.
        info.owner = None;
        info.close_subpanels();
        draw_information(&mut info, &mut cx);
        info.editing_roles = true;
        draw_information(&mut info, &mut cx);
        info.editing_roles = false;
        info.managing_knocks = true;
        draw_information(&mut info, &mut cx);
        cx.with_vm(|vm| assert!(vm.take_errors().is_empty()));
    }

    #[test]
    fn self_demotion_requires_confirmation_and_subpanel_escape_steps_back() {
        use matrix_sdk::ruma::{
            events::room::{
                history_visibility::HistoryVisibility,
                join_rules::{JoinRule, Restricted},
                power_levels::RoomPowerLevelsEventContent,
            },
            int, user_id,
        };
        use ruma::room_version_rules::AuthorizationRules;

        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut info = new_panel(&mut cx);
        let room_id = matrix_sdk::ruma::room_id!("!guard:server").to_owned();
        let room = RoomNameId::new(
            matrix_sdk::RoomDisplayName::Named("Guard Room".into()),
            room_id.clone(),
        );
        let owner = user("@admin:server");
        let members = vec![
            member("@admin:server", "Admin"),
            member("@bob:server", "Bob"),
        ];
        let mut pl = RoomPowerLevelsEventContent::new(&AuthorizationRules::V10);
        pl.users.insert(user_id!("@admin:server").to_owned(), int!(100));
        pl.users.insert(user_id!("@bob:server").to_owned(), int!(0));
        let levels = RoomPowerLevels::new(pl.into(), &AuthorizationRules::V10, []);
        let admin_data = room_admin::RoomAdminData::build(
            None,
            Some(JoinRule::Restricted(Restricted::new(vec![]))),
            HistoryVisibility::Shared,
            Some(&levels),
            user_id!("@admin:server"),
            &members,
            &HashSet::new(),
            &HashSet::new(),
            &[],
        );

        // Keep `owner: None` while testing offline UI event routing (`handle_event` clears the
        // panel whenever `owner.is_some() && !self.pin_is_current()` and no live client is active).
        info.origin = "https://server/".into();
        info.epoch = 9;
        info.room = Some(room.clone());
        info.data = Some(ChatInfoData {
            can_add_agent: true,
            can_invite: true,
            room,
            topic: String::new(),
            members,
            banned_members: HashSet::new(),
            removable: HashSet::from([user("@bob:server")]),
            can_rename: true,
            invited: HashSet::new(),
            mode: None,
        });
        info.admin_data = Some(admin_data);

        // Restricted join rule maps to index 3 and is preserved on Save.
        info.open_access_panel(&mut cx);
        assert_eq!(
            info.view.drop_down(&cx, ids!(join_rule_dropdown)).selected_item(),
            3
        );
        info.save_join_rule(&mut cx);
        assert!(!info.access_busy, "saving preserved restricted rule must not overwrite it");
        let access_status = info.view.label(&cx, ids!(access_status)).text();
        assert!(
            access_status.contains("preserved") || access_status.contains("已保留"),
            "unexpected access_status: {access_status}"
        );

        // Escape / BackPressed from an open subpanel returns to overview instead of closing the drawer.
        let back = Event::BackPressed {
            handled: std::cell::Cell::new(false),
        };
        info.handle_event(&mut cx, &back, &mut Scope::empty());
        assert!(!info.editing_access);
        assert!(matches!(back, Event::BackPressed { handled } if handled.get()));

        info.open_roles_panel(&mut cx);
        assert!(info.editing_roles);
        info.handle_event(
            &mut cx,
            &Event::KeyDown(KeyEvent {
                key_code: KeyCode::Escape,
                is_repeat: false,
                modifiers: KeyModifiers::default(),
                time: 0.0,
            }),
            &mut Scope::empty(),
        );
        assert!(!info.editing_roles);

        // Self-demotion triggers a confirmation dialog with sole-admin warning rather than applying immediately.
        info.owner = Some(owner.clone());
        info.open_roles_panel(&mut cx);
        info.selected_role_user = Some(owner.clone());
        let emitted = cx.capture_actions(|cx| info.apply_role_level(cx, 50));
        assert!(!info.roles_busy);
        let confirm = emitted
            .iter()
            .find_map(|a| match a.downcast_ref::<crate::app::ConfirmDeleteAction>() {
                Some(crate::app::ConfirmDeleteAction::Show(cell)) => cell.borrow_mut().take(),
                None => None,
            })
            .expect("self-demotion must request confirmation");
        assert!(
            confirm.body_text.contains("No other administrator")
                || confirm.body_text.contains("没有其他管理员"),
            "expected sole-admin warning in confirmation body: {}",
            confirm.body_text
        );

        // Completing self-demotion immediately updates permissions, clears removable/can_edit, and re-sorts.
        info.roles_request = 11;
        info.roles_busy = true;
        info.finish_role(
            &mut cx,
            &MemberRoleUpdated {
                owner: owner.clone(),
                origin: "https://server/".into(),
                epoch: 9,
                room_id,
                request: 11,
                target_user_id: owner,
                result: Ok(0),
            },
        );
        let admin = info.admin_data.as_ref().unwrap();
        assert!(!admin.permissions.can_edit_power_levels);
        assert!(admin.member_roles.iter().all(|r| !r.can_edit));
        assert!(info.data.as_ref().unwrap().removable.is_empty());
        assert!(info.selected_role_user.is_none());
    }

    #[test]
    fn roles_panel_uses_icon_only_back_and_localizes_unclipped_role_editor() {
        use makepad_widgets::makepad_draw::cx_draw::CxDraw;
        use matrix_sdk::ruma::{
            events::room::{
                history_visibility::HistoryVisibility,
                join_rules::JoinRule,
                power_levels::RoomPowerLevelsEventContent,
            },
            int, user_id,
        };
        use ruma::room_version_rules::AuthorizationRules;

        struct ResetLanguage(crate::i18n::Language);
        impl Drop for ResetLanguage {
            fn drop(&mut self) {
                let mut cx = Cx::new(Box::new(|_, _| {}));
                let _ = crate::i18n::set_language(&mut cx, self.0);
            }
        }
        let _guard = ResetLanguage(crate::i18n::language());

        let mut cx = Cx::new(Box::new(|_, _| {}));
        cx.init_cx_os();
        let mut info = new_panel(&mut cx);
        for back_id in [
            ids!(rename_back),
            ids!(topic_back),
            ids!(avatar_back),
            ids!(access_back),
            ids!(roles_back),
            ids!(knocks_back),
            ids!(nick_back),
            ids!(services_back),
            ids!(memory_back),
            ids!(skills_back),
            ids!(threads_back),
        ] {
            assert_eq!(
                info.view.button(&mut cx, back_id).text(),
                "",
                "subpanel back button {back_id:?} must be icon-only"
            );
        }

        let room_id = matrix_sdk::ruma::room_id!("!roles:hagency.org").to_owned();
        let room = RoomNameId::new(
            matrix_sdk::RoomDisplayName::Named("General".into()),
            room_id,
        );
        let members = vec![
            member("@creator:hagency.org", "Creator"),
            member("@tyreseluo:hagency.org", "Tyrese Luo"),
        ];
        let mut pl = RoomPowerLevelsEventContent::new(&AuthorizationRules::V12);
        pl.users
            .insert(user_id!("@tyreseluo:hagency.org").to_owned(), int!(100));
        let levels = RoomPowerLevels::new(
            pl.into(),
            &AuthorizationRules::V12,
            [user("@creator:hagency.org")],
        );
        let admin_data = room_admin::RoomAdminData::build(
            None,
            Some(JoinRule::Invite),
            HistoryVisibility::Shared,
            Some(&levels),
            user_id!("@creator:hagency.org"),
            &members,
            &HashSet::new(),
            &HashSet::new(),
            &[],
        );
        info.room = Some(room.clone());
        info.data = Some(ChatInfoData {
            can_add_agent: true,
            can_invite: true,
            room,
            topic: String::new(),
            members,
            banned_members: HashSet::new(),
            removable: HashSet::new(),
            can_rename: true,
            invited: HashSet::new(),
            mode: None,
        });
        info.admin_data = Some(admin_data);
        info.editing_roles = true;
        info.selected_role_user = Some(user("@tyreseluo:hagency.org"));

        crate::i18n::set_language(&mut cx, crate::i18n::Language::Chinese).unwrap();

        for width in [260.0_f64, 280.0_f64] {
            {
                cx.redraw_all();
                let pass = DrawPass::new(&mut cx);
                pass.set_size(&mut cx, dvec2(width, 720.0));
                let mut list = DrawList2d::new(&mut cx);
                let overlay = Overlay {
                    draw_list: DrawList::new(&mut cx),
                };
                let event = DrawEvent::default();
                let mut draw = CxDraw::new(&mut cx, &event);
                let mut cx2d = Cx2d::new(&mut draw);
                cx2d.begin_pass(&pass, None);
                list.begin_always(&mut cx2d);
                overlay.begin(&mut cx2d);
                cx2d.begin_root_turtle(dvec2(width, 720.0), Layout::flow_overlay());
                info.draw_walk_all(
                    &mut cx2d,
                    &mut Scope::empty(),
                    Walk {
                        width: Size::Fixed(width),
                        height: Size::Fixed(720.0),
                        ..Walk::default()
                    },
                );
                overlay.end(&mut cx2d);
                cx2d.end_pass_sized_turtle();
                list.end(&mut cx2d);
                cx2d.end_pass(&pass);
            }

            assert_eq!(
                info.view.label(&mut cx, ids!(role_target_label)).text(),
                "Tyrese Luo (@tyreseluo:hagency.org)"
            );
            assert_eq!(
                info.view.button(&mut cx, ids!(role_preset_admin)).text(),
                "管理员 (100)"
            );
            assert_eq!(
                info.view.button(&mut cx, ids!(role_preset_mod)).text(),
                "版主 (50)"
            );
            assert_eq!(
                info.view.button(&mut cx, ids!(role_preset_default)).text(),
                "成员 (0)"
            );
            assert_eq!(
                info.view.button(&mut cx, ids!(role_custom_apply)).text(),
                "应用"
            );

            let panel_area = info.view.view(&mut cx, ids!(roles_panel)).area();
            let panel_rect = panel_area.rect(&cx);
            let editor_area = info.view.view(&mut cx, ids!(role_editor)).area();
            let editor_rect = editor_area.rect(&cx);
            assert!(
                editor_rect.size.x > 0.0
                    && editor_rect.size.y > 0.0
                    && editor_rect.pos.y + editor_rect.size.y
                        <= panel_rect.pos.y + panel_rect.size.y + 0.5,
                "width={width}: role_editor {editor_rect:?} overflows roles_panel {panel_rect:?}"
            );

            for (name, btn_id) in [
                ("admin", ids!(role_preset_admin)),
                ("mod", ids!(role_preset_mod)),
                ("default", ids!(role_preset_default)),
                ("apply", ids!(role_custom_apply)),
            ] {
                let btn_area = info.view.button(&mut cx, btn_id).area();
                let btn_rect = btn_area.rect(&cx);
                assert!(
                    btn_rect.size.x > 40.0
                        && btn_rect.size.y >= 29.5
                        && btn_rect.pos.x >= editor_rect.pos.x - 0.5
                        && btn_rect.pos.x + btn_rect.size.x
                            <= editor_rect.pos.x + editor_rect.size.x + 0.5
                        && btn_rect.pos.y + btn_rect.size.y
                            <= editor_rect.pos.y + editor_rect.size.y + 0.5,
                    "width={width}: {name} button {btn_rect:?} clipped outside role_editor {editor_rect:?}"
                );
            }
        }
        cx.with_vm(|vm| assert!(vm.take_errors().is_empty()));
    }
}
