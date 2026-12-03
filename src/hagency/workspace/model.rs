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
            Self::Overview => "Home",
            Self::MyAgents => "Agents",
            Self::Pools => "Pools",
            Self::Approvals => "Work",
            Self::Accounts => "Coding Agents",
            Self::OwnerPools => "Pools",
            Self::OwnerRequests => "Requests",
            Self::Hosting => "This Computer",
            Self::AdminAdmission => "Review",
            Self::AdminConnections => "Servers",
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
    CreatePool,
    OwnerPools,
    ResourceDetail { id: String },
    PoolDelete {
        id: String,
        name: String,
        framework: String,
    },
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
            Self::Accounts | Self::CreatePool => WorkspaceTab::Accounts,
            Self::OwnerPools | Self::ResourceDetail { .. } | Self::PoolDelete { .. } => {
                WorkspaceTab::OwnerPools
            }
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
                | Self::CreatePool
                | Self::ResourceDetail { .. }
                | Self::PoolDelete { .. }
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
        expected_revision: String,
        model: String,
        reasoning: Option<String>,
        monthly_tokens: u64,
        containers: bool,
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

impl PoolAgentItem {
    /// Whether this pooled agent has reached a terminal/ended state and can be
    /// hidden from the applicant's My Agents list without affecting active runs.
    pub fn is_ended(&self) -> bool {
        !self.can_decide
            && !self.can_stop_supply
            && matches!(
                self.state.as_str(),
                "stopped"
                    | "revoked"
                    | "rejected"
                    | "declined"
                    | "cancelled"
                    | "canceled"
                    | "expired"
                    | "ended"
                    | "removed"
                    | "completed"
            )
    }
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

/// Bounded wait polls while waiting for local agents / server grants to finish
/// closing during guided pool deletion (prevents infinite background polling).
pub const MAX_POOL_DELETE_WAIT_ATTEMPTS: u8 = 15;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PoolDeleteCounts {
    pub using: usize,
    pub waiting: usize,
    pub templates: usize,
    pub server: bool,
    pub agent_names: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct PoolDeletePlan {
    pub resource_id: String,
    pub name: String,
    pub framework: String,
    pub active_agents: Vec<PoolAgentItem>,
    pub waiting_requests: Vec<PoolAgentItem>,
    pub template_count: usize,
    pub first_template: Option<(String, String)>,
    pub templates_readable: bool,
    pub open_connections: Vec<ConnectionItem>,
    pub can_retire: bool,
    pub retire_blocked_reason: Option<String>,
    pub catalog_revision: Option<String>,
}

impl PoolDeletePlan {
    pub fn counts(&self) -> PoolDeleteCounts {
        let mut agent_names = Vec::new();
        for a in self.active_agents.iter().take(3) {
            let n = a.definition.name.trim();
            if !n.is_empty() {
                agent_names.push(n.to_owned());
            }
        }
        PoolDeleteCounts {
            using: self.active_agents.len(),
            waiting: self.waiting_requests.len(),
            templates: self.template_count,
            server: !self.open_connections.is_empty(),
            agent_names,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PoolDeleteStepKey {
    Agents,
    Requests,
    Templates,
    Server,
    Finish,
    Delete,
}

impl PoolDeleteStepKey {
    pub const ALL: [Self; 6] = [
        Self::Agents,
        Self::Requests,
        Self::Templates,
        Self::Server,
        Self::Finish,
        Self::Delete,
    ];

    pub fn index(self) -> usize {
        match self {
            Self::Agents => 0,
            Self::Requests => 1,
            Self::Templates => 2,
            Self::Server => 3,
            Self::Finish => 4,
            Self::Delete => 5,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PoolDeleteStepStatus {
    NotNeeded,
    Todo,
    Active,
    Waiting,
    Done,
    Failed,
}

impl PoolDeleteStepStatus {
    pub fn badge(self) -> &'static str {
        match self {
            Self::NotNeeded => "Not needed",
            Self::Todo => "Pending",
            Self::Active => "Running…",
            Self::Waiting => "Waiting…",
            Self::Done => "Done",
            Self::Failed => "Stopped",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PoolDeleteStepView {
    pub key: PoolDeleteStepKey,
    pub status: PoolDeleteStepStatus,
    pub title: String,
    pub detail: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PoolDeletePhase {
    Loading,
    Ready,
    Running,
    Waiting,
    Failed,
    Done,
}

#[derive(Clone, Debug)]
pub struct PoolDeleteState {
    pub resource_id: String,
    pub name: String,
    pub framework: String,
    pub counts: PoolDeleteCounts,
    pub phase: PoolDeletePhase,
    pub current_step: PoolDeleteStepKey,
    pub wait_reason: Option<String>,
    pub error: Option<String>,
    pub wait_attempts: u8,
}

impl PoolDeleteState {
    pub fn loading(resource_id: String, name: String, framework: String) -> Self {
        Self {
            resource_id,
            name,
            framework,
            counts: PoolDeleteCounts::default(),
            phase: PoolDeletePhase::Loading,
            current_step: PoolDeleteStepKey::Agents,
            wait_reason: None,
            error: None,
            wait_attempts: 0,
        }
    }

    pub fn apply_plan(&mut self, plan: &PoolDeletePlan) {
        self.counts = plan.counts();
        self.phase = PoolDeletePhase::Ready;
        self.error = None;
        self.wait_reason = None;
        self.wait_attempts = 0;
        self.current_step = self.first_needed_step();
    }

    fn needs(&self, key: PoolDeleteStepKey) -> bool {
        match key {
            PoolDeleteStepKey::Agents => self.counts.using > 0,
            PoolDeleteStepKey::Requests => self.counts.waiting > 0,
            PoolDeleteStepKey::Templates => self.counts.templates > 0,
            PoolDeleteStepKey::Server => self.counts.server,
            PoolDeleteStepKey::Finish => self.counts.using > 0 || self.counts.server,
            PoolDeleteStepKey::Delete => true,
        }
    }

    fn first_needed_step(&self) -> PoolDeleteStepKey {
        PoolDeleteStepKey::ALL
            .into_iter()
            .find(|k| self.needs(*k))
            .unwrap_or(PoolDeleteStepKey::Delete)
    }

    pub fn steps(&self) -> Vec<PoolDeleteStepView> {
        let active_idx = PoolDeleteStepKey::ALL
            .iter()
            .copied()
            .find(|k| self.needs(*k) && k.index() >= self.current_step.index())
            .map(PoolDeleteStepKey::index);

        PoolDeleteStepKey::ALL
            .iter()
            .copied()
            .map(|key| {
                let need = self.needs(key);
                let idx = key.index();
                let status = if !need {
                    PoolDeleteStepStatus::NotNeeded
                } else if self.phase == PoolDeletePhase::Done {
                    PoolDeleteStepStatus::Done
                } else if !matches!(
                    self.phase,
                    PoolDeletePhase::Running | PoolDeletePhase::Waiting | PoolDeletePhase::Failed
                ) {
                    PoolDeleteStepStatus::Todo
                } else {
                    match active_idx {
                        None => PoolDeleteStepStatus::Todo,
                        Some(cur) if idx < cur => PoolDeleteStepStatus::Done,
                        Some(cur) if idx > cur => PoolDeleteStepStatus::Todo,
                        Some(_) => match self.phase {
                            PoolDeletePhase::Failed => PoolDeleteStepStatus::Failed,
                            PoolDeletePhase::Waiting => PoolDeleteStepStatus::Waiting,
                            _ => PoolDeleteStepStatus::Active,
                        },
                    }
                };
                let (title, detail) = self.step_copy(key, need);
                PoolDeleteStepView {
                    key,
                    status,
                    title,
                    detail,
                }
            })
            .collect()
    }

    fn step_copy(&self, key: PoolDeleteStepKey, need: bool) -> (String, String) {
        let c = &self.counts;
        match key {
            PoolDeleteStepKey::Agents => {
                let title = match c.using {
                    0 => "Stop the Agents using it".into(),
                    1 => "Stop 1 Agent".into(),
                    n => format!("Stop {n} Agents"),
                };
                let detail = if !need {
                    "No Agent is using it.".into()
                } else if c.agent_names.is_empty() {
                    "Stops immediately and can no longer use this pool.".into()
                } else {
                    format!(
                        "{}. Stops immediately and can no longer use this pool.",
                        c.agent_names.join(", ")
                    )
                };
                (title, detail)
            }
            PoolDeleteStepKey::Requests => {
                let title = match c.waiting {
                    0 => "Decline waiting requests".into(),
                    1 => "Decline 1 waiting request".into(),
                    n => format!("Decline {n} waiting requests"),
                };
                let detail = if !need {
                    "No request is waiting.".into()
                } else {
                    "Applicants are notified that their request was declined.".into()
                };
                (title, detail)
            }
            PoolDeleteStepKey::Templates => {
                let title = match c.templates {
                    0 | 1 => "Remove its Agent template".into(),
                    n => format!("Remove its {n} Agent templates"),
                };
                let detail = if !need {
                    "It has no Agent template.".into()
                } else {
                    "Removes templates attached only to this pool.".into()
                };
                (title, detail)
            }
            PoolDeleteStepKey::Server => (
                "Disconnect it from the server".into(),
                if !need {
                    "It isn't connected.".into()
                } else {
                    "Agents can no longer discover or request this pool.".into()
                },
            ),
            PoolDeleteStepKey::Finish => (
                "Let this computer finish up".into(),
                if !need {
                    "Nothing of it is running here.".into()
                } else if c.using > 0 {
                    "Running Agents end on this computer and the pool's authorization closes.".into()
                } else {
                    "The pool's authorization closes on this computer.".into()
                },
            ),
            PoolDeleteStepKey::Delete => (
                "Delete the pool".into(),
                "Removes the pool from your list. Usage history stays recorded.".into(),
            ),
        }
    }

    pub fn summary(&self) -> String {
        match self.phase {
            PoolDeletePhase::Loading => "Checking what deleting this pool takes…".into(),
            PoolDeletePhase::Done => "Pool deleted. Its usage history is kept.".into(),
            PoolDeletePhase::Failed => self
                .error
                .clone()
                .unwrap_or_else(|| "A step could not finish. Try again or stop deleting.".into()),
            PoolDeletePhase::Waiting => match self.wait_reason.as_deref() {
                Some("active_agents" | "runtime_not_stopped") => {
                    format!(
                        "Waiting for Agents to stop on this computer ({}/{MAX_POOL_DELETE_WAIT_ATTEMPTS})…",
                        self.wait_attempts
                    )
                }
                Some("active_grant" | "grant_state_unknown") => {
                    format!(
                        "Waiting for the server to close the pool's authorization ({}/{MAX_POOL_DELETE_WAIT_ATTEMPTS})…",
                        self.wait_attempts
                    )
                }
                Some("agent_templates_exist") => {
                    "Waiting for Agent templates to be removed…".into()
                }
                _ => format!(
                    "Finishing up on this computer ({}/{MAX_POOL_DELETE_WAIT_ATTEMPTS})…",
                    self.wait_attempts
                ),
            },
            PoolDeletePhase::Running => "Running the required steps in order…".into(),
            PoolDeletePhase::Ready => {
                let c = &self.counts;
                let mut parts = Vec::new();
                match c.using {
                    0 => parts.push("No Agent is using this pool.".to_owned()),
                    1 => parts.push("1 Agent is using this pool.".to_owned()),
                    n => parts.push(format!("{n} Agents are using this pool.")),
                }
                match c.waiting {
                    0 => {}
                    1 => parts.push("1 request is waiting.".to_owned()),
                    n => parts.push(format!("{n} requests are waiting.")),
                }
                if c.using == 0 && c.waiting == 0 && !c.server {
                    parts.push("It is not connected to the server and can be deleted right away.".to_owned());
                }
                parts.join(" ")
            }
        }
    }

    pub fn what_stays(&self) -> String {
        let tool = if self.framework.trim().is_empty() {
            "The coding agent on this computer".to_owned()
        } else {
            format!("{} on this computer", self.framework.trim())
        };
        format!(
            "What stays: this pool's history and usage records (including unsettled usage), plus {tool} sign-in and local settings."
        )
    }
}

/// Filter tabs for My Agents (Applicant).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MyAgentsFilter {
    #[default]
    All,
    Local,
    Pending,
    Using,
    Stopped,
    Expired,
}

impl MyAgentsFilter {
    pub const ALL: [Self; 6] = [
        Self::All,
        Self::Local,
        Self::Pending,
        Self::Using,
        Self::Stopped,
        Self::Expired,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Local => "Local",
            Self::Pending => "Awaiting",
            Self::Using => "In Use",
            Self::Stopped => "Removed",
            Self::Expired => "Expired",
        }
    }

    pub fn tip(self) -> &'static str {
        match self {
            Self::All => "Every local and pooled Agent not hidden on this computer.",
            Self::Local => "Personal Agents running directly on this computer.",
            Self::Pending => "Pool requests waiting for the owner's approval.",
            Self::Using => "Active pooled Agents currently authorized to run.",
            Self::Stopped => "Stopped, revoked, or declined pooled Agents.",
            Self::Expired => "Pooled Agents whose authorization period has ended.",
        }
    }
}

/// Filter tabs for Applicant Pools catalog.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PoolsFilter {
    #[default]
    All,
    Open,
    Requested,
    Closed,
}

impl PoolsFilter {
    pub const ALL: [Self; 4] = [Self::All, Self::Open, Self::Requested, Self::Closed];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Open => "Open",
            Self::Requested => "Requested",
            Self::Closed => "Not Open",
        }
    }

    pub fn tip(self) -> &'static str {
        match self {
            Self::All => "Every published pool visible to your account.",
            Self::Open => "Pools you can request an Agent from right now.",
            Self::Requested => "Pools where you already have a pending or active Agent.",
            Self::Closed => "Pools currently paused, full, or blocked from new requests.",
        }
    }
}

/// Filter tabs for Owner My Pools list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OwnerPoolsFilter {
    #[default]
    All,
    Draft,
    Published,
    Connected,
}

impl OwnerPoolsFilter {
    pub const ALL: [Self; 4] = [Self::All, Self::Draft, Self::Published, Self::Connected];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Draft => "New",
            Self::Published => "Published",
            Self::Connected => "Connected",
        }
    }

    pub fn tip(self) -> &'static str {
        match self {
            Self::All => "Every pool, whatever its state.",
            Self::Draft => "Drafts, pools not on a server yet, and pools waiting for the administrator.",
            Self::Published => "Agents can request them now.",
            Self::Connected => "Pools with an active or pending server connection.",
        }
    }
}

