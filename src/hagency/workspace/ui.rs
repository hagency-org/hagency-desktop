//! Native Makepad UI for the first-party pool-first Hagency workspace in Rinx.
use super::{client::*, model::*};
use crate::hagency::ui::OpenAgentChat;
use crate::shared::navigation_bar_button::NavigationBarButtonWidgetExt;
use ::hagency::native_owner::{
    AccountInventory, AgentStatus, ResourceAlertPage, ResourceDetail, ResourcePage, StoppedPage,
    ToolApprovalPage, WorkspacePage,
};
use hagency_core::recurring_quota::RenewalMode;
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
const TOPUP_IDS: [LiveId; SUB_SLOTS] = [id!(u0), id!(u1), id!(u2), id!(u3), id!(u4), id!(u5)];
const WORK_IDS: [LiveId; SUB_SLOTS] = [id!(w0), id!(w1), id!(w2), id!(w3), id!(w4), id!(w5)];
const ALERT_IDS: [LiveId; SUB_SLOTS] = [id!(a0), id!(a1), id!(a2), id!(a3), id!(a4), id!(a5)];
const WORKSPACE_IDS: [LiveId; SUB_SLOTS] = [id!(ws0), id!(ws1), id!(ws2), id!(ws3), id!(ws4), id!(ws5)];
const STOPPED_IDS: [LiveId; SUB_SLOTS] = [id!(s0), id!(s1), id!(s2), id!(s3), id!(s4), id!(s5)];
const HISTORY_IDS: [LiveId; SUB_SLOTS] = [id!(h0), id!(h1), id!(h2), id!(h3), id!(h4), id!(h5)];

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*

    let RoleChip = NavigationBarButton {
        width: Fit height: 34 flow: Right spacing: 6 padding: Inset{left: 12 right: 12}
        align: Align{y: 0.5}
        draw_bg +: {
            color_hover: RINX_HOVER
            color_active: RINX_SELECTED
            border_radius: theme.corner_radius
        }
        label := RinxLabel {}
    }

    let SectionTab = NavigationBarButton {
        visible: false
        width: Fit height: 36 flow: Right spacing: 6 padding: Inset{left: 12 right: 12}
        align: Align{y: 0.5}
        draw_bg +: {
            color_hover: RINX_HOVER
            color_active: RINX_SELECTED
            border_radius: theme.corner_radius
        }
        label := RinxLabel {}
    }

    let WorkspaceCard = RoundedView {
        visible: false
        width: Fill height: Fit flow: Down spacing: 6
        padding: Inset{left: 14 right: 14 top: 12 bottom: 12}
        show_bg: true
        draw_bg +: {
            color: RINX_SURFACE
            border_color: RINX_BORDER
            border_size: 1.0
            border_radius: 10.0
        }
        head := View {
            width: Fill height: Fit flow: Right spacing: 8 align: Align{y: 0.5}
            title := RinxLabel {
                width: Fill flow: Flow.Right{wrap: true}
                draw_text +: {text_style: theme.font_bold{font_size: RINX_BODY_SIZE}}
            }
            badge := RoundedView {
                visible: false width: Fit height: Fit
                padding: Inset{left: 8 right: 8 top: 3 bottom: 3}
                show_bg: true
                draw_bg +: {color: RINX_SELECTED border_radius: 8.0}
                badge_text := RinxHint {width: Fit draw_text +: {color: RINX_ACCENT}}
            }
        }
        subtitle := RinxHint {visible: false width: Fill flow: Flow.Right{wrap: true}}
        meta := RinxHint {visible: false width: Fill flow: Flow.Right{wrap: true}}
        actions := View {
            visible: false width: Fill height: Fit flow: Right{wrap: true} spacing: 8
            padding: Inset{top: 4}
            act_a := RinxPrimaryButton {visible: false height: 34 text: ""}
            act_b := RinxButton {visible: false height: 34 text: ""}
            act_c := RinxButton {visible: false height: 34 text: ""}
        }
    }

    let SubRow = RoundedView {
        visible: false
        width: Fill height: Fit flow: Down spacing: 4
        padding: Inset{left: 12 right: 12 top: 10 bottom: 10}
        show_bg: true
        draw_bg +: {
            color: RINX_PAGE
            border_color: RINX_BORDER
            border_size: 1.0
            border_radius: 8.0
        }
        title := RinxLabel {width: Fill flow: Flow.Right{wrap: true}}
        meta := RinxHint {visible: false width: Fill flow: Flow.Right{wrap: true}}
        actions := View {
            visible: false width: Fill height: Fit flow: Right{wrap: true} spacing: 8 padding: Inset{top: 2}
            act_a := RinxPrimaryButton {visible: false height: 32 text: ""}
            act_b := RinxButton {visible: false height: 32 text: ""}
        }
    }

    let DetailPanel = RoundedView {
        width: Fill height: Fit flow: Down spacing: 10
        padding: Inset{left: 16 right: 16 top: 14 bottom: 14}
        show_bg: true
        draw_bg +: {
            color: RINX_SURFACE
            border_color: RINX_BORDER
            border_size: 1.0
            border_radius: 10.0
        }
    }

    mod.widgets.HagencyWorkspace = #(HagencyWorkspace::register_widget(vm)) {
        width: Fill height: Fill flow: Down
        show_bg: true
        draw_bg.color: RINX_PAGE

        chrome := View {
            width: Fill height: Fit flow: Down spacing: 8
            padding: Inset{left: 16 right: 16 top: 12 bottom: 10}
            show_bg: true
            draw_bg.color: RINX_SURFACE

            top_row := View {
                width: Fill height: Fit flow: Right{wrap: true} spacing: 8 align: Align{y: 0.5}
                back_btn := RinxButton {
                    visible: false height: 34
                    text: #(crate::i18n::tr("Back"))
                }
                role_bar := View {
                    width: Fit height: Fit flow: Right spacing: 4 align: Align{y: 0.5}
                    role_applicant := RoleChip {label.text: #(crate::i18n::tr("Applicant"))}
                    role_owner := RoleChip {label.text: #(crate::i18n::tr("Owner"))}
                    role_admin := RoleChip {visible: false label.text: #(crate::i18n::tr("Admin"))}
                }
                account_label := RinxHint {width: Fill flow: Flow.Right{wrap: true} text: ""}
                refresh_btn := RinxButton {
                    height: 34
                    text: #(crate::i18n::tr("Refresh"))
                }
            }

            tab_bar := View {
                width: Fill height: Fit flow: Right{wrap: true} spacing: 4 align: Align{y: 0.5}
                t0 := SectionTab {}
                t1 := SectionTab {}
                t2 := SectionTab {}
                t3 := SectionTab {}
                t4 := SectionTab {}
            }
        }

        banners := View {
            width: Fill height: Fit flow: Down spacing: 6
            padding: Inset{left: 16 right: 16 top: 6 bottom: 0}

            loading_bar := RinxHint {
                visible: false width: Fill
                text: #(crate::i18n::tr("Loading…"))
            }

            notice_bar := RoundedView {
                visible: false width: Fill height: Fit flow: Right spacing: 10 align: Align{y: 0.5}
                padding: Inset{left: 12 right: 12 top: 8 bottom: 8}
                show_bg: true
                draw_bg +: {color: RINX_INFO_BG border_radius: 8.0}
                notice_text := RinxLabel {
                    width: Fill flow: Flow.Right{wrap: true}
                    draw_text +: {color: RINX_INFO_FG}
                }
                notice_dismiss := RinxButton {
                    height: 30 text: #(crate::i18n::tr("Dismiss"))
                }
            }

            reauth_banner := RoundedView {
                visible: false width: Fill height: Fit flow: Right{wrap: true} spacing: 10 align: Align{y: 0.5}
                padding: Inset{left: 12 right: 12 top: 10 bottom: 10}
                show_bg: true
                draw_bg +: {color: RINX_WARNING_BG border_radius: 8.0}
                reauth_text := RinxLabel {
                    width: Fill flow: Flow.Right{wrap: true}
                    text: #(crate::i18n::tr("Sign in again to continue managing Hagency resources."))
                    draw_text +: {color: RINX_WARNING_FG}
                }
                reauth_btn := RinxPrimaryButton {
                    height: 34 text: #(crate::i18n::tr("Sign in again"))
                }
            }

            saved_banner := RoundedView {
                visible: false width: Fill height: Fit flow: Right{wrap: true} spacing: 8 align: Align{y: 0.5}
                padding: Inset{left: 12 right: 12 top: 10 bottom: 10}
                show_bg: true
                draw_bg +: {color: RINX_WARNING_BG border_radius: 8.0}
                saved_text := RinxLabel {
                    width: Fill flow: Flow.Right{wrap: true}
                    draw_text +: {color: RINX_WARNING_FG}
                }
                saved_retry := RinxPrimaryButton {
                    height: 32 text: #(crate::i18n::tr("Retry"))
                }
                saved_ack := RinxButton {
                    height: 32 text: #(crate::i18n::tr("Acknowledge"))
                }
            }
        }

        body_scroll := ScrollYView {
            width: Fill height: Fill flow: Down spacing: 14
            padding: Inset{left: 16 right: 16 top: 12 bottom: 24}

            overview_page := View {
                visible: true width: Fill height: Fit flow: Down spacing: 12
                hero := DetailPanel {
                    ov_title := RinxPageTitle {width: Fill flow: Flow.Right{wrap: true} text: #(crate::i18n::tr("Hagency"))}
                    ov_subtitle := RinxHint {width: Fill flow: Flow.Right{wrap: true} text: ""}
                    ov_stats := RinxLabel {width: Fill flow: Flow.Right{wrap: true} text: ""}
                    ov_actions := View {
                        width: Fill height: Fit flow: Right{wrap: true} spacing: 8 padding: Inset{top: 4}
                        ov_pools_btn := RinxPrimaryButton {height: 36 text: #(crate::i18n::tr("Browse Pools"))}
                        ov_agents_btn := RinxButton {height: 36 text: #(crate::i18n::tr("My Agents"))}
                        ov_local_agents_btn := RinxButton {height: 36 text: #(crate::i18n::tr("Local Agents"))}
                        ov_spaces_btn := RinxButton {height: 36 text: #(crate::i18n::tr("Agent Spaces"))}
                        ov_hosting_btn := RinxButton {height: 36 text: #(crate::i18n::tr("Hosting"))}
                    }
                }
            }

            list_page := View {
                visible: false width: Fill height: Fit flow: Down spacing: 10
                list_header := View {
                    width: Fill height: Fit flow: Right{wrap: true} spacing: 8 align: Align{y: 0.5}
                    head_text := View {
                        width: Fill height: Fit flow: Down spacing: 2
                        list_title := RinxPageTitle {width: Fill flow: Flow.Right{wrap: true} text: ""}
                        list_subtitle := RinxHint {width: Fill flow: Flow.Right{wrap: true} text: ""}
                    }
                    list_primary_btn := RinxPrimaryButton {visible: false height: 36 text: ""}
                    list_secondary_btn := RinxButton {visible: false height: 36 text: ""}
                }
                filter_row := View {
                    visible: false width: Fill height: Fit flow: Right spacing: 8 align: Align{y: 0.5}
                    filter_input := RinxInput {width: Fill height: 38 empty_text: #(crate::i18n::tr("Filter by capability or name…"))}
                    filter_apply := RinxButton {height: 38 text: #(crate::i18n::tr("Filter"))}
                    filter_clear := RinxButton {height: 38 text: #(crate::i18n::tr("Clear"))}
                }
                empty_card := DetailPanel {
                    visible: false
                    empty_title := RinxLabel {
                        width: Fill flow: Flow.Right{wrap: true}
                        draw_text +: {text_style: theme.font_bold{font_size: RINX_BODY_SIZE}}
                        text: ""
                    }
                    empty_hint := RinxHint {width: Fill flow: Flow.Right{wrap: true} text: ""}
                }
                r0 := WorkspaceCard {} r1 := WorkspaceCard {} r2 := WorkspaceCard {} r3 := WorkspaceCard {}
                r4 := WorkspaceCard {} r5 := WorkspaceCard {} r6 := WorkspaceCard {} r7 := WorkspaceCard {}
                r8 := WorkspaceCard {} r9 := WorkspaceCard {} r10 := WorkspaceCard {} r11 := WorkspaceCard {}
                r12 := WorkspaceCard {} r13 := WorkspaceCard {} r14 := WorkspaceCard {} r15 := WorkspaceCard {}
                load_more_btn := RinxButton {
                    visible: false width: Fit height: 36
                    text: #(crate::i18n::tr("Load more"))
                }
            }

            pool_apply_page := View {
                visible: false width: Fill height: Fit flow: Down spacing: 12
                summary := DetailPanel {
                    pa_title := RinxPageTitle {width: Fill flow: Flow.Right{wrap: true} text: ""}
                    pa_meta := RinxHint {width: Fill flow: Flow.Right{wrap: true} text: ""}
                }
                form := DetailPanel {
                    RinxLabel {text: #(crate::i18n::tr("Agent name"))}
                    pa_name := RinxInput {width: Fill height: 40 empty_text: #(crate::i18n::tr("e.g. Code Reviewer"))}
                    RinxLabel {text: #(crate::i18n::tr("Capability"))}
                    pa_capability := RinxInput {width: Fill height: 40 empty_text: #(crate::i18n::tr("coding"))}
                    RinxLabel {text: #(crate::i18n::tr("Purpose / description"))}
                    pa_desc := RinxInput {width: Fill height: 40 empty_text: #(crate::i18n::tr("Describe what this agent will work on"))}
                    RinxLabel {text: #(crate::i18n::tr("Token limit"))}
                    pa_tokens := RinxInput {width: Fill height: 40 empty_text: "1000000"}
                    presets := View {
                        width: Fill height: Fit flow: Right{wrap: true} spacing: 6
                        pa_p25 := RinxButton {height: 32 text: "25%"}
                        pa_p50 := RinxButton {height: 32 text: "50%"}
                        pa_p75 := RinxButton {height: 32 text: "75%"}
                        pa_p100 := RinxButton {height: 32 text: "100%"}
                    }
                    pa_renewal_row := View {
                        visible: false width: Fill height: Fit flow: Right{wrap: true} spacing: 8 align: Align{y: 0.5}
                        RinxLabel {text: #(crate::i18n::tr("Renewal"))}
                        pa_renew_auto := RinxButton {height: 32 text: #(crate::i18n::tr("Automatic"))}
                        pa_renew_manual := RinxButton {height: 32 text: #(crate::i18n::tr("Manual"))}
                        pa_renew_state := RinxHint {text: ""}
                    }
                    pa_validation := RinxHint {width: Fill flow: Flow.Right{wrap: true} text: ""}
                    buttons := View {
                        width: Fill height: Fit flow: Right spacing: 8 padding: Inset{top: 6}
                        pa_submit := RinxPrimaryButton {height: 38 text: #(crate::i18n::tr("Submit Request"))}
                        pa_cancel := RinxButton {height: 38 text: #(crate::i18n::tr("Cancel"))}
                    }
                }
            }

            agent_detail_page := View {
                visible: false width: Fill height: Fit flow: Down spacing: 12
                summary := DetailPanel {
                    ad_title := RinxPageTitle {width: Fill flow: Flow.Right{wrap: true} text: ""}
                    ad_meta := RinxHint {width: Fill flow: Flow.Right{wrap: true} text: ""}
                    ad_budget := RinxLabel {width: Fill flow: Flow.Right{wrap: true} text: ""}
                    ad_actions := View {
                        width: Fill height: Fit flow: Right{wrap: true} spacing: 8 padding: Inset{top: 4}
                        ad_open_chat := RinxPrimaryButton {visible: false height: 34 text: #(crate::i18n::tr("Open Chat"))}
                        ad_approve := RinxPrimaryButton {visible: false height: 34 text: #(crate::i18n::tr("Approve"))}
                        ad_reject := RinxButton {visible: false height: 34 text: #(crate::i18n::tr("Reject"))}
                        ad_renew := RinxButton {visible: false height: 34 text: #(crate::i18n::tr("Renew Period"))}
                        ad_reallocate := RinxButton {visible: false height: 34 text: #(crate::i18n::tr("Switch Renewal"))}
                        ad_stop := RinxButton {visible: false height: 34 text: #(crate::i18n::tr("Stop Agent"))}
                    }
                }
                topup_panel := DetailPanel {
                    visible: false
                    RinxLabel {
                        draw_text +: {text_style: theme.font_bold{font_size: RINX_BODY_SIZE}}
                        text: #(crate::i18n::tr("Budget Top-Ups"))
                    }
                    topup_form := View {
                        visible: false width: Fill height: Fit flow: Down spacing: 6
                        ad_topup_tokens := RinxInput {width: Fill height: 38 empty_text: #(crate::i18n::tr("Additional tokens"))}
                        ad_topup_purpose := RinxInput {width: Fill height: 38 empty_text: #(crate::i18n::tr("Reason for top-up"))}
                        ad_topup_submit := RinxPrimaryButton {width: Fit height: 34 text: #(crate::i18n::tr("Request Top-Up"))}
                    }
                    u0 := SubRow {} u1 := SubRow {} u2 := SubRow {} u3 := SubRow {} u4 := SubRow {} u5 := SubRow {}
                }
                work_panel := DetailPanel {
                    RinxLabel {
                        draw_text +: {text_style: theme.font_bold{font_size: RINX_BODY_SIZE}}
                        text: #(crate::i18n::tr("Recent Work"))
                    }
                    ad_work_empty := RinxHint {visible: false text: #(crate::i18n::tr("No recorded work items yet."))}
                    w0 := SubRow {} w1 := SubRow {} w2 := SubRow {} w3 := SubRow {} w4 := SubRow {} w5 := SubRow {}
                }
            }

            resource_detail_page := View {
                visible: false width: Fill height: Fit flow: Down spacing: 12
                summary := DetailPanel {
                    rd_title := RinxPageTitle {width: Fill flow: Flow.Right{wrap: true} text: ""}
                    rd_meta := RinxHint {width: Fill flow: Flow.Right{wrap: true} text: ""}
                    rd_budget := RinxLabel {width: Fill flow: Flow.Right{wrap: true} text: ""}
                    rename_row := View {
                        width: Fill height: Fit flow: Right spacing: 8 align: Align{y: 0.5}
                        rd_name_input := RinxInput {width: Fill height: 38 empty_text: #(crate::i18n::tr("Local pool name"))}
                        rd_rename_btn := RinxButton {height: 38 text: #(crate::i18n::tr("Save Name"))}
                    }
                    rd_actions := View {
                        width: Fill height: Fit flow: Right{wrap: true} spacing: 8 padding: Inset{top: 4}
                        rd_publish_btn := RinxPrimaryButton {height: 34 text: #(crate::i18n::tr("Publish"))}
                        rd_grant_btn := RinxButton {visible: false height: 34 text: #(crate::i18n::tr("Manage Sharing"))}
                        rd_ceiling_btn := RinxButton {visible: false height: 34 text: #(crate::i18n::tr("Adjust Maximum"))}
                        rd_offer_btn := RinxButton {visible: false height: 34 text: #(crate::i18n::tr("Offer Connection"))}
                    }
                }
                alerts_panel := DetailPanel {
                    RinxLabel {
                        draw_text +: {text_style: theme.font_bold{font_size: RINX_BODY_SIZE}}
                        text: #(crate::i18n::tr("Alerts"))
                    }
                    rd_alerts_empty := RinxHint {visible: false text: #(crate::i18n::tr("No active alerts."))}
                    a0 := SubRow {} a1 := SubRow {} a2 := SubRow {} a3 := SubRow {} a4 := SubRow {} a5 := SubRow {}
                }
                workspaces_panel := DetailPanel {
                    RinxLabel {
                        draw_text +: {text_style: theme.font_bold{font_size: RINX_BODY_SIZE}}
                        text: #(crate::i18n::tr("Workspaces & Stopped Tasks"))
                    }
                    rd_ops_empty := RinxHint {visible: false text: #(crate::i18n::tr("No dirty workspaces or stopped tasks."))}
                    ws0 := SubRow {} ws1 := SubRow {} ws2 := SubRow {} ws3 := SubRow {} ws4 := SubRow {} ws5 := SubRow {}
                    s0 := SubRow {} s1 := SubRow {} s2 := SubRow {} s3 := SubRow {} s4 := SubRow {} s5 := SubRow {}
                }
            }

            connection_detail_page := View {
                visible: false width: Fill height: Fit flow: Down spacing: 12
                summary := DetailPanel {
                    cd_title := RinxPageTitle {width: Fill flow: Flow.Right{wrap: true} text: ""}
                    cd_meta := RinxHint {width: Fill flow: Flow.Right{wrap: true} text: ""}
                    cd_actions := View {
                        width: Fill height: Fit flow: Right{wrap: true} spacing: 8 padding: Inset{top: 4}
                        cd_verify_btn := RinxPrimaryButton {height: 34 text: #(crate::i18n::tr("Verify"))}
                        cd_resume_btn := RinxButton {height: 34 text: #(crate::i18n::tr("Resume"))}
                        cd_revoke_btn := RinxButton {height: 34 text: #(crate::i18n::tr("Revoke"))}
                    }
                }
                history_panel := DetailPanel {
                    RinxLabel {
                        draw_text +: {text_style: theme.font_bold{font_size: RINX_BODY_SIZE}}
                        text: #(crate::i18n::tr("Connection History"))
                    }
                    cd_history_empty := RinxHint {visible: false text: #(crate::i18n::tr("No history entries recorded."))}
                    h0 := SubRow {} h1 := SubRow {} h2 := SubRow {} h3 := SubRow {} h4 := SubRow {} h5 := SubRow {}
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

#[derive(Clone, Debug)]
enum RowAction {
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
}

#[derive(Clone, Debug, Default)]
struct RowBinding {
    act_a: RowAction,
    act_b: RowAction,
    act_c: RowAction,
}

impl Default for RowAction {
    fn default() -> Self {
        Self::None
    }
}

#[derive(Clone, Debug)]
enum SubAction {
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

impl Default for SubAction {
    fn default() -> Self {
        Self::None
    }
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
}

struct PoolAgentDetailState {
    item: PoolAgentItem,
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
    notice: Option<(String, bool)>,
    #[rust]
    needs_reauth: bool,
    #[rust]
    rows: Vec<RowBinding>,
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
        if let Some(client) = self.client.take() {
            client.retire();
        }
        self.bootstrapped = false;
        self.in_flight = 0;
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
        self.view
            .label(cx, ids!(banners.loading_bar))
            .set_visible(cx, true);
        self.view.redraw(cx);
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
                    .text_input(cx, ids!(resource_detail_page.summary.rename_row.rd_name_input))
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
        self.route = tab.root_route();
        self.load_current_route(cx);
        self.render(cx);
    }

    fn push_route(&mut self, cx: &mut Cx, next: Route) {
        if self.route != next {
            self.back_stack.push(self.route.clone());
            self.route = next;
        }
        self.load_current_route(cx);
        self.render(cx);
    }

    fn go_back(&mut self, cx: &mut Cx) {
        if let Some(prev) = self.back_stack.pop() {
            self.route = prev;
        } else {
            self.route = self.role.default_tab().root_route();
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
            }
            Route::PoolApply { pool_id } => {
                if let Some(pool) = self.data.pools.iter().find(|p| p.id == pool_id).cloned() {
                    self.prepare_pool_apply_draft(cx, &pool);
                } else {
                    self.send(cx, WorkspaceRequest::LoadPools { after: None, capability: None });
                }
            }
            Route::Approvals => self.send(cx, WorkspaceRequest::LoadApprovals),
            Route::Accounts => self.send(cx, WorkspaceRequest::LoadAccounts),
            Route::OwnerPools => self.send(cx, WorkspaceRequest::LoadOwnerPools { after: None }),
            Route::ResourceDetail { id } => {
                self.send(cx, WorkspaceRequest::LoadResourceDetail { id });
            }
            Route::OwnerRequests => self.send(cx, WorkspaceRequest::LoadOwnerRequests),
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
        self.view.text_input(cx, ids!(pool_apply_page.form.pa_name)).set_text(cx, "");
        self.view
            .text_input(cx, ids!(pool_apply_page.form.pa_capability))
            .set_text(cx, &default_cap);
        self.view.text_input(cx, ids!(pool_apply_page.form.pa_desc)).set_text(cx, "");
        self.view
            .text_input(cx, ids!(pool_apply_page.form.pa_tokens))
            .set_text(cx, &default_tokens);
    }

    fn handle_chrome_actions(&mut self, cx: &mut Cx, actions: &Actions) {
        if self.view.button(cx, ids!(chrome.top_row.back_btn)).clicked(actions) {
            self.go_back(cx);
            return;
        }
        if self.view.button(cx, ids!(chrome.top_row.refresh_btn)).clicked(actions) {
            self.refresh_current(cx);
            return;
        }
        if self
            .view
            .navigation_bar_button(cx, ids!(chrome.top_row.role_bar.role_applicant))
            .clicked(actions)
        {
            self.set_role(cx, RoleWorkspace::Applicant, true);
            return;
        }
        if self
            .view
            .navigation_bar_button(cx, ids!(chrome.top_row.role_bar.role_owner))
            .clicked(actions)
        {
            self.set_role(cx, RoleWorkspace::Owner, true);
            return;
        }
        if self
            .view
            .navigation_bar_button(cx, ids!(chrome.top_row.role_bar.role_admin))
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
                .navigation_bar_button(cx, &[id!(chrome), id!(tab_bar), TAB_IDS[idx]])
                .clicked(actions)
            {
                self.navigate_tab(cx, *tab);
                return;
            }
        }
    }

    fn handle_banner_actions(&mut self, cx: &mut Cx, actions: &Actions) {
        if self.view.button(cx, ids!(banners.notice_bar.notice_dismiss)).clicked(actions) {
            self.notice = None;
            self.render(cx);
        }
        if self.view.button(cx, ids!(banners.reauth_banner.reauth_btn)).clicked(actions) {
            cx.action(HagencyWorkspaceAction::OpenNativeSheet(
                NativeSheetRequest::Reauthenticate,
            ));
        }
        if let Some(first) = self.saved_commands.first().cloned() {
            if self.view.button(cx, ids!(banners.saved_banner.saved_retry)).clicked(actions) {
                self.send(
                    cx,
                    WorkspaceRequest::RetrySavedCommand {
                        command_id: first.command_id,
                    },
                );
            } else if self.view.button(cx, ids!(banners.saved_banner.saved_ack)).clicked(actions) {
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
        if self.view.button(cx, ids!(overview_page.hero.ov_actions.ov_pools_btn)).clicked(actions) {
            if self.role == RoleWorkspace::Admin {
                self.navigate_tab(cx, WorkspaceTab::AdminAdmission);
            } else {
                self.navigate_tab(cx, WorkspaceTab::Pools);
            }
        } else if self.view.button(cx, ids!(overview_page.hero.ov_actions.ov_agents_btn)).clicked(actions) {
            if self.role == RoleWorkspace::Admin {
                self.navigate_tab(cx, WorkspaceTab::AdminConnections);
            } else {
                self.navigate_tab(cx, WorkspaceTab::MyAgents);
            }
        } else if self.view.button(cx, ids!(overview_page.hero.ov_actions.ov_local_agents_btn)).clicked(actions) {
            cx.action(HagencyWorkspaceAction::OpenLocalAgents(None));
        } else if self.view.button(cx, ids!(overview_page.hero.ov_actions.ov_spaces_btn)).clicked(actions) {
            cx.action(HagencyWorkspaceAction::OpenLocalSpaces);
        } else if self.view.button(cx, ids!(overview_page.hero.ov_actions.ov_hosting_btn)).clicked(actions) {
            cx.action(HagencyWorkspaceAction::OpenHosting);
        }
    }

    fn handle_list_actions(&mut self, cx: &mut Cx, actions: &Actions) {
        if self.view.button(cx, ids!(list_page.list_header.list_primary_btn)).clicked(actions) {
            match self.route {
                Route::MyAgents => cx.action(HagencyWorkspaceAction::OpenLocalAgents(None)),
                Route::OwnerPools => {
                    cx.action(HagencyWorkspaceAction::OpenNativeSheet(
                        NativeSheetRequest::ReviewAdoption,
                    ));
                }
                Route::Accounts => {
                    cx.action(HagencyWorkspaceAction::OpenNativeSheet(
                        NativeSheetRequest::Reauthenticate,
                    ));
                }
                Route::AdminAdmission => {
                    self.data.admin_admission_needs_action = !self.data.admin_admission_needs_action;
                    self.load_current_route(cx);
                }
                _ => {}
            }
        }
        if self.view.button(cx, ids!(list_page.list_header.list_secondary_btn)).clicked(actions) {
            match self.route {
                Route::MyAgents => cx.action(HagencyWorkspaceAction::OpenLocalSpaces),
                Route::OwnerPools => cx.action(HagencyWorkspaceAction::OpenHosting),
                _ => {}
            }
        }
        if self.view.button(cx, ids!(list_page.filter_row.filter_apply)).clicked(actions) {
            self.data.pool_filter = self
                .view
                .text_input(cx, ids!(list_page.filter_row.filter_input))
                .text()
                .trim()
                .to_owned();
            self.load_current_route(cx);
        } else if self.view.button(cx, ids!(list_page.filter_row.filter_clear)).clicked(actions) {
            self.data.pool_filter.clear();
            self.view
                .text_input(cx, ids!(list_page.filter_row.filter_input))
                .set_text(cx, "");
            self.load_current_route(cx);
        }
        if self.view.button(cx, ids!(list_page.load_more_btn)).clicked(actions) {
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
        }

        for (idx, row_id) in ROW_IDS.iter().enumerate() {
            let Some(binding) = self.rows.get(idx).cloned() else {
                break;
            };
            if self
                .view
                .button(cx, &[id!(list_page), *row_id, id!(actions), id!(act_a)])
                .clicked(actions)
            {
                self.dispatch_row_action(cx, binding.act_a);
                return;
            }
            if self
                .view
                .button(cx, &[id!(list_page), *row_id, id!(actions), id!(act_b)])
                .clicked(actions)
            {
                self.dispatch_row_action(cx, binding.act_b);
                return;
            }
            if self
                .view
                .button(cx, &[id!(list_page), *row_id, id!(actions), id!(act_c)])
                .clicked(actions)
            {
                self.dispatch_row_action(cx, binding.act_c);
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
                cx.action(HagencyWorkspaceAction::OpenLocalAgents(Some(agent_id)));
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
            let pct = if self.view.button(cx, ids!(pool_apply_page.form.presets.pa_p25)).clicked(actions) {
                Some(25)
            } else if self.view.button(cx, ids!(pool_apply_page.form.presets.pa_p50)).clicked(actions) {
                Some(50)
            } else if self.view.button(cx, ids!(pool_apply_page.form.presets.pa_p75)).clicked(actions) {
                Some(75)
            } else if self.view.button(cx, ids!(pool_apply_page.form.presets.pa_p100)).clicked(actions) {
                Some(100)
            } else {
                None
            };
            if let Some(p) = pct {
                let val = ((limit as i128 * p as i128) / 100).max(1) as i64;
                let text = val.to_string();
                self.apply_draft.requested_tokens_text = text.clone();
                self.view
                    .text_input(cx, ids!(pool_apply_page.form.pa_tokens))
                    .set_text(cx, &text);
                self.render(cx);
                return;
            }
        }
        if self.view.button(cx, ids!(pool_apply_page.form.pa_renewal_row.pa_renew_auto)).clicked(actions) {
            self.apply_draft.renewal_mode = Some(RenewalMode::Automatic);
            self.render(cx);
            return;
        }
        if self.view.button(cx, ids!(pool_apply_page.form.pa_renewal_row.pa_renew_manual)).clicked(actions) {
            self.apply_draft.renewal_mode = Some(RenewalMode::Owner);
            self.render(cx);
            return;
        }
        if self.view.button(cx, ids!(pool_apply_page.form.buttons.pa_cancel)).clicked(actions) {
            self.go_back(cx);
            return;
        }
        if self.view.button(cx, ids!(pool_apply_page.form.buttons.pa_submit)).clicked(actions) {
            self.apply_draft.name = self
                .view
                .text_input(cx, ids!(pool_apply_page.form.pa_name))
                .text()
                .trim()
                .to_owned();
            self.apply_draft.capability = self
                .view
                .text_input(cx, ids!(pool_apply_page.form.pa_capability))
                .text()
                .trim()
                .to_owned();
            self.apply_draft.description = self
                .view
                .text_input(cx, ids!(pool_apply_page.form.pa_desc))
                .text()
                .trim()
                .to_owned();
            self.apply_draft.requested_tokens_text = self
                .view
                .text_input(cx, ids!(pool_apply_page.form.pa_tokens))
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
        let Some(detail) = self.data.agent_detail.as_ref() else {
            return;
        };
        let item = detail.item.clone();
        let budget = detail.budget.clone();

        if self.view.button(cx, ids!(agent_detail_page.summary.ad_actions.ad_open_chat)).clicked(actions) {
            if let Ok(room_id) = matrix_sdk::ruma::OwnedRoomId::try_from(item.room_id.as_str()) {
                cx.action(OpenAgentChat { room_id });
            }
            return;
        }
        if self.view.button(cx, ids!(agent_detail_page.summary.ad_actions.ad_approve)).clicked(actions) {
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
        if self.view.button(cx, ids!(agent_detail_page.summary.ad_actions.ad_reject)).clicked(actions) {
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
        if self.view.button(cx, ids!(agent_detail_page.summary.ad_actions.ad_renew)).clicked(actions) {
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
        if self.view.button(cx, ids!(agent_detail_page.summary.ad_actions.ad_reallocate)).clicked(actions) {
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
        if self.view.button(cx, ids!(agent_detail_page.summary.ad_actions.ad_stop)).clicked(actions) {
            self.send(
                cx,
                WorkspaceRequest::StopPoolAgent {
                    request_id: item.id,
                    expected_revision: item.revision,
                },
            );
            return;
        }
        if self.view.button(cx, ids!(agent_detail_page.topup_panel.topup_form.ad_topup_submit)).clicked(actions) {
            if let Some(b) = budget {
                let tokens_str = self
                    .view
                    .text_input(cx, ids!(agent_detail_page.topup_panel.topup_form.ad_topup_tokens))
                    .text();
                let purpose = self
                    .view
                    .text_input(cx, ids!(agent_detail_page.topup_panel.topup_form.ad_topup_purpose))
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
                .button(cx, &[id!(agent_detail_page), id!(topup_panel), *sub_id, id!(actions), id!(act_a)])
                .clicked(actions)
            {
                self.dispatch_sub_action(cx, binding.act_a);
                return;
            }
            if self
                .view
                .button(cx, &[id!(agent_detail_page), id!(topup_panel), *sub_id, id!(actions), id!(act_b)])
                .clicked(actions)
            {
                self.dispatch_sub_action(cx, binding.act_b);
                return;
            }
        }
    }

    fn handle_resource_detail_actions(&mut self, cx: &mut Cx, actions: &Actions) {
        let Some(rd) = self.data.resource_detail.as_ref() else {
            return;
        };
        let resource_id = rd.detail.resource.id.clone();
        let revision = rd.detail.resource.revision.clone();
        let published = rd.detail.resource.published;
        let name_rev = rd
            .detail
            .resource
            .local_name
            .as_ref()
            .map(|n| n.revision)
            .unwrap_or(0);
        let connection_id = rd.connection.as_ref().map(|c| c.id.clone());
        let ceiling_allowed = rd.detail.ceiling_amendment.allowed;
        let ceiling_seq = rd.detail.ceiling_amendment.sequence;
        let current_tokens = rd
            .detail
            .ceiling
            .as_ref()
            .and_then(|c| c.tokens.map(u64::from))
            .unwrap_or(1_000_000);
        let label = rd
            .detail
            .resource
            .local_name
            .as_ref()
            .map(|n| n.name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| format!("{} · {}", rd.detail.resource.framework, rd.detail.resource.model));

        if self.view.button(cx, ids!(resource_detail_page.summary.rename_row.rd_rename_btn)).clicked(actions) {
            let name = self
                .view
                .text_input(cx, ids!(resource_detail_page.summary.rename_row.rd_name_input))
                .text()
                .trim()
                .to_owned();
            if name.is_empty() {
                self.set_notice(cx, crate::i18n::tr("Enter a pool name.").to_owned(), true);
                return;
            }
            self.send(
                cx,
                WorkspaceRequest::RenameResource {
                    resource_id,
                    expected_name_revision: name_rev,
                    name,
                },
            );
            return;
        }
        if self.view.button(cx, ids!(resource_detail_page.summary.rd_actions.rd_publish_btn)).clicked(actions) {
            self.send(
                cx,
                WorkspaceRequest::PublishResource {
                    resource_id,
                    expected_revision: revision,
                    published: !published,
                },
            );
            return;
        }
        if self.view.button(cx, ids!(resource_detail_page.summary.rd_actions.rd_grant_btn)).clicked(actions) {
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
            }
            return;
        }
        if self.view.button(cx, ids!(resource_detail_page.summary.rd_actions.rd_ceiling_btn)).clicked(actions) {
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
        if self.view.button(cx, ids!(resource_detail_page.summary.rd_actions.rd_offer_btn)).clicked(actions) {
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
            return;
        }

        for (idx, sub_id) in ALERT_IDS.iter().enumerate() {
            let Some(binding) = self.alert_rows.get(idx).cloned() else {
                break;
            };
            if self
                .view
                .button(cx, &[id!(resource_detail_page), id!(alerts_panel), *sub_id, id!(actions), id!(act_a)])
                .clicked(actions)
            {
                self.dispatch_sub_action(cx, binding.act_a);
                return;
            }
            if self
                .view
                .button(cx, &[id!(resource_detail_page), id!(alerts_panel), *sub_id, id!(actions), id!(act_b)])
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
                .button(cx, &[id!(resource_detail_page), id!(workspaces_panel), *sub_id, id!(actions), id!(act_a)])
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
                .button(cx, &[id!(resource_detail_page), id!(workspaces_panel), *sub_id, id!(actions), id!(act_a)])
                .clicked(actions)
            {
                self.dispatch_sub_action(cx, binding.act_a);
                return;
            }
        }
    }

    fn handle_connection_detail_actions(&mut self, cx: &mut Cx, actions: &Actions) {
        let Some(cd) = self.data.connection_detail.as_ref() else {
            return;
        };
        let conn = cd.connection.clone();
        let kind = if self.view.button(cx, ids!(connection_detail_page.summary.cd_actions.cd_verify_btn)).clicked(actions) {
            Some(ConnectionActionKind::Verify)
        } else if self.view.button(cx, ids!(connection_detail_page.summary.cd_actions.cd_resume_btn)).clicked(actions) {
            Some(ConnectionActionKind::Resume)
        } else if self.view.button(cx, ids!(connection_detail_page.summary.cd_actions.cd_revoke_btn)).clicked(actions) {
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

    fn render(&mut self, cx: &mut Cx) {
        self.render_chrome(cx);
        self.render_banners(cx);

        let show_overview = matches!(self.route, Route::Overview);
        let show_list = matches!(
            self.route,
            Route::MyAgents
                | Route::Pools
                | Route::Approvals
                | Route::Accounts
                | Route::OwnerPools
                | Route::OwnerRequests
                | Route::AdminAdmission
                | Route::AdminConnections
        );
        let show_apply = matches!(self.route, Route::PoolApply { .. });
        let show_agent_detail = matches!(self.route, Route::PoolAgentDetail { .. });
        let show_resource_detail = matches!(self.route, Route::ResourceDetail { .. });
        let show_conn_detail = matches!(self.route, Route::AdminConnectionDetail { .. });

        self.view.view(cx, ids!(body_scroll.overview_page)).set_visible(cx, show_overview);
        self.view.view(cx, ids!(body_scroll.list_page)).set_visible(cx, show_list);
        self.view.view(cx, ids!(body_scroll.pool_apply_page)).set_visible(cx, show_apply);
        self.view.view(cx, ids!(body_scroll.agent_detail_page)).set_visible(cx, show_agent_detail);
        self.view.view(cx, ids!(body_scroll.resource_detail_page)).set_visible(cx, show_resource_detail);
        self.view.view(cx, ids!(body_scroll.connection_detail_page)).set_visible(cx, show_conn_detail);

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
        }
        self.view.redraw(cx);
    }

    fn render_chrome(&self, cx: &mut Cx) {
        self.view
            .button(cx, ids!(chrome.top_row.back_btn))
            .set_visible(cx, self.route.is_detail());
        self.view
            .navigation_bar_button(cx, ids!(chrome.top_row.role_bar.role_applicant))
            .set_selected(cx, self.role == RoleWorkspace::Applicant);
        self.view
            .navigation_bar_button(cx, ids!(chrome.top_row.role_bar.role_owner))
            .set_selected(cx, self.role == RoleWorkspace::Owner);
        let admin_btn = self
            .view
            .navigation_bar_button(cx, ids!(chrome.top_row.role_bar.role_admin));
        admin_btn.set_visible(cx, self.session.can_decide_inbox);
        admin_btn.set_selected(cx, self.role == RoleWorkspace::Admin);

        let acct = if self.session.account.is_empty() {
            String::new()
        } else {
            self.session.account.clone()
        };
        self.view
            .label(cx, ids!(chrome.top_row.account_label))
            .set_text(cx, &acct);

        let tabs = self.role.tabs();
        let current_tab = self.route.tab();
        for (idx, tab_id) in TAB_IDS.iter().enumerate() {
            let btn = self
                .view
                .navigation_bar_button(cx, &[id!(chrome), id!(tab_bar), *tab_id]);
            if let Some(tab) = tabs.get(idx) {
                btn.set_visible(cx, true);
                btn.set_selected(cx, *tab == current_tab);
                let badge = self.tab_badge_count(*tab);
                let label_text = if badge > 0 {
                    format!("{} ({badge})", crate::i18n::tr(tab.label()))
                } else {
                    crate::i18n::tr(tab.label()).to_owned()
                };
                self.view
                    .label(cx, &[id!(chrome), id!(tab_bar), *tab_id, id!(label)])
                    .set_text(cx, &label_text);
            } else {
                btn.set_visible(cx, false);
            }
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
        self.view
            .label(cx, ids!(banners.loading_bar))
            .set_visible(cx, self.in_flight > 0);
        let notice_bar = self.view.view(cx, ids!(banners.notice_bar));
        if let Some((text, _is_err)) = &self.notice {
            notice_bar.set_visible(cx, true);
            self.view
                .label(cx, ids!(banners.notice_bar.notice_text))
                .set_text(cx, text);
        } else {
            notice_bar.set_visible(cx, false);
        }
        self.view
            .view(cx, ids!(banners.reauth_banner))
            .set_visible(cx, self.needs_reauth);
        let saved_banner = self.view.view(cx, ids!(banners.saved_banner));
        if self.saved_commands.is_empty() {
            saved_banner.set_visible(cx, false);
        } else {
            saved_banner.set_visible(cx, true);
            let msg = format!(
                "{} pending command(s) need recovery.",
                self.saved_commands.len()
            );
            self.view
                .label(cx, ids!(banners.saved_banner.saved_text))
                .set_text(cx, &msg);
        }
    }

    fn render_overview(&self, cx: &mut Cx) {
        let (title, subtitle, stats, b1, b2) = match self.role {
            RoleWorkspace::Admin => (
                crate::i18n::tr("Server Administration"),
                crate::i18n::tr("Review pool resource admissions and manage live server connections."),
                format!(
                    "Admission queue: {} · Live connections: {}",
                    self.data.admin_admission.len(),
                    self.data.admin_connections.len()
                ),
                crate::i18n::tr("Admission Queue"),
                crate::i18n::tr("Connections"),
            ),
            _ => (
                crate::i18n::tr("Hagency Workspace"),
                crate::i18n::tr("Request pooled agents, manage local agents and spaces, and review pending approvals."),
                format!(
                    "Published pools: {} · Pooled agents: {} · Personal agents: {} · Pending approvals: {}",
                    self.data.pools.len(),
                    self.data.pooled_agents.len(),
                    self.data.personal_agents.len(),
                    self.tab_badge_count(WorkspaceTab::Approvals),
                ),
                crate::i18n::tr("Browse Pools"),
                crate::i18n::tr("My Agents"),
            ),
        };
        self.view.label(cx, ids!(body_scroll.overview_page.hero.ov_title)).set_text(cx, title);
        self.view.label(cx, ids!(body_scroll.overview_page.hero.ov_subtitle)).set_text(cx, subtitle);
        self.view.label(cx, ids!(body_scroll.overview_page.hero.ov_stats)).set_text(cx, &stats);
        self.view.button(cx, ids!(body_scroll.overview_page.hero.ov_actions.ov_pools_btn)).set_text(cx, b1);
        self.view.button(cx, ids!(body_scroll.overview_page.hero.ov_actions.ov_agents_btn)).set_text(cx, b2);
    }

    fn render_list(&mut self, cx: &mut Cx) {
        self.rows.clear();
        let mut cards: Vec<CardView> = Vec::new();
        let (title, subtitle, primary_btn, secondary_btn, show_filter, empty_title, empty_hint, has_more) =
            match self.route {
                Route::Pools => {
                    for pool in &self.data.pools {
                        let limit_txt = pool
                            .effective_request_limit()
                            .map(|n| format!("Up to {} tokens/request", fmt_tokens(n)))
                            .unwrap_or_else(|| "Unavailable".into());
                        let caps = if pool.capabilities.is_empty() {
                            "general".into()
                        } else {
                            pool.capabilities.join(", ")
                        };
                        let badge = if pool.can_request {
                            Some("Open".into())
                        } else {
                            pool.blocking_reason.clone().or_else(|| Some("Closed".into()))
                        };
                        let act_a = if pool.can_request {
                            Some(("Apply".into(), RowAction::OpenPoolApply(pool.id.clone())))
                        } else {
                            None
                        };
                        cards.push(CardView {
                            title: pool.label.clone(),
                            badge,
                            subtitle: format!("{} · {} · Owner {}", pool.runtime, caps, pool.owner_mxid),
                            meta: limit_txt,
                            act_a,
                            act_b: None,
                            act_c: None,
                        });
                    }
                    (
                        "Pools",
                        "Published pools you can request agents from.",
                        None,
                        None,
                        true,
                        "No published pools available",
                        "Refresh or ask an owner to publish a pool.",
                        self.data.pools_next.is_some(),
                    )
                }
                Route::MyAgents => {
                    for agent in &self.data.pooled_agents {
                        let name = non_empty(&agent.definition.name)
                            .unwrap_or_else(|| agent.agent_id.clone());
                        let pool = non_empty(&agent.pool_label)
                            .unwrap_or_else(|| agent.pool_id.clone());
                        let act_b = if !agent.room_id.is_empty() {
                            Some(("Open Chat".into(), RowAction::OpenChatRoom(agent.room_id.clone())))
                        } else {
                            None
                        };
                        cards.push(CardView {
                            title: name,
                            badge: Some(agent.state.clone()),
                            subtitle: format!("Pool: {} · {}", pool, agent.definition.capability),
                            meta: format!("Requested {} tokens", fmt_tokens(agent.requested_tokens)),
                            act_a: Some(("Details".into(), RowAction::OpenPoolAgent(agent.id.clone()))),
                            act_b,
                            act_c: None,
                        });
                    }
                    for personal in &self.data.personal_agents {
                        let name = non_empty(&personal.display_name)
                            .unwrap_or_else(|| personal.id.clone());
                        let act_b = personal
                            .owner_direct_room_id
                            .clone()
                            .map(|r| ("Open Chat".into(), RowAction::OpenChatRoom(r)));
                        cards.push(CardView {
                            title: format!("{name} (Personal)"),
                            badge: non_empty(&personal.state),
                            subtitle: format!(
                                "{} · {}",
                                personal.provider.as_deref().unwrap_or("local"),
                                personal.model.as_deref().unwrap_or("default")
                            ),
                            meta: personal.puppet_mxid.clone(),
                            act_a: Some((
                                "Local Settings".into(),
                                RowAction::OpenLocalAgent(personal.id.clone()),
                            )),
                            act_b,
                            act_c: None,
                        });
                    }
                    (
                        "My Agents",
                        "Your pooled agents and personal local agents.",
                        Some("Local Agents"),
                        Some("Agent Spaces"),
                        false,
                        "No agents yet",
                        "Browse Pools to apply for a pooled agent, or open Local Agents.",
                        false,
                    )
                }
                Route::Approvals => {
                    for item in &self.data.shared_approvals {
                        let (act_a, act_b) = if item.can_decide && item.decision.is_none() {
                            (
                                Some((
                                    "Approve".into(),
                                    RowAction::DecideSharedApproval {
                                        id: item.id.clone(),
                                        digest: item.digest.clone(),
                                        decision: "allow_once",
                                    },
                                )),
                                Some((
                                    "Deny".into(),
                                    RowAction::DecideSharedApproval {
                                        id: item.id.clone(),
                                        digest: item.digest.clone(),
                                        decision: "deny",
                                    },
                                )),
                            )
                        } else {
                            (None, None)
                        };
                        cards.push(CardView {
                            title: item.title.clone(),
                            badge: item.decision.clone().or_else(|| Some("Pending".into())),
                            subtitle: item.summary.clone(),
                            meta: item.room_id.clone(),
                            act_a,
                            act_b,
                            act_c: None,
                        });
                    }
                    (
                        "Approvals",
                        "Pending tool and permission approvals awaiting your decision.",
                        None,
                        None,
                        false,
                        "No pending approvals",
                        "You are all caught up.",
                        false,
                    )
                }
                Route::Accounts => {
                    if let Some(inv) = &self.data.accounts {
                        for acct in &inv.accounts {
                            let label = acct
                                .profile
                                .clone()
                                .filter(|s| !s.is_empty())
                                .unwrap_or_else(|| acct.id.clone());
                            cards.push(CardView {
                                title: format!("{} · {}", acct.runtime, label),
                                badge: Some(acct.readiness.to_string()),
                                subtitle: format!("State: {} · Kind: {}", acct.state, acct.kind),
                                meta: format!("{} visible resource(s)", acct.resource_count),
                                act_a: None,
                                act_b: None,
                                act_c: None,
                            });
                        }
                    }
                    (
                        "Connected Accounts",
                        "Local provider accounts backing your hosted pools on this computer.",
                        Some("Sign In / Refresh Account"),
                        None,
                        false,
                        "No provider accounts enrolled",
                        "Connect a local provider account on this computer to host pools.",
                        false,
                    )
                }
                Route::OwnerPools => {
                    if let Some(page) = &self.data.owner_resources {
                        for res in &page.resources {
                            let name = res
                                .local_name
                                .as_ref()
                                .map(|n| n.name.clone())
                                .filter(|n| !n.is_empty())
                                .unwrap_or_else(|| format!("{} · {}", res.framework, res.model));
                            let conn = self
                                .data
                                .owner_connections
                                .iter()
                                .find(|c| c.resource_id == res.id);
                            let badge = if res.published {
                                "Published"
                            } else {
                                "Draft"
                            };
                            let conn_txt = conn
                                .map(|c| format!("Connection: {}", c.state))
                                .unwrap_or_else(|| "Not offered".into());
                            let act_b = conn.map(|c| {
                                (
                                    "Sharing".into(),
                                    RowAction::OpenNativeSheet(NativeSheetRequest::ReviewGrant {
                                        contribution_id: c.id.clone(),
                                        proposed_tokens: None,
                                        proposed_per_request_tokens: None,
                                        succession: None,
                                        choose_people: false,
                                    }),
                                )
                            });
                            cards.push(CardView {
                                title: name,
                                badge: Some(badge.into()),
                                subtitle: format!("{} · {} · {}", res.framework, res.model, conn_txt),
                                meta: format!("Capabilities: {}", res.capabilities.join(", ")),
                                act_a: Some(("Manage".into(), RowAction::OpenResourceDetail(res.id.clone()))),
                                act_b,
                                act_c: None,
                            });
                        }
                    }
                    (
                        "My Pools",
                        "Resources hosted from your local provider accounts.",
                        Some("Review Adoption"),
                        Some("Hosting"),
                        false,
                        "No pools configured yet",
                        "Review local adoption or enroll an account to create your first pool.",
                        self.data
                            .owner_resources
                            .as_ref()
                            .is_some_and(|p| p.next_after.is_some()),
                    )
                }
                Route::OwnerRequests => {
                    for req in &self.data.owner_requests {
                        let name = non_empty(&req.definition.name)
                            .unwrap_or_else(|| req.agent_id.clone());
                        let (act_a, act_b) = if req.can_decide {
                            (
                                Some((
                                    "Approve".into(),
                                    RowAction::DecidePoolAgent {
                                        request_id: req.id.clone(),
                                        revision: req.revision,
                                        approve: true,
                                    },
                                )),
                                Some((
                                    "Reject".into(),
                                    RowAction::DecidePoolAgent {
                                        request_id: req.id.clone(),
                                        revision: req.revision,
                                        approve: false,
                                    },
                                )),
                            )
                        } else {
                            (None, None)
                        };
                        cards.push(CardView {
                            title: name,
                            badge: Some(req.state.clone()),
                            subtitle: format!("Requester {} · Pool {}", req.manager_mxid, req.pool_label),
                            meta: format!("Requested {} tokens", fmt_tokens(req.requested_tokens)),
                            act_a,
                            act_b,
                            act_c: Some(("Inspect".into(), RowAction::OpenPoolAgent(req.id.clone()))),
                        });
                    }
                    (
                        "Agent Requests",
                        "Incoming requests from applicants to run agents on your pools.",
                        None,
                        None,
                        false,
                        "No agent requests",
                        "Incoming pool applications will appear here.",
                        false,
                    )
                }
                Route::AdminAdmission => {
                    for item in &self.data.admin_admission {
                        let (act_a, act_b) = if item.can_decide {
                            (
                                Some((
                                    "Admit".into(),
                                    RowAction::DecideAdmission {
                                        request_id: item.id.clone(),
                                        revision: item.revision,
                                        approve: true,
                                    },
                                )),
                                Some((
                                    "Reject".into(),
                                    RowAction::DecideAdmission {
                                        request_id: item.id.clone(),
                                        revision: item.revision,
                                        approve: false,
                                    },
                                )),
                            )
                        } else {
                            (None, None)
                        };
                        let act_c = if !item.contribution_id.is_empty() {
                            Some((
                                "Connection".into(),
                                RowAction::OpenConnectionDetail(item.contribution_id.clone()),
                            ))
                        } else {
                            None
                        };
                        cards.push(CardView {
                            title: item.label.clone(),
                            badge: Some(item.state.clone()),
                            subtitle: format!("Owner {}", item.owner_mxid),
                            meta: format!("Request {}", item.id),
                            act_a,
                            act_b,
                            act_c,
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
                        false,
                        "Admission queue is empty",
                        "No resource admission requests match this filter.",
                        self.data.admin_admission_next.is_some(),
                    )
                }
                Route::AdminConnections => {
                    for conn in &self.data.admin_connections {
                        cards.push(CardView {
                            title: non_empty(&conn.label).unwrap_or_else(|| conn.id.clone()),
                            badge: Some(conn.state.clone()),
                            subtitle: format!("Owner {} · Runtime {}", conn.owner_mxid, conn.runtime),
                            meta: format!("Resource {} · Rev {}", conn.resource_id, conn.revision),
                            act_a: Some(("Inspect".into(), RowAction::OpenConnectionDetail(conn.id.clone()))),
                            act_b: None,
                            act_c: None,
                        });
                    }
                    (
                        "Connections",
                        "Verify, resume, or revoke live server resource connections.",
                        None,
                        None,
                        false,
                        "No resource connections",
                        "Admitted owner pools will appear here.",
                        self.data.admin_connections_next.is_some(),
                    )
                }
                _ => ("", "", None, None, false, "", "", false),
            };

        self.view
            .label(cx, ids!(body_scroll.list_page.list_header.head_text.list_title))
            .set_text(cx, crate::i18n::tr(title));
        self.view
            .label(cx, ids!(body_scroll.list_page.list_header.head_text.list_subtitle))
            .set_text(cx, crate::i18n::tr(subtitle));

        let pbtn = self.view.button(cx, ids!(body_scroll.list_page.list_header.list_primary_btn));
        if let Some(txt) = primary_btn {
            pbtn.set_visible(cx, true);
            pbtn.set_text(cx, crate::i18n::tr(txt));
        } else {
            pbtn.set_visible(cx, false);
        }
        let sbtn = self.view.button(cx, ids!(body_scroll.list_page.list_header.list_secondary_btn));
        if let Some(txt) = secondary_btn {
            sbtn.set_visible(cx, true);
            sbtn.set_text(cx, crate::i18n::tr(txt));
        } else {
            sbtn.set_visible(cx, false);
        }
        self.view
            .view(cx, ids!(body_scroll.list_page.filter_row))
            .set_visible(cx, show_filter);

        let is_empty = cards.is_empty();
        self.view
            .view(cx, ids!(body_scroll.list_page.empty_card))
            .set_visible(cx, is_empty);
        if is_empty {
            self.view
                .label(cx, ids!(body_scroll.list_page.empty_card.empty_title))
                .set_text(cx, crate::i18n::tr(empty_title));
            self.view
                .label(cx, ids!(body_scroll.list_page.empty_card.empty_hint))
                .set_text(cx, crate::i18n::tr(empty_hint));
        }

        for (idx, row_id) in ROW_IDS.iter().enumerate() {
            let card_view = self.view.view(cx, &[id!(body_scroll), id!(list_page), *row_id]);
            if let Some(card) = cards.get(idx) {
                card_view.set_visible(cx, true);
                self.view
                    .label(cx, &[id!(body_scroll), id!(list_page), *row_id, id!(head), id!(title)])
                    .set_text(cx, &card.title);
                let badge = self.view.view(cx, &[id!(body_scroll), id!(list_page), *row_id, id!(head), id!(badge)]);
                if let Some(b) = &card.badge {
                    badge.set_visible(cx, true);
                    self.view
                        .label(cx, &[id!(body_scroll), id!(list_page), *row_id, id!(head), id!(badge), id!(badge_text)])
                        .set_text(cx, b);
                } else {
                    badge.set_visible(cx, false);
                }
                let sub = self.view.label(cx, &[id!(body_scroll), id!(list_page), *row_id, id!(subtitle)]);
                sub.set_visible(cx, !card.subtitle.is_empty());
                sub.set_text(cx, &card.subtitle);
                let meta = self.view.label(cx, &[id!(body_scroll), id!(list_page), *row_id, id!(meta)]);
                meta.set_visible(cx, !card.meta.is_empty());
                meta.set_text(cx, &card.meta);

                let has_acts = card.act_a.is_some() || card.act_b.is_some() || card.act_c.is_some();
                self.view
                    .view(cx, &[id!(body_scroll), id!(list_page), *row_id, id!(actions)])
                    .set_visible(cx, has_acts);

                let mut binding = RowBinding::default();
                for (slot_id, opt, target) in [
                    (id!(act_a), &card.act_a, &mut binding.act_a),
                    (id!(act_b), &card.act_b, &mut binding.act_b),
                    (id!(act_c), &card.act_c, &mut binding.act_c),
                ] {
                    let btn = self.view.button(
                        cx,
                        &[id!(body_scroll), id!(list_page), *row_id, id!(actions), slot_id],
                    );
                    if let Some((txt, act)) = opt {
                        btn.set_visible(cx, true);
                        btn.set_text(cx, crate::i18n::tr(txt));
                        *target = act.clone();
                    } else {
                        btn.set_visible(cx, false);
                    }
                }
                self.rows.push(binding);
            } else {
                card_view.set_visible(cx, false);
            }
        }
        self.view
            .button(cx, ids!(body_scroll.list_page.load_more_btn))
            .set_visible(cx, has_more);
    }

    fn render_pool_apply(&self, cx: &mut Cx) {
        let Route::PoolApply { pool_id } = &self.route else {
            return;
        };
        let Some(pool) = self.data.pools.iter().find(|p| &p.id == pool_id) else {
            self.view
                .label(cx, ids!(body_scroll.pool_apply_page.summary.pa_title))
                .set_text(cx, crate::i18n::tr("Loading pool…"));
            return;
        };
        self.view
            .label(cx, ids!(body_scroll.pool_apply_page.summary.pa_title))
            .set_text(cx, &format!("Apply to {}", pool.label));
        let limit_str = pool
            .effective_request_limit()
            .map(|l| format!("Max per request: {} tokens", fmt_tokens(l)))
            .unwrap_or_else(|| "Published limit unavailable".into());
        self.view
            .label(cx, ids!(body_scroll.pool_apply_page.summary.pa_meta))
            .set_text(cx, &format!("{} · Owner {} · {}", pool.runtime, pool.owner_mxid, limit_str));

        let recurring = pool.calendar.is_some() || pool.renewal_mode.is_some();
        self.view
            .view(cx, ids!(body_scroll.pool_apply_page.form.pa_renewal_row))
            .set_visible(cx, recurring);
        if recurring {
            let mode_str = match self.apply_draft.renewal_mode {
                Some(RenewalMode::Automatic) => "Selected: Automatic",
                Some(RenewalMode::Owner) => "Selected: Owner approval",
                None => "Pool default",
            };
            self.view
                .label(cx, ids!(body_scroll.pool_apply_page.form.pa_renewal_row.pa_renew_state))
                .set_text(cx, mode_str);
        }

        let hint = self
            .apply_draft
            .field_error
            .clone()
            .unwrap_or_else(|| limit_str);
        self.view
            .label(cx, ids!(body_scroll.pool_apply_page.form.pa_validation))
            .set_text(cx, &hint);
    }

    fn render_agent_detail(&mut self, cx: &mut Cx) {
        self.topup_rows.clear();
        let Some(detail) = self.data.agent_detail.as_ref() else {
            self.view
                .label(cx, ids!(body_scroll.agent_detail_page.summary.ad_title))
                .set_text(cx, crate::i18n::tr("Loading pool agent…"));
            return;
        };
        let item = &detail.item;
        let name = non_empty(&item.definition.name).unwrap_or_else(|| item.agent_id.clone());
        self.view
            .label(cx, ids!(body_scroll.agent_detail_page.summary.ad_title))
            .set_text(cx, &name);
        let runtime_summary = detail
            .status
            .as_ref()
            .map(|_| "Live status observed")
            .unwrap_or("Status pending");
        self.view
            .label(cx, ids!(body_scroll.agent_detail_page.summary.ad_meta))
            .set_text(
                cx,
                &format!(
                    "State: {} · Pool: {} · Capability: {} · {}",
                    item.state, item.pool_label, item.definition.capability, runtime_summary
                ),
            );
        let budget_txt = if let Some(b) = &detail.budget {
            let rem = b
                .native_remaining_tokens
                .map(fmt_tokens)
                .unwrap_or_else(|| "unknown".into());
            format!(
                "Ceiling: {} · Used: {} · Remaining: {}",
                fmt_tokens(b.effective_ceiling_tokens),
                fmt_tokens(b.known_consumed_tokens),
                rem
            )
        } else {
            format!("Requested: {} tokens", fmt_tokens(item.requested_tokens))
        };
        self.view
            .label(cx, ids!(body_scroll.agent_detail_page.summary.ad_budget))
            .set_text(cx, &budget_txt);

        self.view
            .button(cx, ids!(body_scroll.agent_detail_page.summary.ad_actions.ad_open_chat))
            .set_visible(cx, !item.room_id.is_empty());
        self.view
            .button(cx, ids!(body_scroll.agent_detail_page.summary.ad_actions.ad_approve))
            .set_visible(cx, item.can_decide);
        self.view
            .button(cx, ids!(body_scroll.agent_detail_page.summary.ad_actions.ad_reject))
            .set_visible(cx, item.can_decide);
        self.view
            .button(cx, ids!(body_scroll.agent_detail_page.summary.ad_actions.ad_renew))
            .set_visible(cx, item.can_renew);
        self.view
            .button(cx, ids!(body_scroll.agent_detail_page.summary.ad_actions.ad_reallocate))
            .set_visible(cx, item.can_reallocate && item.current_grant_revision.is_some());
        self.view
            .button(cx, ids!(body_scroll.agent_detail_page.summary.ad_actions.ad_stop))
            .set_visible(cx, item.can_stop_supply || item.can_cancel);

        let show_topup_form = detail.budget.as_ref().is_some_and(|b| b.can_request || b.can_owner_fund);
        self.view
            .view(cx, ids!(body_scroll.agent_detail_page.topup_panel))
            .set_visible(cx, show_topup_form || !detail.topups.is_empty());
        self.view
            .view(cx, ids!(body_scroll.agent_detail_page.topup_panel.topup_form))
            .set_visible(cx, show_topup_form);

        for (idx, sub_id) in TOPUP_IDS.iter().enumerate() {
            let row = self.view.view(cx, &[id!(body_scroll), id!(agent_detail_page), id!(topup_panel), *sub_id]);
            if let Some(tu) = detail.topups.get(idx) {
                row.set_visible(cx, true);
                self.view
                    .label(cx, &[id!(body_scroll), id!(agent_detail_page), id!(topup_panel), *sub_id, id!(title)])
                    .set_text(cx, &format!("+{} tokens · {}", fmt_tokens(tu.add_tokens), tu.state));
                let m = self.view.label(cx, &[id!(body_scroll), id!(agent_detail_page), id!(topup_panel), *sub_id, id!(meta)]);
                m.set_visible(cx, !tu.purpose.is_empty());
                m.set_text(cx, &tu.purpose);

                let mut binding = SubBinding::default();
                let mut has_act = false;
                let btn_a = self.view.button(cx, &[id!(body_scroll), id!(agent_detail_page), id!(topup_panel), *sub_id, id!(actions), id!(act_a)]);
                let btn_b = self.view.button(cx, &[id!(body_scroll), id!(agent_detail_page), id!(topup_panel), *sub_id, id!(actions), id!(act_b)]);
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
                    btn_b.set_text(cx, crate::i18n::tr("Reject"));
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
                    .view(cx, &[id!(body_scroll), id!(agent_detail_page), id!(topup_panel), *sub_id, id!(actions)])
                    .set_visible(cx, has_act);
                self.topup_rows.push(binding);
            } else {
                row.set_visible(cx, false);
            }
        }

        self.view
            .label(cx, ids!(body_scroll.agent_detail_page.work_panel.ad_work_empty))
            .set_visible(cx, detail.work.is_empty());
        for (idx, sub_id) in WORK_IDS.iter().enumerate() {
            let row = self.view.view(cx, &[id!(body_scroll), id!(agent_detail_page), id!(work_panel), *sub_id]);
            if let Some(work) = detail.work.get(idx) {
                row.set_visible(cx, true);
                let tok = work
                    .tokens
                    .map(|t| format!(" · {} tokens", fmt_tokens(t)))
                    .unwrap_or_default();
                self.view
                    .label(cx, &[id!(body_scroll), id!(agent_detail_page), id!(work_panel), *sub_id, id!(title)])
                    .set_text(cx, &format!("{} ({}){}", work.id, work.state, tok));
                let m = self.view.label(cx, &[id!(body_scroll), id!(agent_detail_page), id!(work_panel), *sub_id, id!(meta)]);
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
        let Some(rd) = self.data.resource_detail.as_ref() else {
            self.view
                .label(cx, ids!(body_scroll.resource_detail_page.summary.rd_title))
                .set_text(cx, crate::i18n::tr("Loading resource…"));
            return;
        };
        let res = &rd.detail.resource;
        let name = res
            .local_name
            .as_ref()
            .map(|n| n.name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| format!("{} · {}", res.framework, res.model));
        self.view
            .label(cx, ids!(body_scroll.resource_detail_page.summary.rd_title))
            .set_text(cx, &name);
        let conn_str = rd
            .connection
            .as_ref()
            .map(|c| format!("Connection: {}", c.state))
            .unwrap_or_else(|| "Not connected".into());
        self.view
            .label(cx, ids!(body_scroll.resource_detail_page.summary.rd_meta))
            .set_text(
                cx,
                &format!(
                    "{} · {} · {} · {}",
                    res.framework,
                    res.model,
                    if res.published { "Published" } else { "Unpublished" },
                    conn_str
                ),
            );
        let ceiling_txt = rd
            .detail
            .ceiling
            .as_ref()
            .and_then(|c| c.tokens.map(|t| crate::utils::format_token_count(u64::from(t))))
            .unwrap_or_else(|| "No monthly ceiling".into());
        let approvals_n = rd
            .tool_approvals
            .as_ref()
            .map(|p| p.approvals.len())
            .unwrap_or(0);
        self.view
            .label(cx, ids!(body_scroll.resource_detail_page.summary.rd_budget))
            .set_text(
                cx,
                &format!("Maximum: {ceiling_txt} · Tool approvals: {approvals_n}"),
            );

        self.view
            .button(cx, ids!(body_scroll.resource_detail_page.summary.rd_actions.rd_publish_btn))
            .set_text(
                cx,
                crate::i18n::tr(if res.published { "Unpublish" } else { "Publish" }),
            );
        self.view
            .button(cx, ids!(body_scroll.resource_detail_page.summary.rd_actions.rd_grant_btn))
            .set_visible(cx, rd.connection.is_some());
        self.view
            .button(cx, ids!(body_scroll.resource_detail_page.summary.rd_actions.rd_ceiling_btn))
            .set_visible(cx, rd.detail.ceiling_amendment.allowed);
        self.view
            .button(cx, ids!(body_scroll.resource_detail_page.summary.rd_actions.rd_offer_btn))
            .set_visible(cx, rd.connection.is_none());

        let alerts = rd
            .alerts
            .as_ref()
            .map(|p| p.alerts.as_slice())
            .unwrap_or(&[]);
        self.view
            .label(cx, ids!(body_scroll.resource_detail_page.alerts_panel.rd_alerts_empty))
            .set_visible(cx, alerts.is_empty());
        for (idx, sub_id) in ALERT_IDS.iter().enumerate() {
            let row = self.view.view(cx, &[id!(body_scroll), id!(resource_detail_page), id!(alerts_panel), *sub_id]);
            if let Some(alert) = alerts.get(idx) {
                row.set_visible(cx, true);
                self.view
                    .label(cx, &[id!(body_scroll), id!(resource_detail_page), id!(alerts_panel), *sub_id, id!(title)])
                    .set_text(cx, &format!("[{}] {}", alert.severity, alert.summary));
                let m = self.view.label(cx, &[id!(body_scroll), id!(resource_detail_page), id!(alerts_panel), *sub_id, id!(meta)]);
                m.set_visible(cx, !alert.impact.is_empty());
                m.set_text(cx, &format!("Status: {} · {}", alert.status, alert.impact));

                let mut binding = SubBinding::default();
                let show_triage = !alert.resolved;
                self.view
                    .view(cx, &[id!(body_scroll), id!(resource_detail_page), id!(alerts_panel), *sub_id, id!(actions)])
                    .set_visible(cx, show_triage);
                if show_triage {
                    let btn_a = self.view.button(cx, &[id!(body_scroll), id!(resource_detail_page), id!(alerts_panel), *sub_id, id!(actions), id!(act_a)]);
                    btn_a.set_visible(cx, true);
                    btn_a.set_text(cx, crate::i18n::tr("Acknowledge"));
                    binding.act_a = SubAction::TriageAlert {
                        resource_id: res.id.clone(),
                        alert_id: alert.id.clone(),
                        revision: alert.revision.clone(),
                        to: "acknowledged",
                    };
                    let btn_b = self.view.button(cx, &[id!(body_scroll), id!(resource_detail_page), id!(alerts_panel), *sub_id, id!(actions), id!(act_b)]);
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
        self.view
            .label(cx, ids!(body_scroll.resource_detail_page.workspaces_panel.rd_ops_empty))
            .set_visible(cx, workspaces.is_empty() && stopped.is_empty());

        for (idx, sub_id) in WORKSPACE_IDS.iter().enumerate() {
            let row = self.view.view(cx, &[id!(body_scroll), id!(resource_detail_page), id!(workspaces_panel), *sub_id]);
            if let Some(ws) = workspaces.get(idx) {
                row.set_visible(cx, true);
                self.view
                    .label(cx, &[id!(body_scroll), id!(resource_detail_page), id!(workspaces_panel), *sub_id, id!(title)])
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
                    .view(cx, &[id!(body_scroll), id!(resource_detail_page), id!(workspaces_panel), *sub_id, id!(actions)])
                    .set_visible(cx, ws.dirty);
                if ws.dirty {
                    let btn = self.view.button(cx, &[id!(body_scroll), id!(resource_detail_page), id!(workspaces_panel), *sub_id, id!(actions), id!(act_a)]);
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
            let row = self.view.view(cx, &[id!(body_scroll), id!(resource_detail_page), id!(workspaces_panel), *sub_id]);
            if let Some(st) = stopped.get(idx) {
                row.set_visible(cx, true);
                self.view
                    .label(cx, &[id!(body_scroll), id!(resource_detail_page), id!(workspaces_panel), *sub_id, id!(title)])
                    .set_text(cx, &format!("Stopped task {} · {}", st.agent, st.reason));
                let mut binding = SubBinding::default();
                self.view
                    .view(cx, &[id!(body_scroll), id!(resource_detail_page), id!(workspaces_panel), *sub_id, id!(actions)])
                    .set_visible(cx, true);
                let btn = self.view.button(cx, &[id!(body_scroll), id!(resource_detail_page), id!(workspaces_panel), *sub_id, id!(actions), id!(act_a)]);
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
                .label(cx, ids!(body_scroll.connection_detail_page.summary.cd_title))
                .set_text(cx, crate::i18n::tr("Loading connection…"));
            return;
        };
        let conn = &cd.connection;
        self.view
            .label(cx, ids!(body_scroll.connection_detail_page.summary.cd_title))
            .set_text(cx, &non_empty(&conn.label).unwrap_or_else(|| conn.id.clone()));
        self.view
            .label(cx, ids!(body_scroll.connection_detail_page.summary.cd_meta))
            .set_text(
                cx,
                &format!(
                    "State: {} · Owner {} · Resource {} · Rev {}",
                    conn.state, conn.owner_mxid, conn.resource_id, conn.revision
                ),
            );
        self.view
            .label(cx, ids!(body_scroll.connection_detail_page.history_panel.cd_history_empty))
            .set_visible(cx, cd.history.is_empty());
        for (idx, sub_id) in HISTORY_IDS.iter().enumerate() {
            let row = self.view.view(cx, &[id!(body_scroll), id!(connection_detail_page), id!(history_panel), *sub_id]);
            if let Some(entry) = cd.history.get(idx) {
                row.set_visible(cx, true);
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
                    .label(cx, &[id!(body_scroll), id!(connection_detail_page), id!(history_panel), *sub_id, id!(title)])
                    .set_text(cx, &format!("{kind} {actor}"));
            } else {
                row.set_visible(cx, false);
            }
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

struct CardView {
    title: String,
    badge: Option<String>,
    subtitle: String,
    meta: String,
    act_a: Option<(String, RowAction)>,
    act_b: Option<(String, RowAction)>,
    act_c: Option<(String, RowAction)>,
}

fn non_empty(s: &str) -> Option<String> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn fmt_tokens(n: i64) -> String {
    if n < 0 {
        format!("-{}", crate::utils::format_token_count(n.unsigned_abs()))
    } else {
        crate::utils::format_token_count(n as u64)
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
            crate::theme::tests::install(vm, crate::theme::Selection::default());
            crate::i18n::install(vm);
            makepad_code_editor::script_mod(vm);
            crate::shared::styles::script_mod(vm);
            crate::shared::navigation_bar_button::script_mod(vm);
            vm.bx.captured_errors = Some(Vec::new());
            script_mod(vm);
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
            crate::theme::tests::install(vm, crate::theme::Selection::default());
            crate::i18n::install(vm);
            makepad_code_editor::script_mod(vm);
            crate::shared::styles::script_mod(vm);
            crate::shared::navigation_bar_button::script_mod(vm);
            script_mod(vm);
            let value = script_eval!(vm, { mod.widgets.HagencyWorkspace {} });
            WidgetRef::script_from_value(vm, value)
        });
        let mut ws = widget.borrow_mut::<HagencyWorkspace>().expect("workspace widget");
        assert_eq!(ws.role, RoleWorkspace::Applicant);
        assert_eq!(ws.route, Route::Overview);

        // Non-admin session cannot switch to Admin workspace.
        ws.session.can_decide_inbox = false;
        ws.set_role(&mut cx, RoleWorkspace::Admin, false);
        assert_eq!(ws.role, RoleWorkspace::Applicant);

        // Owner switch lands on OwnerPools; detail push & back restores parent route.
        ws.set_role(&mut cx, RoleWorkspace::Owner, false);
        assert_eq!(ws.role, RoleWorkspace::Owner);
        assert_eq!(ws.route, Route::OwnerPools);
        let prev = ws.route.clone();
        ws.back_stack.push(prev);
        ws.route = Route::ResourceDetail { id: "res-1".into() };
        assert!(ws.route.is_detail());
        ws.route = ws.back_stack.pop().unwrap();
        assert_eq!(ws.route, Route::OwnerPools);

        // Admin permission enables Admin workspace.
        ws.session.can_decide_inbox = true;
        ws.set_role(&mut cx, RoleWorkspace::Admin, false);
        assert_eq!(ws.role, RoleWorkspace::Admin);
        assert_eq!(ws.route, Route::AdminAdmission);
    }
}
