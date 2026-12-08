use crate::{
    CeilingAlert, DomainRepository, Effect, EffectOutcome, Error, ShutdownOutcome,
    ShutdownSnapshot,
    shutdown::{Phase, Probe, mark},
};
use hagency_core::approvals::{
    ApprovalIntakeTarget, ApprovalRoomAuthority, ApprovalSummary, ApprovalVerdictInput,
};
use hagency_core::{
    allocation::Budget,
    authority::{Registration, VerifiedRequest},
    messages::{InboundMessage, InboxItem, MessageReceipt, MessageTarget},
    project::{CatalogResource, ConfiguredResource, Engagement, Resource, Seat},
    replies::*,
    tasks::{
        DispatchInput, MutationResult, RunnerCapability, SessionBinding, Task, TaskComment,
        TaskEvent, TaskMutation,
    },
};
use serde::Serialize;
use std::{
    sync::{
        Arc,
        atomic::{AtomicU8, AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot};

#[cfg(test)]
#[path = "../tests/common/mod.rs"]
pub(crate) mod clock_fixtures;

/// An operation is handed its job's byte reservation so it can free it before
/// it answers: a caller that sends its next request as soon as one answers
/// must find the budget free again.
type Operation = Box<dyn FnOnce(&mut DomainRepository, OwnedSemaphorePermit) + Send>;
enum ReceiverPolicy {
    CancelIfDropped,
    RetainEnqueuedInvalidation,
}

#[cfg(test)]
#[path = "../tests/matrix_invalidation/worker.rs"]
mod matrix_invalidation_tests;

enum Job {
    Run {
        operation: Operation,
        _bytes: OwnedSemaphorePermit,
    },
    Shutdown {
        reply: oneshot::Sender<()>,
        probe: Option<Arc<Probe>>,
    },
}

#[cfg(test)]
mod shutdown_tests {
    use super::*;

    async fn held_field_drop(phase: Phase) {
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("state");
        let store = DomainStore::start(DomainRepository::open(&state).unwrap(), 1).unwrap();
        let (probe, reached, resume) = Probe::paused(phase);
        let attempt = {
            let store = store.clone();
            let probe = probe.clone();
            tokio::spawn(async move { store.shutdown_tracked(Some(probe)).await })
        };
        tokio::time::timeout(Duration::from_secs(2), reached)
            .await
            .unwrap()
            .unwrap();
        let (result, outcome) = attempt.await.unwrap();
        assert!(matches!(result, Err(Error::OutcomeUnknown)));
        assert_eq!(outcome, ShutdownOutcome::ReplyTimedOut);
        let snapshot = probe.snapshot(outcome);
        assert!(snapshot.connection_drop_started_us.is_some());
        #[cfg(windows)]
        {
            let caller = Probe::new();
            caller.observe_domain_writer();
            let crate::NativeWriterObservation::Measured {
                process_id: caller_pid,
                thread_id: caller_tid,
                ..
            } = caller.snapshot(outcome).native_writer
            else {
                panic!("actual Windows caller query unavailable");
            };
            assert!(matches!(snapshot.native_writer,
                crate::NativeWriterObservation::Measured { process_id, thread_id, .. }
                    if process_id == caller_pid && thread_id != caller_tid));
        }
        #[cfg(not(windows))]
        assert_eq!(
            snapshot.native_writer,
            crate::NativeWriterObservation::Unsupported
        );
        assert_eq!(snapshot.ownership_drop_finished_us, None);
        assert_eq!(snapshot.drop_finished_us, None);
        assert_eq!(snapshot.acknowledgement_started_us, None);
        if phase == Phase::ConnectionDropStarted {
            assert_eq!(snapshot.sqlite_close_entered_us, None);
            assert_eq!(snapshot.connection_drop_finished_us, None);
            assert_eq!(snapshot.ownership_drop_started_us, None);
        } else if phase == Phase::SqliteCloseEntered {
            assert!(snapshot.sqlite_close_entered_us.is_some());
            assert_eq!(snapshot.connection_drop_finished_us, None);
            assert_eq!(snapshot.ownership_drop_started_us, None);
        } else {
            assert!(snapshot.sqlite_close_entered_us.is_some());
            assert!(snapshot.connection_drop_finished_us.is_some());
            assert!(snapshot.ownership_drop_started_us.is_some());
        }
        // The actual original ownership file remains locked even after the
        // connection has dropped. This is not inferred from a phase alone.
        assert!(matches!(DomainRepository::open(&state), Err(Error::Locked)));
        resume.send(()).unwrap();
        closed(&store).await;
        let reopened = DomainRepository::open(&state).unwrap();
        drop(reopened);
        let later = probe.snapshot(outcome);
        assert_eq!(later.native_writer, snapshot.native_writer);
        let ordered = [
            later.worker_picked_up_us,
            later.drop_started_us,
            later.connection_drop_started_us,
            later.sqlite_close_entered_us,
            later.connection_drop_finished_us,
            later.ownership_drop_started_us,
            later.ownership_drop_finished_us,
            later.drop_finished_us,
            later.acknowledgement_started_us,
        ]
        .map(Option::unwrap);
        assert!(ordered.windows(2).all(|pair| pair[0] <= pair[1]));
        assert_eq!(later.acknowledgement_sent_us, None);
        assert_eq!(snapshot.ownership_drop_finished_us, None);
        assert_eq!(snapshot.outcome, ShutdownOutcome::ReplyTimedOut);
    }

    #[tokio::test]
    async fn native_domain_shutdown_connection_drop() {
        held_field_drop(Phase::ConnectionDropStarted).await;
    }

    #[tokio::test]
    async fn native_domain_shutdown_ownership_drop() {
        held_field_drop(Phase::OwnershipDropStarted).await;
    }

    #[tokio::test]
    async fn native_domain_shutdown_sqlite_close_entry() {
        held_field_drop(Phase::SqliteCloseEntered).await;
    }

    #[tokio::test]
    async fn native_domain_shutdown_is_observable_on_return() {
        // The invariant the health read depends on (found on a loaded
        // runner as /health reporting ok after shutdown returned): the
        // moment shutdown() resolves, the closed word writer_open() reads
        // must already be false. A tight loop, not a race window: a
        // regression that reorders drop(rx) after reply.send fails here
        // deterministically, every iteration.
        for _ in 0..200 {
            let root = tempfile::tempdir().unwrap();
            let state = root.path().join("state");
            let store = DomainStore::start(DomainRepository::open(&state).unwrap(), 16).unwrap();
            store.shutdown().await.unwrap();
            assert!(
                !store.writer_open(),
                "shutdown() returned while the writer word was still open"
            );
        }
    }

    async fn closed(store: &DomainStore) {
        tokio::time::timeout(Duration::from_secs(2), store.tx.closed())
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn native_domain_shutdown_queue() {
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("state");
        let store = DomainStore::start(DomainRepository::open(&state).unwrap(), 1).unwrap();
        let (entered, reached) = oneshot::channel();
        let (resume, paused) = std::sync::mpsc::channel();
        store
            .tx
            .try_send(Job::Run {
                operation: Box::new(move |_, _| {
                    let _ = entered.send(());
                    let _ = paused.recv_timeout(Duration::from_secs(6));
                }),
                _bytes: store.bytes.clone().try_acquire_owned().unwrap(),
            })
            .unwrap_or_else(|_| panic!("test operation was not admitted"));
        tokio::time::timeout(Duration::from_secs(2), reached)
            .await
            .unwrap()
            .unwrap();
        let (result, snapshot) = store.shutdown_observed().await;
        assert!(matches!(result, Err(Error::OutcomeUnknown)));
        assert_eq!(snapshot.outcome, ShutdownOutcome::ReplyTimedOut);
        assert!(snapshot.enqueue_observed_us.is_some());
        assert!(snapshot.caller_finished_us.is_some());
        assert_eq!(snapshot.worker_picked_up_us, None);
        assert_eq!(snapshot.drop_started_us, None);
        assert_eq!(snapshot.sqlite_close_entered_us, None);
        assert_eq!(
            snapshot.native_writer,
            crate::NativeWriterObservation::Unobserved
        );
        assert!(matches!(DomainRepository::open(&state), Err(Error::Locked)));
        resume.send(()).unwrap();
        // Observe cleanup of the ORIGINAL queued job, never retry shutdown to
        // turn its unknown verdict into success.
        closed(&store).await;
        DomainRepository::open(&state).unwrap();

        // A queue with no receiving worker exercises the unchanged enqueue
        // deadline separately, without attributing any repository outcome.
        let (tx, rx) = mpsc::channel(1);
        let full = DomainStore {
            tx,
            bytes: Arc::new(Semaphore::new(1)),
            progress: Arc::new(Progress::default()),
        };
        let (reply, _) = oneshot::channel();
        full.tx
            .try_send(Job::Shutdown { reply, probe: None })
            .unwrap_or_else(|_| panic!("test queue was not filled"));
        let (result, snapshot) = full.shutdown_observed().await;
        assert!(matches!(result, Err(Error::OutcomeUnknown)));
        assert_eq!(snapshot.outcome, ShutdownOutcome::EnqueueTimedOut);
        assert_eq!(snapshot.enqueue_observed_us, None);
        assert_eq!(snapshot.worker_picked_up_us, None);
        drop(rx);
        assert_eq!(
            snapshot.native_writer,
            crate::NativeWriterObservation::Unobserved
        );
    }

    /// The two `OutcomeUnknown` cases must be distinguishable: a command the
    /// writer had begun versus one still queued when the reply bound expired
    /// (accepted design §1.4). Neither is a retryable success; the bit is a
    /// diagnosis only. Note the tail: `shutdown()` drains the queue and
    /// closes the writer (no `Shutdown` was enqueued otherwise, so a bare
    /// channel-close wait could not resolve).
    #[tokio::test]
    async fn native_domain_unknown_reports_dequeue() {
        // Case 1: the writer is parked inside an earlier job, so this command
        // is still queued when its two-second reply bound expires.
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("state");
        let store = DomainStore::start(DomainRepository::open(&state).unwrap(), 2).unwrap();
        let (entered, reached) = oneshot::channel();
        let (resume, paused) = std::sync::mpsc::channel::<()>();
        store
            .tx
            .try_send(Job::Run {
                operation: Box::new(move |_, _| {
                    let _ = entered.send(());
                    let _ = paused.recv_timeout(Duration::from_secs(6));
                }),
                _bytes: store.bytes.clone().try_acquire_owned().unwrap(),
            })
            .unwrap_or_else(|_| panic!("parking job was not admitted"));
        tokio::time::timeout(Duration::from_secs(2), reached)
            .await
            .unwrap()
            .unwrap();
        let queued = store
            .call_with_policy(1, ReceiverPolicy::CancelIfDropped, |_| Ok(()))
            .await;
        assert!(matches!(queued, Err(Error::OutcomeUnknown)));
        assert_eq!(
            store.last_unknown_dequeued(),
            Some(false),
            "a command behind a parked writer must not be reported as dequeued"
        );
        // The command is NOT withdrawn: the writer runs it once released, so
        // the outcome genuinely remains unknown rather than "not executed".
        resume.send(()).unwrap();
        store.shutdown().await.unwrap();

        // Case 2: the writer begins this command and it outlives the bound.
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("state");
        let store = DomainStore::start(DomainRepository::open(&state).unwrap(), 1).unwrap();
        let running = store
            .call_with_policy(1, ReceiverPolicy::CancelIfDropped, |_| {
                std::thread::sleep(Duration::from_secs(3));
                Ok(())
            })
            .await;
        assert!(matches!(running, Err(Error::OutcomeUnknown)));
        assert_eq!(
            store.last_unknown_dequeued(),
            Some(true),
            "a command the writer had begun must be reported as dequeued"
        );
        store.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn native_domain_shutdown_phases() {
        for phase in [Phase::DropStarted, Phase::AcknowledgementStarted] {
            let root = tempfile::tempdir().unwrap();
            let state = root.path().join("state");
            let store = DomainStore::start(DomainRepository::open(&state).unwrap(), 1).unwrap();
            let (probe, reached, resume) = Probe::paused(phase);
            let attempt = {
                let store = store.clone();
                let probe = probe.clone();
                tokio::spawn(async move { store.shutdown_tracked(Some(probe)).await })
            };
            tokio::time::timeout(Duration::from_secs(2), reached)
                .await
                .unwrap()
                .unwrap();
            let (result, outcome) = attempt.await.unwrap();
            let snapshot = probe.snapshot(outcome);
            assert!(matches!(result, Err(Error::OutcomeUnknown)));
            assert_eq!(outcome, ShutdownOutcome::ReplyTimedOut);
            assert!(snapshot.worker_picked_up_us.is_some());
            assert!(snapshot.drop_started_us.is_some());
            assert_eq!(snapshot.acknowledgement_sent_us, None);
            if phase == Phase::DropStarted {
                assert_eq!(snapshot.drop_finished_us, None);
                assert_eq!(snapshot.acknowledgement_started_us, None);
                assert!(matches!(DomainRepository::open(&state), Err(Error::Locked)));
            } else {
                assert!(snapshot.drop_finished_us.is_some());
                assert!(snapshot.acknowledgement_started_us.is_some());
            }
            resume.send(()).unwrap();
            closed(&store).await;
            DomainRepository::open(&state).unwrap();
            // The original caller timed out: sending to its dropped receiver
            // cannot become an observed successful acknowledgement afterward.
            assert_eq!(probe.snapshot(outcome).acknowledgement_sent_us, None);
            assert_eq!(snapshot.outcome, ShutdownOutcome::ReplyTimedOut);
        }
    }
}

#[cfg(test)]
mod budget_tests {
    use super::*;

    /// A caller that sends its next request the moment one answers must find
    /// the budget free again. The writer used to answer first and free the
    /// reservation after, so on a loaded runner a call made right after a
    /// full-budget graph transaction failed with Busy.
    #[tokio::test]
    async fn native_domain_budget_is_free_when_a_call_answers() {
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("state");
        let store = DomainStore::start(DomainRepository::open(&state).unwrap(), 16).unwrap();
        let full = store.bytes.available_permits();
        for _ in 0..200 {
            store.call(full as u32, |_| Ok(())).await.unwrap();
            assert_eq!(store.bytes.available_permits(), full);
        }
        store.shutdown().await.unwrap();
    }
}

#[cfg(test)]
mod clock_tests {
    use super::*;
    use clock_fixtures::{proof, registration, request, resource};
    use serde_json::json;
    fn now() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64
    }

    fn owned_fixture(root: &std::path::Path) -> (DomainRepository, RunnerCapability) {
        owned_fixture_with_attachment(root, false)
    }
    fn owned_fixture_with_attachment(
        root: &std::path::Path,
        attachment: bool,
    ) -> (DomainRepository, RunnerCapability) {
        let mut db = DomainRepository::open(&root.join("state")).unwrap();
        db.register(&registration()).unwrap();
        let pool = resource("pool", "seat", 100);
        db.put_resource(&pool).unwrap();
        let proof = proof(&request("request", "Worker", &pool, 10));
        let e = db.admit(&proof, 1000).unwrap();
        db.approve("approve", &proof, 1000).unwrap();
        let effect = db.claim_effect().unwrap().unwrap();
        db.observe_effect(
            &effect.id,
            effect.fence,
            &EffectOutcome::Applied {
                receipt: "offline".into(),
            },
        )
        .unwrap();
        db.observe_matrix_transport(
            &hagency_core::replies::MatrixTransportObservation {
                engagement_id: e.id.clone(),
                registration_generation: 1,
                generation: 1,
                sender_mxid: "@worker:example.test".into(),
                device_id: "DEVICE".into(),
            },
            now(),
        )
        .unwrap();
        db.observe_matrix_room(
            &hagency_core::replies::MatrixRoomObservation {
                engagement_id: e.id.clone(),
                registration_generation: 1,
                transport_generation: 1,
                room_id: "!project:example.test".into(),
                generation: 1,
                privacy: hagency_core::replies::RoomPrivacy::Group {},
                joined: std::collections::BTreeSet::from([
                    "@worker:example.test".into(),
                    "@owner:example.test".into(),
                ]),
                invite_only: true,
                encrypted: attachment,
            },
            now(),
        )
        .unwrap();
        db.resolve_verified_matrix_session(
            &SessionBinding {
                id: "session".into(),
                engagement_id: e.id,
                room_id: "!project:example.test".into(),
                thread_root: None,
            },
            now(),
        )
        .unwrap();
        db.register_workspace("work").unwrap();
        db.create_canonical_task("task", "session", "Receipt loss", now())
            .unwrap();
        let input = DispatchInput {
            id: "dispatch".into(),
            session_id: "session".into(),
            task_id: Some("task".into()),
            resources: vec![hagency_core::tasks::ResourceLease {
                id: "work".into(),
                exclusive: true,
            }],
            payload: json!({"instruction":"offline"}),
        };
        if attachment {
            use hagency_core::{attachments::*, ingress::MatrixEventObservation};
            let event = MatrixAttachmentObservation {
                event: MatrixEventObservation {
                    scope: db.matrix_ingress_scope("session").unwrap(),
                    event: InboundMessage {
                        server_name: "example.test".into(),
                        room_id: "!project:example.test".into(),
                        event_id: "$receive".into(),
                        sender_mxid: "@owner:example.test".into(),
                        thread_root: None,
                        body: "untrusted file".into(),
                        kind: "m.file".into(),
                        origin_ts: now(),
                    },
                    mentions: std::collections::BTreeSet::from(["@worker:example.test".into()]),
                    encrypted: true,
                },
                metadata: AttachmentMetadata {
                    filename: "input.bin".into(),
                    mime_type: None,
                    declared_size: Some(3),
                },
                sdk_identity: "1".repeat(64),
                manifest_id: "2".repeat(64),
                content_digest: "3".repeat(64),
            };
            let receipt = db.admit_matrix_attachment(&event, now()).unwrap();
            db.enqueue_inbox_dispatch(&input, &[receipt.sequence])
                .unwrap();
        } else {
            db.enqueue_dispatch(&input).unwrap();
        }
        let cap = db
            .claim_dispatch("host", now(), 60_000, 60_000, 1)
            .unwrap()
            .unwrap();
        (db, cap)
    }

    pub(super) fn approval_fixture(
        root: &std::path::Path,
    ) -> (
        DomainRepository,
        RunnerCapability,
        hagency_core::approvals::HostApprovalContext,
    ) {
        approval_fixture_mode(root, true)
    }
    pub(super) fn approval_fixture_mode(
        root: &std::path::Path,
        started: bool,
    ) -> (
        DomainRepository,
        RunnerCapability,
        hagency_core::approvals::HostApprovalContext,
    ) {
        use hagency_core::approvals::*;
        let (mut db, cap) = owned_fixture(root);
        if started {
            db.start_dispatch(&cap, now()).unwrap();
        }
        let inspect = rusqlite::Connection::open(root.join("state/domain.sqlite3")).unwrap();
        let engagement_id: String = inspect
            .query_row(
                "SELECT engagement_id FROM runner_sessions WHERE id='session'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        db.observe_approval_room(
            &ApprovalRoomObservation {
                engagement_id,
                registration_generation: 1,
                generation: 1,
                room_id: "!private:example.test".into(),
                device_id: "APPROVAL_DEVICE".into(),
                joined: std::collections::BTreeSet::from([
                    "@owner:example.test".into(),
                    "@approval:example.test".into(),
                ]),
                invite_only: true,
                encrypted: true,
                available: true,
            },
            now(),
        )
        .unwrap();
        let context = HostApprovalContext {
            id: "clock_context".into(),
            connection_id: "clock_connection".into(),
            thread_id: "thread".into(),
            turn_id: "turn".into(),
            workspace_resource: "work".into(),
            workspace: "/work/clock".into(),
            windows_paths: false,
            environment_id: None,
            may_write: true,
            yolo: false,
        };
        (db, cap, context)
    }

    pub(super) fn approval_input(expires_at: u64) -> hagency_core::approvals::HostApprovalRequest {
        use hagency_core::approvals::*;
        HostApprovalRequest {
            context_id: "clock_context".into(),
            upstream_id: ApprovalRpcId::Number(1),
            item_id: "item".into(),
            method: "item/commandExecution/requestApproval".into(),
            params: json!({"threadId":"thread","turnId":"turn","itemId":"item","command":"touch result","cwd":"/work/clock"}),
            expires_at,
        }
    }

    #[test]
    fn native_approval_transaction_clock_owned() {
        use hagency_core::approvals::*;
        let root = tempfile::tempdir().unwrap();
        let (mut db, cap, context) = approval_fixture(root.path());
        let inspect = rusqlite::Connection::open(root.path().join("state/domain.sqlite3")).unwrap();
        inspect.busy_timeout(Duration::ZERO).unwrap();
        // Every production closure is invoked with the original transaction
        // physically excluding another Immediate writer on this exact database.
        let sampled = std::cell::Cell::new(0);
        let clock = || {
            let error = inspect.execute_batch("BEGIN IMMEDIATE").unwrap_err();
            assert_eq!(
                error.sqlite_error_code(),
                Some(rusqlite::ErrorCode::DatabaseBusy)
            );
            sampled.set(sampled.get() + 1);
            Ok(now())
        };
        db.bind_approval_context_clock(&cap, &context, clock)
            .unwrap();
        let pending = db
            .request_owner_approval_clock(&cap, &approval_input(now() + 60_000), clock)
            .unwrap();
        let card = db.private_approval(&pending.id, now()).unwrap();
        let verdict = OwnerVerdictObservation {
            request_id: pending.id.clone(),
            request_digest: card.digest,
            binding_generation: card.binding_generation,
            server_name: "example.test".into(),
            room_id: card.room_id,
            sender_mxid: card.owner_mxid,
            event_id: "$clock".into(),
            encrypted: true,
            choice: ApprovalChoice::Once,
        };
        let sdk = ApprovalVerdictInput {
            target: db.approval_intake_target(&pending.id, now()).unwrap(),
            verdict: verdict.clone(),
            source_digest: "a".repeat(64),
        };
        db.observe_owner_verdict_clock(&verdict, clock).unwrap();
        // SDK admission still acquires the physical transaction before its
        // current-target check rejects this already-decided request.
        assert!(matches!(
            db.admit_approval_verdict_clock(&sdk, clock),
            Err(Error::RunnerAuthority)
        ));
        let application = db
            .consume_owner_approval_clock(&cap, &pending.id, clock)
            .unwrap();
        db.observe_approval_application_clock(
            &ApprovalApplicationObservation {
                application,
                outcome: ApplicationOutcome::Unknown,
                evidence: "original owner cannot establish application".into(),
            },
            clock,
        )
        .unwrap();
        assert_eq!(sampled.get(), 6);
        // No transaction remains held after any success or refusal.
        inspect.execute_batch("BEGIN IMMEDIATE; ROLLBACK").unwrap();
    }

    #[tokio::test]
    async fn native_approval_clock_after_queue() {
        let root = tempfile::tempdir().unwrap();
        let (mut db, cap, context) = approval_fixture(root.path());
        db.bind_approval_context(&cap, &context, now()).unwrap();
        let store = DomainStore::start(db, 16).unwrap();
        let (entered, ready) = oneshot::channel();
        let (release, gate) = std::sync::mpsc::channel();
        let blocking = store.clone();
        let blocker = tokio::spawn(async move {
            blocking
                .call(1, move |_| {
                    let _ = entered.send(());
                    gate.recv_timeout(Duration::from_secs(1))
                        .map_err(|_| Error::Unavailable)?;
                    Ok(())
                })
                .await
        });
        ready.await.unwrap();
        let deadline = now() + 150;
        let input = approval_input(deadline);
        let queued = store.request_owner_approval(cap, input);
        tokio::pin!(queued);
        assert!(
            tokio::time::timeout(Duration::from_millis(20), &mut queued)
                .await
                .is_err()
        );
        assert_eq!(
            store.tx.capacity(),
            15,
            "actual bounded queue retains this command"
        );
        assert!(now() < deadline);
        tokio::time::sleep(Duration::from_millis(deadline.saturating_sub(now()) + 20)).await;
        release.send(()).unwrap();
        blocker.await.unwrap().unwrap();
        assert!(matches!(queued.await, Err(Error::RunnerAuthority)));
        let inspect = rusqlite::Connection::open(root.path().join("state/domain.sqlite3")).unwrap();
        let requests: u64 = inspect
            .query_row("SELECT COUNT(*) FROM owner_approvals", [], |r| r.get(0))
            .unwrap();
        assert_eq!(requests, 0);
        store.shutdown().await.unwrap();
    }





    #[tokio::test]
    async fn native_stopped_inspection_queue_reply_loss() {
        for committed in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let (mut db, cap) = owned_fixture(root.path());
            let admission = db.owned_dispatch_scope(&cap, now()).unwrap();
            let scope = db
                .start_owned_dispatch(&cap, admission.fingerprint(), now())
                .unwrap();
            db.observe_owned_failure(&cap, crate::OwnedFailure::Protocol, now())
                .unwrap();
            let inventory = json!({"profile":"stopped-content-inventory-v1","root":{"store_fixture":true},"entries":[]});
            let store = DomainStore::start(db, 16).unwrap();
            let (entered, ready) = oneshot::channel();
            let (release, gate) = std::sync::mpsc::channel();
            let worker = store.clone();
            let original = (cap.clone(), scope.clone(), inventory.clone());
            let withheld = tokio::spawn(async move {
                worker
                    .call(1, move |db| {
                        if committed {
                            db.record_owned_stop_inspection(
                                &original.0,
                                &original.1,
                                &original.2,
                                now(),
                            )?;
                        }
                        let _ = entered.send(());
                        gate.recv_timeout(Duration::from_secs(4))
                            .map_err(|_| Error::Unavailable)?;
                        Ok(())
                    })
                    .await
            });
            ready.await.unwrap();
            if !committed {
                assert!(matches!(
                    store
                        .record_owned_stop_inspection(cap.clone(), scope.clone(), inventory.clone())
                        .await,
                    Err(Error::OutcomeUnknown)
                ));
            }
            assert!(matches!(
                withheld.await.unwrap(),
                Err(Error::OutcomeUnknown)
            ));
            release.send(()).unwrap();
            let before = store
                .owned_stop_inspection(cap.dispatch_id.clone(), cap.fence)
                .await
                .unwrap();
            assert_eq!(before.is_some(), committed);
            let digest = store
                .record_owned_stop_inspection(cap.clone(), scope, inventory)
                .await
                .unwrap();
            let after = store
                .owned_stop_inspection(cap.dispatch_id.clone(), cap.fence)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(after["digest"], digest);
            if let Some(before) = before {
                assert_eq!(after, before);
            }
            store.shutdown().await.unwrap();
            let db = DomainRepository::open(&root.path().join("state")).unwrap();
            assert_eq!(
                db.owned_stop_inspection(&cap.dispatch_id, cap.fence)
                    .unwrap(),
                Some(after)
            );
        }
    }





}
#[derive(Clone)]
pub struct DomainStore {
    tx: mpsc::Sender<Job>,
    bytes: Arc<Semaphore>,
    progress: Arc<Progress>,
}
/// Queue-position diagnostic for a bounded reply wait (accepted design §1.1:
/// one monotonic ticket counter plus one "which ticket is running now" cell).
/// These values are observations, never execution authority: nothing here may
/// release a lease, mark a task Done or authorize a retry. `started` holds the
/// running job's ticket + 1 so a default-initialised cell means "no job begun
/// yet".
#[derive(Default)]
struct Progress {
    next: AtomicU64,
    started: AtomicU64,
    /// 0 = no `Error::OutcomeUnknown` recorded, 1 = the job was dequeued,
    /// 2 = it had not been dequeued when the reply bound expired.
    last_unknown: AtomicU8,
}
impl Progress {
    fn unknown_dequeued(&self) -> Option<bool> {
        match self.last_unknown.load(Ordering::Acquire) {
            1 => Some(true),
            2 => Some(false),
            _ => None,
        }
    }
}
const MAX_COMMAND_WEIGHT: usize = 64 * 1024;

struct ByteCount(usize);

impl std::io::Write for ByteCount {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 = self.0.saturating_add(bytes.len());
        if self.0 > MAX_COMMAND_WEIGHT {
            return Err(std::io::Error::other("domain command exceeds 64 KiB"));
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn weight(value: &impl Serialize) -> Result<u32, Error> {
    let mut count = ByteCount(0);
    if let Err(error) = serde_json::to_writer(&mut count, value) {
        if count.0 > MAX_COMMAND_WEIGHT {
            return Err(hagency_core::InvalidInput("domain command exceeds 64 KiB").into());
        }
        return Err(error.into());
    }
    Ok(count.0.max(1) as u32)
}
#[test]
fn command_weight_counts_encoded_bytes_up_to_the_queue_limit() {
    struct UnreachedAfterLimit;
    impl Serialize for UnreachedAfterLimit {
        fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
            panic!("oversized command must short-circuit before serializing trailing fields");
        }
    }
    struct FailingSerialize;
    impl Serialize for FailingSerialize {
        fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
            Err(serde::ser::Error::custom("broken payload"))
        }
    }

    let value = ("引号", "\n", vec![1, 23]);
    assert_eq!(
        weight(&value).unwrap() as usize,
        serde_json::to_vec(&value).unwrap().len()
    );
    let limit = MAX_COMMAND_WEIGHT;
    assert_eq!(weight(&"a".repeat(limit - 2)).unwrap() as usize, limit);
    assert!(matches!(weight(&"a".repeat(limit - 1)), Err(Error::Invalid(_))));
    assert!(matches!(
        weight(&("a".repeat(limit), UnreachedAfterLimit)),
        Err(Error::Invalid(_))
    ));
    assert!(!matches!(weight(&FailingSerialize), Err(Error::Invalid(_))));
}

fn writer_time() -> Result<u64, Error> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_millis()).ok())
        .ok_or(Error::Unavailable)
}
impl DomainStore {
    /// Host-only logical scope. No runtime command or HTTP projection exposes it.
    pub async fn owned_dispatch_scope(
        &self,
        cap: RunnerCapability,
    ) -> Result<crate::OwnedDispatchScope, Error> {
        self.call(weight(&cap)?, move |db| {
            db.owned_dispatch_scope(&cap, writer_time()?)
        })
        .await
    }
    pub async fn start_owned_dispatch(
        &self,
        cap: RunnerCapability,
        expected: String,
    ) -> Result<crate::OwnedDispatchScope, Error> {
        self.call(weight(&(&cap, &expected))?, move |db| {
            db.start_owned_clock(&cap, &expected, writer_time)
        })
        .await
    }
    pub async fn check_owned_dispatch(
        &self,
        cap: RunnerCapability,
        expected: String,
    ) -> Result<Task, Error> {
        self.call(weight(&(&cap, &expected))?, move |db| {
            db.check_owned_clock(&cap, &expected, writer_time)
        })
        .await
    }
    /// Original stopped owner only; neither runtime output nor status JSON.
    pub async fn record_owned_stop_inspection(
        &self,
        cap: RunnerCapability,
        scope: crate::OwnedDispatchScope,
        inventory: serde_json::Value,
    ) -> Result<String, Error> {
        let size = weight(&(&cap, scope.queue_value(), &inventory))?;
        self.call(size, move |db| {
            db.record_owned_stop_inspection(&cap, &scope, &inventory, writer_time()?)
        })
        .await
    }
    pub async fn owned_stop_inspection(
        &self,
        id: String,
        fence: u64,
    ) -> Result<Option<serde_json::Value>, Error> {
        self.call(weight(&(&id, fence))?, move |db| {
            db.owned_stop_inspection(&id, fence)
        })
        .await
    }
    pub async fn observe_owned_failure(
        &self,
        cap: RunnerCapability,
        failure: crate::OwnedFailure,
    ) -> Result<crate::OwnedObservation, Error> {
        self.call(weight(&(&cap, &failure))?, move |db| {
            db.observe_owned_failure(&cap, failure, writer_time()?)
        })
        .await
    }
    pub async fn observe_approval_room(
        &self,
        input: hagency_core::approvals::ApprovalRoomObservation,
    ) -> Result<(), Error> {
        self.call(weight(&input)?, move |db| {
            db.observe_approval_room(&input, writer_time()?)
        })
        .await
    }
    pub async fn bind_approval_context(
        &self,
        cap: RunnerCapability,
        input: hagency_core::approvals::HostApprovalContext,
    ) -> Result<(), Error> {
        self.call(weight(&input)?, move |db| {
            db.bind_approval_context_clock(&cap, &input, writer_time)
        })
        .await
    }
    pub async fn request_owner_approval(
        &self,
        cap: RunnerCapability,
        input: hagency_core::approvals::HostApprovalRequest,
    ) -> Result<hagency_core::approvals::ApprovalSummary, Error> {
        self.call(weight(&input)?, move |db| {
            db.request_owner_approval_clock(&cap, &input, writer_time)
        })
        .await
    }
    pub async fn observe_owner_verdict(
        &self,
        input: hagency_core::approvals::OwnerVerdictObservation,
    ) -> Result<hagency_core::approvals::ApprovalSummary, Error> {
        self.call(weight(&input)?, move |db| {
            db.observe_owner_verdict_clock(&input, writer_time)
        })
        .await
    }
    /// The owner never answered in time: the host denies the pending request
    /// before any response byte (ADR046 amendment). Idempotent per request; a
    /// row another path already decided is refused with `Error::State`.
    pub async fn deny_for_owner_wait_expiry(
        &self,
        request_id: String,
        owner_expires_at: u64,
    ) -> Result<hagency_core::approvals::ApprovalSummary, Error> {
        self.call(weight(&request_id)? + 8, move |db| {
            db.deny_for_owner_wait_expiry_clock(&request_id, owner_expires_at, writer_time)
        })
        .await
    }
    pub async fn consume_owner_approval(
        &self,
        cap: RunnerCapability,
        id: String,
    ) -> Result<hagency_core::approvals::ApprovalApplication, Error> {
        self.call(weight(&id)?, move |db| {
            db.consume_owner_approval_clock(&cap, &id, writer_time)
        })
        .await
    }
    pub async fn observe_approval_application(
        &self,
        input: hagency_core::approvals::ApprovalApplicationObservation,
    ) -> Result<hagency_core::approvals::ApprovalSummary, Error> {
        self.call(weight(&input)?, move |db| {
            db.observe_approval_application_clock(&input, writer_time)
        })
        .await
    }
    pub async fn approval_summary(
        &self,
        id: String,
    ) -> Result<hagency_core::approvals::ApprovalSummary, Error> {
        self.call(weight(&id)?, move |db| db.approval_summary(&id))
            .await
    }
    /// The PC-C3 by-task lookup (ADR-064 amendment): task → live dispatch →
    /// context → newest approval at the live fence. Read-only, one row.
    pub async fn approval_for_task(
        &self,
        task: String,
    ) -> Result<Option<hagency_core::approvals::ApprovalSummary>, Error> {
        self.call(weight(&task)?, move |db| db.approval_for_task(&task))
            .await
    }
    /// The runner's own read leg (ADR-064 amendment, PC-C3): the by-task
    /// lookup, gated on the presented capability so the agent can only read
    /// the approval of the task its own dispatch holds.
    pub async fn approval_for_runner(
        &self,
        cap: RunnerCapability,
    ) -> Result<Option<hagency_core::approvals::ApprovalSummary>, Error> {
        self.call(weight(&cap)?, move |db| {
            db.approval_for_runner_clock(&cap, writer_time)
        })
        .await
    }
    /// The C2a bounded read (ADR-138): one worker job per page, the same
    /// `after`/`limit` contract as `engagements`, with the 1..=100 cap
    /// enforced inside the store so no console caller can widen it.
    pub async fn approvals(
        &self,
        after: String,
        limit: usize,
    ) -> Result<Vec<serde_json::Value>, Error> {
        self.call(weight(&after)?, move |db| db.approvals(&after, limit))
            .await
    }
    pub async fn private_approval(
        &self,
        id: String,
    ) -> Result<hagency_core::approvals::PrivateApproval, Error> {
        self.call(weight(&id)?, move |db| {
            db.private_approval(&id, writer_time()?)
        })
        .await
    }
    pub async fn private_approval_card(
        &self,
        id: String,
        owner_expires_at: u64,
    ) -> Result<crate::PrivateApprovalCard, Error> {
        self.call(weight(&id)? + 8, move |db| {
            db.private_approval_card_clock(&id, owner_expires_at, writer_time)
        })
        .await
    }
    /// Retains the original opaque packet across a queued fresh comparison.
    pub async fn check_private_approval_card(
        &self,
        card: Arc<crate::PrivateApprovalCard>,
    ) -> Result<(), Error> {
        self.call(weight(card.content())?, move |db| {
            db.check_private_approval_card_clock(&card, writer_time)
        })
        .await
    }
    pub async fn revoke_approval_grant(&self, id: String) -> Result<(), Error> {
        self.call(weight(&id)?, move |db| db.revoke_approval_grant(&id))
            .await
    }
    pub async fn approval_grants(
        &self,
        engagement: String,
        after: String,
        limit: u64,
    ) -> Result<Vec<hagency_core::approvals::GrantSummary>, Error> {
        self.call(weight(&(&engagement, &after))?, move |db| {
            db.approval_grants(&engagement, &after, limit)
        })
        .await
    }
    pub async fn matrix_ingress_scope(
        &self,
        session: String,
    ) -> Result<hagency_core::ingress::MatrixIngressScope, Error> {
        self.call(weight(&session)?, move |db| {
            db.matrix_ingress_scope(&session)
        })
        .await
    }
    pub async fn matrix_intake_route(
        &self,
        session: String,
    ) -> Result<hagency_core::replies::ReplyRoute, Error> {
        self.call(weight(&session)?, move |db| {
            db.matrix_intake_route(&session)
        })
        .await
    }
    pub async fn admit_matrix_attachment(
        &self,
        input: hagency_core::attachments::MatrixAttachmentObservation,
    ) -> Result<hagency_core::ingress::MatrixIngressReceipt, Error> {
        self.call(weight(&input)?, move |db| {
            db.admit_matrix_attachment(&input, writer_time()?)
        })
        .await
    }