/// Filter tabs for Owner Agent Requests list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OwnerRequestsFilter {
    #[default]
    All,
    Pending,
    Active,
    Ended,
    Expired,
}

impl OwnerRequestsFilter {
    pub const ALL: [Self; 5] = [Self::All, Self::Pending, Self::Active, Self::Ended, Self::Expired];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Pending => "New",
            Self::Active => "In Use",
            Self::Ended => "Removed",
            Self::Expired => "Expired",
        }
    }

    pub fn tip(self) -> &'static str {
        match self {
            Self::All => "Every request ever sent to your pools, including ended ones.",
            Self::Pending => "Requests waiting for you to approve or decline.",
            Self::Active => "Approved Agents currently using your pools.",
            Self::Ended => "Stopped, declined, or revoked requests.",
            Self::Expired => "Requests whose authorization period has ended.",
        }
    }
}

/// Model option returned by `ManagementClient::account_models`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountModelChoice {
    pub id: String,
    pub model: String,
    pub label: String,
    pub reasoning_options: Vec<String>,
    pub default_reasoning: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct AccountModelsCatalog {
    pub account_id: String,
    pub revision: String,
    pub runtime: String,
    pub connected: bool,
    pub enrollment_ready: bool,
    pub models: Vec<AccountModelChoice>,
}

