//! Native B consumer. Saved demand requests never enter manual Start recovery.
use super::demand_io::{DemandAction, Status};
use super::*;

#[derive(Clone, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum SharedDemandProgress {
    Idle,
    Pending {
        demand_id: String,
    },
    Blocked {
        demand_id: String,
        reason: String,
    },
    Historical {
        demand_id: String,
        status: String,
    },
    Execution {
        demand_id: String,
        progress: SharedExecutionProgress,
    },
}
/// Advance this cursor even when the selected demand's independent operation
/// fails. It names an assignment, never a newly generated Start request.
pub struct SharedDemandPoll {
    pub next_after: Option<String>,
    pub outcome: Result<SharedDemandProgress, NativeError>,
}
pub struct SharedDemandResume {
    pub demand_id: String,
    pub outcome: Result<SharedDemandProgress, NativeError>,
}
/// A final central state releases this event's FIFO position; the
/// interrupted event is never started or replayed (ADR-193). `blocked` is
/// one: the state of a message's intake that ended without a block (the
/// Agent's budget queue ended it, or its reservation was fenced), which
/// never changes again.
/// A block of a retried event ends it here too: its saved decision
/// is the original start, which holds the queue (ADR-193 amendment).
fn ends_here(s: &Status) -> bool {
    matches!(s.state.as_str(), "expired" | "cancelled" | "head_changed" | "blocked")
        || matches!(s.state.as_str(), "budget_blocked" | "usage_unrepresentable")
            && s.retry.is_some()
}
/// The server blocked this message for its allowance before it made any start
/// of it: its status names no start, no binding and no retry. The server
/// makes no start of it after that, since its start route refuses a message
/// that no longer waits. A first start saved here before the Agent's budget
/// was applied is sent once more, unchanged (ADR 0016, rule 3).
#[cfg(feature = "shared-budget-execution")]
fn sends_saved_start(s: &Status) -> bool {
    s.state == "budget_blocked"
        && s.retry.is_none()
        && s.binding.is_none()
        && s.runtime_command_id.is_none()
}
fn enabled() -> Result<(), NativeError> {
    if cfg!(feature = "shared-intake") {
        Ok(())
    } else {
        Err(failure(409, "shared_intake_disabled"))
    }
}
async fn offer_proof(
    b: &Bound,
    r: &OwnerResourceRegistry,
    c: &SharedRuntimeCommand,
    s: &Status,
    observed: u64,
) -> Result<VerifiedSharedDemand, NativeError> {
    s.validate()?;
    if s.offer.assignment_id != c.assignment_id {
        return Err(invalid());
    }
    let enrollment = b.enrollment(r, c, true).await?;
    VerifiedSharedDemand::new(
        enrollment,
        s.offer.clone(),
        s.demand_digest.clone(),
        observed,
        b.scope
            .deadline
            .min(Instant::now() + Duration::from_secs(30)),
    )
    .map_err(store)
}
impl SharedExecutionTransport {
    #[cfg(all(test, feature = "shared-intake"))]
    pub(in crate::console::native) async fn poll_demand_fixture(
        &self,
        r: &OwnerResourceRegistry,
        after: Option<String>,
        launch: Option<super::super::managed_runtime::PreparedLaunch>,
    ) -> Result<SharedDemandPoll, NativeError> {
        self.poll_demand_with_launch(r, after, launch).await
    }

    pub async fn poll_demand(
        &self,
        r: &OwnerResourceRegistry,
        after: Option<String>,
    ) -> Result<SharedDemandPoll, NativeError> {
        self.poll_demand_with_launch(r, after, None).await
    }
    pub(super) async fn poll_demand_with_launch(
        &self,
        r: &OwnerResourceRegistry,
        after: Option<String>,
        launch: Option<super::super::managed_runtime::PreparedLaunch>,
    ) -> Result<SharedDemandPoll, NativeError> {
        let (reply, reoffers) = self.fetch_demand(after).await?;
        let outcome = match reply.value.demand {
            Some(s) => self.consume_demand(r, s, reply.observed, launch, reoffers).await,
            None => Ok(SharedDemandProgress::Idle),
        };
        Ok(SharedDemandPoll {
            next_after: reply.value.next_after,
            outcome,
        })
    }
    /// The next demand, and whether the poll opted in to retry v2's given
    /// back messages (`reoffers`).
    async fn fetch_demand(&self, after: Option<String>) -> Result<(Timed<demand_io::PollReply>, bool), NativeError> {
        enabled()?;
        let b = self.io.bound().await?;
        demand_io::require_pair(&b).await?;
        let (retries, reoffers) = demand_io::retry_protocol(&b).await?;
        let reply: Timed<demand_io::PollReply> = b
            .request(
                DemandAction::Poll {
                    after,
                    retries,
                    reoffers,
                }
                .into(),
                false,
            )
            .await?;
        if let Some(id) = &reply.value.next_after {
            super::super::key(id)?;
        }
        Ok((reply, reoffers))
    }