    pub async fn matrix_transport_state(
        &self,
        engagement: String,
    ) -> Result<Option<MatrixTransportState>, Error> {
        self.call(weight(&engagement)?, move |db| {
            db.matrix_transport_state(&engagement)
        })
        .await
    }
    pub async fn matrix_room_state(
        &self,
        engagement: String,
        room: String,
    ) -> Result<Option<MatrixRoomState>, Error> {
        self.call(weight(&(&engagement, &room))?, move |db| {
            db.matrix_room_state(&engagement, &room)
        })
        .await
    }
    pub async fn invalidate_matrix_transport(
        &self,
        input: MatrixTransportInvalidation,
    ) -> Result<(), Error> {
        self.call_with_policy(
            weight(&input)?,
            ReceiverPolicy::RetainEnqueuedInvalidation,
            move |db| db.invalidate_matrix_transport(&input, writer_time()?),
        )
        .await
    }
    pub async fn observe_matrix_transport(
        &self,
        input: MatrixTransportObservation,
    ) -> Result<(), Error> {
        self.call(weight(&input)?, move |db| {
            db.observe_matrix_transport(&input, writer_time()?)
        })
        .await
    }
    pub async fn observe_matrix_room(&self, input: MatrixRoomObservation) -> Result<(), Error> {
        self.call(weight(&input)?, move |db| {
            db.observe_matrix_room(&input, writer_time()?)
        })
        .await
    }
    pub async fn refresh_matrix_group_room(
        &self,
        input: MatrixRoomObservation,
        expected: Option<MatrixRoomState>,
    ) -> Result<MatrixRoomObservation, Error> {
        self.call(weight(&(&input, &expected))?, move |db| {
            db.refresh_matrix_group_room(&input, expected.as_ref(), writer_time()?)
        })
        .await
    }
    pub async fn invalidate_matrix_room(&self, input: MatrixRoomInvalidation) -> Result<(), Error> {
        let bytes = weight(&input)?;
        self.call_with_policy(
            bytes,
            ReceiverPolicy::RetainEnqueuedInvalidation,
            move |db| db.invalidate_matrix_room(&input, writer_time()?),
        )
        .await
    }

