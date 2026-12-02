//! Strongly-typed navigation, role workspace, and DTO models for the native
//! first-party Hagency workspace inside Rinx (pool-first architecture).
use hagency_core::recurring_quota::{Calendar, RenewalMode};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The three task workspaces exposed in native Rinx Hagency.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoleWorkspace {
    #[default]
    Applicant,
    Owner,
    Admin,
}

impl RoleWorkspace {
    pub fn label(self) -> &'static str {
        match self {
            Self::Applicant => "Applicant",
            Self::Owner => "Owner",
            Self::Admin => "Admin",
        }
    }

    pub fn tabs(self) -> &'static [WorkspaceTab] {
        match self {
            Self::Applicant => &[
                WorkspaceTab::Overview,
                WorkspaceTab::MyAgents,
                WorkspaceTab::Pools,
                WorkspaceTab::Approvals,
            ],
            Self::Owner => &[
                WorkspaceTab::Accounts,
                WorkspaceTab::OwnerPools,
                WorkspaceTab::OwnerRequests,
                WorkspaceTab::Hosting,
            ],
            Self::Admin => &[
                WorkspaceTab::Overview,
                WorkspaceTab::AdminAdmission,
                WorkspaceTab::AdminConnections,
            ],
        }
    }

    pub fn default_tab(self) -> WorkspaceTab {
        match self {
            Self::Applicant => WorkspaceTab::Overview,
            Self::Owner => WorkspaceTab::OwnerPools,
            Self::Admin => WorkspaceTab::AdminAdmission,
        }
    }
}

/// Top-level section tabs within a role workspace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkspaceTab {
    Overview,
    MyAgents,
    Pools,
    Approvals,
    Accounts,
    OwnerPools,
    OwnerRequests,
    Hosting,
    AdminAdmission,
    AdminConnections,
}

impl WorkspaceTab {
    pub fn label(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::MyAgents => "My Agents",
            Self::Pools => "Pools",
            Self::Approvals => "Approvals",
            Self::Accounts => "Accounts",
            Self::OwnerPools => "My Pools",
            Self::OwnerRequests => "Requests",
            Self::Hosting => "Hosting",
            Self::AdminAdmission => "Admission",
            Self::AdminConnections => "Connections",
        }
    }

    pub fn root_route(self) -> Route {
        match self {
            Self::Overview => Route::Overview,
            Self::MyAgents => Route::MyAgents,
            Self::Pools => Route::Pools,
            Self::Approvals => Route::Approvals,
            Self::Accounts => Route::Accounts,
            Self::OwnerPools => Route::OwnerPools,
            Self::OwnerRequests => Route::OwnerRequests,
            Self::Hosting => Route::Hosting,
            Self::AdminAdmission => Route::AdminAdmission,
            Self::AdminConnections => Route::AdminConnections,
        }
    }
}

/// Typed navigation route inside `HagencyWorkspace`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    Overview,
    MyAgents,
    PoolAgentDetail { id: String },
    LocalAgent { agent_id: Option<String> },
    LocalSpaces,
    Pools,
    PoolApply { pool_id: String },
    Approvals,
    Accounts,
    OwnerPools,
    ResourceDetail { id: String },
    OwnerRequests,
    Hosting,
    AdminAdmission,
    AdminConnections,
    AdminConnectionDetail { id: String },
}

impl Route {
    pub fn tab(&self) -> WorkspaceTab {
        match self {
            Self::Overview => WorkspaceTab::Overview,
            Self::MyAgents | Self::PoolAgentDetail { .. } | Self::LocalAgent { .. } | Self::LocalSpaces => {
                WorkspaceTab::MyAgents
            }
            Self::Pools | Self::PoolApply { .. } => WorkspaceTab::Pools,
            Self::Approvals => WorkspaceTab::Approvals,
            Self::Accounts => WorkspaceTab::Accounts,
            Self::OwnerPools | Self::ResourceDetail { .. } => WorkspaceTab::OwnerPools,
            Self::OwnerRequests => WorkspaceTab::OwnerRequests,
            Self::Hosting => WorkspaceTab::Hosting,
            Self::AdminAdmission => WorkspaceTab::AdminAdmission,
            Self::AdminConnections | Self::AdminConnectionDetail { .. } => {
                WorkspaceTab::AdminConnections
            }
        }
    }

    pub fn is_detail(&self) -> bool {
        matches!(
            self,
            Self::PoolAgentDetail { .. }
                | Self::LocalAgent { .. }
                | Self::LocalSpaces
                | Self::PoolApply { .. }
                | Self::ResourceDetail { .. }
                | Self::AdminConnectionDetail { .. }
        )
    }
}