    pub(in crate::console::native) async fn discover_demand(&self, after: Option<String>) -> Result<(Option<String>, Option<(String,String)>), NativeError> {
        let reply = self.fetch_demand(after).await?.0.value;
        Ok((reply.next_after, reply.demand.map(|s| (s.offer.demand_id,s.demand_digest))))
    }

    /// Recover only an immutable original offer. No new demand/start identity is
    /// selected, even when the original POST or its reply was lost.
    pub async fn resume_next_demand(
        &self,
        r: &OwnerResourceRegistry,
        after: Option<String>,
    ) -> Result<Option<SharedDemandResume>, NativeError> {
        self.resume_saved_demand(r, after, false).await
    }
    /// The same recovery over demands not yet finished locally, which alone
    /// can hold an Agent's FIFO position.
    pub async fn resume_next_unfinished_demand(
        &self,
        r: &OwnerResourceRegistry,
        after: Option<String>,
    ) -> Result<Option<SharedDemandResume>, NativeError> {
        self.resume_saved_demand(r, after, true).await
    }
    async fn resume_saved_demand(
        &self,
        r: &OwnerResourceRegistry,
        after: Option<String>,
        unfinished: bool,
    ) -> Result<Option<SharedDemandResume>, NativeError> {
        enabled()?;
        let b = self.io.bound().await?;
        let (profile, device) = (b.scope.profile.clone(), b.scope.device.device_id().to_owned());
        let saved = if unfinished {
            r.next_unfinished_shared_demand(profile, device, after).await
        } else {
            r.next_shared_demand(profile, device, after).await
        };
        let Some(saved) = saved.map_err(store)? else {
            return Ok(None);
        };
        let id = saved.intent().offer().demand_id.clone();
        let expected = saved.intent().offer().digest().map_err(store)?;
        let outcome = self.consume_demand_ref(r, &id, &expected).await;
        Ok(Some(SharedDemandResume {
            demand_id: id,
            outcome,
        }))
    }
    pub(in crate::console::native) async fn consume_demand_ref(&self, r: &OwnerResourceRegistry, id: &str, expected: &str) -> Result<SharedDemandProgress, NativeError> {
        let b = self.io.bound().await?;
        let (retries, reoffers) = demand_io::retry_protocol(&b).await?;
        let reply: Timed<demand_io::RecoverReply> = b
            .request(
                DemandAction::Recover {
                    id: id.to_owned(),
                    digest: expected.to_owned(),
                    retries,
                    reoffers,
                }
                .into(),
                false,
            )
            .await?;
        let s = reply.value.demand.ok_or_else(invalid)?;
        if s.offer.demand_id != id || s.demand_digest != expected {
            return Err(invalid());
        }
        self.consume_demand(r, s, reply.observed, None, reoffers).await
    }

