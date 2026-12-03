//! Typed, daemon-transparent async client for the native Rinx Hagency workspace.
//! Talks directly to `hagency::daemon::bridge::ManagementClient` via
//! `crate::hagency::backend::Service::for_current()` — zero Splash VM, zero
//! capability-string lease checks, zero JSON-RPC bridge boilerplate.
use super::model::*;
use ::hagency::daemon::bridge::ManagementClient;
use ::hagency::native_owner::{
    AccountInventory, AccountInventoryQuery, AccountModelQuery, AgentStatus, ClearWorkspaceDirty,
    ManagementCommand, ManagementPackage, ManagementPermission, PersonalAgentQuery, PoolAgentInput,
    PublishResource, RenameResource, ResourceAlertPage, ResourceAlertQuery, ResourceDetail,
    ResourceDetailQuery, ResourcePage, ResourceQuery, RetireResourceApprovalBinding,
    RevokeToolGrant, StoppedListQuery, StoppedPage, TemplateDeleteInput, ToolApprovalPage,
    ToolApprovalQuery, TriageResourceAlert, WebCatalogChange, WebCatalogPrepare, WebCatalogQuery,
    WorkspaceListQuery, WorkspacePage,
};
use hagency_core::recurring_quota::RenewalMode;
use makepad_widgets::SignalToUI;
use serde_json::Value;
use std::sync::{
    Arc, LazyLock, Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc::Sender,
};

const PHONE: bool = cfg!(any(target_os = "android", target_os = "ios", target_env = "ohos"));
static INSTANCE_SEQ: AtomicU64 = AtomicU64::new(1);
static ACTIVE_CLIENTS: LazyLock<Mutex<Vec<Arc<Inner>>>> = LazyLock::new(Default::default);

/// Retire every active native workspace client on logout or account switch.
pub fn invalidate_sessions() {
    if let Ok(mut clients) = ACTIVE_CLIENTS.lock() {
        for client in clients.drain(..) {
            client.retire();
        }
    }
}

/// Exact permission set required by the first-party native pool-first workspace.
/// Excludes legacy v1 project/allocation permissions and web-console operator
/// parity permissions.
fn native_permissions() -> Vec<ManagementPermission> {
    use ManagementPermission::*;
    vec![
        ReadIntents,
        AcknowledgeIntents,
        ReadAccounts,
        ReadAccountModels,
        EnrollResources,
        ReadResources,
        RenameResources,
        ConfigureResources,
        PublishResources,
        ReadWebCatalog,
        ManageWebCatalog,
        ReadResourceTemplates,
        ManageResourceTemplates,
        ReadAlerts,
        TriageAlerts,
        ReadStoppedTasks,
        InspectStoppedTasks,
        ResolveStoppedTasks,
        ReadWorkspaces,
        ClearWorkspaceDirty,
        ReadExecutionPolicy,
        EditExecutionPolicy,
        ReadApprovalBindings,
        RetireApprovalBindings,
        ReadToolApprovals,
        InspectToolGrants,
        RevokeToolGrants,
        ReadCatalog,
        ReadAgentRequests,
        ReadAgentStatus,
        ReadAgentBudget,
        RequestAgentTopUps,
        DecideAgentTopUps,
        CancelAgentTopUps,
        ReadAgentRunControl,
        ChangeAgentRunControl,
        ReadAgentWork,
        ReadAgentCleanup,
        ReadAgentSettlement,
        RequestAgentSettlement,
        RequestAgents,
        DecideAgentRequests,
        CancelAgentRequests,
        RevokeAgentRequests,
        ReadPersonalAgentSettings,
        RequestPersonalAgentSettings,
        EditPersonalAgentPolicy,
        EditPersonalAgentModel,
        PreparePersonalAgentWorkspace,
        ReadConnections,
        ContributeResources,
        RevokeConnections,
        VerifyConnections,
        ResumeConnections,
        ReadInbox,
        DecideInbox,
    ]
}

fn native_digest() -> String {
    blake3::hash(b"rinx-native-hagency-workspace-v1")
        .to_hex()
        .to_string()
}

struct Inner {
    epoch: u64,
    instance: u64,
    retired: AtomicBool,
    init_lock: tokio::sync::Mutex<()>,
    manager: Mutex<Option<Arc<ManagementClient>>>,
}

impl Inner {
    fn retire(&self) {
        self.retired.store(true, Ordering::Release);
        if let Ok(mut guard) = self.manager.lock()
            && let Some(manager) = guard.take()
        {
            manager.retire();
        }
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.retire();
    }
}

/// Account-scoped handle shared across async workspace requests.
#[derive(Clone)]
pub struct WorkspaceClient(Arc<Inner>);

impl WorkspaceClient {
    pub fn open() -> Result<Self, String> {
        let _account = crate::sliding_sync::current_user_id().ok_or("matrix_sign_in_required")?;
        let inner = Arc::new(Inner {
            epoch: crate::account_session::epoch(),
            instance: INSTANCE_SEQ.fetch_add(1, Ordering::Relaxed),
            retired: AtomicBool::new(false),
            init_lock: tokio::sync::Mutex::new(()),
            manager: Mutex::new(None),
        });
        if let Ok(mut active) = ACTIVE_CLIENTS.lock() {
            active.retain(|c| !c.retired.load(Ordering::Acquire));
            active.push(inner.clone());
        }
        Ok(Self(inner))
    }

    pub fn retire(&self) {
        self.0.retire();
    }

    fn check(&self) -> Result<String, String> {
        if self.0.retired.load(Ordering::Acquire)
            || self.0.epoch != crate::account_session::epoch()
            || crate::sliding_sync::account_changing()
            || crate::sliding_sync::token_expired()
            || crate::logout::logout_state_machine::is_logout_in_progress()
            || crate::account_session::is_closing()
        {
            return Err("management_scope_changed".into());
        }
        crate::sliding_sync::current_user_id()
            .map(|id| id.to_string())
            .ok_or_else(|| "matrix_sign_in_required".to_owned())
    }

