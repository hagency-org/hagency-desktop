//! Native Makepad UI for the first-party pool-first Hagency workspace in Rinx.
use super::{client::*, model::*};
use crate::hagency::ui::OpenAgentChat;
use crate::shared::navigation_bar_button::NavigationBarButtonWidgetExt;
use ::hagency::native_owner::{
    AccountInventory, AgentStatus, ResourceAlertPage, ResourceDetail, ResourcePage, StoppedPage,
    ToolApprovalPage, WorkspacePage,
};
use hagency_core::recurring_quota::RenewalMode;
use hagency_store::management::ResourceSummary;
use makepad_widgets::*;
use serde_json::Value;
use std::sync::mpsc::{self, Receiver, Sender};

const CARD_SLOTS: usize = 16;
const SUB_SLOTS: usize = 6;

const ROW_IDS: [LiveId; CARD_SLOTS] = [
    id!(r0), id!(r1), id!(r2), id!(r3), id!(r4), id!(r5), id!(r6), id!(r7),
    id!(r8), id!(r9), id!(r10), id!(r11), id!(r12), id!(r13), id!(r14), id!(r15),
];
const TAB_IDS: [LiveId; 5] = [id!(t0), id!(t1), id!(t2), id!(t3), id!(t4)];
const SEG4_IDS: [LiveId; 4] = [id!(f0), id!(f1), id!(f2), id!(f3)];
const SEG5_IDS: [LiveId; 5] = [id!(f0), id!(f1), id!(f2), id!(f3), id!(f4)];
const SEG6_IDS: [LiveId; 6] = [id!(f0), id!(f1), id!(f2), id!(f3), id!(f4), id!(f5)];
const TIP_ROW_IDS: [LiveId; 6] = [id!(tip0), id!(tip1), id!(tip2), id!(tip3), id!(tip4), id!(tip5)];
const DELETE_STEP_IDS: [LiveId; 6] = [id!(pd0), id!(pd1), id!(pd2), id!(pd3), id!(pd4), id!(pd5)];
const OWNER_POOL_MINI_IDS: [LiveId; SUB_SLOTS] = [id!(op0), id!(op1), id!(op2), id!(op3), id!(op4), id!(op5)];
const TOPUP_IDS: [LiveId; SUB_SLOTS] = [id!(u0), id!(u1), id!(u2), id!(u3), id!(u4), id!(u5)];
const WORK_IDS: [LiveId; SUB_SLOTS] = [id!(w0), id!(w1), id!(w2), id!(w3), id!(w4), id!(w5)];
const ALERT_IDS: [LiveId; SUB_SLOTS] = [id!(a0), id!(a1), id!(a2), id!(a3), id!(a4), id!(a5)];
const WORKSPACE_IDS: [LiveId; SUB_SLOTS] = [id!(ws0), id!(ws1), id!(ws2), id!(ws3), id!(ws4), id!(ws5)];
const STOPPED_IDS: [LiveId; SUB_SLOTS] = [id!(s0), id!(s1), id!(s2), id!(s3), id!(s4), id!(s5)];
const HISTORY_IDS: [LiveId; SUB_SLOTS] = [id!(h0), id!(h1), id!(h2), id!(h3), id!(h4), id!(h5)];