/// Native confirmation/edit sheets delegated to Rinx's trusted native sheet host
/// without touching any Splash VM or untyped script boundary.
#[derive(Clone, Debug)]
pub enum NativeSheetRequest {
    ReviewGrant {
        contribution_id: String,
        proposed_tokens: Option<u64>,
        proposed_per_request_tokens: Option<u64>,
        succession: Option<&'static str>,
        choose_people: bool,
    },
    AmendCeiling {
        resource_id: String,
        expected_revision: String,
        expected_ceiling_sequence: u64,
        tokens: u64,
    },
    EditResource {
        resource_id: String,
        expected_revision: String,
        model: String,
        reasoning: Option<String>,
        monthly_tokens: Option<u64>,
    },
    CreateResource {
        source_resource_id: String,
        expected_revision: String,
        model: String,
        reasoning: Option<String>,
        monthly_tokens: Option<u64>,
    },
    EnrollAccount {
        account_id: String,
        model: String,
        reasoning: Option<String>,
        monthly_tokens: u64,
    },
    Reauthenticate,
    ReviewAdoption,
    ReviewExecution {
        assignment_id: String,
    },
}

/// Saved local management command awaiting retry or acknowledgement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedCommandItem {
    pub command_id: String,
}

/// Management session metadata parsed from `ManagementCommand::Session {}`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    #[serde(default)]
    pub account: String,
    #[serde(default)]
    pub device: String,
    #[serde(default)]
    pub device_generation: i64,
    #[serde(default)]
    pub can_decide_inbox: bool,
    #[serde(default)]
    pub features: Vec<String>,
}

/// Published pool summary from `ManagementCommand::Pools`.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolSummary {
    pub id: String,
    pub label: String,
    pub revision: i64,
    pub owner_mxid: String,
    pub runtime: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
    pub grant_revision: Option<i64>,
    pub published_tokens: Option<i64>,
    #[serde(default)]
    pub renewal_mode: Option<RenewalMode>,
    #[serde(default)]
    pub per_request_tokens: Option<i64>,
    pub native_available_tokens: Option<i64>,
    #[serde(default)]
    pub calendar: Option<Calendar>,
    #[serde(default)]
    pub can_request: bool,
    pub blocking_reason: Option<String>,
    #[serde(default)]
    pub current_period_end_ms: Option<i64>,
}

impl PoolSummary {
    /// Strict effective ceiling for a new pool application (published limit,
    /// per-request limit, and known available device balance when reported).
    /// Unknown remaining capacity is never treated as unlimited or free balance.
    pub fn effective_request_limit(&self) -> Option<i64> {
        let mut limit = self.published_tokens;
        if let Some(per_req) = self.per_request_tokens {
            limit = Some(limit.map_or(per_req, |l| l.min(per_req)));
        }
        if let Some(avail) = self.native_available_tokens {
            limit = Some(limit.map_or(avail, |l| l.min(avail)));
        }
        limit.filter(|v| *v > 0)
    }
}

/// Agent definition embedded in pool agent requests.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentDefinitionView {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub capability: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub tool_mode: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CurrentPeriodView {
    pub key: String,
    pub start_ms: u64,
    pub end_ms: u64,
    pub tokens_per_period: u64,
    pub consumed_tokens: u64,
    pub remaining_tokens: Option<u64>,
    pub state: String,
    pub next_reset_ms: u64,
}

/// Pooled agent / request record from `ManagementCommand::PoolAgents` or `PoolAgent`.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolAgentItem {
    pub id: String,
    pub pool_id: String,
    #[serde(default)]
    pub pool_label: String,
    pub resource_owner_mxid: String,
    pub manager_mxid: String,
    pub agent_id: String,
    pub room_id: String,
    #[serde(default)]
    pub definition: AgentDefinitionView,
    pub requested_tokens: i64,
    #[serde(default)]
    pub period_key: String,
    pub assignment_id: Option<String>,
    pub membership_state: Option<String>,
    pub runtime_state: Option<String>,
    pub reservation_state: Option<String>,
    pub reservation_reason: Option<String>,
    pub state: String,
    pub revision: i64,
    #[serde(default)]
    pub calendar: Option<Calendar>,
    #[serde(default)]
    pub renewal_mode: Option<RenewalMode>,
    #[serde(default)]
    pub current_period: Option<CurrentPeriodView>,
    #[serde(default)]
    pub can_renew: bool,
    #[serde(default)]
    pub can_reallocate: bool,
    #[serde(default)]
    pub current_grant_revision: Option<i64>,
    #[serde(default)]
    pub can_decide: bool,
    #[serde(default)]
    pub can_cancel: bool,
    #[serde(default)]
    pub can_stop_supply: bool,
    pub blocking_reason: Option<String>,
}