    async fn manager(&self) -> Result<Arc<ManagementClient>, String> {
        self.check()?;
        let _guard = self.0.init_lock.lock().await;
        self.check()?;
        if let Ok(mut cached) = self.0.manager.lock() {
            if cached.as_ref().is_some_and(|m| m.is_retired()) {
                cached.take();
            }
            if let Some(m) = cached.clone() {
                return Ok(m);
            }
        }
        let service = crate::hagency::backend::Service::for_current()?;
        let manager = service
            .management(ManagementPackage {
                digest: native_digest(),
                instance: self.0.instance,
                account_epoch: self.0.epoch.saturating_add(1),
                permissions: native_permissions(),
            })
            .await?;
        if let Err(err) = self.check() {
            manager.retire();
            return Err(err);
        }
        if let Ok(mut cached) = self.0.manager.lock() {
            if let Some(old) = cached.replace(manager.clone()) {
                old.retire();
            }
        }
        Ok(manager)
    }

    /// Spawn a typed async workspace request and notify Makepad UI on completion.
    pub fn send(&self, request_id: u64, req: WorkspaceRequest, tx: Sender<WorkspaceReply>) {
        let client = self.clone();
        crate::sliding_sync::spawn_async_task(async move {
            let outcome = client.execute(req).await;
            let _ = tx.send(WorkspaceReply { request_id, outcome });
            SignalToUI::set_ui_signal();
        });
    }

