//! Work intake for the drivers that renew beside the work exchange.
//! Codex renews between exchanges and does not use this protocol.
use super::claude_run::authority::Active;
use super::*;
use tokio::sync::watch;

fn failed(stage: &'static str, source: &'static str) -> impl FnOnce(&NativeError) {
    move |error| tracing::warn!(stage, source, status = error.status, code = %error.code, "Shared work intake failed")
}

pub(super) async fn receive(
    active: &mut Active,
    cancel: &mut watch::Receiver<bool>,
) -> Result<Option<SharedWorkItem>, NativeError> {
    let live = active.live.clone();
    let reply: Timed<io::WorkReply> = active
        .wait_for_intake(cancel, async {
            let live = &live;
            let first = live.proof().await?;
            live.io
                .asked_again_renewed(
                    first.2.until,
                    first,
                    |held| held.2.lease.authority.epoch,
                    || live.renewing(),
                    || live.proof(),
                    |(b, _, state)| async move {
                        b.upload(live.authority.work_poll(state.lease.authority), state.until)
                            .await
                    },
                )
                .await
        })
        .await
        .inspect_err(failed("work_poll", "exchange"))?;
    let Some(work) = reply.value.work else {
        return Ok(None);
    };
    work.validate()
        .map_err(store)
        .inspect_err(failed("work_validate", "server_reply"))?;
    let item = &work;
    let binding = if cfg!(feature = "shared-intake") {
        active
            .wait_for_intake(cancel, async {
                let live = &live;
                let first = live.proof().await?;
                live.io
                    .asked_again_renewed(
                        first.2.until,
                        first,
                        |held| held.2.lease.authority.epoch,
                        || live.renewing(),
                        || live.proof(),
                        |(b, _, state)| async move {
                            #[cfg(feature = "shared-budget-execution")]
                            if live.authority.is_budget() {
                                return super::demands::budget_binding(&b, item, state.until).await;
                            }
                            super::demands::binding(&b, item, state.until).await
                        },
                    )
                    .await
            })
            .await
            .inspect_err(failed("demand_binding", "exchange"))?
    } else {
        None
    };

    // The server's descriptive binding names the immutable work and demand.
    // All exchanges settle their parallel renewal. Keep a single epoch
    // through the local binding and inbox writes, even if the next renewal
    // falls due between the two writes.
    active
        .intake_unrenewed(cancel, async {
            if cfg!(feature = "shared-intake") {
                let (b, proof, _) = live
                    .proof()
                    .await
                    .inspect_err(failed("demand_binding_proof", "authority"))?;
                let (registry, root) = (&live.registry, live.authority.root());
                #[cfg(feature = "shared-budget-execution")]
                let saved = if live.authority.is_budget() {
                    super::demands::bind_budget_work(&b, registry, root, item, proof, binding).await
                } else {
                    super::demands::bind_work(&b, registry, root, item, proof, binding).await
                };
                #[cfg(not(feature = "shared-budget-execution"))]
                let saved =
                    super::demands::bind_work(&b, registry, root, item, proof, binding).await;
                saved.inspect_err(failed("demand_binding_store", "owner_host"))?;
            }
            let (_, proof, _) = live
                .proof()
                .await
                .inspect_err(failed("work_inbox_proof", "authority"))?;
            live.registry
                .receive_shared_work(proof, item.clone())
                .await
                .map_err(store)
                .inspect_err(failed("work_inbox_store", "owner_host"))
        })
        .await
        .inspect_err(failed("work_intake", "owner_host"))?;

    let (work_id, work_digest) = (work.id.clone(), digest(&work)?);
    active
        .wait_for_intake(cancel, async {
            let live = &live;
            let first = live.proof().await?;
            let ack: Timed<io::AckReply> = live
                .io
                .asked_again_renewed(
                    first.2.until,
                    first,
                    |held| held.2.lease.authority.epoch,
                    || live.renewing(),
                    || live.proof(),
                    |(b, _, state)| {
                        let (work_id, work_digest) = (work_id.clone(), work_digest.clone());
                        async move {
                            b.upload(
                                live.authority.work_ack(SharedWorkInput {
                                    authority: state.lease.authority,
                                    work_id,
                                    work_digest,
                                }),
                                state.until,
                            )
                            .await
                        }
                    },
                )
                .await?;
            if !ack.value.acknowledged {
                return Err(invalid());
            }
            Ok(())
        })
        .await
        .inspect_err(failed("work_ack", "exchange"))?;
    Ok(Some(work))
}