    /// `reoffers`: the request that returned `s` opted in to retry v2.
    async fn consume_demand(
        &self,
        r: &OwnerResourceRegistry,
        s: Status,
        observed: u64,
        launch: Option<super::super::managed_runtime::PreparedLaunch>,
        reoffers: bool,
    ) -> Result<SharedDemandProgress, NativeError> {
        s.validate()?;
        let id = s.offer.demand_id.clone();
        let b = self.io.bound().await?;
        let target = r
            .shared_successor_selection(b.scope.profile.clone(), s.offer.assignment_id.clone())
            .await
            .map_err(store)?
            .ok_or_else(|| failure(409, "shared_demand_original_missing"))?;
        io::binding(&b.scope, target.original(), false)?;
        // The server re-offered this event after this executor proved its
        // attempt never started (ADR-193 amendment): run it again in place.
        if s.state == "retry_offered" || s.state == "start_committed" && s.retry.is_some() {
            return self.consume_retry(r, &b, &target, s, observed, launch, reoffers).await;
        }
        if !matches!(s.state.as_str(), "offered" | "start_committed") {
            if s.state == "bound" {
                r.recover_shared_demand_binding(
                    b.cleanup(r, target.original()).await?,
                    s.offer.clone(),
                    s.binding.clone().ok_or_else(invalid)?,
                ).await.map_err(store)?;
            }
            #[cfg(feature = "shared-budget-execution")]
            if sends_saved_start(&s) {
                // Only the start saved here before the budget, with its saved
                // bytes, and only once this computer has applied a budget to
                // the Agent; without one, nothing is sent. The server's start
                // route reads the applied budget before the message's state
                // (`fresh()` in the server's management_shared_demand_start.rs,
                // :14-16 at f0557de4, pinned by its test
                // `a_saved_start_of_a_message_blocked_on_allowance_is_refused_budget_first`),
                // so it refuses this start with
                // `shared_budget_execution_required` and makes none; that
                // refusal gives the start's place back (`submit_attempt`), and
                // the budget lane takes the message up.
                let proof = offer_proof(&b, r, target.original(), &s, observed).await?;
                if let Some(submission) = r
                    .shared_demand_start_for_budget_refusal(proof, target.original().clone())
                    .await
                    .map_err(store)?
                {
                    match self.submit_attempt(r, &b, &target, &s, observed, submission, None).await {
                        Err(e) if e.status == 409 && e.code == SHARED_BUDGET_EXECUTION_REQUIRED => {}
                        Err(e) => return Err(e),
                        Ok(progress) => {
                            return Ok(SharedDemandProgress::Execution { demand_id: id, progress });
                        }
                    }
                }
            }
            if ends_here(&s) {
                r.retain_shared_demand_terminal(
                    b.cleanup(r, target.original()).await?,
                    s.offer.clone(),
                    s.state.clone(),
                    s.runtime_command_id.clone(),
                ).await.map_err(store)?;
            }
            // Terminal history never becomes fresh launch authority. An end
            // ends this message only, `cancelled` included: the server writes
            // it for an owner's Stop and also when the message's room no
            // longer holds the Agent, which leaves the Agent's run as it was,
            // and the status does not say which. So the run is not stopped
            // here (`only_an_owner_stop_stops_the_agents_run`). An owner's
            // Stop reaches the Agent's turns through the server, which
            // refuses their next renewal.
            return Ok(SharedDemandProgress::Historical {
                demand_id: id,
                status: s.state,
            });
        }
        // An original start prepared now opts in to retry v2 when the server
        // that showed this offer lists it; a saved start keeps its own bytes.
        let proof = offer_proof(&b, r, target.original(), &s, observed)
            .await?
            .with_reoffers(reoffers);
        let saved = r
            .prepare_shared_demand(
                proof,
                target.original().clone(),
                target.predecessor().cloned(),
            )
            .await
            .map_err(store)?;
        match saved.disposition() {
            SharedDemandDisposition::Pending => Ok(SharedDemandProgress::Pending { demand_id: id }),
            SharedDemandDisposition::HeadChanged => Ok(SharedDemandProgress::Blocked {
                demand_id: id,
                reason: "head_changed".into(),
            }),
            SharedDemandDisposition::BudgetBlocked => {
                let budget = saved.budget().ok_or_else(invalid)?;
                let reason = if budget.state == "exhausted" {
                    "budget_blocked"
                } else {
                    "usage_unrepresentable"
                };
                let (retries, listed) = demand_io::retry_protocol(&b).await?;
                let reply: Timed<demand_io::RecoverReply> = b
                    .request(
                        DemandAction::Block {
                            id: id.clone(),
                            input: demand_io::BlockInput {
                                demand_digest: s.demand_digest,
                                expected_control_revision: s.offer.control_revision,
                                reason: reason.into(),
                                budget: budget.observation.clone(),
                                retries,
                                reoffers: listed,
                            },
                        }
                        .into(),
                        true,
                    )
                    .await?;
                let current = reply.value.demand.ok_or_else(invalid)?;
                current.validate()?;
                if current.offer.digest().map_err(store)?
                    != saved.offer().digest().map_err(store)?
                    || current.state != reason
                {
                    return Err(invalid());
                }
                Ok(SharedDemandProgress::Blocked {
                    demand_id: id,
                    reason: reason.into(),
                })
            }
            SharedDemandDisposition::StartPrepared => {
                let proof = offer_proof(&b, r, target.original(), &s, observed).await?;
                let submission = r
                    .shared_demand_submission(proof, target.original().clone())
                    .await
                    .map_err(store)?;
                let progress = self.submit_attempt(r, &b, &target, &s, observed, submission, launch).await?;
                Ok(SharedDemandProgress::Execution {
                    demand_id: id,
                    progress,
                })
            }
        }
    }
}
impl SharedExecutionTransport {
    /// One retry of a saved event whose earlier attempts provably never
    /// started here. A replay reuses the saved retry start; nothing calls the
    /// model unless the server issues and this installation claims it.
    /// `reoffers`: the request that showed the retry sent it, which fixes
    /// the retry's own `reoffers` when it is first prepared (retry v2).
    #[allow(clippy::too_many_arguments)]
    async fn consume_retry(
        &self,
        r: &OwnerResourceRegistry,
        b: &Bound,
        target: &SharedSuccessorSelection,
        s: Status,
        observed: u64,
        launch: Option<super::super::managed_runtime::PreparedLaunch>,
        reoffers: bool,
    ) -> Result<SharedDemandProgress, NativeError> {
        let id = s.offer.demand_id.clone();
        let n = s.retry.ok_or_else(invalid)?;
        let proof = offer_proof(b, r, target.original(), &s, observed)
            .await?
            .with_reoffers(reoffers);
        let prepared = r
            .prepare_shared_demand_retry(
                proof,
                target.original().clone(),
                target.predecessor().cloned(),
                n,
            )
            .await
            .map_err(store)?;
        let submission = match prepared {
            SharedDemandRetry::Start(submission) => submission,
            SharedDemandRetry::Blocked(budget) => {
                let reason = if budget.state == "exhausted" {
                    "budget_blocked"
                } else {
                    "usage_unrepresentable"
                };
                let reply: Timed<demand_io::RecoverReply> = b
                    .request(
                        DemandAction::Block {
                            id: id.clone(),
                            input: demand_io::BlockInput {
                                demand_digest: s.demand_digest,
                                expected_control_revision: s.offer.control_revision,
                                reason: reason.into(),
                                budget: budget.observation.clone(),
                                retries: true,
                                reoffers: demand_io::retries_v2(b).await?,
                            },
                        }
                        .into(),
                        true,
                    )
                    .await?;
                let current = reply.value.demand.ok_or_else(invalid)?;
                current.validate()?;
                if current.offer.demand_id != id || current.state != reason {
                    return Err(invalid());
                }
                // The original start's decision cannot change: the confirmed
                // block ends the event locally and releases its queue place.
                r.retain_shared_demand_terminal(
                    b.cleanup(r, target.original()).await?,
                    s.offer.clone(),
                    reason.into(),
                    current.runtime_command_id.clone(),
                )
                .await
                .map_err(store)?;
                return Ok(SharedDemandProgress::Blocked {
                    demand_id: id,
                    reason: reason.into(),
                });
            }
        };
        let progress = self.submit_attempt(r, b, target, &s, observed, submission, launch).await?;
        Ok(SharedDemandProgress::Execution {
            demand_id: id,
            progress,
        })
    }
}
impl SharedExecutionTransport {
    async fn submit_attempt(
        &self, r: &OwnerResourceRegistry, bound: &Bound, target: &SharedSuccessorSelection,
        status: &Status, observed: u64, mut submission: SharedDemandSubmission,
        launch: Option<super::super::managed_runtime::PreparedLaunch>,
    ) -> Result<SharedExecutionProgress, NativeError> {
        let original = target.original();
        let input = submission.input().clone();
        let mut launch = launch.map(launch::Launch::from);
        let inspected = matches!(status.state.as_str(), "offered" | "retry_offered")
            && original.runtime().map_err(store)? == "codex";
        if inspected {
            // Inspect the selected provider's policy and account availability.
            // The execution process still requires H1's matching command.
            submission.check().map_err(store)?;
            let started = Instant::now();
            let b = self.io.bound().await?;
            let mut selected = self.select_attempt_launch(r, &b, original, input.start.web_search,
                input.start.tool_policy.as_ref().map(|p| p.mode.as_str()), launch).await?;
            if let launch::Launch::Codex(prepared) = &mut selected {
                prepared.inspect_account_before_ticket();
            }
            let until = b.scope.deadline;
            let process_io = selected.io(&self.io);
            let check = b.preparation_check(&process_io, original.clone());
            launch = Some(selected.prepare(&self.manager, until, check).await?);
            tracing::info!(demand_id = %status.offer.demand_id,
                elapsed_ms = started.elapsed().as_millis() as u64, "Shared demand provider inspection before ticket");
            // Obtain a current submission for the same saved intent after the
            // inspection. Slow inspection never consumes the H1 start ticket.
            let fresh = self.io.bound().await?;
            let proof = offer_proof(&fresh, r, original, status, observed).await?;
            submission = if let Some(n) = status.retry {
                match r.prepare_shared_demand_retry(proof, original.clone(), target.predecessor().cloned(), n).await.map_err(store)? {
                    SharedDemandRetry::Start(s) => s,
                    _ => return Err(failure(409, "shared_demand_changed")),
                }
            } else {
                r.shared_demand_submission(proof, original.clone()).await.map_err(store)?
            };
            if digest(&input)? != digest(submission.input())? {
                return Err(invalid());
            }
            demand_io::require_pair(&fresh).await?;
        } else {
            demand_io::require_pair(bound).await?;
        }
        // The saved bytes, `reoffers` included, whatever the server lists
        // now: it answers a start it recorded only when sent the same bytes.
        let plan = super::attempts::DemandPreparation { submission, inspected, original_digest: digest(original)? };
        #[cfg(feature = "shared-budget-execution")]
        let sent = input.clone();
        let result = self.process_attempt_scoped(r, attempt_io::AttemptAction::DemandStart {
            id: status.offer.demand_id.clone(), input,
        }, None, launch, None, Some(plan)).await;
        // The server refuses every start of this lane of an Agent with an
        // applied budget, and again every time: the start gives its place
        // back and is never sent again, and the budget lane takes up a
        // message whose first start it was.
        #[cfg(feature = "shared-budget-execution")]
        if let Err(e) = &result
            && e.status == 409
            && e.code == SHARED_BUDGET_EXECUTION_REQUIRED
        {
            let fresh = self.io.bound().await?;
            let proof = offer_proof(&fresh, r, original, status, observed).await?;
            r.release_refused_shared_demand_start(proof, original.clone(), sent, e.code.clone())
                .await
                .map_err(store)?;
        }
        result
    }
}
/// The exchange of a binding: whether the server pairs demands with work
/// and, when it does, the demand it bound this work to at the poll (`None`:
/// it does not pair them). It reads what the server holds, so a driver asks
/// it again when it gets no answer (`Io::asked_again`).
pub(super) async fn binding(
    b: &Bound,
    w: &SharedWorkItem,
    until: Instant,
) -> Result<Option<Timed<demand_io::BindingReply>>, NativeError> {
    enabled()?;
    if !demand_io::paired(b).await? {
        return Ok(None);
    }
    b.upload(
        DemandAction::Binding {
            work: w.id.clone(),
            work_digest: digest(w)?,
            runtime_digest: w.runtime_command_digest.clone(),
        }
        .into(),
        until,
    )
    .await
    .map(Some)
}
/// Promotion is descriptive. Store binding is durable before inbox/ACK, and the
/// ordinary native call hold + central one-shot start + issue gates still follow.
/// It is made once from the answer of `binding`: its refusal is this host's own
/// decision and is not asked again.
pub(super) async fn bind_work(
    b: &Bound,
    r: &OwnerResourceRegistry,
    original: &SharedRuntimeCommand,
    w: &SharedWorkItem,
    activity: VerifiedSharedActivity,
    binding: Option<Timed<demand_io::BindingReply>>,
) -> Result<(), NativeError> {
    let Some(reply) = binding else {
        return r
            .require_manual_work_without_demands(activity, w.clone())
            .await
            .map_err(store);
    };
    let Some(link) = reply.value.demand else {
        return Ok(());
    };
    if link.offer.digest().map_err(store)? != link.demand_digest {
        return Err(invalid());
    }
    link.binding.validate_for(&link.offer, w).map_err(store)?;
    let target = r
        .shared_successor_selection(b.scope.profile.clone(), original.assignment_id.clone())
        .await
        .map_err(store)?
        .ok_or_else(invalid)?;
    if digest(target.original())? != digest(original)? {
        return Err(invalid());
    }
    let status = Status {
        offer: link.offer,
        demand_digest: link.demand_digest,
        state: "bound".into(),
        runtime_command_id: Some(link.binding.runtime_command_id.clone()),
        binding: Some(link.binding.clone()),
        retry: None,
    };
    let proof = offer_proof(b, r, original, &status, reply.observed).await?;
    r.prepare_shared_demand(proof, original.clone(), target.predecessor().cloned())
        .await
        .map_err(store)?;
    r.bind_shared_demand_work(activity, link.binding, w.clone())
        .await
        .map_err(store)?;
    b.transport.check_scope(&b.scope, false).await
}