    async fn execute(&self, req: WorkspaceRequest) -> Result<WorkspaceData, String> {
        if req.requires_computer() && PHONE {
            return Err("pool_needs_computer".into());
        }
        let account = self.check()?;
        let m = self.manager().await?;
        let data = match req {
            WorkspaceRequest::Bootstrap => {
                let raw_session = m
                    .central(ManagementCommand::Session {})
                    .await
                    .map_err(|e| e.code)?;
                let mut session: SessionInfo =
                    serde_json::from_value(raw_session).unwrap_or_default();
                if session.account.is_empty() {
                    session.account = account;
                }
                let saved = m
                    .saved_commands()
                    .await
                    .unwrap_or_default()
                    .into_iter()
                    .map(|i| SavedCommandItem {
                        command_id: i.command_id,
                    })
                    .collect();
                WorkspaceData::Bootstrap { session, saved }
            }
            WorkspaceRequest::LoadSavedCommands => {
                let saved = m
                    .saved_commands()
                    .await
                    .map_err(|e| e.code)?
                    .into_iter()
                    .map(|i| SavedCommandItem {
                        command_id: i.command_id,
                    })
                    .collect();
                WorkspaceData::SavedCommands(saved)
            }
            WorkspaceRequest::RetrySavedCommand { command_id } => {
                let _ = m.retry_saved_command(command_id).await.map_err(|e| e.code)?;
                let saved = m
                    .saved_commands()
                    .await
                    .unwrap_or_default()
                    .into_iter()
                    .map(|i| SavedCommandItem {
                        command_id: i.command_id,
                    })
                    .collect();
                WorkspaceData::SavedCommands(saved)
            }
            WorkspaceRequest::AcknowledgeSavedCommand { command_id } => {
                m.acknowledge_command(command_id)
                    .await
                    .map_err(|e| e.code)?;
                let saved = m
                    .saved_commands()
                    .await
                    .unwrap_or_default()
                    .into_iter()
                    .map(|i| SavedCommandItem {
                        command_id: i.command_id,
                    })
                    .collect();
                WorkspaceData::SavedCommands(saved)
            }
            WorkspaceRequest::LoadPools { after, capability } => {
                let raw = m
                    .central(ManagementCommand::Pools { after, capability })
                    .await
                    .map_err(|e| e.code)?;
                let items = parse_items::<PoolSummary>(&raw, "items")?;
                let next_after = raw["nextAfter"].as_str().map(str::to_owned);
                WorkspaceData::Pools { items, next_after }
            }
            WorkspaceRequest::LoadMyAgents => {
                let pool_raw = m
                    .central(ManagementCommand::PoolAgents {
                        after: None,
                        pool_id: None,
                        needs_my_action: false,
                    })
                    .await
                    .map_err(|e| e.code)?;
                let pool_agents = parse_items::<PoolAgentItem>(&pool_raw, "items")?;
                let personal_raw = m
                    .personal_agents(PersonalAgentQuery {
                        after: None,
                        limit: Some(16),
                    })
                    .await
                    .unwrap_or_else(|_| Value::Null);
                let personal_agents = parse_items::<PersonalAgentItem>(&personal_raw, "agents")
                    .or_else(|_| parse_items::<PersonalAgentItem>(&personal_raw, "items"))
                    .unwrap_or_default();
                WorkspaceData::MyAgents {
                    personal: personal_agents,
                    pooled: pool_agents,
                }
            }
            WorkspaceRequest::LoadPoolAgentDetail { id } => {
                let raw = m
                    .central(ManagementCommand::PoolAgent { id: id.clone() })
                    .await
                    .map_err(|e| e.code)?;
                let req_val = raw.get("request").unwrap_or(&raw).clone();
                let item: PoolAgentItem = serde_json::from_value(req_val)
                    .map_err(|_| "invalid_pool_agent_response".to_owned())?;
                let status = m.agent_status(id.clone()).await.ok();
                let budget = m
                    .agent_budget(id.clone())
                    .await
                    .ok()
                    .and_then(|v| serde_json::from_value(v.get("budget").unwrap_or(&v).clone()).ok());
                let topups = m
                    .central(ManagementCommand::AgentTopUps {
                        id: id.clone(),
                        after: None,
                        limit: Some(16),
                    })
                    .await
                    .ok()
                    .and_then(|v| parse_items::<AgentTopUpItem>(&v, "items").ok())
                    .unwrap_or_default();
                let work = m
                    .central(ManagementCommand::AgentWork {
                        id,
                        after: None,
                        limit: Some(16),
                    })
                    .await
                    .ok()
                    .and_then(|v| parse_items::<AgentWorkItem>(&v, "items").ok())
                    .unwrap_or_default();
                WorkspaceData::PoolAgentDetail {
                    item: Box::new(item),
                    status: status.map(Box::new),
                    budget,
                    topups,
                    work,
                }
            }
            WorkspaceRequest::SubmitPoolApply {
                pool_id,
                expected_pool_revision,
                expected_grant_revision,
                name,
                capability,
                description,
                requested_tokens,
                renewal_mode,
            } => {
                let room_cmd = uuid::Uuid::new_v4().to_string();
                let room_reply = m
                    .pool_agent_room(room_cmd, name.clone())
                    .await
                    .map_err(|e| e.code)?;
                let room_id = room_reply
                    .creation
                    .room_id
                    .ok_or_else(|| "pool_agent_room_pending".to_owned())?;
                let input = PoolAgentInput {
                    room_id,
                    expected_pool_revision,
                    expected_grant_revision,
                    definition: ::hagency::native_owner::AgentDefinition {
                        name,
                        capability,
                        description,
                        tool_mode: "none".into(),
                    },
                    requested_tokens,
                    renewal_mode,
                };
                input.validate().map_err(|e| e.code)?;
                let cmd_id = uuid::Uuid::new_v4().to_string();
                let raw = m
                    .central(ManagementCommand::PoolAgentRequest {
                        command_id: cmd_id,
                        pool_id,
                        request: input,
                    })
                    .await
                    .map_err(|e| e.code)?;
                let req_val = raw.get("request").unwrap_or(&raw).clone();
                let item: PoolAgentItem = serde_json::from_value(req_val)
                    .map_err(|_| "invalid_pool_agent_response".to_owned())?;
                WorkspaceData::PoolAgentSubmitted(Box::new(item))
            }
            WorkspaceRequest::DecidePoolAgent {
                request_id,
                expected_revision,
                approve,
            } => {
                let command_id = uuid::Uuid::new_v4().to_string();
                let _ = m
                    .central(ManagementCommand::PoolAgentDecide {
                        command_id,
                        request_id,
                        expected_revision,
                        approve,
                    })
                    .await
                    .map_err(|e| e.code)?;
                WorkspaceData::ActionApplied(if approve {
                    "Request approved."
                } else {
                    "Request rejected."
                })
            }
            WorkspaceRequest::StopPoolAgent {
                request_id,
                expected_revision,
            } => {
                let command_id = uuid::Uuid::new_v4().to_string();
                let _ = m
                    .central(ManagementCommand::PoolAgentStop {
                        command_id,
                        request_id,
                        expected_revision,
                    })
                    .await
                    .map_err(|e| e.code)?;
                WorkspaceData::ActionApplied("Pool agent stopped.")
            }
            WorkspaceRequest::RenewPoolAgent {
                request_id,
                expected_revision,
                expected_period_key,
            } => {
                let command_id = uuid::Uuid::new_v4().to_string();
                let _ = m
                    .central(ManagementCommand::PoolAgentRenew {
                        command_id,
                        request_id,
                        expected_revision,
                        expected_period_key,
                    })
                    .await
                    .map_err(|e| e.code)?;
                WorkspaceData::ActionApplied("Pool agent renewed for next period.")
            }
            WorkspaceRequest::ReallocatePoolAgent {
                request_id,
                expected_revision,
                expected_grant_revision,
                renewal_mode,
            } => {
                let command_id = uuid::Uuid::new_v4().to_string();
                let _ = m
                    .central(ManagementCommand::PoolAgentReallocate {
                        command_id,
                        request_id,
                        expected_revision,
                        expected_grant_revision,
                        renewal_mode,
                    })
                    .await
                    .map_err(|e| e.code)?;
                WorkspaceData::ActionApplied("Pool agent reallocation updated.")
            }
            WorkspaceRequest::RequestTopUp {
                request_id,
                expected_request_revision,
                expected_assignment_generation,
                expected_budget_revision,
                expected_budget_digest,
                add_tokens,
                purpose,
                owner_funded,
            } => {
                let command_id = uuid::Uuid::new_v4().to_string();
                let _ = m
                    .central(ManagementCommand::AgentTopUpRequest {
                        approve_immediately: owner_funded,
                        owner_funded,
                        command_id,
                        request_id,
                        expected_request_revision,
                        expected_assignment_generation,
                        expected_budget_revision,
                        expected_budget_digest,
                        add_tokens,
                        purpose,
                    })
                    .await
                    .map_err(|e| e.code)?;
                WorkspaceData::ActionApplied("Top-up submitted.")
            }
            WorkspaceRequest::DecideTopUp {
                top_up_id,
                expected_revision,
                expected_authority_revision,
                approve,
            } => {
                let command_id = uuid::Uuid::new_v4().to_string();
                let _ = m
                    .central(ManagementCommand::AgentTopUpDecide {
                        command_id,
                        top_up_id,
                        expected_revision,
                        expected_authority_revision,
                        approve,
                    })
                    .await
                    .map_err(|e| e.code)?;
                WorkspaceData::ActionApplied(if approve {
                    "Top-up approved."
                } else {
                    "Top-up rejected."
                })
            }
            WorkspaceRequest::CancelTopUp {
                top_up_id,
                expected_revision,
            } => {
                let command_id = uuid::Uuid::new_v4().to_string();
                let _ = m
                    .central(ManagementCommand::AgentTopUpCancel {
                        command_id,
                        top_up_id,
                        expected_revision,
                    })
                    .await
                    .map_err(|e| e.code)?;
                WorkspaceData::ActionApplied("Top-up cancelled.")
            }
            WorkspaceRequest::LoadApprovals => {
                let shared_raw = Box::pin(
                    crate::hagency::backend::Service::for_current()?.shared_permissions_with(
                        m.clone(),
                        ManagementCommand::SharedApprovals {
                            room_id: None,
                            execution_thread: None,
                            room_allowance_after: None,
                        },
                    ),
                )
                .await
                .unwrap_or(Value::Null);
                let shared = shared_raw
                    .get("approvals")
                    .and_then(Value::as_array)
                    .map(|rows| {
                        rows.iter()
                            .filter_map(SharedApprovalItem::from_raw)
                            .collect()
                    })
                    .unwrap_or_default();
                WorkspaceData::Approvals { shared }
            }
            WorkspaceRequest::DecideSharedApproval {
                id,
                digest,
                decision,
            } => {
                let _ = Box::pin(
                    crate::hagency::backend::Service::for_current()?.shared_permissions_with(
                        m.clone(),
                        ManagementCommand::SharedApprovalDecide {
                            id,
                            digest,
                            decision,
                        },
                    ),
                )
                .await?;
                WorkspaceData::ActionApplied("Approval decision recorded.")
            }
            WorkspaceRequest::LoadAccounts => {
                let raw = m
                    .account_inventory(AccountInventoryQuery {
                        id: None,
                        after: None,
                    })
                    .await
                    .map_err(|e| e.code)?;
                let inventory = raw
                    .without_retired_folders()
                    .ok_or_else(|| "account_inventory_unavailable".to_owned())?;
                WorkspaceData::Accounts(inventory)
            }
            WorkspaceRequest::LoadAccountModels {
                account_id,
                expected_revision,
                runtime,
            } => {
                let raw = m
                    .account_models(AccountModelQuery {
                        account_id: account_id.clone(),
                        expected_revision: expected_revision.clone(),
                    })
                    .await
                    .map_err(|e| e.code)?;
                let catalog =
                    AccountModelsCatalog::from_raw(account_id, expected_revision, runtime, &raw);
                WorkspaceData::AccountModels(catalog)
            }
            WorkspaceRequest::PlanPoolDelete {
                resource_id,
                name,
                framework,
            } => {
                let plan =
                    plan_pool_delete(&m, &account, resource_id, name, framework).await?;
                WorkspaceData::PoolDeletePlan(Box::new(plan))
            }
            WorkspaceRequest::StepPoolDelete {
                resource_id,
                name,
                framework,
                wait_attempts,
            } => {
                let outcome =
                    step_pool_delete(&m, &account, resource_id, name, framework, wait_attempts)
                        .await?;
                WorkspaceData::PoolDeleteStep(outcome)
            }
            WorkspaceRequest::LoadOwnerPools { after } => {
                let page = m
                    .resources(ResourceQuery {
                        after: after.unwrap_or_default(),
                        ..Default::default()
                    })
                    .await
                    .map_err(|e| e.code)?;
                let connections_raw = m
                    .central(ManagementCommand::Connections { after: None })
                    .await
                    .unwrap_or(Value::Null);
                let connections = parse_items::<ConnectionItem>(&connections_raw, "items")
                    .unwrap_or_default();
                let requests_raw = m
                    .central(ManagementCommand::PoolAgents {
                        after: None,
                        pool_id: None,
                        needs_my_action: true,
                    })
                    .await
                    .unwrap_or(Value::Null);
                let pending_requests =
                    parse_items::<PoolAgentItem>(&requests_raw, "items").unwrap_or_default();
                WorkspaceData::OwnerPools {
                    page,
                    connections,
                    pending_requests,
                }
            }
            WorkspaceRequest::LoadResourceDetail { id } => {
                let detail = m
                    .resource_detail(ResourceDetailQuery { id: id.clone() })
                    .await
                    .map_err(|e| e.code)?;
                let alerts = m
                    .resource_alerts(ResourceAlertQuery {
                        resource_id: id.clone(),
                        after: String::new(),
                        status: None,
                    })
                    .await
                    .ok();
                let stopped = m
                    .stopped_tasks(StoppedListQuery {
                        resource_id: id.clone(),
                        workspace_id: String::new(),
                        after: String::new(),
                    })
                    .await
                    .ok();
                let workspaces = m
                    .resource_workspaces(WorkspaceListQuery {
                        resource_id: id.clone(),
                        after: String::new(),
                    })
                    .await
                    .ok();
                let tool_approvals = m
                    .tool_approvals(ToolApprovalQuery {
                        resource_id: id.clone(),
                        engagement_id: String::new(),
                        after: String::new(),
                    })
                    .await
                    .ok();
                let connections_raw = m
                    .central(ManagementCommand::Connections { after: None })
                    .await
                    .unwrap_or(Value::Null);
                let connection = parse_items::<ConnectionItem>(&connections_raw, "items")
                    .unwrap_or_default()
                    .into_iter()
                    .find(|c| c.resource_id == id);
                WorkspaceData::ResourceDetail {
                    detail: Box::new(detail),
                    connection,
                    alerts,
                    stopped,
                    workspaces,
                    tool_approvals,
                }
            }
            WorkspaceRequest::RenameResource {
                resource_id,
                expected_name_revision,
                name,
            } => {
                let input = RenameResource {
                    command_id: uuid::Uuid::new_v4().to_string(),
                    resource_id,
                    expected_name_revision,
                    name,
                    avatar: None,
                };
                input.validate().map_err(|e| e.to_string())?;
                let _ = m.rename_resource(input).await.map_err(|e| e.code)?;
                WorkspaceData::ActionApplied("Pool name saved.")
            }
            WorkspaceRequest::PublishResource {
                resource_id,
                expected_revision,
                published,
            } => {
                let _ = m
                    .publish_resource(PublishResource {
                        command_id: uuid::Uuid::new_v4().to_string(),
                        resource_id,
                        expected_revision,
                        published,
                    })
                    .await
                    .map_err(|e| e.code)?;
                WorkspaceData::ActionApplied(if published {
                    "Resource published."
                } else {
                    "Resource unpublished."
                })
            }
            WorkspaceRequest::OfferConnection {
                resource_id,
                expected_revision,
                label,
                coordinator_mxid,
            } => {
                let _ = m
                    .central(ManagementCommand::Contribute {
                        publication_first: true,
                        command_id: uuid::Uuid::new_v4().to_string(),
                        resource_id,
                        expected_revision,
                        label,
                        coordinator_mxid,
                    })
                    .await
                    .map_err(|e| e.code)?;
                WorkspaceData::ActionApplied("Resource connection submitted.")
            }
            WorkspaceRequest::TriageAlert {
                resource_id,
                alert_id,
                expected_revision,
                to,
                note,
            } => {
                let _ = m
                    .triage_resource_alert(TriageResourceAlert {
                        command_id: uuid::Uuid::new_v4().to_string(),
                        resource_id,
                        id: alert_id,
                        expected_revision,
                        to,
                        note,
                    })
                    .await
                    .map_err(|e| e.code)?;
                WorkspaceData::ActionApplied("Alert updated.")
            }
            WorkspaceRequest::ClearWorkspaceDirty {
                resource_id,
                workspace_id,
                expected_revision,
            } => {
                let _ = m
                    .clear_workspace_dirty(ClearWorkspaceDirty {
                        command_id: uuid::Uuid::new_v4().to_string(),
                        resource_id,
                        workspace_id,
                        expected_revision,
                    })
                    .await
                    .map_err(|e| e.code)?;
                WorkspaceData::ActionApplied("Workspace cleared.")
            }
            WorkspaceRequest::LoadOwnerRequests => {
                let raw = m
                    .central(ManagementCommand::PoolAgents {
                        after: None,
                        pool_id: None,
                        needs_my_action: false,
                    })
                    .await
                    .map_err(|e| e.code)?;
                let items = parse_items::<PoolAgentItem>(&raw, "items")?;
                WorkspaceData::OwnerRequests { items }
            }
            WorkspaceRequest::RevokeToolGrant {
                resource_id,
                engagement_id,
                grant_id,
                expected_revision,
            } => {
                let _ = m
                    .revoke_tool_grant(RevokeToolGrant {
                        command_id: uuid::Uuid::new_v4().to_string(),
                        resource_id,
                        engagement_id,
                        grant_id,
                        expected_revision,
                    })
                    .await
                    .map_err(|e| e.code)?;
                WorkspaceData::ActionApplied("Tool grant revoked.")
            }
            WorkspaceRequest::RetireApprovalBinding {
                resource_id,
                engagement_id,
                expected_revision,
            } => {
                let _ = m
                    .retire_resource_approval_binding(RetireResourceApprovalBinding {
                        command_id: uuid::Uuid::new_v4().to_string(),
                        resource_id,
                        engagement_id,
                        expected_revision,
                    })
                    .await
                    .map_err(|e| e.code)?;
                WorkspaceData::ActionApplied("Approval binding retired.")
            }
            WorkspaceRequest::LoadAdminAdmission {
                after,
                needs_my_action,
            } => {
                let raw = m
                    .central(ManagementCommand::Inbox {
                        after,
                        needs_my_action,
                        include_projects: false,
                        include_allocations: false,
                    })
                    .await
                    .map_err(|e| e.code)?;
                let items = raw
                    .get("items")
                    .and_then(Value::as_array)
                    .map(|rows| {
                        rows.iter()
                            .filter_map(AdmissionInboxItem::from_raw)
                            .collect()
                    })
                    .unwrap_or_default();
                let next_after = raw["nextAfter"].as_str().map(str::to_owned);
                WorkspaceData::AdminAdmission { items, next_after }
            }
            WorkspaceRequest::DecideAdminAdmission {
                request_id,
                expected_revision,
                approve,
            } => {
                let _ = m
                    .central(ManagementCommand::Decide {
                        command_id: uuid::Uuid::new_v4().to_string(),
                        request_id,
                        expected_revision,
                        approve,
                    })
                    .await
                    .map_err(|e| e.code)?;
                WorkspaceData::ActionApplied(if approve {
                    "Resource admitted."
                } else {
                    "Resource admission rejected."
                })
            }
            WorkspaceRequest::LoadAdminConnections { after } => {
                let raw = m
                    .central(ManagementCommand::Connections { after })
                    .await
                    .map_err(|e| e.code)?;
                let items = parse_items::<ConnectionItem>(&raw, "items")?;
                let next_after = raw["nextAfter"].as_str().map(str::to_owned);
                WorkspaceData::AdminConnections { items, next_after }
            }
            WorkspaceRequest::LoadAdminConnectionDetail { id } => {
                let raw = m
                    .central(ManagementCommand::Connection { id: id.clone() })
                    .await
                    .map_err(|e| e.code)?;
                let conn_val = raw.get("contribution").unwrap_or(&raw).clone();
                let connection: ConnectionItem = serde_json::from_value(conn_val)
                    .map_err(|_| "invalid_connection_response".to_owned())?;
                let history = m
                    .central(ManagementCommand::ConnectionHistory { id, after: None })
                    .await
                    .ok()
                    .and_then(|v| v.get("items").and_then(Value::as_array).cloned())
                    .unwrap_or_default();
                WorkspaceData::AdminConnectionDetail {
                    connection,
                    history,
                }
            }
            WorkspaceRequest::ConnectionAction {
                contribution_id,
                expected_revision,
                resource_id,
                resource_revision,
                kind,
            } => {
                let command_id = uuid::Uuid::new_v4().to_string();
                let cmd = match kind {
                    ConnectionActionKind::Verify => ManagementCommand::Verify {
                        command_id,
                        contribution_id,
                        expected_revision,
                        resource_id,
                        resource_revision,
                    },
                    ConnectionActionKind::Resume => ManagementCommand::Resume {
                        command_id,
                        contribution_id,
                        expected_revision,
                        resource_id,
                        resource_revision,
                    },
                    ConnectionActionKind::Revoke => ManagementCommand::Revoke {
                        command_id,
                        contribution_id,
                        expected_revision,
                    },
                };
                let _ = m.central(cmd).await.map_err(|e| e.code)?;
                WorkspaceData::ActionApplied(match kind {
                    ConnectionActionKind::Verify => "Connection verified.",
                    ConnectionActionKind::Resume => "Connection resumed.",
                    ConnectionActionKind::Revoke => "Connection revoked.",
                })
            }
        };
        self.check()?;
        Ok(data)
    }
}