    pub async fn resolve_verified_matrix_session(
        &self,
        input: SessionBinding,
    ) -> Result<SessionBinding, Error> {
        self.call(weight(&input)?, move |db| {
            db.resolve_verified_matrix_session(&input, writer_time()?)
        })
        .await
    }
    pub async fn claim_final_reply(&self, lease_ms: u64) -> Result<Option<ReplyClaim>, Error> {
        self.call(1, move |db| db.claim_final_reply(writer_time()?, lease_ms))
            .await
    }
    pub async fn preview_final_reply(&self, claim: ReplyClaim) -> Result<ReplySend, Error> {
        self.call(
            weight(&(&claim.id, claim.fence, &claim.secret))?,
            move |db| db.preview_final_reply(&claim, writer_time()?),
        )
        .await
    }
    pub async fn validate_final_reply_send(&self, claim: ReplyClaim) -> Result<(), Error> {
        self.call(
            weight(&(&claim.id, claim.fence, &claim.secret))?,
            move |db| db.validate_final_reply_send(&claim, writer_time()?),
        )
        .await
    }
    pub async fn begin_final_reply_send(&self, claim: ReplyClaim) -> Result<ReplySend, Error> {
        self.call(weight(&(&claim.id, &claim.secret))?, move |db| {
            db.begin_final_reply_send(&claim, writer_time()?)
        })
        .await
    }
    pub async fn observe_final_reply(
        &self,
        claim: ReplyClaim,
        input: ReplyDeliveryObservation,
    ) -> Result<ReplyReceipt, Error> {
        self.call(weight(&(&claim.id, &claim.secret, &input))?, move |db| {
            db.observe_final_reply(&claim, &input, writer_time()?)
        })
        .await
    }
    pub async fn cancel_final_reply(&self, id: String) -> Result<ReplyReceipt, Error> {
        self.call(weight(&id)?, move |db| {
            db.cancel_final_reply(&id, writer_time()?)
        })
        .await
    }
    pub async fn reconcile_final_reply(
        &self,
        id: String,
        fence: u64,
        input: ReplyReconciliation,
    ) -> Result<ReplyReceipt, Error> {
        self.call(weight(&(&id, &input))?, move |db| {
            db.reconcile_final_reply(&id, fence, &input, writer_time()?)
        })
        .await
    }
    /// Release a dirty workspace (#27; TS parity: router/src/store.ts:3297).
    /// Refuses `Quarantined` for an unresolved `outcome_unknown` workspace, the
    /// same refusal TS spells `inspection_required`.
    pub async fn clear_workspace_dirty(&self, id: String, now: u64) -> Result<bool, Error> {
        self.call(weight(&(id.as_str(), now))?, move |db| {
            db.clear_workspace_dirty(&id, now)
        })
        .await
    }
    /// The per-agent execution policy read (#27; TS parity:
    /// backend-v2.js:10866-10869).
    pub async fn execution_policy(&self, engagement: String) -> Result<serde_json::Value, Error> {
        self.call(weight(&engagement)?, move |db| {
            db.execution_policy(&engagement)
        })
        .await
    }
    /// The per-agent execution policy write (#27; TS parity:
    /// backend-v2.js:10873-10884). Normalization is the store's single path.
    pub async fn set_execution_policy(
        &self,
        engagement: String,
        policy: Option<serde_json::Value>,
        now: u64,
    ) -> Result<bool, Error> {
        self.call(weight(&(&engagement, &policy, now))?, move |db| {
            db.set_execution_policy(&engagement, policy.as_ref(), now)
        })
        .await
    }
    pub async fn check_runner(&self, cap: RunnerCapability, now: u64) -> Result<(), Error> {
        self.call(weight(&cap)?, move |db| db.check_runner(&cap, now))
            .await
    }
    pub async fn resolve_session(&self, binding: SessionBinding) -> Result<SessionBinding, Error> {
        self.call(weight(&binding)?, move |db| db.resolve_session(&binding))
            .await
    }
    pub async fn ingest_message(
        &self,
        input: InboundMessage,
        targets: Vec<MessageTarget>,
        now: u64,
    ) -> Result<MessageReceipt, Error> {
        input.validate()?;
        self.call(weight(&(&input, &targets))?, move |db| {
            db.ingest_message(&input, &targets, now)
        })
        .await
    }
    pub async fn inbox(
        &self,
        session: String,
        after: u64,
        limit: usize,
        kind: Option<String>,
    ) -> Result<Vec<InboxItem>, Error> {
        self.call(weight(&(&session, &kind))?, move |db| {
            db.inbox(&session, after, limit, kind.as_deref())
        })
        .await
    }
    pub async fn enqueue_inbox_dispatch(
        &self,
        input: DispatchInput,
        sequences: Vec<u64>,
    ) -> Result<(), Error> {
        input.validate()?;
        self.call(weight(&(&input, &sequences))?, move |db| {
            db.enqueue_inbox_dispatch(&input, &sequences)
        })
        .await
    }
    pub async fn runner_inbox(
        &self,
        cap: RunnerCapability,
        after: u64,
        limit: usize,
        now: u64,
    ) -> Result<Vec<InboxItem>, Error> {
        self.call(weight(&cap)?, move |db| {
            db.runner_inbox(&cap, after, limit, now)
        })
        .await
    }
    pub async fn register_session(&self, binding: SessionBinding) -> Result<(), Error> {
        self.call(weight(&binding)?, move |db| db.register_session(&binding))
            .await
    }
    pub async fn register_workspace(&self, id: String) -> Result<(), Error> {
        self.call(weight(&id)?, move |db| db.register_workspace(&id))
            .await
    }
    pub async fn create_canonical_task(
        &self,
        id: String,
        session: String,
        title: String,
        now: u64,
    ) -> Result<Task, Error> {
        self.call(weight(&(&id, &session, &title))?, move |db| {
            db.create_canonical_task(&id, &session, &title, now)
        })
        .await
    }
    pub async fn enqueue_dispatch(&self, input: DispatchInput) -> Result<(), Error> {
        input.validate()?;
        self.call(weight(&input)?, move |db| db.enqueue_dispatch(&input))
            .await
    }
    pub async fn claim_dispatch(
        &self,
        runner: String,
        now: u64,
        lease_ms: u64,
        capability_ms: u64,
        max_live: u32,
    ) -> Result<Option<RunnerCapability>, Error> {
        self.call(weight(&runner)?, move |db| {
            db.claim_dispatch(&runner, now, lease_ms, capability_ms, max_live)
        })
        .await
    }
    /// Historical routing data only; the selected service still authenticates
    /// its exact current operation or historical row independently.
    pub async fn runner_service_engagement(&self, cap: RunnerCapability) -> Result<String, Error> {
        self.call(weight(&cap)?, move |db| db.runner_service_engagement(&cap))
            .await
    }
    pub async fn start_dispatch(
        &self,
        cap: RunnerCapability,
        now: u64,
    ) -> Result<serde_json::Value, Error> {
        self.call(weight(&cap)?, move |db| db.start_dispatch(&cap, now))
            .await
    }
    pub async fn park_dispatch(
        &self,
        cap: RunnerCapability,
        parked: bool,
        now: u64,
    ) -> Result<(), Error> {
        self.call(weight(&cap)?, move |db| db.park_dispatch(&cap, parked, now))
            .await
    }
    pub async fn renew_dispatch(
        &self,
        cap: RunnerCapability,
        now: u64,
        lease_ms: u64,
    ) -> Result<(), Error> {
        self.call(weight(&cap)?, move |db| {
            db.renew_dispatch(&cap, now, lease_ms)
        })
        .await
    }
    pub async fn fail_before_start(
        &self,
        cap: RunnerCapability,
        now: u64,
        retry_ms: u64,
    ) -> Result<(), Error> {
        self.call(weight(&cap)?, move |db| {
            db.fail_before_start(&cap, now, retry_ms)
        })
        .await
    }
    pub async fn complete_dispatch(
        &self,
        cap: RunnerCapability,
        output: serde_json::Value,
        now: u64,
    ) -> Result<(), Error> {
        self.call(weight(&(&cap, &output))?, move |db| {
            db.complete_dispatch(&cap, &output, now)
        })
        .await
    }
    pub async fn record_late_output(
        &self,
        cap: RunnerCapability,
        output: serde_json::Value,
    ) -> Result<(), Error> {
        self.call(weight(&(&cap, &output))?, move |db| {
            db.record_late_output(&cap, &output)
        })
        .await
    }
    pub async fn reconcile_dispatches(&self, now: u64) -> Result<(), Error> {
        self.call(1, move |db| db.reconcile_dispatches(now)).await
    }
    pub async fn stopped_dispatches_for_agent(
        &self,
        engagement: String,
        after: String,
    ) -> Result<serde_json::Value, Error> {
        self.call(weight(&(&engagement, &after))?, move |db| {
            db.stopped_dispatches_for_agent(&engagement, &after)
        })
        .await
    }
    pub async fn begin_outcome_inspection(
        &self,
        engagement: String,
        id: String,
        ttl_ms: u64,
    ) -> Result<serde_json::Value, Error> {
        self.call(weight(&(&engagement, &id))?, move |db| {
            db.begin_outcome_inspection_clock(&engagement, &id, ttl_ms, writer_time)
        })
        .await
    }
    pub async fn resolve_stopped_dispatch(
        &self,
        engagement: String,
        input: crate::OutcomeResolution,
    ) -> Result<serde_json::Value, Error> {
        self.call(weight(&(&engagement, &input))?, move |db| {
            db.resolve_stopped_dispatch_clock(&engagement, &input, writer_time)
        })
        .await
    }
    pub async fn recover_dispatch(
        &self,
        engagement: String,
        original: String,
        replacement: DispatchInput,
        evidence: String,
        now: u64,
    ) -> Result<(), Error> {
        self.call(
            weight(&(&engagement, &original, &replacement, &evidence))?,
            move |db| {
                db.recover_dispatch_for_agent(&engagement, &original, &replacement, &evidence, now)
            },
        )
        .await
    }
    pub async fn runner_task(
        &self,
        cap: RunnerCapability,
        id: String,
        now: u64,
    ) -> Result<Task, Error> {
        self.call(weight(&(&cap, &id))?, move |db| {
            db.runner_task(&cap, &id, now)
        })
        .await
    }
    pub async fn runner_tasks(
        &self,
        cap: RunnerCapability,
        after: String,
        limit: usize,
        now: u64,
    ) -> Result<Vec<Task>, Error> {
        self.call(weight(&(&cap, &after))?, move |db| {
            db.runner_tasks(&cap, &after, limit, now)
        })
        .await
    }
    pub async fn mutate_task(
        &self,
        cap: RunnerCapability,
        id: String,
        call_id: String,
        mutation: TaskMutation,
        now: u64,
    ) -> Result<MutationResult, Error> {
        self.call(weight(&(&cap, &id, &call_id, &mutation))?, move |db| {
            db.mutate_task(&cap, &id, &call_id, &mutation, now)
        })
        .await
    }
    pub async fn runner_comments(
        &self,
        cap: RunnerCapability,
        id: String,
        after: u64,
        limit: usize,
        now: u64,
    ) -> Result<Vec<TaskComment>, Error> {
        self.call(weight(&(&cap, &id))?, move |db| {
            db.runner_comments(&cap, &id, after, limit, now)
        })
        .await
    }
    pub async fn task_events(&self, after: u64, limit: usize) -> Result<Vec<TaskEvent>, Error> {
        self.call(1, move |db| db.task_events(after, limit)).await
    }
    pub fn start(mut repository: DomainRepository, capacity: usize) -> Result<Self, Error> {
        if !(1..=128).contains(&capacity) {
            return Err(hagency_core::InvalidInput("queue capacity must be 1..128").into());
        }
        let (tx, mut rx) = mpsc::channel(capacity);
        let progress = Arc::new(Progress::default());
        std::thread::Builder::new()
            .name("hagency-domain".into())
            .spawn(move || {
                while let Some(job) = rx.blocking_recv() {
                    match job {
                        Job::Run { operation, _bytes: bytes } => operation(&mut repository, bytes),
                        Job::Shutdown { reply, probe } => {
                            mark(&probe, Phase::WorkerPickedUp);
                            mark(&probe, Phase::DropStarted);
                            if let Some(probe) = &probe {
                                repository.drop_observed(probe);
                            } else {
                                drop(repository);
                            }
                            mark(&probe, Phase::DropFinished);
                            // The receiver drops before the reply resolves
                            // the caller: the closed word writer_open() reads
                            // (tx.is_closed()) is observable the moment
                            // shutdown() returns, never a tick late.
                            drop(rx);
                            mark(&probe, Phase::AcknowledgementStarted);
                            if reply.send(()).is_ok() {
                                mark(&probe, Phase::AcknowledgementSent);
                            }
                            return;
                        }
                    }
                }
            })?;
        Ok(Self {
            tx,
            bytes: Arc::new(Semaphore::new(8 * 1024 * 1024)),
            progress,
        })
    }
    pub(crate) async fn call<T: Send + 'static>(
        &self,
        bytes: u32,
        operation: impl FnOnce(&mut DomainRepository) -> Result<T, Error> + Send + 'static,
    ) -> Result<T, Error> {
        self.call_with_policy(bytes, ReceiverPolicy::CancelIfDropped, operation)
            .await
    }
    async fn call_with_policy<T: Send + 'static>(
        &self,
        bytes: u32,
        policy: ReceiverPolicy,
        operation: impl FnOnce(&mut DomainRepository) -> Result<T, Error> + Send + 'static,
    ) -> Result<T, Error> {
        let ticket = self.progress.next.fetch_add(1, Ordering::AcqRel);
        let permit = self
            .bytes
            .clone()
            .try_acquire_many_owned(bytes)
            .map_err(|_| Error::Busy)?;
        let (reply, rx) = oneshot::channel();
        let progress = self.progress.clone();
        let operation = Box::new(move |db: &mut DomainRepository, bytes: OwnedSemaphorePermit| {
            // Publish the running ticket BEFORE this job's operation can block,
            // so a caller whose reply bound expires while this job runs
            // observes "dequeued" and never "still queued" (accepted design
            // §1.1). Directly enqueued test jobs take no ticket and never
            // publish, which leaves `started` at its default.
            progress
                .started
                .store(ticket.wrapping_add(1), Ordering::Release);
            // An admitted negative observation must retire its exact old scope
            // even after receiver loss. Ordinary abandoned work still stops here.
            if matches!(policy, ReceiverPolicy::RetainEnqueuedInvalidation) || !reply.is_closed() {
                let result = operation(db);
                // Free the reservation before answering. Freed after, a call
                // sent the moment this one answers could find the budget still
                // held and fail with Busy, as on a loaded runner.
                drop(bytes);
                let _ = reply.send(result);
            }
        });
        self.tx
            .try_send(Job::Run {
                operation,
                _bytes: permit,
            })
            .map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => Error::Busy,
                mpsc::error::TrySendError::Closed(_) => Error::Unavailable,
            })?;
        tokio::time::timeout(Duration::from_secs(2), rx)
            .await
            .map_err(|_| {
                // Attribution by equality, not inequality: this job was the
                // one running exactly when the writer published this ticket
                // + 1. Any other value means the reply bound expired while
                // this command was still queued behind another job.
                let dequeued =
                    self.progress.started.load(Ordering::Acquire) == ticket.wrapping_add(1);
                // 1 = dequeued, 2 = still queued, matching `unknown_dequeued`.
                self.progress
                    .last_unknown
                    .store(if dequeued { 1 } else { 2 }, Ordering::Release);
                Error::OutcomeUnknown
            })?
            .map_err(|_| Error::Unavailable)?
    }
    /// Diagnostic attribution for the most recent `Error::OutcomeUnknown` this
    /// store produced: whether the writer had dequeued (begun) that command
    /// when its reply bound expired. `None` when no such error occurred. The
    /// cell is shared across callers, so it is exact for a single expiring
    /// caller and diagnostic-only otherwise. It is never execution authority:
    /// nothing may read it to release a lease, mark a task Done or authorize a
    /// retry (accepted design §1.3).
    pub fn last_unknown_dequeued(&self) -> Option<bool> {
        self.progress.unknown_dequeued()
    }
    /// Readiness probe (brief 19): the domain writer's channel is still
    /// open. Synchronous by design — `/health` must never enqueue a job or
    /// take the writer (the `bounded_work_keeps_health_responsive`
    /// invariant); a closed channel is a settled fact (the writer drained
    /// and exited). Diagnostic only: never authority for a retry, release
    /// or completion.
    pub fn writer_open(&self) -> bool {
        !self.tx.is_closed()
    }
    pub async fn shutdown(&self) -> Result<(), Error> {
        self.shutdown_tracked(None).await.0
    }

    /// Diagnose one host shutdown attempt without changing its queue or waits.
    /// The snapshot is not proof of rollback, OS-thread exit or retry safety.
    pub async fn shutdown_observed(&self) -> (Result<(), Error>, ShutdownSnapshot) {
        let probe = Arc::new(Probe::new());
        let (result, outcome) = self.shutdown_tracked(Some(probe.clone())).await;
        (result, probe.snapshot(outcome))
    }

    async fn shutdown_tracked(
        &self,
        probe: Option<Arc<Probe>>,
    ) -> (Result<(), Error>, ShutdownOutcome) {
        let (reply, rx) = oneshot::channel();
        mark(&probe, Phase::EnqueueStarted);
        let queued = tokio::time::timeout(
            Duration::from_secs(2),
            self.tx.send(Job::Shutdown {
                reply,
                probe: probe.clone(),
            }),
        )
        .await;
        let verdict = match queued {
            Err(_) => (Err(Error::OutcomeUnknown), ShutdownOutcome::EnqueueTimedOut),
            Ok(Err(_)) => (Err(Error::Unavailable), ShutdownOutcome::EnqueueClosed),
            Ok(Ok(())) => {
                mark(&probe, Phase::EnqueueObserved);
                match tokio::time::timeout(Duration::from_secs(2), rx).await {
                    Err(_) => (Err(Error::OutcomeUnknown), ShutdownOutcome::ReplyTimedOut),
                    Ok(Err(_)) => (Err(Error::Unavailable), ShutdownOutcome::ReplyClosed),
                    Ok(Ok(())) => (Ok(()), ShutdownOutcome::Complete),
                }
            }
        };
        mark(&probe, Phase::CallerFinished);
        verdict
    }
    pub async fn put_resource(&self, resource: Resource) -> Result<CatalogResource, Error> {
        resource.validate()?;
        self.call(weight(&resource)?, move |db| db.put_resource(&resource))
            .await
    }
    pub async fn put_seat(&self, seat: Seat) -> Result<(), Error> {
        seat.validate()?;
        self.call(weight(&seat)?, move |db| db.put_seat(&seat))
            .await
    }
    pub async fn server_engagement_resources(
        &self,
        fleet: String,
        after: String,
        limit: usize,
    ) -> Result<Vec<serde_json::Value>, Error> {
        self.call(weight(&(&fleet, &after))?, move |db| {
            db.server_engagement_resources(&fleet, &after, limit)
        })
        .await
    }
    pub async fn edit_resource(
        &self,
        resource: Resource,
        publication: Option<bool>,
    ) -> Result<CatalogResource, Error> {
        self.call(weight(&resource)?, move |db| {
            db.edit_resource(&resource, publication)
        })
        .await
    }
    pub async fn resource_configurations(
        &self,
        after: String,
        limit: usize,
    ) -> Result<Vec<ConfiguredResource>, Error> {
        self.call(weight(&after)?, move |db| {
            db.resource_configurations(&after, limit)
        })
        .await
    }
    pub async fn seats(&self, after: String, limit: usize) -> Result<Vec<Seat>, Error> {
        self.call(weight(&after)?, move |db| db.seats(&after, limit))
            .await
    }
    pub async fn catalog(
        &self,
        after: String,
        limit: usize,
    ) -> Result<Vec<CatalogResource>, Error> {
        self.call(weight(&after)?, move |db| db.catalog(&after, limit))
            .await
    }
    pub async fn engagements(&self, after: String, limit: usize) -> Result<Vec<Engagement>, Error> {
        self.call(weight(&after)?, move |db| db.engagements(&after, limit))
            .await
    }
    // Task #19 TS parity: the five operator surfaces ported with their TS
    // routes' shapes. All run on the single writer (weight by role/room/id)
    // like every other console read/write.
    pub async fn resource_budget(&self, id: String) -> Result<Budget, Error> {
        self.call(weight(&id)?, move |db| db.resource_budget(&id))
            .await
    }
    /// Open ceiling alerts for the operator read (ADR-124 slice b).
    pub async fn open_ceiling_alerts(&self, limit: u32) -> Result<Vec<CeilingAlert>, Error> {
        self.call(weight(&limit)?, move |db| db.open_ceiling_alerts(limit))
            .await
    }
    /// The retained note append (`backend-v2.js:16129-16138`).
    pub async fn add_alert_note(
        &self,
        key: String,
        author: String,
        text: String,
        now: u64,
    ) -> Result<(CeilingAlert, Vec<crate::AlertNote>), Error> {
        self.call(weight(&(&key, &author, &text))?, move |db| {
            db.add_alert_note(&key, &author, &text, now)
        })
        .await
    }
    /// The retained DELETE (`backend-v2.js:16149-16157`).
    pub async fn delete_alert(&self, key: String) -> Result<CeilingAlert, Error> {
        self.call(weight(&key)?, move |db| db.delete_alert(&key))
            .await
    }
    /// Host-only concrete publication command; never part of RunnerCommand.
    pub async fn resource_configuration(
        &self,
        id: String,
    ) -> Result<hagency_core::project::Resource, Error> {
        self.call(256, move |db| db.resource_configuration(&id))
            .await
    }

    pub async fn resource_engagements(
        &self,
        id: String,
    ) -> Result<Vec<crate::coordinator::ResourceGrant>, Error> {
        if id.len() > 128 {
            return Err(Error::Capacity);
        }
        self.call(512, move |db| db.resource_engagements(&id)).await
    }
    pub async fn configure_resource(
        &self,
        command: crate::ResourceConfigurationCommand,
    ) -> Result<crate::ResourceConfigurationResult, Error> {
        self.call(command.weight(), move |db| db.configure_resource(command))
            .await
    }
    pub async fn publish_resource(
        &self,
        command: crate::ResourcePublicationCommand,
    ) -> Result<crate::ResourcePublicationResult, Error> {
        self.call(command.weight(), move |db| db.publish_resource(command))
            .await
    }
    pub async fn bind_reception(
        &self,
        fleet_id: String,
        generation: u64,
        room: String,
    ) -> Result<(), Error> {
        self.call(weight(&(&fleet_id, &room))?, move |db| {
            db.bind_reception(&fleet_id, generation, &room)
        })
        .await
    }
    pub async fn register(&self, registration: Registration) -> Result<(), Error> {
        self.call(weight(&registration)?, move |db| db.register(&registration))
            .await
    }
    pub async fn provisioning_registration(
        &self,
        fleet_id: String,
    ) -> Result<hagency_core::authority::Registration, Error> {
        self.call(weight(&fleet_id)?, move |db| {
            db.provisioning_registration(&fleet_id)
        })
        .await
    }
    pub async fn admit(&self, proof: VerifiedRequest, now: u64) -> Result<Engagement, Error> {
        self.call(
            weight(&(
                proof.request(),
                proof.registration(),
                proof.project_name(),
                proof.audit(),
            ))?,
            move |db| db.admit(&proof, now),
        )
        .await
    }
    pub async fn approve(
        &self,
        command: String,
        proof: VerifiedRequest,
        now: u64,
    ) -> Result<Engagement, Error> {
        self.call(
            weight(&(
                &command,
                proof.request(),
                proof.registration(),
                proof.project_name(),
                proof.audit(),
            ))?,
            move |db| db.approve(&command, &proof, now),
        )
        .await
    }
    pub async fn configure_coordinator(
        &self,
        authority: crate::coordinator::ServerEngagement,
    ) -> Result<(), Error> {
        self.call(weight(&authority)?, move |db| {
            db.configure_coordinator(&authority)
        })
        .await
    }


    pub async fn approve_coordinator_project(
        &self,
        command: crate::coordinator::ProjectApproval,
        definition: serde_json::Value,
    ) -> Result<crate::coordinator::ProjectGrant, Error> {
        self.call(weight(&(&command, &definition))?, move |db| {
            db.approve_coordinator_project(&command, &definition, writer_time()?)
        })
        .await
    }
    pub async fn verify_coordinator_project(&self, proof: VerifiedRequest) -> Result<(), Error> {
        self.call(
            weight(&(proof.request(), proof.registration(), proof.audit()))?,
            move |db| db.verify_coordinator_project(&proof, writer_time()?),
        )
        .await
    }
    pub async fn approve_coordinated_agent(
        &self,
        command: crate::coordinator::AgentApproval,
        proof: VerifiedRequest,
    ) -> Result<Engagement, Error> {
        self.call(
            weight(&(
                &command,
                proof.request(),
                proof.registration(),
                proof.audit(),
            ))?,
            move |db| db.approve_coordinated_agent(&command, &proof, writer_time()?),
        )
        .await
    }
    pub async fn reject(&self, command: String, id: String) -> Result<Engagement, Error> {
        self.call(weight(&(&command, &id))?, move |db| {
            db.reject(&command, &id)
        })
        .await
    }
    pub async fn revoke(&self, command: String, id: String) -> Result<Engagement, Error> {
        self.call(weight(&(&command, &id))?, move |db| {
            db.revoke(&command, &id)
        })
        .await
    }
    pub async fn claim_effect(&self) -> Result<Option<Effect>, Error> {
        self.call(1, DomainRepository::claim_effect).await
    }
    /// Exact host-only effect ownership, never a RunnerCommand or HTTP setter.
    pub async fn claim_effect_for(&self, id: String) -> Result<Option<Effect>, Error> {
        self.call(weight(&id)?, move |db| db.claim_effect_for(&id))
            .await
    }
    pub async fn inspect_retirement_effect(&self, id: String) -> Result<Option<Effect>, Error> {
        self.call(weight(&id)?, move |db| db.inspect_retirement_effect(&id))
            .await
    }
    pub async fn pending_identity_retirements(
        &self,
        fleet_id: String,
    ) -> Result<Vec<String>, Error> {
        self.call(weight(&fleet_id)?, move |db| {
            db.pending_identity_retirements(&fleet_id)
        })
        .await
    }
    /// Approved-but-unprovisioned engagements of one fleet (read-only).
    pub async fn pending_provisions(&self, fleet_id: String) -> Result<Vec<String>, Error> {
        self.call(weight(&fleet_id)?, move |db| {
            db.pending_provisions(&fleet_id)
        })
        .await
    }
    pub async fn pending_unattached_retirements(
        &self,
        fleet_id: String,
    ) -> Result<Vec<String>, Error> {
        self.call(weight(&fleet_id)?, move |db| {
            db.pending_unattached_retirements(&fleet_id)
        })
        .await
    }
    /// Original writer check for an already-acknowledged physical account owner.
    pub async fn validate_provision_account(
        &self,
        effect: Effect,
        registration: hagency_core::authority::Registration,
    ) -> Result<(), Error> {
        self.call(weight(&(&effect, &registration))?, move |db| {
            db.validate_provision_account(&effect, &registration)
        })
        .await
    }
    pub async fn effect(&self, id: String) -> Result<Effect, Error> {
        self.call(weight(&id)?, move |db| db.effect(&id)).await
    }
    pub async fn retry_cleanup(&self, command: String, id: String) -> Result<Engagement, Error> {
        self.call(weight(&(&command, &id))?, move |db| {
            db.retry_cleanup(&command, &id)
        })
        .await
    }
    pub async fn observe_effect(
        &self,
        id: String,
        fence: u64,
        outcome: EffectOutcome,
    ) -> Result<Engagement, Error> {
        self.call(weight(&(&id, &outcome))?, move |db| {
            db.observe_effect(&id, fence, &outcome)
        })
        .await
    }
}


