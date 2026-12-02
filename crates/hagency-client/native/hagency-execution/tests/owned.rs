#[path = "../../hagency-store/tests/common/mod.rs"]
mod common;
use common::*;
use hagency_core::project::Resource;
use hagency_core::tasks::*;
use hagency_execution::{Failure, Host, Limits, Operation, Protocol, Settlement};
use hagency_runtime::owned::Cleanup;
use hagency_store::{DomainRepository, DomainStore, EffectOutcome, OwnedObservation};
use serde_json::json;
use std::{
    collections::BTreeMap,
    fs,
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[path = "owned/accounts.rs"]
mod accounts;
#[path = "owned/approval_fixture.rs"]
mod approval_fixture;
#[path = "owned/approvals.rs"]
mod approvals;
#[path = "owned/idle.rs"]
mod idle;
#[path = "owned/inspection.rs"]
mod inspection;
#[path = "owned/receive.rs"]
mod receive;
#[path = "owned/registration.rs"]
mod registration;
#[path = "owned/usage.rs"]
mod usage;
#[path = "owned/workspace.rs"]
mod workspace;

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}
fn binary() -> PathBuf {
    let path: PathBuf = env!("CARGO_BIN_EXE_hagency-execution-probe").into();
    // The first exec of a freshly linked binary is slow: macOS evaluates it on
    // first launch (320 to 410 ms measured, against 7 to 14 ms afterwards).
    // These scenarios spawn the probe inside sub-second windows, so whichever
    // ran first after a relink lost its window and reported `SpawnFailed` with
    // the child never started. `support/approval_loss.rs` already pays this
    // cost once for its own harness; this one had no such guard and flaked the
    // same way. Pay it once, before any scenario's clock starts. The probe
    // exits immediately without a mode; its verdict is irrelevant.
    static WARM: std::sync::Once = std::sync::Once::new();
    WARM.call_once(|| {
        let _ = std::process::Command::new(&path)
            .env_clear()
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    });
    path
}
fn limits() -> Limits {
    Limits {
        operation_ms: 25_000,
        response_ms: 1500,
    }
}
struct Fixture {
    root: tempfile::TempDir,
    work: PathBuf,
    domain: DomainStore,
    cap: RunnerCapability,
    engagement: String,
}
impl Fixture {
    fn new() -> Self {
        Self::configured(false)
    }
    fn configured(approvals: bool) -> Self {
        Self::configured_resource(approvals, resource("pool", "seat", 1000))
    }
    fn configured_resource(approvals: bool, pool: Resource) -> Self {
        Self::configured_workspace(approvals, pool, true)
    }
    fn configured_workspace(approvals: bool, pool: Resource, exclusive: bool) -> Self {
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let work = root.path().join("固定 工作目录");
        hagency_store::private::directory(&work).unwrap();
        let work = work.canonicalize().unwrap();
        let mut db = DomainRepository::open(&root.path().join("state")).unwrap();
        db.register(&registration()).unwrap();
        db.put_resource(&pool).unwrap();
        let proof = proof(&request("allocation", "Worker", &pool, 100));
        let e = db.admit(&proof, 1000).unwrap();
        db.approve("approved", &proof, 1000).unwrap();
        let effect = db.claim_effect().unwrap().unwrap();
        db.observe_effect(
            &effect.id,
            effect.fence,
            &EffectOutcome::Applied {
                receipt: "offline_provisioned".into(),
            },
        )
        .unwrap();
        if approvals {
            approval_fixture::bindings(&mut db, &e.id);
        }
        let binding = SessionBinding {
            id: "session".into(),
            engagement_id: e.id.clone(),
            room_id: "!project:example.test".into(),
            thread_root: Some("$thread".into()),
        };
        if approvals {
            db.resolve_verified_matrix_session(&binding, now()).unwrap();
        } else {
            db.register_session(&binding).unwrap();
        }
        db.register_workspace("work").unwrap();
        db.create_canonical_task("task", "session", "Exact frozen task", now())
            .unwrap();
        db.enqueue_dispatch(&DispatchInput { id: "dispatch".into(), session_id: "session".into(), task_id: Some("task".into()), resources: vec![ResourceLease { id:"work".into(), exclusive }], payload: json!({"instruction":"do the offline work", "task_id":"impostor", "cwd":"/model/override", "model":"model-override", "done":true}) }).unwrap();
        let cap = if exclusive {
            db.claim_dispatch("owned_host", now(), 60_000, 60_000, 1).unwrap().unwrap()
        } else {
            use hagency_core::replies::{MatrixTransportObservation, RoomPrivacy};
            use hagency_store::{OwnedClaimProfile, OwnedClaimRoom};
            let profile=OwnedClaimProfile::new(
                MatrixTransportObservation {engagement_id:e.id.clone(),registration_generation:1,generation:1,sender_mxid:"@worker:example.test".into(),device_id:"WORKER".into()},
                vec![OwnedClaimRoom::new("!project:example.test".into(),1,RoomPrivacy::Group {}).unwrap().with_plaintext_project().unwrap()],
                vec!["work".into()],
            ).unwrap();
            db.claim_owned_dispatch_for_host(&profile,"owned_host",now(),60_000,60_000,1).unwrap().expect("read-only work must be selected by the production profile")
        };
        let domain = DomainStore::start(db, 16).unwrap();
        Self {
            root,
            work,
            domain,
            cap,
            engagement: e.id,
        }
    }
    fn host(&self, mode: &str, workspace: &str, missing: bool) -> Host {
        let mut environment = BTreeMap::from([
            ("PATH".into(), "".into()),
            ("HAGENCY_OFFLINE_MODE".into(), mode.into()),
            // The operation budget every operation below grants — the probe
            // derives every one of its waits from this value (never its own
            // literal), so the two sides can never disagree about time.
            (
                "HAGENCY_OPERATION_BUDGET_MS".into(),
                limits().operation_ms.to_string().into(),
            ),
        ]);
        if let Some(system) = std::env::var_os("SystemRoot") {
            environment.insert("SystemRoot".into(), system);
        }
        Host::new(
            binary(),
            if missing {
                self.work.join("missing-executable")
            } else {
                binary()
            },
            environment,
            BTreeMap::from([(workspace.into(), self.work.clone())]),
        )
        .unwrap()
    }
    fn operation(&self, mode: &str) -> Operation {
        Operation::start(
            self.domain.clone(),
            self.cap.clone(),
            self.host(mode, "work", false),
            limits(),
        )
        .unwrap()
    }
    /// A host whose probe is TOLD a different budget than the operation is
    /// GRANTED. The probe derives every wait from the value it is told, so a
    /// larger one keeps its turn open past a smaller granted budget — the
    /// over-budget scenario (ADR-183 decision D) — while the operation's own
    /// `Limits` stay the ones under test.
    fn host_budget(&self, mode: &str, probe_budget_ms: u64) -> Host {
        let mut environment = BTreeMap::from([
            ("PATH".into(), "".into()),
            ("HAGENCY_OFFLINE_MODE".into(), mode.into()),
            (
                "HAGENCY_OPERATION_BUDGET_MS".into(),
                probe_budget_ms.to_string().into(),
            ),
        ]);
        if let Some(system) = std::env::var_os("SystemRoot") {
            environment.insert("SystemRoot".into(), system);
        }
        Host::new(
            binary(),
            binary(),
            environment,
            BTreeMap::from([("work".into(), self.work.clone())]),
        )
        .unwrap()
    }
    fn sql(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.root.path().join("state/domain.sqlite3")).unwrap()
    }
    fn state(&self) -> String {
        self.sql()
            .query_row(
                "SELECT state FROM runner_dispatches WHERE id='dispatch'",
                [],
                |r| r.get(0),
            )
            .unwrap()
    }
    fn count(&self, query: &str) -> u64 {
        self.sql().query_row(query, [], |r| r.get(0)).unwrap()
    }
    fn marker(&self) -> PathBuf {
        self.work.join("owned-dispatch.entered")
    }
    async fn entered(&self) {
        let until = tokio::time::Instant::now() + Duration::from_secs(4);
        while !self.marker().exists() {
            assert!(
                tokio::time::Instant::now() < until,
                "actual fixture never entered"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        // The marker proves the child entered; the state read must not race the
        // transient "started" snapshot. Under parallel load the whole lifecycle
        // (marker -> Done -> stop -> settlement) can complete between this
        // fixture's own 5ms polls, and the operation's failure teardown
        // (observe_owned_failure -> conversation_lifecycle::fence_dispatch)
        // settles started -> outcome_unknown. Every state accepted below is
        // reachable ONLY through started: fence_dispatch writes outcome_unknown
        // from started/parked only (a leased dispatch loses to queued),
        // park_dispatch authorizes from
        // ["started"], and completed is started's own terminal write.
        assert!(
            matches!(
                self.state().as_str(),
                "started" | "parked" | "completed" | "outcome_unknown"
            ),
            "dispatch never reached started: {}",
            self.state()
        );
    }
    fn quarantined(&self) {
        assert_eq!(self.state(), "outcome_unknown");
        assert_eq!(
            self.count("SELECT dirty FROM workspace_resources WHERE id='work'"),
            1
        );
        assert_eq!(
            self.count("SELECT quarantined FROM runner_sessions WHERE id='session'"),
            1
        );
        assert_eq!(self.count("SELECT COUNT(*) FROM resource_leases"), 1);
        assert_eq!(
            self.count("SELECT COUNT(*) FROM runner_outputs WHERE accepted=1"),
            0
        );
        assert_eq!(self.count("SELECT COUNT(*) FROM final_replies"), 0);
        assert_eq!(
            self.count(
                "SELECT COUNT(*) FROM canonical_tasks WHERE json_extract(config,'$.status')='done'"
            ),
            0
        );
    }
}

#[tokio::test]
async fn native_owned_read_only_dispatch_overrides_unrestricted_policy() {
    for yolo in [false,true] {
        let f=Fixture::configured_workspace(true,resource("pool","seat",1000),false);
        f.domain.set_execution_policy(f.engagement.clone(),Some(json!({"yolo":yolo})),now()).await.unwrap();
        let host=f.host("policy-readonly","work",false).with_approvals(approval_fixture::policy()).unwrap();
        let mut operation=Operation::start(f.domain.clone(),f.cap.clone(),host,limits()).unwrap();
        let report=operation.wait().await.unwrap();
        assert_eq!(report.protocol,Protocol::Completed,"yolo={yolo} failure={:?}",report.failure);
        assert_eq!(report.failure,None,"yolo={yolo} cleanup={:?} observation={:?}",report.cleanup,report.runtime_observation());
        assert_eq!(report.settlement,Settlement::Completed);
        let requests:Vec<serde_json::Value>=fs::read_to_string(f.work.join("owned-dispatch.requests")).unwrap()
            .lines().map(|line|serde_json::from_str(line).unwrap()).collect();
        let thread=requests.iter().find(|r|r["method"]=="thread/start").unwrap();
        let turn=requests.iter().find(|r|r["method"]=="turn/start").unwrap();
        assert_eq!(thread["params"]["sandbox"],"read-only");
        assert_eq!(thread["params"]["approvalPolicy"],"on-request");
        assert_eq!(turn["params"]["sandboxPolicy"],json!({"type":"readOnly","networkAccess":false}));
        assert_eq!(turn["params"]["approvalPolicy"],"on-request");
        let captured:bool=f.sql().query_row("SELECT yolo FROM owned_dispatch_execution_policies WHERE dispatch_id='dispatch'",[],|r|r.get(0)).unwrap();
        assert_eq!(captured,yolo,"Read-only dispatch must not overwrite the owner's saved policy");
        assert_eq!(f.count("SELECT exclusive FROM dispatch_resources WHERE dispatch_id='dispatch' AND resource_id='work'"),0);
        assert_eq!(f.count("SELECT dirty FROM workspace_resources WHERE id='work'"),0);
        assert_eq!(f.count("SELECT COUNT(*) FROM resource_leases"),0);
        assert_eq!(f.count("SELECT COUNT(*) FROM owner_approvals"),0);
        assert_eq!(f.count("SELECT COUNT(*) FROM approval_grants"),0);
        drop(report);drop(operation);f.domain.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn native_owned_execution_policy_real_pipes() {
    for yolo in [false,true] {
        let f = Fixture::configured(true);
        f.domain.set_execution_policy(f.engagement.clone(), Some(json!({"yolo":yolo})), now()).await.unwrap();
        let mode = if yolo {"policy-unrestricted"} else {"normal"};
        let host = f.host(mode, "work", false)
            .with_approvals(approval_fixture::policy())
            .unwrap();
        let mut operation = Operation::start(f.domain.clone(), f.cap.clone(), host, limits()).unwrap();
        let report = operation.wait().await.unwrap();
        assert_eq!(report.protocol, Protocol::Completed, "{:?} {:?}", report.failure, report.runtime_observation());
        assert_eq!(report.failure, None, "yolo={yolo} cleanup={:?} observation={:?}", report.cleanup, report.runtime_observation());
        assert_eq!(report.settlement, Settlement::Completed);
        let requests: Vec<serde_json::Value> = fs::read_to_string(f.work.join("owned-dispatch.requests")).unwrap()
            .lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        let thread = requests.iter().find(|r| r["method"]=="thread/start").unwrap();
        let turn = requests.iter().find(|r| r["method"]=="turn/start").unwrap();
        let policy = if yolo {"never"} else {"on-request"};
        assert_eq!(thread["params"]["approvalPolicy"], policy);
        assert_eq!(turn["params"]["approvalPolicy"], policy);
        assert_eq!(thread["params"]["sandbox"], if yolo {"danger-full-access"} else {"workspace-write"});
        assert_eq!(turn["params"]["sandboxPolicy"]["type"], if yolo {"dangerFullAccess"} else {"workspaceWrite"});
        let captured: bool = f.sql().query_row("SELECT yolo FROM owned_dispatch_execution_policies WHERE dispatch_id='dispatch'", [], |r|r.get(0)).unwrap();
        assert_eq!(captured,yolo);
        if yolo { assert_eq!(f.count("SELECT COUNT(*) FROM approval_contexts"),0); }
        assert_eq!(f.count("SELECT COUNT(*) FROM owner_approvals"),0);
        assert_eq!(f.count("SELECT COUNT(*) FROM approval_grants"),0);
        drop(report);
        drop(operation);
        f.domain.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn native_owned_execution_policy_unexpected_approval_is_refused() {
    let f = Fixture::configured(true);
    f.domain.set_execution_policy(f.engagement.clone(), Some(json!({"yolo":true})), now()).await.unwrap();
    let host = f.host("policy-unrestricted-approval", "work", false)
        .with_approvals(approval_fixture::policy()).unwrap();
    let mut operation = Operation::start(f.domain.clone(), f.cap.clone(), host, limits()).unwrap();
    let report = operation.wait().await.unwrap();
    assert_eq!(report.failure, Some(Failure::UnsupportedApproval));
    assert_eq!(f.count("SELECT COUNT(*) FROM approval_contexts"),0);
    assert_eq!(f.count("SELECT COUNT(*) FROM owner_approvals"),0);
    assert_eq!(f.count("SELECT COUNT(*) FROM approval_grants"),0);
    f.quarantined();
    drop(report);
    drop(operation);
    f.domain.shutdown().await.unwrap();
}

#[tokio::test]
async fn native_owned_current_model_max_reasoning_real_pipes() {
    for exclusive in [false, true] {
        let mut pool = resource("pool", "seat", 1000);
        pool.model = "gpt-6.1-sol".into();
        pool.reasoning = Some("max".into());
        // The nonexclusive case uses the real host claim query, so both
        // dispatch selection and launch admission must retain the new effort.
        let f = Fixture::configured_workspace(true, pool, exclusive);
        let mut operation = f.operation(if exclusive { "normal" } else { "policy-readonly" });
        let report = operation.wait().await.unwrap();
        assert_eq!(report.protocol, Protocol::Completed, "{:?}", report.failure);
        assert_eq!(report.failure, None);
        assert_eq!(report.settlement, Settlement::Completed);
        let requests: Vec<serde_json::Value> =
            fs::read_to_string(f.work.join("owned-dispatch.requests"))
                .unwrap()
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect();
        let thread = requests.iter().find(|r| r["method"] == "thread/start").unwrap();
        let turn = requests.iter().find(|r| r["method"] == "turn/start").unwrap();
        assert_eq!(thread["params"]["model"], "gpt-6.1-sol");
        assert_eq!(turn["params"]["model"], "gpt-6.1-sol");
        assert_eq!(turn["params"]["effort"], "max");
        assert_eq!(thread["params"]["approvalPolicy"], "on-request");
        assert_eq!(thread["params"]["sandbox"], if exclusive { "workspace-write" } else { "read-only" });
        assert_eq!(f.count("SELECT COUNT(*) FROM resource_leases"), 0);
        drop(report);
        drop(operation);
        f.domain.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn native_owned_dispatch_real_pipes() {
    let f = Fixture::new();
    let mut operation = f.operation("normal");
    let report = operation.wait().await.unwrap();
    assert_eq!(report.protocol, Protocol::Completed);
    assert_eq!(report.canonical_status, Some(TaskState::InProgress));
    assert_eq!(report.text.as_deref(), Some("离线管道验证完成"));
    let Cleanup::Observed(cleanup) = report.cleanup else {
        panic!("cleanup observation missing");
    };
    assert!(cleanup.scope.leader_exited);
    if !cfg!(any(target_os = "linux", target_os = "macos", windows)) {
        assert!(!cleanup.scope.whole_tree_stopped);
        assert!(report.retains_process_custody());
        assert_eq!(report.failure, Some(Failure::CleanupUnknown));
        f.quarantined();
    } else {
        assert!(cleanup.scope.whole_tree_stopped);
        assert!(!report.retains_process_custody());
        assert_eq!(report.settlement, Settlement::Completed);
        assert_eq!(report.failure, None);
        // A clean completion records no settlement cause: the marker exists
        // only to name the store refusal behind a lost settlement.
        assert_eq!(report.settlement_cause, None);
        assert_eq!(f.state(), "completed");
        assert_eq!(f.count("SELECT COUNT(*) FROM resource_leases"), 0);
        assert_eq!(f.count("SELECT COUNT(*) FROM final_replies"), 0);
    }
    let requests = fs::read_to_string(f.work.join("owned-dispatch.requests")).unwrap();
    let values: Vec<serde_json::Value> = requests
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let thread = values
        .iter()
        .find(|v| v["method"] == "thread/start")
        .unwrap();
    assert_eq!(thread["params"]["model"], "gpt-5.6-sol");
    // The runner is launched in the ordinary projection of the retained root
    // (ADR-116 amendment); on Windows that drops the verbatim prefix.
    assert_eq!(
        thread["params"]["cwd"],
        hagency_execution::ordinary_launch_path(&f.work).unwrap()
    );
    let turn = values.iter().find(|v| v["method"] == "turn/start").unwrap();
    assert_eq!(turn["params"]["approvalPolicy"], "on-request");
    assert_eq!(turn["params"]["sandboxPolicy"]["networkAccess"], false);
    assert!(
        turn["params"]["input"][0]["text"]
            .as_str()
            .unwrap()
            .contains("impostor")
    );
    drop(report);
    f.domain.shutdown().await.unwrap();
}

#[tokio::test]
async fn native_owned_dispatch_cancel_and_unknown() {
    for mode in ["cancel-wait", "expired", "revoked", "drop"] {
        let f = Fixture::new();
        let mut operation = f.operation("silent");
        f.entered().await;
        if mode == "drop" {
            let at = std::time::Instant::now();
            drop(operation);
            assert!(at.elapsed() < Duration::from_secs(15));
        } else {
            match mode {
                "cancel-wait" => {
                    assert!(
                        tokio::time::timeout(Duration::from_millis(30), operation.wait())
                            .await
                            .is_err()
                    );
                    // Fresh wait on the retained result only, never repoll the
                    // cancelled native/domain operation future.
                }
                "expired" => {
                    f.sql()
                        .execute(
                            "UPDATE runner_dispatches SET capability_until=?1 WHERE id='dispatch'",
                            [now()],
                        )
                        .unwrap();
                }
                "revoked" => {
                    f.domain
                        .revoke("revoke".into(), f.engagement.clone())
                        .await
                        .unwrap();
                }
                _ => unreachable!(),
            }
            let report = operation.wait().await.unwrap();
            if mode == "cancel-wait" {
                assert_eq!(report.failure, Some(Failure::Cancelled));
            } else {
                assert!(
                    matches!(report.failure, Some(Failure::LostAuthority { .. })),
                    "{:?}",
                    report.failure
                );
            }
            drop(report);
        }
        f.quarantined();
        let path = f.work.join("owned-dispatch.pulse");
        let before = fs::metadata(&path).map_or(0, |v| v.len());
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(fs::metadata(&path).map_or(0, |v| v.len()), before);
        f.domain.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn native_owned_runtime_failure_observation() {
    use hagency_execution::RuntimeStage;
    use hagency_runtime::codex::{session, transport};
    // A startup RPC now waits out the 60 s acknowledgement budget, bounded by
    // the operation ceiling (`ACKNOWLEDGEMENT_MS`; TS `acknowledgementTimeoutMs`,
    // runner.ts:431/807/828). This fixture's operation budget is 25 s, so a child
    // that never answers `initialize` is ended by the operation deadline
    // (`Failure::Deadline`, the transport recording `Cancelled` /
    // `CancelledOperation`) rather than by a per-request transport timeout — the
    // startup budget deliberately outlives `response_ms`. A child that closes its
    // pipe instead stays an immediate transport fact. Both shapes keep the
    // diagnostic the live rig needed: the stage and the pending-request count.
    for (mode, failure, session_error, cause) in [
        (
            "silent",
            Failure::Deadline,
            session::Error::Cancelled,
            transport::Error::CancelledOperation,
        ),
        (
            "eof",
            Failure::Protocol,
            session::Error::Transport(transport::Error::PeerEof),
            transport::Error::PeerEof,
        ),
    ] {
        let f = Fixture::new();
        let mut operation = f.operation(mode);
        let mut report = operation.wait().await.unwrap();
        assert!(
            f.marker().is_file(),
            "the original child must actually enter"
        );
        assert_eq!(report.failure.as_ref(), Some(&failure));
        assert_eq!(report.protocol, Protocol::Unknown);
        let original = report.runtime_observation().unwrap().clone();
        assert_eq!(original.stage, RuntimeStage::Initialize);
        assert_eq!(original.session_error, Some(session_error));
        assert_eq!(original.transport_cause, Some(cause));
        assert_eq!(original.pending_requests, Some(1));
        assert_eq!(original.pending_server_requests, Some(0));
        // The original initialize frame's write custody is honest in three
        // shapes: no writer installed (`write: None`), the complete frame
        // held unconfirmed until its flush is observed, or — the Windows
        // case — ARMED with zero bytes, the injected failure landing after
        // the frame was handed to the writer but before any byte was
        // accepted. A partial frame (some bytes accepted, not all) would be
        // the only defect; those three are each truthful observations.
        assert!(
            original.write.is_none_or(|write| {
                write.accepted_bytes == write.total_bytes || write.accepted_bytes == 0
            }),
            "{:?}",
            original.write
        );
        report.retry_stop();
        assert_eq!(report.runtime_observation(), Some(&original));
        assert_eq!(report.failure.as_ref(), Some(&failure));
        assert_eq!(report.protocol, Protocol::Unknown);
        if !cfg!(any(target_os = "linux", target_os = "macos", windows)) {
            assert!(report.retains_process_custody());
        } else {
            assert!(!report.retains_process_custody());
        }
        f.quarantined();
        drop(report);
        f.domain.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn native_owned_dispatch_admission_and_protocol_failure() {
    for mode in [
        "wrong-workspace",
        "spawn-failed",
        "eof",
        "wrong-scope",
        "approval",
    ] {
        let f = Fixture::new();
        let host = f.host(
            mode,
            if mode == "wrong-workspace" {
                "not-work"
            } else {
                "work"
            },
            mode == "spawn-failed",
        );
        let mut operation =
            Operation::start(f.domain.clone(), f.cap.clone(), host, limits()).unwrap();
        let report = operation.wait().await.unwrap();
        if mode == "wrong-workspace" {
            assert_eq!(report.failure, Some(Failure::Admission));
            assert_eq!(
                report.settlement,
                Settlement::Negative(OwnedObservation::Unstarted)
            );
            assert!(!f.marker().exists());
            assert_eq!(f.count("SELECT COUNT(*) FROM resource_leases"), 0);
        } else {
            assert_eq!(
                report.failure,
                Some(match mode {
                    "spawn-failed" => Failure::SpawnFailed,
                    "approval" => Failure::UnsupportedApproval,
                    _ => Failure::Protocol,
                })
            );
            f.quarantined();
            if mode == "spawn-failed" {
                assert!(
                    matches!(
                        report.startup_error(),
                        Some(hagency_runtime::owned::StartError::Uncertain { .. })
                    ),
                    "missing original startup diagnostic: {:?}",
                    report.startup_error()
                );
            } else {
                assert_eq!(report.startup_error(), None);
            }
        }
        drop(report);
        f.domain.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn native_claude_dispatch_refuses_without_runner() {
    // ADR-142 / RUN-E: a dispatch naming claude is refused by name before
    // any workspace is resolved, custody-checked or process spawned. The
    // host below deliberately maps a wrong workspace id and a missing
    // executable: before the hoist this dispatch died inside the workspace
    // get as the generic Failure::Admission; only the hoisted named guard
    // can answer this configuration with the framework itself.
    let claude_pool: Resource = serde_json::from_value(json!({
        "presetId":"pool","seatId":"seat","framework":"claude",
        "model":"claude-opus-5","provider":"anthropic",
        "ceiling":{"tokens":1000,"period":"monthly"}
    }))
    .unwrap();
    let f = Fixture::configured_resource(false, claude_pool);
    let mut operation = Operation::start(
        f.domain.clone(),
        f.cap.clone(),
        f.host("usage-gate", "not-work", true),
        limits(),
    )
    .unwrap();
    let report = operation.wait().await.unwrap();
    assert_eq!(
        report.failure,
        Some(Failure::UnsupportedRunner {
            framework: "claude".into()
        })
    );
    assert_eq!(
        report.settlement,
        Settlement::Negative(OwnedObservation::Unstarted)
    );
    assert!(!f.marker().exists()); // refused before any spawn
    assert_eq!(f.count("SELECT COUNT(*) FROM resource_leases"), 0);
    // The operator-facing refusal word is the payload-carrying projection:
    // the closed OwnedFailure enum serializes the framework name itself,
    // not only the category, so the word an operator reads is claude.
    let output: String = f
        .sql()
        .query_row(
            "SELECT output FROM runner_outputs WHERE dispatch_id='dispatch'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let refusal: serde_json::Value = serde_json::from_str(&output).unwrap();
    assert_eq!(
        refusal["host_owned_failure"]["unsupported_runner"]["framework"],
        "claude"
    );
    drop(report);
    f.domain.shutdown().await.unwrap();
}

#[tokio::test]
async fn native_owned_dispatch_database_lock_refuses_before_spawn() {
    let f = Fixture::new();
    let lock = f.sql();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    let mut operation = f.operation("normal");
    // Existing SQLite busy timeout (100ms) remains unchanged. This is a known
    // lock failure before Started, not a claimed lost-response simulation.
    let mut report = operation.wait().await.unwrap();
    assert!(!f.marker().exists());
    assert_eq!(f.state(), "leased");
    lock.execute_batch("ROLLBACK").unwrap();
    assert_eq!(report.failure, Some(Failure::Admission));
    assert!(!f.marker().exists());
    assert_eq!(report.settlement, Settlement::Unknown);
    assert_eq!(f.state(), "leased");
    assert_eq!(f.count("SELECT COUNT(*) FROM resource_leases"), 1);
    assert_eq!(
        report.retry_reconcile().await,
        Settlement::Negative(OwnedObservation::Unstarted)
    );
    assert_eq!(f.state(), "superseded");
    assert_eq!(f.count("SELECT COUNT(*) FROM resource_leases"), 0);
    drop(report);
    f.domain.shutdown().await.unwrap();
}

#[tokio::test]
async fn native_owned_dispatch_deadline_stops_and_fences() {
    let f = Fixture::new();
    let mut operation = Operation::start(
        f.domain.clone(),
        f.cap.clone(),
        f.host("silent", "work", false),
        Limits {
            operation_ms: 2000,
            response_ms: 2000,
        },
    )
    .unwrap();
    let at = std::time::Instant::now();
    let report = operation.wait().await.unwrap();
    assert_eq!(report.failure, Some(Failure::Deadline));
    assert!(f.marker().exists(), "deadline fixture must actually launch");
    assert!(at.elapsed() < Duration::from_secs(15));
    f.quarantined();
    drop(report);
    f.domain.shutdown().await.unwrap();
}

/// Scenario "A spawn that outlives the operation budget is abandoned, fenced
/// and never orphaned": the double stalls the blocking spawn thread past the
/// granted budget; the bounded await expires; the operation returns
/// SpawnFailed with the ADR's Cleanup::Unknown{TimedOut}; the fence is
/// recorded BEFORE the late child is stopped and reaped (asserted by row
/// observation after wait(), not by assuming the no-child ordering); the late
/// child — a REAL probe — is reaped through the custody handoff or the
/// process-group Drop backstop, never orphaned; the guardian's own 5s Prepare
/// watch is the third layer and may fire or be pre-empted, both acceptable.
#[tokio::test]
async fn native_owned_dispatch_spawn_outliving_budget_is_fenced() {
    let f = Fixture::new();
    // `silent`: the late child pulses while alive, so "appeared, then went
    // quiet" is real reaping evidence against a live process.
    let host = f
        .host("silent", "work", false)
        .with_guardian_prepare_stall();
    let mut operation = Operation::start(
        f.domain.clone(),
        f.cap.clone(),
        host,
        Limits {
            operation_ms: 2000,
            response_ms: 2000,
        },
    )
    .unwrap();
    let at = std::time::Instant::now();
    let report = operation.wait().await.unwrap();
    // The operation returned within its budget plus the checkpoint cadence —
    // the deadline was enforced across the spawn, not just around it.
    assert!(at.elapsed() < Duration::from_secs(15));
    // The uncertain-start word, never a plain Deadline: not-started is
    // unprovable through a timed-out handshake.
    assert_eq!(report.failure, Some(Failure::SpawnFailed));
    assert_eq!(
        report.settlement,
        Settlement::Negative(OwnedObservation::Fenced)
    );
    // The fence itself, with the attempt fenced exactly as today's
    // SpawnFailed path (ADR-053 amendment): the store rows precede the stop
    // of the late child, asserted by reading them at this point — the child
    // may still be running while these hold.
    f.quarantined();
    drop(report);
    // The late child is stopped and reaped, never orphaned: the pulse marker
    // stops growing once the custody handoff (or the Drop backstop's socket
    // EOF, which triggers the guardian's own process-group kill) reaches it.
    // The stall exceeds the budget, so the child started only after the
    // fence; its pulse may exist briefly and must go quiet.
    let pulse = f.work.join("owned-dispatch.pulse");
    let bounded = std::time::Instant::now() + Duration::from_secs(15);
    let mut before = fs::metadata(&pulse).map_or(0, |v| v.len());
    while std::time::Instant::now() < bounded {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let now = fs::metadata(&pulse).map_or(0, |v| v.len());
        if now == before {
            break;
        }
        before = now;
    }
    let settled = fs::metadata(&pulse).map_or(0, |v| v.len());
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        fs::metadata(&pulse).map_or(0, |v| v.len()),
        settled,
        "the late child's pulse went quiet: stopped and reaped, never orphaned"
    );
    f.domain.shutdown().await.unwrap();
}

#[tokio::test]
async fn native_owned_dispatch_fixture_artifacts_are_temp_owned() {
    let root_path = {
        let f = Fixture::new();
        let root_canonical = f.root.path().canonicalize().unwrap();
        let mut operation = f.operation("normal");
        f.entered().await;
        let report = operation.wait().await.unwrap();
        drop(report);
        // Every marker lives under the TempDir-owned work directory — never a
        // production state directory. Paths are compared canonicalized, not by
        // a separator-assuming string (the fixture work dir is a Unicode path).
        assert!(
            f.work.starts_with(&root_canonical),
            "fixture markers must live under the temp root"
        );
        assert!(
            f.work.join("owned-dispatch.entered").is_file(),
            "fixture must write its entry marker"
        );
        assert!(
            f.work.join("owned-dispatch.requests").is_file(),
            "fixture must write its request journal"
        );
        // No owned-dispatch.* path is written anywhere the production state
        // directory reaches.
        let state = f.root.path().join("state");
        for entry in std::fs::read_dir(&state).unwrap() {
            let entry = entry.unwrap();
            assert!(
                !entry
                    .file_name()
                    .to_string_lossy()
                    .contains("owned-dispatch"),
                "no owned-dispatch path may reach the production state directory"
            );
        }
        f.domain.shutdown().await.unwrap();
        f.root.path().to_owned()
    };
    // The owner is dropped: nothing survives the drop.
    assert!(
        !root_path.exists(),
        "temp-owned fixture artifacts must self-clean on drop"
    );
}
