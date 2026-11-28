//! Context input on exact v3 work routes; historical descriptors keep their original bytes.
use super::*;
use super::context_io::ContextAction;
use super::budget_work_io::WorkAction;
use super::context_io::paired;
use super::context_io::{FreshProof, StartAsk, Started, asked};
/// The exchanges that bring the context of a plaintext work on the budget
/// routes, asked again as `context_io::context` is. This host's record of the
/// input is `context_io::prepare`, the same for both.
pub(super) async fn context(
    b: &Bound,
    w: &SharedWorkItem,
    authority: SharedActivityRef,
    until: Instant,
) -> Result<(SharedWorkInputMode, SharedContextRecord), NativeError> {
    paired(b).await?;
    let mode: Timed<SharedWorkInputMode> = b
        .upload(
            WorkAction::Context(Box::new(ContextAction::Mode {
                work: w.id.clone(),
                input: SharedWorkEvidenceInput {
                    work_digest: digest(w)?,
                    runtime_command_digest: w.runtime_command_digest.clone(),
                },
            }))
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
    let context: Timed<SharedContextRecord> =
        b.upload(WorkAction::Context(Box::new(action)).into(), until).await?;
    Ok((mode, context.value))
}
/// `context_io::start` on the budget routes: asked, and asked again within
/// this process, by the same rule (`context_io::asked`).
pub(super) async fn start<P, PF>(
    io: &Io,
    b: Bound,
    r: &OwnerResourceRegistry,
    attempt: SharedStartAttempt,
    w: &SharedWorkItem,
    input: &SharedPreparedInput,
    authority: SharedActivityRef,
    until: Instant,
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
                            WorkAction::Context(Box::new(ContextAction::Start {
                                work: w.id.clone(),
                                input: SharedContextStartInput {
                                    authority: h.authority.clone(),
                                    work_digest,
                                    context_digest: c.context_digest.clone(),
                                    input_digest: c.input_digest.clone(),
                                },
                            }))
                            .into(),
                            h.until,
                        )
                        .await?;
                    Ok(Started::Context(start.value))
                } else {
                    let start: Timed<SharedWorkStart> = b
                        .upload(
                            WorkAction::Start(SharedWorkInput {
                                authority: h.authority.clone(),
                                work_id: w.id.clone(),
                                work_digest,
                            })
                            .into(),
                            h.until,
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
            authority,
            until,
        },
        ask,
        fresh,
    )
    .await
}