fn parse_items<T: for<'de> serde::Deserialize<'de>>(raw: &Value, key: &str) -> Result<Vec<T>, String> {
    let Some(array) = raw.get(key).and_then(Value::as_array) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(array.len());
    for entry in array {
        if let Ok(item) = serde_json::from_value::<T>(entry.clone()) {
            out.push(item);
        }
    }
    Ok(out)
}

const MAX_DELETE_PAGES: usize = 64;
const MAX_DELETE_ITEMS: usize = 2_000;

async fn collect_connections(m: &ManagementClient) -> Result<Vec<ConnectionItem>, String> {
    let mut all = Vec::new();
    let mut after: Option<String> = None;
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..MAX_DELETE_PAGES {
        let raw = m
            .central(ManagementCommand::Connections {
                after: after.clone(),
            })
            .await
            .map_err(|e| e.code)?;
        all.extend(parse_items::<ConnectionItem>(&raw, "items")?);
        if all.len() > MAX_DELETE_ITEMS {
            return Err("pool_delete_too_many_items".into());
        }
        let Some(next) = raw.get("nextAfter").and_then(Value::as_str).map(str::to_owned) else {
            return Ok(all);
        };
        if !seen.insert(next.clone()) {
            return Err("pool_delete_cursor_loop".into());
        }
        after = Some(next);
    }
    Err("pool_delete_too_many_items".into())
}