impl AccountModelsCatalog {
    pub fn from_raw(account_id: String, fallback_rev: String, fallback_runtime: String, raw: &Value) -> Self {
        let revision = raw
            .get("revision")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or(fallback_rev);
        let enrollment_ready = raw
            .get("enrollmentReady")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let provider = raw.get("provider").unwrap_or(raw);
        let runtime = provider
            .get("runtime")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or(fallback_runtime);
        let connected = provider
            .get("connected")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let mut models = Vec::new();
        if let Some(arr) = provider.get("models").and_then(Value::as_array) {
            for item in arr {
                let Some(model_name) = item
                    .get("model")
                    .or_else(|| item.get("id"))
                    .and_then(Value::as_str)
                else {
                    continue;
                };
                let id = item
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or(model_name)
                    .to_owned();
                let label = item
                    .get("label")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(model_name)
                    .to_owned();
                let reasoning_options = item
                    .get("sharedReasoning")
                    .and_then(Value::as_array)
                    .map(|vals| {
                        vals.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                let default_reasoning = item
                    .get("sharedDefaultReasoning")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                models.push(AccountModelChoice {
                    id,
                    model: model_name.to_owned(),
                    label,
                    reasoning_options,
                    default_reasoning,
                });
            }
        }
        Self {
            account_id,
            revision,
            runtime,
            connected,
            enrollment_ready,
            models,
        }
    }
}

/// Draft state for creating a new pool from a local coding agent account.
/// Intentionally has NO animal avatar/face fields (plain pool naming only).
#[derive(Clone, Debug, Default)]
pub struct PoolCreateDraft {
    pub account_id: String,
    pub runtime: String,
    pub model_idx: usize,
    pub reasoning_idx: usize,
    pub name: String,
    pub monthly_tokens_text: String,
    pub containers: bool,
    pub error: Option<String>,
}

/// Per-account native persistence for ended agents hidden from My Agents.
/// Stored in Rinx's native profile data dir (`hagency-hidden-agents-v1.json`)
/// instead of a Splash sandbox file.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct HiddenAgentsFile {
    version: u8,
    accounts: std::collections::BTreeMap<String, Vec<String>>,
}

const MAX_HIDDEN_AGENTS_PER_ACCOUNT: usize = 512;

#[derive(Clone, Debug, Default)]
pub struct HiddenEndedAgentsStore {
    account: String,
    ids: std::collections::BTreeSet<String>,
}

impl HiddenEndedAgentsStore {
    pub fn load_for(account: &str, base_dir: &std::path::Path) -> Self {
        let mut store = Self {
            account: account.to_owned(),
            ids: std::collections::BTreeSet::new(),
        };
        if account.is_empty() {
            return store;
        }
        let path = base_dir.join("hagency-hidden-agents-v1.json");
        let Ok(raw) = std::fs::read_to_string(&path) else {
            return store;
        };
        if let Ok(parsed) = serde_json::from_str::<HiddenAgentsFile>(&raw)
            && parsed.version == 1
            && let Some(list) = parsed.accounts.get(account)
        {
            for id in list.iter().take(MAX_HIDDEN_AGENTS_PER_ACCOUNT) {
                if !id.is_empty() {
                    store.ids.insert(id.clone());
                }
            }
        }
        store
    }