const CIRCLE_ICON_IDS: [LiveId; 13] = [
    id!(ic_folder),
    id!(ic_robot),
    id!(ic_shield),
    id!(ic_device),
    id!(ic_link),
    id!(ic_plus),
    id!(ic_check),
    id!(ic_pause),
    id!(ic_grid),
    id!(ic_cpu),
    id!(ic_trash),
    id!(ic_usage),
    id!(ic_file),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
enum CircleGlyph {
    Folder,
    Robot,
    Shield,
    Device,
    Link,
    Plus,
    Check,
    Pause,
    Grid,
    Cpu,
    Trash,
    Usage,
    File,
}

impl CircleGlyph {
    fn id(self) -> LiveId {
        match self {
            Self::Folder => id!(ic_folder),
            Self::Robot => id!(ic_robot),
            Self::Shield => id!(ic_shield),
            Self::Device => id!(ic_device),
            Self::Link => id!(ic_link),
            Self::Plus => id!(ic_plus),
            Self::Check => id!(ic_check),
            Self::Pause => id!(ic_pause),
            Self::Grid => id!(ic_grid),
            Self::Cpu => id!(ic_cpu),
            Self::Trash => id!(ic_trash),
            Self::Usage => id!(ic_usage),
            Self::File => id!(ic_file),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IconTone {
    Accent,
    Warn,
    Ok,
    Danger,
    Muted,
    Info,
}

impl IconTone {
    fn shader_val(self) -> f64 {
        match self {
            Self::Accent => 0.0,
            Self::Warn => 1.0,
            Self::Ok => 2.0,
            Self::Danger => 3.0,
            Self::Muted => 4.0,
            Self::Info => 5.0,
        }
    }
}

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*

    mod.widgets.HagencyWorkspace = #(HagencyWorkspace::register_widget(vm)) {
        width: Fill
        height: Fill
        flow: Down
        spacing: 6
        padding: Inset{left: 20 right: 20 top: 12 bottom: 0}
        show_bg: true
        draw_bg.color: RINX_PAGE

        // Single-row top pill navigation bar (shown on top-level tabs).
        nav_bar := View {
            width: Fill
            height: Fit
            flow: Right
            spacing: 6
            align: Align{y: 0.5}

            t0 := HagencyNavTab {}
            t1 := HagencyNavTab {}
            t2 := HagencyNavTab {}
            t3 := HagencyNavTab {}
            t4 := HagencyNavTab {}

            role_btn := HagencyRoleBtn {text: "Applicant ▾"}

            refresh_slot := View {
                width: 44 height: 44 flow: Overlay align: Align{x: 0.5 y: 0.5}
                refresh_btn := HagencyIconPill {draw_icon +: {svg: mod.rinx_icons.refresh color: RINX_INK}}
                spinner := LoadingSpinner {visible: false width: 20 height: 20}
            }
        }

        // Inline role-switcher card (no Popover overlay crash).
        role_menu_wrap := View {
            visible: false
            width: Fill
            height: Fit
            align: Align{x: 1.0}
            padding: Inset{top: 2 bottom: 4}
            role_menu := HagencyList {
                width: 240
                role_applicant := HagencySettingsRow {
                    icon +: {ic_robot +: {visible: true}}
                    text_col +: {
                        title.text: #(crate::i18n::tr("Applicant"))
                        subtitle +: {visible: true text: #(crate::i18n::tr("Request and run Agents"))}
                    }
                    chev +: {visible: false}
                    value +: {visible: false text: "✓"}
                }
                HagencyInsetDivider {}
                role_owner := HagencySettingsRow {
                    icon +: {ic_folder +: {visible: true}}
                    text_col +: {
                        title.text: #(crate::i18n::tr("Resource Owner"))
                        subtitle +: {visible: true text: #(crate::i18n::tr("Share pools and approve requests"))}
                    }
                    chev +: {visible: false}
                    value +: {visible: false text: "✓"}
                }
                role_admin_div := HagencyInsetDivider {visible: false}
                role_admin := HagencySettingsRow {
                    visible: false
                    icon +: {ic_shield +: {visible: true}}
                    text_col +: {
                        title.text: #(crate::i18n::tr("Admin"))
                        subtitle +: {visible: true text: #(crate::i18n::tr("Review server admissions"))}
                    }
                    chev +: {visible: false}
                    value +: {visible: false text: "✓"}
                }
            }
        }

        // iOS-style detail page navigation bar (shown on detail routes).
        page_bar := View {
            visible: false
            width: Fill
            height: Fit
            flow: Down
            align: Align{x: 0.5}
            spacing: 4

            bar_inner := View {
                width: Fill{max: 720}
                height: 44
                flow: Overlay

                title_wrap := View {
                    width: Fill height: Fill
                    align: Align{x: 0.5 y: 0.5}
                    padding: Inset{left: 110 right: 110}
                    page_title := HagencyBarTitle {text: ""}
                }

                sides := View {
                    width: Fill height: Fill
                    flow: Right
                    align: Align{y: 0.5}
                    page_back := HagencyBackLink {text: #(crate::i18n::tr("Back"))}
                    page_cancel_btn := HagencyLinkBtn {
                        visible: false
                        text: #(crate::i18n::tr("Cancel"))
                    }
                    View {width: Fill height: 1}
                    page_spinner := LoadingSpinner {visible: false width: 18 height: 18 margin: Inset{right: 8}}
                    page_refresh := HagencyIconPill {
                        width: 40 height: 40
                        draw_icon +: {svg: mod.rinx_icons.refresh color: RINX_INK}
                    }
                    page_rename_btn := HagencyLinkBtn {
                        visible: false
                        text: #(crate::i18n::tr("Rename"))
                    }
                    page_done_btn := HagencyLinkBtn {
                        visible: false
                        draw_text +: {text_style: theme.font_bold{font_size: RINX_BODY_SIZE}}
                        text: #(crate::i18n::tr("Done"))
                    }
                }
            }
            HagencyDivider {}
        }

        // Main scrollable body with centered 720px reading column.
        body_scroll := ScrollYView {
            width: Fill
            height: Fill
            flow: Down
            align: Align{x: 0.5}
            padding: Inset{top: 4 bottom: 32}

            page_col := HagencyColumn {
                // Contextual banners (notice, undo removed ended agents, reauth, saved commands).
                banners := View {
                    width: Fill height: Fit flow: Down spacing: 8

                    notice_bar := RoundedView {
                        visible: false width: Fill height: Fit flow: Right spacing: 10 align: Align{y: 0.5}
                        padding: Inset{left: 14 right: 12 top: 10 bottom: 10}
                        show_bg: true
                        draw_bg +: {color: RINX_INFO_BG border_radius: 14.0}
                        notice_text := RinxLabel {
                            width: Fill flow: Flow.Right{wrap: true}
                            draw_text +: {color: RINX_INFO_FG}
                        }
                        notice_dismiss := HagencyLinkBtn {
                            height: 30 text: #(crate::i18n::tr("Dismiss"))
                        }
                    }

                    undo_bar := RoundedView {
                        visible: false width: Fill height: Fit flow: Right{wrap: true} spacing: 8 align: Align{y: 0.5}
                        padding: Inset{left: 14 right: 12 top: 10 bottom: 10}
                        show_bg: true
                        draw_bg +: {color: RINX_INFO_BG border_radius: 14.0}
                        undo_text := RinxLabel {
                            width: Fill flow: Flow.Right{wrap: true}
                            draw_text +: {color: RINX_INFO_FG}
                        }
                        undo_btn := HagencySoftPill {
                            height: 32 text: #(crate::i18n::tr("Undo"))
                        }
                        undo_ok := HagencyLinkBtn {
                            height: 32 text: #(crate::i18n::tr("OK"))
                        }
                    }

                    reauth_banner := RoundedView {
                        visible: false width: Fill height: Fit flow: Right{wrap: true} spacing: 10 align: Align{y: 0.5}
                        padding: Inset{left: 14 right: 12 top: 12 bottom: 12}
                        show_bg: true
                        draw_bg +: {color: RINX_WARNING_BG border_radius: 14.0}
                        reauth_text := RinxLabel {
                            width: Fill flow: Flow.Right{wrap: true}
                            text: #(crate::i18n::tr("Sign in again to continue managing Hagency resources."))
                            draw_text +: {color: RINX_WARNING_FG}
                        }
                        reauth_btn := HagencySoftPill {
                            height: 34 text: #(crate::i18n::tr("Sign in again"))
                        }
                    }

                    saved_banner := RoundedView {
                        visible: false width: Fill height: Fit flow: Right{wrap: true} spacing: 8 align: Align{y: 0.5}
                        padding: Inset{left: 14 right: 12 top: 12 bottom: 12}
                        show_bg: true
                        draw_bg +: {color: RINX_WARNING_BG border_radius: 14.0}
                        saved_text := RinxLabel {
                            width: Fill flow: Flow.Right{wrap: true}
                            draw_text +: {color: RINX_WARNING_FG}
                        }
                        saved_retry := HagencySoftPill {
                            height: 32 text: #(crate::i18n::tr("Retry"))
                        }
                        saved_ack := HagencyLinkBtn {
                            height: 32 text: #(crate::i18n::tr("Acknowledge"))
                        }
                    }
                }

                // =========================================================
                // 1. HOME / OVERVIEW PAGE
                // =========================================================
                overview_page := View {
                    visible: true width: Fill height: Fit flow: Down spacing: 8

                    hero := HagencyHero {
                        ov_title := HagencyHeroTitle {text: #(crate::i18n::tr("Applicant"))}
                        ov_subtitle := HagencyHeroCopy {text: ""}
                        ov_hero_actions := View {
                            width: Fill height: Fit flow: Right spacing: 10 padding: Inset{top: 4}
                            ov_primary_btn := HagencyHeroBtn {text: #(crate::i18n::tr("My Agents"))}
                        }
                    }

                    ov_section_lbl := HagencyListLabel {text: #(crate::i18n::tr("START OR CONTINUE YOUR WORK"))}

                    ov_list := HagencyList {
                        ov_row_pools := HagencySettingsRow {
                            icon +: {ic_folder +: {visible: true}}
                            text_col +: {
                                title.text: #(crate::i18n::tr("Resource Pools"))
                                subtitle +: {visible: true text: #(crate::i18n::tr("Pick a pool to request an Agent."))}
                            }
                            value +: {visible: true text: ""}
                        }
                        HagencyInsetDivider {}
                        ov_row_agents := HagencySettingsRow {
                            icon +: {ic_robot +: {visible: true}}
                            text_col +: {
                                title.text: #(crate::i18n::tr("My Agents"))
                                subtitle +: {visible: true text: #(crate::i18n::tr("Your pooled and local Agents."))}
                            }
                            value +: {visible: true text: ""}
                        }
                        ov_div_local := HagencyInsetDivider {}
                        ov_row_local := HagencySettingsRow {
                            icon +: {ic_device +: {visible: true}}
                            text_col +: {
                                title.text: #(crate::i18n::tr("Local Agents"))
                                subtitle +: {visible: true text: #(crate::i18n::tr("Uses your own model account on this computer."))}
                            }
                            value +: {visible: true text: ""}
                        }
                        ov_div_spaces := HagencyInsetDivider {}
                        ov_row_spaces := HagencySettingsRow {
                            icon +: {ic_grid +: {visible: true}}
                            text_col +: {
                                title.text: #(crate::i18n::tr("Agent Spaces"))
                                subtitle +: {visible: true text: #(crate::i18n::tr("Rooms and workspaces for your local Agents."))}
                            }
                        }
                        ov_div_hosting := HagencyInsetDivider {}
                        ov_row_hosting := HagencySettingsRow {
                            icon +: {ic_link +: {visible: true}}
                            text_col +: {
                                title.text: #(crate::i18n::tr("This Computer"))
                                subtitle +: {visible: true text: #(crate::i18n::tr("Hosting status and local provider daemon."))}
                            }
                        }
                    }

                    ov_account_note := HagencyListNote {text: ""}
                }

                // =========================================================
                // 2. LIST PAGE (Pools, My Agents, Owner Pools, Requests, Approvals, Admin)
                // =========================================================
                list_page := View {
                    visible: false width: Fill height: Fit flow: Down spacing: 8

                    list_header := View {
                        width: Fill height: Fit flow: Down spacing: 2
                        head_top := View {
                            width: Fill height: Fit flow: Right spacing: 8 align: Align{y: 0.5}
                            list_title := HagencyLargeTitle {text: ""}
                            list_secondary_btn := HagencyLinkBtn {visible: false text: ""}
                            list_primary_btn := HagencyLinkBtn {
                                visible: false
                                draw_icon +: {svg: mod.rinx_icons.add color: RINX_ACCENT}
                                text: ""
                            }
                        }
                        list_subtitle := HagencyListNote {text: ""}
                    }

                    // Optional quick-context grouped card ("THIS COMPUTER" / "ON OTHER TABS").
                    context_section := View {
                        visible: false width: Fill height: Fit flow: Down spacing: 4
                        context_label := HagencyListLabel {text: ""}
                        context_card := HagencyList {
                            context_row := View {
                                width: Fill height: Fit flow: Right spacing: 8 align: Align{y: 0.5}
                                padding: Inset{left: 4 right: 12 top: 2 bottom: 2}
                                tap := NavigationBarButton {
                                    width: Fill height: Fit flow: Right spacing: 12
                                    padding: Inset{left: 10 right: 6 top: 11 bottom: 11}
                                    align: Align{y: 0.5}
                                    draw_bg +: {color_hover: instance(RINX_HOVER) color_active: instance(RINX_SELECTED) border_radius: uniform(12.0)}
                                    icon := HagencyCircleIcon {}
                                    text_col := View {
                                        width: Fill height: Fit flow: Down spacing: 2
                                        title := RinxLabel {
                                            width: Fill padding: 0
                                            draw_text +: {color: RINX_INK text_style: theme.font_bold{font_size: RINX_BODY_SIZE}}
                                        }
                                        subtitle := HagencyHint {}
                                    }
                                    badge := HagencyCountBadge {visible: false}
                                    chev := RinxChevron {visible: false}
                                }
                                action_btn := HagencySoftPill {visible: false text: ""}
                            }
                        }
                    }

                    // Pill search bar.
                    search_row := View {
                        visible: false width: Fill height: Fit flow: Right spacing: 8 align: Align{y: 0.5}
                        padding: Inset{top: 4}
                        search_input := HagencySearchInput {empty_text: ""}
                        search_apply := HagencyMutedPill {text: #(crate::i18n::tr("Search"))}
                        search_clear := HagencyMutedPill {visible: false text: #(crate::i18n::tr("Clear"))}
                    }

                    // Segmented pill filter bar + circular (i) tip button.
                    filter_tabs_row := View {
                        visible: false width: Fill height: Fit flow: Right spacing: 8 align: Align{y: 0.0}

                        seg_4 := HagencySegments {
                            visible: false
                            f0 := HagencySegTab {} f1 := HagencySegTab {}
                            f2 := HagencySegTab {} f3 := HagencySegTab {}
                        }
                        seg_5 := HagencyWrapSegments {
                            visible: false
                            f0 := HagencySegTabFive {} f1 := HagencySegTabFive {} f2 := HagencySegTabFive {}
                            f3 := HagencySegTabFive {} f4 := HagencySegTabFive {}
                        }
                        seg_6 := HagencyWrapSegments {
                            visible: false
                            f0 := HagencySegTabSix {} f1 := HagencySegTabSix {} f2 := HagencySegTabSix {}
                            f3 := HagencySegTabSix {} f4 := HagencySegTabSix {} f5 := HagencySegTabSix {}
                        }

                        list_tip_btn := HagencyTipIconBtn {}
                    }

                    // Sleek white (i) tip card explaining each filter tab.
                    list_tip_card := HagencyList {
                        visible: false
                        tip_heading := HagencyListLabel {
                            padding: Inset{left: 14 right: 14 top: 12 bottom: 4}
                            text: #(crate::i18n::tr("WHAT EACH LIST SHOWS"))
                        }
                        tip0 := HagencyTipRow {} tip1 := HagencyTipRow {} tip2 := HagencyTipRow {}
                        tip3 := HagencyTipRow {} tip4 := HagencyTipRow {} tip5 := HagencyTipRow {}
                    }

                    // Uppercase section heading + right-aligned sort control.
                    section_head := View {
                        width: Fill height: Fit flow: Right spacing: 8 align: Align{y: 0.5}
                        padding: Inset{top: 4}
                        section_label := HagencyListLabel {width: Fill text: ""}
                        sort_btn := HagencyLinkBtn {
                            visible: false
                            height: 32
                            text: #(crate::i18n::tr("Name A–Z ⌄"))
                        }
                    }

                    empty_card := HagencyList {
                        visible: false
                        padding: Inset{left: 18 right: 18 top: 18 bottom: 18}
                        spacing: 4
                        empty_title := RinxLabel {
                            width: Fill flow: Flow.Right{wrap: true}
                            draw_text +: {color: RINX_INK text_style: theme.font_bold{font_size: RINX_BODY_SIZE}}
                            text: ""
                        }
                        empty_hint := HagencyHint {text: ""}
                    }

                    // Single grouped white inset list containing rows separated by inset hairlines.
                    list_card := HagencyList {
                        visible: false
                        r0 := HagencyListRow {} r1 := HagencyListRow {} r2 := HagencyListRow {} r3 := HagencyListRow {}
                        r4 := HagencyListRow {} r5 := HagencyListRow {} r6 := HagencyListRow {} r7 := HagencyListRow {}
                        r8 := HagencyListRow {} r9 := HagencyListRow {} r10 := HagencyListRow {} r11 := HagencyListRow {}
                        r12 := HagencyListRow {} r13 := HagencyListRow {} r14 := HagencyListRow {} r15 := HagencyListRow {}
                    }

                    list_footnote := HagencyListNote {visible: false text: ""}

                    // Secondary "YOUR POOLS" grouped list shown below Owner Agent Requests.
                    owner_pools_summary := View {
                        visible: false width: Fill height: Fit flow: Down spacing: 4
                        HagencyListLabel {text: #(crate::i18n::tr("YOUR POOLS"))}
                        card := HagencyList {
                            op0 := HagencySettingsRow {visible: false}
                            op1 := HagencySettingsRow {visible: false}
                            op2 := HagencySettingsRow {visible: false}
                            op3 := HagencySettingsRow {visible: false}
                            op4 := HagencySettingsRow {visible: false}
                            op5 := HagencySettingsRow {visible: false}
                        }
                    }

                    load_more_btn := HagencyWideSecondaryPill {
                        visible: false
                        text: #(crate::i18n::tr("Load more"))
                    }

                    remove_ended_btn := HagencyDangerWidePill {
                        visible: false
                        text: #(crate::i18n::tr("Remove Ended Agents"))
                    }
                }

                // =========================================================
                // 3. CODING AGENTS / NEW RESOURCE POOL PAGE (Owner tab + New Pool)
                // =========================================================
                create_pool_page := View {
                    visible: false width: Fill height: Fit flow: Down spacing: 8

                    cp_header := View {
                        width: Fill height: Fit flow: Down spacing: 4
                        head_top := View {
                            width: Fill height: Fit flow: Right spacing: 8 align: Align{y: 0.5}
                            cp_title := HagencyLargeTitle {text: #(crate::i18n::tr("Coding Agents"))}
                        }
                        cp_subtitle := HagencyListNote {
                            text: #(crate::i18n::tr("Share Codex, Claude Code or Octos on this computer as a pool, with its own model and reasoning."))
                        }
                        cp_bind_note := HagencyListNote {
                            text: #(crate::i18n::tr("A pool is bound to this computer and your account. A pool of the same provider account can't also be offered from another computer: to move, close its connection here first."))
                        }
                    }

                    // Card 1: Coding agent / Model / Reasoning rows.
                    config_card := HagencyList {
                        acct_row := View {
                            width: Fill height: Fit flow: Right spacing: 12 align: Align{y: 0.5}
                            padding: Inset{left: 16 right: 14 top: 10 bottom: 10}
                            RinxLabel {
                                width: Fill
                                draw_text +: {color: RINX_INK text_style: theme.font_bold{font_size: RINX_BODY_SIZE}}
                                text: #(crate::i18n::tr("Coding agent"))
                            }
                            cp_account_dd := HagencyDropDown {labels: [#(crate::i18n::tr("Choose"))]}
                        }
                        HagencyCardDivider {}
                        model_row := View {
                            width: Fill height: Fit flow: Right spacing: 12 align: Align{y: 0.5}
                            padding: Inset{left: 16 right: 14 top: 10 bottom: 10}
                            RinxLabel {
                                width: Fill
                                draw_text +: {color: RINX_INK text_style: theme.font_bold{font_size: RINX_BODY_SIZE}}
                                text: #(crate::i18n::tr("Model"))
                            }
                            cp_model_dd := HagencyDropDown {labels: [#(crate::i18n::tr("Choose a coding agent first"))]}
                        }
                        cp_reasoning_div := HagencyCardDivider {}
                        reasoning_row := View {
                            width: Fill height: Fit flow: Right spacing: 12 align: Align{y: 0.5}
                            padding: Inset{left: 16 right: 14 top: 10 bottom: 10}
                            RinxLabel {
                                width: Fill
                                draw_text +: {color: RINX_INK text_style: theme.font_bold{font_size: RINX_BODY_SIZE}}
                                text: #(crate::i18n::tr("Reasoning"))
                            }
                            cp_reasoning_dd := HagencyDropDown {labels: [#(crate::i18n::tr("Default"))]}
                        }
                    }
                    cp_reasoning_note := HagencyListNote {
                        visible: false
                        text: #(crate::i18n::tr("Higher reasoning thinks longer and uses more of the pool."))
                    }

                    // Card 2: NAME (plain name only, NO animal faces/avatars).
                    HagencyListLabel {text: #(crate::i18n::tr("NAME"))}
                    name_card := HagencyList {
                        padding: Inset{left: 14 right: 14 top: 12 bottom: 12}
                        cp_name_input := HagencyFieldInput {
                            is_read_only: true
                            empty_text: #(crate::i18n::tr("Filled in with the model's name"))
                        }
                    }
                    HagencyListNote {
                        text: #(crate::i18n::tr("Shown only on this computer. The name starts as the model's name."))
                    }

                    // Card 3: MONTHLY MAXIMUM (slider + M box + round pill presets + Claude containers switch).
                    HagencyListLabel {text: #(crate::i18n::tr("MONTHLY MAXIMUM"))}
                    cap_card := HagencyList {
                        padding: Inset{left: 16 right: 16 top: 14 bottom: 14}
                        spacing: 12
                        cp_amount := HagencyAmountEditor {}
                        presets := View {
                            width: Fill height: Fit flow: Flow.Right{wrap: true} spacing: 8
                            cp_p05m := HagencyPresetChip {label_idle.text: "0.5 M" label_active.text: "0.5 M"}
                            cp_p1m := HagencyPresetChip {label_idle.text: "1 M" label_active.text: "1 M"}
                            cp_p2m := HagencyPresetChip {label_idle.text: "2 M" label_active.text: "2 M"}
                            cp_p5m := HagencyPresetChip {label_idle.text: "5 M" label_active.text: "5 M"}
                        }
                        cp_containers_row := View {
                            visible: false width: Fill height: Fit flow: Down spacing: 8
                            HagencyDivider {}
                            sw_line := View {
                                width: Fill height: Fit flow: Right spacing: 12 align: Align{y: 0.5}
                                text_col := View {
                                    width: Fill height: Fit flow: Down spacing: 2
                                    RinxLabel {
                                        width: Fill
                                        draw_text +: {color: RINX_INK text_style: theme.font_bold{font_size: RINX_BODY_SIZE}}
                                        text: #(crate::i18n::tr("Run Agents in containers"))
                                    }
                                    HagencyHint {
                                        text: #(crate::i18n::tr("Each Agent runs in its own container and sees only its own folders."))
                                    }
                                }
                                cp_containers_switch := HagencySwitchBtn {}
                            }
                        }
                    }
                    HagencyListNote {
                        text: #(crate::i18n::tr("Next, connect it to a server and publish it from its page."))
                    }

                    cp_error := HagencyListNote {
                        visible: false
                        draw_text +: {color: RINX_DANGER_FG}
                        text: ""
                    }

                    cp_actions := View {
                        width: Fill height: Fit flow: Down spacing: 8 padding: Inset{top: 4}
                        cp_submit := HagencyCapsuleBtn {
                            draw_icon +: {svg: mod.rinx_icons.add color: RINX_ON_ACCENT}
                            text: #(crate::i18n::tr("Create Resource Pool"))
                        }
                        cp_cancel := HagencyWideSecondaryPill {
                            visible: false
                            text: #(crate::i18n::tr("Cancel"))
                        }
                    }

                    // Card 4: Expandable "WHAT THESE WORDS MEAN" glossary.
                    HagencyListLabel {text: #(crate::i18n::tr("WHAT THESE WORDS MEAN"))}
                    glossary_card := HagencyList {
                        g0 := HagencyGlossaryRow {
                            tap +: {text_col +: {
                                term.text: #(crate::i18n::tr("Monthly maximum"))
                                gist.text: #(crate::i18n::tr("The most it uses in a month"))
                            }}
                            body_wrap +: {body.text: #(crate::i18n::tr("The monthly ceiling on tokens this pool can supply across all Agents using it. You can raise or adjust it from the pool's page when permitted."))}
                        }
                        g1 := HagencyGlossaryRow {
                            divider +: {visible: true}
                            tap +: {text_col +: {
                                term.text: "1 M"
                                gist.text: #(crate::i18n::tr("One million tokens"))
                            }}
                            body_wrap +: {body.text: #(crate::i18n::tr("Token budgets are shown in millions (M). 0.5 M is 500,000 tokens; 1 M is 1,000,000 tokens."))}
                        }
                        g2 := HagencyGlossaryRow {
                            divider +: {visible: true}
                            tap +: {text_col +: {
                                term.text: #(crate::i18n::tr("Publish"))
                                gist.text: #(crate::i18n::tr("Lets people on the list request"))
                            }}
                            body_wrap +: {body.text: #(crate::i18n::tr("A new pool stays private on this computer until you offer it to your server and publish it so applicants can request Agents."))}
                        }
                    }
                }

                // =========================================================
                // 4. OWNER POOL DETAIL PAGE (matches 74-pool.png / 74-poolb.png / 75-rename.png)
                // =========================================================
                resource_detail_page := View {
                    visible: false width: Fill height: Fit flow: Down spacing: 8

                    // Dedicated clean Rename view (matches 75-rename.png: Cancel | Name | Done).
                    rd_rename_view := View {
                        visible: false width: Fill height: Fit flow: Down spacing: 6
                        HagencyListLabel {text: #(crate::i18n::tr("NAME"))}
                        rd_rename_card := HagencyList {
                            padding: Inset{left: 14 right: 14 top: 12 bottom: 12}
                            rd_name_input := HagencyFieldInput {empty_text: #(crate::i18n::tr("Local pool name"))}
                        }
                        HagencyListNote {
                            text: #(crate::i18n::tr("Only shown on this device. Leave it empty to show the model name."))
                        }
                    }

                    rd_body := View {
                        width: Fill height: Fit flow: Down spacing: 8

                        // Centered subtitle + clickable connection pill.
                        rd_hero := View {
                            width: Fill height: Fit flow: Right{wrap: true} spacing: 10
                            align: Align{x: 0.5 y: 0.5}
                            padding: Inset{top: 4 bottom: 6}
                            rd_meta := HagencySecondary {text: ""}
                            rd_conn_pill := NavigationBarButton {
                                width: Fit height: 28
                                flow: Right spacing: 6
                                padding: Inset{left: 10 right: 10}
                                align: Align{y: 0.5}
                                draw_bg +: {
                                    color_base: uniform(RINX_FIELD)
                                    color_hover: instance(RINX_HOVER)
                                    color_active: instance(RINX_SELECTED)
                                    border_radius: uniform(14.0)
                                    get_color: fn() -> vec4 {
                                        return self.color_base.mix(self.color_hover, max(self.hover, self.focus)).mix(self.color_active, self.active)
                                    }
                                }
                                dot := RoundedView {width: 8 height: 8 show_bg: true draw_bg +: {color: RINX_MUTED border_radius: 4.0}}
                                label := HagencySecondary {text: ""}
                                RinxChevron {width: 6 height: 10}
                            }
                        }

                        // 3 side-by-side white quick-action tiles.
                        rd_tiles := View {
                            width: Fill height: Fit flow: Right spacing: 8
                            padding: Inset{top: 2 bottom: 4}
                            tile_requests := HagencyQuickTile {
                                body +: {
                                    glyph +: {draw_icon +: {svg: mod.rinx_icons.shield}}
                                    label.text: #(crate::i18n::tr("Requests"))
                                }
                            }
                            tile_health := HagencyQuickTile {
                                body +: {
                                    glyph +: {draw_icon +: {svg: mod.rinx_icons.usage}}
                                    label.text: #(crate::i18n::tr("Health & Recovery"))
                                }
                            }
                            tile_sharing := HagencyQuickTile {
                                body +: {
                                    glyph +: {draw_icon +: {svg: mod.rinx_icons.lock}}
                                    label.text: #(crate::i18n::tr("Sharing & Access"))
                                }
                            }
                        }

                        // CAPACITY grouped white card.
                        HagencyListLabel {text: #(crate::i18n::tr("CAPACITY"))}
                        cap_card := HagencyList {
                            top := View {
                                width: Fill height: Fit flow: Down spacing: 8
                                padding: Inset{left: 16 right: 16 top: 16 bottom: 14}
                                rd_cap_big := HagencyStatValue {text: ""}
                                rd_cap_bar := HagencyCapacityBar {}
                                rd_cap_legend := HagencyHint {text: ""}
                            }
                            HagencyCardDivider {}
                            ceiling_row := View {
                                width: Fill height: Fit flow: Right spacing: 10 align: Align{y: 0.5}
                                padding: Inset{left: 16 right: 16 top: 12 bottom: 12}
                                text_col := View {
                                    width: Fill height: Fit flow: Down spacing: 2
                                    RinxLabel {
                                        width: Fill
                                        draw_text +: {color: RINX_INK text_style: theme.font_bold{font_size: RINX_BODY_SIZE}}
                                        text: #(crate::i18n::tr("Monthly maximum"))
                                    }
                                    rd_ceiling_note := HagencyHint {text: ""}
                                }
                                rd_ceiling_lock := Icon {
                                    visible: false width: 15 height: 15
                                    icon_walk: Walk{width: 15 height: 15}
                                    draw_icon +: {svg: mod.rinx_icons.lock color: RINX_MUTED}
                                }
                                rd_ceiling_val := RinxLabel {
                                    width: Fit
                                    draw_text +: {color: RINX_INK text_style: theme.font_bold{font_size: RINX_BODY_SIZE}}
                                    text: ""
                                }
                                rd_ceiling_btn := HagencySoftPill {
                                    visible: false height: 32
                                    text: #(crate::i18n::tr("Adjust"))
                                }
                            }
                            HagencyCardDivider {}
                            who_row := NavigationBarButton {
                                width: Fill height: Fit flow: Right spacing: 10 align: Align{y: 0.5}
                                padding: Inset{left: 16 right: 16 top: 12 bottom: 12}
                                draw_bg +: {color_hover: instance(RINX_HOVER) color_active: instance(RINX_SELECTED) border_radius: uniform(12.0)}
                                text_col := View {
                                    width: Fill height: Fit flow: Down spacing: 2
                                    RinxLabel {
                                        width: Fill
                                        draw_text +: {color: RINX_INK text_style: theme.font_bold{font_size: RINX_BODY_SIZE}}
                                        text: #(crate::i18n::tr("Who can request"))
                                    }
                                    rd_who_sub := HagencyHint {text: ""}
                                }
                                RinxChevron {}
                            }
                        }

                        // AGENTS AND SETTINGS grouped white card.
                        HagencyListLabel {text: #(crate::i18n::tr("AGENTS AND SETTINGS"))}
                        settings_card := HagencyList {
                            row_agents := HagencySettingsRow {
                                icon +: {ic_robot +: {visible: true}}
                                text_col +: {title.text: #(crate::i18n::tr("Agents using this pool"))}
                                value +: {visible: true text: ""}
                            }
                            HagencyInsetDivider {}
                            row_publish := HagencySettingsRow {
                                icon +: {ic_link +: {visible: true}}
                                text_col +: {
                                    title.text: #(crate::i18n::tr("Server and publishing"))
                                    subtitle +: {visible: true text: ""}
                                }
                                value +: {visible: true text: ""}
                            }
                            HagencyInsetDivider {}
                            row_model := View {
                                width: Fill height: Fit flow: Right spacing: 12 align: Align{y: 0.5}
                                padding: Inset{left: 14 right: 14 top: 12 bottom: 12}
                                icon := HagencyCircleIcon {ic_cpu +: {visible: true}}
                                text_col := View {
                                    width: Fill height: Fit flow: Down spacing: 2
                                    RinxLabel {
                                        width: Fill
                                        draw_text +: {color: RINX_INK text_style: theme.font_regular{font_size: RINX_BODY_SIZE}}
                                        text: #(crate::i18n::tr("Model"))
                                    }
                                    rd_model_sub := HagencyHint {text: ""}
                                }
                                Icon {
                                    width: 15 height: 15
                                    icon_walk: Walk{width: 15 height: 15}
                                    draw_icon +: {svg: mod.rinx_icons.lock color: RINX_MUTED}
                                }
                            }
                            HagencyInsetDivider {}
                            row_delete := HagencySettingsRow {
                                icon +: {ic_trash +: {visible: true}}
                                text_col +: {
                                    title +: {
                                        text: #(crate::i18n::tr("Delete This Pool"))
                                        draw_text +: {color: RINX_DANGER_FG}
                                    }
                                    subtitle +: {
                                        visible: true
                                        text: #(crate::i18n::tr("You'll first see what deleting it takes: its Agents, requests and server connection. Nothing changes until you confirm."))
                                    }
                                }
                            }
                        }

                        // Health & Recovery section (Alerts + Workspaces & Stopped tasks).
                        health_section := View {
                            width: Fill height: Fit flow: Down spacing: 6
                            HagencyListLabel {text: #(crate::i18n::tr("ALERTS"))}
                            alerts_panel := HagencyList {
                                rd_alerts_empty := HagencyListNote {
                                    visible: false
                                    padding: Inset{left: 16 right: 16 top: 12 bottom: 12}
                                    text: #(crate::i18n::tr("No active alerts."))
                                }
                                a0 := HagencySubRow {} a1 := HagencySubRow {} a2 := HagencySubRow {}
                                a3 := HagencySubRow {} a4 := HagencySubRow {} a5 := HagencySubRow {}
                            }

                            HagencyListLabel {text: #(crate::i18n::tr("WORKSPACES & STOPPED TASKS"))}
                            workspaces_panel := HagencyList {
                                rd_ops_empty := HagencyListNote {
                                    visible: false
                                    padding: Inset{left: 16 right: 16 top: 12 bottom: 12}
                                    text: #(crate::i18n::tr("No dirty workspaces or stopped tasks."))
                                }
                                ws0 := HagencySubRow {} ws1 := HagencySubRow {} ws2 := HagencySubRow {}
                                ws3 := HagencySubRow {} ws4 := HagencySubRow {} ws5 := HagencySubRow {}
                                s0 := HagencySubRow {} s1 := HagencySubRow {} s2 := HagencySubRow {}
                                s3 := HagencySubRow {} s4 := HagencySubRow {} s5 := HagencySubRow {}
                            }
                        }
                    }
                }

                // =========================================================
                // 5. GUIDED 6-STEP DELETE POOL PAGE (matches d1-ready-active.png / d2-running.png)
                // =========================================================
                pool_delete_page := View {
                    visible: false width: Fill height: Fit flow: Down spacing: 8

                    pd_header := View {
                        width: Fill height: Fit flow: Down spacing: 2
                        pd_title := HagencyLargeTitle {text: ""}
                        pd_summary := HagencyListNote {text: ""}
                    }

                    pd_steps_label := HagencyListLabel {text: #(crate::i18n::tr("WHAT DELETING TAKES"))}
                    steps_panel := HagencyList {
                        pd0 := HagencyDeleteStepRow {}
                        pd1 := HagencyDeleteStepRow {}
                        pd2 := HagencyDeleteStepRow {}
                        pd3 := HagencyDeleteStepRow {}
                        pd4 := HagencyDeleteStepRow {}
                        pd5 := HagencyDeleteStepRow {}
                    }
                    pd_steps_note := HagencyListNote {
                        text: #(crate::i18n::tr("Stopped Agents can't come back to this pool. Their applicants can request another."))
                    }

                    HagencyListLabel {text: #(crate::i18n::tr("WHAT STAYS"))}
                    stays_panel := HagencyList {
                        stay_usage := View {
                            width: Fill height: Fit flow: Right spacing: 12 align: Align{y: 0.5}
                            padding: Inset{left: 14 right: 14 top: 12 bottom: 12}
                            icon := HagencyCircleIcon {ic_usage +: {visible: true}}
                            text_col := View {
                                width: Fill height: Fit flow: Down spacing: 2
                                RinxLabel {
                                    width: Fill
                                    draw_text +: {color: RINX_INK text_style: theme.font_bold{font_size: RINX_BODY_SIZE}}
                                    text: #(crate::i18n::tr("Its history and usage records"))
                                }
                                HagencyHint {text: #(crate::i18n::tr("Kept, including usage not yet settled."))}
                            }
                        }
                        HagencyInsetDivider {}
                        stay_tool := View {
                            width: Fill height: Fit flow: Right spacing: 12 align: Align{y: 0.5}
                            padding: Inset{left: 14 right: 14 top: 12 bottom: 12}
                            icon := HagencyCircleIcon {ic_device +: {visible: true}}
                            text_col := View {
                                width: Fill height: Fit flow: Down spacing: 2
                                pd_stays_tool_title := RinxLabel {
                                    width: Fill
                                    draw_text +: {color: RINX_INK text_style: theme.font_bold{font_size: RINX_BODY_SIZE}}
                                    text: #(crate::i18n::tr("Your coding agent on this computer"))
                                }
                                pd_stays_tool_desc := HagencyHint {
                                    text: #(crate::i18n::tr("Sign-in and local settings stay untouched; you can create another pool any time."))
                                }
                            }
                        }
                    }

                    actions := View {
                        width: Fill height: Fit flow: Down spacing: 8 padding: Inset{top: 8}
                        pd_confirm_btn := HagencyDangerWidePill {text: #(crate::i18n::tr("Delete Pool"))}
                        pd_cancel_btn := HagencyWideSecondaryPill {text: #(crate::i18n::tr("Cancel"))}
                    }
                }

                // =========================================================
                // 6. POOL APPLY PAGE (Applicant requesting a new pooled Agent)
                // =========================================================
                pool_apply_page := View {
                    visible: false width: Fill height: Fit flow: Down spacing: 8

                    summary := View {
                        width: Fill height: Fit flow: Down spacing: 2
                        pa_title := HagencyLargeTitle {text: ""}
                        pa_meta := HagencyListNote {text: ""}
                    }

                    HagencyListLabel {text: #(crate::i18n::tr("AGENT DETAILS"))}
                    form := HagencyList {
                        padding: Inset{left: 16 right: 16 top: 14 bottom: 16}
                        spacing: 10
                        RinxLabel {
                            draw_text +: {color: RINX_INK text_style: theme.font_bold{font_size: RINX_BODY_SIZE}}
                            text: #(crate::i18n::tr("Agent name"))
                        }
                        pa_name := HagencyFieldInput {empty_text: #(crate::i18n::tr("e.g. Code Reviewer"))}
                        RinxLabel {
                            draw_text +: {color: RINX_INK text_style: theme.font_bold{font_size: RINX_BODY_SIZE}}
                            text: #(crate::i18n::tr("Capability"))
                        }
                        pa_capability := HagencyFieldInput {empty_text: #(crate::i18n::tr("coding"))}
                        RinxLabel {
                            draw_text +: {color: RINX_INK text_style: theme.font_bold{font_size: RINX_BODY_SIZE}}
                            text: #(crate::i18n::tr("Purpose / description"))
                        }
                        pa_desc := HagencyFieldInput {empty_text: #(crate::i18n::tr("Describe what this agent will work on"))}
                        HagencyDivider {}
                        RinxLabel {
                            draw_text +: {color: RINX_INK text_style: theme.font_bold{font_size: RINX_BODY_SIZE}}
                            text: #(crate::i18n::tr("Token limit"))
                        }
                        pa_tokens := HagencyFieldInput {empty_text: "1000000"}
                        presets := View {
                            width: Fill height: Fit flow: Flow.Right{wrap: true} spacing: 8
                            pa_p25 := HagencyPresetChip {label_idle.text: "25%" label_active.text: "25%"}
                            pa_p50 := HagencyPresetChip {label_idle.text: "50%" label_active.text: "50%"}
                            pa_p75 := HagencyPresetChip {label_idle.text: "75%" label_active.text: "75%"}
                            pa_p100 := HagencyPresetChip {label_idle.text: "100%" label_active.text: "100%"}
                        }
                        pa_renewal_row := View {
                            visible: false width: Fill height: Fit flow: Flow.Right{wrap: true} spacing: 8 align: Align{y: 0.5}
                            RinxLabel {
                                draw_text +: {color: RINX_INK text_style: theme.font_bold{font_size: RINX_BODY_SIZE}}
                                text: #(crate::i18n::tr("Renewal"))
                            }
                            pa_renew_auto := HagencyPresetChip {
                                label_idle.text: #(crate::i18n::tr("Automatic"))
                                label_active.text: #(crate::i18n::tr("Automatic"))
                            }
                            pa_renew_manual := HagencyPresetChip {
                                label_idle.text: #(crate::i18n::tr("Manual"))
                                label_active.text: #(crate::i18n::tr("Manual"))
                            }
                            pa_renew_state := HagencySecondary {text: ""}
                        }
                        pa_validation := HagencyHint {text: ""}
                    }

                    buttons := View {
                        width: Fill height: Fit flow: Down spacing: 8 padding: Inset{top: 4}
                        pa_submit := HagencyCapsuleBtn {text: #(crate::i18n::tr("Submit Request"))}
                        pa_cancel := HagencyWideSecondaryPill {text: #(crate::i18n::tr("Cancel"))}
                    }
                }

                // =========================================================
                // 7. POOL AGENT DETAIL PAGE
                // =========================================================
                agent_detail_page := View {
                    visible: false width: Fill height: Fit flow: Down spacing: 8

                    summary := HagencyList {
                        padding: Inset{left: 18 right: 18 top: 18 bottom: 18}
                        spacing: 10
                        align: Align{x: 0.5}
                        HagencyAvatar {}
                        ad_title := HagencyStatValue {text: ""}
                        ad_meta := HagencyHint {align: Align{x: 0.5} text: ""}
                        ad_budget_bar := HagencyCapacityBar {}
                        ad_budget := HagencySecondary {text: ""}
                        ad_actions := View {
                            width: Fill height: Fit flow: Flow.Right{wrap: true} spacing: 8
                            align: Align{x: 0.5}
                            padding: Inset{top: 6}
                            ad_open_chat := HagencySoftPill {visible: false text: #(crate::i18n::tr("Open Chat"))}
                            ad_approve := HagencySoftPill {visible: false text: #(crate::i18n::tr("Approve"))}
                            ad_reject := HagencyMutedPill {visible: false height: 36 text: #(crate::i18n::tr("Decline"))}
                            ad_renew := HagencySoftPill {visible: false text: #(crate::i18n::tr("Renew Period"))}
                            ad_reallocate := HagencyMutedPill {visible: false height: 36 text: #(crate::i18n::tr("Switch Renewal"))}
                            ad_stop := HagencyMutedPill {visible: false height: 36 text: #(crate::i18n::tr("Stop Agent"))}
                            ad_remove_ended := HagencyMutedPill {visible: false height: 36 text: #(crate::i18n::tr("Remove from My Agents"))}
                        }
                    }

                    topup_section := View {
                        visible: false width: Fill height: Fit flow: Down spacing: 4
                        HagencyListLabel {text: #(crate::i18n::tr("BUDGET TOP-UPS"))}
                        topup_panel := HagencyList {
                            topup_form := View {
                                visible: false width: Fill height: Fit flow: Down spacing: 8
                                padding: Inset{left: 16 right: 16 top: 14 bottom: 14}
                                ad_topup_tokens := HagencyFieldInput {empty_text: #(crate::i18n::tr("Additional tokens"))}
                                ad_topup_purpose := HagencyFieldInput {empty_text: #(crate::i18n::tr("Reason for top-up"))}
                                ad_topup_submit := HagencyCapsuleBtn {height: 40 text: #(crate::i18n::tr("Request Top-Up"))}
                            }
                            u0 := HagencySubRow {} u1 := HagencySubRow {} u2 := HagencySubRow {}
                            u3 := HagencySubRow {} u4 := HagencySubRow {} u5 := HagencySubRow {}
                        }
                    }

                    HagencyListLabel {text: #(crate::i18n::tr("RECENT WORK"))}
                    work_panel := HagencyList {
                        ad_work_empty := HagencyListNote {
                            visible: false
                            padding: Inset{left: 16 right: 16 top: 12 bottom: 12}
                            text: #(crate::i18n::tr("No recorded work items yet."))
                        }
                        w0 := HagencySubRow {} w1 := HagencySubRow {} w2 := HagencySubRow {}
                        w3 := HagencySubRow {} w4 := HagencySubRow {} w5 := HagencySubRow {}
                    }
                }

                // =========================================================
                // 8. ADMIN CONNECTION DETAIL PAGE
                // =========================================================
                connection_detail_page := View {
                    visible: false width: Fill height: Fit flow: Down spacing: 8

                    summary := HagencyList {
                        padding: Inset{left: 18 right: 18 top: 18 bottom: 18}
                        spacing: 10
                        cd_title := HagencyStatValue {text: ""}
                        cd_meta := HagencyHint {text: ""}
                        cd_actions := View {
                            width: Fill height: Fit flow: Flow.Right{wrap: true} spacing: 8 padding: Inset{top: 4}
                            cd_verify_btn := HagencySoftPill {text: #(crate::i18n::tr("Verify"))}
                            cd_resume_btn := HagencyMutedPill {height: 36 text: #(crate::i18n::tr("Resume"))}
                            cd_revoke_btn := HagencyMutedPill {height: 36 text: #(crate::i18n::tr("Revoke"))}
                        }
                    }

                    HagencyListLabel {text: #(crate::i18n::tr("CONNECTION HISTORY"))}
                    history_panel := HagencyList {
                        cd_history_empty := HagencyListNote {
                            visible: false
                            padding: Inset{left: 16 right: 16 top: 12 bottom: 12}
                            text: #(crate::i18n::tr("No history entries recorded."))
                        }
                        h0 := HagencySubRow {} h1 := HagencySubRow {} h2 := HagencySubRow {}
                        h3 := HagencySubRow {} h4 := HagencySubRow {} h5 := HagencySubRow {}
                    }
                }
            }
        }
    }
}

/// Actions emitted upward to `MiniAppsSurface` / `App`.
#[derive(Clone, Debug)]
pub enum HagencyWorkspaceAction {
    /// Switch to Rinx's native `OwnerDashboardHost` (Hosting view).
    OpenHosting,
    /// Open one of Rinx's native confirmation/configuration sheets without starting Splash.
    OpenNativeSheet(NativeSheetRequest),
    /// Open Rinx's local agents panel (`HagencyPanel`).
    OpenLocalAgents(Option<String>),
    /// Open Rinx's local agent spaces panel (`HagencyPanel`).
    OpenLocalSpaces,
    /// Close the workspace.
    Close,
}

#[derive(Clone, Debug, Default)]
#[allow(dead_code)]
enum RowAction {
    #[default]
    None,
    OpenPoolApply(String),
    OpenPoolAgent(String),
    OpenLocalAgent(String),
    OpenChatRoom(String),
    DecidePoolAgent {
        request_id: String,
        revision: i64,
        approve: bool,
    },
    DecideSharedApproval {
        id: String,
        digest: String,
        decision: &'static str,
    },
    OpenResourceDetail(String),
    DecideAdmission {
        request_id: String,
        revision: i64,
        approve: bool,
    },
    OpenConnectionDetail(String),
    OpenNativeSheet(NativeSheetRequest),
    OpenCreatePoolForAccount(String),
    OpenOwnerRequests,
}

#[derive(Clone, Debug, Default)]
struct RowBinding {
    row_tap: RowAction,
    trailing: RowAction,
    approve: RowAction,
    decline: RowAction,
}

#[derive(Clone, Debug, Default)]
enum SubAction {
    #[default]
    None,
    DecideTopUp {
        top_up_id: String,
        revision: i64,
        authority_revision: i64,
        approve: bool,
    },
    CancelTopUp {
        top_up_id: String,
        revision: i64,
    },
    TriageAlert {
        resource_id: String,
        alert_id: String,
        revision: String,
        to: &'static str,
    },
    ClearWorkspaceDirty {
        resource_id: String,
        workspace_id: String,
        revision: String,
    },
    ReviewStopped {
        assignment_id: String,
    },
}

#[derive(Clone, Debug, Default)]
struct SubBinding {
    act_a: SubAction,
    act_b: SubAction,
}

#[derive(Default)]
struct CachedData {
    pools: Vec<PoolSummary>,
    pools_next: Option<String>,
    pool_filter: String,
    search_query: String,
    sort_desc: bool,
    personal_agents: Vec<PersonalAgentItem>,
    pooled_agents: Vec<PoolAgentItem>,
    shared_approvals: Vec<SharedApprovalItem>,
    accounts: Option<AccountInventory>,
    owner_resources: Option<ResourcePage>,
    owner_connections: Vec<ConnectionItem>,
    owner_pending_requests: Vec<PoolAgentItem>,
    owner_requests: Vec<PoolAgentItem>,
    admin_admission: Vec<AdmissionInboxItem>,
    admin_admission_next: Option<String>,
    admin_admission_needs_action: bool,
    admin_connections: Vec<ConnectionItem>,
    admin_connections_next: Option<String>,
    agent_detail: Option<PoolAgentDetailState>,
    resource_detail: Option<ResourceDetailState>,
    connection_detail: Option<ConnectionDetailState>,
    account_models: Option<AccountModelsCatalog>,
    pool_delete: Option<PoolDeleteState>,
    my_agents_filter: MyAgentsFilter,
    pools_filter: PoolsFilter,
    owner_pools_filter: OwnerPoolsFilter,
    owner_requests_filter: OwnerRequestsFilter,
    hidden_agents: HiddenEndedAgentsStore,
    last_hidden_batch: Vec<String>,
}

struct PoolAgentDetailState {
    item: PoolAgentItem,
    #[allow(dead_code)]
    status: Option<AgentStatus>,
    budget: Option<AgentBudgetView>,
    topups: Vec<AgentTopUpItem>,
    work: Vec<AgentWorkItem>,
}

struct ResourceDetailState {
    detail: ResourceDetail,
    connection: Option<ConnectionItem>,
    alerts: Option<ResourceAlertPage>,
    stopped: Option<StoppedPage>,
    workspaces: Option<WorkspacePage>,
    #[allow(dead_code)]
    tool_approvals: Option<ToolApprovalPage>,
}

struct ConnectionDetailState {
    connection: ConnectionItem,
    history: Vec<Value>,
}

#[derive(Script, Widget)]
pub struct HagencyWorkspace {
    #[deref]
    view: View,
    #[rust]
    client: Option<WorkspaceClient>,
    #[rust]
    tx: Option<Sender<WorkspaceReply>>,
    #[rust]
    rx: Option<Receiver<WorkspaceReply>>,
    #[rust]
    seq: u64,
    #[rust]
    in_flight: usize,
    #[rust]
    bootstrapped: bool,
    #[rust]
    session: SessionInfo,
    #[rust]
    saved_commands: Vec<SavedCommandItem>,
    #[rust]
    role: RoleWorkspace,
    #[rust]
    route: Route,
    #[rust]
    back_stack: Vec<Route>,
    #[rust]
    data: CachedData,
    #[rust]
    apply_draft: PoolApplyDraft,
    #[rust]
    create_draft: PoolCreateDraft,
    #[rust]
    list_tip_open: bool,
    #[rust]
    role_menu_open: bool,
    #[rust]
    rd_rename_open: bool,
    #[rust]
    rd_health_expanded: bool,
    #[rust]
    glossary_open: Option<usize>,
    #[rust]
    pool_del_timer: Timer,
    #[rust]
    notice: Option<(String, bool)>,
    #[rust]
    needs_reauth: bool,
    #[rust]
    rows: Vec<RowBinding>,
    #[rust]
    owner_mini_pool_ids: Vec<String>,
    #[rust]
    context_tap_action: RowAction,
    #[rust]
    context_btn_action: RowAction,
    #[rust]
    topup_rows: Vec<SubBinding>,
    #[rust]
    alert_rows: Vec<SubBinding>,
    #[rust]
    workspace_rows: Vec<SubBinding>,
    #[rust]
    stopped_rows: Vec<SubBinding>,
}

impl Default for Route {
    fn default() -> Self {
        Self::Overview
    }
}

impl ScriptHook for HagencyWorkspace {
    fn on_after_apply(
        &mut self,
        vm: &mut ScriptVm,
        apply: &Apply,
        _scope: &mut Scope,
        _value: ScriptValue,
    ) {
        if apply.is_script_reapply() {
            self.render(vm.cx_mut());
        }
    }
}

impl Widget for HagencyWorkspace {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        self.drain_replies(cx);
        if self.pool_del_timer.is_event(event).is_some() {
            self.on_pool_delete_timer(cx);
        }
        if let Event::KeyDown(ke) = event
            && ke.key_code == KeyCode::Escape
            && (self.list_tip_open || self.role_menu_open || self.rd_rename_open)
        {
            self.list_tip_open = false;
            self.role_menu_open = false;
            self.rd_rename_open = false;
            self.render(cx);
        }
        self.view.handle_event(cx, event, scope);
        let Event::Actions(actions) = event else {
            return;
        };
        self.handle_chrome_actions(cx, actions);
        self.handle_banner_actions(cx, actions);
        self.handle_overview_actions(cx, actions);
        self.handle_list_actions(cx, actions);
        self.handle_pool_apply_actions(cx, actions);
        self.handle_agent_detail_actions(cx, actions);
        self.handle_resource_detail_actions(cx, actions);
        self.handle_connection_detail_actions(cx, actions);
        self.handle_pool_delete_actions(cx, actions);
        self.handle_create_pool_actions(cx, actions);
    }

    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        self.view.draw_walk(cx, scope, walk)
    }
}

impl HagencyWorkspace {
    /// Ensure session client exists and bootstrap / load the current route.
    pub fn open(&mut self, cx: &mut Cx) {
        if self.tx.is_none() {
            let (tx, rx) = mpsc::channel();
            self.tx = Some(tx);
            self.rx = Some(rx);
        }
        if self.client.is_none() {
            match WorkspaceClient::open() {
                Ok(client) => self.client = Some(client),
                Err(err) => {
                    if matches!(self.route, Route::PoolDelete { .. })
                        && let Some(del) = self.data.pool_delete.as_mut()
                    {
                        cx.stop_timer(self.pool_del_timer);
                        del.phase = PoolDeletePhase::Failed;
                        del.error = Some(format_error(&err));
                    }
                    self.set_notice(cx, format_error(&err), true);
                    self.render(cx);
                    return;
                }
            }
        }
        if !self.bootstrapped {
            self.send(cx, WorkspaceRequest::Bootstrap);
            self.load_current_route(cx);
        } else {
            self.render(cx);
        }
    }

    /// Deep-link from room/notification cards directly to owner approvals or a specific pool request.
    pub fn open_pool_request(&mut self, cx: &mut Cx, request_id: String, role: RoleWorkspace) {
        self.open(cx);
        self.set_role(cx, role, false);
        self.push_route(cx, Route::PoolAgentDetail { id: request_id });
    }

    /// Deep-link from room/notification cards directly to pending approvals.
    pub fn open_owner_approvals(&mut self, cx: &mut Cx) {
        self.open(cx);
        self.set_role(cx, RoleWorkspace::Owner, false);
        self.navigate_tab(cx, WorkspaceTab::OwnerRequests);
    }

    /// Called by `MiniAppsSurface` after a native confirmation sheet completes.
    pub fn on_native_sheet_completed(&mut self, cx: &mut Cx, ok: bool, message: &str) {
        if ok {
            self.needs_reauth = false;
            self.set_notice(cx, crate::i18n::tr("Changes saved.").to_owned(), false);
            self.refresh_current(cx);
        } else if !message.is_empty() && !message.contains("cancelled") {
            self.set_notice(cx, format_error(message), true);
            self.render(cx);
        }
    }

    /// Close and retire the workspace's daemon management handle.
    pub fn close(&mut self, cx: &mut Cx) {
        cx.stop_timer(self.pool_del_timer);
        if let Some(client) = self.client.take() {
            client.retire();
        }
        self.bootstrapped = false;
        self.in_flight = 0;
        self.list_tip_open = false;
        self.role_menu_open = false;
        self.rd_rename_open = false;
        self.view.redraw(cx);
    }

    fn send(&mut self, cx: &mut Cx, req: WorkspaceRequest) {
        let Some(client) = self.client.as_ref() else {
            if let Ok(opened) = WorkspaceClient::open() {
                self.client = Some(opened);
            } else {
                self.set_notice(cx, format_error("matrix_sign_in_required"), true);
                return;
            }
            return self.send(cx, req);
        };
        let Some(tx) = self.tx.clone() else {
            return;
        };
        self.seq = self.seq.wrapping_add(1);
        self.in_flight += 1;
        client.send(self.seq, req, tx);
        self.sync_busy_spinners(cx);
        self.view.redraw(cx);
    }

    fn sync_busy_spinners(&self, cx: &mut Cx) {
        let busy = self.in_flight > 0;
        self.view
            .button(cx, ids!(nav_bar.refresh_slot.refresh_btn))
            .set_visible(cx, !busy);
        self.view
            .widget(cx, ids!(nav_bar.refresh_slot.spinner))
            .set_visible(cx, busy);
        self.view
            .widget(cx, ids!(page_bar.bar_inner.sides.page_spinner))
            .set_visible(cx, busy);
    }

    fn drain_replies(&mut self, cx: &mut Cx) {
        let mut replies = Vec::new();
        if let Some(rx) = self.rx.as_ref() {
            while let Ok(reply) = rx.try_recv() {
                replies.push(reply);
            }
        }
        if replies.is_empty() {
            return;
        }
        for reply in replies {
            self.in_flight = self.in_flight.saturating_sub(1);
            match reply.outcome {
                Ok(data) => self.apply_data(cx, data),
                Err(err) => {
                    if err == "reauthentication_required" || err == "management_scope_changed" {
                        self.needs_reauth = err == "reauthentication_required";
                        if err == "management_scope_changed" {
                            if let Some(c) = self.client.take() {
                                c.retire();
                            }
                            self.bootstrapped = false;
                        }
                    }
                    if matches!(self.route, Route::PoolDelete { .. })
                        && let Some(del) = self.data.pool_delete.as_mut()
                    {
                        cx.stop_timer(self.pool_del_timer);
                        del.phase = PoolDeletePhase::Failed;
                        del.error = Some(format_error(&err));
                    }
                    self.set_notice(cx, format_error(&err), true);
                }
            }
        }
        self.render(cx);
    }

    fn apply_data(&mut self, cx: &mut Cx, data: WorkspaceData) {
        match data {
            WorkspaceData::Bootstrap { session, saved } => {
                self.bootstrapped = true;
                self.needs_reauth = false;
                if self.data.hidden_agents.account() != session.account {
                    self.data.hidden_agents =
                        HiddenEndedAgentsStore::load_for(&session.account, crate::app_data_dir());
                    self.data.last_hidden_batch.clear();
                }
                self.session = session;
                self.saved_commands = saved;
                if self.role == RoleWorkspace::Admin && !self.session.can_decide_inbox {
                    self.role = RoleWorkspace::Applicant;
                    self.route = Route::Overview;
                    self.back_stack.clear();
                }
            }
            WorkspaceData::SavedCommands(saved) => {
                self.saved_commands = saved;
                self.set_notice(cx, crate::i18n::tr("Pending command queue updated.").to_owned(), false);
            }
            WorkspaceData::Pools { items, next_after } => {
                self.data.pools = items;
                self.data.pools_next = next_after;
            }
            WorkspaceData::MyAgents { personal, pooled } => {
                self.data.personal_agents = personal;
                self.data.pooled_agents = pooled;
            }
            WorkspaceData::PoolAgentDetail {
                item,
                status,
                budget,
                topups,
                work,
            } => {
                self.data.agent_detail = Some(PoolAgentDetailState {
                    item: *item,
                    status: status.map(|b| *b),
                    budget,
                    topups,
                    work,
                });
            }
            WorkspaceData::PoolAgentSubmitted(item) => {
                self.set_notice(cx, crate::i18n::tr("Pool agent request submitted.").to_owned(), false);
                let id = item.id.clone();
                self.data.agent_detail = Some(PoolAgentDetailState {
                    item: *item,
                    status: None,
                    budget: None,
                    topups: Vec::new(),
                    work: Vec::new(),
                });
                self.route = Route::PoolAgentDetail { id: id.clone() };
                self.send(cx, WorkspaceRequest::LoadPoolAgentDetail { id });
            }
            WorkspaceData::Approvals { shared } => {
                self.data.shared_approvals = shared;
            }
            WorkspaceData::Accounts(inventory) => {
                self.data.accounts = Some(inventory);
                if matches!(self.route, Route::CreatePool | Route::Accounts) {
                    self.sync_create_pool_account_dropdown(cx);
                }
            }
            WorkspaceData::AccountModels(catalog) => {
                self.data.account_models = Some(catalog);
                self.create_draft.model_idx = 0;
                self.create_draft.reasoning_idx = 0;
                if let Some(cat) = self.data.account_models.as_ref()
                    && let Some(first) = cat.models.first()
                {
                    self.create_draft.name = first.label.clone();
                    if let Some(def) = first.default_reasoning.as_deref()
                        && let Some(idx) = first.reasoning_options.iter().position(|r| r == def)
                    {
                        self.create_draft.reasoning_idx = idx;
                    }
                }
                self.sync_create_pool_model_dropdowns(cx);
            }
            WorkspaceData::PoolDeletePlan(plan) => {
                if let Some(del) = self.data.pool_delete.as_mut()
                    && del.resource_id == plan.resource_id
                {
                    del.apply_plan(&plan);
                }
            }
            WorkspaceData::PoolDeleteStep(outcome) => {
                self.handle_pool_delete_step_outcome(cx, outcome);
            }
            WorkspaceData::OwnerPools {
                page,
                connections,
                pending_requests,
            } => {
                self.data.owner_resources = Some(page);
                self.data.owner_connections = connections;
                self.data.owner_pending_requests = pending_requests;
            }
            WorkspaceData::ResourceDetail {
                detail,
                connection,
                alerts,
                stopped,
                workspaces,
                tool_approvals,
            } => {
                let current_name = detail
                    .resource
                    .local_name
                    .as_ref()
                    .map(|n| n.name.clone())
                    .unwrap_or_default();
                self.view
                    .text_input(
                        cx,
                        ids!(body_scroll.page_col.resource_detail_page.rd_rename_view.rd_rename_card.rd_name_input),
                    )
                    .set_text(cx, &current_name);
                self.data.resource_detail = Some(ResourceDetailState {
                    detail: *detail,
                    connection,
                    alerts,
                    stopped,
                    workspaces,
                    tool_approvals,
                });
            }
            WorkspaceData::OwnerRequests { items } => {
                self.data.owner_requests = items;
            }
            WorkspaceData::AdminAdmission { items, next_after } => {
                self.data.admin_admission = items;
                self.data.admin_admission_next = next_after;
            }
            WorkspaceData::AdminConnections { items, next_after } => {
                self.data.admin_connections = items;
                self.data.admin_connections_next = next_after;
            }
            WorkspaceData::AdminConnectionDetail {
                connection,
                history,
            } => {
                self.data.connection_detail = Some(ConnectionDetailState {
                    connection,
                    history,
                });
            }
            WorkspaceData::ActionApplied(msg) => {
                self.rd_rename_open = false;
                self.set_notice(cx, crate::i18n::tr(msg).to_owned(), false);
                self.refresh_current(cx);
            }
        }
    }

    fn set_notice(&mut self, cx: &mut Cx, text: String, is_error: bool) {
        self.notice = Some((text, is_error));
        self.view.redraw(cx);
    }

    pub fn set_role(&mut self, cx: &mut Cx, role: RoleWorkspace, load: bool) {
        if role == RoleWorkspace::Admin && !self.session.can_decide_inbox {
            return;
        }
        self.role = role;
        self.back_stack.clear();
        self.list_tip_open = false;
        self.role_menu_open = false;
        self.rd_rename_open = false;
        self.data.search_query.clear();
        self.data.last_hidden_batch.clear();
        cx.stop_timer(self.pool_del_timer);
        self.route = role.default_tab().root_route();
        if load {
            self.load_current_route(cx);
        }
        self.render(cx);
    }

    fn navigate_tab(&mut self, cx: &mut Cx, tab: WorkspaceTab) {
        if tab == WorkspaceTab::Hosting {
            cx.action(HagencyWorkspaceAction::OpenHosting);
            return;
        }
        self.back_stack.clear();
        self.list_tip_open = false;
        self.role_menu_open = false;
        self.rd_rename_open = false;
        self.data.search_query.clear();
        self.view
            .text_input(cx, ids!(body_scroll.page_col.list_page.search_row.search_input))
            .set_text(cx, "");
        if tab != WorkspaceTab::MyAgents {
            self.data.last_hidden_batch.clear();
        }
        cx.stop_timer(self.pool_del_timer);
        self.route = tab.root_route();
        if matches!(self.route, Route::Accounts) {
            self.init_create_pool_defaults(cx, None);
        }
        self.load_current_route(cx);
        self.render(cx);
    }

    fn push_route(&mut self, cx: &mut Cx, next: Route) {
        self.list_tip_open = false;
        self.role_menu_open = false;
        self.rd_rename_open = false;
        if !matches!(next, Route::MyAgents) {
            self.data.last_hidden_batch.clear();
        }
        if !matches!(next, Route::PoolDelete { .. }) {
            cx.stop_timer(self.pool_del_timer);
        }
        if self.route != next {
            self.back_stack.push(self.route.clone());
            self.route = next;
        }
        self.load_current_route(cx);
        self.render(cx);
    }

    fn go_back(&mut self, cx: &mut Cx) {
        self.list_tip_open = false;
        self.role_menu_open = false;
        self.rd_rename_open = false;
        cx.stop_timer(self.pool_del_timer);
        if let Some(prev) = self.back_stack.pop() {
            self.route = prev;
        } else {
            self.route = self.role.default_tab().root_route();
        }
        if !matches!(self.route, Route::MyAgents) {
            self.data.last_hidden_batch.clear();
        }
        self.load_current_route(cx);
        self.render(cx);
    }

    fn refresh_current(&mut self, cx: &mut Cx) {
        self.send(cx, WorkspaceRequest::LoadSavedCommands);
        self.load_current_route(cx);
    }

    fn load_current_route(&mut self, cx: &mut Cx) {
        match self.route.clone() {
            Route::Overview => match self.role {
                RoleWorkspace::Applicant => {
                    self.send(cx, WorkspaceRequest::LoadPools { after: None, capability: None });
                    self.send(cx, WorkspaceRequest::LoadMyAgents);
                    self.send(cx, WorkspaceRequest::LoadApprovals);
                }
                RoleWorkspace::Owner => {
                    self.send(cx, WorkspaceRequest::LoadOwnerPools { after: None });
                }
                RoleWorkspace::Admin => {
                    self.send(
                        cx,
                        WorkspaceRequest::LoadAdminAdmission {
                            after: None,
                            needs_my_action: true,
                        },
                    );
                    self.send(cx, WorkspaceRequest::LoadAdminConnections { after: None });
                }
            },
            Route::MyAgents => self.send(cx, WorkspaceRequest::LoadMyAgents),
            Route::PoolAgentDetail { id } => {
                self.send(cx, WorkspaceRequest::LoadPoolAgentDetail { id });
            }
            Route::Pools => {
                let cap = non_empty(&self.data.pool_filter);
                self.send(
                    cx,
                    WorkspaceRequest::LoadPools {
                        after: None,
                        capability: cap,
                    },
                );
                if self.data.pooled_agents.is_empty() {
                    self.send(cx, WorkspaceRequest::LoadMyAgents);
                }
            }
            Route::PoolApply { pool_id } => {
                if let Some(pool) = self.data.pools.iter().find(|p| p.id == pool_id).cloned() {
                    self.prepare_pool_apply_draft(cx, &pool);
                } else {
                    self.send(cx, WorkspaceRequest::LoadPools { after: None, capability: None });
                }
            }
            Route::Approvals => self.send(cx, WorkspaceRequest::LoadApprovals),
            Route::Accounts | Route::CreatePool => {
                if self.create_draft.monthly_tokens_text.is_empty() {
                    self.init_create_pool_defaults(cx, None);
                }
                if self.data.accounts.is_none() {
                    self.send(cx, WorkspaceRequest::LoadAccounts);
                } else {
                    self.sync_create_pool_account_dropdown(cx);
                }
            }
            Route::OwnerPools => self.send(cx, WorkspaceRequest::LoadOwnerPools { after: None }),
            Route::ResourceDetail { id } => {
                self.send(cx, WorkspaceRequest::LoadResourceDetail { id });
            }
            Route::PoolDelete { id, name, framework } => {
                self.data.pool_delete = Some(PoolDeleteState::loading(
                    id.clone(),
                    name.clone(),
                    framework.clone(),
                ));
                self.send(
                    cx,
                    WorkspaceRequest::PlanPoolDelete {
                        resource_id: id,
                        name,
                        framework,
                    },
                );
            }
            Route::OwnerRequests => {
                self.send(cx, WorkspaceRequest::LoadOwnerRequests);
                if self.data.owner_resources.is_none() {
                    self.send(cx, WorkspaceRequest::LoadOwnerPools { after: None });
                }
            }
            Route::Hosting => cx.action(HagencyWorkspaceAction::OpenHosting),
            Route::LocalAgent { agent_id } => {
                cx.action(HagencyWorkspaceAction::OpenLocalAgents(agent_id));
            }
            Route::LocalSpaces => cx.action(HagencyWorkspaceAction::OpenLocalSpaces),
            Route::AdminAdmission => {
                self.send(
                    cx,
                    WorkspaceRequest::LoadAdminAdmission {
                        after: None,
                        needs_my_action: self.data.admin_admission_needs_action,
                    },
                );
            }
            Route::AdminConnections => {
                self.send(cx, WorkspaceRequest::LoadAdminConnections { after: None });
            }
            Route::AdminConnectionDetail { id } => {
                self.send(cx, WorkspaceRequest::LoadAdminConnectionDetail { id });
            }
        }
    }

    fn prepare_pool_apply_draft(&mut self, cx: &mut Cx, pool: &PoolSummary) {
        if self.apply_draft.pool_id == pool.id {
            return;
        }
        let default_cap = pool.capabilities.first().cloned().unwrap_or_else(|| "coding".into());
        let default_tokens = pool
            .effective_request_limit()
            .map(|l| (l / 4).max(1).to_string())
            .unwrap_or_default();
        self.apply_draft = PoolApplyDraft {
            pool_id: pool.id.clone(),
            name: String::new(),
            capability: default_cap.clone(),
            description: String::new(),
            requested_tokens_text: default_tokens.clone(),
            renewal_mode: pool.renewal_mode,
            field_error: None,
        };
        self.view
            .text_input(cx, ids!(body_scroll.page_col.pool_apply_page.form.pa_name))
            .set_text(cx, "");
        self.view
            .text_input(cx, ids!(body_scroll.page_col.pool_apply_page.form.pa_capability))
            .set_text(cx, &default_cap);
        self.view
            .text_input(cx, ids!(body_scroll.page_col.pool_apply_page.form.pa_desc))
            .set_text(cx, "");
        self.view
            .text_input(cx, ids!(body_scroll.page_col.pool_apply_page.form.pa_tokens))
            .set_text(cx, &default_tokens);
    }

    fn handle_chrome_actions(&mut self, cx: &mut Cx, actions: &Actions) {
        if self
            .view
            .button(cx, ids!(page_bar.bar_inner.sides.page_back))
            .clicked(actions)
        {
            self.go_back(cx);
            return;
        }
        if self
            .view
            .button(cx, ids!(nav_bar.refresh_slot.refresh_btn))
            .clicked(actions)
            || self
                .view
                .button(cx, ids!(page_bar.bar_inner.sides.page_refresh))
                .clicked(actions)
        {
            self.refresh_current(cx);
            return;
        }
        if self
            .view
            .button(cx, ids!(page_bar.bar_inner.sides.page_rename_btn))
            .clicked(actions)
        {
            self.rd_rename_open = true;
            self.render(cx);
            return;
        }
        if self
            .view
            .button(cx, ids!(page_bar.bar_inner.sides.page_cancel_btn))
            .clicked(actions)
        {
            self.rd_rename_open = false;
            self.render(cx);
            return;
        }
        if self
            .view
            .button(cx, ids!(page_bar.bar_inner.sides.page_done_btn))
            .clicked(actions)
        {
            self.submit_resource_rename(cx);
            return;
        }
        if self.view.button(cx, ids!(nav_bar.role_btn)).clicked(actions) {
            self.role_menu_open = !self.role_menu_open;
            self.render(cx);
            return;
        }
        if self
            .view
            .navigation_bar_button(cx, ids!(role_menu_wrap.role_menu.role_applicant))
            .clicked(actions)
        {
            self.set_role(cx, RoleWorkspace::Applicant, true);
            return;
        }
        if self
            .view
            .navigation_bar_button(cx, ids!(role_menu_wrap.role_menu.role_owner))
            .clicked(actions)
        {
            self.set_role(cx, RoleWorkspace::Owner, true);
            return;
        }
        if self
            .view
            .navigation_bar_button(cx, ids!(role_menu_wrap.role_menu.role_admin))
            .clicked(actions)
        {
            self.set_role(cx, RoleWorkspace::Admin, true);
            return;
        }
        let tabs = self.role.tabs();
        for (idx, tab) in tabs.iter().enumerate() {
            if idx >= TAB_IDS.len() {
                break;
            }
            if self
                .view
                .navigation_bar_button(cx, &[id!(nav_bar), TAB_IDS[idx]])
                .clicked(actions)
            {
                self.navigate_tab(cx, *tab);
                return;
            }
        }
    }

    fn handle_banner_actions(&mut self, cx: &mut Cx, actions: &Actions) {
        if self
            .view
            .button(cx, ids!(body_scroll.page_col.banners.notice_bar.notice_dismiss))
            .clicked(actions)
        {
            self.notice = None;
            self.render(cx);
        }
        if self
            .view
            .button(cx, ids!(body_scroll.page_col.banners.undo_bar.undo_btn))
            .clicked(actions)
        {
            let batch = std::mem::take(&mut self.data.last_hidden_batch);
            if !batch.is_empty() {
                self.data.hidden_agents.restore_batch(&batch);
                self.data.hidden_agents.save(crate::app_data_dir());
                self.render(cx);
            }
        } else if self
            .view
            .button(cx, ids!(body_scroll.page_col.banners.undo_bar.undo_ok))
            .clicked(actions)
        {
            self.data.last_hidden_batch.clear();
            self.render(cx);
        }
        if self
            .view
            .button(cx, ids!(body_scroll.page_col.banners.reauth_banner.reauth_btn))
            .clicked(actions)
        {
            cx.action(HagencyWorkspaceAction::OpenNativeSheet(
                NativeSheetRequest::Reauthenticate,
            ));
        }
        if let Some(first) = self.saved_commands.first().cloned() {
            if self
                .view
                .button(cx, ids!(body_scroll.page_col.banners.saved_banner.saved_retry))
                .clicked(actions)
            {
                self.send(
                    cx,
                    WorkspaceRequest::RetrySavedCommand {
                        command_id: first.command_id,
                    },
                );
            } else if self
                .view
                .button(cx, ids!(body_scroll.page_col.banners.saved_banner.saved_ack))
                .clicked(actions)
            {
                self.send(
                    cx,
                    WorkspaceRequest::AcknowledgeSavedCommand {
                        command_id: first.command_id,
                    },
                );
            }
        }
    }

    fn handle_overview_actions(&mut self, cx: &mut Cx, actions: &Actions) {
        if !matches!(self.route, Route::Overview) {
            return;
        }
        if self
            .view
            .button(
                cx,
                ids!(body_scroll.page_col.overview_page.hero.ov_hero_actions.ov_primary_btn),
            )
            .clicked(actions)
        {
            match self.role {
                RoleWorkspace::Admin => self.navigate_tab(cx, WorkspaceTab::AdminAdmission),
                RoleWorkspace::Owner => self.navigate_tab(cx, WorkspaceTab::OwnerPools),
                RoleWorkspace::Applicant => self.navigate_tab(cx, WorkspaceTab::MyAgents),
            }
            return;
        }
        if self
            .view
            .navigation_bar_button(cx, ids!(body_scroll.page_col.overview_page.ov_list.ov_row_pools))
            .clicked(actions)
        {
            if self.role == RoleWorkspace::Admin {
                self.navigate_tab(cx, WorkspaceTab::AdminAdmission);
            } else {
                self.navigate_tab(cx, WorkspaceTab::Pools);
            }
        } else if self
            .view
            .navigation_bar_button(cx, ids!(body_scroll.page_col.overview_page.ov_list.ov_row_agents))
            .clicked(actions)
        {
            if self.role == RoleWorkspace::Admin {
                self.navigate_tab(cx, WorkspaceTab::AdminConnections);
            } else {
                self.navigate_tab(cx, WorkspaceTab::MyAgents);
            }
        } else if self
            .view
            .navigation_bar_button(cx, ids!(body_scroll.page_col.overview_page.ov_list.ov_row_local))
            .clicked(actions)
        {
            cx.action(HagencyWorkspaceAction::OpenLocalAgents(None));
        } else if self
            .view
            .navigation_bar_button(cx, ids!(body_scroll.page_col.overview_page.ov_list.ov_row_spaces))
            .clicked(actions)
        {
            cx.action(HagencyWorkspaceAction::OpenLocalSpaces);
        } else if self
            .view
            .navigation_bar_button(cx, ids!(body_scroll.page_col.overview_page.ov_list.ov_row_hosting))
            .clicked(actions)
        {
            cx.action(HagencyWorkspaceAction::OpenHosting);
        }
    }

    fn handle_list_actions(&mut self, cx: &mut Cx, actions: &Actions) {
        if !self.is_list_route() {
            return;
        }
        if self
            .view
            .button(
                cx,
                ids!(body_scroll.page_col.list_page.list_header.head_top.list_primary_btn),
            )
            .clicked(actions)
        {
            match self.route {
                Route::MyAgents => cx.action(HagencyWorkspaceAction::OpenLocalAgents(None)),
                Route::OwnerPools => self.open_create_pool(cx, None),
                Route::AdminAdmission => {
                    self.data.admin_admission_needs_action = !self.data.admin_admission_needs_action;
                    self.load_current_route(cx);
                }
                _ => {}
            }
            return;
        }
        if self
            .view
            .button(
                cx,
                ids!(body_scroll.page_col.list_page.list_header.head_top.list_secondary_btn),
            )
            .clicked(actions)
        {
            match self.route {
                Route::MyAgents => cx.action(HagencyWorkspaceAction::OpenLocalSpaces),
                Route::OwnerPools => cx.action(HagencyWorkspaceAction::OpenHosting),
                _ => {}
            }
            return;
        }
        if self
            .view
            .navigation_bar_button(
                cx,
                ids!(body_scroll.page_col.list_page.context_section.context_card.context_row.tap),
            )
            .clicked(actions)
        {
            let act = self.context_tap_action.clone();
            self.dispatch_row_action(cx, act);
            return;
        }
        if self
            .view
            .button(
                cx,
                ids!(body_scroll.page_col.list_page.context_section.context_card.context_row.action_btn),
            )
            .clicked(actions)
        {
            let act = self.context_btn_action.clone();
            self.dispatch_row_action(cx, act);
            return;
        }
        if self
            .view
            .button(cx, ids!(body_scroll.page_col.list_page.filter_tabs_row.list_tip_btn))
            .clicked(actions)
        {
            self.list_tip_open = !self.list_tip_open;
            self.render(cx);
            return;
        }
        for (idx, fid) in SEG4_IDS.iter().enumerate() {
            if self
                .view
                .navigation_bar_button(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(list_page), id!(filter_tabs_row), id!(seg_4), *fid],
                )
                .clicked(actions)
            {
                self.select_list_filter(cx, idx);
                return;
            }
        }
        for (idx, fid) in SEG5_IDS.iter().enumerate() {
            if self
                .view
                .navigation_bar_button(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(list_page), id!(filter_tabs_row), id!(seg_5), *fid],
                )
                .clicked(actions)
            {
                self.select_list_filter(cx, idx);
                return;
            }
        }
        for (idx, fid) in SEG6_IDS.iter().enumerate() {
            if self
                .view
                .navigation_bar_button(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(list_page), id!(filter_tabs_row), id!(seg_6), *fid],
                )
                .clicked(actions)
            {
                self.select_list_filter(cx, idx);
                return;
            }
        }
        if self
            .view
            .button(cx, ids!(body_scroll.page_col.list_page.section_head.sort_btn))
            .clicked(actions)
        {
            self.data.sort_desc = !self.data.sort_desc;
            self.render(cx);
            return;
        }
        if self
            .view
            .button(cx, ids!(body_scroll.page_col.list_page.remove_ended_btn))
            .clicked(actions)
        {
            self.hide_visible_ended_agents(cx);
            return;
        }
        if self
            .view
            .button(cx, ids!(body_scroll.page_col.list_page.search_row.search_apply))
            .clicked(actions)
            || self
                .view
                .text_input(cx, ids!(body_scroll.page_col.list_page.search_row.search_input))
                .returned(actions)
                .is_some()
        {
            let q = self
                .view
                .text_input(cx, ids!(body_scroll.page_col.list_page.search_row.search_input))
                .text()
                .trim()
                .to_owned();
            self.data.search_query = q.clone();
            if matches!(self.route, Route::Pools) {
                self.data.pool_filter = q;
            }
            self.render(cx);
            return;
        }
        if self
            .view
            .button(cx, ids!(body_scroll.page_col.list_page.search_row.search_clear))
            .clicked(actions)
        {
            self.data.search_query.clear();
            self.data.pool_filter.clear();
            self.view
                .text_input(cx, ids!(body_scroll.page_col.list_page.search_row.search_input))
                .set_text(cx, "");
            self.render(cx);
            return;
        }
        if self
            .view
            .button(cx, ids!(body_scroll.page_col.list_page.load_more_btn))
            .clicked(actions)
        {
            match self.route {
                Route::Pools => {
                    if let Some(after) = self.data.pools_next.clone() {
                        let capability = non_empty(&self.data.pool_filter);
                        self.send(
                            cx,
                            WorkspaceRequest::LoadPools {
                                after: Some(after),
                                capability,
                            },
                        );
                    }
                }
                Route::OwnerPools => {
                    if let Some(after) = self
                        .data
                        .owner_resources
                        .as_ref()
                        .and_then(|p| p.next_after.clone())
                    {
                        self.send(cx, WorkspaceRequest::LoadOwnerPools { after: Some(after) });
                    }
                }
                Route::AdminAdmission => {
                    if let Some(after) = self.data.admin_admission_next.clone() {
                        self.send(
                            cx,
                            WorkspaceRequest::LoadAdminAdmission {
                                after: Some(after),
                                needs_my_action: self.data.admin_admission_needs_action,
                            },
                        );
                    }
                }
                Route::AdminConnections => {
                    if let Some(after) = self.data.admin_connections_next.clone() {
                        self.send(
                            cx,
                            WorkspaceRequest::LoadAdminConnections { after: Some(after) },
                        );
                    }
                }
                _ => {}
            }
            return;
        }

        // Secondary "YOUR POOLS" rows under Owner Requests.
        for (idx, op_id) in OWNER_POOL_MINI_IDS.iter().enumerate() {
            let Some(res_id) = self.owner_mini_pool_ids.get(idx).cloned() else {
                break;
            };
            if self
                .view
                .navigation_bar_button(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(list_page), id!(owner_pools_summary), id!(card), *op_id],
                )
                .clicked(actions)
            {
                self.push_route(cx, Route::ResourceDetail { id: res_id });
                return;
            }
        }

        for (idx, row_id) in ROW_IDS.iter().enumerate() {
            let Some(binding) = self.rows.get(idx).cloned() else {
                break;
            };
            if self
                .view
                .button(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(list_page), id!(list_card), *row_id, id!(main_row), id!(trailing_btn)],
                )
                .clicked(actions)
            {
                self.dispatch_row_action(cx, binding.trailing);
                return;
            }
            if self
                .view
                .button(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(list_page), id!(list_card), *row_id, id!(decision_row), id!(approve_btn)],
                )
                .clicked(actions)
            {
                self.dispatch_row_action(cx, binding.approve);
                return;
            }
            if self
                .view
                .button(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(list_page), id!(list_card), *row_id, id!(decision_row), id!(decline_btn)],
                )
                .clicked(actions)
            {
                self.dispatch_row_action(cx, binding.decline);
                return;
            }
            if self
                .view
                .navigation_bar_button(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(list_page), id!(list_card), *row_id, id!(main_row), id!(row_tap)],
                )
                .clicked(actions)
            {
                self.dispatch_row_action(cx, binding.row_tap);
                return;
            }
        }
    }

    fn dispatch_row_action(&mut self, cx: &mut Cx, action: RowAction) {
        match action {
            RowAction::None => {}
            RowAction::OpenPoolApply(pool_id) => {
                if let Some(pool) = self.data.pools.iter().find(|p| p.id == pool_id).cloned() {
                    self.prepare_pool_apply_draft(cx, &pool);
                }
                self.push_route(cx, Route::PoolApply { pool_id });
            }
            RowAction::OpenPoolAgent(id) => {
                self.push_route(cx, Route::PoolAgentDetail { id });
            }
            RowAction::OpenLocalAgent(agent_id) => {
                cx.action(HagencyWorkspaceAction::OpenLocalAgents(if agent_id.is_empty() {
                    None
                } else {
                    Some(agent_id)
                }));
            }
            RowAction::OpenChatRoom(room_id) => {
                if let Ok(parsed) = matrix_sdk::ruma::OwnedRoomId::try_from(room_id.as_str()) {
                    cx.action(OpenAgentChat { room_id: parsed });
                }
            }
            RowAction::DecidePoolAgent {
                request_id,
                revision,
                approve,
            } => {
                self.send(
                    cx,
                    WorkspaceRequest::DecidePoolAgent {
                        request_id,
                        expected_revision: revision,
                        approve,
                    },
                );
            }
            RowAction::DecideSharedApproval {
                id,
                digest,
                decision,
            } => {
                self.send(
                    cx,
                    WorkspaceRequest::DecideSharedApproval {
                        id,
                        digest,
                        decision: decision.to_owned(),
                    },
                );
            }
            RowAction::OpenResourceDetail(id) => {
                self.push_route(cx, Route::ResourceDetail { id });
            }
            RowAction::DecideAdmission {
                request_id,
                revision,
                approve,
            } => {
                self.send(
                    cx,
                    WorkspaceRequest::DecideAdminAdmission {
                        request_id,
                        expected_revision: revision,
                        approve,
                    },
                );
            }
            RowAction::OpenConnectionDetail(id) => {
                self.push_route(cx, Route::AdminConnectionDetail { id });
            }
            RowAction::OpenNativeSheet(req) => {
                cx.action(HagencyWorkspaceAction::OpenNativeSheet(req));
            }
            RowAction::OpenCreatePoolForAccount(account_id) => {
                self.open_create_pool(cx, Some(account_id));
            }
            RowAction::OpenOwnerRequests => {
                self.navigate_tab(cx, WorkspaceTab::OwnerRequests);
            }
        }
    }

    fn handle_pool_apply_actions(&mut self, cx: &mut Cx, actions: &Actions) {
        let Route::PoolApply { pool_id } = self.route.clone() else {
            return;
        };
        let Some(pool) = self.data.pools.iter().find(|p| p.id == pool_id).cloned() else {
            return;
        };
        if let Some(limit) = pool.effective_request_limit() {
            let pct = if self
                .view
                .navigation_bar_button(cx, ids!(body_scroll.page_col.pool_apply_page.form.presets.pa_p25))
                .clicked(actions)
            {
                Some(25)
            } else if self
                .view
                .navigation_bar_button(cx, ids!(body_scroll.page_col.pool_apply_page.form.presets.pa_p50))
                .clicked(actions)
            {
                Some(50)
            } else if self
                .view
                .navigation_bar_button(cx, ids!(body_scroll.page_col.pool_apply_page.form.presets.pa_p75))
                .clicked(actions)
            {
                Some(75)
            } else if self
                .view
                .navigation_bar_button(cx, ids!(body_scroll.page_col.pool_apply_page.form.presets.pa_p100))
                .clicked(actions)
            {
                Some(100)
            } else {
                None
            };
            if let Some(p) = pct {
                let val = ((limit as i128 * p as i128) / 100).max(1) as i64;
                let text = val.to_string();
                self.apply_draft.requested_tokens_text = text.clone();
                self.view
                    .text_input(cx, ids!(body_scroll.page_col.pool_apply_page.form.pa_tokens))
                    .set_text(cx, &text);
                self.render(cx);
                return;
            }
        }
        if self
            .view
            .navigation_bar_button(cx, ids!(body_scroll.page_col.pool_apply_page.form.pa_renewal_row.pa_renew_auto))
            .clicked(actions)
        {
            self.apply_draft.renewal_mode = Some(RenewalMode::Automatic);
            self.render(cx);
            return;
        }
        if self
            .view
            .navigation_bar_button(cx, ids!(body_scroll.page_col.pool_apply_page.form.pa_renewal_row.pa_renew_manual))
            .clicked(actions)
        {
            self.apply_draft.renewal_mode = Some(RenewalMode::Owner);
            self.render(cx);
            return;
        }
        if self
            .view
            .button(cx, ids!(body_scroll.page_col.pool_apply_page.buttons.pa_cancel))
            .clicked(actions)
        {
            self.go_back(cx);
            return;
        }
        if self
            .view
            .button(cx, ids!(body_scroll.page_col.pool_apply_page.buttons.pa_submit))
            .clicked(actions)
        {
            self.apply_draft.name = self
                .view
                .text_input(cx, ids!(body_scroll.page_col.pool_apply_page.form.pa_name))
                .text()
                .trim()
                .to_owned();
            self.apply_draft.capability = self
                .view
                .text_input(cx, ids!(body_scroll.page_col.pool_apply_page.form.pa_capability))
                .text()
                .trim()
                .to_owned();
            self.apply_draft.description = self
                .view
                .text_input(cx, ids!(body_scroll.page_col.pool_apply_page.form.pa_desc))
                .text()
                .trim()
                .to_owned();
            self.apply_draft.requested_tokens_text = self
                .view
                .text_input(cx, ids!(body_scroll.page_col.pool_apply_page.form.pa_tokens))
                .text()
                .trim()
                .to_owned();
            if self.apply_draft.name.is_empty() {
                self.apply_draft.field_error = Some("Enter an agent name.".into());
                self.render(cx);
                return;
            }
            if self.apply_draft.capability.is_empty() {
                self.apply_draft.field_error = Some("Enter a capability.".into());
                self.render(cx);
                return;
            }
            let tokens = match self.apply_draft.validate_tokens(&pool) {
                Ok(t) => t,
                Err(msg) => {
                    self.apply_draft.field_error = Some(msg.to_owned());
                    self.render(cx);
                    return;
                }
            };
            let Some(grant_rev) = pool.grant_revision else {
                self.apply_draft.field_error =
                    Some("Pool does not have an active published grant.".into());
                self.render(cx);
                return;
            };
            self.apply_draft.field_error = None;
            self.send(
                cx,
                WorkspaceRequest::SubmitPoolApply {
                    pool_id: pool.id,
                    expected_pool_revision: pool.revision,
                    expected_grant_revision: grant_rev,
                    name: self.apply_draft.name.clone(),
                    capability: self.apply_draft.capability.clone(),
                    description: self.apply_draft.description.clone(),
                    requested_tokens: tokens,
                    renewal_mode: self.apply_draft.renewal_mode,
                },
            );
        }
    }

    fn handle_agent_detail_actions(&mut self, cx: &mut Cx, actions: &Actions) {
        if !matches!(self.route, Route::PoolAgentDetail { .. }) {
            return;
        }
        let Some(detail) = self.data.agent_detail.as_ref() else {
            return;
        };
        let item = detail.item.clone();
        let budget = detail.budget.clone();

        if self
            .view
            .button(cx, ids!(body_scroll.page_col.agent_detail_page.summary.ad_actions.ad_open_chat))
            .clicked(actions)
        {
            if let Ok(room_id) = matrix_sdk::ruma::OwnedRoomId::try_from(item.room_id.as_str()) {
                cx.action(OpenAgentChat { room_id });
            }
            return;
        }
        if self
            .view
            .button(cx, ids!(body_scroll.page_col.agent_detail_page.summary.ad_actions.ad_approve))
            .clicked(actions)
        {
            self.send(
                cx,
                WorkspaceRequest::DecidePoolAgent {
                    request_id: item.id,
                    expected_revision: item.revision,
                    approve: true,
                },
            );
            return;
        }
        if self
            .view
            .button(cx, ids!(body_scroll.page_col.agent_detail_page.summary.ad_actions.ad_reject))
            .clicked(actions)
        {
            self.send(
                cx,
                WorkspaceRequest::DecidePoolAgent {
                    request_id: item.id,
                    expected_revision: item.revision,
                    approve: false,
                },
            );
            return;
        }
        if self
            .view
            .button(cx, ids!(body_scroll.page_col.agent_detail_page.summary.ad_actions.ad_renew))
            .clicked(actions)
        {
            self.send(
                cx,
                WorkspaceRequest::RenewPoolAgent {
                    request_id: item.id,
                    expected_revision: item.revision,
                    expected_period_key: item.period_key,
                },
            );
            return;
        }
        if self
            .view
            .button(cx, ids!(body_scroll.page_col.agent_detail_page.summary.ad_actions.ad_reallocate))
            .clicked(actions)
        {
            if let Some(grant_rev) = item.current_grant_revision {
                let next_mode = match item.renewal_mode {
                    Some(RenewalMode::Automatic) => RenewalMode::Owner,
                    _ => RenewalMode::Automatic,
                };
                self.send(
                    cx,
                    WorkspaceRequest::ReallocatePoolAgent {
                        request_id: item.id,
                        expected_revision: item.revision,
                        expected_grant_revision: grant_rev,
                        renewal_mode: next_mode,
                    },
                );
            }
            return;
        }
        if self
            .view
            .button(cx, ids!(body_scroll.page_col.agent_detail_page.summary.ad_actions.ad_stop))
            .clicked(actions)
        {
            self.send(
                cx,
                WorkspaceRequest::StopPoolAgent {
                    request_id: item.id,
                    expected_revision: item.revision,
                },
            );
            return;
        }
        if self
            .view
            .button(cx, ids!(body_scroll.page_col.agent_detail_page.summary.ad_actions.ad_remove_ended))
            .clicked(actions)
        {
            if item.is_ended() {
                let added = self.data.hidden_agents.hide_batch(&[item.id]);
                if !added.is_empty() {
                    self.data.hidden_agents.save(crate::app_data_dir());
                    self.data.last_hidden_batch = added;
                }
                self.back_stack.clear();
                self.route = Route::MyAgents;
                self.render(cx);
            }
            return;
        }
        if self
            .view
            .button(
                cx,
                ids!(body_scroll.page_col.agent_detail_page.topup_section.topup_panel.topup_form.ad_topup_submit),
            )
            .clicked(actions)
        {
            if let Some(b) = budget {
                let tokens_str = self
                    .view
                    .text_input(
                        cx,
                        ids!(body_scroll.page_col.agent_detail_page.topup_section.topup_panel.topup_form.ad_topup_tokens),
                    )
                    .text();
                let purpose = self
                    .view
                    .text_input(
                        cx,
                        ids!(body_scroll.page_col.agent_detail_page.topup_section.topup_panel.topup_form.ad_topup_purpose),
                    )
                    .text()
                    .trim()
                    .to_owned();
                let Ok(add_tokens) = tokens_str.trim().parse::<i64>() else {
                    self.set_notice(cx, crate::i18n::tr("Enter a positive token amount.").to_owned(), true);
                    return;
                };
                if add_tokens <= 0 {
                    self.set_notice(cx, crate::i18n::tr("Enter a positive token amount.").to_owned(), true);
                    return;
                }
                let owner_funded = b.can_owner_fund_direct || b.can_owner_fund;
                self.send(
                    cx,
                    WorkspaceRequest::RequestTopUp {
                        request_id: b.request_id,
                        expected_request_revision: b.request_revision,
                        expected_assignment_generation: b.assignment_generation,
                        expected_budget_revision: b.budget_revision,
                        expected_budget_digest: b.budget_digest,
                        add_tokens,
                        purpose: if purpose.is_empty() {
                            "Additional budget".into()
                        } else {
                            purpose
                        },
                        owner_funded,
                    },
                );
            }
            return;
        }
        for (idx, sub_id) in TOPUP_IDS.iter().enumerate() {
            let Some(binding) = self.topup_rows.get(idx).cloned() else {
                break;
            };
            if self
                .view
                .button(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(agent_detail_page), id!(topup_section), id!(topup_panel), *sub_id, id!(body), id!(actions), id!(act_a)],
                )
                .clicked(actions)
            {
                self.dispatch_sub_action(cx, binding.act_a);
                return;
            }
            if self
                .view
                .button(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(agent_detail_page), id!(topup_section), id!(topup_panel), *sub_id, id!(body), id!(actions), id!(act_b)],
                )
                .clicked(actions)
            {
                self.dispatch_sub_action(cx, binding.act_b);
                return;
            }
        }
    }

    fn submit_resource_rename(&mut self, cx: &mut Cx) {
        let Some(rd) = self.data.resource_detail.as_ref() else {
            return;
        };
        let resource_id = rd.detail.resource.id.clone();
        let name_rev = rd
            .detail
            .resource
            .local_name
            .as_ref()
            .map(|n| n.revision)
            .unwrap_or(0);
        let name = self
            .view
            .text_input(
                cx,
                ids!(body_scroll.page_col.resource_detail_page.rd_rename_view.rd_rename_card.rd_name_input),
            )
            .text()
            .trim()
            .to_owned();
        self.send(
            cx,
            WorkspaceRequest::RenameResource {
                resource_id,
                expected_name_revision: name_rev,
                name,
            },
        );
    }

    fn handle_resource_detail_actions(&mut self, cx: &mut Cx, actions: &Actions) {
        if !matches!(self.route, Route::ResourceDetail { .. }) {
            return;
        }
        if self.rd_rename_open {
            if self
                .view
                .text_input(
                    cx,
                    ids!(body_scroll.page_col.resource_detail_page.rd_rename_view.rd_rename_card.rd_name_input),
                )
                .returned(actions)
                .is_some()
            {
                self.submit_resource_rename(cx);
            }
            return;
        }
        let Some(rd) = self.data.resource_detail.as_ref() else {
            return;
        };
        let resource_id = rd.detail.resource.id.clone();
        let revision = rd.detail.resource.revision.clone();
        let published = rd.detail.resource.published;
        let framework = rd.detail.resource.framework.clone();
        let connection_id = rd.connection.as_ref().map(|c| c.id.clone());
        let ceiling_allowed = rd.detail.ceiling_amendment.allowed;
        let ceiling_seq = rd.detail.ceiling_amendment.sequence;
        let current_tokens = rd
            .detail
            .ceiling
            .as_ref()
            .and_then(|c| c.tokens.map(u64::from))
            .unwrap_or(1_000_000);
        let label = pool_display_name(&rd.detail.resource);

        // Quick action tiles.
        if self
            .view
            .navigation_bar_button(cx, ids!(body_scroll.page_col.resource_detail_page.rd_body.rd_tiles.tile_requests))
            .clicked(actions)
            || self
                .view
                .navigation_bar_button(
                    cx,
                    ids!(body_scroll.page_col.resource_detail_page.rd_body.settings_card.row_agents),
                )
                .clicked(actions)
        {
            self.navigate_tab(cx, WorkspaceTab::OwnerRequests);
            return;
        }
        if self
            .view
            .navigation_bar_button(cx, ids!(body_scroll.page_col.resource_detail_page.rd_body.rd_tiles.tile_health))
            .clicked(actions)
        {
            self.rd_health_expanded = !self.rd_health_expanded;
            self.render(cx);
            return;
        }
        if self
            .view
            .navigation_bar_button(cx, ids!(body_scroll.page_col.resource_detail_page.rd_body.rd_tiles.tile_sharing))
            .clicked(actions)
            || self
                .view
                .navigation_bar_button(
                    cx,
                    ids!(body_scroll.page_col.resource_detail_page.rd_body.cap_card.who_row),
                )
                .clicked(actions)
        {
            if let Some(contribution_id) = connection_id {
                cx.action(HagencyWorkspaceAction::OpenNativeSheet(
                    NativeSheetRequest::ReviewGrant {
                        contribution_id,
                        proposed_tokens: None,
                        proposed_per_request_tokens: None,
                        succession: None,
                        choose_people: false,
                    },
                ));
            } else {
                let coordinator = self.session.account.clone();
                self.send(
                    cx,
                    WorkspaceRequest::OfferConnection {
                        resource_id,
                        expected_revision: revision,
                        label,
                        coordinator_mxid: coordinator,
                    },
                );
            }
            return;
        }

        // Connection pill or "Server and publishing" row: offer if unconnected, else publish/unpublish.
        if self
            .view
            .navigation_bar_button(cx, ids!(body_scroll.page_col.resource_detail_page.rd_body.rd_hero.rd_conn_pill))
            .clicked(actions)
            || self
                .view
                .navigation_bar_button(
                    cx,
                    ids!(body_scroll.page_col.resource_detail_page.rd_body.settings_card.row_publish),
                )
                .clicked(actions)
        {
            if connection_id.is_none() {
                let coordinator = self.session.account.clone();
                self.send(
                    cx,
                    WorkspaceRequest::OfferConnection {
                        resource_id,
                        expected_revision: revision,
                        label,
                        coordinator_mxid: coordinator,
                    },
                );
            } else {
                self.send(
                    cx,
                    WorkspaceRequest::PublishResource {
                        resource_id,
                        expected_revision: revision,
                        published: !published,
                    },
                );
            }
            return;
        }

        if self
            .view
            .button(
                cx,
                ids!(body_scroll.page_col.resource_detail_page.rd_body.cap_card.ceiling_row.rd_ceiling_btn),
            )
            .clicked(actions)
        {
            if ceiling_allowed {
                cx.action(HagencyWorkspaceAction::OpenNativeSheet(
                    NativeSheetRequest::AmendCeiling {
                        resource_id,
                        expected_revision: revision,
                        expected_ceiling_sequence: ceiling_seq,
                        tokens: current_tokens,
                    },
                ));
            }
            return;
        }

        if self
            .view
            .navigation_bar_button(
                cx,
                ids!(body_scroll.page_col.resource_detail_page.rd_body.settings_card.row_delete),
            )
            .clicked(actions)
        {
            self.push_route(
                cx,
                Route::PoolDelete {
                    id: resource_id,
                    name: label,
                    framework,
                },
            );
            return;
        }

        for (idx, sub_id) in ALERT_IDS.iter().enumerate() {
            let Some(binding) = self.alert_rows.get(idx).cloned() else {
                break;
            };
            if self
                .view
                .button(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(resource_detail_page), id!(rd_body), id!(health_section), id!(alerts_panel), *sub_id, id!(body), id!(actions), id!(act_a)],
                )
                .clicked(actions)
            {
                self.dispatch_sub_action(cx, binding.act_a);
                return;
            }
            if self
                .view
                .button(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(resource_detail_page), id!(rd_body), id!(health_section), id!(alerts_panel), *sub_id, id!(body), id!(actions), id!(act_b)],
                )
                .clicked(actions)
            {
                self.dispatch_sub_action(cx, binding.act_b);
                return;
            }
        }
        for (idx, sub_id) in WORKSPACE_IDS.iter().enumerate() {
            let Some(binding) = self.workspace_rows.get(idx).cloned() else {
                break;
            };
            if self
                .view
                .button(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(resource_detail_page), id!(rd_body), id!(health_section), id!(workspaces_panel), *sub_id, id!(body), id!(actions), id!(act_a)],
                )
                .clicked(actions)
            {
                self.dispatch_sub_action(cx, binding.act_a);
                return;
            }
        }
        for (idx, sub_id) in STOPPED_IDS.iter().enumerate() {
            let Some(binding) = self.stopped_rows.get(idx).cloned() else {
                break;
            };
            if self
                .view
                .button(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(resource_detail_page), id!(rd_body), id!(health_section), id!(workspaces_panel), *sub_id, id!(body), id!(actions), id!(act_a)],
                )
                .clicked(actions)
            {
                self.dispatch_sub_action(cx, binding.act_a);
                return;
            }
        }
    }

    fn handle_connection_detail_actions(&mut self, cx: &mut Cx, actions: &Actions) {
        if !matches!(self.route, Route::AdminConnectionDetail { .. }) {
            return;
        }
        let Some(cd) = self.data.connection_detail.as_ref() else {
            return;
        };
        let conn = cd.connection.clone();
        let kind = if self
            .view
            .button(cx, ids!(body_scroll.page_col.connection_detail_page.summary.cd_actions.cd_verify_btn))
            .clicked(actions)
        {
            Some(ConnectionActionKind::Verify)
        } else if self
            .view
            .button(cx, ids!(body_scroll.page_col.connection_detail_page.summary.cd_actions.cd_resume_btn))
            .clicked(actions)
        {
            Some(ConnectionActionKind::Resume)
        } else if self
            .view
            .button(cx, ids!(body_scroll.page_col.connection_detail_page.summary.cd_actions.cd_revoke_btn))
            .clicked(actions)
        {
            Some(ConnectionActionKind::Revoke)
        } else {
            None
        };
        if let Some(kind) = kind {
            self.send(
                cx,
                WorkspaceRequest::ConnectionAction {
                    contribution_id: conn.id,
                    expected_revision: conn.revision,
                    resource_id: conn.resource_id,
                    resource_revision: String::new(),
                    kind,
                },
            );
        }
    }

    fn dispatch_sub_action(&mut self, cx: &mut Cx, action: SubAction) {
        match action {
            SubAction::None => {}
            SubAction::DecideTopUp {
                top_up_id,
                revision,
                authority_revision,
                approve,
            } => {
                self.send(
                    cx,
                    WorkspaceRequest::DecideTopUp {
                        top_up_id,
                        expected_revision: revision,
                        expected_authority_revision: authority_revision,
                        approve,
                    },
                );
            }
            SubAction::CancelTopUp {
                top_up_id,
                revision,
            } => {
                self.send(
                    cx,
                    WorkspaceRequest::CancelTopUp {
                        top_up_id,
                        expected_revision: revision,
                    },
                );
            }
            SubAction::TriageAlert {
                resource_id,
                alert_id,
                revision,
                to,
            } => {
                self.send(
                    cx,
                    WorkspaceRequest::TriageAlert {
                        resource_id,
                        alert_id,
                        expected_revision: revision,
                        to: to.to_owned(),
                        note: None,
                    },
                );
            }
            SubAction::ClearWorkspaceDirty {
                resource_id,
                workspace_id,
                revision,
            } => {
                self.send(
                    cx,
                    WorkspaceRequest::ClearWorkspaceDirty {
                        resource_id,
                        workspace_id,
                        expected_revision: revision,
                    },
                );
            }
            SubAction::ReviewStopped { assignment_id } => {
                cx.action(HagencyWorkspaceAction::OpenNativeSheet(
                    NativeSheetRequest::ReviewExecution { assignment_id },
                ));
            }
        }
    }

    fn is_list_route(&self) -> bool {
        matches!(
            self.route,
            Route::MyAgents
                | Route::Pools
                | Route::Approvals
                | Route::OwnerPools
                | Route::OwnerRequests
                | Route::AdminAdmission
                | Route::AdminConnections
        )
    }

    fn render(&mut self, cx: &mut Cx) {
        self.render_chrome(cx);
        self.render_banners(cx);

        let show_overview = matches!(self.route, Route::Overview);
        let show_list = self.is_list_route();
        let show_apply = matches!(self.route, Route::PoolApply { .. });
        let show_agent_detail = matches!(self.route, Route::PoolAgentDetail { .. });
        let show_resource_detail = matches!(self.route, Route::ResourceDetail { .. });
        let show_conn_detail = matches!(self.route, Route::AdminConnectionDetail { .. });
        let show_pool_delete = matches!(self.route, Route::PoolDelete { .. });
        let show_create_pool = matches!(self.route, Route::Accounts | Route::CreatePool);

        self.view.view(cx, ids!(body_scroll.page_col.overview_page)).set_visible(cx, show_overview);
        self.view.view(cx, ids!(body_scroll.page_col.list_page)).set_visible(cx, show_list);
        self.view.view(cx, ids!(body_scroll.page_col.pool_apply_page)).set_visible(cx, show_apply);
        self.view.view(cx, ids!(body_scroll.page_col.agent_detail_page)).set_visible(cx, show_agent_detail);
        self.view.view(cx, ids!(body_scroll.page_col.resource_detail_page)).set_visible(cx, show_resource_detail);
        self.view.view(cx, ids!(body_scroll.page_col.connection_detail_page)).set_visible(cx, show_conn_detail);
        self.view.view(cx, ids!(body_scroll.page_col.pool_delete_page)).set_visible(cx, show_pool_delete);
        self.view.view(cx, ids!(body_scroll.page_col.create_pool_page)).set_visible(cx, show_create_pool);

        if show_overview {
            self.render_overview(cx);
        } else if show_list {
            self.render_list(cx);
        } else if show_apply {
            self.render_pool_apply(cx);
        } else if show_agent_detail {
            self.render_agent_detail(cx);
        } else if show_resource_detail {
            self.render_resource_detail(cx);
        } else if show_conn_detail {
            self.render_connection_detail(cx);
        } else if show_pool_delete {
            self.render_pool_delete(cx);
        } else if show_create_pool {
            self.render_create_pool(cx);
        }
        self.view.redraw(cx);
    }

    fn render_chrome(&self, cx: &mut Cx) {
        let is_detail = self.route.is_detail();
        self.view.view(cx, ids!(nav_bar)).set_visible(cx, !is_detail);
        self.view.view(cx, ids!(page_bar)).set_visible(cx, is_detail);
        self.view
            .view(cx, ids!(role_menu_wrap))
            .set_visible(cx, !is_detail && self.role_menu_open);
        self.sync_busy_spinners(cx);

        if !is_detail {
            let role_txt = format!("{} ▾", tr_role(self.role));
            self.view.button(cx, ids!(nav_bar.role_btn)).set_text(cx, &role_txt);

            let tabs = self.role.tabs();
            let current_tab = self.route.tab();
            for (idx, tab_id) in TAB_IDS.iter().enumerate() {
                let btn = self.view.navigation_bar_button(cx, &[id!(nav_bar), *tab_id]);
                if let Some(tab) = tabs.get(idx) {
                    let active = *tab == current_tab;
                    btn.set_visible(cx, true);
                    btn.set_selected(cx, active);
                    let txt = tr_workspace_tab(*tab);
                    let idle_lbl = self
                        .view
                        .label(cx, &[id!(nav_bar), *tab_id, id!(center), id!(label_idle)]);
                    let act_lbl = self
                        .view
                        .label(cx, &[id!(nav_bar), *tab_id, id!(center), id!(label_active)]);
                    idle_lbl.set_visible(cx, !active);
                    idle_lbl.set_text(cx, txt);
                    act_lbl.set_visible(cx, active);
                    act_lbl.set_text(cx, txt);

                    let badge = self.tab_badge_count(*tab);
                    self.view
                        .view(cx, &[id!(nav_bar), *tab_id, id!(badge_wrap)])
                        .set_visible(cx, badge > 0);
                    if badge > 0 {
                        let btxt = if badge > 99 { "99+".into() } else { badge.to_string() };
                        self.view
                            .label(cx, &[id!(nav_bar), *tab_id, id!(badge_wrap), id!(badge), id!(badge_text)])
                            .set_text(cx, &btxt);
                    }
                } else {
                    btn.set_visible(cx, false);
                }
            }

            if self.role_menu_open {
                self.view
                    .label(cx, ids!(role_menu_wrap.role_menu.role_applicant.value))
                    .set_visible(cx, self.role == RoleWorkspace::Applicant);
                self.view
                    .label(cx, ids!(role_menu_wrap.role_menu.role_owner.value))
                    .set_visible(cx, self.role == RoleWorkspace::Owner);
                let show_admin = self.session.can_decide_inbox;
                self.view
                    .view(cx, ids!(role_menu_wrap.role_menu.role_admin_div))
                    .set_visible(cx, show_admin);
                self.view
                    .navigation_bar_button(cx, ids!(role_menu_wrap.role_menu.role_admin))
                    .set_visible(cx, show_admin);
                self.view
                    .label(cx, ids!(role_menu_wrap.role_menu.role_admin.value))
                    .set_visible(cx, show_admin && self.role == RoleWorkspace::Admin);
            }
        } else {
            let renaming = matches!(self.route, Route::ResourceDetail { .. }) && self.rd_rename_open;
            let (back_lbl, title_lbl, show_rename) = if renaming {
                ("", crate::i18n::tr("Name").to_owned(), false)
            } else {
                match &self.route {
                    Route::ResourceDetail { .. } => {
                        let title = self
                            .data
                            .resource_detail
                            .as_ref()
                            .map(|rd| pool_display_name(&rd.detail.resource))
                            .unwrap_or_else(|| crate::i18n::tr("Pool").to_owned());
                        (crate::i18n::tr("Pools"), title, true)
                    }
                    Route::PoolDelete { .. } => (
                        crate::i18n::tr("Pool"),
                        crate::i18n::tr("Delete Pool").to_owned(),
                        false,
                    ),
                    Route::CreatePool => (
                        crate::i18n::tr("Pools"),
                        crate::i18n::tr("New Resource Pool").to_owned(),
                        false,
                    ),
                    Route::PoolApply { pool_id } => {
                        let name = self
                            .data
                            .pools
                            .iter()
                            .find(|p| &p.id == pool_id)
                            .map(|p| p.label.clone())
                            .unwrap_or_else(|| crate::i18n::tr("Request Agent").to_owned());
                        (crate::i18n::tr("Pools"), name, false)
                    }
                    Route::PoolAgentDetail { .. } => {
                        let back = if self.role == RoleWorkspace::Owner {
                            crate::i18n::tr("Requests")
                        } else {
                            crate::i18n::tr("My Agents")
                        };
                        let title = self
                            .data
                            .agent_detail
                            .as_ref()
                            .map(|d| {
                                non_empty(&d.item.definition.name)
                                    .unwrap_or_else(|| d.item.agent_id.clone())
                            })
                            .unwrap_or_else(|| crate::i18n::tr("Agent").to_owned());
                        (back, title, false)
                    }
                    Route::AdminConnectionDetail { .. } => {
                        let title = self
                            .data
                            .connection_detail
                            .as_ref()
                            .and_then(|c| non_empty(&c.connection.label))
                            .unwrap_or_else(|| crate::i18n::tr("Connection").to_owned());
                        (crate::i18n::tr("Servers"), title, false)
                    }
                    _ => (crate::i18n::tr("Back"), String::new(), false),
                }
            };
            self.view
                .button(cx, ids!(page_bar.bar_inner.sides.page_back))
                .set_visible(cx, !renaming);
            self.view
                .button(cx, ids!(page_bar.bar_inner.sides.page_back))
                .set_text(cx, back_lbl);
            self.view
                .button(cx, ids!(page_bar.bar_inner.sides.page_cancel_btn))
                .set_visible(cx, renaming);
            self.view
                .button(cx, ids!(page_bar.bar_inner.sides.page_refresh))
                .set_visible(cx, !renaming);
            self.view
                .button(cx, ids!(page_bar.bar_inner.sides.page_done_btn))
                .set_visible(cx, renaming);
            self.view
                .label(cx, ids!(page_bar.bar_inner.title_wrap.page_title))
                .set_text(cx, &title_lbl);
            self.view
                .button(cx, ids!(page_bar.bar_inner.sides.page_rename_btn))
                .set_visible(cx, show_rename);
        }
    }

    fn tab_badge_count(&self, tab: WorkspaceTab) -> usize {
        match tab {
            WorkspaceTab::Approvals => self
                .data
                .shared_approvals
                .iter()
                .filter(|a| a.can_decide && a.decision.is_none())
                .count(),
            WorkspaceTab::OwnerRequests => {
                let n = self
                    .data
                    .owner_requests
                    .iter()
                    .filter(|r| r.can_decide)
                    .count();
                if n > 0 {
                    n
                } else {
                    self.data.owner_pending_requests.len()
                }
            }
            WorkspaceTab::AdminAdmission => self
                .data
                .admin_admission
                .iter()
                .filter(|i| i.can_decide)
                .count(),
            _ => 0,
        }
    }

    fn render_banners(&self, cx: &mut Cx) {
        let notice_bar = self.view.view(cx, ids!(body_scroll.page_col.banners.notice_bar));
        if let Some((text, _is_err)) = &self.notice {
            notice_bar.set_visible(cx, true);
            self.view
                .label(cx, ids!(body_scroll.page_col.banners.notice_bar.notice_text))
                .set_text(cx, text);
        } else {
            notice_bar.set_visible(cx, false);
        }
        let undo_bar = self.view.view(cx, ids!(body_scroll.page_col.banners.undo_bar));
        let show_undo =
            matches!(self.route, Route::MyAgents) && !self.data.last_hidden_batch.is_empty();
        undo_bar.set_visible(cx, show_undo);
        if show_undo {
            let n = self.data.last_hidden_batch.len();
            let msg = if n == 1 {
                crate::i18n::tr("Removed 1 ended Agent from this computer. The pool owner keeps the record.").to_owned()
            } else {
                format!(
                    "Removed {n} ended Agents from this computer. {}",
                    crate::i18n::tr("The pool owner keeps the record.")
                )
            };
            self.view
                .label(cx, ids!(body_scroll.page_col.banners.undo_bar.undo_text))
                .set_text(cx, &msg);
        }
        self.view
            .view(cx, ids!(body_scroll.page_col.banners.reauth_banner))
            .set_visible(cx, self.needs_reauth);
        let saved_banner = self.view.view(cx, ids!(body_scroll.page_col.banners.saved_banner));
        if self.saved_commands.is_empty() {
            saved_banner.set_visible(cx, false);
        } else {
            saved_banner.set_visible(cx, true);
            let msg = format!(
                "{} pending command(s) need recovery.",
                self.saved_commands.len()
            );
            self.view
                .label(cx, ids!(body_scroll.page_col.banners.saved_banner.saved_text))
                .set_text(cx, &msg);
        }
    }

    fn render_overview(&self, cx: &mut Cx) {
        let is_admin = self.role == RoleWorkspace::Admin;
        let (title, subtitle, cta, section_lbl) = if is_admin {
            (
                crate::i18n::tr("Server Administration"),
                crate::i18n::tr("Review pool resource admissions and manage live server connections."),
                crate::i18n::tr("Admission Queue"),
                crate::i18n::tr("SERVER MANAGEMENT"),
            )
        } else {
            (
                crate::i18n::tr("Applicant"),
                crate::i18n::tr("Your Agents, their resource pools, and the work they do."),
                crate::i18n::tr("My Agents"),
                crate::i18n::tr("START OR CONTINUE YOUR WORK"),
            )
        };
        self.view
            .label(cx, ids!(body_scroll.page_col.overview_page.hero.ov_title))
            .set_text(cx, title);
        self.view
            .label(cx, ids!(body_scroll.page_col.overview_page.hero.ov_subtitle))
            .set_text(cx, subtitle);
        self.view
            .button(cx, ids!(body_scroll.page_col.overview_page.hero.ov_hero_actions.ov_primary_btn))
            .set_text(cx, cta);
        self.view
            .label(cx, ids!(body_scroll.page_col.overview_page.ov_section_lbl))
            .set_text(cx, section_lbl);

        if is_admin {
            self.view
                .label(cx, ids!(body_scroll.page_col.overview_page.ov_list.ov_row_pools.text_col.title))
                .set_text(cx, crate::i18n::tr("Admission Queue"));
            self.view
                .label(cx, ids!(body_scroll.page_col.overview_page.ov_list.ov_row_pools.text_col.subtitle))
                .set_text(cx, crate::i18n::tr("Approve or reject resource connection offers from owners."));
            self.view
                .label(cx, ids!(body_scroll.page_col.overview_page.ov_list.ov_row_pools.value))
                .set_text(cx, &self.data.admin_admission.len().to_string());

            self.view
                .label(cx, ids!(body_scroll.page_col.overview_page.ov_list.ov_row_agents.text_col.title))
                .set_text(cx, crate::i18n::tr("Connections"));
            self.view
                .label(cx, ids!(body_scroll.page_col.overview_page.ov_list.ov_row_agents.text_col.subtitle))
                .set_text(cx, crate::i18n::tr("Verify, resume, or revoke live server resource connections."));
            self.view
                .label(cx, ids!(body_scroll.page_col.overview_page.ov_list.ov_row_agents.value))
                .set_text(cx, &self.data.admin_connections.len().to_string());
        } else {
            self.view
                .label(cx, ids!(body_scroll.page_col.overview_page.ov_list.ov_row_pools.text_col.title))
                .set_text(cx, crate::i18n::tr("Resource Pools"));
            self.view
                .label(cx, ids!(body_scroll.page_col.overview_page.ov_list.ov_row_pools.text_col.subtitle))
                .set_text(cx, crate::i18n::tr("Pick a pool to request an Agent."));
            self.view
                .label(cx, ids!(body_scroll.page_col.overview_page.ov_list.ov_row_pools.value))
                .set_text(cx, &self.data.pools.len().to_string());

            self.view
                .label(cx, ids!(body_scroll.page_col.overview_page.ov_list.ov_row_agents.text_col.title))
                .set_text(cx, crate::i18n::tr("My Agents"));
            self.view
                .label(cx, ids!(body_scroll.page_col.overview_page.ov_list.ov_row_agents.text_col.subtitle))
                .set_text(cx, crate::i18n::tr("Your pooled and local Agents."));
            let total_agents = self
                .data
                .pooled_agents
                .iter()
                .filter(|a| !self.data.hidden_agents.is_hidden(a))
                .count()
                + self.data.personal_agents.len();
            self.view
                .label(cx, ids!(body_scroll.page_col.overview_page.ov_list.ov_row_agents.value))
                .set_text(cx, &total_agents.to_string());
            self.view
                .label(cx, ids!(body_scroll.page_col.overview_page.ov_list.ov_row_local.value))
                .set_text(cx, &self.data.personal_agents.len().to_string());
        }

        for id_row in [
            id!(ov_div_local),
            id!(ov_row_local),
            id!(ov_div_spaces),
            id!(ov_row_spaces),
            id!(ov_div_hosting),
            id!(ov_row_hosting),
        ] {
            self.view
                .widget(cx, &[id!(body_scroll), id!(page_col), id!(overview_page), id!(ov_list), id_row])
                .set_visible(cx, !is_admin);
        }

        let acct_note = if self.session.account.is_empty() {
            String::new()
        } else {
            format!("{}: {}", crate::i18n::tr("Account"), self.session.account)
        };
        self.view
            .label(cx, ids!(body_scroll.page_col.overview_page.ov_account_note))
            .set_text(cx, &acct_note);
    }

    fn set_circle_icon(&self, cx: &mut Cx, path: &[LiveId], glyph: CircleGlyph, tone: IconTone) {
        let mut icon_view = self.view.widget(cx, path);
        let t = tone.shader_val();
        script_apply_eval!(cx, icon_view, { draw_bg +: { tone: #(t) } });
        let target = glyph.id();
        for g_id in CIRCLE_ICON_IDS {
            let mut full = path.to_vec();
            full.push(g_id);
            self.view.widget(cx, &full).set_visible(cx, g_id == target);
        }
    }

    fn render_list(&mut self, cx: &mut Cx) {
        self.rows.clear();
        self.owner_mini_pool_ids.clear();
        self.context_tap_action = RowAction::None;
        self.context_btn_action = RowAction::None;
        self.render_list_filters_and_tip(cx);

        let q = self.data.search_query.to_ascii_lowercase();
        let mut cards: Vec<RowItemView> = Vec::new();
        let mut visible_ended_count: usize = 0;
        let mut show_context = false;
        let mut context_lbl = "";
        let mut context_title = String::new();
        let mut context_sub = String::new();
        let mut context_glyph = CircleGlyph::Device;
        let mut context_tone = IconTone::Accent;
        let mut context_badge: Option<usize> = None;
        let mut context_chev = false;
        let mut context_btn: Option<&'static str> = None;
        let mut section_prefix = "";
        let mut show_sort = false;
        let mut sort_is_time = false;
        let mut footnote: Option<&'static str> = None;

        let (title, subtitle, primary_btn, secondary_btn, search_placeholder, empty_title, empty_hint, has_more) =
            match self.route {
                Route::Pools => {
                    show_context = true;
                    context_lbl = "THIS COMPUTER";
                    context_title = crate::i18n::tr("Local Agents").to_owned();
                    context_sub = crate::i18n::tr("Uses your own model account.").to_owned();
                    context_glyph = CircleGlyph::Device;
                    context_tone = IconTone::Accent;
                    context_btn = Some("Add");
                    self.context_tap_action = RowAction::OpenLocalAgent(String::new());
                    self.context_btn_action = RowAction::OpenLocalAgent(String::new());
                    show_sort = true;
                    section_prefix = "ALL POOLS";

                    let mut list: Vec<&PoolSummary> = self
                        .data
                        .pools
                        .iter()
                        .filter(|pool| {
                            let has_mine = self
                                .data
                                .pooled_agents
                                .iter()
                                .any(|a| a.pool_id == pool.id && !self.data.hidden_agents.is_hidden(a));
                            let tab_ok = match self.data.pools_filter {
                                PoolsFilter::All => true,
                                PoolsFilter::Open => pool.can_request,
                                PoolsFilter::Requested => has_mine,
                                PoolsFilter::Closed => !pool.can_request,
                            };
                            let q_ok = q.is_empty()
                                || pool.label.to_ascii_lowercase().contains(&q)
                                || pool.owner_mxid.to_ascii_lowercase().contains(&q)
                                || pool.runtime.to_ascii_lowercase().contains(&q)
                                || pool
                                    .capabilities
                                    .iter()
                                    .any(|c| c.to_ascii_lowercase().contains(&q));
                            tab_ok && q_ok
                        })
                        .collect();
                    list.sort_by(|a, b| {
                        let cmp = a.label.to_ascii_lowercase().cmp(&b.label.to_ascii_lowercase());
                        if self.data.sort_desc { cmp.reverse() } else { cmp }
                    });
                    for pool in list {
                        let total_str = pool
                            .published_tokens
                            .map(|t| format!("{} total", fmt_millions(t as u64)))
                            .unwrap_or_default();
                        let per_req_str = pool
                            .effective_request_limit()
                            .map(|n| format!("up to {} per Agent", fmt_millions(n as u64)))
                            .unwrap_or_else(|| "Unavailable".into());
                        let sub = if total_str.is_empty() {
                            format!("{} · {}", short_mxid(&pool.owner_mxid), per_req_str)
                        } else {
                            format!("{} · {} · {}", short_mxid(&pool.owner_mxid), total_str, per_req_str)
                        };
                        let mine: Vec<String> = self
                            .data
                            .pooled_agents
                            .iter()
                            .filter(|a| a.pool_id == pool.id && !self.data.hidden_agents.is_hidden(a))
                            .map(|a| {
                                non_empty(&a.definition.name)
                                    .unwrap_or_else(|| a.agent_id.clone())
                            })
                            .take(2)
                            .collect();
                        let meta = if !mine.is_empty() {
                            format!("My Agents: {}", mine.join(", "))
                        } else if !pool.can_request {
                            pool.blocking_reason
                                .clone()
                                .unwrap_or_else(|| "Not open for new requests right now.".into())
                        } else {
                            String::new()
                        };
                        let status_pill = if !pool.can_request {
                            Some("Not open".into())
                        } else {
                            None
                        };
                        let trailing = if pool.can_request {
                            Some(("Request", RowAction::OpenPoolApply(pool.id.clone())))
                        } else {
                            None
                        };
                        let row_tap = if pool.can_request {
                            RowAction::OpenPoolApply(pool.id.clone())
                        } else {
                            RowAction::None
                        };
                        let tag_a = pool.capabilities.first().cloned();
                        let tag_b = pool.capabilities.get(1).cloned();
                        cards.push(RowItemView {
                            glyph: CircleGlyph::Folder,
                            tone: if pool.can_request { IconTone::Accent } else { IconTone::Muted },
                            title: pool.label.clone(),
                            subtitle: sub,
                            meta,
                            cap_bar: None,
                            cap_text: None,
                            warn_pill: None,
                            tag_a,
                            tag_b,
                            right_val: None,
                            status_pill,
                            count_badge: None,
                            chevron: false,
                            row_tap,
                            trailing,
                            decision: None,
                        });
                    }
                    (
                        "Resource Pools",
                        "Pick a pool to request an Agent. It's ready once the owner approves.",
                        None,
                        None,
                        Some("Search pools or owners"),
                        "No published pools match this filter",
                        "Try another filter or refresh to check for newly published pools.",
                        self.data.pools_next.is_some(),
                    )
                }
                Route::MyAgents => {
                    show_sort = true;
                    sort_is_time = true;
                    section_prefix = "ALL AGENTS";
                    let filter = self.data.my_agents_filter;
                    let mut pooled_list: Vec<&PoolAgentItem> = self
                        .data
                        .pooled_agents
                        .iter()
                        .filter(|agent| {
                            if self.data.hidden_agents.is_hidden(agent) {
                                return false;
                            }
                            let tab_ok = match filter {
                                MyAgentsFilter::All => true,
                                MyAgentsFilter::Local => false,
                                MyAgentsFilter::Pending => agent.state == "pending_approval",
                                MyAgentsFilter::Using => {
                                    !agent.is_ended() && agent.state != "pending_approval"
                                }
                                MyAgentsFilter::Stopped => {
                                    agent.is_ended() && agent.state != "expired"
                                }
                                MyAgentsFilter::Expired => agent.state == "expired",
                            };
                            let q_ok = q.is_empty()
                                || agent.definition.name.to_ascii_lowercase().contains(&q)
                                || agent.pool_label.to_ascii_lowercase().contains(&q)
                                || agent.resource_owner_mxid.to_ascii_lowercase().contains(&q);
                            tab_ok && q_ok
                        })
                        .collect();
                    if self.data.sort_desc {
                        pooled_list.reverse();
                    }
                    for agent in pooled_list {
                        if agent.is_ended() {
                            visible_ended_count += 1;
                        }
                        let name = non_empty(&agent.definition.name)
                            .unwrap_or_else(|| agent.agent_id.clone());
                        let pool = non_empty(&agent.pool_label)
                            .unwrap_or_else(|| agent.pool_id.clone());
                        let state_txt = human_agent_state(&agent.state);
                        cards.push(RowItemView {
                            glyph: CircleGlyph::Robot,
                            tone: if agent.is_ended() {
                                IconTone::Muted
                            } else if agent.state == "pending_approval" {
                                IconTone::Warn
                            } else {
                                IconTone::Accent
                            },
                            title: name,
                            subtitle: state_txt.to_owned(),
                            meta: format!("{pool} · {}", short_mxid(&agent.resource_owner_mxid)),
                            cap_bar: None,
                            cap_text: None,
                            warn_pill: None,
                            tag_a: None,
                            tag_b: None,
                            right_val: Some(format!("{} tokens", fmt_tokens(agent.requested_tokens))),
                            status_pill: None,
                            count_badge: None,
                            chevron: true,
                            row_tap: RowAction::OpenPoolAgent(agent.id.clone()),
                            trailing: None,
                            decision: None,
                        });
                    }
                    if matches!(filter, MyAgentsFilter::All | MyAgentsFilter::Local) {
                        for personal in &self.data.personal_agents {
                            let name = non_empty(&personal.display_name)
                                .unwrap_or_else(|| personal.id.clone());
                            if !q.is_empty() && !name.to_ascii_lowercase().contains(&q) {
                                continue;
                            }
                            cards.push(RowItemView {
                                glyph: CircleGlyph::Device,
                                tone: IconTone::Accent,
                                title: name,
                                subtitle: format!(
                                    "Local · {} · {}",
                                    personal.provider.as_deref().unwrap_or("local"),
                                    personal.model.as_deref().unwrap_or("default")
                                ),
                                meta: short_mxid(&personal.puppet_mxid).to_owned(),
                                cap_bar: None,
                                cap_text: None,
                                warn_pill: None,
                                tag_a: None,
                                tag_b: None,
                                right_val: non_empty(&personal.state),
                                status_pill: None,
                                count_badge: None,
                                chevron: true,
                                row_tap: RowAction::OpenLocalAgent(personal.id.clone()),
                                trailing: None,
                                decision: None,
                            });
                        }
                    }
                    (
                        "My Agents",
                        "Your pooled Agents and personal local Agents.",
                        Some("Local Agent"),
                        Some("Agent Spaces"),
                        Some("Search Agents or pools"),
                        "No agents in this view",
                        "Switch filter tabs, browse Pools to apply, or open Local Agents.",
                        false,
                    )
                }
                Route::Approvals => {
                    section_prefix = "PENDING APPROVALS";
                    for item in &self.data.shared_approvals {
                        let decision = if item.can_decide && item.decision.is_none() {
                            Some((
                                "Deny",
                                RowAction::DecideSharedApproval {
                                    id: item.id.clone(),
                                    digest: item.digest.clone(),
                                    decision: "deny",
                                },
                                "Approve",
                                RowAction::DecideSharedApproval {
                                    id: item.id.clone(),
                                    digest: item.digest.clone(),
                                    decision: "allow_once",
                                },
                            ))
                        } else {
                            None
                        };
                        cards.push(RowItemView {
                            glyph: CircleGlyph::Shield,
                            tone: if decision.is_some() {
                                IconTone::Warn
                            } else {
                                IconTone::Muted
                            },
                            title: item.title.clone(),
                            subtitle: item.summary.clone(),
                            meta: item.room_id.clone(),
                            cap_bar: None,
                            cap_text: None,
                            warn_pill: None,
                            tag_a: None,
                            tag_b: None,
                            right_val: None,
                            status_pill: item.decision.clone().or_else(|| Some("Pending".into())),
                            count_badge: None,
                            chevron: false,
                            row_tap: RowAction::None,
                            trailing: None,
                            decision,
                        });
                    }
                    (
                        "Work & Approvals",
                        "Pending tool and permission approvals awaiting your decision.",
                        None,
                        None,
                        None,
                        "No pending approvals",
                        "You are all caught up.",
                        false,
                    )
                }
                Route::OwnerPools => {
                    show_sort = true;
                    section_prefix = "ALL POOLS";
                    let pending_n = self.tab_badge_count(WorkspaceTab::OwnerRequests);
                    if pending_n > 0 {
                        show_context = true;
                        context_lbl = "ON OTHER TABS";
                        context_title = if pending_n == 1 {
                            "1 Agent request to review".into()
                        } else {
                            format!("{pending_n} Agent requests to review")
                        };
                        context_sub = crate::i18n::tr("Review them under Agent Requests").to_owned();
                        context_glyph = CircleGlyph::Shield;
                        context_tone = IconTone::Warn;
                        context_badge = Some(pending_n);
                        context_chev = true;
                        self.context_tap_action = RowAction::OpenOwnerRequests;
                    }
                    if let Some(page) = &self.data.owner_resources {
                        let mut resources: Vec<&ResourceSummary> = page
                            .resources
                            .iter()
                            .filter(|res| {
                                let conn = self
                                    .data
                                    .owner_connections
                                    .iter()
                                    .find(|c| c.resource_id == res.id);
                                let tab_ok = match self.data.owner_pools_filter {
                                    OwnerPoolsFilter::All => true,
                                    OwnerPoolsFilter::Draft => !res.published && conn.is_none(),
                                    OwnerPoolsFilter::Published => res.published,
                                    OwnerPoolsFilter::Connected => conn.is_some(),
                                };
                                let name = pool_display_name(res);
                                let q_ok = q.is_empty()
                                    || name.to_ascii_lowercase().contains(&q)
                                    || res.model.to_ascii_lowercase().contains(&q)
                                    || res.framework.to_ascii_lowercase().contains(&q);
                                tab_ok && q_ok
                            })
                            .collect();
                        resources.sort_by(|a, b| {
                            let cmp = pool_display_name(a)
                                .to_ascii_lowercase()
                                .cmp(&pool_display_name(b).to_ascii_lowercase());
                            if self.data.sort_desc { cmp.reverse() } else { cmp }
                        });
                        for res in resources {
                            let conn = self
                                .data
                                .owner_connections
                                .iter()
                                .find(|c| c.resource_id == res.id);
                            let name = pool_display_name(res);
                            let req_count = self
                                .data
                                .owner_pending_requests
                                .iter()
                                .filter(|r| conn.is_some_and(|c| c.id == r.pool_id))
                                .count();
                            let status_pill = if res.published {
                                Some("Published".into())
                            } else if conn.is_none() {
                                Some("Not connected".into())
                            } else {
                                Some("Connected".into())
                            };
                            let (cap_bar, cap_text) = resource_capacity_summary(res);
                            cards.push(RowItemView {
                                glyph: CircleGlyph::Folder,
                                tone: IconTone::Accent,
                                title: name,
                                subtitle: format!("{} · {}", title_case(&res.framework), res.model),
                                meta: String::new(),
                                cap_bar,
                                cap_text,
                                warn_pill: (req_count > 0).then(|| format!("Requests {req_count}")),
                                tag_a: None,
                                tag_b: None,
                                right_val: None,
                                status_pill: if req_count > 0 { None } else { status_pill },
                                count_badge: (req_count > 0).then_some(req_count),
                                chevron: true,
                                row_tap: RowAction::OpenResourceDetail(res.id.clone()),
                                trailing: None,
                                decision: None,
                            });
                        }
                    }
                    (
                        "Resource Pools",
                        "Share your coding agent's capacity. Agents can request a pool once you publish it.",
                        Some("New"),
                        Some("This Computer"),
                        Some("Search pools or models"),
                        "No pools match this filter",
                        "Try another filter or create a new pool from Coding Agents.",
                        self.data
                            .owner_resources
                            .as_ref()
                            .is_some_and(|p| p.next_after.is_some()),
                    )
                }
                Route::OwnerRequests => {
                    show_sort = true;
                    sort_is_time = true;
                    let pending_mode = matches!(
                        self.data.owner_requests_filter,
                        OwnerRequestsFilter::Pending | OwnerRequestsFilter::All
                    );
                    section_prefix = if pending_mode {
                        "NEEDS YOUR DECISION"
                    } else {
                        "AGENT REQUESTS"
                    };
                    let mut reqs: Vec<&PoolAgentItem> = self
                        .data
                        .owner_requests
                        .iter()
                        .filter(|req| {
                            let tab_ok = match self.data.owner_requests_filter {
                                OwnerRequestsFilter::All => true,
                                OwnerRequestsFilter::Pending => {
                                    req.can_decide || req.state == "pending_approval"
                                }
                                OwnerRequestsFilter::Active => {
                                    !req.is_ended()
                                        && !req.can_decide
                                        && req.state != "pending_approval"
                                }
                                OwnerRequestsFilter::Ended => {
                                    req.is_ended() && req.state != "expired"
                                }
                                OwnerRequestsFilter::Expired => req.state == "expired",
                            };
                            let q_ok = q.is_empty()
                                || req.definition.name.to_ascii_lowercase().contains(&q)
                                || req.manager_mxid.to_ascii_lowercase().contains(&q)
                                || req.pool_label.to_ascii_lowercase().contains(&q);
                            tab_ok && q_ok
                        })
                        .collect();
                    if self.data.sort_desc {
                        reqs.reverse();
                    }
                    let mut has_pending_decision = false;
                    for req in reqs {
                        let name = non_empty(&req.definition.name)
                            .unwrap_or_else(|| req.agent_id.clone());
                        let decision = if req.can_decide {
                            has_pending_decision = true;
                            Some((
                                "Decline",
                                RowAction::DecidePoolAgent {
                                    request_id: req.id.clone(),
                                    revision: req.revision,
                                    approve: false,
                                },
                                "Approve",
                                RowAction::DecidePoolAgent {
                                    request_id: req.id.clone(),
                                    revision: req.revision,
                                    approve: true,
                                },
                            ))
                        } else {
                            None
                        };
                        let req_amt = fmt_millions(req.requested_tokens.max(0) as u64);
                        cards.push(RowItemView {
                            glyph: CircleGlyph::Robot,
                            tone: if req.can_decide {
                                IconTone::Warn
                            } else if req.is_ended() {
                                IconTone::Muted
                            } else {
                                IconTone::Accent
                            },
                            title: name,
                            subtitle: format!("Requests {req_amt} · from {}", short_mxid(&req.manager_mxid)),
                            meta: non_empty(&req.pool_label).unwrap_or_else(|| req.pool_id.clone()),
                            cap_bar: None,
                            cap_text: None,
                            warn_pill: None,
                            tag_a: None,
                            tag_b: None,
                            right_val: if req.can_decide {
                                None
                            } else {
                                Some(human_agent_state(&req.state).to_owned())
                            },
                            status_pill: None,
                            count_badge: None,
                            chevron: true,
                            row_tap: RowAction::OpenPoolAgent(req.id.clone()),
                            trailing: None,
                            decision,
                        });
                    }
                    if has_pending_decision {
                        footnote = Some(
                            "Approving gives that Agent the amount it asked for from the pool. Declining closes the request.",
                        );
                    }
                    (
                        "Agent Requests",
                        "Agents asking to use your resource pools",
                        None,
                        None,
                        Some("Search Agents, people or pools"),
                        "No agent requests match this filter",
                        "Incoming pool applications will appear here.",
                        false,
                    )
                }
                Route::AdminAdmission => {
                    section_prefix = "ADMISSION QUEUE";
                    for item in &self.data.admin_admission {
                        let decision = if item.can_decide {
                            Some((
                                "Reject",
                                RowAction::DecideAdmission {
                                    request_id: item.id.clone(),
                                    revision: item.revision,
                                    approve: false,
                                },
                                "Admit",
                                RowAction::DecideAdmission {
                                    request_id: item.id.clone(),
                                    revision: item.revision,
                                    approve: true,
                                },
                            ))
                        } else {
                            None
                        };
                        let row_tap = if !item.contribution_id.is_empty() {
                            RowAction::OpenConnectionDetail(item.contribution_id.clone())
                        } else {
                            RowAction::None
                        };
                        cards.push(RowItemView {
                            glyph: CircleGlyph::Shield,
                            tone: if item.can_decide { IconTone::Warn } else { IconTone::Accent },
                            title: item.label.clone(),
                            subtitle: format!("Owner {}", short_mxid(&item.owner_mxid)),
                            meta: format!("Request {}", item.id),
                            cap_bar: None,
                            cap_text: None,
                            warn_pill: None,
                            tag_a: None,
                            tag_b: None,
                            right_val: None,
                            status_pill: Some(item.state.clone()),
                            count_badge: None,
                            chevron: !item.contribution_id.is_empty(),
                            row_tap,
                            trailing: None,
                            decision,
                        });
                    }
                    let toggle_label = if self.data.admin_admission_needs_action {
                        "Show All"
                    } else {
                        "Needs Action Only"
                    };
                    (
                        "Resource Admission",
                        "Approve or reject resource connection offers from owners.",
                        Some(toggle_label),
                        None,
                        None,
                        "Admission queue is empty",
                        "No resource admission requests match this filter.",
                        self.data.admin_admission_next.is_some(),
                    )
                }
                Route::AdminConnections => {
                    section_prefix = "CONNECTIONS";
                    for conn in &self.data.admin_connections {
                        cards.push(RowItemView {
                            glyph: CircleGlyph::Link,
                            tone: IconTone::Accent,
                            title: non_empty(&conn.label).unwrap_or_else(|| conn.id.clone()),
                            subtitle: format!("Owner {} · {}", short_mxid(&conn.owner_mxid), title_case(&conn.runtime)),
                            meta: format!("Resource {} · Rev {}", conn.resource_id, conn.revision),
                            cap_bar: None,
                            cap_text: None,
                            warn_pill: None,
                            tag_a: None,
                            tag_b: None,
                            right_val: None,
                            status_pill: Some(conn.state.clone()),
                            count_badge: None,
                            chevron: true,
                            row_tap: RowAction::OpenConnectionDetail(conn.id.clone()),
                            trailing: None,
                            decision: None,
                        });
                    }
                    (
                        "Connections",
                        "Verify, resume, or revoke live server resource connections.",
                        None,
                        None,
                        None,
                        "No resource connections",
                        "Admitted owner pools will appear here.",
                        self.data.admin_connections_next.is_some(),
                    )
                }
                _ => ("", "", None, None, None, "", "", false),
            };

        // Header.
        self.view
            .label(cx, ids!(body_scroll.page_col.list_page.list_header.head_top.list_title))
            .set_text(cx, crate::i18n::tr(title));
        self.view
            .label(cx, ids!(body_scroll.page_col.list_page.list_header.list_subtitle))
            .set_text(cx, crate::i18n::tr(subtitle));

        let pbtn = self
            .view
            .button(cx, ids!(body_scroll.page_col.list_page.list_header.head_top.list_primary_btn));
        if let Some(txt) = primary_btn {
            pbtn.set_visible(cx, true);
            pbtn.set_text(cx, tr_header_action(txt));
        } else {
            pbtn.set_visible(cx, false);
        }
        let sbtn = self.view.button(
            cx,
            ids!(body_scroll.page_col.list_page.list_header.head_top.list_secondary_btn),
        );
        if let Some(txt) = secondary_btn {
            sbtn.set_visible(cx, true);
            sbtn.set_text(cx, crate::i18n::tr(txt));
        } else {
            sbtn.set_visible(cx, false);
        }

        // Context card ("THIS COMPUTER" / "ON OTHER TABS").
        self.view
            .view(cx, ids!(body_scroll.page_col.list_page.context_section))
            .set_visible(cx, show_context);
        if show_context {
            self.view
                .label(cx, ids!(body_scroll.page_col.list_page.context_section.context_label))
                .set_text(cx, crate::i18n::tr(context_lbl));
            self.set_circle_icon(
                cx,
                ids!(body_scroll.page_col.list_page.context_section.context_card.context_row.tap.icon),
                context_glyph,
                context_tone,
            );
            self.view
                .label(
                    cx,
                    ids!(body_scroll.page_col.list_page.context_section.context_card.context_row.tap.text_col.title),
                )
                .set_text(cx, &context_title);
            self.view
                .label(
                    cx,
                    ids!(body_scroll.page_col.list_page.context_section.context_card.context_row.tap.text_col.subtitle),
                )
                .set_text(cx, &context_sub);
            let cbadge = self.view.view(
                cx,
                ids!(body_scroll.page_col.list_page.context_section.context_card.context_row.tap.badge),
            );
            if let Some(n) = context_badge {
                cbadge.set_visible(cx, true);
                self.view
                    .label(
                        cx,
                        ids!(body_scroll.page_col.list_page.context_section.context_card.context_row.tap.badge.text),
                    )
                    .set_text(cx, &n.to_string());
            } else {
                cbadge.set_visible(cx, false);
            }
            self.view
                .widget(
                    cx,
                    ids!(body_scroll.page_col.list_page.context_section.context_card.context_row.tap.chev),
                )
                .set_visible(cx, context_chev);
            let cbtn = self.view.button(
                cx,
                ids!(body_scroll.page_col.list_page.context_section.context_card.context_row.action_btn),
            );
            if let Some(lbl) = context_btn {
                cbtn.set_visible(cx, true);
                cbtn.set_text(cx, crate::i18n::tr(lbl));
            } else {
                cbtn.set_visible(cx, false);
            }
        }

        // Search row.
        let search_row = self.view.view(cx, ids!(body_scroll.page_col.list_page.search_row));
        if let Some(ph) = search_placeholder {
            search_row.set_visible(cx, true);
            self.view
                .text_input(cx, ids!(body_scroll.page_col.list_page.search_row.search_input))
                .set_empty_text(cx, crate::i18n::tr(ph).to_owned());
            self.view
                .button(cx, ids!(body_scroll.page_col.list_page.search_row.search_clear))
                .set_visible(cx, !self.data.search_query.is_empty());
        } else {
            search_row.set_visible(cx, false);
        }

        // Uppercase section heading + sort toggle.
        let sec_txt = if section_prefix.is_empty() {
            String::new()
        } else {
            format!("{} · {}", crate::i18n::tr(section_prefix), cards.len())
        };
        self.view
            .label(cx, ids!(body_scroll.page_col.list_page.section_head.section_label))
            .set_text(cx, &sec_txt);
        let sort_btn = self
            .view
            .button(cx, ids!(body_scroll.page_col.list_page.section_head.sort_btn));
        sort_btn.set_visible(cx, show_sort);
        if show_sort {
            let sort_lbl = match (sort_is_time, self.data.sort_desc) {
                (true, false) => crate::i18n::tr("Newest first ⌄"),
                (true, true) => crate::i18n::tr("Oldest first ⌄"),
                (false, false) => crate::i18n::tr("Name A–Z ⌄"),
                (false, true) => crate::i18n::tr("Name Z–A ⌄"),
            };
            sort_btn.set_text(cx, sort_lbl);
        }

        let is_empty = cards.is_empty();
        self.view
            .view(cx, ids!(body_scroll.page_col.list_page.empty_card))
            .set_visible(cx, is_empty);
        self.view
            .view(cx, ids!(body_scroll.page_col.list_page.list_card))
            .set_visible(cx, !is_empty);
        if is_empty {
            self.view
                .label(cx, ids!(body_scroll.page_col.list_page.empty_card.empty_title))
                .set_text(cx, crate::i18n::tr(empty_title));
            self.view
                .label(cx, ids!(body_scroll.page_col.list_page.empty_card.empty_hint))
                .set_text(cx, crate::i18n::tr(empty_hint));
        }

        for (idx, row_id) in ROW_IDS.iter().enumerate() {
            let row_view = self
                .view
                .view(cx, &[id!(body_scroll), id!(page_col), id!(list_page), id!(list_card), *row_id]);
            if let Some(card) = cards.get(idx) {
                row_view.set_visible(cx, true);
                self.view
                    .widget(
                        cx,
                        &[id!(body_scroll), id!(page_col), id!(list_page), id!(list_card), *row_id, id!(divider)],
                    )
                    .set_visible(cx, idx > 0);
                self.set_circle_icon(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(list_page), id!(list_card), *row_id, id!(main_row), id!(row_tap), id!(top_line), id!(icon)],
                    card.glyph,
                    card.tone,
                );
                self.view
                    .label(
                        cx,
                        &[id!(body_scroll), id!(page_col), id!(list_page), id!(list_card), *row_id, id!(main_row), id!(row_tap), id!(top_line), id!(text_col), id!(title)],
                    )
                    .set_text(cx, &card.title);
                let sub = self.view.label(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(list_page), id!(list_card), *row_id, id!(main_row), id!(row_tap), id!(top_line), id!(text_col), id!(subtitle)],
                );
                sub.set_visible(cx, !card.subtitle.is_empty());
                sub.set_text(cx, &card.subtitle);
                let meta = self.view.label(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(list_page), id!(list_card), *row_id, id!(main_row), id!(row_tap), id!(top_line), id!(text_col), id!(meta)],
                );
                meta.set_visible(cx, !card.meta.is_empty());
                meta.set_text(cx, &card.meta);

                let rval = self.view.label(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(list_page), id!(list_card), *row_id, id!(main_row), id!(row_tap), id!(top_line), id!(right_val)],
                );
                if let Some(txt) = &card.right_val {
                    rval.set_visible(cx, true);
                    rval.set_text(cx, txt);
                } else {
                    rval.set_visible(cx, false);
                }

                let spill = self.view.view(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(list_page), id!(list_card), *row_id, id!(main_row), id!(row_tap), id!(top_line), id!(status_pill)],
                );
                if let Some(txt) = &card.status_pill {
                    spill.set_visible(cx, true);
                    self.view
                        .label(
                            cx,
                            &[id!(body_scroll), id!(page_col), id!(list_page), id!(list_card), *row_id, id!(main_row), id!(row_tap), id!(top_line), id!(status_pill), id!(text)],
                        )
                        .set_text(cx, txt);
                } else {
                    spill.set_visible(cx, false);
                }

                let cbadge = self.view.view(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(list_page), id!(list_card), *row_id, id!(main_row), id!(row_tap), id!(top_line), id!(count_badge)],
                );
                if let Some(n) = card.count_badge {
                    cbadge.set_visible(cx, true);
                    self.view
                        .label(
                            cx,
                            &[id!(body_scroll), id!(page_col), id!(list_page), id!(list_card), *row_id, id!(main_row), id!(row_tap), id!(top_line), id!(count_badge), id!(text)],
                        )
                        .set_text(cx, &n.to_string());
                } else {
                    cbadge.set_visible(cx, false);
                }

                self.view
                    .widget(
                        cx,
                        &[id!(body_scroll), id!(page_col), id!(list_page), id!(list_card), *row_id, id!(main_row), id!(row_tap), id!(top_line), id!(chev)],
                    )
                    .set_visible(cx, card.chevron);

                // Capacity bar (Owner pools).
                let cap_wrap = self.view.view(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(list_page), id!(list_card), *row_id, id!(main_row), id!(row_tap), id!(cap_wrap)],
                );
                if let (Some(frac), Some(txt)) = (card.cap_bar, &card.cap_text) {
                    cap_wrap.set_visible(cx, true);
                    let mut bar = self.view.widget(
                        cx,
                        &[id!(body_scroll), id!(page_col), id!(list_page), id!(list_card), *row_id, id!(main_row), id!(row_tap), id!(cap_wrap), id!(bar)],
                    );
                    script_apply_eval!(cx, bar, { draw_bg +: { progress: #(frac) } });
                    self.view
                        .label(
                            cx,
                            &[id!(body_scroll), id!(page_col), id!(list_page), id!(list_card), *row_id, id!(main_row), id!(row_tap), id!(cap_wrap), id!(cap_text)],
                        )
                        .set_text(cx, txt);
                } else {
                    cap_wrap.set_visible(cx, false);
                }

                // Warning pill ("Requests 1") aligned flush left under capacity bar, & capability tags under text.
                let warn_wrap = self.view.view(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(list_page), id!(list_card), *row_id, id!(main_row), id!(row_tap), id!(warn_wrap)],
                );
                if let Some(txt) = &card.warn_pill {
                    warn_wrap.set_visible(cx, true);
                    let wp = self.view.view(
                        cx,
                        &[id!(body_scroll), id!(page_col), id!(list_page), id!(list_card), *row_id, id!(main_row), id!(row_tap), id!(warn_wrap), id!(warn_pill)],
                    );
                    wp.set_visible(cx, true);
                    self.view
                        .label(
                            cx,
                            &[id!(body_scroll), id!(page_col), id!(list_page), id!(list_card), *row_id, id!(main_row), id!(row_tap), id!(warn_wrap), id!(warn_pill), id!(text)],
                        )
                        .set_text(cx, txt);
                } else {
                    warn_wrap.set_visible(cx, false);
                }

                let has_tags = card.tag_a.is_some() || card.tag_b.is_some();
                self.view
                    .view(
                        cx,
                        &[id!(body_scroll), id!(page_col), id!(list_page), id!(list_card), *row_id, id!(main_row), id!(row_tap), id!(tags_row)],
                    )
                    .set_visible(cx, has_tags);
                if has_tags {
                    for (tag_id, opt) in [(id!(tag_a), &card.tag_a), (id!(tag_b), &card.tag_b)] {
                        let tv = self.view.view(
                            cx,
                            &[id!(body_scroll), id!(page_col), id!(list_page), id!(list_card), *row_id, id!(main_row), id!(row_tap), id!(tags_row), tag_id],
                        );
                        if let Some(txt) = opt {
                            tv.set_visible(cx, true);
                            self.view
                                .label(
                                    cx,
                                    &[id!(body_scroll), id!(page_col), id!(list_page), id!(list_card), *row_id, id!(main_row), id!(row_tap), id!(tags_row), tag_id, id!(text)],
                                )
                                .set_text(cx, &title_case(txt));
                        } else {
                            tv.set_visible(cx, false);
                        }
                    }
                }

                let mut binding = RowBinding {
                    row_tap: card.row_tap.clone(),
                    ..Default::default()
                };

                // Trailing soft pill button ("Request", etc.).
                let tbtn = self.view.button(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(list_page), id!(list_card), *row_id, id!(main_row), id!(trailing_btn)],
                );
                if let Some((lbl, act)) = &card.trailing {
                    tbtn.set_visible(cx, true);
                    tbtn.set_text(cx, crate::i18n::tr(lbl));
                    binding.trailing = act.clone();
                } else {
                    tbtn.set_visible(cx, false);
                }

                // Side-by-side Decline / Approve pill buttons.
                let dec_row = self.view.view(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(list_page), id!(list_card), *row_id, id!(decision_row)],
                );
                if let Some((dec_lbl, dec_act, app_lbl, app_act)) = &card.decision {
                    dec_row.set_visible(cx, true);
                    self.view
                        .button(
                            cx,
                            &[id!(body_scroll), id!(page_col), id!(list_page), id!(list_card), *row_id, id!(decision_row), id!(decline_btn)],
                        )
                        .set_text(cx, crate::i18n::tr(dec_lbl));
                    self.view
                        .button(
                            cx,
                            &[id!(body_scroll), id!(page_col), id!(list_page), id!(list_card), *row_id, id!(decision_row), id!(approve_btn)],
                        )
                        .set_text(cx, crate::i18n::tr(app_lbl));
                    binding.decline = dec_act.clone();
                    binding.approve = app_act.clone();
                } else {
                    dec_row.set_visible(cx, false);
                }

                self.rows.push(binding);
            } else {
                row_view.set_visible(cx, false);
            }
        }

        let fn_lbl = self
            .view
            .label(cx, ids!(body_scroll.page_col.list_page.list_footnote));
        if let Some(txt) = footnote {
            fn_lbl.set_visible(cx, true);
            fn_lbl.set_text(cx, crate::i18n::tr(txt));
        } else {
            fn_lbl.set_visible(cx, false);
        }

        // Secondary "YOUR POOLS" card below Owner Requests (matches 72-requests.png).
        let show_your_pools = matches!(self.route, Route::OwnerRequests)
            && self
                .data
                .owner_resources
                .as_ref()
                .is_some_and(|p| !p.resources.is_empty());
        self.view
            .view(cx, ids!(body_scroll.page_col.list_page.owner_pools_summary))
            .set_visible(cx, show_your_pools);
        if show_your_pools
            && let Some(page) = &self.data.owner_resources
        {
            for (idx, op_id) in OWNER_POOL_MINI_IDS.iter().enumerate() {
                let row = self.view.navigation_bar_button(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(list_page), id!(owner_pools_summary), id!(card), *op_id],
                );
                if let Some(res) = page.resources.get(idx) {
                    row.set_visible(cx, true);
                    self.set_circle_icon(
                        cx,
                        &[id!(body_scroll), id!(page_col), id!(list_page), id!(owner_pools_summary), id!(card), *op_id, id!(icon)],
                        CircleGlyph::Folder,
                        IconTone::Accent,
                    );
                    self.view
                        .label(
                            cx,
                            &[id!(body_scroll), id!(page_col), id!(list_page), id!(owner_pools_summary), id!(card), *op_id, id!(text_col), id!(title)],
                        )
                        .set_text(cx, &pool_display_name(res));
                    let sub = self.view.label(
                        cx,
                        &[id!(body_scroll), id!(page_col), id!(list_page), id!(owner_pools_summary), id!(card), *op_id, id!(text_col), id!(subtitle)],
                    );
                    sub.set_visible(cx, true);
                    sub.set_text(cx, &format!("{} · {}", title_case(&res.framework), res.model));
                    self.owner_mini_pool_ids.push(res.id.clone());
                } else {
                    row.set_visible(cx, false);
                }
            }
        }

        self.view
            .button(cx, ids!(body_scroll.page_col.list_page.load_more_btn))
            .set_visible(cx, has_more);
        let remove_btn = self
            .view
            .button(cx, ids!(body_scroll.page_col.list_page.remove_ended_btn));
        let show_remove = matches!(self.route, Route::MyAgents) && visible_ended_count > 0;
        remove_btn.set_visible(cx, show_remove);
        if show_remove {
            let text = if visible_ended_count == 1 {
                crate::i18n::tr("Remove 1 Ended Agent").to_owned()
            } else {
                format!("Remove {visible_ended_count} Ended Agents")
            };
            remove_btn.set_text(cx, &text);
        }
    }

    fn render_pool_apply(&self, cx: &mut Cx) {
        let Route::PoolApply { pool_id } = &self.route else {
            return;
        };
        let Some(pool) = self.data.pools.iter().find(|p| &p.id == pool_id) else {
            self.view
                .label(cx, ids!(body_scroll.page_col.pool_apply_page.summary.pa_title))
                .set_text(cx, crate::i18n::tr("Loading pool…"));
            return;
        };
        self.view
            .label(cx, ids!(body_scroll.page_col.pool_apply_page.summary.pa_title))
            .set_text(cx, &format!("Request from {}", pool.label));
        let limit_str = pool
            .effective_request_limit()
            .map(|l| format!("Up to {} per request", fmt_millions(l as u64)))
            .unwrap_or_else(|| "Published limit unavailable".into());
        self.view
            .label(cx, ids!(body_scroll.page_col.pool_apply_page.summary.pa_meta))
            .set_text(
                cx,
                &format!("{} · Owner {} · {}", title_case(&pool.runtime), short_mxid(&pool.owner_mxid), limit_str),
            );

        let recurring = pool.calendar.is_some() || pool.renewal_mode.is_some();
        self.view
            .view(cx, ids!(body_scroll.page_col.pool_apply_page.form.pa_renewal_row))
            .set_visible(cx, recurring);
        if recurring {
            let mode_str = match self.apply_draft.renewal_mode {
                Some(RenewalMode::Automatic) => "Automatic",
                Some(RenewalMode::Owner) => "Owner approval",
                None => "Pool default",
            };
            self.view
                .label(
                    cx,
                    ids!(body_scroll.page_col.pool_apply_page.form.pa_renewal_row.pa_renew_state),
                )
                .set_text(cx, mode_str);
        }

        let hint = self
            .apply_draft
            .field_error
            .clone()
            .unwrap_or_else(|| limit_str);
        self.view
            .label(cx, ids!(body_scroll.page_col.pool_apply_page.form.pa_validation))
            .set_text(cx, &hint);
    }

    fn render_agent_detail(&mut self, cx: &mut Cx) {
        self.topup_rows.clear();
        let Some(detail) = self.data.agent_detail.as_ref() else {
            self.view
                .label(cx, ids!(body_scroll.page_col.agent_detail_page.summary.ad_title))
                .set_text(cx, crate::i18n::tr("Loading pool agent…"));
            return;
        };
        let item = &detail.item;
        let name = non_empty(&item.definition.name).unwrap_or_else(|| item.agent_id.clone());
        self.view
            .label(cx, ids!(body_scroll.page_col.agent_detail_page.summary.ad_title))
            .set_text(cx, &name);
        self.view
            .label(cx, ids!(body_scroll.page_col.agent_detail_page.summary.ad_meta))
            .set_text(
                cx,
                &format!(
                    "{} · {} · {}",
                    human_agent_state(&item.state),
                    non_empty(&item.pool_label).unwrap_or_else(|| item.pool_id.clone()),
                    item.definition.capability,
                ),
            );

        let (frac, budget_txt) = if let Some(b) = &detail.budget {
            let frac = if b.effective_ceiling_tokens > 0 {
                (b.known_consumed_tokens.max(0) as f64 / b.effective_ceiling_tokens as f64).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let rem = b
                .native_remaining_tokens
                .map(|r| fmt_millions(r.max(0) as u64))
                .unwrap_or_else(|| "unknown".into());
            (
                frac,
                format!(
                    "Used {} · Left {} of {}",
                    fmt_millions(b.known_consumed_tokens.max(0) as u64),
                    rem,
                    fmt_millions(b.effective_ceiling_tokens.max(0) as u64),
                ),
            )
        } else {
            (
                0.0,
                format!("Requested {} tokens", fmt_tokens(item.requested_tokens)),
            )
        };
        let mut bar = self
            .view
            .widget(cx, ids!(body_scroll.page_col.agent_detail_page.summary.ad_budget_bar));
        script_apply_eval!(cx, bar, { draw_bg +: { progress: #(frac) } });
        self.view
            .label(cx, ids!(body_scroll.page_col.agent_detail_page.summary.ad_budget))
            .set_text(cx, &budget_txt);

        self.view
            .button(cx, ids!(body_scroll.page_col.agent_detail_page.summary.ad_actions.ad_open_chat))
            .set_visible(cx, !item.room_id.is_empty());
        self.view
            .button(cx, ids!(body_scroll.page_col.agent_detail_page.summary.ad_actions.ad_approve))
            .set_visible(cx, item.can_decide);
        self.view
            .button(cx, ids!(body_scroll.page_col.agent_detail_page.summary.ad_actions.ad_reject))
            .set_visible(cx, item.can_decide);
        self.view
            .button(cx, ids!(body_scroll.page_col.agent_detail_page.summary.ad_actions.ad_renew))
            .set_visible(cx, item.can_renew);
        self.view
            .button(cx, ids!(body_scroll.page_col.agent_detail_page.summary.ad_actions.ad_reallocate))
            .set_visible(cx, item.can_reallocate && item.current_grant_revision.is_some());
        self.view
            .button(cx, ids!(body_scroll.page_col.agent_detail_page.summary.ad_actions.ad_stop))
            .set_visible(cx, item.can_stop_supply || item.can_cancel);
        self.view
            .button(cx, ids!(body_scroll.page_col.agent_detail_page.summary.ad_actions.ad_remove_ended))
            .set_visible(cx, item.is_ended() && !self.data.hidden_agents.is_hidden(item));

        let show_topup_form = detail
            .budget
            .as_ref()
            .is_some_and(|b| b.can_request || b.can_owner_fund);
        self.view
            .view(cx, ids!(body_scroll.page_col.agent_detail_page.topup_section))
            .set_visible(cx, show_topup_form || !detail.topups.is_empty());
        self.view
            .view(
                cx,
                ids!(body_scroll.page_col.agent_detail_page.topup_section.topup_panel.topup_form),
            )
            .set_visible(cx, show_topup_form);

        for (idx, sub_id) in TOPUP_IDS.iter().enumerate() {
            let row = self.view.view(
                cx,
                &[id!(body_scroll), id!(page_col), id!(agent_detail_page), id!(topup_section), id!(topup_panel), *sub_id],
            );
            if let Some(tu) = detail.topups.get(idx) {
                row.set_visible(cx, true);
                self.view
                    .widget(
                        cx,
                        &[id!(body_scroll), id!(page_col), id!(agent_detail_page), id!(topup_section), id!(topup_panel), *sub_id, id!(divider)],
                    )
                    .set_visible(cx, show_topup_form || idx > 0);
                self.view
                    .label(
                        cx,
                        &[id!(body_scroll), id!(page_col), id!(agent_detail_page), id!(topup_section), id!(topup_panel), *sub_id, id!(body), id!(title)],
                    )
                    .set_text(cx, &format!("+{} tokens · {}", fmt_tokens(tu.add_tokens), tu.state));
                let m = self.view.label(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(agent_detail_page), id!(topup_section), id!(topup_panel), *sub_id, id!(body), id!(meta)],
                );
                m.set_visible(cx, !tu.purpose.is_empty());
                m.set_text(cx, &tu.purpose);

                let mut binding = SubBinding::default();
                let mut has_act = false;
                let btn_a = self.view.button(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(agent_detail_page), id!(topup_section), id!(topup_panel), *sub_id, id!(body), id!(actions), id!(act_a)],
                );
                let btn_b = self.view.button(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(agent_detail_page), id!(topup_section), id!(topup_panel), *sub_id, id!(body), id!(actions), id!(act_b)],
                );
                if tu.can_decide {
                    has_act = true;
                    btn_a.set_visible(cx, true);
                    btn_a.set_text(cx, crate::i18n::tr("Approve"));
                    binding.act_a = SubAction::DecideTopUp {
                        top_up_id: tu.id.clone(),
                        revision: tu.revision,
                        authority_revision: tu.authority_revision,
                        approve: true,
                    };
                    btn_b.set_visible(cx, true);
                    btn_b.set_text(cx, crate::i18n::tr("Decline"));
                    binding.act_b = SubAction::DecideTopUp {
                        top_up_id: tu.id.clone(),
                        revision: tu.revision,
                        authority_revision: tu.authority_revision,
                        approve: false,
                    };
                } else if tu.can_cancel {
                    has_act = true;
                    btn_a.set_visible(cx, false);
                    btn_b.set_visible(cx, true);
                    btn_b.set_text(cx, crate::i18n::tr("Cancel"));
                    binding.act_b = SubAction::CancelTopUp {
                        top_up_id: tu.id.clone(),
                        revision: tu.revision,
                    };
                } else {
                    btn_a.set_visible(cx, false);
                    btn_b.set_visible(cx, false);
                }
                self.view
                    .view(
                        cx,
                        &[id!(body_scroll), id!(page_col), id!(agent_detail_page), id!(topup_section), id!(topup_panel), *sub_id, id!(body), id!(actions)],
                    )
                    .set_visible(cx, has_act);
                self.topup_rows.push(binding);
            } else {
                row.set_visible(cx, false);
            }
        }

        self.view
            .label(cx, ids!(body_scroll.page_col.agent_detail_page.work_panel.ad_work_empty))
            .set_visible(cx, detail.work.is_empty());
        for (idx, sub_id) in WORK_IDS.iter().enumerate() {
            let row = self.view.view(
                cx,
                &[id!(body_scroll), id!(page_col), id!(agent_detail_page), id!(work_panel), *sub_id],
            );
            if let Some(work) = detail.work.get(idx) {
                row.set_visible(cx, true);
                self.view
                    .widget(
                        cx,
                        &[id!(body_scroll), id!(page_col), id!(agent_detail_page), id!(work_panel), *sub_id, id!(divider)],
                    )
                    .set_visible(cx, idx > 0);
                let tok = work
                    .tokens
                    .map(|t| format!(" · {} tokens", fmt_tokens(t)))
                    .unwrap_or_default();
                self.view
                    .label(
                        cx,
                        &[id!(body_scroll), id!(page_col), id!(agent_detail_page), id!(work_panel), *sub_id, id!(body), id!(title)],
                    )
                    .set_text(cx, &format!("{} ({}){}", work.id, work.state, tok));
                let m = self.view.label(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(agent_detail_page), id!(work_panel), *sub_id, id!(body), id!(meta)],
                );
                m.set_visible(cx, !work.room_id.is_empty());
                m.set_text(cx, &work.room_id);
            } else {
                row.set_visible(cx, false);
            }
        }
    }

    fn render_resource_detail(&mut self, cx: &mut Cx) {
        self.alert_rows.clear();
        self.workspace_rows.clear();
        self.stopped_rows.clear();
        self.view
            .view(cx, ids!(body_scroll.page_col.resource_detail_page.rd_rename_view))
            .set_visible(cx, self.rd_rename_open);
        self.view
            .view(cx, ids!(body_scroll.page_col.resource_detail_page.rd_body))
            .set_visible(cx, !self.rd_rename_open);
        if self.rd_rename_open {
            return;
        }

        let Some(rd) = self.data.resource_detail.as_ref() else {
            self.view
                .label(cx, ids!(body_scroll.page_col.resource_detail_page.rd_body.rd_hero.rd_meta))
                .set_text(cx, crate::i18n::tr("Loading resource…"));
            return;
        };
        let res = &rd.detail.resource;
        self.view
            .label(cx, ids!(body_scroll.page_col.resource_detail_page.rd_body.rd_hero.rd_meta))
            .set_text(cx, &format!("{} · {}", title_case(&res.framework), res.model));

        let conn_lbl = if res.published {
            crate::i18n::tr("Published")
        } else if rd.connection.is_some() {
            crate::i18n::tr("Server and Publishing")
        } else {
            crate::i18n::tr("Not connected")
        };
        self.view
            .label(
                cx,
                ids!(body_scroll.page_col.resource_detail_page.rd_body.rd_hero.rd_conn_pill.label),
            )
            .set_text(cx, conn_lbl);

        // Quick-action tile badges.
        let req_count = self
            .data
            .owner_pending_requests
            .iter()
            .filter(|r| rd.connection.as_ref().is_some_and(|c| c.id == r.pool_id))
            .count();
        self.view
            .view(
                cx,
                ids!(body_scroll.page_col.resource_detail_page.rd_body.rd_tiles.tile_requests.badge_wrap),
            )
            .set_visible(cx, req_count > 0);
        if req_count > 0 {
            self.view
                .label(
                    cx,
                    ids!(body_scroll.page_col.resource_detail_page.rd_body.rd_tiles.tile_requests.badge_wrap.badge.text),
                )
                .set_text(cx, &req_count.to_string());
        }

        let alerts = rd.alerts.as_ref().map(|p| p.alerts.as_slice()).unwrap_or(&[]);
        let workspaces = rd
            .workspaces
            .as_ref()
            .map(|p| p.workspaces.as_slice())
            .unwrap_or(&[]);
        let stopped = rd
            .stopped
            .as_ref()
            .map(|p| p.dispatches.as_slice())
            .unwrap_or(&[]);
        let issues_n = alerts.iter().filter(|a| !a.resolved).count()
            + workspaces.iter().filter(|w| w.dirty).count()
            + stopped.len();
        self.view
            .view(
                cx,
                ids!(body_scroll.page_col.resource_detail_page.rd_body.rd_tiles.tile_health.badge_wrap),
            )
            .set_visible(cx, issues_n > 0);
        if issues_n > 0 {
            self.view
                .label(
                    cx,
                    ids!(body_scroll.page_col.resource_detail_page.rd_body.rd_tiles.tile_health.badge_wrap.badge.text),
                )
                .set_text(cx, &issues_n.to_string());
        }

        // Capacity card (matches 74-pool.png).
        let ceil = rd
            .detail
            .ceiling
            .as_ref()
            .and_then(|c| c.tokens.map(u64::from))
            .or(res.usage.ceiling_tokens);
        let used = res.usage.consumed.or(res.usage.spent).unwrap_or(0);
        let given = res.usage.reserved;
        let (big_txt, frac, legend_txt, ceil_val_txt) = if let Some(max_tok) = ceil {
            let left = res
                .budget
                .remaining_tokens
                .map(u64::from)
                .unwrap_or_else(|| max_tok.saturating_sub(res.usage.drawn));
            let frac = if max_tok > 0 {
                (res.usage.drawn as f64 / max_tok as f64).clamp(0.0, 1.0)
            } else {
                0.0
            };
            (
                format!("{} left", fmt_millions(left)),
                frac,
                format!(
                    "Used {} · Given out {} · Left {} of {}",
                    fmt_millions(used),
                    fmt_millions(given),
                    fmt_millions(left),
                    fmt_millions(max_tok),
                ),
                fmt_millions(max_tok),
            )
        } else {
            (
                crate::i18n::tr("No monthly ceiling").to_owned(),
                0.0,
                format!("Used {} · Given out {}", fmt_millions(used), fmt_millions(given)),
                crate::i18n::tr("Not set").to_owned(),
            )
        };
        self.view
            .label(cx, ids!(body_scroll.page_col.resource_detail_page.rd_body.cap_card.top.rd_cap_big))
            .set_text(cx, &big_txt);
        let mut bar = self
            .view
            .widget(cx, ids!(body_scroll.page_col.resource_detail_page.rd_body.cap_card.top.rd_cap_bar));
        script_apply_eval!(cx, bar, { draw_bg +: { progress: #(frac) } });
        self.view
            .label(cx, ids!(body_scroll.page_col.resource_detail_page.rd_body.cap_card.top.rd_cap_legend))
            .set_text(cx, &legend_txt);

        self.view
            .label(
                cx,
                ids!(body_scroll.page_col.resource_detail_page.rd_body.cap_card.ceiling_row.rd_ceiling_val),
            )
            .set_text(cx, &ceil_val_txt);
        let can_amend = rd.detail.ceiling_amendment.allowed;
        self.view
            .widget(
                cx,
                ids!(body_scroll.page_col.resource_detail_page.rd_body.cap_card.ceiling_row.rd_ceiling_lock),
            )
            .set_visible(cx, !can_amend);
        self.view
            .button(
                cx,
                ids!(body_scroll.page_col.resource_detail_page.rd_body.cap_card.ceiling_row.rd_ceiling_btn),
            )
            .set_visible(cx, can_amend);
        let ceil_note = if can_amend {
            crate::i18n::tr("You can adjust this pool's monthly maximum.")
        } else {
            crate::i18n::tr("Locked while current server commitments are active.")
        };
        self.view
            .label(
                cx,
                ids!(body_scroll.page_col.resource_detail_page.rd_body.cap_card.ceiling_row.text_col.rd_ceiling_note),
            )
            .set_text(cx, ceil_note);

        let who_sub = if rd.connection.is_none() {
            crate::i18n::tr("Not connected yet · click to offer this pool to your server")
        } else if res.published {
            crate::i18n::tr("Published · manage who can request and per-request limits")
        } else {
            crate::i18n::tr("Not published · you can pick people now")
        };
        self.view
            .label(
                cx,
                ids!(body_scroll.page_col.resource_detail_page.rd_body.cap_card.who_row.text_col.rd_who_sub),
            )
            .set_text(cx, who_sub);

        // AGENTS AND SETTINGS rows.
        self.set_circle_icon(
            cx,
            ids!(body_scroll.page_col.resource_detail_page.rd_body.settings_card.row_agents.icon),
            CircleGlyph::Robot,
            IconTone::Info,
        );
        self.set_circle_icon(
            cx,
            ids!(body_scroll.page_col.resource_detail_page.rd_body.settings_card.row_publish.icon),
            CircleGlyph::Link,
            IconTone::Accent,
        );
        self.set_circle_icon(
            cx,
            ids!(body_scroll.page_col.resource_detail_page.rd_body.settings_card.row_model.icon),
            CircleGlyph::Cpu,
            IconTone::Warn,
        );
        self.set_circle_icon(
            cx,
            ids!(body_scroll.page_col.resource_detail_page.rd_body.settings_card.row_delete.icon),
            CircleGlyph::Trash,
            IconTone::Danger,
        );

        let agents_val = self
            .data
            .owner_requests
            .iter()
            .filter(|r| !r.is_ended() && rd.connection.as_ref().is_some_and(|c| c.id == r.pool_id))
            .count();
        self.view
            .label(
                cx,
                ids!(body_scroll.page_col.resource_detail_page.rd_body.settings_card.row_agents.value),
            )
            .set_text(cx, &agents_val.to_string());

        let (pub_sub, pub_val) = if rd.connection.is_none() {
            (
                crate::i18n::tr("Connect this pool to your server before publishing."),
                crate::i18n::tr("Offer Connection"),
            )
        } else if res.published {
            (
                crate::i18n::tr("Visible to applicants. Click to unpublish."),
                crate::i18n::tr("Published"),
            )
        } else {
            (
                crate::i18n::tr("Connected to server. Click to publish."),
                crate::i18n::tr("Not published"),
            )
        };
        self.view
            .label(
                cx,
                ids!(body_scroll.page_col.resource_detail_page.rd_body.settings_card.row_publish.text_col.subtitle),
            )
            .set_text(cx, pub_sub);
        self.view
            .label(
                cx,
                ids!(body_scroll.page_col.resource_detail_page.rd_body.settings_card.row_publish.value),
            )
            .set_text(cx, pub_val);

        let mut model_parts = vec![res.model.clone()];
        if let Some(r) = res.reasoning.as_deref().filter(|s| !s.is_empty()) {
            model_parts.push(format!("reasoning {}", title_case(r)));
        }
        if !res.capabilities.is_empty() {
            model_parts.push(res.capabilities.join(", "));
        }
        self.view
            .label(
                cx,
                ids!(body_scroll.page_col.resource_detail_page.rd_body.settings_card.row_model.text_col.rd_model_sub),
            )
            .set_text(cx, &model_parts.join(" · "));

        // Health & Recovery section (always visible when issues exist or explicitly toggled open).
        let show_health = issues_n > 0 || self.rd_health_expanded;
        self.view
            .view(cx, ids!(body_scroll.page_col.resource_detail_page.rd_body.health_section))
            .set_visible(cx, show_health);

        self.view
            .label(
                cx,
                ids!(body_scroll.page_col.resource_detail_page.rd_body.health_section.alerts_panel.rd_alerts_empty),
            )
            .set_visible(cx, alerts.is_empty());
        for (idx, sub_id) in ALERT_IDS.iter().enumerate() {
            let row = self.view.view(
                cx,
                &[id!(body_scroll), id!(page_col), id!(resource_detail_page), id!(rd_body), id!(health_section), id!(alerts_panel), *sub_id],
            );
            if let Some(alert) = alerts.get(idx) {
                row.set_visible(cx, true);
                self.view
                    .widget(
                        cx,
                        &[id!(body_scroll), id!(page_col), id!(resource_detail_page), id!(rd_body), id!(health_section), id!(alerts_panel), *sub_id, id!(divider)],
                    )
                    .set_visible(cx, idx > 0);
                self.view
                    .label(
                        cx,
                        &[id!(body_scroll), id!(page_col), id!(resource_detail_page), id!(rd_body), id!(health_section), id!(alerts_panel), *sub_id, id!(body), id!(title)],
                    )
                    .set_text(cx, &format!("[{}] {}", alert.severity, alert.summary));
                let m = self.view.label(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(resource_detail_page), id!(rd_body), id!(health_section), id!(alerts_panel), *sub_id, id!(body), id!(meta)],
                );
                m.set_visible(cx, !alert.impact.is_empty());
                m.set_text(cx, &format!("Status: {} · {}", alert.status, alert.impact));

                let mut binding = SubBinding::default();
                let show_triage = !alert.resolved;
                self.view
                    .view(
                        cx,
                        &[id!(body_scroll), id!(page_col), id!(resource_detail_page), id!(rd_body), id!(health_section), id!(alerts_panel), *sub_id, id!(body), id!(actions)],
                    )
                    .set_visible(cx, show_triage);
                if show_triage {
                    let btn_a = self.view.button(
                        cx,
                        &[id!(body_scroll), id!(page_col), id!(resource_detail_page), id!(rd_body), id!(health_section), id!(alerts_panel), *sub_id, id!(body), id!(actions), id!(act_a)],
                    );
                    btn_a.set_visible(cx, true);
                    btn_a.set_text(cx, crate::i18n::tr("Acknowledge"));
                    binding.act_a = SubAction::TriageAlert {
                        resource_id: res.id.clone(),
                        alert_id: alert.id.clone(),
                        revision: alert.revision.clone(),
                        to: "acknowledged",
                    };
                    let btn_b = self.view.button(
                        cx,
                        &[id!(body_scroll), id!(page_col), id!(resource_detail_page), id!(rd_body), id!(health_section), id!(alerts_panel), *sub_id, id!(body), id!(actions), id!(act_b)],
                    );
                    btn_b.set_visible(cx, true);
                    btn_b.set_text(cx, crate::i18n::tr("Resolve"));
                    binding.act_b = SubAction::TriageAlert {
                        resource_id: res.id.clone(),
                        alert_id: alert.id.clone(),
                        revision: alert.revision.clone(),
                        to: "resolved",
                    };
                }
                self.alert_rows.push(binding);
            } else {
                row.set_visible(cx, false);
            }
        }

        self.view
            .label(
                cx,
                ids!(body_scroll.page_col.resource_detail_page.rd_body.health_section.workspaces_panel.rd_ops_empty),
            )
            .set_visible(cx, workspaces.is_empty() && stopped.is_empty());

        for (idx, sub_id) in WORKSPACE_IDS.iter().enumerate() {
            let row = self.view.view(
                cx,
                &[id!(body_scroll), id!(page_col), id!(resource_detail_page), id!(rd_body), id!(health_section), id!(workspaces_panel), *sub_id],
            );
            if let Some(ws) = workspaces.get(idx) {
                row.set_visible(cx, true);
                self.view
                    .widget(
                        cx,
                        &[id!(body_scroll), id!(page_col), id!(resource_detail_page), id!(rd_body), id!(health_section), id!(workspaces_panel), *sub_id, id!(divider)],
                    )
                    .set_visible(cx, idx > 0);
                self.view
                    .label(
                        cx,
                        &[id!(body_scroll), id!(page_col), id!(resource_detail_page), id!(rd_body), id!(health_section), id!(workspaces_panel), *sub_id, id!(body), id!(title)],
                    )
                    .set_text(
                        cx,
                        &format!(
                            "Workspace {} · {}",
                            ws.workspace_id,
                            if ws.dirty { "Dirty" } else { "Clean" }
                        ),
                    );
                let mut binding = SubBinding::default();
                self.view
                    .view(
                        cx,
                        &[id!(body_scroll), id!(page_col), id!(resource_detail_page), id!(rd_body), id!(health_section), id!(workspaces_panel), *sub_id, id!(body), id!(actions)],
                    )
                    .set_visible(cx, ws.dirty);
                if ws.dirty {
                    let btn = self.view.button(
                        cx,
                        &[id!(body_scroll), id!(page_col), id!(resource_detail_page), id!(rd_body), id!(health_section), id!(workspaces_panel), *sub_id, id!(body), id!(actions), id!(act_a)],
                    );
                    btn.set_visible(cx, true);
                    btn.set_text(cx, crate::i18n::tr("Clear Dirty"));
                    binding.act_a = SubAction::ClearWorkspaceDirty {
                        resource_id: res.id.clone(),
                        workspace_id: ws.workspace_id.clone(),
                        revision: ws.revision.clone(),
                    };
                }
                self.workspace_rows.push(binding);
            } else {
                row.set_visible(cx, false);
            }
        }

        for (idx, sub_id) in STOPPED_IDS.iter().enumerate() {
            let row = self.view.view(
                cx,
                &[id!(body_scroll), id!(page_col), id!(resource_detail_page), id!(rd_body), id!(health_section), id!(workspaces_panel), *sub_id],
            );
            if let Some(st) = stopped.get(idx) {
                row.set_visible(cx, true);
                self.view
                    .widget(
                        cx,
                        &[id!(body_scroll), id!(page_col), id!(resource_detail_page), id!(rd_body), id!(health_section), id!(workspaces_panel), *sub_id, id!(divider)],
                    )
                    .set_visible(cx, !workspaces.is_empty() || idx > 0);
                self.view
                    .label(
                        cx,
                        &[id!(body_scroll), id!(page_col), id!(resource_detail_page), id!(rd_body), id!(health_section), id!(workspaces_panel), *sub_id, id!(body), id!(title)],
                    )
                    .set_text(cx, &format!("Stopped task {} · {}", st.agent, st.reason));
                let mut binding = SubBinding::default();
                self.view
                    .view(
                        cx,
                        &[id!(body_scroll), id!(page_col), id!(resource_detail_page), id!(rd_body), id!(health_section), id!(workspaces_panel), *sub_id, id!(body), id!(actions)],
                    )
                    .set_visible(cx, true);
                let btn = self.view.button(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(resource_detail_page), id!(rd_body), id!(health_section), id!(workspaces_panel), *sub_id, id!(body), id!(actions), id!(act_a)],
                );
                btn.set_visible(cx, true);
                btn.set_text(cx, crate::i18n::tr("Review"));
                binding.act_a = SubAction::ReviewStopped {
                    assignment_id: st.engagement_id.clone(),
                };
                self.stopped_rows.push(binding);
            } else {
                row.set_visible(cx, false);
            }
        }
    }

    fn render_connection_detail(&self, cx: &mut Cx) {
        let Some(cd) = self.data.connection_detail.as_ref() else {
            self.view
                .label(cx, ids!(body_scroll.page_col.connection_detail_page.summary.cd_title))
                .set_text(cx, crate::i18n::tr("Loading connection…"));
            return;
        };
        let conn = &cd.connection;
        self.view
            .label(cx, ids!(body_scroll.page_col.connection_detail_page.summary.cd_title))
            .set_text(cx, &non_empty(&conn.label).unwrap_or_else(|| conn.id.clone()));
        self.view
            .label(cx, ids!(body_scroll.page_col.connection_detail_page.summary.cd_meta))
            .set_text(
                cx,
                &format!(
                    "State: {} · Owner {} · Resource {} · Rev {}",
                    conn.state, conn.owner_mxid, conn.resource_id, conn.revision
                ),
            );
        self.view
            .label(
                cx,
                ids!(body_scroll.page_col.connection_detail_page.history_panel.cd_history_empty),
            )
            .set_visible(cx, cd.history.is_empty());
        for (idx, sub_id) in HISTORY_IDS.iter().enumerate() {
            let row = self.view.view(
                cx,
                &[id!(body_scroll), id!(page_col), id!(connection_detail_page), id!(history_panel), *sub_id],
            );
            if let Some(entry) = cd.history.get(idx) {
                row.set_visible(cx, true);
                self.view
                    .widget(
                        cx,
                        &[id!(body_scroll), id!(page_col), id!(connection_detail_page), id!(history_panel), *sub_id, id!(divider)],
                    )
                    .set_visible(cx, idx > 0);
                let kind = entry
                    .get("kind")
                    .or_else(|| entry.get("state"))
                    .and_then(Value::as_str)
                    .unwrap_or("event");
                let actor = entry
                    .get("actorMxid")
                    .or_else(|| entry.get("actor"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                self.view
                    .label(
                        cx,
                        &[id!(body_scroll), id!(page_col), id!(connection_detail_page), id!(history_panel), *sub_id, id!(body), id!(title)],
                    )
                    .set_text(cx, &format!("{kind} {actor}"));
            } else {
                row.set_visible(cx, false);
            }
        }
    }

    fn select_list_filter(&mut self, cx: &mut Cx, idx: usize) {
        match self.route {
            Route::MyAgents => {
                if let Some(&f) = MyAgentsFilter::ALL.get(idx) {
                    self.data.my_agents_filter = f;
                }
            }
            Route::Pools => {
                if let Some(&f) = PoolsFilter::ALL.get(idx) {
                    self.data.pools_filter = f;
                }
            }
            Route::OwnerPools => {
                if let Some(&f) = OwnerPoolsFilter::ALL.get(idx) {
                    self.data.owner_pools_filter = f;
                }
            }
            Route::OwnerRequests => {
                if let Some(&f) = OwnerRequestsFilter::ALL.get(idx) {
                    self.data.owner_requests_filter = f;
                }
            }
            _ => return,
        }
        self.render(cx);
    }

    fn hide_visible_ended_agents(&mut self, cx: &mut Cx) {
        let filter = self.data.my_agents_filter;
        let ids: Vec<String> = self
            .data
            .pooled_agents
            .iter()
            .filter(|a| !self.data.hidden_agents.is_hidden(a) && a.is_ended())
            .filter(|a| match filter {
                MyAgentsFilter::All => true,
                MyAgentsFilter::Stopped => a.state != "expired",
                MyAgentsFilter::Expired => a.state == "expired",
                _ => false,
            })
            .map(|a| a.id.clone())
            .collect();
        let added = self.data.hidden_agents.hide_batch(&ids);
        if !added.is_empty() {
            self.data.hidden_agents.save(crate::app_data_dir());
            self.data.last_hidden_batch = added;
            self.render(cx);
        }
    }

    fn render_list_filters_and_tip(&self, cx: &mut Cx) {
        let entries: Vec<(&'static str, &'static str, usize, bool, CircleGlyph, IconTone)> =
            match self.route {
                Route::MyAgents => {
                    let visible_pooled: Vec<&PoolAgentItem> = self
                        .data
                        .pooled_agents
                        .iter()
                        .filter(|a| !self.data.hidden_agents.is_hidden(a))
                        .collect();
                    let local_n = self.data.personal_agents.len();
                    MyAgentsFilter::ALL
                        .iter()
                        .map(|&f| {
                            let (count, glyph, tone) = match f {
                                MyAgentsFilter::All => (visible_pooled.len() + local_n, CircleGlyph::Grid, IconTone::Accent),
                                MyAgentsFilter::Local => (local_n, CircleGlyph::Device, IconTone::Info),
                                MyAgentsFilter::Pending => (
                                    visible_pooled.iter().filter(|a| a.state == "pending_approval").count(),
                                    CircleGlyph::Shield,
                                    IconTone::Warn,
                                ),
                                MyAgentsFilter::Using => (
                                    visible_pooled.iter().filter(|a| !a.is_ended() && a.state != "pending_approval").count(),
                                    CircleGlyph::Check,
                                    IconTone::Ok,
                                ),
                                MyAgentsFilter::Stopped => (
                                    visible_pooled.iter().filter(|a| a.is_ended() && a.state != "expired").count(),
                                    CircleGlyph::Trash,
                                    IconTone::Muted,
                                ),
                                MyAgentsFilter::Expired => (
                                    visible_pooled.iter().filter(|a| a.state == "expired").count(),
                                    CircleGlyph::Pause,
                                    IconTone::Muted,
                                ),
                            };
                            (f.label(), f.tip(), count, self.data.my_agents_filter == f, glyph, tone)
                        })
                        .collect()
                }
                Route::Pools => PoolsFilter::ALL
                    .iter()
                    .map(|&f| {
                        let (count, glyph, tone) = match f {
                            PoolsFilter::All => (self.data.pools.len(), CircleGlyph::Grid, IconTone::Accent),
                            PoolsFilter::Open => (
                                self.data.pools.iter().filter(|p| p.can_request).count(),
                                CircleGlyph::Check,
                                IconTone::Ok,
                            ),
                            PoolsFilter::Requested => (
                                self.data
                                    .pools
                                    .iter()
                                    .filter(|p| {
                                        self.data.pooled_agents.iter().any(|a| {
                                            a.pool_id == p.id && !self.data.hidden_agents.is_hidden(a)
                                        })
                                    })
                                    .count(),
                                CircleGlyph::Robot,
                                IconTone::Info,
                            ),
                            PoolsFilter::Closed => (
                                self.data.pools.iter().filter(|p| !p.can_request).count(),
                                CircleGlyph::Pause,
                                IconTone::Muted,
                            ),
                        };
                        (f.label(), f.tip(), count, self.data.pools_filter == f, glyph, tone)
                    })
                    .collect(),
                Route::OwnerPools => {
                    let resources = self
                        .data
                        .owner_resources
                        .as_ref()
                        .map(|p| p.resources.as_slice())
                        .unwrap_or(&[]);
                    OwnerPoolsFilter::ALL
                        .iter()
                        .map(|&f| {
                            let (count, glyph, tone) = match f {
                                OwnerPoolsFilter::All => (resources.len(), CircleGlyph::Grid, IconTone::Accent),
                                OwnerPoolsFilter::Draft => (
                                    resources
                                        .iter()
                                        .filter(|r| {
                                            !r.published
                                                && !self
                                                    .data
                                                    .owner_connections
                                                    .iter()
                                                    .any(|c| c.resource_id == r.id)
                                        })
                                        .count(),
                                    CircleGlyph::Plus,
                                    IconTone::Warn,
                                ),
                                OwnerPoolsFilter::Published => (
                                    resources.iter().filter(|r| r.published).count(),
                                    CircleGlyph::Check,
                                    IconTone::Ok,
                                ),
                                OwnerPoolsFilter::Connected => (
                                    resources
                                        .iter()
                                        .filter(|r| {
                                            self.data
                                                .owner_connections
                                                .iter()
                                                .any(|c| c.resource_id == r.id)
                                        })
                                        .count(),
                                    CircleGlyph::Link,
                                    IconTone::Info,
                                ),
                            };
                            (f.label(), f.tip(), count, self.data.owner_pools_filter == f, glyph, tone)
                        })
                        .collect()
                }
                Route::OwnerRequests => OwnerRequestsFilter::ALL
                    .iter()
                    .map(|&f| {
                        let (count, glyph, tone) = match f {
                            OwnerRequestsFilter::All => (self.data.owner_requests.len(), CircleGlyph::Grid, IconTone::Accent),
                            OwnerRequestsFilter::Pending => (
                                self.data
                                    .owner_requests
                                    .iter()
                                    .filter(|r| r.can_decide || r.state == "pending_approval")
                                    .count(),
                                CircleGlyph::Shield,
                                IconTone::Warn,
                            ),
                            OwnerRequestsFilter::Active => (
                                self.data
                                    .owner_requests
                                    .iter()
                                    .filter(|r| {
                                        !r.is_ended()
                                            && !r.can_decide
                                            && r.state != "pending_approval"
                                    })
                                    .count(),
                                CircleGlyph::Check,
                                IconTone::Ok,
                            ),
                            OwnerRequestsFilter::Ended => (
                                self.data
                                    .owner_requests
                                    .iter()
                                    .filter(|r| r.is_ended() && r.state != "expired")
                                    .count(),
                                CircleGlyph::Trash,
                                IconTone::Muted,
                            ),
                            OwnerRequestsFilter::Expired => (
                                self.data
                                    .owner_requests
                                    .iter()
                                    .filter(|r| r.state == "expired")
                                    .count(),
                                CircleGlyph::Pause,
                                IconTone::Muted,
                            ),
                        };
                        (f.label(), f.tip(), count, self.data.owner_requests_filter == f, glyph, tone)
                    })
                    .collect(),
                _ => Vec::new(),
            };

        let show = !entries.is_empty();
        self.view
            .view(cx, ids!(body_scroll.page_col.list_page.filter_tabs_row))
            .set_visible(cx, show);
        self.view
            .view(cx, ids!(body_scroll.page_col.list_page.list_tip_card))
            .set_visible(cx, show && self.list_tip_open);
        if !show {
            return;
        }
        let mut tip_btn = self
            .view
            .button(cx, ids!(body_scroll.page_col.list_page.filter_tabs_row.list_tip_btn));
        if self.list_tip_open {
            script_apply_eval!(cx, tip_btn, {
                draw_bg +: {color: mod.widgets.RINX_SELECTED color_focus: mod.widgets.RINX_SELECTED}
                draw_icon +: {color: mod.widgets.RINX_ACCENT}
            });
        } else {
            script_apply_eval!(cx, tip_btn, {
                draw_bg +: {color: mod.widgets.RINX_FIELD color_focus: mod.widgets.RINX_FIELD}
                draw_icon +: {color: mod.widgets.RINX_MUTED}
            });
        }

        let n = entries.len();
        self.view
            .view(cx, ids!(body_scroll.page_col.list_page.filter_tabs_row.seg_4))
            .set_visible(cx, n <= 4);
        self.view
            .view(cx, ids!(body_scroll.page_col.list_page.filter_tabs_row.seg_5))
            .set_visible(cx, n == 5);
        self.view
            .view(cx, ids!(body_scroll.page_col.list_page.filter_tabs_row.seg_6))
            .set_visible(cx, n >= 6);

        let (track_id, ids_slice): (LiveId, &[LiveId]) = if n <= 4 {
            (id!(seg_4), &SEG4_IDS)
        } else if n == 5 {
            (id!(seg_5), &SEG5_IDS)
        } else {
            (id!(seg_6), &SEG6_IDS)
        };

        for (idx, fid) in ids_slice.iter().enumerate() {
            let btn = self.view.navigation_bar_button(
                cx,
                &[id!(body_scroll), id!(page_col), id!(list_page), id!(filter_tabs_row), track_id, *fid],
            );
            if let Some((label, _tip, count, selected, _, _)) = entries.get(idx) {
                btn.set_visible(cx, true);
                btn.set_selected(cx, *selected);
                let txt = format!("{} {count}", tr_filter_label(&self.route, label));
                let idle = self.view.label(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(list_page), id!(filter_tabs_row), track_id, *fid, id!(label_idle)],
                );
                let act = self.view.label(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(list_page), id!(filter_tabs_row), track_id, *fid, id!(label_active)],
                );
                idle.set_visible(cx, !*selected);
                idle.set_text(cx, &txt);
                act.set_visible(cx, *selected);
                act.set_text(cx, &txt);
            } else {
                btn.set_visible(cx, false);
            }
        }

        if self.list_tip_open {
            for (idx, tip_id) in TIP_ROW_IDS.iter().enumerate() {
                let row = self.view.view(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(list_page), id!(list_tip_card), *tip_id],
                );
                if let Some((label, tip, _count, _sel, glyph, tone)) = entries.get(idx) {
                    row.set_visible(cx, true);
                    self.view
                        .widget(
                            cx,
                            &[id!(body_scroll), id!(page_col), id!(list_page), id!(list_tip_card), *tip_id, id!(divider)],
                        )
                        .set_visible(cx, idx > 0);
                    self.set_circle_icon(
                        cx,
                        &[id!(body_scroll), id!(page_col), id!(list_page), id!(list_tip_card), *tip_id, id!(body), id!(icon)],
                        *glyph,
                        *tone,
                    );
                    self.view
                        .label(
                            cx,
                            &[id!(body_scroll), id!(page_col), id!(list_page), id!(list_tip_card), *tip_id, id!(body), id!(text_col), id!(title)],
                        )
                        .set_text(cx, tr_filter_label(&self.route, label));
                    self.view
                        .label(
                            cx,
                            &[id!(body_scroll), id!(page_col), id!(list_page), id!(list_tip_card), *tip_id, id!(body), id!(text_col), id!(desc)],
                        )
                        .set_text(cx, crate::i18n::tr(tip));
                } else {
                    row.set_visible(cx, false);
                }
            }
        }
    }

    fn on_pool_delete_timer(&mut self, cx: &mut Cx) {
        let Some(del) = self.data.pool_delete.as_mut() else {
            return;
        };
        if del.phase != PoolDeletePhase::Waiting {
            return;
        }
        del.phase = PoolDeletePhase::Running;
        let req = WorkspaceRequest::StepPoolDelete {
            resource_id: del.resource_id.clone(),
            name: del.name.clone(),
            framework: del.framework.clone(),
            wait_attempts: del.wait_attempts,
        };
        self.send(cx, req);
        self.render(cx);
    }

    fn handle_pool_delete_step_outcome(&mut self, cx: &mut Cx, outcome: PoolDeleteStepOutcome) {
        let Some(del) = self.data.pool_delete.as_mut() else {
            return;
        };
        match outcome {
            PoolDeleteStepOutcome::Continue { step } => {
                del.phase = PoolDeletePhase::Running;
                del.current_step = step;
                del.wait_attempts = 0;
                del.error = None;
                let req = WorkspaceRequest::StepPoolDelete {
                    resource_id: del.resource_id.clone(),
                    name: del.name.clone(),
                    framework: del.framework.clone(),
                    wait_attempts: 0,
                };
                self.send(cx, req);
            }
            PoolDeleteStepOutcome::Waiting { reason } => {
                del.phase = PoolDeletePhase::Waiting;
                del.current_step = PoolDeleteStepKey::Finish;
                del.wait_reason = reason;
                del.wait_attempts = del.wait_attempts.saturating_add(1);
                cx.stop_timer(self.pool_del_timer);
                self.pool_del_timer = cx.start_timeout(3.0);
            }
            PoolDeleteStepOutcome::Deleted => {
                cx.stop_timer(self.pool_del_timer);
                let name = del.name.clone();
                del.phase = PoolDeletePhase::Done;
                del.current_step = PoolDeleteStepKey::Delete;
                self.data.pool_delete = None;
                self.back_stack.clear();
                self.route = Route::OwnerPools;
                let msg = if name.is_empty() {
                    crate::i18n::tr("Pool deleted. Its usage history is kept.").to_owned()
                } else {
                    format!(
                        "Deleted “{name}”. {}",
                        crate::i18n::tr("Its usage history is kept.")
                    )
                };
                self.set_notice(cx, msg, false);
                self.send(cx, WorkspaceRequest::LoadOwnerPools { after: None });
            }
        }
    }

    fn handle_pool_delete_actions(&mut self, cx: &mut Cx, actions: &Actions) {
        if !matches!(self.route, Route::PoolDelete { .. }) {
            return;
        }
        if self
            .view
            .button(cx, ids!(body_scroll.page_col.pool_delete_page.actions.pd_confirm_btn))
            .clicked(actions)
        {
            if let Some(del) = self.data.pool_delete.as_mut()
                && matches!(del.phase, PoolDeletePhase::Ready | PoolDeletePhase::Failed)
            {
                del.phase = PoolDeletePhase::Running;
                del.error = None;
                del.wait_attempts = 0;
                let req = WorkspaceRequest::StepPoolDelete {
                    resource_id: del.resource_id.clone(),
                    name: del.name.clone(),
                    framework: del.framework.clone(),
                    wait_attempts: 0,
                };
                self.send(cx, req);
                self.render(cx);
            }
            return;
        }
        if self
            .view
            .button(cx, ids!(body_scroll.page_col.pool_delete_page.actions.pd_cancel_btn))
            .clicked(actions)
        {
            cx.stop_timer(self.pool_del_timer);
            self.data.pool_delete = None;
            self.go_back(cx);
        }
    }

    fn render_pool_delete(&self, cx: &mut Cx) {
        let Some(del) = self.data.pool_delete.as_ref() else {
            return;
        };
        let is_running = matches!(del.phase, PoolDeletePhase::Running | PoolDeletePhase::Waiting);
        let title = match del.phase {
            PoolDeletePhase::Done => format!("“{}” Deleted", del.name),
            PoolDeletePhase::Failed => crate::i18n::tr("Not Deleted Yet").to_owned(),
            PoolDeletePhase::Running | PoolDeletePhase::Waiting => {
                format!("Deleting “{}”", del.name)
            }
            PoolDeletePhase::Loading | PoolDeletePhase::Ready => format!("Delete “{}”?", del.name),
        };
        self.view
            .label(cx, ids!(body_scroll.page_col.pool_delete_page.pd_header.pd_title))
            .set_text(cx, &title);
        self.view
            .label(cx, ids!(body_scroll.page_col.pool_delete_page.pd_header.pd_summary))
            .set_text(cx, &del.summary());
        self.view
            .label(cx, ids!(body_scroll.page_col.pool_delete_page.pd_steps_label))
            .set_text(
                cx,
                crate::i18n::tr(if is_running { "STEPS" } else { "WHAT DELETING TAKES" }),
            );
        self.view
            .label(cx, ids!(body_scroll.page_col.pool_delete_page.pd_steps_note))
            .set_text(
                cx,
                crate::i18n::tr(if is_running {
                    "Deleting goes on if you leave this page, and after a restart."
                } else {
                    "Stopped Agents can't come back to this pool. Their applicants can request another."
                }),
            );

        let tool_title = if del.framework.trim().is_empty() {
            crate::i18n::tr("Your coding agent on this computer").to_owned()
        } else {
            format!("{} on this computer", title_case(del.framework.trim()))
        };
        self.view
            .label(
                cx,
                ids!(body_scroll.page_col.pool_delete_page.stays_panel.stay_tool.text_col.pd_stays_tool_title),
            )
            .set_text(cx, &tool_title);

        let steps = del.steps();
        for (idx, sid) in DELETE_STEP_IDS.iter().enumerate() {
            let row = self.view.view(
                cx,
                &[id!(body_scroll), id!(page_col), id!(pool_delete_page), id!(steps_panel), *sid],
            );
            if let Some(step) = steps.get(idx) {
                row.set_visible(cx, true);
                self.view
                    .widget(
                        cx,
                        &[id!(body_scroll), id!(page_col), id!(pool_delete_page), id!(steps_panel), *sid, id!(divider)],
                    )
                    .set_visible(cx, idx > 0);
                let glyph = match step.key {
                    PoolDeleteStepKey::Agents => CircleGlyph::Robot,
                    PoolDeleteStepKey::Requests => CircleGlyph::Shield,
                    PoolDeleteStepKey::Templates => CircleGlyph::File,
                    PoolDeleteStepKey::Server => CircleGlyph::Link,
                    PoolDeleteStepKey::Finish => CircleGlyph::Device,
                    PoolDeleteStepKey::Delete => CircleGlyph::Trash,
                };
                let tone = match step.status {
                    PoolDeleteStepStatus::Active | PoolDeleteStepStatus::Waiting => IconTone::Accent,
                    PoolDeleteStepStatus::Done => IconTone::Ok,
                    PoolDeleteStepStatus::Failed => IconTone::Danger,
                    PoolDeleteStepStatus::Todo | PoolDeleteStepStatus::NotNeeded => IconTone::Muted,
                };
                self.set_circle_icon(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(pool_delete_page), id!(steps_panel), *sid, id!(body), id!(icon)],
                    glyph,
                    tone,
                );
                self.view
                    .label(
                        cx,
                        &[id!(body_scroll), id!(page_col), id!(pool_delete_page), id!(steps_panel), *sid, id!(body), id!(text_col), id!(title)],
                    )
                    .set_text(cx, &step.title);
                self.view
                    .label(
                        cx,
                        &[id!(body_scroll), id!(page_col), id!(pool_delete_page), id!(steps_panel), *sid, id!(body), id!(text_col), id!(detail)],
                    )
                    .set_text(cx, &step.detail);
                let status_lbl = self.view.label(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(pool_delete_page), id!(steps_panel), *sid, id!(body), id!(status_lbl)],
                );
                let show_status = is_running
                    || matches!(
                        step.status,
                        PoolDeleteStepStatus::Done
                            | PoolDeleteStepStatus::Failed
                            | PoolDeleteStepStatus::NotNeeded
                    );
                status_lbl.set_visible(cx, show_status);
                if show_status {
                    let badge_txt = match step.status {
                        PoolDeleteStepStatus::Active => crate::i18n::tr("In progress"),
                        other => crate::i18n::tr(other.badge()),
                    };
                    status_lbl.set_text(cx, badge_txt);
                }
            } else {
                row.set_visible(cx, false);
            }
        }

        let confirm_btn = self
            .view
            .button(cx, ids!(body_scroll.page_col.pool_delete_page.actions.pd_confirm_btn));
        let cancel_btn = self
            .view
            .button(cx, ids!(body_scroll.page_col.pool_delete_page.actions.pd_cancel_btn));
        match del.phase {
            PoolDeletePhase::Loading | PoolDeletePhase::Running => {
                confirm_btn.set_visible(cx, false);
                cancel_btn.set_visible(cx, true);
                cancel_btn.set_text(cx, crate::i18n::tr("Back"));
            }
            PoolDeletePhase::Waiting => {
                confirm_btn.set_visible(cx, false);
                cancel_btn.set_visible(cx, true);
                cancel_btn.set_text(cx, crate::i18n::tr("Stop Deleting"));
            }
            PoolDeletePhase::Failed => {
                confirm_btn.set_visible(cx, true);
                confirm_btn.set_text(cx, crate::i18n::tr("Try Again"));
                cancel_btn.set_visible(cx, true);
                cancel_btn.set_text(cx, crate::i18n::tr("Stop Deleting"));
            }
            PoolDeletePhase::Ready => {
                confirm_btn.set_visible(cx, true);
                confirm_btn.set_text(cx, crate::i18n::tr("Delete Pool"));
                cancel_btn.set_visible(cx, true);
                cancel_btn.set_text(cx, crate::i18n::tr("Cancel"));
            }
            PoolDeletePhase::Done => {
                confirm_btn.set_visible(cx, false);
                cancel_btn.set_visible(cx, true);
                cancel_btn.set_text(cx, crate::i18n::tr("Done"));
            }
        }
    }

    fn init_create_pool_defaults(&mut self, cx: &mut Cx, preselect_account_id: Option<String>) {
        self.create_draft = PoolCreateDraft {
            account_id: preselect_account_id.unwrap_or_default(),
            monthly_tokens_text: "1000000".into(),
            ..Default::default()
        };
        self.data.account_models = None;
        self.view
            .widget(cx, ids!(body_scroll.page_col.create_pool_page.cap_card.cp_amount))
            .set_text(cx, "1000000");
        self.sync_containers_switch(cx);
    }

    fn open_create_pool(&mut self, cx: &mut Cx, preselect_account_id: Option<String>) {
        self.init_create_pool_defaults(cx, preselect_account_id);
        self.push_route(cx, Route::CreatePool);
    }

    fn sync_containers_switch(&self, cx: &mut Cx) {
        let mut sw = self.view.widget(
            cx,
            ids!(body_scroll.page_col.create_pool_page.cap_card.cp_containers_row.sw_line.cp_containers_switch),
        );
        let sel = if self.create_draft.containers { 1.0_f64 } else { 0.0_f64 };
        script_apply_eval!(cx, sw, { draw_bg +: { selected: #(sel) } });
    }

    fn sync_create_pool_account_dropdown(&mut self, cx: &mut Cx) {
        let accounts = self
            .data
            .accounts
            .as_ref()
            .map(|inv| inv.accounts.as_slice())
            .unwrap_or(&[]);
        if accounts.is_empty() {
            self.view
                .drop_down(
                    cx,
                    ids!(body_scroll.page_col.create_pool_page.config_card.acct_row.cp_account_dd),
                )
                .set_labels(cx, vec![crate::i18n::tr("No coding agent accounts found").to_owned()]);
            return;
        }
        let labels: Vec<String> = accounts
            .iter()
            .map(|a| {
                let prof = a
                    .profile
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&a.id);
                format!("{} · {}", title_case(&a.runtime), prof)
            })
            .collect();
        let selected_idx = accounts
            .iter()
            .position(|a| a.id == self.create_draft.account_id)
            .unwrap_or(0);
        let acct = &accounts[selected_idx];
        let changed = self.create_draft.account_id != acct.id || self.data.account_models.is_none();
        self.create_draft.account_id = acct.id.clone();
        self.create_draft.runtime = acct.runtime.clone();
        let dd = self.view.drop_down(
            cx,
            ids!(body_scroll.page_col.create_pool_page.config_card.acct_row.cp_account_dd),
        );
        dd.set_labels(cx, labels);
        dd.set_selected_item(cx, selected_idx);
        if changed && let Some(rev) = acct.revision.clone() {
            self.send(
                cx,
                WorkspaceRequest::LoadAccountModels {
                    account_id: acct.id.clone(),
                    expected_revision: rev,
                    runtime: acct.runtime.clone(),
                },
            );
        } else {
            self.sync_create_pool_model_dropdowns(cx);
        }
    }

    fn sync_create_pool_model_dropdowns(&mut self, cx: &mut Cx) {
        let model_dd = self.view.drop_down(
            cx,
            ids!(body_scroll.page_col.create_pool_page.config_card.model_row.cp_model_dd),
        );
        let reasoning_dd = self.view.drop_down(
            cx,
            ids!(body_scroll.page_col.create_pool_page.config_card.reasoning_row.cp_reasoning_dd),
        );
        let Some(cat) = self.data.account_models.as_ref() else {
            model_dd.set_labels(cx, vec![crate::i18n::tr("Choose a coding agent first").to_owned()]);
            reasoning_dd.set_labels(cx, vec![crate::i18n::tr("Default").to_owned()]);
            self.view
                .text_input(cx, ids!(body_scroll.page_col.create_pool_page.name_card.cp_name_input))
                .set_text(cx, "");
            return;
        };
        if cat.models.is_empty() {
            model_dd.set_labels(cx, vec![crate::i18n::tr("No models available").to_owned()]);
            reasoning_dd.set_labels(cx, vec![crate::i18n::tr("Default").to_owned()]);
            return;
        }
        let model_idx = self.create_draft.model_idx.min(cat.models.len() - 1);
        self.create_draft.model_idx = model_idx;
        let model_labels: Vec<String> = cat.models.iter().map(|m| m.label.clone()).collect();
        model_dd.set_labels(cx, model_labels);
        model_dd.set_selected_item(cx, model_idx);

        let chosen = &cat.models[model_idx];
        self.create_draft.name = chosen.label.clone();
        self.view
            .text_input(cx, ids!(body_scroll.page_col.create_pool_page.name_card.cp_name_input))
            .set_text(cx, &chosen.label);

        if chosen.reasoning_options.is_empty() {
            reasoning_dd.set_labels(cx, vec![crate::i18n::tr("Default").to_owned()]);
            reasoning_dd.set_selected_item(cx, 0);
            self.create_draft.reasoning_idx = 0;
        } else {
            let r_idx = self
                .create_draft
                .reasoning_idx
                .min(chosen.reasoning_options.len() - 1);
            self.create_draft.reasoning_idx = r_idx;
            let r_labels: Vec<String> = chosen
                .reasoning_options
                .iter()
                .map(|r| {
                    if chosen.default_reasoning.as_deref() == Some(r.as_str()) {
                        format!("{} (default)", title_case(r))
                    } else {
                        title_case(r)
                    }
                })
                .collect();
            reasoning_dd.set_labels(cx, r_labels);
            reasoning_dd.set_selected_item(cx, r_idx);
        }
    }

    fn handle_create_pool_actions(&mut self, cx: &mut Cx, actions: &Actions) {
        if !matches!(self.route, Route::CreatePool | Route::Accounts) {
            return;
        }
        // Glossary accordion taps.
        for (idx, gid) in [id!(g0), id!(g1), id!(g2)].iter().enumerate() {
            if self
                .view
                .navigation_bar_button(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(create_pool_page), id!(glossary_card), *gid, id!(tap)],
                )
                .clicked(actions)
            {
                self.glossary_open = if self.glossary_open == Some(idx) {
                    None
                } else {
                    Some(idx)
                };
                self.render(cx);
                return;
            }
        }
        if let Some(idx) = self
            .view
            .drop_down(
                cx,
                ids!(body_scroll.page_col.create_pool_page.config_card.acct_row.cp_account_dd),
            )
            .selected(actions)
            && let Some(acct) = self
                .data
                .accounts
                .as_ref()
                .and_then(|inv| inv.accounts.get(idx))
        {
            let id = acct.id.clone();
            let rt = acct.runtime.clone();
            let rev = acct.revision.clone();
            self.create_draft.account_id = id.clone();
            self.create_draft.runtime = rt.clone();
            self.create_draft.error = None;
            self.data.account_models = None;
            if let Some(expected_revision) = rev {
                self.send(
                    cx,
                    WorkspaceRequest::LoadAccountModels {
                        account_id: id,
                        expected_revision,
                        runtime: rt,
                    },
                );
            }
            self.render(cx);
            return;
        }
        if let Some(idx) = self
            .view
            .drop_down(
                cx,
                ids!(body_scroll.page_col.create_pool_page.config_card.model_row.cp_model_dd),
            )
            .selected(actions)
        {
            self.create_draft.model_idx = idx;
            self.create_draft.reasoning_idx = 0;
            if let Some(cat) = self.data.account_models.as_ref()
                && let Some(m) = cat.models.get(idx)
                && let Some(def) = m.default_reasoning.as_deref()
                && let Some(r_idx) = m.reasoning_options.iter().position(|r| r == def)
            {
                self.create_draft.reasoning_idx = r_idx;
            }
            self.sync_create_pool_model_dropdowns(cx);
            self.render(cx);
            return;
        }
        if let Some(idx) = self
            .view
            .drop_down(
                cx,
                ids!(body_scroll.page_col.create_pool_page.config_card.reasoning_row.cp_reasoning_dd),
            )
            .selected(actions)
        {
            self.create_draft.reasoning_idx = idx;
            return;
        }
        // Track live slider/box edits from RinxNumberInput.
        let amount_uid = self
            .view
            .widget(cx, ids!(body_scroll.page_col.create_pool_page.cap_card.cp_amount))
            .widget_uid();
        if let TextInputAction::Changed(raw) = actions.find_widget_action(amount_uid).cast() {
            self.create_draft.monthly_tokens_text = raw;
            self.create_draft.error = None;
            self.render_create_pool_presets(cx);
        }
        for (btn_id, val) in [
            (id!(cp_p05m), "500000"),
            (id!(cp_p1m), "1000000"),
            (id!(cp_p2m), "2000000"),
            (id!(cp_p5m), "5000000"),
        ] {
            if self
                .view
                .navigation_bar_button(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(create_pool_page), id!(cap_card), id!(presets), btn_id],
                )
                .clicked(actions)
            {
                self.create_draft.monthly_tokens_text = val.to_owned();
                self.view
                    .widget(cx, ids!(body_scroll.page_col.create_pool_page.cap_card.cp_amount))
                    .set_text(cx, val);
                self.create_draft.error = None;
                self.render(cx);
                return;
            }
        }
        if self
            .view
            .button(
                cx,
                ids!(body_scroll.page_col.create_pool_page.cap_card.cp_containers_row.sw_line.cp_containers_switch),
            )
            .clicked(actions)
        {
            self.create_draft.containers = !self.create_draft.containers;
            self.sync_containers_switch(cx);
            self.view.redraw(cx);
            return;
        }
        if self
            .view
            .button(cx, ids!(body_scroll.page_col.create_pool_page.cp_actions.cp_cancel))
            .clicked(actions)
        {
            self.go_back(cx);
            return;
        }
        if self
            .view
            .button(cx, ids!(body_scroll.page_col.create_pool_page.cp_actions.cp_submit))
            .clicked(actions)
        {
            let tokens_str = self
                .view
                .widget(cx, ids!(body_scroll.page_col.create_pool_page.cap_card.cp_amount))
                .text();
            let Ok(monthly_tokens) = tokens_str.trim().parse::<u64>() else {
                self.create_draft.error =
                    Some("Enter a positive monthly maximum greater than zero.".into());
                self.render(cx);
                return;
            };
            if monthly_tokens == 0 || monthly_tokens > 9_007_199_254_740_991 {
                self.create_draft.error =
                    Some("Enter a positive monthly maximum greater than zero.".into());
                self.render(cx);
                return;
            }
            let Some(cat) = self.data.account_models.as_ref() else {
                self.create_draft.error = Some(
                    "Select a coding agent account and wait for its models to load.".into(),
                );
                self.render(cx);
                return;
            };
            let Some(model) = cat.models.get(self.create_draft.model_idx) else {
                self.create_draft.error = Some("Choose a model first.".into());
                self.render(cx);
                return;
            };
            let reasoning = model
                .reasoning_options
                .get(self.create_draft.reasoning_idx)
                .cloned()
                .or_else(|| model.default_reasoning.clone());
            self.create_draft.error = None;
            let containers = cfg!(unix) && cat.runtime == "claude" && self.create_draft.containers;
            cx.action(HagencyWorkspaceAction::OpenNativeSheet(
                NativeSheetRequest::EnrollAccount {
                    account_id: cat.account_id.clone(),
                    expected_revision: cat.revision.clone(),
                    model: model.model.clone(),
                    reasoning,
                    monthly_tokens,
                    containers,
                },
            ));
        }
    }

    fn render_create_pool(&self, cx: &mut Cx) {
        let is_pushed = matches!(self.route, Route::CreatePool);
        self.view
            .label(cx, ids!(body_scroll.page_col.create_pool_page.cp_header.head_top.cp_title))
            .set_text(
                cx,
                crate::i18n::tr(if is_pushed { "New Resource Pool" } else { "Coding Agents" }),
            );
        self.view
            .button(cx, ids!(body_scroll.page_col.create_pool_page.cp_actions.cp_cancel))
            .set_visible(cx, is_pushed);

        let show_reasoning = self
            .data
            .account_models
            .as_ref()
            .and_then(|c| c.models.get(self.create_draft.model_idx))
            .is_some_and(|m| !m.reasoning_options.is_empty());
        self.view
            .widget(cx, ids!(body_scroll.page_col.create_pool_page.config_card.cp_reasoning_div))
            .set_visible(cx, show_reasoning);
        self.view
            .view(cx, ids!(body_scroll.page_col.create_pool_page.config_card.reasoning_row))
            .set_visible(cx, show_reasoning);
        self.view
            .label(cx, ids!(body_scroll.page_col.create_pool_page.cp_reasoning_note))
            .set_visible(cx, show_reasoning);
        self.render_create_pool_presets(cx);

        let offer_containers = cfg!(unix) && self.create_draft.runtime == "claude";
        self.view
            .view(cx, ids!(body_scroll.page_col.create_pool_page.cap_card.cp_containers_row))
            .set_visible(cx, offer_containers);

        let err_lbl = self
            .view
            .label(cx, ids!(body_scroll.page_col.create_pool_page.cp_error));
        if let Some(err) = &self.create_draft.error {
            err_lbl.set_visible(cx, true);
            err_lbl.set_text(cx, err);
        } else {
            err_lbl.set_visible(cx, false);
        }

        for (idx, gid) in [id!(g0), id!(g1), id!(g2)].iter().enumerate() {
            let open = self.glossary_open == Some(idx);
            self.view
                .view(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(create_pool_page), id!(glossary_card), *gid, id!(body_wrap)],
                )
                .set_visible(cx, open);
            self.view
                .widget(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(create_pool_page), id!(glossary_card), *gid, id!(tap), id!(chev_down)],
                )
                .set_visible(cx, !open);
            self.view
                .widget(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(create_pool_page), id!(glossary_card), *gid, id!(tap), id!(chev_up)],
                )
                .set_visible(cx, open);
        }
    }
    fn render_create_pool_presets(&self, cx: &mut Cx) {
        let cur = self.create_draft.monthly_tokens_text.trim();
        for (btn_id, val) in [
            (id!(cp_p05m), "500000"),
            (id!(cp_p1m), "1000000"),
            (id!(cp_p2m), "2000000"),
            (id!(cp_p5m), "5000000"),
        ] {
            let active = cur == val;
            let btn = self.view.navigation_bar_button(
                cx,
                &[id!(body_scroll), id!(page_col), id!(create_pool_page), id!(cap_card), id!(presets), btn_id],
            );
            btn.set_selected(cx, active);
            self.view
                .label(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(create_pool_page), id!(cap_card), id!(presets), btn_id, id!(label_idle)],
                )
                .set_visible(cx, !active);
            self.view
                .label(
                    cx,
                    &[id!(body_scroll), id!(page_col), id!(create_pool_page), id!(cap_card), id!(presets), btn_id, id!(label_active)],
                )
                .set_visible(cx, active);
        }
    }
}

impl HagencyWorkspaceRef {
    pub fn open(&self, cx: &mut Cx) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.open(cx);
        }
    }
    pub fn open_pool_request(&self, cx: &mut Cx, request_id: String, role: RoleWorkspace) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.open_pool_request(cx, request_id, role);
        }
    }
    pub fn open_owner_approvals(&self, cx: &mut Cx) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.open_owner_approvals(cx);
        }
    }
    pub fn on_native_sheet_completed(&self, cx: &mut Cx, ok: bool, message: &str) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.on_native_sheet_completed(cx, ok, message);
        }
    }
    pub fn close(&self, cx: &mut Cx) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.close(cx);
        }
    }
}

struct RowItemView {
    glyph: CircleGlyph,
    tone: IconTone,
    title: String,
    subtitle: String,
    meta: String,
    cap_bar: Option<f64>,
    cap_text: Option<String>,
    warn_pill: Option<String>,
    tag_a: Option<String>,
    tag_b: Option<String>,
    right_val: Option<String>,
    status_pill: Option<String>,
    count_badge: Option<usize>,
    chevron: bool,
    row_tap: RowAction,
    trailing: Option<(&'static str, RowAction)>,
    decision: Option<(&'static str, RowAction, &'static str, RowAction)>,
}

fn pool_display_name(res: &ResourceSummary) -> String {
    res.local_name
        .as_ref()
        .map(|n| n.name.clone())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| res.model.clone())
}

fn resource_capacity_summary(res: &ResourceSummary) -> (Option<f64>, Option<String>) {
    let Some(max_tok) = res.usage.ceiling_tokens.or(res.budget.pool.ceiling.map(u64::from)) else {
        return (None, None);
    };
    let left = res
        .budget
        .remaining_tokens
        .map(u64::from)
        .unwrap_or_else(|| max_tok.saturating_sub(res.usage.drawn));
    let frac = if max_tok > 0 {
        (res.usage.drawn as f64 / max_tok as f64).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (
        Some(frac),
        Some(format!(
            "{} left · {} a month",
            fmt_millions(left),
            fmt_millions(max_tok)
        )),
    )
}

fn non_empty(s: &str) -> Option<String> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn short_mxid(mxid: &str) -> &str {
    mxid.split(':').next().unwrap_or(mxid)
}

fn title_case(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        None => String::new(),
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
    }
}

fn human_agent_state(state: &str) -> &'static str {
    match state {
        "pending_approval" => "Awaiting approval",
        "active" | "approved" => "Approved",
        "revoked" => "Authorization revoked",
        "stopped" | "cancelled" | "declined" | "rejected" => "Removed",
        "expired" => "Expired",
        _ => "Active",
    }
}

fn fmt_millions(n: u64) -> String {
    format!("{} M", crate::utils::token_millions(n))
}

fn fmt_tokens(n: i64) -> String {
    if n < 0 {
        format!("-{}", crate::utils::format_token_count(n.unsigned_abs()))
    } else {
        crate::utils::format_token_count(n as u64)
    }
}

fn tr_role(role: RoleWorkspace) -> &'static str {
    let zh = crate::i18n::language() == crate::i18n::Language::Chinese;
    match role {
        RoleWorkspace::Applicant => if zh { "申请者" } else { "Applicant" },
        RoleWorkspace::Owner => if zh { "资源方" } else { "Owner" },
        RoleWorkspace::Admin => if zh { "管理员" } else { "Admin" },
    }
}

fn tr_workspace_tab(tab: WorkspaceTab) -> &'static str {
    let zh = crate::i18n::language() == crate::i18n::Language::Chinese;
    match tab {
        WorkspaceTab::Overview => if zh { "首页" } else { "Home" },
        WorkspaceTab::MyAgents => "Agent",
        WorkspaceTab::Pools | WorkspaceTab::OwnerPools => if zh { "资源池" } else { "Pools" },
        WorkspaceTab::Approvals => if zh { "工作" } else { "Work" },
        WorkspaceTab::Accounts => if zh { "编码智能体" } else { "Coding Agents" },
        WorkspaceTab::OwnerRequests => if zh { "申请" } else { "Requests" },
        WorkspaceTab::Hosting => if zh { "此电脑" } else { "This Computer" },
        WorkspaceTab::AdminAdmission => if zh { "审批" } else { "Review" },
        WorkspaceTab::AdminConnections => if zh { "连接" } else { "Servers" },
    }
}

fn tr_header_action(label: &'static str) -> &'static str {
    if label == "New" && crate::i18n::language() == crate::i18n::Language::Chinese {
        return "新建";
    }
    crate::i18n::tr(label)
}

fn tr_filter_label(route: &Route, label: &'static str) -> &'static str {
    if crate::i18n::language() != crate::i18n::Language::Chinese {
        return label;
    }
    match (route, label) {
        (Route::Pools, "Open") => "可申请",
        (Route::OwnerPools, "New") => "新建",
        (Route::OwnerRequests, "New") => "新申请",
        _ => crate::i18n::tr(label),
    }
}

fn format_error(code: &str) -> String {
    match code {
        "matrix_sign_in_required" => crate::i18n::tr("Sign in to your Matrix account first.").to_owned(),
        "reauthentication_required" => crate::i18n::tr("Re-authentication required to access Hagency.").to_owned(),
        "pool_needs_computer" => crate::i18n::tr("Publishing and connecting pools requires a desktop computer.").to_owned(),
        "management_scope_changed" => crate::i18n::tr("Account session changed. Refresh to reconnect.").to_owned(),
        other => format!("{}: {other}", crate::i18n::tr("Request failed")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn register_test_widgets(vm: &mut ScriptVm) {
        crate::theme::tests::install(vm, crate::theme::Selection::default());
        crate::i18n::install(vm);
        makepad_code_editor::script_mod(vm);
        crate::shared::styles::script_mod(vm);
        crate::shared::navigation_bar_button::script_mod(vm);
        crate::miniapps::script_mod(vm);
        super::super::script_mod(vm);
    }

    fn sample_pool(published: Option<i64>, per_req: Option<i64>, avail: Option<i64>) -> PoolSummary {
        PoolSummary {
            id: "pool-1".into(),
            label: "Shared Coding Pool".into(),
            revision: 3,
            owner_mxid: "@owner:example.org".into(),
            runtime: "codex".into(),
            capabilities: vec!["coding".into()],
            grant_revision: Some(2),
            published_tokens: published,
            renewal_mode: Some(RenewalMode::Automatic),
            per_request_tokens: per_req,
            native_available_tokens: avail,
            calendar: None,
            can_request: true,
            blocking_reason: None,
            current_period_end_ms: None,
        }
    }

    #[test]
    fn pool_apply_validation_respects_strictest_effective_limit() {
        let pool = sample_pool(Some(10_000_000), Some(4_000_000), Some(2_500_000));
        assert_eq!(pool.effective_request_limit(), Some(2_500_000));

        let mut draft = PoolApplyDraft {
            requested_tokens_text: "2500000".into(),
            ..Default::default()
        };
        assert_eq!(draft.validate_tokens(&pool), Ok(2_500_000));

        draft.requested_tokens_text = "2500001".into();
        assert!(draft.validate_tokens(&pool).is_err());

        draft.requested_tokens_text = "0".into();
        assert!(draft.validate_tokens(&pool).is_err());

        let unknown_pool = sample_pool(None, None, None);
        draft.requested_tokens_text = "100".into();
        assert!(draft.validate_tokens(&unknown_pool).is_err());
    }

    #[test]
    fn desktop_computer_guard_marks_publish_and_offer_only() {
        let publish = WorkspaceRequest::PublishResource {
            resource_id: "r1".into(),
            expected_revision: "a".repeat(64),
            published: true,
        };
        assert!(publish.requires_computer());

        let offer = WorkspaceRequest::OfferConnection {
            resource_id: "r1".into(),
            expected_revision: "a".repeat(64),
            label: "Pool".into(),
            coordinator_mxid: "@owner:example.org".into(),
        };
        assert!(offer.requires_computer());

        assert!(!WorkspaceRequest::LoadPools {
            after: None,
            capability: None
        }
        .requires_computer());
    }

    #[test]
    fn role_tabs_exclude_v1_projects_and_web_operator_console() {
        for role in [RoleWorkspace::Applicant, RoleWorkspace::Owner, RoleWorkspace::Admin] {
            for tab in role.tabs() {
                let label = tab.label().to_ascii_lowercase();
                assert!(!label.contains("project"));
                assert!(!label.contains("allocation"));
                assert!(!label.contains("operator"));
                assert!(!label.contains("template"));
                assert!(!label.contains("graph"));
            }
        }
    }

    #[test]
    fn workspace_widget_registers_and_instantiates_without_script_errors() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        cx.with_vm(|vm| {
            vm.bx.captured_errors = Some(Vec::new());
            register_test_widgets(vm);
            let value = script_eval!(vm, { mod.widgets.HagencyWorkspace {} });
            let widget = WidgetRef::script_from_value(vm, value);
            let errors = vm.take_errors();
            assert!(
                errors.is_empty(),
                "HagencyWorkspace DSL produced script errors: {errors:?}"
            );
            assert!(widget.borrow::<HagencyWorkspace>().is_some());
        });
    }

    #[test]
    fn role_switching_gates_admin_and_back_stack_pops_detail_routes() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let widget = cx.with_vm(|vm| {
            register_test_widgets(vm);
            let value = script_eval!(vm, { mod.widgets.HagencyWorkspace {} });
            WidgetRef::script_from_value(vm, value)
        });
        let mut ws = widget.borrow_mut::<HagencyWorkspace>().expect("workspace widget");
        assert_eq!(ws.role, RoleWorkspace::Applicant);
        assert_eq!(ws.route, Route::Overview);

        ws.session.can_decide_inbox = false;
        ws.set_role(&mut cx, RoleWorkspace::Admin, false);
        assert_eq!(ws.role, RoleWorkspace::Applicant);

        ws.set_role(&mut cx, RoleWorkspace::Owner, false);
        assert_eq!(ws.role, RoleWorkspace::Owner);
        assert_eq!(ws.route, Route::OwnerPools);
        let prev = ws.route.clone();
        ws.back_stack.push(prev);
        ws.route = Route::ResourceDetail { id: "res-1".into() };
        assert!(ws.route.is_detail());
        ws.route = ws.back_stack.pop().unwrap();
        assert_eq!(ws.route, Route::OwnerPools);

        ws.session.can_decide_inbox = true;
        ws.set_role(&mut cx, RoleWorkspace::Admin, false);
        assert_eq!(ws.role, RoleWorkspace::Admin);
        assert_eq!(ws.route, Route::AdminAdmission);
    }

    fn sample_pool_agent(id: &str, name: &str, state: &str, can_stop: bool, can_decide: bool) -> PoolAgentItem {
        PoolAgentItem {
            id: id.into(),
            pool_id: "conn-1".into(),
            pool_label: "Team Pool".into(),
            resource_owner_mxid: "@owner:example.org".into(),
            manager_mxid: "@applicant:example.org".into(),
            agent_id: format!("agt-{id}"),
            room_id: "!room:example.org".into(),
            definition: AgentDefinitionView {
                name: name.into(),
                capability: "coding".into(),
                description: String::new(),
                tool_mode: "none".into(),
            },
            requested_tokens: 1_000_000,
            period_key: "2026-12".into(),
            assignment_id: None,
            membership_state: None,
            runtime_state: None,
            reservation_state: None,
            reservation_reason: None,
            state: state.into(),
            revision: 1,
            calendar: None,
            renewal_mode: None,
            current_period: None,
            can_renew: false,
            can_reallocate: false,
            current_grant_revision: None,
            can_decide,
            can_cancel: false,
            can_stop_supply: can_stop,
            blocking_reason: None,
        }
    }

    #[test]
    fn guided_pool_deletion_lists_six_steps_and_bounds_waiting() {
        let mut unused = PoolDeleteState::loading("res-1".into(), "Research".into(), "codex".into());
        unused.apply_plan(&PoolDeletePlan {
            resource_id: "res-1".into(),
            name: "Research".into(),
            framework: "codex".into(),
            active_agents: vec![],
            waiting_requests: vec![],
            template_count: 0,
            first_template: None,
            templates_readable: true,
            open_connections: vec![],
            can_retire: true,
            retire_blocked_reason: None,
            catalog_revision: Some("a".repeat(64)),
        });
        let steps = unused.steps();
        assert_eq!(steps.len(), 6);
        assert!(steps[..5].iter().all(|s| s.status == PoolDeleteStepStatus::NotNeeded));
        assert_eq!(steps[5].status, PoolDeleteStepStatus::Todo);
        assert!(unused.what_stays().contains("codex on this computer"));
        assert!(unused.what_stays().contains("usage records"));

        let mut busy = PoolDeleteState::loading("res-2".into(), "Shared Claude".into(), "claude".into());
        busy.apply_plan(&PoolDeletePlan {
            resource_id: "res-2".into(),
            name: "Shared Claude".into(),
            framework: "claude".into(),
            active_agents: vec![sample_pool_agent("a1", "Coder", "active", true, false)],
            waiting_requests: vec![sample_pool_agent("w1", "Reviewer", "pending_approval", false, true)],
            template_count: 1,
            first_template: Some(("tpl-1".into(), "b".repeat(64))),
            templates_readable: true,
            open_connections: vec![ConnectionItem {
                id: "conn-1".into(),
                label: "Shared Claude".into(),
                resource_id: "res-2".into(),
                owner_mxid: "@owner:example.org".into(),
                executor_device_id: "DEV".into(),
                executor_generation: 1,
                state: "admitted".into(),
                revision: 2,
                runtime: "claude".into(),
                capabilities: vec!["coding".into()],
            }],
            can_retire: false,
            retire_blocked_reason: Some("active_agents".into()),
            catalog_revision: Some("a".repeat(64)),
        });
        let ready_steps = busy.steps();
        assert!(ready_steps.iter().all(|s| s.status == PoolDeleteStepStatus::Todo));
        assert!(ready_steps[0].detail.contains("Coder"));

        busy.phase = PoolDeletePhase::Waiting;
        busy.current_step = PoolDeleteStepKey::Finish;
        busy.wait_attempts = 3;
        busy.wait_reason = Some("active_grant".into());
        let wait_steps = busy.steps();
        assert!(wait_steps[..4].iter().all(|s| s.status == PoolDeleteStepStatus::Done));
        assert_eq!(wait_steps[4].status, PoolDeleteStepStatus::Waiting);
        assert_eq!(wait_steps[5].status, PoolDeleteStepStatus::Todo);
        assert!(busy.summary().contains(&format!("3/{MAX_POOL_DELETE_WAIT_ATTEMPTS}")));
    }

    #[test]
    fn ended_agents_hide_undo_and_persist_without_hiding_active_agents() {
        let active = sample_pool_agent("a-live", "Live", "active", true, false);
        let pending = sample_pool_agent("a-pend", "Pend", "pending_approval", false, true);
        let stopped = sample_pool_agent("a-stop", "Stopped", "stopped", false, false);
        let expired = sample_pool_agent("a-exp", "Expired", "expired", false, false);
        assert!(!active.is_ended());
        assert!(!pending.is_ended());
        assert!(stopped.is_ended());
        assert!(expired.is_ended());

        let dir = std::env::temp_dir().join(format!("rinx-hidden-agents-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut store = HiddenEndedAgentsStore::load_for("@alice:example.org", &dir);
        let batch = store.hide_batch(&[active.id.clone(), stopped.id.clone(), expired.id.clone()]);
        assert_eq!(batch.len(), 3);
        store.save(&dir);

        let mut reloaded = HiddenEndedAgentsStore::load_for("@alice:example.org", &dir);
        assert!(!reloaded.is_hidden(&active));
        assert!(reloaded.is_hidden(&stopped));
        assert!(reloaded.is_hidden(&expired));
        let other = HiddenEndedAgentsStore::load_for("@bob:example.org", &dir);
        assert!(!other.is_hidden(&stopped));

        reloaded.restore_batch(&batch);
        assert!(!reloaded.is_hidden(&stopped));
        assert!(!reloaded.is_hidden(&expired));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn account_models_catalog_parses_reasoning_and_no_animal_avatars() {
        let raw = serde_json::json!({
            "accountId": "account_claude_code",
            "revision": "c".repeat(64),
            "enrollmentReady": true,
            "provider": {
                "runtime": "claude",
                "connected": true,
                "models": [
                    {
                        "id": "claude-sonnet",
                        "model": "claude-sonnet",
                        "label": "Claude Sonnet",
                        "sharedReasoning": ["medium", "high"],
                        "sharedDefaultReasoning": "high"
                    }
                ]
            }
        });
        let cat = AccountModelsCatalog::from_raw(
            "account_claude_code".into(),
            String::new(),
            "claude".into(),
            &raw,
        );
        assert_eq!(cat.models.len(), 1);
        assert_eq!(cat.models[0].label, "Claude Sonnet");
        assert_eq!(cat.models[0].reasoning_options, vec!["medium", "high"]);
        assert_eq!(cat.models[0].default_reasoning.as_deref(), Some("high"));
    }

    #[test]
    fn list_filters_tips_delete_and_create_pool_render_wide_and_narrow_without_overlay_panic() {
        use makepad_widgets::makepad_draw::cx_draw::CxDraw;

        fn draw_workspace(cx: &mut Cx, widget: &WidgetRef, width: f64, height: f64) {
            let pass = DrawPass::new(cx);
            pass.set_size(cx, dvec2(width, height));
            let mut list = DrawList2d::new(cx);
            let event = DrawEvent::default();
            let mut draw = CxDraw::new(cx, &event);
            let mut cx2d = Cx2d::new(&mut draw);
            cx2d.begin_pass(&pass, None);
            list.begin_always(&mut cx2d);
            cx2d.begin_root_turtle(dvec2(width, height), Layout::flow_overlay());
            widget
                .borrow_mut::<HagencyWorkspace>()
                .unwrap()
                .draw_all(&mut cx2d, &mut Scope::empty());
            cx2d.end_pass_sized_turtle();
            list.end(&mut cx2d);
            cx2d.end_pass(&pass);
        }

        let mut cx = Cx::new(Box::new(|_, _| {}));
        let widget = cx.with_vm(|vm| {
            vm.bx.captured_errors = Some(Vec::new());
            register_test_widgets(vm);
            let value = script_eval!(vm, { mod.widgets.HagencyWorkspace {} });
            let w = WidgetRef::script_from_value(vm, value);
            let errors = vm.take_errors();
            assert!(errors.is_empty(), "HagencyWorkspace DSL errors: {errors:?}");
            w
        });

        // 1. MyAgents + (i) tip + role switcher menu at wide & narrow.
        {
            let mut ws = widget.borrow_mut::<HagencyWorkspace>().unwrap();
            ws.route = Route::MyAgents;
            ws.data.pooled_agents = vec![
                sample_pool_agent("a1", "Active Coder", "active", true, false),
                sample_pool_agent("a2", "Ended Reviewer", "stopped", false, false),
            ];
            ws.list_tip_open = true;
            ws.role_menu_open = true;
            ws.render(&mut cx);
        }
        for (w, h) in [(1000.0, 800.0), (430.0, 850.0)] {
            draw_workspace(&mut cx, &widget, w, h);
        }
        // Escape dismisses open tip and role switcher cleanly.
        widget.borrow_mut::<HagencyWorkspace>().unwrap().handle_event(
            &mut cx,
            &Event::KeyDown(KeyEvent {
                key_code: KeyCode::Escape,
                is_repeat: false,
                modifiers: KeyModifiers::default(),
                time: 0.0,
            }),
            &mut Scope::empty(),
        );
        assert!(!widget.borrow::<HagencyWorkspace>().unwrap().list_tip_open);
        assert!(!widget.borrow::<HagencyWorkspace>().unwrap().role_menu_open);

        // 2. OwnerRequests with Decline/Approve decision pills.
        {
            let mut ws = widget.borrow_mut::<HagencyWorkspace>().unwrap();
            ws.role = RoleWorkspace::Owner;
            ws.route = Route::OwnerRequests;
            ws.data.owner_requests = vec![sample_pool_agent("r1", "Test Runner", "pending_approval", false, true)];
            ws.render(&mut cx);
        }
        for (w, h) in [(1000.0, 800.0), (430.0, 850.0)] {
            draw_workspace(&mut cx, &widget, w, h);
        }

        // 3. Guided PoolDelete at wide & narrow.
        {
            let mut ws = widget.borrow_mut::<HagencyWorkspace>().unwrap();
            ws.route = Route::PoolDelete {
                id: "res-1".into(),
                name: "Research Pool".into(),
                framework: "codex".into(),
            };
            let mut del = PoolDeleteState::loading("res-1".into(), "Research Pool".into(), "codex".into());
            del.phase = PoolDeletePhase::Ready;
            ws.data.pool_delete = Some(del);
            ws.render(&mut cx);
        }
        for (w, h) in [(1000.0, 800.0), (430.0, 850.0)] {
            draw_workspace(&mut cx, &widget, w, h);
        }

        // 4. Coding Agents / CreatePool with RinxNumberInput slider + DropDowns + glossary.
        {
            let mut ws = widget.borrow_mut::<HagencyWorkspace>().unwrap();
            ws.route = Route::Accounts;
            ws.create_draft.runtime = "claude".into();
            ws.glossary_open = Some(0);
            ws.data.account_models = Some(AccountModelsCatalog {
                account_id: "account_claude_code".into(),
                revision: "a".repeat(64),
                runtime: "claude".into(),
                connected: true,
                enrollment_ready: true,
                models: vec![AccountModelChoice {
                    id: "claude-sonnet".into(),
                    model: "claude-sonnet".into(),
                    label: "Claude Sonnet".into(),
                    reasoning_options: vec!["medium".into(), "high".into()],
                    default_reasoning: Some("medium".into()),
                }],
            });
            ws.sync_create_pool_model_dropdowns(&mut cx);
            ws.render(&mut cx);
        }
        for (w, h) in [(1000.0, 800.0), (430.0, 850.0)] {
            draw_workspace(&mut cx, &widget, w, h);
        }
    }
}