/// The exchange of a binding on the budget routes, asked again as `binding`
/// is.
#[cfg(feature="shared-budget-execution")]
pub(super) async fn budget_binding(
    b: &Bound,
    w: &SharedWorkItem,
    until: Instant,
) -> Result<Option<Timed<demand_io::BindingReply>>, NativeError> {
    enabled()?;
    if !demand_io::paired(b).await? {
        return Ok(None);
    }
    b.upload(
        budget_work_io::WorkAction::Binding {
            work: w.id.clone(),
            input: SharedWorkEvidenceInput {
                work_digest: digest(w)?,
                runtime_command_digest: w.runtime_command_digest.clone(),
            },
        }
        .into(),
        until,
    )
    .await
    .map(Some)
}

/// This host's record of a binding on the budget routes, made once from the
/// answer of `budget_binding`.
#[cfg(feature="shared-budget-execution")]
pub(super) async fn bind_budget_work(
    b: &Bound,
    r: &OwnerResourceRegistry,
    original: &SharedRuntimeCommand,
    w: &SharedWorkItem,
    activity: VerifiedSharedActivity,
    binding: Option<Timed<demand_io::BindingReply>>,
) -> Result<(), NativeError> {
    let Some(reply) = binding else {
        return r
            .require_manual_work_without_demands(activity, w.clone())
            .await
            .map_err(store);
    };
    let Some(link) = reply.value.demand else {
        return Ok(());
    };
    if link.offer.digest().map_err(store)? != link.demand_digest {
        return Err(invalid());
    }
    link.binding.validate_for(&link.offer, w).map_err(store)?;
    let status = Status {
        offer: link.offer,
        demand_digest: link.demand_digest,
        state: "bound".into(),
        runtime_command_id: Some(link.binding.runtime_command_id.clone()),
        binding: Some(link.binding.clone()),
        retry: None,
    };
    let saved=r.recover_shared_demand(b.cleanup(r,original).await?,status.offer.demand_id.clone()).await.map_err(store)?;
    if let Some(saved)=saved {
        if saved.offer().digest().map_err(store)?!=status.demand_digest{return Err(invalid())}
    } else {
        let proof = offer_proof(b, r, original, &status, reply.observed).await?;
        r.prepare_shared_demand(proof, original.clone(), None).await.map_err(store)?;
    }
    r.bind_shared_demand_work(activity, link.binding, w.clone())
        .await
        .map_err(store)?;
    b.transport.check_scope(&b.scope, false).await
}

