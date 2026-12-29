//! One native mini-app screen shared by standalone and embedded Rinx.
use super::library::{LibraryAction, MiniAppLibraryWidgetExt};
use crate::hagency::PHONE;
use crate::i18n::Language;
use super::{
    ContextProvider, InstanceId, Lease, OctosProvider, ServiceEvent,
    package::{Call, Package},
};
use makepad_widgets::splash_host::{splash_host_respond, take_splash_host_requests_for};
use makepad_widgets::*;
use octoscript_ui_l0::InstanceStore;
use octosense_app_contract::AssetServer;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{self, Receiver},
    },
    time::{Duration, Instant},
};

#[path = "import_ui.rs"]
mod import_ui;
#[path = "hub_start.rs"]
mod hub_start;
#[path = "execution_ui.rs"]
mod execution_ui;
#[path = "sheet_ui.rs"]
mod sheet_ui;
#[path = "grant_ui.rs"]
mod grant_ui;
#[path = "adoption_ui.rs"]
mod adoption_ui;
#[path = "confirmation_render.rs"]
mod confirmation_render;
#[path = "reauthentication_ui.rs"]
mod reauthentication_ui;
#[path = "resource_enrollment_ui.rs"]
mod resource_enrollment_ui;
#[path = "resource_edit_ui.rs"]
mod resource_edit_ui;
#[path = "resource_create_ui.rs"]
mod resource_create_ui;
#[path = "personal_configuration_ui.rs"]
mod personal_configuration_ui;
#[path = "web_connections_ui.rs"]
mod web_connections_ui;
#[path = "personal_folder_picker.rs"]
mod personal_folder_picker;
#[path = "builtin_start.rs"]
mod builtin_start;
#[path = "startup.rs"]
mod startup;
#[path = "owner_approvals.rs"]
mod owner_approvals;
pub use super::sandbox::SYSTEM_APP_TIME_BUDGET;
pub use startup::hagency_root_installed;
#[path = "locale.rs"]
mod locale;
#[cfg(test)]
#[path = "agent_capabilities_tests.rs"]
mod agent_capabilities_tests;
#[cfg(test)]
#[path = "operator_tasks_tests.rs"]
mod operator_tasks_tests;

// Mirror the server's existing-room eligibility for useful choices; Palpo
// re-fetches the authoritative state under the caller's identity on submission.
fn eligible_project_room(room: &matrix_sdk::Room, account: &ruma::UserId) -> bool {
    !room.is_space()
        && !room.encryption_state().is_encrypted()
        && room.join_rule() == Some(ruma::events::room::join_rules::JoinRule::Invite)
        && room.create_content().is_some_and(|c| c.creator == account)
}

/// The services that make, offer or publish a resource pool. A pool runs on
/// the computer it was made on; a phone signed in to the same account never
/// runs one, so on a phone these are refused before anything is asked.
const POOL_SERVICES: [&str; 6] = [
    crate::host::hagency::enrollment::ENROLL,
    crate::host::hagency::resource_create::CREATE,
    "hagency.resources.publish",
    "hagency.connections.create",
    "hagency.connections.reoffer",
    crate::host::hagency::grants::REVIEW_GRANT,
];
fn pool_needs_a_computer(service: &str, phone: bool) -> bool {
    phone && POOL_SERVICES.contains(&service)
}