impl DomainStore {
    pub async fn approval_room_authority(
        &self,
        engagement: String,
    ) -> Result<ApprovalRoomAuthority, Error> {
        self.call(weight(&engagement)?, move |db| {
            db.approval_room_authority(&engagement)
        })
        .await
    }
    pub async fn private_approval_room_marker(
        &self,
        authority: ApprovalRoomAuthority,
        device: String,
        generation: u64,
    ) -> Result<serde_json::Value, Error> {
        self.call(weight(&(&authority, &device, generation))?, move |db| {
            db.private_approval_room_marker(&authority, &device, generation)
        }).await
    }
    pub async fn approval_intake_target(&self, id: String) -> Result<ApprovalIntakeTarget, Error> {
        self.call(weight(&id)?, move |db| {
            db.approval_intake_target(&id, writer_time()?)
        })
        .await
    }
    pub async fn admit_approval_verdict(
        &self,
        input: ApprovalVerdictInput,
    ) -> Result<ApprovalSummary, Error> {
        self.call(weight(&input)?, move |db| {
            db.admit_approval_verdict_clock(&input, writer_time)
        })
        .await
    }
}

// Host-only upload registry. These methods are deliberately absent from
// RunnerCommand and all HTTP schemas. Sample time inside BEGIN IMMEDIATE.