/// Receipt identity only. A later control projection never revises this effect.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedDemandStopReceipt {
    pub command_id: String,
    pub applied_revision: u64,
}
pub struct SharedDemandStopResume {
    pub command_id: String,
    pub outcome: Result<SharedDemandStopReceipt, NativeError>,
}
impl SharedExecutionTransport {
    /// Native owner Stop only. There is deliberately no owner Run adapter.
    pub async fn stop_demand_assignment(
        &self,
        r: &OwnerResourceRegistry,
        assignment: String,
    ) -> Result<SharedDemandStopReceipt, NativeError> {
        enabled()?;
        super::super::key(&assignment)?;
        let b = self.io.bound().await?;
        let target = r
            .shared_original_selection(b.scope.profile.clone(), assignment.clone())
            .await
            .map_err(store)?
            .ok_or_else(invalid)?;
        let reply: Timed<demand_io::ControlReply> = b
            .request(
                DemandAction::Control {
                    assignment: assignment.clone(),
                }
                .into(),
                false,
            )
            .await?;
        reply.value.control.validate(&assignment)?;
        let a = b.cleanup(r, &target).await?;
        // Synchronous restriction precedes every following await. Issued tasks
        // retain their exact cleanup evidence even if the command writer fails.
        self.manager
            .owner
            .0
            .shared_execution
            .stop_assignment(&assignment, reply.value.control.revision)?;
        let registry = r.clone();
        let io = self.io.clone();
        let result = self
            .manager
            .owner
            .0
            .shared_execution
            .retain_stop(async move {
                let intent = registry
                    .prepare_shared_demand_stop(a, reply.value.control.revision)
                    .await
                    .map_err(store)?;
                send_demand_stop(&io, &registry, intent).await
            })?;
        result
            .await
            .map_err(|_| failure(409, "shared_execution_outcome_unknown"))?
    }
}
async fn send_demand_stop(
    io: &Io,
    r: &OwnerResourceRegistry,
    intent: SharedDemandStopIntent,
) -> Result<SharedDemandStopReceipt, NativeError> {
    let b = io.bound().await?;
    let _proof = b.cleanup(r, intent.original()).await?;
    let reply: Timed<demand_io::StopReply> = b
        .request(
            DemandAction::Stop {
                assignment: intent.original().assignment_id.clone(),
                input: intent.input().clone(),
            }
            .into(),
            true,
        )
        .await?;
    reply
        .value
        .control
        .validate(&intent.original().assignment_id)?;
    if reply.value.command_id != intent.input().command_id
        || reply.value.applied_revision < intent.input().expected_revision
        || reply.value.applied_revision > intent.input().expected_revision + 1
        || reply.value.control.revision < reply.value.applied_revision
    {
        return Err(invalid());
    }
    // Store only immutable command/appliedRevision, not latest control.
    let a = b.cleanup(r, intent.original()).await?;
    r.record_shared_demand_stop(
        a,
        reply.value.command_id.clone(),
        reply.value.applied_revision,
    )
    .await
    .map_err(store)?;
    Ok(SharedDemandStopReceipt {
        command_id: reply.value.command_id,
        applied_revision: reply.value.applied_revision,
    })
}
impl SharedExecutionTransport {
    pub async fn resume_next_demand_stop(
        &self,
        r: &OwnerResourceRegistry,
        after: Option<String>,
    ) -> Result<Option<SharedDemandStopResume>, NativeError> {
        enabled()?;
        let b = self.io.bound().await?;
        let Some(intent) = r
            .next_shared_demand_stop(
                b.scope.profile.clone(),
                b.scope.device.device_id().into(),
                after,
            )
            .await
            .map_err(store)?
        else {
            return Ok(None);
        };
        let command_id = intent.input().command_id.clone();
        self.manager.owner.0.shared_execution.stop_assignment(
            &intent.original().assignment_id,
            intent.input().expected_revision,
        )?;
        let outcome = send_demand_stop(&self.io, r, intent).await;
        Ok(Some(SharedDemandStopResume {
            command_id,
            outcome,
        }))
    }
}

