//! Closed versioned context routes; descriptions never replace live activity.
use super::*;
use serde_json::{Value, json};
pub(super) enum ContextAction {
    Mode {
        work: String,
        input: SharedWorkEvidenceInput,
    },
    Freeze {
        work: String,
        input: SharedContextInput,
    },
    Recover {
        work: String,
        input: SharedContextRecoverInput,
    },
    Start {
        work: String,
        input: SharedContextStartInput,
    },
    Delivery {
        work: String,
        input: SharedWorkEvidenceInput,
    },
}
impl ContextAction {
    pub fn validate(&self) -> Result<(), NativeError> {
        if !cfg!(feature = "shared-execution") {
            return Err(failure(409, "shared_execution_disabled"));
        }
        let (work, work_digest) = match self {
            Self::Mode { work, input } | Self::Delivery { work, input } => {
                hash(&input.runtime_command_digest)?;
                (work, &input.work_digest)
            }
            Self::Freeze { work, input } => {
                input.authority.validate().map_err(store)?;
                if input.version != 3 { return Err(invalid()); }
                (work, &input.work_digest)
            }
            Self::Recover { work, input } => {
                hash(&input.runtime_command_digest)?;
                hash(&input.context_digest)?;
                (work, &input.work_digest)
            }
            Self::Start { work, input } => {
                input.authority.validate().map_err(store)?;
                hash(&input.context_digest)?;
                hash(&input.input_digest)?;
                (work, &input.work_digest)
            }
        };
        super::super::key(work)?;
        hash(work_digest)
    }
    pub fn body(self) -> (String, Value) {
        match self {
            Self::Mode { work, input } => (format!("work/{work}/input-mode"), json!(input)),
            Self::Freeze { work, input } => (format!("work/{work}/context"), json!(input)),
            Self::Recover { work, input } => (format!("work/{work}/context/recover"), json!(input)),
            Self::Start { work, input } => (format!("work/{work}/context/start"), json!(input)),
            Self::Delivery { work, input } => (format!("work/{work}/reply/observe"), json!(input)),
        }
    }
}
impl From<ContextAction> for Action {
    fn from(v: ContextAction) -> Self {
        Self::Context(Box::new(v))
    }
}