/// Budget & top-up view from `ManagementClient::agent_budget` / `AgentTopUps`.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentBudgetView {
    #[serde(default)]
    pub can_owner_fund: bool,
    #[serde(default)]
    pub can_owner_fund_direct: bool,
    pub request_id: String,
    pub request_revision: i64,
    pub assignment_generation: i64,
    pub assignment_id: String,
    pub original_ceiling_tokens: i64,
    pub applied_delta_tokens: i64,
    pub effective_ceiling_tokens: i64,
    pub budget_revision: i64,
    pub budget_digest: String,
    pub known_consumed_tokens: i64,
    pub conservative_commitment_tokens: i64,
    pub native_remaining_tokens: Option<i64>,
    #[serde(default)]
    pub can_request: bool,
    pub blocking_reason: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentTopUpItem {
    pub id: String,
    pub authority_revision: i64,
    pub request_id: String,
    pub add_tokens: i64,
    pub purpose: String,
    pub revision: i64,
    pub state: String,
    #[serde(default)]
    pub native_state: String,
    #[serde(default)]
    pub can_decide: bool,
    #[serde(default)]
    pub can_cancel: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentWorkItem {
    pub id: String,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub room_id: String,
    #[serde(default)]
    pub tokens: Option<i64>,
    #[serde(default)]
    pub created_at_ms: i64,
}

/// Personal agent item from `ManagementClient::personal_agents`.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersonalAgentItem {
    pub id: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub puppet_mxid: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub owner_direct_room_id: Option<String>,
}

/// Shared permission approval item from `ManagementCommand::SharedApprovals`.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedApprovalItem {
    pub id: String,
    #[serde(default)]
    pub digest: String,
    #[serde(default)]
    pub room_id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub can_decide: bool,
    #[serde(default)]
    pub decision: Option<String>,
}

impl SharedApprovalItem {
    pub fn from_raw(row: &Value) -> Option<Self> {
        let approval = row.get("approval").unwrap_or(row);
        let id = approval.get("id")?.as_str()?.to_owned();
        let digest = row
            .get("digest")
            .or_else(|| approval.get("digest"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let room_id = approval
            .get("roomId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let request = approval.get("request").unwrap_or(approval);
        let title = request
            .get("tool")
            .or_else(|| request.get("title"))
            .or_else(|| request.get("kind"))
            .and_then(Value::as_str)
            .unwrap_or("Tool permission")
            .to_owned();
        let summary = request
            .get("summary")
            .or_else(|| request.get("command"))
            .or_else(|| request.get("description"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let can_decide = row
            .get("canDecide")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let decision = row
            .get("decision")
            .or_else(|| approval.get("decision"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        Some(Self {
            id,
            digest,
            room_id,
            title,
            summary,
            can_decide,
            decision,
        })
    }
}

/// Admin resource connection record from `ManagementCommand::Connections` / `Connection`.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionItem {
    pub id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub resource_id: String,
    #[serde(default)]
    pub owner_mxid: String,
    #[serde(default)]
    pub executor_device_id: String,
    #[serde(default)]
    pub executor_generation: i64,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub revision: i64,
    #[serde(default)]
    pub runtime: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
}

/// Admin admission inbox item from `ManagementCommand::Inbox`.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdmissionInboxItem {
    pub id: String,
    #[serde(default)]
    pub contribution_id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub owner_mxid: String,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub revision: i64,
    #[serde(default)]
    pub can_decide: bool,
}

impl AdmissionInboxItem {
    pub fn from_raw(row: &Value) -> Option<Self> {
        let req = row.get("request").unwrap_or(row);
        let contrib = row.get("contribution").unwrap_or(row);
        let id = req.get("id")?.as_str()?.to_owned();
        Some(Self {
            id,
            contribution_id: contrib
                .get("id")
                .or_else(|| req.get("contributionId"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            label: contrib
                .get("label")
                .or_else(|| req.get("label"))
                .and_then(Value::as_str)
                .unwrap_or("Resource connection")
                .to_owned(),
            owner_mxid: contrib
                .get("ownerMxid")
                .or_else(|| req.get("ownerMxid"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            state: req
                .get("state")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            revision: req.get("revision").and_then(Value::as_i64).unwrap_or(0),
            can_decide: req
                .get("canDecide")
                .or_else(|| row.get("canDecide"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
        })
    }
}

/// Pool application draft state validated locally before room creation / submit.
#[derive(Clone, Debug, Default)]
pub struct PoolApplyDraft {
    pub pool_id: String,
    pub name: String,
    pub capability: String,
    pub description: String,
    pub requested_tokens_text: String,
    pub renewal_mode: Option<RenewalMode>,
    pub field_error: Option<String>,
}

impl PoolApplyDraft {
    /// Parse millions or raw integer token count and validate against the pool's
    /// strict published / available limit (unknown balance is never free).
    pub fn validate_tokens(&self, pool: &PoolSummary) -> Result<i64, &'static str> {
        let trimmed = self.requested_tokens_text.trim();
        let tokens: i64 = trimmed
            .parse::<i64>()
            .map_err(|_| "Enter a positive token amount.")?;
        if tokens <= 0 {
            return Err("Token amount must be positive.");
        }
        let Some(limit) = pool.effective_request_limit() else {
            return Err("Published or available pool capacity is unavailable.");
        };
        if tokens > limit {
            return Err("Requested amount exceeds the pool's available limit.");
        }
        Ok(tokens)
    }
}