#[derive(Clone, Debug)]
pub enum MiniAppsAction {
    Open,
    /// The Agent sidebar entry: open or focus Hagency without notification routing.
    OpenAgent,
    /// Read-only owner review landing; never a personal marker-inbox route.
    ReviewOwnerApprovals { owner: String },
    ReviewPoolRequest { owner: String, request_id: String, role: String },
    /// The assistant opened the reviewed app: show its review; Run grants it.
    OpenReviewed,
    /// Untrusted notification routing hint; backend authorization remains mandatory.
    OpenPalpo(String),
    /// Resolved by Palpo's account worker; host navigation never emits a verdict.
    OpenSignupApproval(super::palpo::SignupApprovalTarget),
    /// Server-resolved ready agent in a project room joined by this account.
    OpenAgentChat(super::palpo::AgentChatTarget),
    OpenActionsRoom(super::palpo::ActionsRoomTarget),
    /// Locally resolved project; the existing native inbox rechecks room markers.
    OpenToolApprovals(crate::host::hagency::tool_approvals::ToolApprovalTarget),
    Close,
}
script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*
    // Native confirmation sheets are one family: publishing a month, changing
    // it, adding people, publishing ahead and the monthly maximum all show a
    // status icon and title, a before → after hero, grouped facts, the people
    // affected, one disclosure, and two full-width buttons at the bottom.
    let SheetGroup = RoundedView {width: Fill height: Fit flow: Down show_bg: true
        draw_bg +: {color: RINX_SURFACE border_radius: 12.0 border_size: 0.0}}
    let SheetLine = SolidView {width: Fill height: 1 margin: Inset{left: 16} draw_bg +: {color: instance(RINX_BORDER)}}
    // Label and hint padding renders about twice as wide, so 8 lines text up with 16 pt rows.
    let SheetCaption = RinxHint {width: Fill flow: Flow.Right{wrap: true} padding: Inset{left: 8 right: 8}}
    // A text button with no box: 44 pt tall, in the accent unless restyled.
    let SheetTextButton = RinxButton {width: Fit height: 44 margin: 0 padding: Inset{left: 10 right: 10 top: 8 bottom: 8} grab_key_focus: false
        draw_bg +: {color: #0000 color_focus: #0000 color_hover: RINX_HOVER color_down: RINX_PRESSED
            border_color: #0000 border_color_hover: #0000 border_color_down: #0000 border_color_focus: RINX_ACCENT
            border_color_2: #0000 border_color_2_hover: #0000 border_color_2_down: #0000 border_color_2_focus: RINX_ACCENT}
        draw_text +: {color: RINX_ACCENT color_hover: RINX_ACCENT color_down: RINX_ACCENT color_focus: RINX_ACCENT}
    }
    // A chosen preset: the selected tint and accent text, like the pool page's chosen amount.
    let SheetPresetOn = RinxKeyButton {visible: false width: Fill height: 44 margin: 0 grab_key_focus: false
        draw_bg +: {color: RINX_SELECTED color_hover: RINX_SELECTED color_down: RINX_SELECTED color_focus: RINX_SELECTED
            border_color: RINX_ACCENT border_color_hover: RINX_ACCENT border_color_down: RINX_ACCENT border_color_focus: RINX_ACCENT
            border_color_2: RINX_ACCENT border_color_2_hover: RINX_ACCENT border_color_2_down: RINX_ACCENT border_color_2_focus: RINX_ACCENT}
        draw_text +: {color: RINX_ACCENT color_hover: RINX_ACCENT color_down: RINX_ACCENT color_focus: RINX_ACCENT}
    }
    // A whole grouped row that is one tap target, like an iOS settings row.
    let SheetRowButton = SheetTextButton {width: Fill height: 48 align: Align{x: 0.0 y: 0.5} padding: Inset{left: 16 right: 16 top: 8 bottom: 8}
        draw_bg +: {border_radius: 12.0}}
    // One fact: its name, its value on the right, and an optional note below.
    let SheetRow = View {visible: false width: Fill height: Fit flow: Down
        line := SheetLine {}
        // With large text the value goes under its name instead of squeezing it.
        body := View {width: Fill height: Fit flow: (if mod.widgets.RINX_TEXT_SCALE > 1.2 {Flow.Down} else {Flow.Right}) spacing: (if mod.widgets.RINX_TEXT_SCALE > 1.2 {2} else {12}) padding: Inset{left: 16 right: 16 top: 12 bottom: 12} align: Align{y: 0.5}
            label := RinxLabel {width: Fill flow: Flow.Right{wrap: true}}
            // Under its name it takes the row's width, so a long value wraps instead of running off.
            value := RinxLabel {width: (if mod.widgets.RINX_TEXT_SCALE > 1.2 {Fill} else {Fit}) flow: Flow.Right{wrap: true} draw_text +: {color: RINX_MUTED}}
        }
        note := RinxHint {visible: false width: Fill flow: Flow.Right{wrap: true} padding: Inset{left: 8 right: 8 bottom: 5}}
    }
    // One person who can request: already listed people are locked, people
    // added in this window carry a tag and can be removed before confirming.
    let SheetPerson = View {visible: false width: Fill height: Fit flow: Down
        line := SheetLine {}
        body := View {width: Fill height: Fit flow: Right spacing: 10 padding: Inset{left: 16 right: 6 top: 2 bottom: 2} align: Align{y: 0.5}
            RoundedView {width: 30 height: 30 align: Align{x: 0.5 y: 0.5} show_bg: true draw_bg +: {color: RINX_SELECTED border_radius: 15.0}
                Icon {width: 16 height: 16 icon_walk: Walk{width: 16 height: 16} draw_icon +: {svg: mod.rinx_icons.person color: RINX_ACCENT}}
            }
            name := RinxLabel {width: Fill flow: Flow.Right{wrap: true}}
            tag := RoundedView {visible: false width: Fit height: Fit padding: Inset{left: 8 right: 8 top: 3 bottom: 3} show_bg: true draw_bg +: {color: RINX_SELECTED border_radius: 9.0}
                tag_text := RinxHint {width: Fit draw_text +: {color: RINX_ACCENT}}
            }
            locked := View {visible: false width: 44 height: 44 align: Align{x: 0.5 y: 0.5}
                Icon {width: 15 height: 15 icon_walk: Walk{width: 15 height: 15} draw_icon +: {svg: mod.rinx_icons.lock color: RINX_MUTED}}
            }
            remove := SheetTextButton {visible: false text: #(crate::i18n::tr("Remove")) i18n_text: "Remove"
                draw_text +: {color: RINX_DANGER_FG color_hover: RINX_DANGER_FG color_down: RINX_DANGER_FG color_focus: RINX_DANGER_FG}}
        }
    }
    // One server-verified account shown directly under the search input for one-click adding.
    let SheetCandidate = View {visible: false width: Fill height: Fit flow: Down
        line := SheetLine {}
        body := View {width: Fill height: Fit flow: Right spacing: 10 padding: Inset{left: 16 right: 6 top: 2 bottom: 2} align: Align{y: 0.5}
            RoundedView {width: 30 height: 30 align: Align{x: 0.5 y: 0.5} show_bg: true draw_bg +: {color: RINX_FIELD border_radius: 15.0}
                Icon {width: 16 height: 16 icon_walk: Walk{width: 16 height: 16} draw_icon +: {svg: mod.rinx_icons.person color: RINX_MUTED}}
            }
            name := RinxLabel {width: Fill flow: Flow.Right{wrap: true}}
            add_person := SheetTextButton {text: #(crate::i18n::tr("Add")) i18n_text: "Add"}
        }
    }
    // The sheet's status: a tinted circle with what the window does, then a
    // green check once it worked, a red warning when it was refused, an amber
    // mark when the outcome isn't known yet, or a spinner while it works.
    let SheetBadge = RoundedView {visible: false width: 60 height: 60 align: Align{x: 0.5 y: 0.5} show_bg: true
        draw_bg +: {color: RINX_SELECTED border_radius: 30.0}}
    let SheetGlyph = Icon {width: 28 height: 28 icon_walk: Walk{width: 28 height: 28} draw_icon +: {color: RINX_ACCENT}}
    let SheetFigure = View {width: Fit height: Fit flow: Down spacing: 2
        // Big numbers grow less than body text with large text, so before → after still fits a phone.
        value := RinxLabel {width: Fit draw_text +: {text_style: theme.font_bold{font_size: (25 * (0.6 + 0.4 * mod.widgets.RINX_TEXT_SCALE))}}}
        tag := RinxHint {width: Fit}
    }
    let NativeSheet = View {visible: false width: Fill height: Fill flow: Down spacing: 12 align: Align{x: 0.5}
        sheet_scroll := ScrollYView {width: Fill height: Fill flow: Down spacing: 18 align: Align{x: 0.5} padding: Inset{left: 4 right: 14 top: 6 bottom: 10}
            heading := View {width: Fill{max: 640} height: Fit flow: Down spacing: 8 align: Align{x: 0.5}
                icons := View {width: Fill height: Fit align: Align{x: 0.5}
                    glyph_publish := SheetBadge {SheetGlyph {draw_icon +: {svg: mod.widgets.ICON_SHARE}}}
                    glyph_change := SheetBadge {SheetGlyph {draw_icon +: {svg: mod.rinx_icons.adjust}}}
                    glyph_people := SheetBadge {SheetGlyph {draw_icon +: {svg: mod.widgets.ICON_ADD_USER}}}
                    glyph_renew := SheetBadge {SheetGlyph {draw_icon +: {svg: mod.rinx_icons.sync}}}
                    glyph_maximum := SheetBadge {SheetGlyph {draw_icon +: {svg: mod.rinx_icons.gauge}}}
                    glyph_working := SheetBadge {PacedLoadingSpinner {width: 30 height: 30 draw_bg +: {color: RINX_ACCENT stroke_width: 3.0}}}
                    glyph_done := SheetBadge {draw_bg +: {color: RINX_SUCCESS_BG} SheetGlyph {draw_icon +: {svg: mod.rinx_icons.check color: RINX_SUCCESS_FG}}}
                    glyph_failed := SheetBadge {draw_bg +: {color: RINX_DANGER_BG} SheetGlyph {draw_icon +: {svg: mod.rinx_icons.alert color: RINX_DANGER_FG}}}
                    glyph_unsure := SheetBadge {draw_bg +: {color: RINX_WARNING_BG} SheetGlyph {draw_icon +: {svg: mod.rinx_icons.info color: RINX_WARNING_FG}}}
                }
                title := RinxPageTitle {width: Fill align: Align{x: 0.5} flow: Flow.Right{wrap: true}}
                pool := RinxHint {width: Fill align: Align{x: 0.5} flow: Flow.Right{wrap: true}}
            }
            problem_banner := RoundedView {visible: false width: Fill{max: 640} height: Fit flow: Right spacing: 10 padding: Inset{left: 14 right: 14 top: 12 bottom: 12} show_bg: true
                draw_bg +: {color: RINX_DANGER_BG border_radius: 12.0}
                Icon {width: 20 height: 20 icon_walk: Walk{width: 20 height: 20} draw_icon +: {svg: mod.rinx_icons.alert color: RINX_DANGER_FG}}
                problem := RinxLabel {width: Fill flow: Flow.Right{wrap: true} draw_text +: {color: RINX_DANGER_FG}}
            }
            // What changes, in big numbers: before → after, then one sentence.
            hero := SheetGroup {visible: false width: Fill{max: 640} padding: Inset{left: 18 right: 18 top: 14 bottom: 16} spacing: 8
                caption := RinxHint {width: Fill flow: Flow.Right{wrap: true}}
                // Top-aligned columns; the smaller "before" value and the arrow
                // are nudged down to sit on the big value's line.
                figures := View {width: Fill height: Fit flow: Right spacing: 14 align: Align{y: 0.0}
                    before := SheetFigure {visible: false padding: Inset{top: (6 * (0.6 + 0.4 * mod.widgets.RINX_TEXT_SCALE))} value +: {draw_text +: {color: RINX_MUTED text_style: theme.font_bold{font_size: (19 * (0.6 + 0.4 * mod.widgets.RINX_TEXT_SCALE))}}}}
                    arrow := View {visible: false width: Fit height: Fit padding: Inset{top: (19 * (0.6 + 0.4 * mod.widgets.RINX_TEXT_SCALE))}
                        Icon {width: 18 height: 18 icon_walk: Walk{width: 18 height: 18} draw_icon +: {svg: mod.rinx_icons.chevron color: RINX_MUTED}}
                    }
                    after := SheetFigure {}
                }
                lead := RinxLabel {width: Fill flow: Flow.Right{wrap: true}}
            }
            status := RinxLabel {visible: false width: Fill{max: 640} flow: Flow.Right{wrap: true} padding: Inset{left: 8 right: 8}}
            // A consequence the owner must know before confirming.
            caution := RoundedView {visible: false width: Fill{max: 640} height: Fit flow: Right spacing: 10 padding: Inset{left: 14 right: 14 top: 12 bottom: 12} show_bg: true
                draw_bg +: {color: RINX_WARNING_BG border_radius: 12.0}
                Icon {width: 18 height: 18 icon_walk: Walk{width: 18 height: 18} draw_icon +: {svg: mod.rinx_icons.alert color: RINX_WARNING_FG}}
                caution_text := RinxLabel {width: Fill flow: Flow.Right{wrap: true} draw_text +: {color: RINX_WARNING_FG}}
            }
            change := RinxHint {visible: false width: Fill{max: 640} flow: Flow.Right{wrap: true} padding: Inset{left: 8 right: 8}}
            facts := View {visible: false width: Fill{max: 640} height: Fit flow: Down spacing: 6
                facts_label := SheetCaption {}
                SheetGroup {
                    r0 := SheetRow {} r1 := SheetRow {} r2 := SheetRow {} r3 := SheetRow {} r4 := SheetRow {} r5 := SheetRow {}
                }
            }
            quota := View {visible: false width: Fill{max: 640} height: Fit flow: Down spacing: 6
                quota_label := SheetCaption {text: #(crate::i18n::tr("Per-request limit")) i18n_text: "Per-request limit"}
                SheetGroup {padding: Inset{left: 12 right: 12 top: 6 bottom: 12} spacing: 4
                    // The value box sits beside the slider; with large text it moves under it so the slider keeps its length.
                    tokens := RinxNumberInput {width: Fill flow: (if mod.widgets.RINX_TEXT_SCALE > 1.2 {Flow.Right{wrap: true}} else {Flow.Right}) millions: true slider_mode: true maximum: 0 minimum: 1 empty_text: "1" input +: {width: 80}}
                    quota_hint := RinxHint {width: Fill flow: Flow.Right{wrap: true} padding: Inset{left: 4 right: 4}}
                }
            }
            request_quota := View {visible: false width: Fill{max: 640} height: Fit flow: Down spacing: 6
                label := SheetCaption {}
                SheetGroup {padding: Inset{left: 12 right: 12 top: 6 bottom: 12} spacing: 4
                    limit := RinxNumberInput {width: Fill millions: true slider_mode: true maximum: 0 minimum: 1 empty_text: "" input +: {width: 80}}
                    hint := RinxHint {width: Fill flow: Flow.Right{wrap: true}}
                }
            }
            calendar := View {visible: false width: Fill{max: 640} height: Fit flow: Down spacing: 6
                title := SheetCaption {}
                SheetGroup {padding: 12 spacing: 10
                    cadence := View {width: Fill height: Fit flow: Right spacing: 6
                        daily := RinxKeyButton {width: Fill height: 44 margin: 0 text: "Daily"}
                        weekly := RinxKeyButton {width: Fill height: 44 margin: 0 text: "Weekly"}
                        monthly := RinxKeyButton {width: Fill height: 44 margin: 0 text: "Monthly"}
                    }
                    zone_label := RinxLabel {width: Fill}
                    zone := RinxInput {width: Fill height: 44 empty_text: "America/Los_Angeles"}
                    zones := DropDown {width: Fill height: 44 margin: 0 labels: ["Choose a time zone"]
                        draw_text +: {color: RINX_INK color_hover: RINX_INK color_focus: RINX_INK color_down: RINX_INK}
                        popup_menu: PopupMenu {width: 300 menu_item: PopupMenuItem {height: 36}}
                    }
                    note := RinxHint {width: Fill flow: Flow.Right{wrap: true}}
                }
            }
            pool_renewal := View {visible: false width: Fill{max: 640} height: Fit flow: Down spacing: 6
                title := SheetCaption {}
                SheetGroup {padding: 12 spacing: 10
                    choices := View {width: Fill height: Fit flow: Right spacing: 6
                        automatic := RinxKeyButton {width: Fill height: 44 margin: 0 text: #(crate::i18n::tr("Automatic"))}
                        manual := RinxKeyButton {width: Fill height: 44 margin: 0 text: #(crate::i18n::tr("Manual"))}
                    }
                    note := RinxHint {width: Fill flow: Flow.Right{wrap: true}}
                }
            }
            people := View {visible: false width: Fill{max: 640} height: Fit flow: Down spacing: 6
                people_label := SheetCaption {}
                list := SheetGroup {
                    // A list the window doesn't change: one row that opens in place.
                    people_toggle_row := View {visible: false width: Fill height: 48 flow: Overlay
                        people_toggle := SheetRowButton {text: ""}
                        people_toggle_body := View {width: Fill height: Fill flow: Right spacing: 8 padding: Inset{left: 16 right: 16} align: Align{y: 0.5}
                            people_toggle_label := RinxLabel {width: Fill}
                            people_toggle_value := RinxLabel {width: Fit draw_text +: {color: RINX_MUTED}}
                            people_closed := View {width: Fit height: Fit
                                Icon {width: 14 height: 14 icon_walk: Walk{width: 14 height: 14} draw_icon +: {svg: mod.rinx_icons.expand color: RINX_MUTED}}
                            }
                            people_opened := View {visible: false width: Fit height: Fit
                                Icon {width: 14 height: 14 icon_walk: Walk{width: 14 height: 14} draw_icon +: {svg: mod.rinx_icons.collapse color: RINX_MUTED}}
                            }
                        }
                    }
                    add := View {visible: false width: Fill height: Fit flow: Down
                        add_line := SheetLine {}
                        View {width: Fill height: Fit flow: Right spacing: 8 padding: Inset{left: 12 right: 6 top: 6 bottom: 6} align: Align{y: 0.5}
                            add_name := RinxInput {width: Fill height: 44 empty_text: ""}
                            add_button := SheetTextButton {text: #(crate::i18n::tr("Search")) i18n_text: "Search"}
                        }
                        directory := View {visible: false width: Fill height: Fit flow: Down spacing: 2 padding: Inset{bottom: 6}
                            c0 := SheetCandidate {} c1 := SheetCandidate {} c2 := SheetCandidate {}
                            c3 := SheetCandidate {} c4 := SheetCandidate {} c5 := SheetCandidate {}
                            status := RinxHint {width: Fill flow: Flow.Right{wrap: true} padding: Inset{left: 12 right: 12 top: 4 bottom: 2}}
                        }
                        add_error := RinxHint {visible: false width: Fill flow: Flow.Right{wrap: true} padding: Inset{left: 8 right: 8 bottom: 5} draw_text +: {color: RINX_DANGER_FG}}
                        add_hint := RinxHint {visible: false width: Fill flow: Flow.Right{wrap: true} padding: Inset{left: 8 right: 8 bottom: 5}}
                    }
                    p0 := SheetPerson {} p1 := SheetPerson {} p2 := SheetPerson {} p3 := SheetPerson {}
                    p4 := SheetPerson {} p5 := SheetPerson {} p6 := SheetPerson {} p7 := SheetPerson {}
                    more_people := RinxHint {visible: false width: Fill flow: Flow.Right{wrap: true} padding: Inset{left: 8 right: 8 top: 5 bottom: 5}}
                    // A record of this month's list: add people from here, in this window.
                    open_add := View {visible: false width: Fill height: Fit flow: Down
                        SheetLine {}
                        open_add_button := SheetRowButton {text: #(crate::i18n::tr("Add People Who Can Request")) i18n_text: "Add People Who Can Request"}
                    }
                }
                people_note := SheetCaption {}
            }
            // When sharing ends: a row of its own that opens the period choice in place.
            sharing := View {visible: false width: Fill{max: 640} height: Fit flow: Down
                SheetGroup {
                    sharing_row := View {width: Fill height: 48 flow: Overlay
                        sharing_toggle := SheetRowButton {text: ""}
                        sharing_body := View {width: Fill height: Fill flow: Right spacing: 8 padding: Inset{left: 16 right: 16} align: Align{y: 0.5}
                            sharing_label := RinxLabel {width: Fill text: #(crate::i18n::tr("Shared until")) i18n_text: "Shared until"}
                            sharing_value := RinxLabel {width: Fit draw_text +: {color: RINX_MUTED}}
                            sharing_closed := View {width: Fit height: Fit
                                Icon {width: 14 height: 14 icon_walk: Walk{width: 14 height: 14} draw_icon +: {svg: mod.rinx_icons.expand color: RINX_MUTED}}
                            }
                            sharing_opened := View {visible: false width: Fit height: Fit
                                Icon {width: 14 height: 14 icon_walk: Walk{width: 14 height: 14} draw_icon +: {svg: mod.rinx_icons.collapse color: RINX_MUTED}}
                            }
                        }
                    }
                    // With large text the time wraps on its own lines under the row's name.
                    sharing_value_below := RinxLabel {visible: false width: Fill flow: Flow.Right{wrap: true} padding: Inset{left: 8 right: 8 bottom: 6} draw_text +: {color: RINX_MUTED}}
                    // The chosen period shows selected, in the tint of a selected segment.
                    period := View {visible: false width: Fill height: Fit flow: Down spacing: 8 padding: Inset{left: 16 right: 16 top: 0 bottom: 12}
                        SheetLine {margin: 0}
                        expiry_presets := View {width: Fill height: Fit flow: Right spacing: 8 padding: Inset{top: 4}
                            day := RinxKeyButton {width: Fill height: 44 margin: 0 text: #(crate::i18n::tr("1 day")) i18n_text: "1 day"}
                            day_on := SheetPresetOn {text: #(crate::i18n::tr("1 day")) i18n_text: "1 day"}
                            week := RinxKeyButton {width: Fill height: 44 margin: 0 text: #(crate::i18n::tr("7 days")) i18n_text: "7 days"}
                            week_on := SheetPresetOn {text: #(crate::i18n::tr("7 days")) i18n_text: "7 days"}
                            month := RinxKeyButton {width: Fill height: 44 margin: 0 text: #(crate::i18n::tr("Month end")) i18n_text: "Month end"}
                            month_on := SheetPresetOn {text: #(crate::i18n::tr("Month end")) i18n_text: "Month end"}
                        }
                        expiry_note := RinxHint {width: Fill flow: Flow.Right{wrap: true}}
                    }
                }
            }
            // Recovery steps for a saved record, as plain grouped rows.
            actions := SheetGroup {visible: false width: Fill{max: 640}
                recover := SheetRowButton {text: #(crate::i18n::tr("Check Again")) i18n_text: "Check Again"}
                actions_line := SheetLine {}
                cancel_intent := SheetRowButton {text: #(crate::i18n::tr("Discard This Publish…")) i18n_text: "Discard This Publish…"
                    draw_text +: {color: RINX_DANGER_FG color_hover: RINX_DANGER_FG color_down: RINX_DANGER_FG color_focus: RINX_DANGER_FG}}
            }
            // Technical details live behind one row of their own.
            more := SheetGroup {visible: false width: Fill{max: 640}
                more_row := View {width: Fill height: 48 flow: Overlay
                    more_toggle := SheetRowButton {text: ""}
                    more_body := View {width: Fill height: Fill flow: Right spacing: 8 padding: Inset{left: 16 right: 16} align: Align{y: 0.5}
                        more_label := RinxLabel {width: Fill draw_text +: {color: RINX_ACCENT}}
                        more_closed := View {width: Fit height: Fit
                            Icon {width: 14 height: 14 icon_walk: Walk{width: 14 height: 14} draw_icon +: {svg: mod.rinx_icons.expand color: RINX_MUTED}}
                        }
                        more_opened := View {visible: false width: Fit height: Fit
                            Icon {width: 14 height: 14 icon_walk: Walk{width: 14 height: 14} draw_icon +: {svg: mod.rinx_icons.collapse color: RINX_MUTED}}
                        }
                    }
                }
                details := View {visible: false width: Fill height: Fit flow: Down spacing: 6 padding: Inset{left: 16 right: 16 top: 0 bottom: 14}
                    SheetLine {margin: 0}
                    details_label := RinxHint {width: Fill padding: Inset{top: 6} text: #(crate::i18n::tr("For your server administrator")) i18n_text: "For your server administrator"}
                    copy := RinxHint {width: Fill flow: Flow.Right{wrap: true}}
                }
            }
        }
        // One secondary and one primary action side by side, full width.
        buttons := View {width: Fill{max: 640} height: Fit flow: Right spacing: 12 padding: Inset{right: 14}
            cancel := RinxButton {width: Fill height: 50 margin: 0 grab_key_focus: false text: #(crate::i18n::tr("Cancel")) i18n_text: "Cancel" draw_bg +: {border_radius: 12.0}}
            primary := RinxPrimaryButton {width: Fill height: 50 margin: 0 grab_key_focus: false text: #(crate::i18n::tr("Publish")) i18n_text: "Publish" draw_bg +: {border_radius: 12.0}}
        }
    }
    let ImportCard = RoundedView {
        width: Fill height: Fit flow: Down padding: 14 spacing: 10 show_bg: true
        draw_bg +: {color: RINX_SURFACE border_color: RINX_BORDER border_size: 1 border_radius: RINX_RADIUS_MD}
    }
    let ImportHeading = RinxLabel {width: Fill flow: Flow.Right{wrap: true}
        draw_text.text_style: theme.font_bold{font_size: (13 * mod.widgets.RINX_TEXT_SCALE)}}
    let ImportHint = RinxHint {width: Fill flow: Flow.Right{wrap: true}}
    let ImportInput = RinxInput {width: Fill height: mod.widgets.RINX_CONTROL_HEIGHT}
    let ImportSegments = RoundedView {
        width: Fill height: Fit flow: Right spacing: 3 padding: 3 show_bg: true
        draw_bg +: {color: RINX_SURFACE border_color: RINX_BORDER border_size: 1 border_radius: RINX_RADIUS_MD}
    }
    let ImportSegment = RinxButton {width: Fill padding: 2 margin: 0
        draw_bg +: {border_size: 0}
        draw_text +: {text_style: theme.font_bold{font_size: (11 * mod.widgets.RINX_TEXT_SCALE)}}
    }
    mod.widgets.MiniAppsPanel = #(MiniAppsPanel::register_widget(vm)) {
        modal_host: false
        width: Fill height: Fill flow: Overlay padding: 0
        show_bg: true
        draw_bg +: {color: instance(mod.widgets.RINX_PAGE) pixel: fn() {return self.color}}
        panel_chrome := View {
            width: Fill height: Fill flow: Down padding: 0 spacing: 0
            header := SolidView {
                width: Fill height: 44 flow: Right spacing: 8 align: Align{y: 0.5}
                padding: Inset{left: 12 right: 12 top: 6 bottom: 6}
                draw_bg.color: RINX_SURFACE
                left_slot := View {
                    width: 87 height: 32 flow: Right align: Align{x: 0.0 y: 0.5}
                    back := RinxButton {
                        visible: false
                        width: 34 height: 32 margin: 0 padding: 0 spacing: 0 text: ""
                        align: Align{x: 0.5 y: 0.5}
                        icon_walk: Walk{width: 18 height: 18 margin: 0}
                        draw_bg +: {
                            color: #0000 color_focus: #0000
                            color_hover: RINX_HOVER color_down: RINX_PRESSED
                            border_size: 0 border_radius: 16.0
                        }
                        draw_icon +: {svg: ICON_CHEVRON_LEFT color: RINX_INK}
                    }
                }
                title := Label {
                    width: Fill height: Fit padding: 0 align: Align{x: 0.5 y: 0.5}
                    max_lines: 1 text_overflow: Ellipsis
                    text: #(crate::i18n::tr("Mini apps")) i18n_text: "Mini apps"
                    draw_text +: {
                        color: RINX_INK
                        text_style: theme.font_bold{font_size: (16 * mod.widgets.RINX_TEXT_SCALE)}
                    }
                }
                capsule := MiniAppCapsule {}
            }
            header_line := SolidView {width: Fill height: 1 draw_bg.color: RINX_BORDER_SUBTLE}
            panel_stack := View {width: Fill height: Fill flow: Down spacing: 0 padding: 0
            hub_loading := View {
                visible: false width: Fill height: Fill flow: Down spacing: 12 padding: 0
                align: Align{x: 0.5 y: 0.45}
                View {
                    width: 84 height: 84 flow: Overlay align: Align{x: 0.5 y: 0.5}
                    RoundedView {
                        width: 64 height: 64 flow: Overlay align: Align{x: 0.5 y: 0.5}
                        draw_bg +: {color: RINX_SURFACE border_radius: 16.0}
                        hub_fallback := Icon {icon_walk: Walk{width: 32 height: 32} draw_icon +: {svg: ICON_SQUARES color: RINX_ACCENT}}
                        hub_image := Image {visible: false width: 44 height: 44}
                    }
                    hub_spinner := PacedLoadingSpinner {visible: false width: 84 height: 84 draw_bg +: {color: RINX_ACCENT stroke_width: 2.5}}
                }
                hub_name := RinxLabel {width: Fill align: Align{x: 0.5} max_lines: 1 text_overflow: Ellipsis}
                RinxHint {width: Fit text: #(crate::i18n::tr("Opening…")) i18n_text: "Opening…"}
            }
            builtin_loading := View {
                visible: false width: Fill height: Fill flow: Down spacing: 14
                align: Align{x: 0.5 y: 0.45}
                RoundedView {
                    width: 64 height: 64 flow: Overlay align: Align{x: 0.5 y: 0.5}
                    draw_bg +: {color: RINX_SELECTED border_radius: 32.0}
                    opening_spinner := PacedLoadingSpinner {visible: false width: 56 height: 56 draw_bg +: {color: RINX_ACCENT stroke_width: 2.5}}
                    loading_agent := Icon {icon_walk: Walk{width: 24 height: 24} draw_icon +: {svg: ICON_ROBOT color: RINX_ACCENT}}
                    loading_pulse := Icon {icon_walk: Walk{width: 24 height: 24} draw_icon +: {svg: mod.rinx_icons.gauge color: RINX_ACCENT}}
                }
                RinxLabel {width: Fit text: #(crate::i18n::tr("Loading…")) i18n_text: "Loading…"}
            }
            library := MiniAppLibrary {visible: false}
        catalog := View {width: Fill height: Fill flow: Down spacing: 12
            catalog_title := RinxLabel {text: #(crate::i18n::tr("Built-in apps")) i18n_text: "Built-in apps"}
            catalog_list := PortalList {width: Fill height: Fill
                App := View {width: Fill height: Fit flow: Down padding: Inset{bottom: 8}
                    card := RoundedView {width: Fill height: Fit padding: 16 spacing: 12 flow: Right align: Align{y: 0.5}
                        draw_bg +: {color: RINX_SURFACE border_color: RINX_BORDER border_size: 1 border_radius: RINX_RADIUS_MD}
                        article_icon := View {width: Fit height: Fit
                            Icon {width: 28 height: 28 draw_icon +: {svg: ICON_FILE color: RINX_ACCENT}}
                        }
                        operations_icon := View {visible: false width: Fit height: Fit
                            Icon {width: 28 height: 28 draw_icon +: {svg: ICON_SQUARES color: RINX_ACCENT}}
                        }
                        pulse_icon := View {visible: false width: Fit height: Fit
                            Icon {width: 28 height: 28 icon_walk: Walk{width: 28 height: 28} draw_icon +: {svg: crate_resource("self://resources/icons/gauge.svg") color: RINX_ACCENT}}
                        }
                        copy := View {width: Fill height: Fit flow: Down spacing: 4
                            name := RinxLabel {width: Fill max_lines: 1 text_overflow: Ellipsis draw_text.text_style: theme.font_bold{font_size: (13 * mod.widgets.RINX_TEXT_SCALE)}}
                            subtitle := RinxHint {width: Fill flow: Flow.Right{wrap: true} max_lines: 2 text_overflow: Ellipsis text: ""}
                        }
                        launch := RinxPrimaryButton {text: #(crate::i18n::tr("Open")) i18n_text: "Open"}
                    }
                }
                SectionHeader := View {width: Fill height: Fit padding: Inset{top: 8 bottom: 4}
                    title := RinxLabel {text: #(crate::i18n::tr("Imported apps")) i18n_text: "Imported apps"}
                }
                ImportedApp := RoundedView {width: Fill height: Fit margin: Inset{bottom: 8} padding: 14 spacing: 10 flow: Down
                    draw_bg +: {color: RINX_SURFACE border_color: RINX_BORDER border_size: 1 border_radius: RINX_RADIUS_MD}
                    top := View {width: Fill height: Fit flow: Right spacing: 12 align: Align{y: 0.5}
                        Icon {width: 24 height: 24 draw_icon +: {svg: ICON_SQUARES color: RINX_ACCENT}}
                        copy := View {width: Fill height: Fit flow: Down spacing: 4
                            name := RinxLabel {width: Fill max_lines: 1 text_overflow: Ellipsis draw_text.text_style: theme.font_bold{font_size: (13 * mod.widgets.RINX_TEXT_SCALE)}}
                            subtitle := RinxHint {width: Fill max_lines: 1 text_overflow: Ellipsis text: ""}
                        }
                    }
                    actions := View {width: Fill height: Fit flow: Right spacing: 8
                        launch := RinxPrimaryButton {text: #(crate::i18n::tr("Open")) i18n_text: "Open"}
                        configure := RinxButton {text: #(crate::i18n::tr("Configure")) i18n_text: "Configure"}
                        remove := RinxButton {text: #(crate::i18n::tr("Remove")) i18n_text: "Remove"}
                    }
                }
            }
            browse_hub := RinxButton {width: Fill text: "App Hub"}
            import_app := RinxButton {width: Fill text: #(crate::i18n::tr("Import an app")) i18n_text: "Import an app"}
        }
        import_form := View {visible: false width: Fill height: Fill flow: Down spacing: 12
            import_title := RinxPageTitle {width: Fill}
            import_tabs := ImportSegments {
                local_tab := ImportSegment {text: #(crate::i18n::tr("Local import")) i18n_text: "Local import"}
                ai_tab := ImportSegment {text: #(crate::i18n::tr("AI service")) i18n_text: "AI service"}
            }
            import_scroll := ScrollYView {width: Fill height: Fill flow: Down spacing: 12 padding: Inset{right: 4 bottom: 12}
                local_page := View {width: Fill height: Fit flow: Down spacing: 12
                    bundle_path := ImportCard {
                        ImportHeading {text: #(crate::i18n::tr("1. Choose mini-app folder")) i18n_text: "1. Choose mini-app folder"}
                        ImportHint {text: #(crate::i18n::tr("Select a local folder containing manifest.json and main.splash (or page.card).")) i18n_text: "Select a local folder containing manifest.json and main.splash (or page.card)."}
                        View {width: Fill height: Fit flow: Right spacing: 8 align: Align{y: 0.5}
                            path := ImportInput {empty_text: #(crate::i18n::tr("Local mini-app folder path")) i18n_empty_text: "Local mini-app folder path"}
                            browse_folder := RinxButton {text: #(crate::i18n::tr("Choose folder…")) i18n_text: "Choose folder…"}
                        }
                        buttons := View {width: Fill height: Fit
                            review := RinxButton {width: Fill text: #(crate::i18n::tr("Inspect folder")) i18n_text: "Inspect folder"}
                        }
                        import_placeholder := ImportHint {text: #(crate::i18n::tr("Choose a folder to see the app, its permissions and how to run it.")) i18n_text: "Choose a folder to see the app, its permissions and how to run it."}
                        import_feedback := ImportHint {visible: false draw_text +: {color: RINX_INK}}
                    }
                    permissions_card := ImportCard {visible: false
                        ImportHeading {text: #(crate::i18n::tr("2. Review permissions & run")) i18n_text: "2. Review permissions & run"}
                        View {width: Fill height: Fit flow: Right spacing: 10 align: Align{y: 0.5}
                            RoundedView {width: 44 height: 44 align: Align{x: 0.5 y: 0.5}
                                draw_bg +: {color: RINX_SELECTED border_radius: RINX_RADIUS_MD}
                                Icon {icon_walk: Walk{width: 24 height: 24} draw_icon +: {svg: ICON_SQUARES color: RINX_ACCENT}}
                            }
                            View {width: Fill height: Fit flow: Down spacing: 3
                                import_name := ImportHeading {}
                                import_id := ImportHint {}
                            }
                        }
                        SheetLine {margin: 0}
                        ImportHeading {text: #(crate::i18n::tr("Requested permissions")) i18n_text: "Requested permissions"}
                        import_permissions := RinxLabel {width: Fill flow: Flow.Right{wrap: true}}
                        no_room_needed := ImportHint {text: #(crate::i18n::tr("This app does not need access to any chat rooms.")) i18n_text: "This app does not need access to any chat rooms."}
                        room_access := View {visible: false width: Fill height: Fit flow: Down spacing: 8
                            ImportHeading {text: #(crate::i18n::tr("Room or space access")) i18n_text: "Room or space access"}
                            room_picker := DropDown {width: Fill labels: ["No room access"] popup_menu +: {width: 280}}
                            room_hint := ImportHint {}
                            manual_room_toggle := RinxButton {width: Fill text: #(crate::i18n::tr("Enter a room ID manually")) i18n_text: "Enter a room ID manually"}
                            manual_room := View {visible: false width: Fill height: Fit
                                room := ImportInput {empty_text: #(crate::i18n::tr("Room ID (e.g. !room:example.org)")) i18n_empty_text: "Room ID (e.g. !room:example.org)"}
                            }
                        }
                        ai_invite := View {visible: false width: Fill height: Fit flow: Down spacing: 8
                            ImportHint {text: #(crate::i18n::tr("This app uses Octos. AI features are unavailable while the service is off.")) i18n_text: "This app uses Octos. AI features are unavailable while the service is off."}
                            setup_ai := RinxButton {width: Fill text: #(crate::i18n::tr("Set up AI service")) i18n_text: "Set up AI service"}
                        }
                        ImportHint {text: #(crate::i18n::tr("Only run apps you trust. These permissions apply until you close the app.")) i18n_text: "Only run apps you trust. These permissions apply until you close the app."}
                        run_feedback := ImportHint {visible: false draw_text +: {color: RINX_INK}}
                        View {width: Fill height: Fit flow: Right spacing: 8
                            reread := RinxButton {text: #(crate::i18n::tr("Read again")) i18n_text: "Read again"}
                            run := RinxPrimaryButton {width: Fill text: #(crate::i18n::tr("Import & run")) i18n_text: "Import & run"}
                        }
                    }
                    saved_card := ImportCard {visible: false
                        ImportHeading {text: #(crate::i18n::tr("Imported local apps")) i18n_text: "Imported local apps"}
                        saved_apps := FlatList {
                            width: Fill height: Fit flow: Down spacing: 12
                            scroll_bars: ScrollBars {show_scroll_x: false show_scroll_y: false}
                            Entry := View {width: Fill height: Fit flow: Down spacing: 6
                                SheetLine {margin: 0}
                                saved_name := ImportHeading {}
                                saved_meta := ImportHint {}
                                saved_path := ImportHint {}
                                View {width: Fill height: Fit flow: Flow.Right{wrap: true} spacing: 6
                                    saved_open := RinxPrimaryButton {text: #(crate::i18n::tr("Open")) i18n_text: "Open"}
                                    saved_configure := RinxButton {text: #(crate::i18n::tr("Reconfigure")) i18n_text: "Reconfigure"}
                                    saved_remove := RinxButton {text: #(crate::i18n::tr("Remove")) i18n_text: "Remove"}
                                }
                            }
                        }
                    }
                }
                core := View {visible: false width: Fill height: Fit flow: Down spacing: 12
                    ImportCard {
                        ImportHeading {text: #(crate::i18n::tr("Mini-app AI service (Octos)")) i18n_text: "Mini-app AI service (Octos)"}
                        ImportHint {text: #(crate::i18n::tr("Provides AI chat and reasoning for apps that declare octos.* capabilities. Other mini apps and the built-in Agent workspace need no setup here.")) i18n_text: "Provides AI chat and reasoning for apps that declare octos.* capabilities. Other mini apps and the built-in Agent workspace need no setup here."}
                        assistant_status := RinxLabel {width: Fill flow: Flow.Right{wrap: true}}
                    }
                    ImportCard {
                        ImportHeading {text: #(crate::i18n::tr("Service mode")) i18n_text: "Service mode"}
                        ImportSegments {
                            mode_off := ImportSegment {text: #(crate::i18n::tr("Off")) i18n_text: "Off"}
                            mode_local := ImportSegment {text: #(crate::i18n::tr("Local model")) i18n_text: "Local model"}
                            mode_remote := ImportSegment {text: #(crate::i18n::tr("Octos server")) i18n_text: "Octos server"}
                        }
                        ai_unavailable := ImportHint {visible: false}
                        local_fields := View {width: Fill height: Fit flow: Down spacing: 8
                            ImportHint {text: #(crate::i18n::tr("Use your saved provider or enter a provider and model below.")) i18n_text: "Use your saved provider or enter a provider and model below."}
                            RinxLabel {text: #(crate::i18n::tr("Model provider")) i18n_text: "Model provider"}
                            local_family := ImportInput {empty_text: #(crate::i18n::tr("e.g. deepseek")) i18n_empty_text: "e.g. deepseek"}
                            RinxLabel {text: #(crate::i18n::tr("Model")) i18n_text: "Model"}
                            local_model := ImportInput {empty_text: #(crate::i18n::tr("Model name")) i18n_empty_text: "Model name"}
                            RinxLabel {text: #(crate::i18n::tr("Base URL (optional)")) i18n_text: "Base URL (optional)"}
                            local_base_url := ImportInput {empty_text: #(crate::i18n::tr("Use provider default")) i18n_empty_text: "Use provider default"}
                            RinxLabel {text: #(crate::i18n::tr("API key")) i18n_text: "API key"}
                            local_key := ImportInput {is_password: true empty_text: #(crate::i18n::tr("Provider API key")) i18n_empty_text: "Provider API key"}
                        }
                        local_buttons := View {width: Fill height: Fit flow: Down spacing: 8
                            use_local := RinxPrimaryButton {width: Fill text: #(crate::i18n::tr("Use this device")) i18n_text: "Use this device"}
                            off_hint := ImportHint {text: #(crate::i18n::tr("Turning this off disables Octos features for all mini apps.")) i18n_text: "Turning this off disables Octos features for all mini apps."}
                            turn_off := RinxButton {width: Fill text: #(crate::i18n::tr("Turn off AI service")) i18n_text: "Turn off AI service"}
                        }
                        remote_fields := View {width: Fill height: Fit flow: Down spacing: 8
                            RinxLabel {text: #(crate::i18n::tr("Octos server URL")) i18n_text: "Octos server URL"}
                            endpoint := ImportInput {empty_text: #(crate::i18n::tr("wss://example.org")) i18n_empty_text: "wss://example.org"}
                            RinxLabel {text: #(crate::i18n::tr("Server profile")) i18n_text: "Server profile"}
                            profile := ImportInput {empty_text: #(crate::i18n::tr("Profile name")) i18n_empty_text: "Profile name"}
                            RinxLabel {text: #(crate::i18n::tr("Access token")) i18n_text: "Access token"}
                            token := ImportInput {is_password: true empty_text: #(crate::i18n::tr("Enter server access token")) i18n_empty_text: "Enter server access token"}
                            ImportHint {text: #(crate::i18n::tr("The token is kept in memory. Enter it again after restarting.")) i18n_text: "The token is kept in memory. Enter it again after restarting."}
                            connect := RinxPrimaryButton {width: Fill text: #(crate::i18n::tr("Connect to Octos")) i18n_text: "Connect to Octos"}
                        }
                        ai_feedback := ImportHint {visible: false draw_text +: {color: RINX_INK}}
                    }
                }
            }
        }
        about_view := ScrollYView {
            visible: false width: Fill height: Fill flow: Down spacing: 14
            RinxPageTitle {width: Fill text: #(crate::i18n::tr("About & permissions")) i18n_text: "About & permissions"}
            about_details := RinxLabel {width: Fill flow: Flow.Right{wrap: true}}
            manage_app := RinxButton {width: Fill text: #(crate::i18n::tr("Manage or uninstall in App Hub")) i18n_text: "Manage or uninstall in App Hub"}
            manage_confirmation := View {
                visible: false width: Fill height: Fit flow: Down spacing: 8
                RinxHint {width: Fill flow: Flow.Right{wrap: true}
                    text: #(crate::i18n::tr("Leaving will close this app. Unsaved changes may be lost."))
                    i18n_text: "Leaving will close this app. Unsaved changes may be lost."}
                View {width: Fill height: Fit flow: Right spacing: 8
                    stay := RinxButton {text: #(crate::i18n::tr("Cancel")) i18n_text: "Cancel"}
                    leave := RinxPrimaryButton {text: #(crate::i18n::tr("Close and manage")) i18n_text: "Close and manage"}
                }
            }
        }
        hagency_review := View {visible: false width: Fill height: Fill flow: Down spacing: 12
            recovery_scroll := ScrollYView {width: Fill height: Fill flow: Down spacing: 12
                failure_title := RinxPageTitle {width: Fill}
                account := RinxHint {width: Fill flow: Flow.Right{wrap: true}}
                reason := RinxLabel {width: Fill flow: Flow.Right{wrap: true} text: ""}
            }
            buttons := View {width: Fill height: Fit flow: Right spacing: 12
                hagency_cancel := RinxButton {text: #(crate::i18n::tr("Back")) i18n_text: "Back"}
                hagency_run := RinxPrimaryButton {text: #(crate::i18n::tr("Retry")) i18n_text: "Retry"}
            }
        }
        notice := RinxLabel {visible: false width: Fill height: Fit flow: Flow.Right{wrap: true} text: ""}
        approval := View {visible: false width: Fill height: Fit flow: Down spacing: 8
            details := RinxLabel {width: Fill flow: Flow.Right{wrap: true}}
            buttons := View {width: Fill height: Fit spacing: 8
                allow := RinxButton {text: "Allow once"}
                deny := RinxButton {text: "Deny"}
            }
        }
        account_confirmation := View {visible: false width: Fill height: Fill flow: Down spacing: 16
            sheet_scroll := ScrollYView {width: Fill height: Fill flow: Down spacing: 16
                title := RinxPageTitle {width: Fill text: ""}
                RinxLabel {width: Fill flow: Flow.Right{wrap: true} text: #(crate::i18n::tr("Continue with this Matrix account")) i18n_text: "Continue with this Matrix account"}
                account := RinxLabel {width: Fill flow: Flow.Right{wrap: true}}
                hint := RinxHint {width: Fill flow: Flow.Right{wrap: true} text: ""}
            }
            buttons := View {width: Fill height: Fit flow: Flow.Right{wrap: true} spacing: 12
                cancel := RinxButton {text: #(crate::i18n::tr("Cancel")) i18n_text: "Cancel"}
                confirm := RinxPrimaryButton {text: ""}
            }
        }
        provider_confirmation := View {visible: false width: Fill height: Fill flow: Down spacing: 16
            sheet_scroll := ScrollYView {width: Fill height: Fill flow: Down spacing: 20
                heading := View {width: Fill height: Fit flow: Right spacing: 12 align: Align{y: 0.5}
                    Icon {width: 24 height: 24 draw_icon +: {svg: ICON_SHIELD color: RINX_ACCENT}}
                    title := RinxPageTitle {width: Fill flow: Flow.Right{wrap: true}}
                }
                identity := RoundedView {width: Fill height: Fit padding: 16 flow: Down spacing: 8
                    draw_bg +: {color: RINX_SURFACE border_color: RINX_BORDER border_size: 1 border_radius: RINX_RADIUS_MD}
                    runtime := RinxLabel {width: Fill flow: Flow.Right{wrap: true}}
                    account := RinxHint {width: Fill flow: Flow.Right{wrap: true}}
                }
                explanation := RinxLabel {width: Fill flow: Flow.Right{wrap: true}}
                warning := RinxHint {width: Fill flow: Flow.Right{wrap: true}}
                personal := View {visible: false width: Fill height: Fit flow: Down spacing: 12
                    rules := View {width: Fill height: Fit flow: Down spacing: 8
                        RinxLabel {width: Fill text: #(crate::i18n::tr("Allowed tools · one exact tool name per line")) i18n_text: "Allowed tools · one exact tool name per line"}
                        tools := RinxInput {width: Fill height: 140 is_multiline: true}
                        RinxLabel {width: Fill text: #(crate::i18n::tr("Allowed directories")) i18n_text: "Allowed directories"}
                        directories := DropDown {width: Fill labels: [""]}
                        remove_directory := RinxButton {text: #(crate::i18n::tr("Remove selected directory")) i18n_text: "Remove selected directory"}
                    }
                    workspace := View {width: Fill height: Fit flow: Down spacing: 8
                        restore := RinxButton {text: #(crate::i18n::tr("Restore workspace choice from the mini app")) i18n_text: "Restore workspace choice from the mini app"}
                    }
                    choose_directory := RinxButton {text: #(crate::i18n::tr("Choose a directory…")) i18n_text: "Choose a directory…"}
                }
            }
            buttons := View {width: Fill height: Fit spacing: 12
                cancel := RinxButton {text: #(crate::i18n::tr("Cancel")) i18n_text: "Cancel"}
                connect := RinxPrimaryButton {}
            }
        }
        adoption_confirmation := View {visible: false width: Fill height: Fill flow: Down spacing: 16
            sheet_scroll := ScrollYView {width: Fill height: Fill flow: Down spacing: 16
                heading := View {width: Fill height: Fit flow: Right spacing: 12 align: Align{y: 0.5}
                    Icon {width: 24 height: 24 draw_icon +: {svg: ICON_SHIELD color: RINX_ACCENT}}
                    title := RinxPageTitle {width: Fill text: #(crate::i18n::tr("Review device setup")) i18n_text: "Review device setup"}
                }
                owner := RinxLabel {width: Fill flow: Flow.Right{wrap: true}}
                status := RinxLabel {width: Fill flow: Flow.Right{wrap: true}}
                details := RoundedView {width: Fill height: Fit flow: Down padding: 16
                    draw_bg +: {color: RINX_SURFACE border_color: RINX_BORDER border_size: 1 border_radius: RINX_RADIUS_MD}
                    copy := RinxLabel {width: Fill flow: Flow.Right{wrap: true}}
                }
            }
            buttons := View {width: Fill height: Fit flow: Flow.Right{wrap: true} spacing: 12
                cancel := RinxButton {text: #(crate::i18n::tr("Close review")) i18n_text: "Close review"}
                primary := RinxPrimaryButton {text: #(crate::i18n::tr("Set up this device")) i18n_text: "Set up this device"}
                recover := RinxButton {text: #(crate::i18n::tr("Recover original")) i18n_text: "Recover original"}
            }
        }
        execution_confirmation := View {visible: false width: Fill height: Fill flow: Down spacing: 16
            sheet_scroll := ScrollYView {width: Fill height: Fill flow: Down spacing: 16
                RinxPageTitle {width: Fill text: #(crate::i18n::tr("Start approved agent")) i18n_text: "Start approved agent"}
                owner := RinxLabel {width: Fill flow: Flow.Right{wrap: true}}
                status := RinxHint {width: Fill flow: Flow.Right{wrap: true}}
                details := RoundedView {width: Fill height: Fit flow: Down padding: 16
                    draw_bg +: {color: RINX_SURFACE border_color: RINX_BORDER border_size: 1 border_radius: RINX_RADIUS_MD}
                    copy := RinxLabel {width: Fill flow: Flow.Right{wrap: true}}
                }
                toggle_details := RinxButton {visible:false text: #(crate::i18n::tr("Show request details")) i18n_text: "Show request details"}
                technical := RinxHint {visible:false width: Fill flow: Flow.Right{wrap:true}}
            }
            buttons := View {width: Fill height: Fit flow: Flow.Right{wrap: true} spacing: 12
                cancel := RinxButton {text: #(crate::i18n::tr("Close review")) i18n_text: "Close review"}
                primary := RinxPrimaryButton {text: #(crate::i18n::tr("Start process")) i18n_text: "Start process"}
                recover := RinxButton {text: #(crate::i18n::tr("Resume saved start")) i18n_text: "Resume saved start"}
            }
        }
        grant_confirmation := NativeSheet {}
        // The monthly-maximum amendment uses the same sheet; its fields stay hidden.
        ceiling_confirmation := NativeSheet {}
        project_room_picker := View {visible: false width: Fill height: Fill flow: Down spacing: 12
            RinxPageTitle {text: "Choose a project room"}
            RinxHint {width: Fill flow: Flow.Right{wrap: true} text: "Choose a private, unencrypted room you created. Submitting the project will invite its Hagency representative. Rinx shares only your selected room with Palpo."}
            rooms := DropDown {width: Fill labels: ["Choose a room"] popup_menu +: {width: 280}}
            selected_room := RinxHint {width: Fill flow: Flow.Right{wrap: true} text: ""}
            use_room := RinxPrimaryButton {text: "Use this room"}
            cancel_room := RinxButton {text: "Cancel"}
        }
        app_content := View {visible: false width: Fill height: Fill padding: 0 spacing: 0
            card := Splash {width: Fill height: Fill}
        }
            }
        }
        more_sheet := View {
            visible: false width: Fill height: Fill flow: Down spacing: 0 padding: 0 align: Align{x: 0.5}
            show_bg: true
            draw_bg +: {color: #00000066}
            more_backdrop := RinxButton {
                width: Fill height: Fill margin: 0 padding: 0 text: ""
                draw_bg +: {
                    color: #0000 color_focus: #0000
                    color_hover: #0000 color_down: #0000
                    border_size: 0 border_radius: 0
                }
            }
            more_card := View {
                width: Fill{max: 520} height: Fit flow: Down spacing: 0 padding: 0
                show_bg: true
                draw_bg +: {
                    sheet_color: instance(mod.widgets.RINX_PAGE)
                    pixel: fn() {
                        let sdf = Sdf2d.viewport(self.pos * self.rect_size)
                        let r = 20.0
                        sdf.box(0.0, 0.0, self.rect_size.x, self.rect_size.y + r, r)
                        sdf.fill(self.sheet_color)
                        return sdf.result
                    }
                }
                more_header := View {
                    width: Fill height: Fit flow: Right spacing: 12
                    padding: Inset{left: 20 right: 20 top: 18 bottom: 14}
                    align: Align{y: 0.5}
                    RoundedView {
                        width: 40 height: 40 flow: Overlay align: Align{x: 0.5 y: 0.5} show_bg: true
                        draw_bg +: {color: RINX_SURFACE border_radius: 10.0}
                        more_icon_agent := Icon {visible: false width: 22 height: 22 icon_walk: Walk{width: 22 height: 22} draw_icon +: {svg: mod.rinx_icons.hagency color: RINX_ACCENT}}
                        more_icon_pulse := Icon {visible: false width: 22 height: 22 icon_walk: Walk{width: 22 height: 22} draw_icon +: {svg: crate_resource("self://resources/icons/gauge.svg") color: RINX_ACCENT}}
                        more_icon_hub := Icon {visible: false width: 22 height: 22 icon_walk: Walk{width: 22 height: 22} draw_icon +: {svg: ICON_GLOBE color: RINX_ACCENT}}
                        more_icon_default := Icon {width: 22 height: 22 icon_walk: Walk{width: 22 height: 22} draw_icon +: {svg: ICON_SQUARES color: RINX_ACCENT}}
                    }
                    View {
                        width: Fill height: Fit flow: Down spacing: 2
                        more_app_name := RinxLabel {
                            width: Fill max_lines: 1 text_overflow: Ellipsis
                            draw_text +: {text_style: theme.font_bold{font_size: (15 * mod.widgets.RINX_TEXT_SCALE)}}
                        }
                        more_app_subtitle := RinxHint {
                            width: Fill max_lines: 1 text_overflow: Ellipsis text: ""
                        }
                    }
                }
                SolidView {
                    width: Fill height: 1 margin: Inset{left: 20 right: 20}
                    draw_bg.color: RINX_BORDER
                }
                more_grid := View {
                    width: Fill height: Fit flow: Right spacing: 8
                    padding: Inset{left: 16 right: 16 top: 18 bottom: 20}
                    more_reload_tile := View {
                        width: Fill height: Fit flow: Down spacing: 8 align: Align{x: 0.5}
                        more_reload := MiniAppSheetTileButton {
                            draw_icon +: {svg: crate_resource("self://resources/icons/refresh.svg")}
                        }
                        more_reload_label := Label {
                            width: Fill height: Fit padding: 0 align: Align{x: 0.5}
                            flow: Flow.Right{wrap: true} max_lines: 2
                            text: #(crate::i18n::tr("Reload mini app")) i18n_text: "Reload mini app"
                            draw_text +: {color: RINX_INK text_style: theme.font_regular{font_size: (11.5 * mod.widgets.RINX_TEXT_SCALE)}}
                        }
                    }
                    more_about_tile := View {visible: false
                        width: Fill height: Fit flow: Down spacing: 8 align: Align{x: 0.5}
                        more_about := MiniAppSheetTileButton {
                            draw_icon +: {svg: ICON_GLOBE}
                        }
                        Label {
                            width: Fill height: Fit padding: 0 align: Align{x: 0.5}
                            flow: Flow.Right{wrap: true} max_lines: 2
                            text: #(crate::i18n::tr("About & permissions")) i18n_text: "About & permissions"
                            draw_text +: {color: RINX_INK text_style: theme.font_regular{font_size: (11.5 * mod.widgets.RINX_TEXT_SCALE)}}
                        }
                    }
                    more_all_apps_tile := View {
                        width: Fill height: Fit flow: Down spacing: 8 align: Align{x: 0.5}
                        more_all_apps := MiniAppSheetTileButton {
                            draw_icon +: {svg: ICON_SQUARES}
                        }
                        Label {
                            width: Fill height: Fit padding: 0 align: Align{x: 0.5}
                            flow: Flow.Right{wrap: true} max_lines: 2
                            text: #(crate::i18n::tr("All mini apps")) i18n_text: "All mini apps"
                            draw_text +: {color: RINX_INK text_style: theme.font_regular{font_size: (11.5 * mod.widgets.RINX_TEXT_SCALE)}}
                        }
                    }
                    more_hub_tile := View {
                        width: Fill height: Fit flow: Down spacing: 8 align: Align{x: 0.5}
                        more_hub := MiniAppSheetTileButton {
                            draw_icon +: {svg: ICON_GLOBE}
                        }
                        Label {
                            width: Fill height: Fit padding: 0 align: Align{x: 0.5}
                            flow: Flow.Right{wrap: true} max_lines: 2
                            text: #(crate::i18n::tr("Open App Hub")) i18n_text: "Open App Hub"
                            draw_text +: {color: RINX_INK text_style: theme.font_regular{font_size: (11.5 * mod.widgets.RINX_TEXT_SCALE)}}
                        }
                    }
                    more_developer_tile := View {
                        width: Fill height: Fit flow: Down spacing: 8 align: Align{x: 0.5}
                        more_developer := MiniAppSheetTileButton {
                            draw_icon +: {svg: crate_resource("self://resources/icons/import.svg")}
                        }
                        Label {
                            width: Fill height: Fit padding: 0 align: Align{x: 0.5}
                            flow: Flow.Right{wrap: true} max_lines: 2
                            text: #(crate::i18n::tr("Import mini app")) i18n_text: "Import mini app"
                            draw_text +: {color: RINX_INK text_style: theme.font_regular{font_size: (11.5 * mod.widgets.RINX_TEXT_SCALE)}}
                        }
                    }
                }
                more_footer := SolidView {
                    width: Fill height: Fit flow: Down
                    padding: Inset{bottom: mod.widgets.SAFE_INSET_PAD_BOTTOM}
                    draw_bg.color: RINX_SURFACE
                    more_cancel := RinxButton {
                        width: Fill height: 52 margin: 0 align: Align{x: 0.5 y: 0.5}
                        draw_bg +: {
                            color: RINX_SURFACE color_focus: RINX_SURFACE
                            color_hover: RINX_HOVER color_down: RINX_PRESSED
                            border_size: 0 border_radius: 0
                        }
                        draw_text +: {text_style: theme.font_regular{font_size: (15 * mod.widgets.RINX_TEXT_SCALE)}}
                        text: #(crate::i18n::tr("Cancel")) i18n_text: "Cancel"
                    }
                }
            }
        }
    }
}
type Provider = Arc<dyn OctosProvider>;
#[derive(Clone, Copy)]
enum HostNavigation {
    Palpo(super::palpo::PalpoNavigation),
    ToolApprovals,
}
impl HostNavigation {
    fn for_service(service: &str) -> Option<Self> {
        if service == crate::host::hagency::tool_approvals::OPEN {
            Some(Self::ToolApprovals)
        } else {
            super::palpo::PalpoNavigation::for_service(service).map(Self::Palpo)
        }
    }
}
struct Pending {
    reply: Option<(usize, u64)>,
    target: Option<String>,
    receiver: Receiver<ServiceEvent>,
    started: Instant,
    turn: bool,
    navigation: Option<HostNavigation>,
}
// All native consent flows enqueue through this adapter, including those
// completed asynchronously. Renewing a lease never rebinds existing replies.
#[derive(Default)]
struct PendingQueue {
    origin: Option<Lease>,
    entries: Vec<(Lease, Pending)>,
}
impl PendingQueue {
    fn push(&mut self, request: Pending) {
        if let Some(lease) = &self.origin {
            self.entries.push((lease.clone(), request));
        }
    }
    fn current(origin: &Lease, current: Option<&Lease>, account: &str) -> bool {
        origin.check(account).is_ok() && current.is_some_and(|active|
            active.identity() == origin.identity() && active.check(account).is_ok())
    }
    fn len(&self) -> usize { self.entries.len() }
    fn is_empty(&self) -> bool { self.entries.is_empty() }
}

struct AboutInfo {
    id: String,
    name: String,
    version: String,
    publisher: String,
    repository: String,
    capabilities: Vec<String>,
    hosts: Vec<String>,
    room: Option<String>,
    verified: bool,
    installed: bool,
}

impl AboutInfo {
    fn loading(app: &rinx_miniapp_catalog::App) -> Self {
        let entry = serde_json::from_str::<Value>(&app.consent).unwrap_or_default();
        let manifest = &entry["manifest"];
        Self {
            id: app.id.clone(), name: app.name.clone(), version: app.version.clone(),
            publisher: app.publisher.clone(), repository: app.repository.clone(),
            capabilities: serde_json::from_value(manifest["capabilities"].clone()).unwrap_or_default(),
            hosts: serde_json::from_value(manifest["network"]["hosts"].clone()).unwrap_or_default(),
            room: None, verified: true, installed: app.installed,
        }
    }

    fn details(&self, loading: bool) -> String {
        use crate::i18n::tr;
        let shown = |value: &str| if value.is_empty() { "—".to_owned() } else { value.to_owned() };
        let permissions = if loading { tr("Requested permissions") } else { tr("Granted permissions") };
        let mut lines = vec![
            format!("{}  ·  v{}", self.name, self.version),
            self.id.clone(),
            format!("{}  {}", tr("Publisher"), shown(&self.publisher)),
            format!("{}  {}", tr("Repository"), shown(&self.repository)),
            format!("{}  {}", permissions, shown(&self.capabilities.join(", "))),
            format!("{}  {}", tr("Declared network hosts"), shown(&self.hosts.join(", "))),
        ];
        if self.capabilities.iter().any(|cap| cap == "net") {
            lines.push(tr("Network access is granted by capability. Requests may reach hosts outside this list.").into());
        }
        lines.push(format!("{}  {}", tr("Authorized conversation"), self.room.as_deref().unwrap_or(tr("None"))));
        if self.verified { lines.push(tr("Verified App Hub catalog").into()); }
        lines.join("\n\n")
    }
}

struct Approval {
    id: String,
    message: String,
}
/// What a key does on a native consent sheet.
#[derive(Debug, PartialEq)]
enum ConfirmationKey {
    Cancel,
    Focus(usize),
    /// Swallowed, so it reaches neither the focused button nor the page.
    Ignore,
    Pass,
}
/// `focused` indexes the footer buttons, Cancel first; `typing` is focus in
/// a multi-line field, where Return is a new line. Return and Enter never
/// confirm: the action here registers or changes resources, so it takes an
/// explicit press. On a focused Cancel they cancel.
fn provider_confirmation_key(code: KeyCode, shift: bool, focused: Option<usize>, count: usize, typing: bool) -> ConfirmationKey {
    match code {
        KeyCode::Escape => ConfirmationKey::Cancel,
        KeyCode::Tab if count > 0 => ConfirmationKey::Focus(grant_ui::focus_next(focused, count, shift)),
        KeyCode::ReturnKey | KeyCode::NumpadEnter if typing => ConfirmationKey::Pass,
        KeyCode::ReturnKey | KeyCode::NumpadEnter if focused == Some(0) => ConfirmationKey::Cancel,
        KeyCode::ReturnKey | KeyCode::NumpadEnter => ConfirmationKey::Ignore,
        _ => ConfirmationKey::Pass,
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
enum CatalogRow {
    Builtin(usize),
    ImportedHeader,
    Imported(String),
}
struct ProviderConfirmation {
    consent: resource_enrollment_ui::ProviderReview,
    reply: (usize, u64),
}
#[derive(Default)]
struct EdgeBackTouch {
    uid: Option<u64>,
    start: Vec2d,
    max_dy: f64,
    rejected: bool,
}

impl EdgeBackTouch {
    const EDGE_WIDTH: f64 = 28.0;
    const MIN_SWIPE_X: f64 = 72.0;

    fn update(&mut self, event: &Event, rect: Rect) -> bool {
        let Event::TouchUpdate(e) = event else {
            return false;
        };
        if e.touches.len() > 1 {
            *self = Self::default();
            return false;
        }
        let Some(touch) = e.touches.first() else {
            return false;
        };
        match touch.state {
            makepad_widgets::event::TouchState::Start => {
                let rel_x = touch.abs.x - rect.pos.x;
                let in_y = rect.size.y <= 0.0
                    || (touch.abs.y >= rect.pos.y && touch.abs.y <= rect.pos.y + rect.size.y);
                if in_y && (0.0..=Self::EDGE_WIDTH).contains(&rel_x) {
                    *self = Self {
                        uid: Some(touch.uid),
                        start: touch.abs,
                        max_dy: 0.0,
                        rejected: false,
                    };
                } else {
                    *self = Self::default();
                }
                false
            }
            makepad_widgets::event::TouchState::Move if self.uid == Some(touch.uid) => {
                let dx = touch.abs.x - self.start.x;
                let dy = (touch.abs.y - self.start.y).abs();
                self.max_dy = self.max_dy.max(dy);
                if dx < -10.0 || (self.max_dy > 24.0 && self.max_dy > dx.abs()) {
                    self.rejected = true;
                }
                false
            }
            makepad_widgets::event::TouchState::Stop if self.uid == Some(touch.uid) => {
                let dx = touch.abs.x - self.start.x;
                let dy = (touch.abs.y - self.start.y).abs().max(self.max_dy);
                let triggered = !self.rejected && dx >= Self::MIN_SWIPE_X && dx > dy * 2.0;
                *self = Self::default();
                triggered
            }
            makepad_widgets::event::TouchState::Cancel if self.uid == Some(touch.uid) => {
                *self = Self::default();
                false
            }
            _ => false,
        }
    }
}

#[derive(Script, Widget)]
pub struct MiniAppsPanel {
    #[deref]
    view: View,
    /// True when hosted directly inside a full-screen Modal (e.g. mobile
    /// `octoscript_apps_modal`) without outer `MiniAppsSurface` tab chrome.
    #[live]
    modal_host: bool,
    #[rust]
    tab_hosted: bool,
    #[rust(true)]
    script_visible: bool,
    #[rust]
    last_user_interaction: Option<Instant>,
    #[rust]
    about: Option<AboutInfo>,
    #[rust]
    about_open: bool,
    #[rust]
    confirm_manage: bool,
    #[rust]
    catalog_origin: Option<(String, String, String)>,
    #[rust]
    startup_failed: bool,
    #[rust]
    import_focus: crate::home::mobile::FormFocus,
    #[rust]
    import_ui: import_ui::ImportState,
    #[rust]
    open: bool,
    #[rust]
    showing_catalog: bool,
    /// Rows drawn in the catalog list (built-in apps followed by saved local imports).
    #[rust]
    catalog_rows: Vec<CatalogRow>,
    #[rust]
    imported_apps_owner: Option<String>,
    #[rust]
    imported_apps: Vec<super::local_imports::ImportedApp>,
    #[rust]
    launching_saved_import: Option<String>,
    #[rust]
    direct_agent: bool,
    #[rust]
    showing_hub: bool,
    #[rust]
    return_to_hub: bool,
    #[rust]
    reviewed_room: String,
    #[rust]
    import_rooms: Vec<(String, String)>,
    #[rust]
    review_notice: String,
    /// Last attempted renewal of the built-in panel.
    #[rust]
    renewed: Option<Instant>,
    #[rust]
    package: Option<Package>,
    #[rust]
    opening: Option<builtin_start::BuiltinStart>,
    #[rust]
    hub_start: Option<hub_start::HubStart>,
    #[rust]
    lease: Option<Lease>,
    #[rust]
    parked: Option<ParkedPanel>,
    #[rust]
    parked_reclaim_timer: Timer,
    #[rust]
    pulse_session: super::space_pulse::SessionCache,
    #[rust]
    provider: Option<Provider>,
    #[rust]
    palpo: Option<super::palpo::PalpoHost>,
    #[rust]
    hagency: Option<crate::host::hagency::Host>,
    #[rust]
    palpo_action: Option<String>,
    #[rust]
    owner_approvals: Option<owner_approvals::Pending>,
    #[rust]
    board: Option<super::palpo::ActionsRoomTarget>,
    #[rust]
    octos_unavailable: Option<String>,
    #[rust]
    tag: String,
    #[rust]
    state: InstanceStore,
    #[rust]
    data: Value,
    #[rust]
    pending: PendingQueue,
    #[rust]
    approvals: VecDeque<Approval>,
    #[rust]
    provider_confirmation: Option<ProviderConfirmation>,
    #[rust]
    reauthentication: Option<reauthentication_ui::ReauthenticationPrompt>,
    #[rust]
    grant_confirmation: Option<grant_ui::GrantPrompt>,
    #[rust]
    execution_confirmation: Option<execution_ui::ExecutionPrompt>,
    #[rust]
    adoption_confirmation: Option<adoption_ui::AdoptionPrompt>,
    #[rust]
    project_room_reply: Option<(usize, u64)>,
    #[rust]
    project_rooms: Vec<(String, String)>,
    #[rust]
    assets: Option<AssetServer>,
    #[rust]
    theme_revision: u64,
    #[rust]
    language: Language,
    #[rust]
    restyle_card: bool,
    #[rust]
    retained_script_layout: Option<Layout>,
    #[rust]
    notice_text: String,
    #[rust]
    reply_redraw: NextFrame,
    #[rust]
    confirmation_redraw: NextFrame,
    #[rust]
    people_search_timer: Timer,
    #[rust]
    more_open: bool,
    #[rust]
    header_cache: Option<(String, bool, bool)>,
    #[rust]
    back_swipe: crate::home::back_swipe::BackSwipe,
    #[rust]
    edge_back_touch: EdgeBackTouch,
}
struct ParkedEntry {
    park_id: u64,
    parked_at: Instant,
    ttl: Duration,
}

/// UI-thread LRU + idle-TTL registry bounding how many suspended `ScriptVm`
/// isolates (~64 MB each) may remain parked across all `MiniAppsPanel` hosts.
struct ParkedIsolateRegistry {
    next_id: u64,
    max_parked: usize,
    entries: VecDeque<ParkedEntry>,
}

impl Default for ParkedIsolateRegistry {
    fn default() -> Self {
        Self {
            next_id: 1,
            max_parked: super::sandbox::MAX_PARKED_ISOLATES,
            entries: VecDeque::new(),
        }
    }
}

impl ParkedIsolateRegistry {
    fn sweep_expired(&mut self, now: Instant) -> usize {
        let before = self.entries.len();
        self.entries
            .retain(|entry| now.saturating_duration_since(entry.parked_at) < entry.ttl);
        before - self.entries.len()
    }

    fn register(&mut self, now: Instant, ttl: Duration) -> u64 {
        self.sweep_expired(now);
        let park_id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        self.entries.push_back(ParkedEntry {
            park_id,
            parked_at: now,
            ttl,
        });
        while self.entries.len() > self.max_parked {
            self.entries.pop_front();
        }
        park_id
    }

    fn is_live(&mut self, park_id: u64, now: Instant) -> bool {
        let Some(pos) = self.entries.iter().position(|e| e.park_id == park_id) else {
            return false;
        };
        if now.saturating_duration_since(self.entries[pos].parked_at) >= self.entries[pos].ttl {
            self.entries.remove(pos);
            return false;
        }
        true
    }

    fn unregister(&mut self, park_id: u64) {
        if let Some(pos) = self.entries.iter().position(|e| e.park_id == park_id) {
            self.entries.remove(pos);
        }
    }
}

thread_local! {
    static PARKED_REGISTRY: std::cell::RefCell<ParkedIsolateRegistry> =
        std::cell::RefCell::new(ParkedIsolateRegistry::default());
}

struct ParkedIsolateGuard(u64);
impl Drop for ParkedIsolateGuard {
    fn drop(&mut self) {
        let park_id = self.0;
        let _ = PARKED_REGISTRY.try_with(|reg| reg.borrow_mut().unregister(park_id));
    }
}

// Only the sealed Hagency panel has a single, self-rescheduling 15s refresh
// after connection. Never suspend a busy panel or replay transient timers.
struct ParkedPanel {
    guard: ParkedIsolateGuard,
    parked_at: Instant,
    ttl: Duration,
    old: Lease,
    epoch: u64,
    digest: String,
    theme: u64,
    language: Language,
    reads: Option<crate::host::hagency::SavedReads>,
    refresh: makepad_platform::script::timer::CxScriptTimer,
}
impl ParkedPanel {
    fn suspend(cx: &mut Cx, card: &SplashRef, old: Lease, digest: String) -> Option<Self> {
        Self::suspend_at(
            cx,
            card,
            old,
            digest,
            Instant::now(),
            super::sandbox::PARKED_ISOLATE_IDLE_TTL,
        )
    }
    fn suspend_at(
        cx: &mut Cx,
        card: &SplashRef,
        old: Lease,
        digest: String,
        now: Instant,
        ttl: Duration,
    ) -> Option<Self> {
        let heap = card.isolate_heap_key(cx)?;
        let mut timers = cx.script_data.timers.timers.iter().enumerate()
            .filter(|(_, timer)| timer.callback.heap_key() == heap);
        let (index, timer) = timers.next()?;
        if timer.repeat || timers.next().is_some() || !card.last_errors().is_empty()
            || !take_splash_host_requests_for(&[heap]).is_empty() { return None; }
        old.revoke();
        card.set_host_tag(cx, None);
        card.set_host_caps(cx, Vec::new());
        card.set_host_prompts(cx, false);
        let refresh = cx.script_data.timers.timers.remove(index);
        cx.stop_timer(refresh.timer);
        let park_id = PARKED_REGISTRY.with(|reg| reg.borrow_mut().register(now, ttl));
        Some(Self {
            guard: ParkedIsolateGuard(park_id),
            parked_at: now,
            ttl,
            old, digest, refresh, reads: None, epoch: crate::account_session::epoch(),
            theme: crate::theme::snapshot(cx).revision, language: crate::i18n::language(),
        })
    }
    fn current(&self) -> bool {
        self.current_at(Instant::now())
    }
    fn current_at(&self, now: Instant) -> bool {
        self.epoch == crate::account_session::epoch()
            && !crate::account_session::is_closing()
            && now.saturating_duration_since(self.parked_at) < self.ttl
            && PARKED_REGISTRY.with(|reg| reg.borrow_mut().is_live(self.guard.0, now))
            && self.old.same_session(&self.old)
            && self.language == crate::i18n::language()
    }
    fn resume(self, cx: &mut Cx, card: &SplashRef, lease: &Lease, digest: &str) -> bool {
        self.resume_at(cx, card, lease, digest, Instant::now())
    }
    fn resume_at(
        mut self,
        cx: &mut Cx,
        card: &SplashRef,
        lease: &Lease,
        digest: &str,
        now: Instant,
    ) -> bool {
        let heap = self.refresh.callback.heap_key();
        if !self.current_at(now) || self.theme != crate::theme::snapshot(cx).revision || digest != self.digest || !self.old.same_session(lease)
            || self.old.identity().generation == lease.identity().generation
            || lease.check(&lease.identity().account).is_err()
            || card.isolate_heap_key(cx) != Some(heap)
            || cx.script_data.timers.timers.iter().any(|t| t.callback.heap_key() == heap)
            || !take_splash_host_requests_for(&[heap]).is_empty()
        {
            super::sandbox::release_isolate(card, cx);
            return false;
        }
        self.refresh.timer = cx.start_timeout(15.0);
        cx.script_data.timers.timers.push(self.refresh);
        true
    }
}

impl ScriptHook for MiniAppsPanel {
    fn on_before_apply(&mut self, vm: &mut ScriptVm, apply: &Apply, _scope: &mut Scope, _value: ScriptValue) {
        if self.parked.is_some() && matches!(apply, Apply::Rebake | Apply::ScriptReapply) {
            let cx = vm.cx_mut();
            cx.stop_timer(self.parked_reclaim_timer);
            self.parked_reclaim_timer = Timer::empty();
            self.parked = None;
            let card = self.view.splash(cx, ids!(card));
            super::sandbox::release_isolate(&card, cx);
        }
        // The outer Splash prototype owns its slot size; the running script
        // owns its root layout. A host rebake otherwise applies View's default
        // horizontal flow over that live root without re-evaluating its source.
        self.retained_script_layout = if matches!(apply, Apply::Rebake | Apply::ScriptReapply)
            && self.lease.is_some()
            && self.package.as_ref().is_some_and(|package| package.script)
        {
            self.view.splash(vm.cx_mut(), ids!(card)).borrow().map(|card| card.view.layout)
        } else {
            None
        };
    }
    fn on_after_apply(&mut self, vm: &mut ScriptVm, _apply: &Apply, _scope: &mut Scope, _value: ScriptValue) {
        if let Some(layout) = self.retained_script_layout.take() {
            if let Some(mut card) = self.view.splash(vm.cx_mut(), ids!(card)).borrow_mut() {
                card.view.layout = layout;
            }
        }
        let revision = crate::theme::snapshot_for_vm(vm).revision;
        self.restyle_card |= self.theme_revision != revision && self.lease.is_some()
            && self.package.as_ref().is_some_and(|p| !p.script);
        self.theme_revision = revision;
        self.header_cache = None;
        self.import_ui.invalidate_style();
        if self.open {
            let cx = vm.cx_mut();
            let show_header = self.shows_header();
            self.view.mini_app_library(cx, ids!(library)).set_embedded_header(cx, !self.tab_hosted && !show_header);
            self.view.widget(cx, ids!(library)).set_visible(cx, self.showing_hub);
            self.view.view(cx, ids!(catalog)).set_visible(cx, self.showing_catalog);
            self.view.view(cx, ids!(header)).set_visible(cx, show_header);
            self.sync_more_sheet(cx);
            self.view.view(cx, ids!(about_view)).set_visible(cx, self.about_open);
            if self.about_open {
                self.present_about(cx);
                return;
            }
            if self.hub_start.is_some() {
                self.show_hub_loading(cx);
                return;
            }
            if self.opening.is_some() {
                self.show_opening(cx);
                return;
            }
            let app = !self.showing_hub && !self.showing_catalog;
            self.sync_canvas(cx);
            self.view.view(cx, ids!(project_room_picker)).set_visible(cx, self.project_room_reply.is_some());
            if self.project_room_reply.is_some() {
                let dropdown = self.view.drop_down(cx, ids!(project_room_picker.rooms));
                let selected = dropdown.selected_item();
                let mut labels = vec!["Choose a room".to_owned()];
                labels.extend(self.project_rooms.iter().map(|(name,_)| name.clone()));
                dropdown.set_labels(cx, labels);
                dropdown.set_selected_item(cx, selected);
                self.present_selected_room(cx, selected);
            }
            self.view.view(cx, ids!(import_form)).set_visible(cx, app && self.lease.is_none() && !self.startup_failed && !self.has_native_prompt());
            if !self.is_builtin_panel() { self.sync_import_room_picker(cx); }
            self.notice(cx, &self.notice_text.clone());
            self.present_review_controls(cx);
            let imported = self.package.as_ref().and_then(Package::builtin_id).is_none();
            self.view.view(cx, ids!(bundle_path)).set_visible(cx, imported);
            self.show_approval(cx);
            self.present_provider_confirmation(cx);
            self.present_execution_confirmation(cx);
            self.present_grant_confirmation(cx);
            self.present_adoption_confirmation(cx);
            self.present_reauthentication(cx);
        }
    }
}
impl Drop for MiniAppsPanel {
    fn drop(&mut self) {
        if let Some(host) = self.hagency.take() {host.retire();}
        self.pulse_session = Default::default();
        if let Some(lease) = self.lease.take() {
            lease.revoke();
            if let Some(provider) = self.provider.take() {
                provider.close(lease.identity());
            }
        }
    }
}
impl MiniAppsPanel {
    /// Docked desktop surfaces (`MiniAppsSurface`) supply their own top bar for
    /// `direct_agent` and embedded room boards. A full-screen modal host has no
    /// outer chrome, so it keeps `header` (with its WeChat-style top-right
    /// capsule) visible across all pages, including `App Hub`.
    fn shows_header(&self) -> bool {
        !self.tab_hosted && (self.modal_host || (!self.showing_hub && !self.direct_agent && self.board.is_none()))
    }

    fn has_native_prompt(&self) -> bool {
        self.reauthentication.is_some()
            || self.execution_confirmation.is_some()
            || self.adoption_confirmation.is_some()
            || self.grant_confirmation.is_some()
            || self.provider_confirmation.is_some()
            || self.project_room_reply.is_some()
    }

    fn can_step_back(&self, cx: &Cx) -> bool {
        self.about_open || self.has_native_prompt() || (!self.direct_agent && !self.showing_catalog
            && (!self.tab_hosted || !self.showing_hub
                || self.view.mini_app_library(cx, ids!(library)).selected_title().is_some()))
    }

    fn current_header_title(&self, cx: &Cx) -> String {
        if self.about_open {
            crate::i18n::tr("About & permissions").to_owned()
        } else if self.direct_agent || self.opening_agent() || self.is_builtin_panel() {
            crate::i18n::tr("Agent").to_owned()
        } else if let Some(start) = &self.hub_start {
            start.app.name.clone()
        } else if let Some(start) = &self.opening {
            crate::i18n::tr(&start.app.manifest.name).to_owned()
        } else if self.showing_hub {
            self.view
                .mini_app_library(cx, ids!(library))
                .selected_title()
                .unwrap_or_else(|| crate::i18n::tr("App Hub").to_owned())
        } else if let Some(package) = &self.package {
            crate::i18n::tr(&package.manifest.name).to_owned()
        } else if !self.showing_catalog {
            crate::i18n::tr("Import an app").to_owned()
        } else {
            crate::i18n::tr("Mini apps").to_owned()
        }
    }

    fn sync_more_sheet(&self, cx: &mut Cx) {
        self.view.view(cx, ids!(more_sheet)).set_visible(cx, self.more_open);
        if !self.more_open {
            return;
        }
        let on_import = self.view.widget(cx, ids!(import_form)).visible();
        let title = self.current_header_title(cx);
        let subtitle = if let Some(package) = &self.package {
            format!("v{}", package.manifest.version)
        } else if let Some(start) = &self.hub_start {
            format!("v{}", start.app.version)
        } else if self.direct_agent {
            "Hagency".to_owned()
        } else if self.showing_hub || on_import {
            crate::i18n::tr("Mini apps").to_owned()
        } else {
            crate::i18n::tr("Built-in apps").to_owned()
        };
        let builtin_id = self.opening.as_ref().map(|start| start.app.manifest.id.as_str())
            .or_else(|| self.package.as_ref().and_then(Package::builtin_id));
        let is_agent = self.direct_agent || builtin_id == Some(super::palpo::APP_ID);
        let is_pulse = builtin_id == Some(crate::system_apps::SPACE_PULSE_ID);
        let is_hub = !is_agent && !is_pulse && self.showing_hub;
        self.view.widget(cx, ids!(more_icon_agent)).set_visible(cx, is_agent);
        self.view.widget(cx, ids!(more_icon_pulse)).set_visible(cx, is_pulse);
        self.view.widget(cx, ids!(more_icon_hub)).set_visible(cx, is_hub);
        self.view.widget(cx, ids!(more_icon_default)).set_visible(cx, !is_agent && !is_pulse && !is_hub);
        self.view.label(cx, ids!(more_app_name)).set_text(cx, &title);
        self.view.label(cx, ids!(more_app_subtitle)).set_text(cx, &subtitle);
        let reload_label = if on_import {
            crate::i18n::tr("Refresh list")
        } else if self.package.is_some() || self.opening.is_some() {
            crate::i18n::tr("Reload mini app")
        } else {
            crate::i18n::tr("Refresh list")
        };
        self.view.label(cx, ids!(more_reload_label)).set_text(cx, reload_label);
        self.view.view(cx, ids!(more_about_tile)).set_visible(cx, (self.lease.is_some() || self.hub_start.is_some()) && !self.has_native_prompt() && self.approvals.is_empty() && !self.about_open);
        self.view.view(cx, ids!(more_reload_tile)).set_visible(cx, self.hub_start.is_none() && !self.about_open);
        self.view.view(cx, ids!(more_all_apps_tile)).set_visible(cx, !self.showing_catalog);
        self.view.view(cx, ids!(more_hub_tile)).set_visible(cx, !self.showing_hub);
        self.view.view(cx, ids!(more_developer_tile)).set_visible(cx, !on_import);
    }

    fn open_about(&mut self, cx: &mut Cx) {
        self.set_more_open(cx, false);
        if self.about.is_none() || self.has_native_prompt() || !self.approvals.is_empty() { return; }
        self.about_open = true;
        self.confirm_manage = false;
        self.notify_script_visibility(cx, self.script_visible);
        cx.set_key_focus(Area::Empty);
        self.present_about(cx);
    }

    fn present_about(&mut self, cx: &mut Cx) {
        let Some(info) = &self.about else { return };
        for path in [ids!(app_content), ids!(hub_loading), ids!(hub_spinner), ids!(import_form),
            ids!(hagency_review), ids!(notice), ids!(catalog), ids!(library)] {
            self.view.widget(cx, path).set_visible(cx, false);
        }
        self.view.view(cx, ids!(about_view)).set_visible(cx, true);
        self.view.label(cx, ids!(about_details)).set_text(cx, &info.details(self.hub_start.is_some()));
        self.view.button(cx, ids!(manage_app)).set_visible(cx, info.verified && info.installed && !self.confirm_manage);
        self.view.view(cx, ids!(manage_confirmation)).set_visible(cx, self.confirm_manage);
        self.view.redraw(cx);
    }

    fn about_actions(&mut self, cx: &mut Cx, actions: &Actions) {
        let Some(info) = self.about.as_ref().filter(|info| info.verified && info.installed) else { return };
        if self.confirm_manage && self.view.button(cx, ids!(leave)).clicked(actions) {
            let id = info.id.clone();
            self.show_hub(cx);
            self.view.mini_app_library(cx, ids!(library)).about(cx, &id);
        } else if self.view.button(cx, ids!(manage_app)).clicked(actions)
            || self.view.button(cx, ids!(stay)).clicked(actions)
        {
            self.confirm_manage = !self.confirm_manage;
            self.present_about(cx);
        }
    }

    fn set_more_open(&mut self, cx: &mut Cx, open: bool) {
        self.more_open = open;
        if open { self.last_user_interaction = None; }
        // The native menu owns the next action. Starting the script underneath
        // it would close the menu before a destination could be selected.
        if open && let Some(start) = &mut self.opening {
            start.frame = NextFrame::default();
        }
        self.sync_more_sheet(cx);
        if open {
            cx.hide_text_ime();
        }
        self.view.redraw(cx);
    }

    fn reload_current_surface(&mut self, cx: &mut Cx) {
        if self.opening.is_some() { return; }
        if self.showing_hub {
            self.view.mini_app_library(cx, ids!(library)).refresh(cx);
        } else if self.showing_catalog {
            self.sync_imported_apps(true);
            self.view.redraw(cx);
        } else if self.view.widget(cx, ids!(import_form)).visible() {
            // Refreshing an import preview must never grant permissions or launch it.
            self.sync_imported_apps(true);
            self.refresh_import_rooms(cx);
            self.present_import(cx);
        } else if self.is_builtin_panel() {
            self.stop(cx);
            self.restart_builtin_panel(cx);
        } else if let Some(builtin_id) = self.package.as_ref().and_then(Package::builtin_id) {
            let result = crate::system_apps::apps()
                .iter()
                .position(|app| app.manifest.id == builtin_id)
                .ok_or_else(|| "Unknown built-in app".to_string())
                .and_then(|index| self.open_builtin(cx, index));
            if let Err(error) = result {
                self.notice(cx, &error);
            }
        } else if self.package.is_some() {
            self.stop(cx);
            if let Err(error) = self.run(cx) && !self.startup_failed {
                self.stop(cx);
                self.notice(cx, &error);
                self.present_review_controls(cx);
            }
        } else {
            self.refresh_import_rooms(cx);
            self.show_assistant_status(cx);
            self.view.redraw(cx);
        }
    }

    fn show_catalog(&mut self, cx: &mut Cx) {
        self.set_more_open(cx, false);
        self.direct_agent = false;
        self.header_cache = None;
        self.stop(cx);
        self.package = None;
        self.catalog_origin = None;
        self.palpo_action = None;
        self.review_notice.clear();
        self.reviewed_room.clear();
        self.import_rooms.clear();
        self.publish_to_assistant();
        self.showing_catalog = true;
        self.showing_hub = false;
        self.return_to_hub = false;
        self.sync_imported_apps(true);
        self.view.mini_app_library(cx, ids!(library)).deactivate(cx);
        self.view.widget(cx, ids!(library)).set_visible(cx, false);
        self.view.view(cx, ids!(header)).set_visible(cx, self.shows_header());
        self.view.view(cx, ids!(catalog)).set_visible(cx, true);
        self.view.view(cx, ids!(import_form)).set_visible(cx, false);
        self.view.view(cx, ids!(app_content)).set_visible(cx, false);
        self.notice(cx, "");
    }
    fn show_hub(&mut self, cx: &mut Cx) {
        self.set_more_open(cx, false);
        self.direct_agent = false;
        self.header_cache = None;
        self.stop(cx);
        self.package = None;
        self.catalog_origin = None;
        self.palpo_action = None;
        self.review_notice.clear();
        self.reviewed_room.clear();
        self.import_rooms.clear();
        self.publish_to_assistant();
        self.showing_catalog = false;
        self.showing_hub = true;
        self.return_to_hub = false;
        let show_header = self.shows_header();
        self.view.view(cx, ids!(catalog)).set_visible(cx, false);
        self.view.view(cx, ids!(import_form)).set_visible(cx, false);
        self.view.view(cx, ids!(app_content)).set_visible(cx, false);
        self.view.view(cx, ids!(header)).set_visible(cx, show_header);
        self.view.mini_app_library(cx, ids!(library)).set_embedded_header(cx, !self.tab_hosted && !show_header);
        self.view.widget(cx, ids!(library)).set_visible(cx, true);
        self.view.mini_app_library(cx, ids!(library)).begin(cx);
        self.notice(cx, "");
    }
    // Back closes an outer entry; a native confirmation above it cancels first.
    fn navigate_back(&mut self, cx: &mut Cx) -> bool {
        if self.more_open {
            self.set_more_open(cx, false);
            return false;
        }
        if self.about_open {
            self.about_open = false;
            self.confirm_manage = false;
            self.view.view(cx, ids!(about_view)).set_visible(cx, false);
            if self.hub_start.is_some() {
                self.show_hub_loading(cx);
                self.advance_hub_start(cx);
            } else {
                self.sync_canvas(cx);
                self.notify_script_visibility(cx, self.script_visible);
                self.notice(cx, &self.notice_text.clone());
                self.reply_redraw = cx.new_next_frame();
            }
            self.view.redraw(cx);
            return false;
        }
        if self.reauthentication.is_some(){self.finish_reauthentication(cx,false);return false;}
        if self.execution_confirmation.is_some() {self.close_execution_confirmation(cx);return false;}
        if self.adoption_confirmation.is_some() {self.close_adoption_confirmation(cx);return false;}
        if self.grant_confirmation.is_some() {self.close_grant_confirmation(cx);return false;}
        if self.provider_confirmation.is_some() {
            self.finish_provider_confirmation(cx, false);
            return false;
        }
        if self.project_room_reply.is_some() {
            self.finish_room_picker(cx, false);
            return false;
        }
        if self.direct_agent {
            return true;
        }
        if self.showing_hub {
            if !self.view.mini_app_library(cx, ids!(library)).back_to_list(cx) {
                self.show_catalog(cx);
            }
        } else if self.return_to_hub {
            self.show_hub(cx);
        } else if self.showing_catalog {
            return true;
        } else {
            self.show_catalog(cx);
        }
        false
    }
    fn show_import(&mut self, cx: &mut Cx) {
        self.set_more_open(cx, false);
        self.showing_hub = false;
        self.header_cache = None;
        let show_header = self.shows_header();
        self.view.mini_app_library(cx, ids!(library)).deactivate(cx);
        self.view.widget(cx, ids!(library)).set_visible(cx, false);
        self.view.view(cx, ids!(header)).set_visible(cx, show_header);
        self.showing_catalog = false;
        self.view.view(cx, ids!(catalog)).set_visible(cx, false);
        self.sync_canvas(cx);
        self.view.view(cx, ids!(import_form)).set_visible(cx, self.lease.is_none());
        if self.lease.is_some() { return; }
        self.sync_imported_apps(true);
        self.reset_import(cx);
        self.notice(cx, "");
        let imported = self.package.as_ref().and_then(Package::builtin_id).is_none();
        self.view.view(cx, ids!(bundle_path)).set_visible(cx, imported);
        self.refresh_import_rooms(cx);
        self.present_review_controls(cx);
    }
    fn set_import_rooms(&mut self, cx: &mut Cx, rooms: Vec<(String, String)>) {
        self.import_rooms = rooms;
        self.sync_import_room_picker(cx);
    }
    fn refresh_import_rooms(&mut self, cx: &mut Cx) {
        let rooms = collect_import_rooms();
        self.set_import_rooms(cx, rooms);
    }
    pub(super) fn sync_import_room_picker(&mut self, cx: &mut Cx) {
        let current = self.view.text_input(cx, ids!(import_form.room)).text();
        let current = current.trim();
        let mut labels = vec![crate::i18n::tr("No room access").to_owned()];
        labels.extend(self.import_rooms.iter().map(|(label, _)| label.clone()));
        let selected = if current.is_empty() {
            0
        } else if let Some(index) = self.import_rooms.iter().position(|(_, id)| id == current) {
            index + 1
        } else {
            self.import_ui.manual = true;
            labels.push(format!("{}: {current}", crate::i18n::tr("Custom room ID")));
            labels.len() - 1
        };
        let dropdown = self.view.drop_down(cx, ids!(import_form.room_picker));
        dropdown.set_labels(cx, labels);
        dropdown.set_selected_item(cx, selected);
    }
    fn select_import_room(&mut self, cx: &mut Cx, index: usize) {
        if index == 0 {
            self.view.text_input(cx, ids!(import_form.room)).set_text(cx, "");
            self.sync_import_room_picker(cx);
        } else if let Some((_, room_id)) = self.import_rooms.get(index - 1).cloned() {
            self.view.text_input(cx, ids!(import_form.room)).set_text(cx, &room_id);
            self.sync_import_room_picker(cx);
        }
        self.refresh_review_room(cx);
    }
    fn sync_imported_apps(&mut self, force: bool) {
        let owner = crate::sliding_sync::current_user_id().map(|u| u.to_string());
        if !force && self.imported_apps_owner == owner {
            return;
        }
        self.imported_apps_owner = owner.clone();
        self.imported_apps = owner
            .as_deref()
            .map(super::local_imports::list)
            .unwrap_or_default();
    }
    fn open_imported(&mut self, cx: &mut Cx, id: &str) -> Result<(), String> {
        let account = crate::sliding_sync::current_user_id()
            .ok_or("Log in to Matrix before running a mini app")?
            .to_string();
        let snapshots = crate::app_data_dir().join("miniapps/imports");
        let (entry, package) = super::local_imports::load(&account, id, &snapshots)?;
        self.return_to_hub = false;
        self.reviewed_room = entry.room.clone().unwrap_or_default();
        self.view.text_input(cx, ids!(import_form.path)).set_text(cx, &entry.source_path);
        self.view.text_input(cx, ids!(import_form.room)).set_text(cx, &self.reviewed_room);
        self.sync_import_room_picker(cx);
        self.package = Some(package);
        self.launching_saved_import = Some(entry.id);
        self.run(cx)
    }
    fn configure_imported(&mut self, cx: &mut Cx, id: &str) -> Result<(), String> {
        let entry = self
            .imported_apps
            .iter()
            .find(|app| app.id == id)
            .cloned()
            .or_else(|| {
                let account = crate::sliding_sync::current_user_id()?.to_string();
                super::local_imports::get(&account, id)
            })
            .ok_or("Saved local mini app was not found")?;
        self.stop(cx);
        self.package = None;
        self.reviewed_room.clear();
        self.review_notice.clear();
        self.return_to_hub = false;
        self.show_import(cx);
        self.view.text_input(cx, ids!(import_form.path)).set_text(cx, &entry.source_path);
        self.view
            .text_input(cx, ids!(import_form.room))
            .set_text(cx, entry.room.as_deref().unwrap_or(""));
        self.sync_import_room_picker(cx);
        self.inspect_folder(cx);
        Ok(())
    }
    fn remove_imported(&mut self, cx: &mut Cx, id: &str) -> Result<(), String> {
        let account = crate::sliding_sync::current_user_id()
            .ok_or("Log in to Matrix to manage local mini apps")?
            .to_string();
        super::local_imports::remove(&account, id)?;
        self.sync_imported_apps(true);
        self.view.redraw(cx);
        Ok(())
    }
    fn hagency_panel_running(&self) -> bool {
        hagency_panel_running(
            self.open,
            self.showing_catalog,
            self.showing_hub,
            self.lease.is_some(),
            self.package.as_ref().and_then(Package::builtin_id),
        )
    }
    fn opening_agent(&self) -> bool {
        self.opening.as_ref().is_some_and(|start| start.app.manifest.id == super::palpo::APP_ID)
    }
    fn is_builtin_panel(&self) -> bool {
        self.package.as_ref().and_then(Package::builtin_id) == Some(super::palpo::APP_ID)
    }
    /// Starts the built-in Agent panel, including explicit Retry from recovery.
    fn restart_builtin_panel(&mut self, cx: &mut Cx) {
        let result = crate::system_apps::apps().iter().position(|app| app.manifest.id == super::palpo::APP_ID)
            .ok_or_else(|| "Unknown built-in app".to_string())
            .and_then(|index| self.open_builtin(cx, index));
        if let Err(error) = result {
            self.notice(cx, &error);
            self.present_review_controls(cx);
        }
    }

    fn notice(&mut self, cx: &mut Cx, message: &str) {
        self.notice_text = message.to_owned();
        self.view.label(cx, ids!(notice)).set_text(cx, message);
        self.view.label(cx, ids!(hagency_review.reason)).set_text(cx, message);
        let recovering = self.view.view(cx, ids!(hagency_review)).visible();
        self.view.widget(cx, ids!(notice)).set_visible(cx, !recovering && !self.about_open && !message.is_empty());
    }
    /// Sweeps expired or LRU-evicted parked isolates, releasing the heavy
    /// `ScriptVm` heap (~64 MB) while keeping lightweight host state intact so
    /// a subsequent open seamlessly starts a fresh isolate.
    fn sweep_parked(&mut self, cx: &mut Cx, now: Instant) -> bool {
        PARKED_REGISTRY.with(|reg| reg.borrow_mut().sweep_expired(now));
        if self.parked.as_ref().is_some_and(|p| !p.current_at(now)) {
            cx.stop_timer(self.parked_reclaim_timer);
            self.parked_reclaim_timer = Timer::empty();
            self.parked = None;
            let card = self.view.splash(cx, ids!(card));
            super::sandbox::release_isolate(&card, cx);
            return true;
        }
        false
    }
    fn close_panel(&mut self, cx: &mut Cx) {
        self.sweep_parked(cx, Instant::now());
        let parked = if self.is_builtin_panel() && self.hagency.is_some() && self.board.is_none()
            && self.pending.is_empty() && self.approvals.is_empty() && self.assets.is_none()
            && self.owner_approvals.is_none() && self.project_room_reply.is_none()
            && self.reauthentication.is_none() && self.provider_confirmation.is_none()
            && self.grant_confirmation.is_none() && self.execution_confirmation.is_none()
            && self.adoption_confirmation.is_none() && !self.restyle_card
            && self.language == crate::i18n::language()
            && let Some(old) = self.lease.clone() && old.identity().room.is_none()
            && crate::sliding_sync::current_user_id().is_some_and(|id| old.check(id.as_str()).is_ok())
        {
            self.notify_script_visibility(cx, false);
            let card = self.view.splash(cx, ids!(card));
            ParkedPanel::suspend(cx, &card, old, self.package.as_ref().unwrap().manifest.integrity.bundle_blake3.clone())
        } else { None };
        let mut parked = parked;
        if let Some(panel) = &mut parked {
            panel.reads = self.hagency.as_ref().and_then(|host| host.take_reads(&panel.old));
        }
        cx.stop_timer(self.parked_reclaim_timer);
        self.parked_reclaim_timer = if let Some(panel) = &parked {
            cx.start_timeout(panel.ttl.as_secs_f64())
        } else {
            Timer::empty()
        };
        self.parked = parked;
        self.end_instance(cx);
    }
    fn stop(&mut self, cx: &mut Cx) {
        cx.stop_timer(self.parked_reclaim_timer);
        self.parked_reclaim_timer = Timer::empty();
        self.parked = None;
        self.end_instance(cx);
    }
    fn end_instance(&mut self, cx: &mut Cx) {
        self.cancel_hub_start(cx);
        self.last_user_interaction = None;
        self.about = None;
        self.about_open = false;
        self.confirm_manage = false;
        self.view.view(cx, ids!(about_view)).set_visible(cx, false);
        if self.opening.take().is_some() {
            self.set_opening_visible(cx, false);
        }
        self.more_open = false;
        self.view.view(cx, ids!(more_sheet)).set_visible(cx, false);
        self.finish_pending_owner_approvals(cx, false);
        self.launching_saved_import = None;
        self.restyle_card = false;
        self.startup_failed = false;
        self.view.view(cx, ids!(hagency_review)).set_visible(cx, false);
        self.reauthentication=None;
        self.view.view(cx,ids!(account_confirmation)).set_visible(cx,false);
        self.execution_confirmation=None;
        self.view.view(cx,ids!(execution_confirmation)).set_visible(cx,false);
        self.adoption_confirmation = None;
        self.view.view(cx, ids!(adoption_confirmation)).set_visible(cx, false);
        self.grant_confirmation = None;
        self.close_sheet_dropdowns(cx);
        self.view.view(cx, ids!(grant_confirmation)).set_visible(cx, false);
        self.provider_confirmation = None;
        self.view.view(cx, ids!(provider_confirmation)).set_visible(cx, false);
        self.view.view(cx, ids!(ceiling_confirmation)).set_visible(cx, false);
        self.project_room_reply = None;
        self.project_rooms.clear();
        self.view.view(cx, ids!(project_room_picker)).set_visible(cx, false);
        self.pulse_session = Default::default();
        if let Some(lease) = self.lease.take() {
            lease.revoke();
            if let Some(provider) = self.provider.take() {
                provider.close(lease.identity());
            }
        }
        self.palpo = None;
        if let Some(host) = self.hagency.take() {host.retire();}
        self.pending = PendingQueue::default();
        self.assets = None;
        self.approvals.clear();
        self.view.view(cx, ids!(approval)).set_visible(cx, false);
        if self.parked.is_none() { super::sandbox::release_isolate(&self.view.splash(cx, ids!(card)), cx); }
        self.clear_import_secrets(cx);
        self.sync_canvas(cx);
        self.view.view(cx, ids!(import_form)).set_visible(cx, !self.showing_hub && !self.showing_catalog);
        self.publish_to_assistant();
    }
    /// What the assistant's `status` and `open_mini_app` see of this screen.
    fn publish_to_assistant(&self) {
        // A room projection does not replace the user's separately reviewed app
        // or the assistant's foreground app context.
        if self.board.is_some() { return; }
        let reviewed = self.package.as_ref().map(|package| crate::assistant::ReviewedApp {
            id: package.manifest.id.clone(),
            name: package.manifest.name.clone(),
            room: Some(self.reviewed_room.clone()).filter(|room| !room.is_empty()),
        });
        let running = self.lease.as_ref().and(self.package.as_ref()).map(|p| p.manifest.name.clone());
        crate::assistant::set_mini_apps(reviewed, running);
    }
    fn show_approval(&mut self, cx: &mut Cx) {
        if let Some(approval) = self.approvals.front() {
            self.view
                .label(cx, ids!(approval.details))
                .set_text(cx, &approval.message);
        }
        self.view
            .view(cx, ids!(approval))
            .set_visible(cx, !self.approvals.is_empty() && self.provider_confirmation.is_none() && self.grant_confirmation.is_none() && self.adoption_confirmation.is_none() && self.reauthentication.is_none() && self.execution_confirmation.is_none());
    }
    fn present_provider_confirmation(&mut self, cx: &mut Cx) {
        let visible = self.provider_confirmation.is_some();
        // A monthly-maximum request has its own sheet in the confirmation family.
        let ceiling = self.provider_confirmation.as_ref().and_then(|pending| pending.consent.ceiling()).map(|prompt| prompt.sheet());
        self.view.view(cx, ids!(provider_confirmation)).set_visible(cx, visible && ceiling.is_none());
        self.view.view(cx, ids!(ceiling_confirmation)).set_visible(cx, ceiling.is_some());
        if let Some(sheet) = &ceiling {
            self.apply_sheet(cx, id!(ceiling_confirmation), sheet);
            self.apply_sheet_disclosure(cx, id!(ceiling_confirmation), sheet.more_open);
            let inputs = self.provider_confirmation.as_ref().and_then(|pending| pending.consent.ceiling()).and_then(|prompt| prompt.inputs());
            self.apply_ceiling_inputs(cx, inputs);
            self.view.view(cx, ids!(app_content)).set_visible(cx, false);
            self.view.view(cx, ids!(approval)).set_visible(cx, false);
        } else if let Some(pending) = &self.provider_confirmation {
            let details = pending.consent.details();
            let account = pending.consent.account().to_owned();
            let words = pending.consent.words();
            let ready = pending.consent.ready();
            self.apply_provider_view(cx, words, &details, &account, ready);
            self.view.view(cx, ids!(app_content)).set_visible(cx, false);
            self.view.view(cx, ids!(approval)).set_visible(cx, false);
        }
        self.present_personal_controls(cx);
    }
    /// Write one native consent's words into its window. Empty purpose or
    /// consequence lines are hidden rather than left as blank gaps.
    fn apply_provider_view(&mut self, cx: &mut Cx, (title, body, warning, action): (&str, &str, &str, &str), details: &str, account: &str, ready: bool) {
        self.view.label(cx, ids!(provider_confirmation.sheet_scroll.identity.runtime)).set_text(cx, details);
        self.view.label(cx, ids!(provider_confirmation.sheet_scroll.identity.account)).set_text(cx, account);
        self.view.label(cx,ids!(provider_confirmation.sheet_scroll.heading.title)).set_text(cx,crate::i18n::tr(title));
        for (path, english) in [(ids!(provider_confirmation.sheet_scroll.explanation), body), (ids!(provider_confirmation.sheet_scroll.warning), warning)] {
            self.view.label(cx, path).set_text(cx, crate::i18n::tr(english));
            self.view.widget(cx, path).set_visible(cx, !english.is_empty());
        }
        self.view.button(cx,ids!(provider_confirmation.buttons.connect)).set_text(cx,crate::i18n::tr(action));
        self.view.button(cx,ids!(provider_confirmation.buttons.connect)).set_enabled(cx,ready);
        // Also look unavailable while loading or refused, not merely ignore taps.
        self.view.button(cx,ids!(provider_confirmation.buttons.connect)).set_disabled(cx,!ready);
    }
    /// Offline review only: show one native confirmation built from fixture
    /// JSON through the production text and layout. No flow, lease or reply
    /// exists, so nothing shown here can be confirmed or sent anywhere.
    #[cfg(any(test, feature = "onboarding-test-support"))]
    pub fn preview_confirmation(&mut self, cx: &mut Cx, fixture: &Value) -> Result<(), String> {
        // Open, so the window scrolls like the real one. Without a lease or
        // package nothing else runs, and no prompt exists to confirm.
        self.open = true;
        for path in [
            ids!(header), ids!(library), ids!(catalog), ids!(import_form), ids!(hagency_review), ids!(notice),
            ids!(approval), ids!(account_confirmation), ids!(provider_confirmation),
            ids!(adoption_confirmation), ids!(execution_confirmation), ids!(grant_confirmation),
            ids!(ceiling_confirmation), ids!(project_room_picker), ids!(app_content), ids!(more_sheet),
        ] {
            self.view.widget(cx, path).set_visible(cx, false);
        }
        match fixture["panel"].as_str() {
            Some("grant") => self.preview_grant(cx, fixture)?,
            Some("maximum") => {
                let preview = resource_edit_ui::CeilingPreview::from_fixture(fixture)?;
                let state = preview.state();
                let sheet = resource_edit_ui::ceiling_view(&state);
                self.apply_sheet(cx, id!(ceiling_confirmation), &sheet);
                self.apply_sheet_disclosure(cx, id!(ceiling_confirmation), sheet.more_open);
                self.apply_ceiling_inputs(cx, resource_edit_ui::ceiling_inputs(&state));
                self.view.view(cx, ids!(ceiling_confirmation)).set_visible(cx, true);
            }
            _ => return Err("unknown preview panel".into()),
        }
        self.view.redraw(cx);
        Ok(())
    }
    fn begin_provider_confirmation(&mut self, cx: &mut Cx, service: &str, args: Value, reply: (usize, u64)) -> Result<(), String> {
        if self.execution_confirmation.is_some() || self.reauthentication.is_some() || self.provider_confirmation.is_some() || self.grant_confirmation.is_some() || self.adoption_confirmation.is_some() || self.project_room_reply.is_some() || self.pending.len() >= 16 {
            return Err("provider_confirmation_busy".into());
        }
        let host = self.hagency.as_ref().ok_or("management_session_required")?;
        let lease = self.lease.clone().ok_or("management_session_required")?;
        let consent = if crate::host::hagency::web_connections::is_consent(service) {
            resource_enrollment_ui::ProviderReview::Connection(Box::new(web_connections_ui::ConnectionPrompt::begin(host.web_connection_consent(lease,service,args)?)))
        } else if [crate::host::hagency::personal_configuration::MODEL,crate::host::hagency::personal_configuration::WORKSPACE,crate::host::hagency::personal_configuration::RULES].contains(&service) {
            resource_enrollment_ui::ProviderReview::Personal(Box::new(personal_configuration_ui::PersonalPrompt::begin(host.personal_configuration_consent(lease,service,args)?)))
        } else if service==crate::host::hagency::enrollment::ENROLL {
            resource_enrollment_ui::ProviderReview::Enroll(host.resource_consent(lease,args)?)
        } else if service==crate::host::hagency::resource_create::CREATE {
            resource_enrollment_ui::ProviderReview::Create(Box::new(resource_create_ui::ResourceCreatePrompt::begin(host.resource_create_consent(lease,args)?)))
        } else if service==crate::host::hagency::resource_edit::EDIT {
            resource_enrollment_ui::ProviderReview::Edit(Box::new(resource_edit_ui::ResourceEditPrompt::begin(host.resource_edit_consent(lease,args)?)))
        } else {
            return Err("unknown_management_service".into())
        };
        self.provider_confirmation = Some(ProviderConfirmation { consent, reply });
        self.present_provider_confirmation(cx);
        self.request_confirmation_redraw(cx);
        Ok(())
    }
    /// The monthly-maximum sheet: Save keeps it open while the change saves,
    /// then it shows the result; closing answers the mini app exactly once.
    /// Returns false when the ordinary consent path should handle the tap.
    fn finish_ceiling(&mut self, cx: &mut Cx, approved: bool) -> bool {
        self.capture_ceiling_choice(cx);
        let Some(prompt) = self.provider_confirmation.as_mut().and_then(|pending| pending.consent.ceiling_mut()) else { return false; };
        let sheet = prompt.sheet();
        // After a refusal at review: back to the slider at the amount that works.
        if approved && sheet.primary_recovers {
            prompt.rechoose();
            self.present_provider_confirmation(cx);
            self.request_confirmation_redraw(cx);
            return true;
        }
        if approved && !prompt.saving() && !sheet.primary_closes {
            if !prompt.save() { return true; }
            self.present_provider_confirmation(cx);
            self.request_confirmation_redraw(cx);
            return true;
        }
        // Closing after a refusal, while saving or once done answers through
        // the sheet, so the mini app hears the refusal or the result.
        if !(prompt.saving() || sheet.primary_closes || prompt.refused()) { return false; }
        let close = prompt.close();
        let Some(pending) = self.provider_confirmation.take() else { return true; };
        match close {
            resource_edit_ui::CeilingClose::Replied => {}
            resource_edit_ui::CeilingClose::Saving(receiver) => {
                self.pending.push(Pending {reply: Some(pending.reply), target: None, receiver, started: Instant::now(), turn: false, navigation: None});
            }
            resource_edit_ui::CeilingClose::Reply(result) => {
                if let Some(h) = &self.hagency { h.invalidate_read_cache(); }
                let text = result.map(|value| value.to_string());
                splash_host_respond(cx, pending.reply.0, pending.reply.1, text.as_deref().map_err(String::as_str));
                self.reply_redraw = cx.new_next_frame();
            }
            resource_edit_ui::CeilingClose::Cancelled => {
                splash_host_respond(cx, pending.reply.0, pending.reply.1, Err(pending.consent.cancelled()));
                self.reply_redraw = cx.new_next_frame();
            }
        }
        self.present_provider_confirmation(cx);
        self.show_approval(cx);
        self.sync_canvas(cx);
        self.view.redraw(cx);
        true
    }
    /// The monthly-maximum slider: its bounds and the value the sheet stands for.
    fn apply_ceiling_inputs(&mut self, cx: &mut Cx, inputs: Option<(u64, u64, u64)>) {
        let Some((minimum, maximum, value)) = inputs else { return; };
        let widget = self.view.widget(cx, ids!(ceiling_confirmation.sheet_scroll.quota.tokens));
        if let Some(mut editor) = widget.borrow_mut::<crate::miniapps::design::MiniAppNumberInput>() {
            editor.set_minimum(cx, minimum);
            editor.set_maximum(cx, maximum);
        }
        widget.set_text(cx, &value.to_string());
    }
    /// Read the monthly-maximum slider back into the sheet, which then
    /// shows the new value, its checks and its Save without refilling the
    /// field the owner is using.
    fn capture_ceiling_choice(&mut self, cx: &mut Cx) {
        let choosing = self.provider_confirmation.as_ref().and_then(|pending| pending.consent.ceiling()).is_some_and(|prompt| prompt.sheet().choosing);
        if !choosing { return; }
        let text = self.view.widget(cx, ids!(ceiling_confirmation.sheet_scroll.quota.tokens)).text();
        let tokens = text.trim().parse::<u64>().ok();
        let Some(prompt) = self.provider_confirmation.as_mut().and_then(|pending| pending.consent.ceiling_mut()) else { return; };
        if !prompt.choose(tokens) { return; }
        let sheet = prompt.sheet();
        self.apply_sheet(cx, id!(ceiling_confirmation), &sheet);
        self.request_confirmation_redraw(cx);
    }
    /// Keyboard for the monthly-maximum sheet: Escape closes, Tab moves
    /// between the disclosure and the footer, Return or Space activates.
    fn ceiling_key(&mut self, cx: &mut Cx, event: &Event) -> bool {
        let Some(sheet) = self.provider_confirmation.as_ref().and_then(|pending| pending.consent.ceiling()).map(|prompt| prompt.sheet()) else { return false; };
        let Event::KeyDown(key) = event else { return false; };
        if key.key_code == KeyCode::Escape {
            self.finish_provider_confirmation(cx, false);
            return true;
        }
        let more = self.view.button(cx, ids!(ceiling_confirmation.sheet_scroll.more.more_row.more_toggle)).area();
        let cancel = self.view.button(cx, ids!(ceiling_confirmation.buttons.cancel)).area();
        let primary = self.view.button(cx, ids!(ceiling_confirmation.buttons.primary)).area();
        let mut targets = Vec::new();
        if sheet.choosing && sheet.quota_visible {
            if let Some(slider) = self.view.widget(cx, ids!(ceiling_confirmation.sheet_scroll.quota.tokens.slider_wrap.amount_slider)).borrow::<crate::miniapps::design::MiniAppAmountSlider>() {
                targets.push(slider.focus_area());
            }
            targets.push(self.view.text_input(cx, ids!(ceiling_confirmation.sheet_scroll.quota.tokens.input)).area());
        }
        if sheet.more_visible() {targets.push(more);}
        if !sheet.cancel.is_empty() {targets.push(cancel);}
        if sheet.primary_visible && sheet.primary_enabled {targets.push(primary);}
        if targets.is_empty() {return false;}
        if key.key_code == KeyCode::Tab {
            let next = grant_ui::focus_next(targets.iter().position(|area| cx.has_key_focus(*area)), targets.len(), key.modifiers.shift);
            cx.set_key_focus(targets[next]);
            return true;
        }
        if matches!(key.key_code, KeyCode::ReturnKey | KeyCode::Space) {
            if sheet.more_visible() && cx.has_key_focus(more) {
                if let Some(prompt) = self.provider_confirmation.as_mut().and_then(|pending| pending.consent.ceiling_mut()) {prompt.toggle_more();}
                self.present_provider_confirmation(cx);
                cx.set_key_focus(more);
                return true;
            }
            if !sheet.cancel.is_empty() && cx.has_key_focus(cancel) {self.finish_provider_confirmation(cx, false); return true;}
            if sheet.primary_visible && sheet.primary_enabled && cx.has_key_focus(primary) {self.finish_provider_confirmation(cx, true); return true;}
        }
        false
    }
    /// Keyboard for the other native consents (registering an account's
    /// resources, creating or editing one, personal settings, connections):
    /// Escape cancels, Tab moves between Cancel and the action, and Return
    /// never confirms. Space on a focused button still presses it.
    fn provider_key(&mut self, cx: &mut Cx, event: &Event) -> bool {
        let Some(pending) = self.provider_confirmation.as_ref() else { return false; };
        if pending.consent.ceiling().is_some() { return false; }
        let ready = pending.consent.ready();
        let Event::KeyDown(key) = event else { return false; };
        let cancel = self.view.button(cx, ids!(provider_confirmation.buttons.cancel)).area();
        let connect = self.view.button(cx, ids!(provider_confirmation.buttons.connect)).area();
        let mut targets = vec![cancel];
        if ready { targets.push(connect); }
        let focused = targets.iter().position(|area| cx.has_key_focus(*area));
        let typing = cx.has_key_focus(self.view.text_input(cx, ids!(provider_confirmation.sheet_scroll.personal.rules.tools)).area());
        match provider_confirmation_key(key.key_code, key.modifiers.shift, focused, targets.len(), typing) {
            ConfirmationKey::Cancel => self.finish_provider_confirmation(cx, false),
            ConfirmationKey::Focus(index) => cx.set_key_focus(targets[index]),
            ConfirmationKey::Ignore => {}
            ConfirmationKey::Pass => return false,
        }
        true
    }
    /// Once a confirmed maximum is saved or refused, the mini app hears it
    /// at once, while the sheet stays to show the result.
    fn reply_ceiling(&mut self, cx: &mut Cx) {
        let Some(pending) = &mut self.provider_confirmation else { return; };
        let reply = pending.reply;
        let Some(result) = pending.consent.ceiling_mut().and_then(|prompt| prompt.take_reply()) else { return; };
        if let Some(h) = &self.hagency { h.invalidate_read_cache(); }
        let text = result.map(|value| value.to_string());
        splash_host_respond(cx, reply.0, reply.1, text.as_deref().map_err(String::as_str));
        self.reply_redraw = cx.new_next_frame();
    }
    fn finish_provider_confirmation(&mut self, cx: &mut Cx, approved: bool) {
        if self.finish_ceiling(cx, approved) { return; }
        if approved && self.provider_confirmation.as_ref().is_some_and(|pending|!pending.consent.ready()) { return; }
        let Some(pending) = self.provider_confirmation.take() else { return; };
        let service = if matches!(&pending.consent, resource_enrollment_ui::ProviderReview::Personal(_)) {
            crate::host::hagency::personal_configuration::MODEL
        } else { "" };
        let host = self.hagency.clone();
        if let Some(h) = &host { h.invalidate_write(service); }
        self.present_provider_confirmation(cx);
        self.show_approval(cx);
        self.sync_canvas(cx);
        let failure = if pending.consent.expired() { Some("provider_confirmation_expired") }
            else if !approved { Some(pending.consent.cancelled()) }
            else if self.pending.len() >= 16 { Some("management_capacity") }
            else { None };
        if let Some(error) = failure {
            splash_host_respond(cx, pending.reply.0, pending.reply.1, Err(error));
            self.reply_redraw = cx.new_next_frame();
        } else {
            let (tx, receiver) = mpsc::sync_channel(1);
            crate::sliding_sync::spawn_async_task(async move {
                let result = pending.consent.accept().await;
                if let Some(h) = host { h.invalidate_write(service); }
                let _ = tx.try_send(ServiceEvent::Complete(result));
                SignalToUI::set_ui_signal();
            });
            self.pending.push(Pending {reply: Some(pending.reply), target: None, receiver, started: Instant::now(), turn: false, navigation: None});
        }
        self.view.redraw(cx);
    }
    fn present_review_controls(&mut self, cx: &mut Cx) {
        let palpo = self.is_builtin_panel() || (self.direct_agent && self.package.is_none());
        let reviewing = (palpo || self.startup_failed) && self.opening.is_none() && self.lease.is_none() && !self.showing_catalog && !self.showing_hub;
        self.view.view(cx, ids!(hagency_review)).set_visible(cx, reviewing);
        if reviewing {
            let title = if self.startup_failed && let Some(package) = &self.package {
                crate::i18n::format_in(crate::i18n::language(), "{app} could not open",
                    &[("app", crate::i18n::tr(&package.manifest.name).to_owned())])
            } else {
                crate::i18n::tr("Hagency is not running").to_owned()
            };
            self.view.label(cx, ids!(failure_title)).set_text(cx, &title);
            self.view.view(cx, ids!(import_form)).set_visible(cx, false);
            self.view.view(cx, ids!(app_content)).set_visible(cx, false);
            let account = crate::sliding_sync::current_user_id().map(|id| id.to_string()).unwrap_or_default();
            self.view.label(cx, ids!(hagency_review.account)).set_text(cx, &account);
            self.view.label(cx, ids!(hagency_review.reason)).set_text(cx, &self.notice_text);
            // The page shows the reason itself.
            self.view.widget(cx, ids!(notice)).set_visible(cx, false);
        }
        if !reviewing && self.view.widget(cx, ids!(import_form)).visible() {
            self.present_import(cx);
        }
    }
    /// An explicit remote server (standalone only; hosted Rinx uses
    /// OctoSense's AI settings and offers no endpoint or key form).
    #[cfg_attr(not(feature = "octos-remote"), allow(unused_variables))]
    fn connect(&mut self, cx: &mut Cx) -> Result<(), String> {
        if crate::octos_service::is_hosted() {
            return Err("This app uses OctoSense's AI settings".into());
        }
        #[cfg(feature = "octos-remote")]
        {
            let endpoint = self.view.text_input(cx, ids!(import_form.core.endpoint)).text();
            let profile = self.view.text_input(cx, ids!(import_form.core.profile)).text();
            let token = self.view.text_input(cx, ids!(import_form.core.token)).text();
            crate::octos_service::use_remote(&endpoint, &profile, &token)?;
            self.view.text_input(cx, ids!(import_form.core.token)).set_text(cx, "");
            Ok(())
        }
        #[cfg(not(feature = "octos-remote"))]
        Err("This build cannot connect to an Octos server".into())
    }
    /// Rinx's own local runtime, optionally with a new provider.
    #[cfg_attr(not(feature = "octos-local"), allow(unused_variables))]
    fn use_local(&mut self, cx: &mut Cx) -> Result<(), String> {
        if crate::octos_service::is_hosted() {
            return Err("This app uses OctoSense's AI settings".into());
        }
        #[cfg(feature = "octos-local")]
        {
            let family = self.view.text_input(cx, ids!(import_form.core.local_family)).text();
            let model = self.view.text_input(cx, ids!(import_form.core.local_model)).text();
            let base = self.view.text_input(cx, ids!(import_form.core.local_base_url)).text();
            let key = self.view.text_input(cx, ids!(import_form.core.local_key)).text();
            if family.trim().is_empty() && model.trim().is_empty() {
                crate::octos_service::use_local()?;
            } else {
                crate::octos_service::configure_local_provider(&family, &model, &base, &key)?;
            }
            self.view.text_input(cx, ids!(import_form.core.local_key)).set_text(cx, "");
            Ok(())
        }
        #[cfg(not(feature = "octos-local"))]
        Err("This build has no local assistant runtime".into())
    }
    fn review(&mut self, cx: &mut Cx) -> Result<(), String> {
        let builtin = self.package.as_ref().and_then(Package::builtin_id);
        self.stop(cx);
        if builtin.is_none() {
            self.package = None;
            self.review_notice.clear();
            self.reviewed_room.clear();
            self.publish_to_assistant();
        }
        let snapshots = crate::app_data_dir().to_owned().join("miniapps/imports");
        let package = if let Some(id) = builtin {
            Package::load_builtin(id, &snapshots)?
        } else {
            let path = self.view.text_input(cx, ids!(path)).text();
            Package::load_in(import_ui::folder(&path)?, &snapshots)?
        };
        self.review_package(cx, package)
    }
    fn review_package(&mut self, cx: &mut Cx, package: Package) -> Result<(), String> {
        self.package = Some(package);
        self.notice(cx, "");
        self.sync_review(cx)?;
        self.present_review_controls(cx);
        Ok(())
    }
    fn sync_review(&mut self, cx: &mut Cx) -> Result<(), String> {
        let package = self.package.as_ref().ok_or("Review a bundle first")?;
        let room = self.view.text_input(cx, ids!(import_form.room)).text();
        let room = room.trim();
        if !room.is_empty() {
            ruma::RoomId::parse(room).map_err(|_| "Invalid Matrix room ID")?;
        }
        let services = package.manifest.capabilities.join(", ");
        let imported = package.builtin_id().is_none();
        let origin = if imported { "Local unsigned bundle" } else { crate::i18n::tr("Built-in apps") };
        self.view.view(cx, ids!(bundle_path)).set_visible(cx, imported);
        let requests_room = package_requests_room_access(&package.manifest.capabilities);
        let allowed_room = if room.is_empty() {
            if requests_room {
                "None (all Matrix room and space access will be denied)"
            } else {
                "None"
            }
        } else {
            room
        };
        let room_warning = if room.is_empty() && requests_room {
            format!(
                "\n{}",
                crate::i18n::tr("Warning: This bundle requests Matrix room/space services, but no room is allowed. Choose a room or enter a room ID above, then click Review bundle again.")
            )
        } else {
            String::new()
        };
        self.review_notice = format!(
            "{} {} · {}\nServices: {}\nAllowed room: {}{}\nRun grants these services for this session. Octos turns may use the connected core's tools.",
            package.manifest.name,
            package.manifest.version,
            origin,
            services,
            allowed_room,
            room_warning,
        );
        if matches!(
            package.builtin_id(),
            Some(super::palpo::APP_ID) | Some(crate::system_apps::SPACE_PULSE_ID)
        ) {
            // Nothing to review: built-in apps start immediately.
            self.review_notice.clear();
        }
        self.reviewed_room = room.to_string();
        self.publish_to_assistant();
        Ok(())
    }
    fn run(&mut self, cx: &mut Cx) -> Result<(), String> {
        if self.lease.is_none() && self.view.widget(cx, ids!(import_form)).visible()
            && self.package.as_ref().is_some_and(|p| !p.is_verified() && p.builtin_id().is_none())
            && self.view.text_input(cx, ids!(import_form.room)).text().trim() != self.reviewed_room
        {
            self.sync_review(cx)?;
        }
        let owner_approvals = self.owner_approvals.take();
        let saved_import_id = self.launching_saved_import.take();
        self.sweep_parked(cx, Instant::now());
        if self.parked.is_none() { self.stop(cx); }
        self.owner_approvals = owner_approvals;
        let package = self.package.as_ref().ok_or("Review a bundle first")?;
        package.unchanged()?;
        let account = crate::sliding_sync::current_user_id()
            .ok_or("Log in to Matrix before running a mini app")?
            .to_string();
        let room = self.view.text_input(cx, ids!(import_form.room)).text();
        if room.trim() != self.reviewed_room {
            return Err("Room access changed. Review the bundle again".into());
        }
        let room = if room.trim().is_empty() {
            None
        } else {
            Some(
                ruma::RoomId::parse(room.trim())
                    .map_err(|_| "Invalid room ID")?
                    .to_string(),
            )
        };
        let room = self.board.as_ref().map(|target| target.room_id.to_string()).or(room);
        let saved_room = room.clone();
        static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let generation = GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let is_builtin_space_pulse =
            package.builtin_id() == Some(crate::system_apps::SPACE_PULSE_ID);
        let allowed_rooms = Self::resolve_allowed_rooms(
            package.builtin_id(),
            room.as_deref(),
            || Self::joined_space_and_group_room_ids(cx),
        );
        let lease = super::AUTHORITY.issue(
            InstanceId {
                app: package.manifest.id.clone(),
                account: account.clone(),
                room,
                generation,
            },
            package.manifest.capabilities.iter().cloned().collect(),
            allowed_rooms,
            Instant::now() + Duration::from_secs(3600),
        );
        self.hagency = if package.manifest.capabilities.iter().any(|c| octosense_app_contract::hagency::SERVICES.contains(&c.as_str())) {
            if package.builtin_id() != Some(octosense_app_contract::hagency::APP_ID) {
                return Err("management_package_required".into());
            }
            Some(crate::host::hagency::Host::new(package.manifest.integrity.bundle_blake3.clone(), &lease)?)
        } else {None};
        self.palpo = if package.manifest.capabilities.iter().any(|c| octosense_app_contract::palpo::SERVICES.contains(&c.as_str())) {
            Some(super::palpo::PalpoHost::new(package.manifest.integrity.bundle_blake3.clone())?
                .with_action(self.palpo_action.take()).with_board(self.board.clone()))
        } else { None };
        if package.builtin_id() == Some(super::palpo::APP_ID) {
            super::consent::remember(&account, &package.manifest.integrity.bundle_blake3)?;
        }
        self.tag = format!("rinx-miniapp-{generation}");
        self.data = package.data.clone();
        self.state = Default::default();
        if !package.script {
            for (field, value) in octoscript_ui_l0::state_initials(&package.source) {
                self.state
                    .set_cell(octoscript_ui_l0::CARD_STATE_KEY, &field, value);
            }
        }
        let server = if package.needs_asset_origin() {
            let server = octosense_app_contract::AssetServer::start(&package.root)?;
            octosense_app_contract::rewrite_assets(&mut self.data, server.origin());
            Some(server)
        } else {
            None
        };
        let verified_or_builtin = package.builtin_id().is_some() || package.is_verified();
        // The local core's default read boundary is its data root. Allocate
        // an account/app child there and then narrow the session to that child.
        // The location comes from the native host, never from bundle input.
        // The isolate's own storage stays in Rinx's data dir; the assistant's
        // workspace for this instance is its kernel request context's.
        let root = super::sandbox::storage_root_for(&crate::app_data_dir(), &account, verified_or_builtin);
        let mut settings = super::sandbox::IsolateSettings::for_app(&package.policy, &root);
        if package.builtin_id().is_some() {
            settings.system_app();
        }
        if package.policy.allows("clipboard") {
            settings.grant_clipboard_copy();
        }
        if is_builtin_space_pulse {
            settings.grant_space_pulse_host();
        }
        if !package.script {
            settings.grant_l0_event();
        }
        super::sandbox::prepare_jail(&settings)?;
        let wants_octos = package
            .manifest
            .capabilities
            .iter()
            .any(|c| octosense_app_peers::OCTOS_SERVICES.contains(&c.as_str()));
        self.provider = None;
        self.octos_unavailable = None;
        if wants_octos {
            match ContextProvider::open(&lease) {
                Ok(provider) => self.provider = Some(provider as Arc<dyn OctosProvider>),
                Err(reason) => self.octos_unavailable = Some(reason),
            }
        }
        if let Some(server) = &server {
            settings.serve_bundle(server.allowlist_entry(), !package.script);
        }
        cx.stop_timer(self.parked_reclaim_timer);
        self.parked_reclaim_timer = Timer::empty();
        let splash = self.view.splash(cx, ids!(card));
        let resumed = self.parked.take().is_some_and(|mut parked| {
            let reads = parked.reads.take();
            if !parked.resume(cx, &splash, &lease, &package.manifest.integrity.bundle_blake3) { return false; }
            if let (Some(host), Some(reads)) = (&self.hagency, reads) { host.restore_reads(&lease, reads); }
            true
        });
        if !resumed {
            super::sandbox::release_isolate(&splash, cx);
        }
        super::sandbox::apply(&splash, cx, &settings);
        splash.set_host_tag(cx, Some(self.tag.clone()));
        self.assets = server;
        self.pulse_session = Default::default();
        let origin = self.catalog_origin.as_ref().filter(|(id, _, _)| package.is_verified() && id == &package.manifest.id);
        self.about = Some(AboutInfo {
            id: package.manifest.id.clone(), name: package.manifest.name.clone(),
            version: package.manifest.version.clone(),
            publisher: origin.map(|(_, publisher, _)| publisher.clone()).unwrap_or_default(),
            repository: origin.map(|(_, _, repo)| repo.clone()).unwrap_or_default(),
            capabilities: package.manifest.capabilities.clone(), hosts: package.manifest.network.hosts.clone(),
            room: lease.identity().room.clone(), verified: package.is_verified(), installed: true,
        });
        let record = package.is_verified() || package.builtin_id() == Some(crate::system_apps::SPACE_PULSE_ID);
        self.pending.origin = Some(lease.clone());
        self.lease = Some(lease);
        self.publish_to_assistant();
        if !resumed {
            self.render(cx)?;
        }
        let calls = self.package.as_ref().unwrap().bindings.on_open.clone();
        for call in calls {
            if self.binding(cx, call, "root", &Value::Null).is_err() {
                return Err(self.fail_startup(cx));
            }
        }
        if let Some(saved_id) = saved_import_id {
            let _ = super::local_imports::touch(&account, &saved_id);
            self.sync_imported_apps(true);
        } else if let Some(package) = self.package.as_ref()
            && package.builtin_id().is_none()
            && !package.is_verified()
        {
            super::local_imports::save(
                &account,
                package,
                package.original_path(),
                saved_room.as_deref(),
            )?;
            self.sync_imported_apps(true);
        }
        self.showing_hub = false;
        self.showing_catalog = false;
        self.header_cache = None;
        let show_header = self.shows_header();
        self.view.mini_app_library(cx, ids!(library)).deactivate(cx);
        self.view.widget(cx, ids!(library)).set_visible(cx, false);
        self.view.view(cx, ids!(header)).set_visible(cx, show_header);
        self.sync_canvas(cx);
        self.view.view(cx, ids!(import_form)).set_visible(cx, false);
        self.view.view(cx, ids!(hagency_review)).set_visible(cx, false);
        self.view.view(cx, ids!(catalog)).set_visible(cx, false);
        self.notice(cx, "");
        self.notify_script_visibility(cx, self.script_visible);
        if record && let Some(info) = &self.about {
            self.view.mini_app_library(cx, ids!(library)).record(&account, &info.id);
        }
        Ok(())
    }
    fn render(&mut self, cx: &mut Cx) -> Result<(), String> {
        match self.render_source(cx) {
            Err(_) if !self.startup_failed => Err(self.fail_startup(cx)),
            result => result,
        }
    }

    fn render_source(&mut self, cx: &mut Cx) -> Result<(), String> {
        let package = self.package.as_ref().ok_or("No package")?;
        if package.script {
            let origin = self.assets.as_ref().map(octosense_app_contract::AssetServer::origin);
            let source = package.resolved_script_source(origin).into_owned();
            return self.install_script_source(cx, &source);
        }
        if package.source.trim().is_empty() { return Err("Empty card".into()); }
        let report = octoscript_ui_l0::realize_with_state(
            &package.source,
            &self.data,
            &self.state,
            Default::default(),
        );
        report.complete_root()?;
        self.state.prune(&report.live_keys);
        for (field, value) in report.captured {
            self.state
                .set_cell(octoscript_ui_l0::CARD_STATE_KEY, &field, value);
        }
        let card = super::presentation::prepare(
            &package.source,
            &self.data,
            &self.state,
            &package.root.join("kit"),
            &crate::theme::snapshot(cx),
        )?;
        let ui = super::presentation::embedded_ui(card)?;
        // NAV belongs to this isolate and enters the same authenticated queue
        // as imperative host.request calls. No global Notify event is trusted.
        let body = format!(
            "let NAV = fn(t, v=\"\") {{ host.request(\"rinx.event\", {{route:t, value:v}}, fn(r){{}}) }}\nwidth:Fill height:Fill flow:Down\n{ui}"
        );
        self.install_card_source(cx, &body, true)
    }
    fn begin_room_picker(&mut self, cx: &mut Cx, args: Value, reply: (usize, u64)) -> Result<(), String> {
        if args != json!({}) || self.execution_confirmation.is_some() || self.reauthentication.is_some() || self.project_room_reply.is_some() || self.provider_confirmation.is_some() || self.grant_confirmation.is_some() || self.adoption_confirmation.is_some() {
            return Err("A room selection is already open or the request is invalid".into());
        }
        let account = crate::sliding_sync::current_user_id().ok_or("Not logged in")?;
        let lease = self.lease.as_ref().ok_or("Mini app is closed")?;
        lease.authorize(account.as_str(), "palpo.projects.select_room", None)?;
        if lease.identity().app != super::palpo::APP_ID {
            return Err("Room selection belongs to the Palpo app".into());
        }
        let client = crate::sliding_sync::get_client().ok_or("Not logged in")?;
        self.project_rooms = client.joined_rooms().into_iter().filter(|r| eligible_project_room(r, account.as_ref())).map(|room| {
            let name = room.cached_display_name().map(|s| s.to_string()).or_else(|| room.name())
                .unwrap_or_else(|| room.room_id().to_string());
            (name, room.room_id().to_string())
        }).collect();
        self.project_rooms.sort_by(|a,b| a.0.to_lowercase().cmp(&b.0.to_lowercase()).then(a.1.cmp(&b.1)));
        let mut labels = vec!["Choose a room".to_owned()];
        labels.extend(self.project_rooms.iter().map(|(name,_)| name.clone()));
        let dropdown = self.view.drop_down(cx, ids!(project_room_picker.rooms));
        dropdown.set_labels(cx, labels);
        dropdown.set_selected_item(cx, 0);
        self.present_selected_room(cx, 0);
        self.project_room_reply = Some(reply);
        self.view.view(cx, ids!(app_content)).set_visible(cx, false);
        self.view.view(cx, ids!(project_room_picker)).set_visible(cx, true);
        self.view.redraw(cx);
        Ok(())
    }
    fn present_selected_room(&self, cx: &mut Cx, index: usize) {
        let text = index.checked_sub(1).and_then(|i| self.project_rooms.get(i))
            .map(|(name, id)| format!("{name}\n{id}"))
            .unwrap_or_else(|| if self.project_rooms.is_empty() { "No private, unencrypted rooms created by you are available.".into() } else { String::new() });
        self.view.label(cx, ids!(project_room_picker.selected_room)).set_text(cx, &text);
    }
    fn finish_room_picker(&mut self, cx: &mut Cx, selected: bool) {
        let Some((heap, id)) = self.project_room_reply else { return; };
        let account = crate::sliding_sync::current_user_id();
        let authorized = self.lease.as_ref().zip(account.as_ref()).is_some_and(|(lease,account)|
            lease.authorize(account.as_str(), "palpo.projects.select_room", None).is_ok());
        if !authorized { self.stop(cx); return; }
        let value = if selected {
            let index = self.view.drop_down(cx, ids!(project_room_picker.rooms)).selected_item();
            let Some((name,room)) = index.checked_sub(1).and_then(|i| self.project_rooms.get(i)) else {
                self.notice(cx, "Choose a room before continuing."); return;
            };
            let joined = crate::sliding_sync::get_client().is_some_and(|client|
                client.joined_rooms().iter().any(|r| r.room_id().as_str() == room && account.as_ref().is_some_and(|a| eligible_project_room(r, a.as_ref()))));
            if !joined { self.notice(cx, "Room membership changed. Cancel and choose again."); return; }
            json!({"cancelled":false,"name":name,"roomId":room})
        } else { json!({"cancelled":true}) };
        self.project_room_reply = None;
        self.project_rooms.clear();
        self.close_sheet_dropdowns(cx);
        self.view.view(cx, ids!(project_room_picker)).set_visible(cx, false);
        self.sync_canvas(cx);
        splash_host_respond(cx, heap, id, Ok(&value.to_string()));
        self.view.redraw(cx);
    }

    fn dispatch(
        &mut self,
        service: &str,
        args: Value,
        reply: Option<(usize, u64)>,
        target: Option<String>,
    ) -> Result<(), String> {
        if target.is_some() && self.pending.entries.iter().any(|(_, p)| p.target == target) {
            return Err("This action is already running".into());
        }
        if service == crate::host::hagency::tool_approvals::OPEN && !cfg!(feature = "agent_chat") {
            return Err("tool_approval_navigation_unavailable".into());
        }
        let limit = if self.hagency.is_some() { 32 } else { 16 };
        if self.pending.len() >= limit {
            return Err(format!("Mini app already has {limit} pending requests"));
        }
        let lease = self.lease.clone().ok_or("Mini app is closed")?;
        let account = crate::sliding_sync::current_user_id().ok_or("Not logged in")?;
        lease.authorize(account.as_str(), service, None)?;
        rinx_miniapp_core::validate_arguments(&args)?;
        let (tx, rx) = mpsc::sync_channel(128);
        if service.starts_with("matrix.") {
            let service = service.to_owned();
            crate::sliding_sync::spawn_async_task(async move {
                let result = super::matrix_request(lease, service, args).await;
                let _ = tx.try_send(ServiceEvent::Complete(result));
                SignalToUI::set_ui_signal();
            });
        } else if octosense_app_contract::hagency::SERVICES.contains(&service) {
            let host = self.hagency.clone().ok_or("Hagency session is unavailable")?;
            let service = service.to_owned();
            let connect = (PHONE && service == "hagency.session").then(Instant::now);
            crate::sliding_sync::spawn_async_task(async move {
                let result = host.request(lease, &service, args).await;
                if let Some(start) = connect {
                    log!("Hagency connect request={} host_ms={} ok={}",
                        reply.map_or(0, |(_, id)| id), start.elapsed().as_millis(), result.is_ok());
                }
                if let Err(code) = &result {
                    log!("Hagency mini app request failed: service={} code={}", service, code);
                }
                let _ = tx.try_send(ServiceEvent::Complete(result));
                SignalToUI::set_ui_signal();
            });
        } else if octosense_app_contract::palpo::SERVICES.contains(&service) {
            let host = self.palpo.clone().ok_or("Palpo session is unavailable")?;
            let service = service.to_owned();
            crate::sliding_sync::spawn_async_task(async move {
                let result = super::palpo::request(host, lease, service, args).await;
                let _ = tx.try_send(ServiceEvent::Complete(result));
                SignalToUI::set_ui_signal();
            });
        } else if octosense_app_peers::OCTOS_SERVICES.contains(&service) {
            let unavailable = self
                .octos_unavailable
                .clone()
                .unwrap_or_else(|| "The assistant is unavailable".into());
            self.provider
                .as_ref()
                .ok_or(unavailable)?
                .request(lease, service, args, tx)?;
        } else {
            return Err(format!("No adapter for {service}"));
        }
        self.pending.push(Pending {
            reply,
            target,
            receiver: rx,
            started: Instant::now(),
            turn: service == "octos.turn.start",
            navigation: HostNavigation::for_service(service),
        });
        Ok(())
    }
    fn binding(
        &mut self,
        _cx: &mut Cx,
        call: Call,
        key: &str,
        payload: &Value,
    ) -> Result<(), String> {
        let args = super::package::arguments(&call.args, &self.data, &self.state, key, payload)?;
        self.dispatch(&call.service, args, None, Some(call.target))
    }
    fn event(&mut self, cx: &mut Cx, args: Value) -> Result<(), String> {
        let route = args["route"].as_str().ok_or("Missing event route")?;
        let mut event: Value = serde_json::from_str(
            route
                .strip_prefix("l0:")
                .ok_or("Unknown navigation event")?,
        )
        .map_err(|e| e.to_string())?;
        if event["v"] == "$$" {
            event["v"] = args["value"].clone();
        }
        let key = event["k"].as_str().ok_or("Missing instance key")?;
        let name = event["e"].as_str().ok_or("Missing event name")?;
        let package = self.package.as_ref().ok_or("No package")?;
        if package.script {
            return Err("L0 events are not available to main.splash apps".into());
        }
        let changed = octoscript_ui_l0::dispatch_with_data(
            &package.source,
            &mut self.state,
            key,
            name,
            Some(&event["v"]),
            &self.data,
        );
        let call = package.bindings.events.get(name).cloned();
        if changed {
            self.render(cx)?;
        }
        if let Some(call) = call {
            self.binding(cx, call, key, &event["v"])?;
        }
        Ok(())
    }
    /// Open an existing native management surface without exposing a mutation
    /// or accepting arbitrary room/project IDs from the script.
    fn open_hagency_navigation(&mut self, cx: &mut Cx, args: Value) -> Result<(), String> {
        let account = crate::sliding_sync::current_user_id().ok_or("Not logged in")?;
        let lease = self.lease.as_ref().ok_or("Mini app is closed")?;
        lease.authorize(account.as_str(), "hagency.navigation.open", None)?;
        if self.hagency.is_none() || self.package.as_ref().and_then(|p| p.builtin_id()) != Some(octosense_app_contract::hagency::APP_ID) {
            return Err("management_navigation_unavailable".into());
        }
        let args = args.as_object().ok_or("invalid_management_navigation")?;
        if matches!(args.get("destination").and_then(Value::as_str), Some("owner_approvals_ready" | "owner_approvals_rejected")) {
            return self.finish_owner_approvals(cx, args, account.as_str());
        }
        let action = match (args.get("destination").and_then(Value::as_str), args.len()) {
            (Some("matrix_workspaces"), 1) => crate::hagency::ui::HagencyAction::OpenProjects,
            (Some("local_agents"), 1) => crate::hagency::ui::HagencyAction::OpenAgents,
            // The Hosting page of this surface, as its Hosting tab opens it.
            (Some("hosting"), 1) => {
                cx.action(super::surface::ShowHosting);
                return Ok(());
            }
            // The script's "Create agent" buttons and the first-run route open
            // the native Create agent dialog.
            (Some("new_local_agent"), 1) => {
                cx.action(crate::hagency::create_agent::CreateAgentAction::Open);
                return Ok(());
            }
            // The first-run route opens the dialog only for an account known
            // to have no Agent yet; an account whose Agents are not listed
            // yet, or that has one, stays on the page.
            (Some("first_local_agent"), 1) => {
                if crate::hagency::agent_presence::needs_first_agent() {
                    cx.action(crate::hagency::create_agent::CreateAgentAction::Open);
                }
                return Ok(());
            }
            // Navigation only: the panel opens the Agent only if this owner has it.
            (Some("local_agent"), 2) => {
                let agent_id = args.get("agentId").and_then(Value::as_str)
                    .filter(|id| (1..=128).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'))
                    .ok_or("invalid_management_navigation")?;
                crate::hagency::ui::HagencyAction::OpenAgent { agent_id: agent_id.into() }
            }
            _ => return Err("invalid_management_navigation".into()),
        };
        cx.action(action);
        Ok(())
    }
    fn pump(&mut self, cx: &mut Cx) {
        self.pump_owner_approvals(cx);
        let Some(mut lease) = self.lease.clone() else {
            return;
        };
        let account = crate::sliding_sync::current_user_id();
        let account = account.as_deref().map(|id| id.as_str()).unwrap_or_default();
        if lease.check(account).is_err() {
            let natural_expiry = Instant::now() >= lease.expires()
                && self.renewed.is_none_or(|at| at.elapsed() >= Duration::from_secs(60));
            if natural_expiry { self.renewed = Some(Instant::now()); }
            let next = self.package.as_ref().filter(|p| natural_expiry && p.unchanged().is_ok())
                .and_then(|package| {
                    if lease.identity().app != package.manifest.id { return None; }
                    if self.is_builtin_panel() {
                        if lease.identity().room.is_some() || !self.reviewed_room.is_empty() { return None; }
                        let next = super::AUTHORITY.renew_expired(
                            &lease, account, &package.manifest.capabilities.iter().cloned().collect(),
                            &Default::default(), Instant::now() + Duration::from_secs(3600),
                        )?;
                        self.hagency.as_ref()?.renew(&next, &package.manifest.integrity.bundle_blake3).then_some(next)
                    } else if self.script_visible
                        && (package.builtin_id() == Some(crate::system_apps::SPACE_PULSE_ID) || package.is_verified())
                    {
                        super::AUTHORITY.renew_preserving_scope(
                            &lease, account, Instant::now() + Duration::from_secs(3600),
                        )
                    } else {
                        None
                    }
                });
            if let Some(next) = next {
                lease = next;
                self.pending.origin = Some(lease.clone());
                self.lease = Some(lease.clone());
            } else {
                let structured_recovery = self
                    .package
                    .as_ref()
                    .is_some_and(|p| p.is_verified() || p.builtin_id().is_some());
                self.stop(cx);
                self.startup_failed = structured_recovery;
                self.notice(cx, crate::i18n::tr(if structured_recovery {"Session ended."} else {"Session ended. Review and run again."}));
                self.present_review_controls(cx);
                return;
            }
        }
        // Defer new prompts and callbacks under the read-only page. Lease
        // expiration and account changes above must still tear down the app.
        if self.about_open { return; }
        let heap = self.view.splash(cx, ids!(card)).isolate_heap_key(cx);
        if self.provider_confirmation.as_mut().is_some_and(|pending|pending.consent.poll()) {
            self.reply_ceiling(cx);
            self.present_provider_confirmation(cx);
            self.request_confirmation_redraw(cx);
        }
        if self.provider_confirmation.as_ref().is_some_and(|p| p.consent.expired()) {
            self.finish_provider_confirmation(cx, false);
        }
        self.poll_execution_confirmation(cx);
        self.poll_grant_confirmation(cx);
        self.poll_adoption_confirmation(cx);
        let owned_heaps: Vec<_> = heap.into_iter().collect();
        let mut responded = self.drain_splash_requests(cx, &owned_heaps);
        let mut updates = Vec::new();
        self.pending.entries.retain_mut(|(origin, pending)| {
            if !PendingQueue::current(origin, Some(&lease), account) {
                return false;
            }
            let mut done = false;
            loop {
                match pending.receiver.try_recv() {
                    Ok(event) => {
                        let complete = matches!(event, ServiceEvent::Complete(_));
                        updates.push((origin.clone(), pending.reply, pending.target.clone(), pending.turn, pending.navigation, pending.started, event));
                        if complete {
                            done = true;
                            break;
                        }
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        updates.push((origin.clone(),
                            pending.reply,
                            pending.target.clone(),
                            pending.turn,
                            pending.navigation,
                            pending.started,
                            ServiceEvent::Complete(Err(
                                "Service connection closed before completing".into(),
                            )),
                        ));
                        done = true;
                        break;
                    }
                }
            }
            if !done && pending.started.elapsed() > Duration::from_secs(185) {
                updates.push((origin.clone(),
                    pending.reply,
                    pending.target.clone(),
                    pending.turn,
                    pending.navigation,
                    pending.started,
                    ServiceEvent::Complete(Err("Service timed out".into())),
                ));
                done = true;
            }
            !done
        });
        let mut redraw = false;
        for (lease, reply, target, turn, navigation, started, event) in updates {
            if !PendingQueue::current(&lease, self.lease.as_ref(), account) {
                continue;
            }
            let (complete, mut result) = match event {
                ServiceEvent::Data(v) => (false, Ok(v)),
                ServiceEvent::Complete(r) => (true, r),
            };
            if complete {
                if let Some(navigation) = navigation {
                    result = result.and_then(|value| {
                        let account = &lease.identity().account;
                        match navigation {
                            HostNavigation::Palpo(super::palpo::PalpoNavigation::Signup) => {
                                let target = super::palpo::SignupApprovalTarget::from_reply(&value, account)?;
                                cx.action(MiniAppsAction::OpenSignupApproval(target));
                                Ok(json!({"opened": true}))
                            }
                            HostNavigation::Palpo(super::palpo::PalpoNavigation::AgentChat) => {
                                let target = super::palpo::AgentChatTarget::from_reply(&value, account)?;
                                cx.action(MiniAppsAction::OpenAgentChat(target));
                                Ok(json!({"requested": true}))
                            }
                            HostNavigation::Palpo(super::palpo::PalpoNavigation::ActionsRoom) => {
                                let target = super::palpo::ActionsRoomTarget::from_reply(&value, account)?;
                                cx.action(MiniAppsAction::OpenActionsRoom(target));
                                Ok(json!({"requested": true}))
                            }
                            HostNavigation::ToolApprovals => {
                                lease.authorize(account, crate::host::hagency::tool_approvals::OPEN, None)?;
                                let target = crate::host::hagency::tool_approvals::ToolApprovalTarget::from_reply(&value, account)?;
                                cx.action(MiniAppsAction::OpenToolApprovals(target));
                                Ok(json!({"requested":true}))
                            }
                        }
                    });
                }
            }
            if !complete {
                if let Ok(value) = &result {
                    let event = &value["event"];
                    if event["kind"] == "approval_requested" {
                        if let Some(id) = event["approval_id"].as_str() {
                            if !self.approvals.iter().any(|a| a.id == id) {
                                self.approvals.push_back(Approval {
                                    id: id.to_owned(),
                                    message: format!(
                                        "Octos tool approval: {}\n{}",
                                        event["title"].as_str().unwrap_or("Tool request"),
                                        event["body"].as_str().unwrap_or("")
                                    ),
                                });
                            }
                            self.show_approval(cx);
                        }
                    }
                }
            }
            if let Some(target) = target {
                let value = match &result {
                    Ok(v) => json!({"is_ok":true,"data":v}),
                    Err(e) => json!({"is_ok":false,"error":e}),
                };
                self.data[&target] = value;
                redraw = true;
            }
            if complete {
                if turn {
                    self.approvals.clear();
                    self.show_approval(cx);
                }
                if let Some((heap, req)) = reply {
                    let text = result.as_ref().map(|v| v.to_string());
                    let callback = (PHONE && self.hagency.is_some()).then(Instant::now);
                    splash_host_respond(cx, heap, req, text.as_deref().map_err(|e| e.as_str()));
                    if let Some(at) = callback
                        && (started.elapsed() >= Duration::from_secs(1) || at.elapsed() >= Duration::from_millis(100))
                    {
                        log!("Hagency slow response request={} dispatch_to_ui_ms={} callback_ms={}",
                            req, at.duration_since(started).as_millis(), at.elapsed().as_millis());
                    }
                    responded = true;
                }
                if let Err(error) = result && (reply.is_none() || self.hagency.is_none()) {
                    self.notice(cx, &error);
                }
            }
        }
        if responded {
            // Run Splash host-response callbacks and immediately dispatch any
            // follow-up host.request calls (including inline ReadCache hits) in
            // the same tick so multi-hop waterfalls finish without frame gaps.
            for _ in 0..8 {
                cx.handle_script_tasks();
                if !self.drain_splash_requests(cx, &owned_heaps) {
                    break;
                }
            }
            cx.handle_script_tasks();
            self.view.redraw(cx);
        }
        if redraw {
            if let Err(e) = self.render(cx) {
                self.notice(cx, &e);
            }
        }
    }
    fn drain_splash_requests(&mut self, cx: &mut Cx, owned_heaps: &[usize]) -> bool {
        let requests = take_splash_host_requests_for(owned_heaps);
        if requests.is_empty() {
            return false;
        }
        let mut replied_inline = false;
        for req in requests {
            if req.app_tag != self.tag { continue; }
            let result = rinx_miniapp_core::parse_arguments(&req.args_json).and_then(|args| {
                if pool_needs_a_computer(&req.service, PHONE) {
                    return Err("pool_needs_computer".into());
                }
                if req.service == "hagency.navigation.open" {
                    self.open_hagency_navigation(cx, args)
                } else if reauthentication_ui::is_service(&req.service) {
                    if let Some(h) = &self.hagency { h.invalidate_read_cache(); }
                    self.begin_reauthentication(cx,args,(req.heap_key,req.req_id))
                } else if req.service == crate::host::hagency::execution::REVIEW || req.service == crate::host::hagency::execution::RESUME {
                    if let Some(h) = &self.hagency { h.invalidate_read_cache(); }
                    self.begin_execution_confirmation(cx,&req.service,args,(req.heap_key,req.req_id))
                } else if req.service == "hagency.onboarding.review" {
                    if let Some(h) = &self.hagency { h.invalidate_read_cache(); }
                    self.begin_adoption_confirmation(cx, args, (req.heap_key, req.req_id))
                } else if req.service == crate::host::hagency::grants::REVIEW_GRANT {
                    if let Some(h) = &self.hagency { h.invalidate_read_cache(); }
                    self.begin_grant_confirmation(cx, args, (req.heap_key, req.req_id))
                } else if crate::host::hagency::web_connections::is_consent(&req.service) || req.service == crate::host::hagency::enrollment::ENROLL || req.service == crate::host::hagency::resource_edit::EDIT || req.service == crate::host::hagency::resource_create::CREATE || [crate::host::hagency::personal_configuration::MODEL,crate::host::hagency::personal_configuration::WORKSPACE,crate::host::hagency::personal_configuration::RULES].contains(&req.service.as_str()) {
                    if let Some(h) = &self.hagency { h.invalidate_write(&req.service); }
                    self.begin_provider_confirmation(cx, &req.service, args, (req.heap_key, req.req_id))
                } else if req.service == "palpo.projects.select_room" {
                    self.begin_room_picker(cx, args, (req.heap_key, req.req_id))
                } else if req.service == "rinx.event" {
                    self.event(cx, args)
                } else if req.service == super::space_pulse::CLIPBOARD_COPY_SERVICE {
                    let payload = self.handle_clipboard_copy(cx, args)?;
                    let text = payload.to_string();
                    splash_host_respond(cx, req.heap_key, req.req_id, Ok(&text));
                    replied_inline = true;
                    Ok(())
                } else if req.service == super::space_pulse::REFRESH_ROOMS_SERVICE {
                    let payload = self.handle_space_pulse_refresh_rooms(cx)?;
                    let text = payload.to_string();
                    splash_host_respond(cx, req.heap_key, req.req_id, Ok(&text));
                    replied_inline = true;
                    Ok(())
                } else if req.service == super::space_pulse::HAGENCY_SERVICE {
                    self.dispatch_space_pulse_hagency(Some((req.heap_key, req.req_id)))
                } else if HostNavigation::for_service(&req.service).is_none()
                    && let Some(cached) = self
                        .hagency
                        .as_ref()
                        .zip(self.lease.as_ref())
                        .and_then(|(host, lease)| host.try_read_cached_sync(lease, &req.service, &args))
                {
                    let connect = (PHONE && req.service == "hagency.session").then(Instant::now);
                    splash_host_respond(cx, req.heap_key, req.req_id, Ok(&cached));
                    if let Some(start) = connect {
                        log!("Hagency connect request={} cached=true callback_ms={}", req.req_id, start.elapsed().as_millis());
                    }
                    replied_inline = true;
                    Ok(())
                } else {
                    self.dispatch(&req.service, args, Some((req.heap_key, req.req_id)), None)
                }
            });
            if req.service == "hagency.navigation.open" {
                log!("Hagency navigation {}: {:?}", req.args_json, result);
            }
            if req.service == "rinx.event" || req.service == "hagency.navigation.open" || result.is_err() {
                splash_host_respond(
                    cx,
                    req.heap_key,
                    req.req_id,
                    result.as_ref().map(|_| "{}").map_err(String::as_str),
                );
                replied_inline = true;
                let is_space_pulse = self.package.as_ref().and_then(Package::builtin_id)
                    == Some(crate::system_apps::SPACE_PULSE_ID);
                if let Err(e) = result && self.hagency.is_none() && !is_space_pulse {
                    self.notice(cx, &e);
                }
            }
        }
        replied_inline
    }
}
impl MiniAppsPanel {
    /// Pure eligibility predicate for built-in Space Pulse multi-room access:
    /// only joined Spaces and non-DM, non-Moments group/project rooms are allowed.
    fn space_pulse_room_allowed(
        joined: bool,
        is_moments: bool,
        direct_targets_len: usize,
        rooms_list_is_direct: Option<bool>,
    ) -> bool {
        joined
            && !is_moments
            && direct_targets_len == 0
            && rooms_list_is_direct != Some(true)
    }

    /// Resolve initial Lease room allowlist. External packages always receive
    /// only their explicit room (empty when `None`); built-in Space Pulse bound
    /// to an explicit single room stays scoped to that single room.
    fn resolve_allowed_rooms(
        builtin_id: Option<&str>,
        room: Option<&str>,
        joined_non_dm_rooms: impl FnOnce() -> std::collections::BTreeSet<String>,
    ) -> std::collections::BTreeSet<String> {
        if builtin_id == Some(crate::system_apps::SPACE_PULSE_ID) && room.is_none() {
            joined_non_dm_rooms()
        } else {
            room.map(ToOwned::to_owned).into_iter().collect()
        }
    }

    fn joined_space_and_group_room_ids(cx: &mut Cx) -> std::collections::BTreeSet<String> {
        let rooms_list = cx
            .has_global::<crate::home::rooms_list::RoomsListRef>()
            .then(|| cx.get_global::<crate::home::rooms_list::RoomsListRef>().clone());
        crate::sliding_sync::get_client()
            .map(|client| {
                client
                    .joined_rooms()
                    .into_iter()
                    .filter(|room| {
                        let is_direct = rooms_list
                            .as_ref()
                            .and_then(|list| list.is_direct_room(&room.room_id().to_owned()));
                        Self::space_pulse_room_allowed(
                            room.state() == matrix_sdk::RoomState::Joined,
                            crate::moments::is_moments(room),
                            room.direct_targets_length(),
                            is_direct,
                        )
                    })
                    .map(|room| room.room_id().to_string())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn interactive(&self) -> bool {
        self.open && self.script_visible && !self.about_open && !self.more_open && !self.has_native_prompt()
            && self.owner_approvals.is_none() && self.approvals.is_empty()
    }
    fn track_interaction(&mut self, cx: &Cx, event: &Event, rect: Rect) {
        if self.lease.is_some() && self.interactive() && rect.size.x > 0. && rect.size.y > 0. {
            let gesture = match event {
                Event::MouseDown(e) => rect.contains(e.abs),
                Event::TouchUpdate(e) => e.touches.iter().any(|t|
                    matches!(t.state, makepad_widgets::event::TouchState::Start) && rect.contains(t.abs)),
                Event::KeyDown(e) => !e.is_repeat && cx.key_focus().is_valid(cx)
                    && rect.contains(cx.key_focus().rect(cx).pos),
                _ => false,
            };
            if gesture { self.last_user_interaction = Some(Instant::now()); }
        }
    }
    fn clipboard_gesture(&self) -> bool {
        self.interactive() && self.last_user_interaction.is_some_and(|at| at.elapsed() <= Duration::from_secs(3))
    }

    fn clipboard_text<'a>(&self, account: Option<&str>, args: &'a Value) -> Result<&'a str, String> {
        let package = self.package.as_ref().ok_or("No package")?;
        if package.builtin_id().is_none() && !self.clipboard_gesture() {
            return Err("Clipboard requires a recent interaction with this app".into());
        }
        if !package.policy.allows("clipboard") {
            return Err("Mini app was not granted clipboard".into());
        }
        let lease = self.lease.as_ref().ok_or("Mini app is closed")?;
        lease.authorize(account.ok_or("Not logged in")?, "clipboard", None)?;
        let text = args
            .get("text")
            .and_then(Value::as_str)
            .ok_or("Missing clipboard text")?;
        if text.len() > super::space_pulse::MAX_CLIPBOARD_BYTES {
            return Err("Clipboard text exceeds 64 KiB limit".into());
        }
        Ok(text)
    }

    fn handle_clipboard_copy(&self, cx: &mut Cx, args: Value) -> Result<Value, String> {
        let account = crate::sliding_sync::current_user_id();
        let text = self.clipboard_text(account.as_ref().map(|id| id.as_str()), &args)?;
        cx.copy_to_clipboard(text);
        Ok(json!({ "copied": true }))
    }

    /// Refresh a Space Pulse lease's room set without ever widening a lease
    /// that was explicitly bound to a single room.
    fn refresh_space_pulse_lease(
        lease: &Lease,
        joined_non_dm_rooms: impl FnOnce() -> std::collections::BTreeSet<String>,
    ) -> (Lease, usize) {
        if lease.identity().room.is_some() {
            return (lease.clone(), 1);
        }
        let rooms = joined_non_dm_rooms();
        let count = rooms.len();
        (lease.with_rooms(rooms), count)
    }

    fn handle_space_pulse_refresh_rooms(&mut self, cx: &mut Cx) -> Result<Value, String> {
        if self.package.as_ref().and_then(Package::builtin_id)
            != Some(crate::system_apps::SPACE_PULSE_ID)
        {
            return Err("space_pulse_builtin_required".into());
        }
        let lease = self.lease.as_ref().ok_or("Mini app is closed")?;
        let account = crate::sliding_sync::current_user_id().ok_or("Not logged in")?;
        lease.check(account.as_str())?;
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let (updated, count) = Self::refresh_space_pulse_lease(lease, || {
            Self::joined_space_and_group_room_ids(cx)
        });
        self.pending.origin = Some(updated.clone());
        self.lease = Some(updated);
        Ok(json!({ "roomCount": count, "nowMs": now_ms }))
    }

    fn dispatch_space_pulse_hagency(
        &mut self,
        reply: Option<(usize, u64)>,
    ) -> Result<(), String> {
        if self.package.as_ref().and_then(Package::builtin_id)
            != Some(crate::system_apps::SPACE_PULSE_ID)
        {
            return Err("space_pulse_builtin_required".into());
        }
        if self.pending.len() >= 16 {
            return Err("Mini app already has 16 pending requests".into());
        }
        let lease = self.lease.clone().ok_or("Mini app is closed")?;
        let account = crate::sliding_sync::current_user_id().ok_or("Not logged in")?;
        lease.check(account.as_str())?;
        let (tx, rx) = mpsc::sync_channel(4);
        let session = self.pulse_session.clone();
        crate::sliding_sync::spawn_async_task(async move {
            let result = super::space_pulse::fetch_hagency_snapshot(lease, session).await;
            let _ = tx.try_send(ServiceEvent::Complete(result));
            SignalToUI::set_ui_signal();
        });
        self.pending.push(Pending {
            reply,
            target: None,
            receiver: rx,
            started: Instant::now(),
            turn: false,
            navigation: None,
        });
        Ok(())
    }

    fn notify_script_visibility(&mut self, cx: &mut Cx, visible: bool) {
        self.script_visible = visible;
        let visible = visible && !self.about_open;
        if !visible { self.last_user_interaction = None; }
        if !self.open || self.lease.is_none() || !self.package.as_ref().is_some_and(|p| p.script) {
            return;
        }
        let state = if visible { "visible" } else { "hidden" };
        if self.view.splash(cx, ids!(card)).call_script_fn_with_strings(
            cx, id!(on_app_visibility_changed), &[state],
        ) {
            self.reply_redraw = cx.new_next_frame();
        }
    }
}
impl Widget for MiniAppsPanel {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        if !self.open {
            if self.parked_reclaim_timer.is_event(event).is_some() {
                self.parked_reclaim_timer = Timer::empty();
            }
            if self.sweep_parked(cx, Instant::now()) {
                self.end_instance(cx);
            }
            return;
        }
        if matches!(event, Event::MouseDown(_) | Event::TouchUpdate(_) | Event::KeyDown(_)) {
            let rect = self.view.widget(cx, ids!(app_content)).area().clipped_rect(cx);
            self.track_interaction(cx, event, rect);
        }
        if matches!(event, Event::Signal) { self.pump_import(cx); }
        self.advance_opening(cx, event);
        // Desktop focus is routed by the exact mini-app window host. On mobile
        // the retained panel follows the application's foreground lifecycle.
        #[cfg(any(target_os = "android", target_os = "ios", target_env = "ohos"))]
        match event {
            Event::Background => self.notify_script_visibility(cx, false),
            Event::Foreground => self.notify_script_visibility(cx, true),
            _ => {}
        }
        let has_modal = self.provider_confirmation.is_some()
            || self.execution_confirmation.is_some()
            || self.grant_confirmation.is_some()
            || self.adoption_confirmation.is_some()
            || self.reauthentication.is_some()
            || self.owner_approvals.is_some();
        let is_hover_move = matches!(event, Event::MouseMove(_));
        if !is_hover_move || has_modal || !self.pending.is_empty() {
            self.refresh_script_language(cx, crate::i18n::language());
            if std::mem::take(&mut self.restyle_card) {
                if let Err(error) = self.render(cx) { self.notice(cx, &error); }
            }
            if has_modal {
                self.poll_execution_confirmation(cx);
                self.poll_grant_confirmation(cx);
                self.poll_adoption_confirmation(cx);
            }
        }
        if (self.more_open || self.about_open) && matches!(event, Event::KeyUp(KeyEvent { key_code: KeyCode::Escape, .. })) {
            self.navigate_back(cx);
            return;
        }
        if has_modal && (self.execution_key(cx,event) || self.reauthentication_key(cx,event) || self.adoption_key(cx,event) || self.grant_key(cx,event) || self.ceiling_key(cx,event) || self.provider_key(cx,event)) {return;}
        if self.modal_host
            && (self.edge_back_touch.update(event, self.view.area().rect(cx))
                || matches!(event, Event::Scroll(e) if self.back_swipe.update(e)))
        {
            if self.more_open {
                self.set_more_open(cx, false);
                return;
            }
            if self.navigate_back(cx) {
                cx.action(MiniAppsAction::Close);
            }
            return;
        }
        if self.more_open {
            self.view.view(cx, ids!(more_sheet)).handle_event(cx, event, scope);
        } else if self.about_open {
            self.view.view(cx, ids!(header)).handle_event(cx, event, scope);
            self.view.view(cx, ids!(about_view)).handle_event(cx, event, scope);
        } else {
            self.view.handle_event(cx, event, scope);
        }
        if self.confirmation_redraw.is_event(event).is_some() {
            self.confirmation_redraw = NextFrame::default();
            self.redraw_confirmation_pass(cx);
        }
        if self.reply_redraw.is_event(event).is_some() {
            self.reply_redraw = NextFrame::default();
            self.view.redraw(cx);
        }
        if self.people_search_timer.is_event(event).is_some() {
            self.people_search_timer = Timer::empty();
            if self.grant_confirmation.is_some() {
                self.grant_add_person(cx);
            }
        }
        if let Event::Actions(actions) = event {
            if self.view.button(cx, ids!(capsule.more)).clicked(actions) {
                let open = !self.more_open;
                self.set_more_open(cx, open);
                return;
            }
            if self.view.button(cx, ids!(capsule.close)).clicked(actions) {
                self.set_more_open(cx, false);
                self.cancel_hub_start(cx);
                cx.action(MiniAppsAction::Close);
                return;
            }
            if self.view.button(cx, ids!(header.back)).clicked(actions) {
                self.set_more_open(cx, false);
                if self.navigate_back(cx) { cx.action(MiniAppsAction::Close); }
                return;
            }
            if self.more_open {
                if self.view.button(cx, ids!(more_backdrop)).clicked(actions)
                    || self.view.button(cx, ids!(more_cancel)).clicked(actions)
                {
                    self.set_more_open(cx, false);
                } else if self.view.button(cx, ids!(more_reload)).clicked(actions) {
                    self.set_more_open(cx, false);
                    self.reload_current_surface(cx);
                } else if self.view.button(cx, ids!(more_about)).clicked(actions) {
                    self.open_about(cx);
                } else if self.view.button(cx, ids!(more_all_apps)).clicked(actions) {
                    self.set_more_open(cx, false);
                    self.show_catalog(cx);
                } else if self.view.button(cx, ids!(more_hub)).clicked(actions) {
                    self.set_more_open(cx, false);
                    self.show_hub(cx);
                } else if self.view.button(cx, ids!(more_developer)).clicked(actions) {
                    let from_hub = self.showing_hub;
                    self.set_more_open(cx, false);
                    if self.package.is_some() || self.opening.is_some() || self.hub_start.is_some() || self.direct_agent {
                        self.direct_agent = false;
                        self.stop(cx);
                        self.package = None;
                        self.palpo_action = None;
                        self.review_notice.clear();
                        self.reviewed_room.clear();
                        self.import_rooms.clear();
                        self.publish_to_assistant();
                    }
                    self.return_to_hub = from_hub;
                    self.show_import(cx);
                }
                return;
            }
            if self.opening.is_some() { return; }
            if self.about_open {
                self.about_actions(cx, actions);
                return;
            }
            if self.reauthentication.is_some() {
                if self.view.button(cx,ids!(account_confirmation.buttons.cancel)).clicked(actions){self.finish_reauthentication(cx,false);}
                else if self.view.button(cx,ids!(account_confirmation.buttons.confirm)).clicked(actions){self.finish_reauthentication(cx,true);}
                return;
            }
            if self.execution_confirmation.is_some() {
                if self.view.button(cx,ids!(execution_confirmation.buttons.cancel)).clicked(actions){self.close_execution_confirmation(cx);}
                else if self.view.button(cx,ids!(execution_confirmation.buttons.primary)).clicked(actions){self.execution_primary(cx);}
                else if self.view.button(cx,ids!(execution_confirmation.buttons.recover)).clicked(actions){self.execution_recover(cx);}
                else if self.view.button(cx,ids!(execution_confirmation.sheet_scroll.toggle_details)).clicked(actions){self.execution_details(cx);}
                return;
            }
            if self.adoption_confirmation.is_some() {
                if self.view.button(cx,ids!(adoption_confirmation.buttons.cancel)).clicked(actions) {self.close_adoption_confirmation(cx);}
                else if self.view.button(cx,ids!(adoption_confirmation.buttons.primary)).clicked(actions) {self.adoption_primary(cx);}
                else if self.view.button(cx,ids!(adoption_confirmation.buttons.recover)).clicked(actions) {self.adoption_recover(cx);}
                return;
            }
            // A headless preview of the grant window takes the same taps; it has no flow.
            #[cfg(any(test, feature = "onboarding-test-support"))]
            if self.grant_confirmation.is_none() && self.preview_grant_actions(cx, actions) {
                return;
            }
            if self.grant_confirmation.is_some() {
                self.capture_grant_choices(cx);
                let add_field = self.view.text_input(cx, ids!(grant_confirmation.sheet_scroll.people.list.add.add_name));
                if self.view.button(cx,ids!(grant_confirmation.buttons.cancel)).clicked(actions) {self.close_grant_confirmation(cx);}
                else if self.view.button(cx,ids!(grant_confirmation.buttons.primary)).clicked(actions) {self.grant_primary(cx);}
                else if self.view.button(cx,ids!(grant_confirmation.sheet_scroll.actions.recover)).clicked(actions) {self.grant_recover(cx);}
                else if self.view.button(cx,ids!(grant_confirmation.sheet_scroll.actions.cancel_intent)).clicked(actions) {self.grant_cancel_intent(cx);}
                else if self.grant_calendar_actions(cx, actions) {}
                else if self.grant_renewal_actions(cx, actions) {}
                else if let Some(days) = self.grant_preset_clicked(cx,actions) {self.grant_expiry_preset(cx,days);}
                else if self.view.button(cx,ids!(grant_confirmation.sheet_scroll.sharing.sharing_row.sharing_toggle)).clicked(actions) {self.grant_sharing_toggle(cx);}
                else if self.view.button(cx,ids!(grant_confirmation.sheet_scroll.people.list.open_add.open_add_button)).clicked(actions) {self.grant_add_people(cx);}
                else if self.view.button(cx,ids!(grant_confirmation.sheet_scroll.more.more_row.more_toggle)).clicked(actions) {self.grant_disclose(cx);}
                else if self.view.button(cx,ids!(grant_confirmation.sheet_scroll.people.list.people_toggle_row.people_toggle)).clicked(actions) {self.grant_people_toggle(cx);}
                else if self.view.button(cx,ids!(grant_confirmation.sheet_scroll.people.list.add.add_button)).clicked(actions) || add_field.returned(actions).is_some() {self.grant_add_person(cx);}
                else if add_field.changed(actions).is_some() {self.grant_add_typing(cx);}
                else {
                    let mut handled = false;
                    for (index, row) in sheet_ui::CANDIDATES.iter().enumerate() {
                        let path = sheet_ui::sheet_path(id!(grant_confirmation), &[id!(sheet_scroll), id!(people), id!(list), id!(add), id!(directory), *row, id!(body), id!(add_person)]);
                        if self.view.button(cx, &path).clicked(actions) {
                            self.grant_add_candidate(cx, index);
                            handled = true;
                            break;
                        }
                    }
                    if !handled {
                        for (index, row) in sheet_ui::PEOPLE.iter().enumerate() {
                            let path = sheet_ui::sheet_path(id!(grant_confirmation), &[id!(sheet_scroll), id!(people), id!(list), *row, id!(body), id!(remove)]);
                            if self.view.button(cx, &path).clicked(actions) {self.grant_remove_person(cx, index); break;}
                        }
                    }
                }
                return;
            }
            if self.provider_confirmation.is_some() {
                self.handle_personal_controls(cx,actions);
                self.capture_ceiling_choice(cx);
                if self.view.button(cx, ids!(ceiling_confirmation.buttons.primary)).clicked(actions) {
                    self.finish_provider_confirmation(cx, true);
                } else if self.view.button(cx, ids!(ceiling_confirmation.buttons.cancel)).clicked(actions) {
                    self.finish_provider_confirmation(cx, false);
                } else if self.view.button(cx, ids!(ceiling_confirmation.sheet_scroll.more.more_row.more_toggle)).clicked(actions) {
                    if let Some(prompt) = self.provider_confirmation.as_mut().and_then(|pending| pending.consent.ceiling_mut()) {prompt.toggle_more();}
                    self.present_provider_confirmation(cx);
                    self.request_confirmation_redraw(cx);
                } else if self.view.button(cx, ids!(provider_confirmation.buttons.connect)).clicked(actions) {
                    self.finish_provider_confirmation(cx, true);
                } else if self.view.button(cx, ids!(provider_confirmation.buttons.cancel)).clicked(actions) {
                    self.finish_provider_confirmation(cx, false);
                }
                return;
            }
            if self.project_room_reply.is_some() {
                if let Some(index) = self.view.drop_down(cx, ids!(project_room_picker.rooms)).selected(actions) {
                    self.present_selected_room(cx, index);
                }
                if self.view.button(cx, ids!(project_room_picker.use_room)).clicked(actions) {
                    self.finish_room_picker(cx, true);
                } else if self.view.button(cx, ids!(project_room_picker.cancel_room)).clicked(actions) {
                    self.finish_room_picker(cx, false);
                }
            }
            if self.view.button(cx, ids!(browse_hub)).clicked(actions) {
                self.show_hub(cx);
                return;
            }
            if self.view.button(cx, ids!(hagency_cancel)).clicked(actions) {
                if self.navigate_back(cx) { cx.action(MiniAppsAction::Close); }
                return;
            }
            for action in actions {
                if !self.showing_hub { break; }
                if let Some(action) = action.downcast_ref::<LibraryAction>() {
                    if action.source() != self.view.widget(cx, ids!(library)).widget_uid() { continue; }
                    match action {
                        LibraryAction::Back(_) => { self.navigate_back(cx); }
                        LibraryAction::Developer(_) => {
                            self.return_to_hub = true;
                            self.show_import(cx);
                        }
                        LibraryAction::Article(_) => {
                            cx.action(MiniAppsAction::Close);
                            crate::system_apps::open_article(cx);
                        }
                        LibraryAction::SpacePulse(_) => {
                            self.return_to_hub = true;
                            let result = crate::system_apps::apps()
                                .iter()
                                .position(|app| app.manifest.id == crate::system_apps::SPACE_PULSE_ID)
                                .ok_or_else(|| "Unknown built-in app".to_string())
                                .and_then(|index| self.open_builtin(cx, index));
                            if let Err(error) = result {
                                self.show_hub(cx);
                                self.notice(cx, &error);
                            }
                        }
                        LibraryAction::OpenHubApp { source, app, account } => {
                            if *source == self.view.widget(cx, ids!(library)).widget_uid() {
                                self.open_hub_app(cx, app.clone(), account.clone());
                            }
                        }
                        LibraryAction::Launch(source, bundle, room, account) => {
                            if *source != self.view.widget(cx, ids!(library)).widget_uid()
                                || crate::sliding_sync::current_user_id().is_none_or(|user| user.as_str() != account)
                            { continue; }
                            self.mount_hub_bundle(cx, bundle.clone(), room.clone());
                        }
                    }
                }
            }
            if self.view.button(cx, ids!(import_app)).clicked(actions) {
                self.show_import(cx);
                return;
            }
            let list = self.view.portal_list(cx, ids!(catalog_list));
            for (index, item) in list.items_with_actions(actions) {
                if list.was_scrolling() {
                    continue;
                }
                match self.catalog_rows.get(index).cloned() {
                    Some(CatalogRow::Builtin(builtin_index)) => {
                        if item.button(cx, ids!(launch)).clicked(actions) {
                            if let Err(e) = self.open_builtin(cx, builtin_index) { self.notice(cx, &e); }
                            return;
                        }
                    }
                    Some(CatalogRow::Imported(id)) => {
                        if item.button(cx, ids!(actions.launch)).clicked(actions) {
                            if let Err(e) = self.open_imported(cx, &id) && !self.startup_failed {
                                self.show_catalog(cx);
                                self.notice(cx, import_ui::friendly_error(&e));
                            }
                            return;
                        }
                        if item.button(cx, ids!(actions.configure)).clicked(actions) {
                            if let Err(e) = self.configure_imported(cx, &id) { self.notice(cx, import_ui::friendly_error(&e)); }
                            return;
                        }
                        if item.button(cx, ids!(actions.remove)).clicked(actions) {
                            if let Err(e) = self.remove_imported(cx, &id) { self.notice(cx, import_ui::friendly_error(&e)); }
                            return;
                        }
                    }
                    Some(CatalogRow::ImportedHeader) | None => {}
                }
            }
            let approve = self
                .view
                .button(cx, ids!(approval.buttons.allow))
                .clicked(actions);
            let deny = self
                .view
                .button(cx, ids!(approval.buttons.deny))
                .clicked(actions);
            if approve || deny {
                if let (Some(approval), Some(provider), Some(lease)) = (
                    self.approvals.pop_front(),
                    self.provider.clone(),
                    self.lease.clone(),
                ) {
                    let (tx, rx) = mpsc::sync_channel(1);
                    match provider.decide(lease, &approval.id, approve, tx) {
                        Ok(()) => self.pending.push(Pending {
                            reply: None,
                            target: None,
                            receiver: rx,
                            started: Instant::now(),
                            turn: false,
                            navigation: None,
                        }),
                        Err(e) => self.notice(cx, &e),
                    }
                    self.show_approval(cx);
                }
            }
            if self.view.widget(cx, ids!(import_form)).visible() && self.lease.is_none()
                && self.hub_start.is_none() && self.opening.is_none() && !self.startup_failed {
                self.import_actions(cx, actions);
            }
            let result = if self.view.button(cx, ids!(hagency_run)).clicked(actions) {
                if self.is_builtin_panel() || self.direct_agent {
                    self.restart_builtin_panel(cx);
                    Ok(())
                } else {
                    self.run(cx)
                }
            } else {
                Ok(())
            };
            if let Err(e) = result && !self.startup_failed {
                self.stop(cx);
                self.notice(cx, &e);
                self.present_review_controls(cx);
            }
        }
        if let Event::BackPressed { handled } = event {
            handled.set(true);
            if self.more_open {
                self.set_more_open(cx, false);
            } else if self.navigate_back(cx) {
                cx.action(MiniAppsAction::Close);
            }
        }
        if self.hub_start.is_some() {
            self.advance_hub_start(cx);
        }
        if !is_hover_move || has_modal || !self.pending.is_empty() {
            self.pump(cx);
        }
    }
    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        // Docked Agent surfaces supply their own outer navigation; full-screen
        // modal hosts (`modal_host: true`, e.g. iOS/Android/OHOS) keep the
        // WeChat-style top-right capsule header visible on every page.
        let show_header = self.shows_header();
        let show_back = show_header && self.can_step_back(cx);
        let builtin_hagency = !self.about_open
            && !self.showing_hub
            && !self.showing_catalog
            && !self.has_native_prompt()
            && self.lease.is_some()
            && self.is_builtin_panel();
        let full_bleed = !self.about_open
            && !self.showing_hub
            && !self.showing_catalog
            && !self.has_native_prompt()
            && !builtin_hagency
            && (self.hub_start.is_some() || self.opening.is_some() || self.lease.is_some());
        if let Some(mut stack) = self.view.view(cx, ids!(panel_stack)).borrow_mut() {
            stack.layout.padding = if builtin_hagency {
                Inset { left: 10., right: 10., top: 8., bottom: 10. }
            } else if full_bleed || self.showing_hub {
                Inset::default()
            } else {
                Inset { left: 14., right: 14., top: 8., bottom: 10. }
            };
            stack.layout.spacing = if full_bleed || builtin_hagency { 0. } else { 12. };
        }
        self.view.view(cx, ids!(header_line)).set_visible(cx, show_header);
        let title = if show_header && !self.modal_host && full_bleed {
            String::new()
        } else {
            self.current_header_title(cx)
        };
        let cache_key = (title.clone(), show_header, show_back);
        if self.header_cache.as_ref() != Some(&cache_key) {
            self.header_cache = Some(cache_key);
            self.view.view(cx, ids!(header)).set_visible(cx, show_header);
            self.view.button(cx, ids!(header.back)).set_visible(cx, show_back);
            self.view.label(cx, ids!(header.title)).set_text(cx, &title);
            if self.showing_hub {
                self.view.mini_app_library(cx, ids!(library)).set_embedded_header(cx, !self.tab_hosted && !show_header);
            }
        }
        let walk = if self.modal_host {
            crate::home::mobile::modal_walk(cx, walk, cx.display_context.safe_area_insets.bottom)
        } else {
            walk
        };
        if self.view.widget(cx, ids!(import_form)).visible() {
            self.style_import(cx);
        }
        while let Some(item) = self.view.draw_walk(cx, scope, walk).step() {
            if let Some(mut list) = item.borrow_mut::<FlatList>() {
                self.draw_saved_apps(cx, &mut list);
            } else if let Some(mut list) = item.borrow_mut::<PortalList>() {
                let apps = crate::system_apps::apps();
                let desktop = crate::home::home_screen::effective_is_desktop(cx);
                self.sync_imported_apps(false);
                self.catalog_rows = apps
                    .iter()
                    .enumerate()
                    .filter(|(_, app)| !desktop || app.manifest.id != super::palpo::APP_ID)
                    .map(|(index, _)| CatalogRow::Builtin(index))
                    .collect();
                if !self.imported_apps.is_empty() {
                    self.catalog_rows.push(CatalogRow::ImportedHeader);
                    self.catalog_rows.extend(
                        self.imported_apps
                            .iter()
                            .map(|app| CatalogRow::Imported(app.id.clone())),
                    );
                }
                list.set_item_range(cx, 0, self.catalog_rows.len());
                while let Some(index) = list.next_visible_item(cx) {
                    match self.catalog_rows.get(index) {
                        Some(CatalogRow::Builtin(builtin_index)) => {
                            if let Some(app) = apps.get(*builtin_index) {
                                let row = list.item(cx, index, id!(App));
                                let operations = app.manifest.id == super::palpo::APP_ID;
                                let space_pulse =
                                    app.manifest.id == crate::system_apps::SPACE_PULSE_ID;
                                row.widget(cx, ids!(article_icon))
                                    .set_visible(cx, !operations && !space_pulse);
                                row.widget(cx, ids!(operations_icon))
                                    .set_visible(cx, operations);
                                row.widget(cx, ids!(pulse_icon))
                                    .set_visible(cx, space_pulse);
                                row.label(cx, ids!(copy.name))
                                    .set_text(cx, crate::i18n::tr(&app.manifest.name));
                                let subtitle = if operations {
                                    crate::i18n::tr("Agents, resource pools and pending actions.")
                                } else if space_pulse {
                                    crate::i18n::tr(
                                        "Real-time Space, project and compute pool pulse.",
                                    )
                                } else {
                                    crate::i18n::tr("Your article, your style.")
                                };
                                row.label(cx, ids!(copy.subtitle)).set_text(cx, subtitle);
                                row.draw_all(cx, &mut Scope::empty());
                            }
                        }
                        Some(CatalogRow::ImportedHeader) => {
                            let row = list.item(cx, index, id!(SectionHeader));
                            row.label(cx, ids!(title)).set_text(cx, crate::i18n::tr("Imported apps"));
                            row.draw_all(cx, &mut Scope::empty());
                        }
                        Some(CatalogRow::Imported(id)) => {
                            if let Some(app) = self.imported_apps.iter().find(|entry| &entry.id == id) {
                                let row = list.item(cx, index, id!(ImportedApp));
                                let room_label = app
                                    .room
                                    .as_deref()
                                    .unwrap_or_else(|| crate::i18n::tr("No room access"));
                                let subtitle = format!(
                                    "v{} · {} · {}",
                                    app.version,
                                    crate::i18n::tr("Local import"),
                                    room_label,
                                );
                                row.label(cx, ids!(top.copy.name)).set_text(cx, &app.name);
                                row.label(cx, ids!(top.copy.subtitle)).set_text(cx, &subtitle);
                                row.draw_all(cx, &mut Scope::empty());
                            }
                        }
                        None => {}
                    }
                }
            }
        }
        if let Some(start) = &mut self.opening {
            if !self.more_open && start.frame == NextFrame::default() {
                start.frame = cx.new_next_frame();
            }
            return DrawStep::done();
        }
        let form = self.view.view(cx, ids!(import_scroll));
        self.import_focus.reveal(cx, form, &[
            id!(path), id!(room), id!(local_family), id!(local_model),
            id!(local_base_url), id!(local_key), id!(endpoint), id!(profile), id!(token),
        ]);
        DrawStep::done()
    }
}
impl MiniAppsPanelRef {
    pub(super) fn set_tab_hosted(&self, cx: &mut Cx, hosted: bool) {
        if let Some(mut panel) = self.borrow_mut() {
            panel.tab_hosted = hosted;
            panel.header_cache = None;
            let header = panel.shows_header();
            panel.view.view(cx, ids!(header)).set_visible(cx, header);
            panel.view.view(cx, ids!(header_line)).set_visible(cx, header);
            panel.view.mini_app_library(cx, ids!(library)).set_embedded_header(cx, !hosted && !header);
        }
    }
    pub(super) fn left_agent(&self) -> bool {
        self.borrow().is_some_and(|panel| panel.open && !panel.direct_agent
            && (panel.showing_hub || panel.showing_catalog || !panel.opening_agent() && !panel.is_builtin_panel()))
    }

    pub(super) fn is_idle_list(&self, cx: &Cx) -> bool {
        self.borrow().is_some_and(|panel| panel.open && panel.lease.is_none()
            && panel.opening.is_none() && panel.hub_start.is_none() && !panel.more_open
            && !panel.has_native_prompt() && (panel.showing_catalog
                || panel.showing_hub && panel.view.mini_app_library(cx, ids!(library)).is_list()))
    }
    pub(super) fn can_step_back(&self, cx: &Cx) -> bool {
        self.borrow().is_some_and(|panel| panel.can_step_back(cx))
    }
    pub(super) fn step_back(&self, cx: &mut Cx) {
        if let Some(mut panel) = self.borrow_mut() && panel.can_step_back(cx) {
            panel.navigate_back(cx);
        }
    }
    pub(super) fn toggle_more(&self, cx: &mut Cx) {
        if let Some(mut panel) = self.borrow_mut() {
            let open = !panel.more_open;
            panel.set_more_open(cx, open);
        }
    }
    pub(super) fn launch_target(&self, cx: &Cx, actions: &Actions) -> Option<(String, String)> {
        let panel = self.borrow()?;
        if !panel.showing_hub { return None; }
        let uid = panel.view.widget(cx, ids!(library)).widget_uid();
        actions.iter().find_map(|action| {
            let action = action.downcast_ref::<LibraryAction>()?;
            if action.source() != uid { return None; }
            let account = crate::sliding_sync::current_user_id()?.to_string();
            let id = match action {
                LibraryAction::OpenHubApp { app, account: owner, .. } if *owner == account => app.id.clone(),
                LibraryAction::Launch(_, bundle, _, owner) if *owner == account => bundle.manifest.id.clone(),
                LibraryAction::SpacePulse(_) => crate::system_apps::SPACE_PULSE_ID.to_owned(),
                _ => return None,
            };
            Some((account, id))
        })
    }
    pub(super) fn running_app(&self, account: &str, id: &str) -> bool {
        self.borrow().is_some_and(|panel| panel.open && (
            panel.lease.as_ref().is_some_and(|lease| lease.identity().app == id && lease.check(account).is_ok())
            || panel.hub_start.as_ref().is_some_and(|start| start.app.id == id && start.account == account && start.current())
            || panel.opening.as_ref().is_some_and(|start| start.app.manifest.id == id)))
    }

    /// Optional retained-heap hook; it cannot reopen a lease or replay startup.
    pub(super) fn script_visibility(&self, cx: &mut Cx, visible: bool) {
        let Some(mut inner) = self.borrow_mut() else { return; };
        // Hidden tabs and native management pages can still receive NextFrame.
        // Discard their token. Only drawing the opening page again can rearm it.
        if !visible && let Some(start) = &mut inner.opening {
            start.frame = NextFrame::default();
        }
        inner.notify_script_visibility(cx, visible);
    }

    /// The app this panel is opening, reviewing or running, as (manifest id, name), so a
    /// host with one tab per opened item can find it again. `None` while the
    /// panel is closed or shows the catalog or Hub.
    pub(super) fn current_app(&self) -> Option<(String, String)> {
        let inner = self.borrow()?;
        if !inner.open || inner.showing_catalog || inner.showing_hub {
            return None;
        }
        if let Some(start) = &inner.hub_start {
            return Some((start.app.id.clone(), start.app.name.clone()));
        }
        let manifest = inner.opening.as_ref().map(|start| &start.app.manifest)
            .or_else(|| inner.package.as_ref().map(|package| &package.manifest))?;
        Some((manifest.id.clone(), manifest.name.clone()))
    }

    pub(super) fn parked_for_reopen(&self) -> bool {
        self.borrow().is_some_and(|panel| panel.parked.as_ref().is_some_and(ParkedPanel::current))
    }

    /// Whether this closed panel still owns a parked isolate or active reclaim
    /// timer and therefore needs `Event::Timer` / `Event::Signal` delivery even
    /// when its enclosing overlay modal is closed.
    pub fn needs_background_events(&self) -> bool {
        self.borrow()
            .is_some_and(|inner| inner.parked.is_some() || !inner.parked_reclaim_timer.is_empty())
    }

    #[cfg(test)]
    pub(crate) fn arm_parked_reclaim_timer_for_test(&self, cx: &mut Cx) -> Timer {
        let timer = cx.start_timeout(60.0);
        if let Some(mut inner) = self.borrow_mut() {
            inner.parked_reclaim_timer = timer;
        }
        timer
    }
    pub(crate) fn is_opening(&self) -> bool {
        self.borrow().is_some_and(|inner| inner.opening.is_some())
    }
    /// Whether the panel is open: closing it stops its app and revokes its lease.
    pub fn is_open(&self) -> bool {
        self.borrow().is_some_and(|inner| inner.open)
    }

    /// Tells the assistant what this panel shows again, for a host whose
    /// front panel changed: the assistant follows the panel in front.
    pub(super) fn publish_to_assistant(&self) {
        if let Some(inner) = self.borrow() {
            inner.publish_to_assistant();
        }
    }

    pub fn open_board(&self, cx: &mut Cx, target: super::palpo::ActionsRoomTarget) -> Result<(), String> {
        let mut inner = self.borrow_mut().ok_or("Mini app view unavailable")?;
        inner.open = true;
        inner.board = Some(target);
        inner.palpo_action = None;
        let index = crate::system_apps::apps().iter().position(|a| a.manifest.id == super::palpo::APP_ID)
            .ok_or("Palpo app is not installed")?;
        inner.open_builtin(cx, index)
    }

    pub fn close_board(&self, cx: &mut Cx) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.stop(cx);
            inner.open = false;
            inner.board = None;
        }
    }
    /// Consume Back synchronously before the underlying Rinx/shell navigation.
    pub fn back(&self, cx: &mut Cx, modal: ModalRef) {
        let mut close = false;
        if let Some(mut inner) = self.borrow_mut() {
            close = inner.navigate_back(cx);
        }
        if close { self.action(cx, modal, &MiniAppsAction::Close); }
    }

    pub fn action(&self, cx: &mut Cx, modal: ModalRef, action: &MiniAppsAction) {
        if let Some(mut inner) = self.borrow_mut() {
            match action {
                MiniAppsAction::OpenSignupApproval(_) | MiniAppsAction::OpenAgentChat(_) | MiniAppsAction::OpenActionsRoom(_) | MiniAppsAction::OpenToolApprovals(_) => {} // Handled by the account-bound app shell.
                MiniAppsAction::Open => {
                    inner.open = true;
                    if crate::sliding_sync::current_user_id().is_some() {
                        inner.show_hub(cx);
                    } else {
                        inner.show_catalog(cx);
                    }
                    modal.open(cx);
                }
                MiniAppsAction::OpenAgent | MiniAppsAction::OpenPalpo(_) => {
                    // Repeated clicks focus the existing start without re-opening
                    // the first-run dialog or discarding a notification's target.
                    let opening = inner.opening_agent();
                    if !opening && matches!(action, MiniAppsAction::OpenAgent) {
                        crate::hagency::agent_presence::refresh();
                        if agent_entry(crate::hagency::agent_presence::needs_first_agent()) == AgentEntry::CreateDialog {
                            cx.action(crate::hagency::create_agent::CreateAgentAction::Open);
                        }
                    }
                    let running = inner.hagency_panel_running();
                    inner.set_more_open(cx, false);
                    inner.open = true;
                    inner.direct_agent = true;
                    if !running {
                        // Until the host is created, the newest deep link wins.
                        // A plain reselect keeps the pending destination.
                        if let MiniAppsAction::OpenPalpo(id) = action {
                            inner.palpo_action = Some(id.clone());
                        } else if !opening {
                            inner.palpo_action = None;
                        }
                        if !opening {
                            inner.board = None;
                            inner.restart_builtin_panel(cx);
                        }
                    }
                    modal.open(cx);
                }
                MiniAppsAction::ReviewOwnerApprovals { owner } => {
                    inner.open_owner_approvals(cx, owner, None);
                    modal.open(cx);
                }
                MiniAppsAction::ReviewPoolRequest { owner, request_id, role } => {
                    inner.open_owner_approvals(cx, owner, Some((request_id.clone(), role.clone())));
                    modal.open(cx);
                }
                MiniAppsAction::OpenReviewed if inner.opening.is_some() || inner.hub_start.is_some() => modal.open(cx),
                MiniAppsAction::OpenReviewed => {
                    inner.return_to_hub = false;
                    inner.view.mini_app_library(cx, ids!(library)).deactivate(cx);
                    inner.open = true;
                    if inner.is_builtin_panel() && inner.lease.is_none() {
                        inner.restart_builtin_panel(cx);
                    } else {
                        inner.show_import(cx);
                    }
                    modal.open(cx);
                }
                MiniAppsAction::Close => {
                    inner.view.mini_app_library(cx, ids!(library)).deactivate(cx);
                    inner.close_panel(cx);
                    inner.open = false;
                    modal.close(cx);
                }
            }
        }
    }
}

fn collect_import_rooms() -> Vec<(String, String)> {
    let mut joined: Vec<(bool, String, String)> = crate::sliding_sync::get_client()
        .map(|client| {
            client
                .joined_rooms()
                .into_iter()
                .map(|room| {
                    let is_space = room.is_space();
                    let name = room
                        .cached_display_name()
                        .map(|s| s.to_string())
                        .or_else(|| room.name())
                        .unwrap_or_else(|| room.room_id().to_string());
                    (is_space, name, room.room_id().to_string())
                })
                .collect()
        })
        .unwrap_or_default();
    joined.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase()))
            .then_with(|| a.2.cmp(&b.2))
    });
    joined
        .into_iter()
        .map(|(is_space, name, id)| {
            let label = if is_space {
                format!("[Space] {name} ({id})")
            } else {
                format!("{name} ({id})")
            };
            (label, id)
        })
        .collect()
}

fn matrix_service_requires_room(service: &str) -> bool {
    service.starts_with("matrix.")
        && !matches!(
            service,
            "matrix.profile"
                | "matrix.user_profile"
                | "matrix.device"
                | "matrix.account_info"
                | "matrix.ignored_users"
                | "matrix.dm_open"
        )
}

fn package_requests_room_access(capabilities: &[String]) -> bool {
    capabilities.iter().any(|capability| matrix_service_requires_room(capability))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tempfile_path_for_room_test() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("rinx-import-room-test-{}", std::process::id()))
    }

    #[test]
    fn resource_consent_keys_cancel_on_escape_move_on_tab_and_never_confirm_on_return() {
        use ConfirmationKey::*;
        assert_eq!(provider_confirmation_key(KeyCode::Escape, false, None, 2, false), Cancel);
        assert_eq!(provider_confirmation_key(KeyCode::Escape, false, Some(1), 2, true), Cancel);
        // Tab: Cancel, then the action, then around; Shift+Tab backwards.
        assert_eq!(provider_confirmation_key(KeyCode::Tab, false, None, 2, false), Focus(0));
        assert_eq!(provider_confirmation_key(KeyCode::Tab, false, Some(0), 2, false), Focus(1));
        assert_eq!(provider_confirmation_key(KeyCode::Tab, false, Some(1), 2, false), Focus(0));
        assert_eq!(provider_confirmation_key(KeyCode::Tab, true, None, 2, false), Focus(1));
        // While the action is unavailable only Cancel takes focus.
        assert_eq!(provider_confirmation_key(KeyCode::Tab, false, Some(0), 1, false), Focus(0));
        // Return never confirms, even on the focused action.
        for code in [KeyCode::ReturnKey, KeyCode::NumpadEnter] {
            assert_eq!(provider_confirmation_key(code, false, Some(1), 2, false), Ignore);
            assert_eq!(provider_confirmation_key(code, false, None, 2, false), Ignore);
            assert_eq!(provider_confirmation_key(code, false, Some(0), 2, false), Cancel);
            assert_eq!(provider_confirmation_key(code, false, None, 2, true), Pass, "a new line in the tool list");
        }
        // Space still presses whichever button has focus.
        assert_eq!(provider_confirmation_key(KeyCode::Space, false, Some(1), 2, false), Pass);
    }

    #[test]
    fn a_phone_refuses_making_offering_and_publishing_a_pool() {
        for service in POOL_SERVICES {
            assert!(pool_needs_a_computer(service, true));
            assert!(!pool_needs_a_computer(service, false));
        }
        // Reading pools, and closing one's connection, stay open on a phone.
        for service in ["hagency.resources.list", "hagency.connections.list", "hagency.connections.get", "hagency.connections.revoke"] {
            assert!(!pool_needs_a_computer(service, true));
        }
    }

    #[test]
    fn native_panel_keeps_catalog_hub_and_import_back_navigation_separate() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut panel = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::i18n::install(vm);
            makepad_code_editor::script_mod(vm);
            crate::shared::script_mod(vm);
            vm.bx.captured_errors = Some(Vec::new());
            crate::miniapps::script_mod(vm);
            let value = vm.eval(script! {use mod.prelude.widgets.* use mod.widgets.* MiniAppsPanel{}});
            let panel = MiniAppsPanel::script_from_value(vm, value);
            let errors = vm.take_errors();
            assert!(errors.is_empty(), "Mini-app panel script errors: {errors:?}");
            panel
        });
        // The hidden Hub also has a `room` DropDown. Generic ids!(room)
        // resolves it first, losing a developer-import room grant.
        let room = "!import-room:example.org";
        panel.view.text_input(&cx, ids!(import_form.room)).set_text(&mut cx, room);
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/miniapps/matrix-octos-script");
        let snapshots = tempfile_path_for_room_test();
        let package = Package::load_in(&path, &snapshots).expect("example bundle");
        panel.review_package(&mut cx, package).expect("room review");
        assert_eq!(panel.reviewed_room, room);
        assert!(panel.review_notice.contains(&format!("Allowed room: {room}")));
        panel.view.text_input(&cx, ids!(import_form.room)).set_text(&mut cx, "");
        let management = Package::load_builtin(super::super::palpo::APP_ID, &snapshots).expect("versioned built-in Hagency");
        assert!(management.manifest.requires.iter().any(|v| v == octosense_app_contract::hagency::FEATURE));
        assert!(management.manifest.capabilities.iter().all(|v| !v.starts_with("palpo.")));
        let _ = std::fs::remove_dir_all(snapshots);
        panel.show_catalog(&mut cx);
        assert!(panel.navigate_back(&mut cx), "Only the outer catalog closes");
        panel.show_hub(&mut cx);
        assert!(panel.showing_hub);
        assert!(!panel.navigate_back(&mut cx));
        assert!(panel.showing_catalog);
        panel.show_hub(&mut cx);
        panel.return_to_hub = true;
        panel.show_import(&mut cx);
        assert!(!panel.navigate_back(&mut cx));
        assert!(panel.showing_hub, "Developer import returns to its Hub entry point");
        assert!(!panel.navigate_back(&mut cx));
        assert!(panel.showing_catalog);
        panel.show_import(&mut cx);
        assert!(!panel.navigate_back(&mut cx));
        assert!(panel.showing_catalog, "Catalog import returns to the catalog");
    }

    #[test]
    fn matrix_room_capability_detection_distinguishes_room_and_account_services() {
        for service in [
            "matrix.rooms_list",
            "matrix.spaces",
            "matrix.space_info",
            "matrix.space_rooms",
            "matrix.rooms_messages",
            "matrix.read_messages",
            "matrix.room_info",
            "matrix.send_message",
            "matrix.rooms_send",
            "matrix.invites",
            "matrix.dm_find",
        ] {
            assert!(
                matrix_service_requires_room(service),
                "{service} should require an allowed room"
            );
        }
        for service in [
            "matrix.profile",
            "matrix.user_profile",
            "matrix.device",
            "matrix.account_info",
            "matrix.ignored_users",
            "matrix.dm_open",
            "octos.turn.start",
            "hagency.resources.list",
        ] {
            assert!(
                !matrix_service_requires_room(service),
                "{service} should not require an allowed room"
            );
        }
    }

    #[test]
    fn import_room_picker_syncs_with_input_and_warns_when_room_access_is_empty() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let (mut panel, value) = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::i18n::install(vm);
            makepad_code_editor::script_mod(vm);
            crate::shared::script_mod(vm);
            vm.bx.captured_errors = Some(Vec::new());
            crate::miniapps::script_mod(vm);
            let value = vm.eval(script! {use mod.prelude.widgets.* use mod.widgets.* MiniAppsPanel{}});
            let panel = MiniAppsPanel::script_from_value(vm, value);
            let errors = vm.take_errors();
            assert!(errors.is_empty(), "Mini-app panel script errors: {errors:?}");
            (panel, value)
        });
        panel.open = true;
        panel.show_import(&mut cx);
        assert!(panel.view.widget(&cx, ids!(import_form)).visible());
        assert!(!panel.view.widget(&cx, ids!(app_content)).visible());
        assert!(!panel.view.widget(&cx, ids!(permissions_card)).visible());
        panel.set_import_rooms(
            &mut cx,
            vec![
                ("Observatory (!obs:example.org)".into(), "!obs:example.org".into()),
                ("[Space] Arena (!space:example.org)".into(), "!space:example.org".into()),
            ],
        );

        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/miniapps/matrix-octos-script");
        let snapshots = std::env::temp_dir().join(format!("rinx-import-room-picker-test-{}", std::process::id()));

        // Account-only bundle (`matrix.profile`) gets no empty-room warning.
        let account_only = Package::load_in(&path, &snapshots).expect("example bundle");
        panel.review_package(&mut cx, account_only).expect("account-only review");
        assert!(panel.review_notice.contains("Allowed room: None\n"));
        assert!(!panel.review_notice.contains("all Matrix room and space access will be denied"));

        assert!(panel.view.widget(&cx, ids!(permissions_card)).visible());
        assert!(panel.view.widget(&cx, ids!(no_room_needed)).visible());
        assert!(!panel.view.widget(&cx, ids!(room_access)).visible());
        assert!(!panel.view.widget(&cx, ids!(notice)).visible());
        assert!(panel.view.label(&cx, ids!(import_permissions)).text().contains("matrix.profile"));
        assert!(panel.view.label(&cx, ids!(import_name)).text().contains("v1.0.0"));

        // Bundle declaring Matrix room/space capabilities warns clearly when room is empty.
        let mut room_bundle = Package::load_in(&path, &snapshots).expect("example bundle");
        room_bundle.manifest.capabilities.push("matrix.rooms_list".into());
        room_bundle.manifest.capabilities.push("matrix.spaces".into());
        panel.review_package(&mut cx, room_bundle).expect("empty-room review");
        assert!(panel.reviewed_room.is_empty());
        assert!(panel.review_notice.contains("Allowed room: None (all Matrix room and space access will be denied)"));
        assert!(panel.review_notice.contains("Warning: This bundle requests Matrix room/space services"));

        assert!(panel.view.widget(&cx, ids!(room_access)).visible());
        assert!(!panel.view.widget(&cx, ids!(manual_room)).visible());
        assert!(!panel.view.widget(&cx, ids!(no_room_needed)).visible());

        // A picker change updates the reviewed grant without reading the folder again.
        let picker = panel.view.drop_down(&cx, ids!(import_form.room_picker));
        let select_room = cx.capture_actions(|cx| {
            cx.widget_action(picker.widget_uid(), DropDownAction::Select(1));
        });
        panel.handle_event(&mut cx, &Event::Actions(select_room), &mut Scope::empty());
        assert_eq!(panel.view.text_input(&cx, ids!(import_form.room)).text(), "!obs:example.org");
        assert_eq!(picker.selected_item(), 1);
        assert_eq!(panel.reviewed_room, "!obs:example.org");
        assert!(panel.review_notice.contains("Allowed room: !obs:example.org"));
        assert!(!panel.review_notice.contains("Warning:"));

        let mut room_bundle = Package::load_in(&path, &snapshots).expect("example bundle");
        room_bundle.manifest.capabilities.push("matrix.rooms_list".into());
        panel.review_package(&mut cx, room_bundle).expect("allowed-room review");
        assert_eq!(panel.reviewed_room, "!obs:example.org");
        assert!(panel.review_notice.contains("Allowed room: !obs:example.org\n"));
        assert!(!panel.review_notice.contains("Warning: This bundle requests Matrix room/space services"));

        // Reapplying theme preserves the room picker labels and selection.
        cx.with_vm(|vm| panel.script_apply(vm, &Apply::Rebake, &mut Scope::empty(), value));
        assert_eq!(picker.selected_item(), 1);
        assert!(panel.view.widget(&cx, ids!(import_form)).visible());
        assert!(!panel.view.widget(&cx, ids!(app_content)).visible());
        assert!(panel.view.widget(&cx, ids!(permissions_card)).visible());
        assert_eq!(picker.selected_label(), "Observatory (!obs:example.org)");

        // Selecting a Space also populates its ID.
        let select_space = cx.capture_actions(|cx| {
            cx.widget_action(picker.widget_uid(), DropDownAction::Select(2));
        });
        panel.handle_event(&mut cx, &Event::Actions(select_space), &mut Scope::empty());
        assert_eq!(panel.view.text_input(&cx, ids!(import_form.room)).text(), "!space:example.org");

        // Typing a custom room ID updates the picker to show a custom label instead of "No room access".
        let input = panel.view.text_input(&cx, ids!(import_form.room));
        input.set_text(&mut cx, "!custom:example.org");
        let typed = cx.capture_actions(|cx| {
            cx.widget_action(input.widget_uid(), TextInputAction::Changed("!custom:example.org".into()));
        });
        panel.handle_event(&mut cx, &Event::Actions(typed), &mut Scope::empty());
        assert_eq!(picker.selected_label(), "Custom room ID: !custom:example.org");
        assert!(panel.view.widget(&cx, ids!(manual_room)).visible());
        assert_eq!(panel.reviewed_room, "!custom:example.org");

        // Choosing "No room access" clears the input back to empty.
        let clear_room = cx.capture_actions(|cx| {
            cx.widget_action(picker.widget_uid(), DropDownAction::Select(0));
        });
        panel.handle_event(&mut cx, &Event::Actions(clear_room), &mut Scope::empty());
        assert!(panel.view.text_input(&cx, ids!(import_form.room)).text().is_empty());
        assert_eq!(picker.selected_item(), 0);
        assert_eq!(picker.selected_label(), "No room access");

        let _ = std::fs::remove_dir_all(snapshots);
    }

    #[test]
    fn catalog_renders_and_configures_persisted_local_imports() {
        use makepad_widgets::makepad_draw::cx_draw::CxDraw;
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut panel = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::i18n::install(vm);
            makepad_code_editor::script_mod(vm);
            crate::shared::script_mod(vm);
            vm.bx.captured_errors = Some(Vec::new());
            crate::miniapps::script_mod(vm);
            let value = vm.eval(script! {use mod.prelude.widgets.* use mod.widgets.* MiniAppsPanel{}});
            let panel = MiniAppsPanel::script_from_value(vm, value);
            let errors = vm.take_errors();
            assert!(errors.is_empty(), "Mini-app panel script errors: {errors:?}");
            panel
        });
        panel.open = true;
        panel.show_catalog(&mut cx);
        panel.imported_apps_owner = None;
        panel.imported_apps = vec![super::super::local_imports::ImportedApp {
            id: "space-pulse".into(),
            name: "Space Pulse".into(),
            version: "0.2.0".into(),
            source_path: "/tmp/space-pulse".into(),
            room: Some("!obs:example.org".into()),
            capabilities: vec!["matrix.rooms_list".into()],
            bundle_blake3: "abc".into(),
            snapshot_digest: "def".into(),
            policy_digest: String::new(),
            bundle_key: "key".into(),
            updated_at_ms: 1,
        }];
        for width in [360.0, 440.0, 1024.0] {
            let pass = DrawPass::new(&mut cx);
            pass.set_size(&mut cx, dvec2(width, 760.0));
            let mut list = DrawList2d::new(&mut cx);
            let event = DrawEvent::default();
            let mut draw = CxDraw::new(&mut cx, &event);
            let mut cx2d = Cx2d::new(&mut draw);
            cx2d.begin_pass(&pass, None);
            list.begin_always(&mut cx2d);
            cx2d.begin_root_turtle(dvec2(width, 760.0), Layout::flow_overlay());
            panel.draw_all(&mut cx2d, &mut Scope::empty());
            cx2d.end_pass_sized_turtle();
            list.end(&mut cx2d);
            cx2d.end_pass(&pass);
        }
        assert!(panel.catalog_rows.contains(&CatalogRow::ImportedHeader));
        assert!(panel.catalog_rows.contains(&CatalogRow::Imported("space-pulse".into())));

        let saved = panel.imported_apps.clone();
        panel.show_import(&mut cx);
        panel.imported_apps = saved;
        panel.present_import(&mut cx);
        assert!(panel.view.widget(&cx, ids!(saved_card)).visible());
        let size = dvec2(360., 760.);
        let pass = DrawPass::new(&mut cx);
        pass.set_size(&mut cx, size);
        let mut list = DrawList2d::new(&mut cx);
        {
            let event = DrawEvent::default();
            let mut draw = CxDraw::new(&mut cx, &event);
            let mut cx2d = Cx2d::new(&mut draw);
            cx2d.begin_pass(&pass, None);
            list.begin_always(&mut cx2d);
            cx2d.begin_root_turtle(size, Layout::flow_overlay());
            panel.draw_all(&mut cx2d, &mut Scope::empty());
            cx2d.end_pass_sized_turtle();
            list.end(&mut cx2d);
            cx2d.end_pass(&pass);
        }
        let saved = panel.view.flat_list(&cx, ids!(saved_apps));
        let row = saved.borrow().unwrap().items.get(&LiveId::from_str("space-pulse")).unwrap().widget.clone();
        assert_eq!(row.label(&cx, ids!(saved_path)).text(), "/tmp/space-pulse");
        assert!(row.label(&cx, ids!(saved_meta)).text().contains("!obs:example.org"));
        for id in [id!(saved_open), id!(saved_configure), id!(saved_remove)] {
            let rect = row.widget(&cx, &[id]).area().rect(&cx);
            assert!(rect.size.x > 0. && rect.pos.x + rect.size.x <= size.x, "{rect:?}");
        }
        panel.configure_imported(&mut cx, "space-pulse").expect("configure saved import");
        assert!(!panel.showing_catalog);
        assert_eq!(panel.view.text_input(&cx, ids!(import_form.path)).text(), "/tmp/space-pulse");
        assert_eq!(panel.view.text_input(&cx, ids!(import_form.room)).text(), "!obs:example.org");
        assert_eq!(
            panel.view.drop_down(&cx, ids!(import_form.room_picker)).selected_label(),
            "Custom room ID: !obs:example.org"
        );
    }

    #[test]
    fn modal_host_keeps_back_header_visible_for_direct_agent_and_supports_left_edge_swipe_exit() {
        use makepad_widgets::event::{TouchPoint, TouchState, TouchUpdateEvent};
        use makepad_widgets::makepad_draw::cx_draw::CxDraw;

        let mut cx = Cx::new(Box::new(|_, _| {}));
        let (mut docked, mut modal_panel) = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::i18n::install(vm);
            makepad_code_editor::script_mod(vm);
            crate::shared::script_mod(vm);
            vm.bx.captured_errors = Some(Vec::new());
            crate::miniapps::script_mod(vm);
            let docked_val = vm.eval(script! {use mod.prelude.widgets.* use mod.widgets.* MiniAppsPanel{}});
            let modal_val = vm.eval(script! {use mod.prelude.widgets.* use mod.widgets.* MiniAppsPanel{ modal_host: true }});
            let docked = MiniAppsPanel::script_from_value(vm, docked_val);
            let modal_panel = MiniAppsPanel::script_from_value(vm, modal_val);
            let errors = vm.take_errors();
            assert!(errors.is_empty(), "Mini-app panel script errors: {errors:?}");
            (docked, modal_panel)
        });

        let draw_panel = |cx: &mut Cx, panel: &mut MiniAppsPanel| {
            let pass = DrawPass::new(cx);
            pass.set_size(cx, dvec2(390.0, 844.0));
            let mut list = DrawList2d::new(cx);
            let event = DrawEvent::default();
            let mut draw = CxDraw::new(cx, &event);
            let mut cx2d = Cx2d::new(&mut draw);
            cx2d.begin_pass(&pass, None);
            list.begin_always(&mut cx2d);
            cx2d.begin_root_turtle(dvec2(390.0, 844.0), Layout::flow_overlay());
            panel.draw_all(&mut cx2d, &mut Scope::empty());
            cx2d.end_pass_sized_turtle();
            list.end(&mut cx2d);
            cx2d.end_pass(&pass);
        };

        // Docked desktop surface hides `header` when `direct_agent` is set.
        docked.open = true;
        docked.direct_agent = true;
        draw_panel(&mut cx, &mut docked);
        assert!(!docked.view.view(&cx, ids!(header)).visible());

        // Mobile / full-screen modal host keeps `header` visible and interactive even for `direct_agent`.
        modal_panel.open = true;
        modal_panel.direct_agent = true;
        draw_panel(&mut cx, &mut modal_panel);
        assert!(modal_panel.view.view(&cx, ids!(header)).visible());
        let close_btn = modal_panel.view.button(&cx, ids!(close));
        let close_rect = close_btn.area().rect(&cx);
        assert!(
            close_rect.size.x > 0.0 && close_rect.size.y > 0.0,
            "Mobile modal back button must be drawn and hittable: {close_rect:?}"
        );

        // Clicking the header Back button emits `MiniAppsAction::Close`.
        let click_actions = cx.capture_actions(|cx| {
            cx.widget_action(close_btn.widget_uid(), ButtonAction::Clicked(KeyModifiers::default()));
        });
        let emitted = cx.capture_actions(|cx| {
            modal_panel.handle_event(cx, &Event::Actions(click_actions), &mut Scope::empty());
        });
        assert!(
            emitted.iter().any(|a| matches!(a.downcast_ref::<MiniAppsAction>(), Some(MiniAppsAction::Close))),
            "Header Back button must close direct_agent modal"
        );

        // Non-edge touch swipe (starting at x = 96pt) or vertical swipe must not exit.
        let touch_event = |state: TouchState, x: f64, y: f64| {
            Event::TouchUpdate(TouchUpdateEvent {
                time: 0.0,
                window_id: WindowId(0, 0),
                modifiers: KeyModifiers::default(),
                touches: vec![TouchPoint {
                    state,
                    time: 0.0,
                    uid: 1,
                    rotation_angle: 0.0,
                    force: 1.0,
                    radius: dvec2(1.0, 1.0),
                    abs: dvec2(x, y),
                    handled: std::cell::Cell::new(Area::Empty),
                    sweep_lock: std::cell::Cell::new(Area::Empty),
                }],
            })
        };
        for (sx, sy, ex, ey) in [(96.0, 300.0, 220.0, 302.0), (10.0, 300.0, 50.0, 410.0)] {
            let emitted = cx.capture_actions(|cx| {
                modal_panel.handle_event(cx, &touch_event(TouchState::Start, sx, sy), &mut Scope::empty());
                modal_panel.handle_event(cx, &touch_event(TouchState::Move, ex, ey), &mut Scope::empty());
                modal_panel.handle_event(cx, &touch_event(TouchState::Stop, ex, ey), &mut Scope::empty());
            });
            assert!(
                !emitted.iter().any(|a| matches!(a.downcast_ref::<MiniAppsAction>(), Some(MiniAppsAction::Close))),
                "Swipe ({sx},{sy})->({ex},{ey}) should not close modal"
            );
        }

        // Left-edge horizontal touch swipe (`x = 12pt -> 130pt`) exits cleanly on iOS/Android.
        let emitted = cx.capture_actions(|cx| {
            modal_panel.handle_event(cx, &touch_event(TouchState::Start, 12.0, 320.0), &mut Scope::empty());
            modal_panel.handle_event(cx, &touch_event(TouchState::Move, 80.0, 324.0), &mut Scope::empty());
            modal_panel.handle_event(cx, &touch_event(TouchState::Stop, 130.0, 326.0), &mut Scope::empty());
        });
        assert!(
            emitted.iter().any(|a| matches!(a.downcast_ref::<MiniAppsAction>(), Some(MiniAppsAction::Close))),
            "Left-edge touch right-swipe must close direct_agent modal"
        );
    }
}

/// Whether the built-in Hagency panel runs in front of the catalog and the hub, holding
/// a lease: opening it again then only brings it forward.
fn hagency_panel_running(open: bool, showing_catalog: bool, showing_hub: bool, leased: bool, builtin: Option<&str>) -> bool {
    open && !showing_catalog && !showing_hub && leased && builtin == Some(super::palpo::APP_ID)
}
/// Where the Agent rail item leads.
#[derive(Debug, PartialEq, Eq)]
enum AgentEntry { CreateDialog, MiniApp }
fn agent_entry(first_run: bool) -> AgentEntry {
    if first_run { AgentEntry::CreateDialog } else { AgentEntry::MiniApp }
}
#[cfg(test)]
mod agent_entry_tests {
    use super::*;
    #[test]
    fn parked_panel_reuses_the_heap_only_after_revocation_and_fresh_authority() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let card = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::i18n::install(vm);
            let value = vm.eval(script! {use mod.prelude.widgets.* use mod.widgets.* Splash{}});
            let widget = WidgetRef::script_from_value(vm, value);
            widget.register_as_ui_root(vm);
            widget.as_splash()
        });
        let authority = rinx_miniapp_core::SessionAuthority::default();
        let issue = |generation| authority.issue(InstanceId {
            app: super::super::palpo::APP_ID.into(), account: "alice".into(), room: None, generation,
        }, ["read".to_owned()].into_iter().collect(), Default::default(), Instant::now() + Duration::from_secs(60));
        card.set_host_tag(&mut cx, Some("old".to_owned()));
        card.set_text(&mut cx, r#"let probe=fn(state){host.request("read",{},fn(r){})}
            start_timeout(15,||{}) value := Label{text:"draft"}"#);
        assert!(card.last_errors().is_empty(), "{:?}", card.last_errors());
        let heap = card.isolate_heap_key(&mut cx).unwrap();
        let old = issue(1);
        let parked = ParkedPanel::suspend(&mut cx, &card, old.clone(), "digest".into()).unwrap();
        assert!(old.authorize("alice", "read", None).is_err());
        assert!(!cx.script_data.timers.timers.iter().any(|t| t.callback.heap_key() == heap));
        assert!(card.call_script_fn_with_strings(&mut cx, id!(probe), &[""]));
        let requests = take_splash_host_requests_for(&[heap]);
        assert_eq!(requests.len(), 1);
        assert!(requests[0].app_tag.is_empty());
        let fresh = issue(2);
        assert!(parked.resume(&mut cx, &card, &fresh, "digest"));
        assert_eq!(card.isolate_heap_key(&mut cx), Some(heap));
        assert_eq!(cx.script_data.timers.timers.iter().filter(|t| t.callback.heap_key() == heap).count(), 1);
        let parked = ParkedPanel::suspend(&mut cx, &card, fresh, "digest".into()).unwrap();
        authority.invalidate();
        assert!(!parked.resume(&mut cx, &card, &issue(3), "digest"));
        assert!(card.isolate_heap_key(&mut cx).is_none());
    }

    #[test]
    fn parked_panel_reclaims_isolate_after_idle_ttl_and_reopens_cleanly() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let card = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::i18n::install(vm);
            let value = vm.eval(script! {use mod.prelude.widgets.* use mod.widgets.* Splash{}});
            let widget = WidgetRef::script_from_value(vm, value);
            widget.register_as_ui_root(vm);
            widget.as_splash()
        });
        let authority = rinx_miniapp_core::SessionAuthority::default();
        let issue = |generation| authority.issue(InstanceId {
            app: super::super::palpo::APP_ID.into(), account: "alice".into(), room: None, generation,
        }, ["read".to_owned()].into_iter().collect(), Default::default(), Instant::now() + Duration::from_secs(600));
        let source = r#"start_timeout(15,||{}) value := Label{text:"state"}"#;
        card.set_text(&mut cx, source);
        assert!(card.last_errors().is_empty(), "{:?}", card.last_errors());
        let t0 = Instant::now();
        let ttl = super::super::sandbox::PARKED_ISOLATE_IDLE_TTL;
        let parked = ParkedPanel::suspend_at(&mut cx, &card, issue(1), "digest".into(), t0, ttl).unwrap();
        assert!(parked.current_at(t0 + ttl - Duration::from_secs(1)));
        assert!(!parked.current_at(t0 + ttl));
        // Resuming after idle TTL drops the heavy isolate cleanly and returns false so
        // `MiniAppsPanel::run` seamlessly falls through to fresh render.
        assert!(!parked.resume_at(&mut cx, &card, &issue(2), "digest", t0 + ttl));
        assert!(card.isolate_heap_key(&mut cx).is_none());
        // Seamless cold reopen succeeds with zero errors.
        card.set_text(&mut cx, source);
        assert!(card.last_errors().is_empty(), "{:?}", card.last_errors());
        assert!(card.isolate_heap_key(&mut cx).is_some());
    }

    #[test]
    fn parked_panel_evicts_oldest_isolate_when_exceeding_max_cap() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let make_card = |cx: &mut Cx| {
            let card = cx.with_vm(|vm| {
                makepad_widgets::script_mod(vm);
                crate::i18n::install(vm);
                let value = vm.eval(script! {use mod.prelude.widgets.* use mod.widgets.* Splash{}});
                let widget = WidgetRef::script_from_value(vm, value);
                widget.register_as_ui_root(vm);
                widget.as_splash()
            });
            card.set_text(cx, r#"start_timeout(15,||{}) value := Label{text:"cap"}"#);
            assert!(card.last_errors().is_empty(), "{:?}", card.last_errors());
            card
        };
        let authority = rinx_miniapp_core::SessionAuthority::default();
        let issue = |generation| authority.issue(InstanceId {
            app: super::super::palpo::APP_ID.into(), account: "alice".into(), room: None, generation,
        }, ["read".to_owned()].into_iter().collect(), Default::default(), Instant::now() + Duration::from_secs(600));
        let t0 = Instant::now();
        let ttl = super::super::sandbox::PARKED_ISOLATE_IDLE_TTL;

        let c1 = make_card(&mut cx);
        let c2 = make_card(&mut cx);
        let c3 = make_card(&mut cx);
        let p1 = ParkedPanel::suspend_at(&mut cx, &c1, issue(1), "d".into(), t0, ttl).unwrap();
        let p2 = ParkedPanel::suspend_at(&mut cx, &c2, issue(2), "d".into(), t0 + Duration::from_secs(1), ttl).unwrap();
        assert!(p1.current_at(t0 + Duration::from_secs(2)));
        assert!(p2.current_at(t0 + Duration::from_secs(2)));
        // Parking a 3rd isolate exceeds `MAX_PARKED_ISOLATES` (2) and LRU-evicts `p1`.
        let p3 = ParkedPanel::suspend_at(&mut cx, &c3, issue(3), "d".into(), t0 + Duration::from_secs(2), ttl).unwrap();
        assert!(!p1.current_at(t0 + Duration::from_secs(3)), "oldest parked isolate must be LRU-evicted");
        assert!(p2.current_at(t0 + Duration::from_secs(3)));
        assert!(p3.current_at(t0 + Duration::from_secs(3)));

        // Evicted `p1` releases its isolate on resume; `p2` and `p3` still resume cleanly.
        assert!(!p1.resume_at(&mut cx, &c1, &issue(4), "d", t0 + Duration::from_secs(3)));
        assert!(c1.isolate_heap_key(&mut cx).is_none());
        assert!(p2.resume_at(&mut cx, &c2, &issue(5), "d", t0 + Duration::from_secs(3)));
        assert!(p3.resume_at(&mut cx, &c3, &issue(6), "d", t0 + Duration::from_secs(3)));
    }

    #[test]
    fn renewal_preserves_instance_and_never_revives_old_work_or_widens_grants() {
        let authority = rinx_miniapp_core::SessionAuthority::default();
        let services = ["read".to_string()].into_iter().collect::<std::collections::BTreeSet<_>>();
        let expired = authority.issue(InstanceId {
            app: super::super::palpo::APP_ID.into(), account: "alice".into(), room: None, generation: 9,
        }, services.clone(), Default::default(), Instant::now());
        let until = Instant::now() + Duration::from_secs(3600);
        let renew = || authority.renew_expired(&expired, "alice", &services, &Default::default(), until);
        let fresh = renew().unwrap();
        assert_eq!(expired.identity(), fresh.identity());
        assert!(expired.check("alice").is_err());
        assert!(fresh.authorize("alice", "read", None).is_ok());
        assert!(authority.renew_expired(&expired, "bob", &services, &Default::default(), until).is_none());
        assert!(authority.renew_expired(&expired, "alice", &Default::default(), &Default::default(), until).is_none());
        assert!(authority.renew_expired(&expired, "alice", &services, &services, until).is_none());
        authority.invalidate();
        assert!(renew().is_none());
        assert!(fresh.check("alice").is_err());
        let revoked = authority.issue(fresh.identity().clone(), services.clone(), Default::default(), Instant::now());
        revoked.revoke();
        assert!(authority.renew_expired(&revoked, "alice", &services, &Default::default(), until).is_none());
    }

    #[test]
    fn first_run_opens_create_agent_without_granting_permissions() {
        assert_eq!(agent_entry(true), AgentEntry::CreateDialog);
        assert_eq!(agent_entry(true), AgentEntry::CreateDialog, "the Agents page opens below the dialog either way");
        assert_eq!(agent_entry(false), AgentEntry::MiniApp, "with an Agent: the review shows as usual");
    }
    #[test]
    fn a_link_into_a_running_hagency_panel_brings_it_forward_without_a_restart() {
        let app = Some(super::super::palpo::APP_ID);
        assert!(hagency_panel_running(true, false, false, true, app));
        assert!(!hagency_panel_running(false, false, false, true, app), "a closed panel starts");
        assert!(!hagency_panel_running(true, true, false, true, app), "from the catalog it starts");
        assert!(!hagency_panel_running(true, false, true, true, app), "from the hub it starts");
        assert!(!hagency_panel_running(true, false, false, false, app), "its recovery page (no lease) starts it again");
        assert!(!hagency_panel_running(true, false, false, true, Some("org.example.other")), "another app is replaced");
        assert!(!hagency_panel_running(true, false, false, true, None));
        // Only a Palpo host reads a link's action, and the shipped panel has none:
        // starting it again for a link would change nothing but lose its state.
        let manifest = &crate::system_apps::get(super::super::palpo::APP_ID).expect("the Hagency panel ships").manifest;
        assert!(!manifest.capabilities.iter().any(|c| octosense_app_contract::palpo::SERVICES.contains(&c.as_str())));
    }

    #[test]
    fn wechat_capsule_places_more_and_close_on_top_right_and_drives_more_sheet() {
        use makepad_widgets::makepad_draw::cx_draw::CxDraw;

        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut panel = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            vm.bx.captured_errors = Some(Vec::new());
            let modal_val = vm.eval(script! {use mod.prelude.widgets.* use mod.widgets.* MiniAppsPanel{ modal_host: true }});
            let panel = MiniAppsPanel::script_from_value(vm, modal_val);
            let errors = vm.take_errors();
            assert!(errors.is_empty(), "MiniAppsPanel capsule script errors: {errors:?}");
            panel
        });
        let pass = DrawPass::new(&mut cx);
        let mut list = DrawList2d::new(&mut cx);
        let mut draw_panel = |cx: &mut Cx, panel: &mut MiniAppsPanel| {
            cx.redraw_all();
            pass.set_size(cx, dvec2(390.0, 844.0));
            let event = DrawEvent::default();
            let mut draw = CxDraw::new(cx, &event);
            let mut cx2d = Cx2d::new(&mut draw);
            cx2d.begin_pass(&pass, None);
            list.begin_always(&mut cx2d);
            cx2d.begin_root_turtle(dvec2(390.0, 844.0), Layout::flow_overlay());
            panel.draw_all(&mut cx2d, &mut Scope::empty());
            cx2d.end_pass_sized_turtle();
            list.end(&mut cx2d);
            cx2d.end_pass(&pass);
        };

        panel.open = true;
        panel.direct_agent = true;
        draw_panel(&mut cx, &mut panel);

        let capsule_rect = panel.view.widget(&cx, ids!(header.capsule)).area().rect(&cx);
        let title_rect = panel.view.widget(&cx, ids!(header.title)).area().rect(&cx);
        let more_btn = panel.view.button(&cx, ids!(header.capsule.more));
        let close_btn = panel.view.button(&cx, ids!(header.capsule.close));
        let more_rect = more_btn.area().rect(&cx);
        let close_rect = close_btn.area().rect(&cx);
        assert!(capsule_rect.size.x >= 86.0 && capsule_rect.size.y >= 31.0, "{capsule_rect:?}");
        assert!(capsule_rect.pos.x > 250.0 && capsule_rect.pos.x + capsule_rect.size.x <= 390.5, "Capsule must sit on top-right: {capsule_rect:?}");
        assert!(more_rect.size.x > 0.0 && close_rect.size.x > 0.0 && more_rect.pos.x < close_rect.pos.x);
        let title_center_x = title_rect.pos.x + title_rect.size.x * 0.5;
        assert!((title_center_x - 195.0).abs() <= 2.0, "Top bar title must be horizontally centered: {title_rect:?}");
        assert!(!panel.view.button(&cx, ids!(header.back)).visible(), "Root direct_agent hides left back button");

        // Tapping `more` opens the full-bleed bottom action sheet; tapping `more_all_apps` switches to catalog.
        let tap = |cx: &mut Cx, panel: &mut MiniAppsPanel, uid: WidgetUid| {
            let actions = cx.capture_actions(|cx| {
                cx.widget_action(uid, ButtonAction::Clicked(KeyModifiers::default()));
            });
            cx.capture_actions(|cx| {
                panel.handle_event(cx, &Event::Actions(actions), &mut Scope::empty());
            })
        };
        let _ = tap(&mut cx, &mut panel, more_btn.widget_uid());
        assert!(panel.more_open && panel.view.view(&cx, ids!(more_sheet)).visible());
        draw_panel(&mut cx, &mut panel);

        let sheet_rect = panel.view.widget(&cx, ids!(more_sheet)).area().rect(&cx);
        let card_rect = panel.view.widget(&cx, ids!(more_card)).area().rect(&cx);
        assert_eq!((sheet_rect.pos.x, sheet_rect.pos.y, sheet_rect.size.x, sheet_rect.size.y), (0.0, 0.0, 390.0, 844.0), "Scrim must cover entire screen edge-to-edge: {sheet_rect:?}");
        assert!((card_rect.pos.x).abs() < 0.5 && (card_rect.size.x - 390.0).abs() < 0.5 && (card_rect.pos.y + card_rect.size.y - 844.0).abs() < 0.5, "Bottom sheet must sit flush at bottom edge-to-edge: {card_rect:?}");
        let reload_rect = panel.view.button(&cx, ids!(more_reload)).area().rect(&cx);
        let all_apps_rect = panel.view.button(&cx, ids!(more_all_apps)).area().rect(&cx);
        assert!(reload_rect.pos.x < all_apps_rect.pos.x && (reload_rect.pos.y - all_apps_rect.pos.y).abs() < 1.0, "Action tiles must form a horizontal WeChat icon row");

        let all_apps_uid = panel.view.button(&cx, ids!(more_all_apps)).widget_uid();
        let _ = tap(&mut cx, &mut panel, all_apps_uid);
        assert!(!panel.more_open && panel.showing_catalog && !panel.direct_agent);

        // Navigating to import shows the left `<` back button while `close` (`⊚`) exits directly.
        panel.show_import(&mut cx);
        draw_panel(&mut cx, &mut panel);
        assert!(panel.view.button(&cx, ids!(header.back)).visible());
        let emitted = tap(&mut cx, &mut panel, close_btn.widget_uid());
        assert!(emitted.iter().any(|a| matches!(a.downcast_ref::<MiniAppsAction>(), Some(MiniAppsAction::Close))));
    }
}