// The original response grants stay in their caller-owned batch across awaits.
mod approval_response_commands {
    use super::*;
    use crate::{ApprovalResponseGrant, ApprovalResponseObservation, ApprovalResponseSummary};
    impl DomainStore {
        pub async fn authorize_approval_response(
            &self,
            cap: RunnerCapability,
            id: String,
        ) -> Result<ApprovalResponseGrant, Error> {
            self.authorize_approval_response_ack(cap, id, std::future::ready(()))
                .await
        }
        // Delay only delivery of an actual committed result in negative tests.
        pub(super) async fn authorize_approval_response_ack(
            &self,
            cap: RunnerCapability,
            id: String,
            ack: impl std::future::Future<Output = ()>,
        ) -> Result<ApprovalResponseGrant, Error> {
            let grant = self
                .call(weight(&(&cap, &id))?, move |db| {
                    db.authorize_approval_response_clock(&cap, &id, writer_time)
                })
                .await?;
            ack.await;
            Ok(grant)
        }

        pub async fn begin_approval_responses(
            &self,
            cap: RunnerCapability,
            grants: &mut [ApprovalResponseGrant],
            deadline: std::time::Instant,
        ) -> Result<(), Error> {
            self.begin_approval_responses_ack(cap, grants, deadline, std::future::ready(()))
                .await
        }
        pub(super) async fn begin_approval_responses_ack(
            &self,
            cap: RunnerCapability,
            grants: &mut [ApprovalResponseGrant],
            deadline: std::time::Instant,
            ack: impl std::future::Future<Output = ()>,
        ) -> Result<(), Error> {
            let proofs = ApprovalResponseGrant::attempt(grants, deadline)?;
            let bytes = weight(&(&cap, proofs.iter().map(|p| p.weight()).collect::<Vec<_>>()))?;
            self.call(bytes, move |db| {
                db.begin_approval_responses_clock(&cap, &proofs, deadline, writer_time)
            })
            .await?;
            ack.await;
            ApprovalResponseGrant::acknowledge(grants)?;
            Ok(())
        }
        pub async fn check_approval_response(
            &self,
            cap: RunnerCapability,
            grant: &ApprovalResponseGrant,
        ) -> Result<(), Error> {
            let (proof, deadline) = grant.admitted()?;
            self.call(weight(&(&cap, proof.weight()))?, move |db| {
                db.check_approval_response_clock(&cap, &proof, deadline, writer_time)
            })
            .await?;
            grant.check_deadline()
        }
        pub async fn observe_approval_response(
            &self,
            grant: &mut ApprovalResponseGrant,
            observation: ApprovalResponseObservation,
        ) -> Result<ApprovalResponseSummary, Error> {
            let proof = grant.observation(observation)?;
            self.call(weight(&proof.weight())?, move |db| {
                db.observe_approval_response_proof(&proof, observation)
            })
            .await
        }
        pub async fn approval_response_summary(
            &self,
            id: String,
        ) -> Result<ApprovalResponseSummary, Error> {
            self.call(weight(&id)?, move |db| db.approval_response_summary(&id))
                .await
        }
    }
}