#[cfg(feature = "shared-intake")]
impl SharedExecutionTransport {
    pub(in crate::console::native) async fn prepare_reviewed_owner_stop(
        &self,
        r: &OwnerResourceRegistry,
        assignment: String,
        input: SharedDemandStopInput,
    ) -> Result<Option<SharedDemandStopIntent>, NativeError> {
        enabled()?;
        super::super::key(&assignment)?;
        super::super::key(&input.command_id)?;
        if input.expected_revision == 0
            || input.expected_revision >= 9_007_199_254_740_991
            || input.mode != "paused"
        {
            return Err(failure(400, "invalid_management_revision"));
        }
        let b = self.io.bound().await?;
        let Some(target) = r
            .shared_successor_selection(b.scope.profile.clone(), assignment.clone())
            .await
            .map_err(store)?
        else {
            return Ok(None);
        };
        io::binding(&b.scope, target.original(), false)?;
        let original = target.original().clone();
        let registry = r.clone();
        let keep = self.manager.clone();
        let result = self
            .manager
            .owner
            .0
            .shared_execution
            .retain_stop(async move {
                let intent = registry
                    .prepare_local_owner_demand_stop(
                        b.scope.profile.clone(),
                        b.scope.device.device_id().into(),
                        b.scope.device.generation(),
                        original,
                        input,
                    )
                    .await
                    .map_err(store)?;
                // Validate/persist the exact original request before cancellation:
                // a conflicting retry must never cancel a later Run revision.
                keep.owner
                    .0
                    .shared_execution
                    .stop_assignment(&assignment, intent.input().expected_revision)
                    .map_err(|_| failure(409, "management_agent_control_local_stop_pending"))?;
                Ok(Some(intent))
            })?;
        result
            .await
            .map_err(|_| failure(409, "shared_execution_outcome_unknown"))?
    }
    pub(in crate::console::native) async fn finish_reviewed_owner_stop(
        &self,
        r: &OwnerResourceRegistry,
        intent: SharedDemandStopIntent,
    ) -> Result<SharedDemandStopReceipt, NativeError> {
        send_demand_stop(&self.io, r, intent).await
    }
    #[cfg(test)]
    pub(in crate::console::native) async fn stop_reviewed_demand_assignment(
        &self,
        r: &OwnerResourceRegistry,
        assignment: String,
        input: SharedDemandStopInput,
    ) -> Result<SharedDemandStopReceipt, NativeError> {
        let intent = self
            .prepare_reviewed_owner_stop(r, assignment, input)
            .await?
            .ok_or_else(|| failure(409, "owner_stop_local_custody_required"))?;
        self.finish_reviewed_owner_stop(r, intent).await
    }
}