    pub fn save(&self, base_dir: &std::path::Path) {
        if self.account.is_empty() {
            return;
        }
        let path = base_dir.join("hagency-hidden-agents-v1.json");
        let mut file = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str::<HiddenAgentsFile>(&s).ok())
            .filter(|f| f.version == 1)
            .unwrap_or(HiddenAgentsFile {
                version: 1,
                accounts: std::collections::BTreeMap::new(),
            });
        let list: Vec<String> = self
            .ids
            .iter()
            .take(MAX_HIDDEN_AGENTS_PER_ACCOUNT)
            .cloned()
            .collect();
        if list.is_empty() {
            file.accounts.remove(&self.account);
        } else {
            file.accounts.insert(self.account.clone(), list);
        }
        if let Ok(bytes) = serde_json::to_vec(&file) {
            let tmp = base_dir.join(format!("hagency-hidden-agents-v1.tmp.{}", std::process::id()));
            if std::fs::write(&tmp, bytes).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
        }
    }

    pub fn account(&self) -> &str {
        &self.account
    }

    pub fn is_hidden(&self, agent: &PoolAgentItem) -> bool {
        agent.is_ended() && self.ids.contains(&agent.id)
    }

    pub fn hide_batch(&mut self, ids: &[String]) -> Vec<String> {
        let mut added = Vec::new();
        for id in ids {
            if self.ids.len() >= MAX_HIDDEN_AGENTS_PER_ACCOUNT {
                break;
            }
            if !id.is_empty() && self.ids.insert(id.clone()) {
                added.push(id.clone());
            }
        }
        added
    }

    pub fn restore_batch(&mut self, ids: &[String]) {
        for id in ids {
            self.ids.remove(id);
        }
    }
}