#[cfg(test)]
#[path = "../tests/approvals/responses_worker.rs"]
mod approval_response_tests;

// Separate instance-bound custody maintenance; never generic parked execution.
impl DomainStore {
    #[allow(clippy::too_many_arguments)]
    pub async fn bind_owned_approval_tree_context(
        &self,
        cap: RunnerCapability,
        expected: String,
        context: hagency_core::approvals::HostApprovalContext,
        source: hagency_runtime::codex::session::ObservationSource,
        until: std::time::Instant,
        expires_at: u64,
    ) -> Result<crate::OwnedApprovalScope, Error> {
        self.call(weight(&(&cap, &expected, &context, expires_at))?, move |db| {
            db.bind_owned_approval_tree_clock(&cap, &expected, &context, source, until, expires_at, writer_time)
        }).await
    }
    pub async fn register_owned_approval_descendant(
        &self,
        scope: &crate::OwnedApprovalScope,
        context: hagency_core::approvals::HostApprovalContext,
        native: hagency_runtime::codex::session::NativeTurnContext,
    ) -> Result<(), Error> {
        let proof = scope.proof();
        self.call(weight(&(proof.weight(), &context))?, move |db| {
            db.register_owned_approval_descendant_clock(&proof, &context, &native, writer_time)
        }).await
    }
    pub async fn bind_owned_approval_context(
        &self,
        cap: RunnerCapability,
        expected: String,
        context: hagency_core::approvals::HostApprovalContext,
        until: std::time::Instant,
        expires_at: u64,
    ) -> Result<crate::OwnedApprovalScope, Error> {
        self.call(
            weight(&(&cap, &expected, &context, expires_at))?,
            move |db| {
                db.bind_owned_approval_clock(
                    &cap,
                    &expected,
                    &context,
                    until,
                    expires_at,
                    writer_time,
                )
            },
        )
        .await
    }
    pub async fn maintain_owned_approval(
        &self,
        scope: &crate::OwnedApprovalScope,
    ) -> Result<crate::OwnedApprovalStatus, Error> {
        let proof = scope.proof();
        self.call(weight(&proof.weight())?, move |db| {
            db.maintain_owned_approval_clock(&proof, writer_time)
        })
        .await
    }
}

#[cfg(test)]
#[path = "../tests/approvals/owned_worker.rs"]
mod owned_approval_tests;