#[cfg(all(test, feature = "shared-intake"))]
mod end_tests {
    use super::*;
    use serde_json::json;

    /// A demand read as the server shows it: no binding, its start named,
    /// and `retry` when the server showed one.
    fn read(state: &str, retry: Option<u64>) -> Status {
        shown(state, retry, Some("attempt_started"), false)
    }

    /// A demand read as the server shows it: the start it names, if any, and
    /// a binding to that start when `bound`.
    fn shown(state: &str, retry: Option<u64>, start: Option<&str>, bound: bool) -> Status {
        let offer: SharedDemandOffer = serde_json::from_value(json!({
            "version": 1, "demandId": "demand_queue_end", "assignmentId": "assignment_queue_end",
            "eventId": "$queue_end:test", "eventDigest": "d".repeat(64), "controlRevision": 1,
            "receivedAtMs": 1_000, "predecessorCommandId": "attempt_before",
            "predecessorCommandDigest": "c".repeat(64),
        }))
        .unwrap();
        let demand_digest = offer.digest().unwrap();
        let binding = bound.then(|| json!({
            "version": 1, "demandId": "demand_queue_end", "demandDigest": demand_digest,
            "controlRevision": 1, "assignmentId": "assignment_queue_end",
            "eventId": "$queue_end:test", "receivedAtMs": 1_000,
            "runtimeCommandId": start.unwrap(), "runtimeCommandDigest": "a".repeat(64),
            "workId": "work_bound", "workDigest": "b".repeat(64),
        }));
        let s: Status = serde_json::from_value(json!({
            "offer": offer, "demandDigest": demand_digest, "state": state,
            "runtimeCommandId": start, "binding": binding, "retry": retry,
        }))
        .unwrap();
        s.validate().unwrap();
        s
    }

    /// A message whose intake the Agent's budget queue ended (it had started
    /// it, or its head moved), or whose reservation was fenced, has no block,
    /// so it reads its intake's state, `blocked`, which never changes again.
    /// It ends the event here, as `expired` and `cancelled` do: its end is
    /// kept, and nothing holds the Agent's later messages behind it.
    #[test]
    fn a_message_whose_intake_ended_blocked_ends_here() {
        for retry in [None, Some(1)] {
            assert!(ends_here(&read("blocked", retry)), "{retry:?}");
        }
        for state in ["expired", "cancelled", "head_changed"] {
            assert!(ends_here(&read(state, None)), "{state}");
        }
        // The original start's own budget block is its saved decision; the
        // block of a retry ends the event.
        for state in ["budget_blocked", "usage_unrepresentable"] {
            assert!(!ends_here(&read(state, None)), "{state}");
            assert!(ends_here(&read(state, Some(1))), "{state}");
        }
        // A message that still waits for a start ends nothing.
        for state in ["offered", "start_committed"] {
            assert!(!ends_here(&read(state, None)), "{state}");
        }
    }