async fn collect_pool_agents(
    m: &ManagementClient,
    pool_id: &str,
) -> Result<Vec<PoolAgentItem>, String> {
    let mut all = Vec::new();
    let mut after: Option<String> = None;
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..MAX_DELETE_PAGES {
        let raw = m
            .central(ManagementCommand::PoolAgents {
                after: after.clone(),
                pool_id: Some(pool_id.to_owned()),
                needs_my_action: false,
            })
            .await
            .map_err(|e| e.code)?;
        all.extend(parse_items::<PoolAgentItem>(&raw, "items")?);
        if all.len() > MAX_DELETE_ITEMS {
            return Err("pool_delete_too_many_items".into());
        }
        let Some(next) = raw.get("nextAfter").and_then(Value::as_str).map(str::to_owned) else {
            return Ok(all);
        };
        if !seen.insert(next.clone()) {
            return Err("pool_delete_cursor_loop".into());
        }
        after = Some(next);
    }
    Err("pool_delete_too_many_items".into())
}

async fn plan_pool_delete(
    m: &ManagementClient,
    account: &str,
    resource_id: String,
    name: String,
    framework: String,
) -> Result<PoolDeletePlan, String> {
    let connections = collect_connections(m).await?;
    let mut all_cids = Vec::new();
    let mut open_connections = Vec::new();
    for c in connections {
        if c.resource_id == resource_id && c.owner_mxid == account {
            all_cids.push(c.id.clone());
            if matches!(c.state.as_str(), "pending_admission" | "admitted") {
                open_connections.push(c);
            }
        }
    }
    let mut active_agents = Vec::new();
    let mut waiting_requests = Vec::new();
    for cid in &all_cids {
        for q in collect_pool_agents(m, cid).await? {
            if q.pool_id != *cid || q.resource_owner_mxid != account {
                continue;
            }
            let asked = matches!(q.state.as_str(), "pending_approval" | "expired");
            if asked && (q.can_decide || q.can_stop_supply) {
                waiting_requests.push(q);
            } else if !asked && q.can_stop_supply {
                active_agents.push(q);
            }
        }
    }
    let (template_count, first_template, templates_readable) =
        match m.resource_templates(resource_id.clone(), None).await {
            Ok(page) => {
                let first = page
                    .items
                    .first()
                    .map(|t| (t.id.clone(), page.revision.clone()));
                (page.items.len(), first, true)
            }
            Err(_) => (0, None, false),
        };
    let catalog = m
        .web_catalog(WebCatalogQuery {
            resource_id: resource_id.clone(),
            after: None,
        })
        .await
        .ok();
    let can_retire = catalog.as_ref().is_some_and(|c| c.can_retire);
    let retire_blocked_reason = catalog
        .as_ref()
        .and_then(|c| c.retire_blocked_reason.clone());
    let catalog_revision = catalog.map(|c| c.revision);

    Ok(PoolDeletePlan {
        resource_id,
        name,
        framework,
        active_agents,
        waiting_requests,
        template_count,
        first_template,
        templates_readable,
        open_connections,
        can_retire,
        retire_blocked_reason,
        catalog_revision,
    })
}