/// Require the active native context contract; no protocol downgrade.
pub(super) async fn paired(b: &Bound) -> Result<(), NativeError> {
    let d = b.demand_discovery().await?;
    if d.capabilities.len() > 64 || d.capabilities.iter().any(|c| c.len() > 128) {
        return Err(invalid());
    }
    if !d.capabilities.iter().any(|c| c == SHARED_CONTEXT_CAPABILITY_V3) {
        return Err(failure(409, "native_context_protocol_required"));
    }
    Ok(())
}
/// The exchanges that bring the context of a plaintext work: the server's
/// input mode for it, then its context, frozen now or recovered as it was
/// frozen before. Neither changes what the server holds when it is asked a
/// second time, so a driver asks them again when they get no answer
/// (`Io::asked_again`). An answer this host cannot use decides.
pub(super) async fn context(
    b: &Bound,
    w: &SharedWorkItem,
    authority: SharedActivityRef,
    until: Instant,
) -> Result<(SharedWorkInputMode, SharedContextRecord), NativeError> {
    paired(b).await?;
    let mode: Timed<SharedWorkInputMode> = b
        .upload(
            ContextAction::Mode {
                work: w.id.clone(),
                input: SharedWorkEvidenceInput {
                    work_digest: digest(w)?,
                    runtime_command_digest: w.runtime_command_digest.clone(),
                },
            }
            .into(),
            until,
        )
        .await?;
    mode.value.validate().map_err(|_| invalid())?;
    let mode = mode.value;
    if mode.mode != "thread_context_v1" {
        return Err(failure(409, "native_context_protocol_required"));
    }
    let action = if let Some(hash) = &mode.context_digest {
        ContextAction::Recover {
            work: w.id.clone(),
            input: SharedContextRecoverInput {
                work_digest: digest(w)?,
                runtime_command_digest: w.runtime_command_digest.clone(),
                context_digest: hash.clone(),
            },
        }
    } else {
        ContextAction::Freeze {
            work: w.id.clone(),
            input: SharedContextInput {
                authority,
                work_digest: digest(w)?,
                version: 3,
            },
        }
    };
    let context: Timed<SharedContextRecord> = b.upload(action.into(), until).await?;
    Ok((mode, context.value))
}
/// This host's record of a plaintext input, made once from the context in
/// hand. Its refusal is this host's own decision and is not asked again: a
/// context for another thread is refused before any call is held.
pub(super) async fn prepare(
    r: &OwnerResourceRegistry,
    a: VerifiedSharedActivity,
    w: &SharedWorkItem,
    (mode, context): (SharedWorkInputMode, SharedContextRecord),
) -> Result<SharedPreparedInput, NativeError> {
    context.render_for(w).map_err(store)?;
    r.prepare_shared_input(a, w.clone(), mode, Some(context))
        .await
        .map_err(store)
}
/// The lease an ask of a turn's start is made under: its authority, its
/// counted end, which is each ask's deadline, and the moment after which the
/// start is not asked again under it (`again_by`, `Io::start_asked_again`).
pub(super) struct StartLease {
    pub authority: SharedActivityRef,
    pub until: Instant,
    pub again_by: Instant,
}
impl StartLease {
    /// For a driver that renews its lease beside the asks (Claude, Octos):
    /// the start may be asked again until the lease's counted end.
    pub fn beside_renewal(authority: SharedActivityRef, until: Instant) -> Self {
        Self {
            authority,
            until,
            again_by: until,
        }
    }
    /// For a driver that renews its lease only between its steps (Codex),
    /// whose renewal is due at `renew_at`: the start is not asked again past
    /// the latest moment of that renewal (`io::renewal_due_by`). Asked again
    /// to the counted end, a late answer would come with the renewal long due
    /// and seconds of the lease left, and a start the server had just recorded
    /// would fail if that renewal did not finish in time. So the asks hold the
    /// renewal up by one ask at most, as the single ask before them did.
    pub fn between_renewals(
        authority: SharedActivityRef,
        until: Instant,
        renew_at: Instant,
    ) -> Self {
        Self {
            authority,
            until,
            again_by: super::io::renewal_due_by(renew_at, until),
        }
    }
}
/// One ask of a turn's start: the store's attempt, and the lease it is asked
/// under, by its scope and `StartLease`. The ask takes the scope and lets it
/// go when it is answered, so that none is kept through the wait before an
/// ask again (rule 3 of ADR 0016).
pub(super) struct StartAsk {
    pub attempt: SharedStartAttempt,
    pub b: Option<Bound>,
    pub lease: StartLease,
}
/// The server's answer to a start, on either route.
pub(super) enum Started {
    Work(SharedWorkStart),
    Context(SharedContextStart),
}
/// The proof of the lease in force now, for the next ask of a start: what
/// `Io::lease_proof` gives, with that lease (`StartLease`).
pub(super) type FreshProof = (Bound, VerifiedSharedActivity, StartLease);
/// The start of a turn: asked under `first`, and asked again with the same
/// attempt while an ask is not decided (`Io::start_asked_again`), each time
/// under a fresh proof from `fresh`, and so with the authority in force then.
/// The call is issued once, for the answer.
pub(super) async fn asked<A, AF, P, PF>(
    io: &Io,
    r: &OwnerResourceRegistry,
    first: StartAsk,
    ask: A,
    fresh: P,
) -> Result<SharedCallCustody, NativeError>
where
    A: Fn(StartAsk) -> AF,
    AF: std::future::Future<Output = (StartAsk, Result<Started, NativeError>)>,
    P: Fn() -> PF,
    PF: std::future::Future<Output = Result<FreshProof, NativeError>>,
{
    let fresh = &fresh;
    let (held, started) = io
        .start_asked_again(
            first,
            |h| h.lease.again_by,
            ask,
            |h: StartAsk, unanswered| async move {
                let (b, p, lease) = fresh().await?;
                let attempt = h.attempt.asked_again(p, unanswered).map_err(store)?;
                Ok::<_, NativeError>(StartAsk {
                    attempt,
                    b: Some(b),
                    lease,
                })
            },
        )
        .await?;
    let issued = match started {
        Started::Context(start) => r.issue_shared_context_call(held.attempt, start).await,
        Started::Work(start) => r.issue_shared_call(held.attempt, start).await,
    };
    issued.map_err(store)
}
pub(super) async fn start<P, PF>(
    io: &Io,
    b: Bound,
    r: &OwnerResourceRegistry,
    attempt: SharedStartAttempt,
    w: &SharedWorkItem,
    input: &SharedPreparedInput,
    lease: StartLease,
    fresh: P,
) -> Result<SharedCallCustody, NativeError>
where
    P: Fn() -> PF,
    PF: std::future::Future<Output = Result<FreshProof, NativeError>>,
{
    if input.context().is_none() && !w.encrypted {
        return Err(failure(409, "native_context_protocol_required"));
    }
    let work_digest = digest(w)?;
    let ask = |mut h: StartAsk| {
        let work_digest = work_digest.clone();
        async move {
            // The scope serves this ask only: no local session is held
            // through the wait before the next one.
            let Some(b) = h.b.take() else {
                return (h, Err(invalid()));
            };
            let started: Result<Started, NativeError> = async {
                if let Some(c) = input.context() {
                    let start: Timed<SharedContextStart> = b
                        .upload(
                            ContextAction::Start {
                                work: w.id.clone(),
                                input: SharedContextStartInput {
                                    authority: h.lease.authority.clone(),
                                    work_digest,
                                    context_digest: c.context_digest.clone(),
                                    input_digest: c.input_digest.clone(),
                                },
                            }
                            .into(),
                            h.lease.until,
                        )
                        .await?;
                    Ok(Started::Context(start.value))
                } else {
                    let start: Timed<SharedWorkStart> = b
                        .upload(
                            Action::WorkStart(SharedWorkInput {
                                authority: h.lease.authority.clone(),
                                work_id: w.id.clone(),
                                work_digest,
                            }),
                            h.lease.until,
                        )
                        .await?;
                    Ok(Started::Work(start.value))
                }
            }
            .await;
            drop(b);
            (h, started)
        }
    };
    asked(
        io,
        r,
        StartAsk {
            attempt,
            b: Some(b),
            lease,
        },
        ask,
        fresh,
    )
    .await
}
pub(super) async fn observe_delivery(
    b: &Bound,
    r: &OwnerResourceRegistry,
    c: &SharedRuntimeCommand,
    w: &SharedWorkItem,
) -> Result<(), NativeError> {
    paired(b).await?;
    let observed: Timed<SharedReplyObservation> = b
        .request(
            ContextAction::Delivery {
                work: w.id.clone(),
                input: SharedWorkEvidenceInput {
                    work_digest: digest(w)?,
                    runtime_command_digest: w.runtime_command_digest.clone(),
                },
            }
            .into(),
            false,
        )
        .await?;
    observed.value.validate_for(w).map_err(store)?;
    if let Some(record) = observed.value.delivery {
        let a = b.cleanup(r, c).await?;
        r.record_shared_reply_delivery(a, w.clone(), record)
            .await
            .map_err(store)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_execution_feature_enables_the_current_native_context_contract() {
        let manifest: toml::Value = toml::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/Cargo.toml"
        )))
        .unwrap();
        let features = manifest["features"].as_table().unwrap();
        for entry in [
            "shared-execution",
            "shared-successors",
            "shared-intake",
            "shared-context",
            "shared-budget-execution",
        ] {
            let mut pending = vec![entry];
            let mut reached = std::collections::BTreeSet::new();
            while let Some(feature) = pending.pop() {
                if !reached.insert(feature) {
                    continue;
                }
                if let Some(dependencies) = features.get(feature) {
                    pending.extend(
                        dependencies
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|value| value.as_str().unwrap()),
                    );
                }
            }
            for required in [
                "shared-execution",
                "hagency-store/shared-context",
                "hagency-runtime/shared-context",
            ] {
                assert!(
                    reached.contains(required),
                    "{entry} must require {required}"
                );
            }
        }
        if cfg!(feature = "shared-execution") && !cfg!(feature = "shared-intake") {
            use super::super::demand_io::DemandAction;
            assert!(DemandAction::Discovery.validate().is_ok());
            let stop = DemandAction::Stop {
                assignment: "assignment".into(),
                input: super::SharedDemandStopInput {
                    command_id: "stop".into(),
                    expected_revision: 1,
                    mode: "paused".into(),
                },
            };
            assert_eq!(stop.validate().unwrap_err().code, "shared_intake_disabled");
        }
    }
}