    /// A message's end ends that message only, `cancelled` included: the
    /// server writes `cancelled` for an owner's Stop and also when the
    /// message's room no longer holds the Agent, which leaves the Agent's
    /// run as it was, and the status does not say which. So nothing in the
    /// daemon stops an Agent's run (the manager's stop of its processes, or
    /// the store's `stopped_through`, which a Stop's command writes as it is
    /// saved) or records a Stop, except the functions that make the owner's
    /// Stop. Read from all the daemon's sources, with its test files and the
    /// test modules inside other files left out.
    #[test]
    fn only_an_owner_stop_stops_the_agents_run() {
        let calls = [
            "stop_assignment",
            "stop_shared_demand_revision",
            "prepare_shared_demand_stop",
            "prepare_reviewed_shared_demand_stop",
            "prepare_local_owner_demand_stop",
            "record_shared_demand_stop",
        ];
        let root = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/src"));
        let mut files = Vec::new();
        let mut dirs = vec![root.to_path_buf()];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                let name = path.file_name().unwrap().to_str().unwrap();
                if path.is_dir() {
                    dirs.push(path.clone());
                } else if name.ends_with(".rs") && !name.ends_with("tests.rs") {
                    files.push(path.clone());
                }
            }
        }
        files.sort();
        assert!(files.iter().any(|p| p.ends_with("budget_demands.rs")));
        let mut stopping = Vec::new();
        for path in &files {
            let file = path.strip_prefix(root).unwrap().to_str().unwrap().replace('\\', "/");
            let source = std::fs::read_to_string(path).unwrap();
            let mut within = String::new();
            let mut previous = "";
            // The indentation of the closing brace of a test module being
            // skipped. A module declared here and kept in a file of its own
            // (`mod name;`) skips nothing: that file is read by its name.
            let mut test_module: Option<usize> = None;
            for line in source.lines() {
                let code = line.trim_start();
                let indent = line.len() - code.len();
                if let Some(end) = test_module {
                    if code.trim_end() == "}" && indent == end {
                        test_module = None;
                    }
                    continue;
                }
                let module = code.starts_with("mod ") || (code.starts_with("pub") && code.contains(" mod "));
                if module
                    && code.trim_end().ends_with('{')
                    && previous.starts_with("#[cfg(")
                    && previous.contains("test")
                {
                    test_module = Some(indent);
                    continue;
                }
                if !code.is_empty() {
                    previous = code;
                }
                if code.starts_with("//") {
                    continue;
                }
                if let Some(at) = code.find("fn ") {
                    let name: String = code[at + 3..]
                        .chars()
                        .take_while(|c| c.is_alphanumeric() || *c == '_')
                        .collect();
                    if !name.is_empty() {
                        within = name;
                    }
                }
                for call in calls {
                    let Some(at) = code.find(&format!("{call}(")) else {
                        continue;
                    };
                    let before = &code[..at];
                    if before.ends_with("fn ")
                        || before.ends_with(|c: char| c.is_alphanumeric() || c == '_')
                    {
                        continue;
                    }
                    stopping.push((file.clone(), within.clone(), call.to_owned()));
                }
            }
            assert!(test_module.is_none(), "a test module in {file} is not closed");
        }
        stopping.sort();
        stopping.dedup();
        let demands = "console/native/shared_execution/demands.rs";
        let expected: Vec<_> = [
            ("prepare_reviewed_owner_stop", "prepare_local_owner_demand_stop"),
            ("prepare_reviewed_owner_stop", "stop_assignment"),
            ("resume_next_demand_stop", "stop_assignment"),
            ("send_demand_stop", "record_shared_demand_stop"),
            ("stop_demand_assignment", "prepare_shared_demand_stop"),
            ("stop_demand_assignment", "stop_assignment"),
        ]
        .iter()
        .map(|(f, call)| (demands.to_owned(), (*f).to_owned(), (*call).to_owned()))
        .collect();
        assert_eq!(stopping, expected);
    }

    /// The server blocked the message for its allowance before it made any
    /// start of it: no start named, no binding, no retry. Only then is a
    /// first start saved here before the budget sent once more, so that the
    /// server's refusal for the Agent's budget gives its place back.
    #[cfg(feature = "shared-budget-execution")]
    #[test]
    fn a_message_blocked_before_any_start_sends_its_saved_start_again() {
        assert!(sends_saved_start(&shown("budget_blocked", None, None, false)));
        // A start named, a retry, or a binding each say that the server made
        // a start of the message: nothing is sent. (A binding always names
        // its start, so it is read together with one.)
        assert!(!sends_saved_start(&shown("budget_blocked", None, Some("attempt_started"), false)));
        assert!(!sends_saved_start(&shown("budget_blocked", Some(1), None, false)));
        assert!(!sends_saved_start(&shown("budget_blocked", None, Some("attempt_started"), true)));
        // Every other state, with nothing named.
        for state in [
            "usage_unrepresentable", "blocked", "expired", "cancelled", "head_changed", "offered",
        ] {
            assert!(!sends_saved_start(&shown(state, None, None, false)), "{state}");
        }
    }
}