fn is_pool_already_gone(code: &str) -> bool {
    matches!(
        code,
        "management_not_found" | "management_resource_not_found" | "not_found"
    )
}

/// Runs ONE idempotent round of guided pool deletion.
/// Unlike the retired Splash implementation:
/// - Only acknowledges a saved command after confirmed success (never on
///   `management_outcome_unknown` / transient error), preserving recovery.
/// - Bounds waiting polls to `MAX_POOL_DELETE_WAIT_ATTEMPTS` instead of
///   polling indefinitely forever.
async fn step_pool_delete(
    m: &ManagementClient,
    account: &str,
    resource_id: String,
    name: String,
    framework: String,
    wait_attempts: u8,
) -> Result<PoolDeleteStepOutcome, String> {
    let plan = plan_pool_delete(m, account, resource_id.clone(), name, framework).await?;

    // 1. Stop one active Agent using the pool.
    if let Some(agent) = plan.active_agents.first() {
        let cmd_id = uuid::Uuid::new_v4().to_string();
        m.central(ManagementCommand::PoolAgentStop {
            command_id: cmd_id.clone(),
            request_id: agent.id.clone(),
            expected_revision: agent.revision,
        })
        .await
        .map_err(|e| e.code)?;
        let _ = m.acknowledge_command(cmd_id).await;
        return Ok(PoolDeleteStepOutcome::Continue {
            step: PoolDeleteStepKey::Agents,
        });
    }

    // 2. Decline one waiting request.
    if let Some(req) = plan.waiting_requests.first() {
        let cmd_id = uuid::Uuid::new_v4().to_string();
        let cmd = if req.can_decide {
            ManagementCommand::PoolAgentDecide {
                command_id: cmd_id.clone(),
                request_id: req.id.clone(),
                expected_revision: req.revision,
                approve: false,
            }
        } else {
            ManagementCommand::PoolAgentStop {
                command_id: cmd_id.clone(),
                request_id: req.id.clone(),
                expected_revision: req.revision,
            }
        };
        m.central(cmd).await.map_err(|e| e.code)?;
        let _ = m.acknowledge_command(cmd_id).await;
        return Ok(PoolDeleteStepOutcome::Continue {
            step: PoolDeleteStepKey::Requests,
        });
    }

    // 3. Remove one Agent template attached to this pool.
    if let Some((tpl_id, tpl_rev)) = plan.first_template.as_ref() {
        let prepared = m
            .prepare_template_delete(TemplateDeleteInput {
                resource_id: resource_id.clone(),
                id: tpl_id.clone(),
                expected_revision: tpl_rev.clone(),
            })
            .await
            .map_err(|e| e.code)?;
        if let Some(refused) = prepared.error {
            let _ = m.acknowledge_command(prepared.command_id).await;
            return Err(refused);
        }
        m.apply_saved_template(prepared.command_id.clone())
            .await
            .map_err(|e| e.code)?;
        let _ = m.acknowledge_command(prepared.command_id).await;
        return Ok(PoolDeleteStepOutcome::Continue {
            step: PoolDeleteStepKey::Templates,
        });
    }

    // 4. Disconnect one open server connection.
    if let Some(conn) = plan.open_connections.first() {
        let cmd_id = uuid::Uuid::new_v4().to_string();
        m.central(ManagementCommand::Revoke {
            command_id: cmd_id.clone(),
            contribution_id: conn.id.clone(),
            expected_revision: conn.revision,
        })
        .await
        .map_err(|e| e.code)?;
        let _ = m.acknowledge_command(cmd_id).await;
        return Ok(PoolDeleteStepOutcome::Continue {
            step: PoolDeleteStepKey::Server,
        });
    }

    // 5. Check whether the local daemon & server have finished settling.
    let catalog = match m
        .web_catalog(WebCatalogQuery {
            resource_id: resource_id.clone(),
            after: None,
        })
        .await
    {
        Ok(view) => view,
        Err(err) if is_pool_already_gone(&err.code) => {
            return Ok(PoolDeleteStepOutcome::Deleted);
        }
        Err(err) => return Err(err.code),
    };

    if !catalog.can_retire {
        let reason = catalog.retire_blocked_reason.clone();
        if reason.as_deref() == Some("agent_templates_exist") && !plan.templates_readable {
            return Err("agent_templates_unreadable".into());
        }
        if wait_attempts >= MAX_POOL_DELETE_WAIT_ATTEMPTS {
            return Err(reason.unwrap_or_else(|| "pool_delete_wait_timed_out".into()));
        }
        return Ok(PoolDeleteStepOutcome::Waiting { reason });
    }

    // 6. Retire / delete the pool.
    let prepared = match m
        .prepare_web_catalog(WebCatalogPrepare {
            resource_id,
            expected_revision: catalog.revision,
            change: WebCatalogChange::Retire {},
        })
        .await
    {
        Ok(p) => p,
        Err(err) if is_pool_already_gone(&err.code) => {
            return Ok(PoolDeleteStepOutcome::Deleted);
        }
        Err(err) => return Err(err.code),
    };
    if let Some(refused) = prepared.error {
        let _ = m.acknowledge_command(prepared.command_id).await;
        return Err(refused);
    }
    let applied = match m.apply_saved_web_catalog(prepared.command_id.clone()).await {
        Ok(res) => res,
        Err(err) if is_pool_already_gone(&err.code) => {
            let _ = m.acknowledge_command(prepared.command_id).await;
            return Ok(PoolDeleteStepOutcome::Deleted);
        }
        Err(err) => {
            // Preserve saved command on unknown/transient failure for recovery.
            return Err(err.code);
        }
    };
    let _ = m.acknowledge_command(prepared.command_id).await;
    if applied.retired {
        Ok(PoolDeleteStepOutcome::Deleted)
    } else {
        Err("management_outcome_unknown".into())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PoolDeleteStepOutcome {
    Continue { step: PoolDeleteStepKey },
    Waiting { reason: Option<String> },
    Deleted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionActionKind {
    Verify,
    Resume,
    Revoke,
}

#[derive(Clone, Debug)]
pub enum WorkspaceRequest {
    Bootstrap,
    LoadSavedCommands,
    RetrySavedCommand { command_id: String },
    AcknowledgeSavedCommand { command_id: String },
    LoadPools { after: Option<String>, capability: Option<String> },
    LoadMyAgents,
    LoadPoolAgentDetail { id: String },
    SubmitPoolApply {
        pool_id: String,
        expected_pool_revision: i64,
        expected_grant_revision: i64,
        name: String,
        capability: String,
        description: String,
        requested_tokens: i64,
        renewal_mode: Option<RenewalMode>,
    },
    DecidePoolAgent {
        request_id: String,
        expected_revision: i64,
        approve: bool,
    },
    StopPoolAgent {
        request_id: String,
        expected_revision: i64,
    },
    RenewPoolAgent {
        request_id: String,
        expected_revision: i64,
        expected_period_key: String,
    },
    ReallocatePoolAgent {
        request_id: String,
        expected_revision: i64,
        expected_grant_revision: i64,
        renewal_mode: RenewalMode,
    },
    RequestTopUp {
        request_id: String,
        expected_request_revision: i64,
        expected_assignment_generation: i64,
        expected_budget_revision: i64,
        expected_budget_digest: String,
        add_tokens: i64,
        purpose: String,
        owner_funded: bool,
    },
    DecideTopUp {
        top_up_id: String,
        expected_revision: i64,
        expected_authority_revision: i64,
        approve: bool,
    },
    CancelTopUp {
        top_up_id: String,
        expected_revision: i64,
    },
    LoadApprovals,
    DecideSharedApproval {
        id: String,
        digest: String,
        decision: String,
    },
    LoadAccounts,
    LoadAccountModels {
        account_id: String,
        expected_revision: String,
        runtime: String,
    },
    PlanPoolDelete {
        resource_id: String,
        name: String,
        framework: String,
    },
    StepPoolDelete {
        resource_id: String,
        name: String,
        framework: String,
        wait_attempts: u8,
    },
    LoadOwnerPools { after: Option<String> },
    LoadResourceDetail { id: String },
    RenameResource {
        resource_id: String,
        expected_name_revision: u64,
        name: String,
    },
    PublishResource {
        resource_id: String,
        expected_revision: String,
        published: bool,
    },
    OfferConnection {
        resource_id: String,
        expected_revision: String,
        label: String,
        coordinator_mxid: String,
    },
    TriageAlert {
        resource_id: String,
        alert_id: String,
        expected_revision: String,
        to: String,
        note: Option<String>,
    },
    ClearWorkspaceDirty {
        resource_id: String,
        workspace_id: String,
        expected_revision: String,
    },
    LoadOwnerRequests,
    RevokeToolGrant {
        resource_id: String,
        engagement_id: String,
        grant_id: String,
        expected_revision: String,
    },
    RetireApprovalBinding {
        resource_id: String,
        engagement_id: String,
        expected_revision: String,
    },
    LoadAdminAdmission {
        after: Option<String>,
        needs_my_action: bool,
    },
    DecideAdminAdmission {
        request_id: String,
        expected_revision: i64,
        approve: bool,
    },
    LoadAdminConnections { after: Option<String> },
    LoadAdminConnectionDetail { id: String },
    ConnectionAction {
        contribution_id: String,
        expected_revision: i64,
        resource_id: String,
        resource_revision: String,
        kind: ConnectionActionKind,
    },
}

impl WorkspaceRequest {
    /// Pool creation, publication, and connection offers require a desktop computer.
    pub fn requires_computer(&self) -> bool {
        matches!(
            self,
            Self::PublishResource { .. } | Self::OfferConnection { .. }
        )
    }
}

pub struct WorkspaceReply {
    pub request_id: u64,
    pub outcome: Result<WorkspaceData, String>,
}

pub enum WorkspaceData {
    Bootstrap {
        session: SessionInfo,
        saved: Vec<SavedCommandItem>,
    },
    SavedCommands(Vec<SavedCommandItem>),
    Pools {
        items: Vec<PoolSummary>,
        next_after: Option<String>,
    },
    MyAgents {
        personal: Vec<PersonalAgentItem>,
        pooled: Vec<PoolAgentItem>,
    },
    PoolAgentDetail {
        item: Box<PoolAgentItem>,
        status: Option<Box<AgentStatus>>,
        budget: Option<AgentBudgetView>,
        topups: Vec<AgentTopUpItem>,
        work: Vec<AgentWorkItem>,
    },
    PoolAgentSubmitted(Box<PoolAgentItem>),
    Approvals {
        shared: Vec<SharedApprovalItem>,
    },
    Accounts(AccountInventory),
    AccountModels(AccountModelsCatalog),
    PoolDeletePlan(Box<PoolDeletePlan>),
    PoolDeleteStep(PoolDeleteStepOutcome),
    OwnerPools {
        page: ResourcePage,
        connections: Vec<ConnectionItem>,
        pending_requests: Vec<PoolAgentItem>,
    },
    ResourceDetail {
        detail: Box<ResourceDetail>,
        connection: Option<ConnectionItem>,
        alerts: Option<ResourceAlertPage>,
        stopped: Option<StoppedPage>,
        workspaces: Option<WorkspacePage>,
        tool_approvals: Option<ToolApprovalPage>,
    },
    OwnerRequests {
        items: Vec<PoolAgentItem>,
    },
    AdminAdmission {
        items: Vec<AdmissionInboxItem>,
        next_after: Option<String>,
    },
    AdminConnections {
        items: Vec<ConnectionItem>,
        next_after: Option<String>,
    },
    AdminConnectionDetail {
        connection: ConnectionItem,
        history: Vec<Value>,
    },
    ActionApplied(&'static str),
}
