mod common;
use common::*;
use hagency_core::{replies::*, tasks::*};
use hagency_store::*;
use serde_json::json;
use std::collections::BTreeSet;

/// Separate Codex sign-in folders are retired. A dispatch whose provisioned
/// pool is still bound to one never runs: the selector parks it with the named
/// reason instead of consuming it, and a start re-checks the same rule. The
/// fixture is the store's own entry points end to end: an engagement admitted
/// over a pool whose provision completed, a verified Matrix session, and one
/// queued dispatch, the exact row the selector evaluates.
struct Fixture {
    _root: tempfile::TempDir,
    db: DomainRepository,
    state: std::path::PathBuf,
    preset_id: String,
}
impl Fixture {
    fn new() -> Self {
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let state = root.path().join("state");
        let mut db = DomainRepository::open(&state).unwrap();
        db.register(&registration()).unwrap();
        let pool = resource("preset_gate", "seat_gate", 1000);
        db.put_resource(&pool).unwrap();
        let proof = proof(&request("gate", "Worker", &pool, 100));
        let e = db.admit(&proof, 1000).unwrap();
        let engagement = e.id.clone();
        db.approve("approve", &proof, 1000).unwrap();
        let effect = db.claim_effect().unwrap().unwrap();
        db.observe_effect(
            &effect.id,
            effect.fence,
            &EffectOutcome::Applied {
                receipt: "fixture".into(),
            },
        )
        .unwrap();
        db.observe_matrix_transport(
            &MatrixTransportObservation {
                engagement_id: e.id.clone(),
                registration_generation: 1,
                generation: 1,
                sender_mxid: "@worker:example.test".into(),
                device_id: "DEVICE_1".into(),
            },
            1001,
        )
        .unwrap();
        db.observe_matrix_room(
            &MatrixRoomObservation {
                engagement_id: e.id,
                registration_generation: 1,
                transport_generation: 1,
                room_id: "!project:example.test".into(),
                generation: 1,
                privacy: RoomPrivacy::Group {},
                joined: BTreeSet::from([
                    "@worker:example.test".into(),
                    "@owner:example.test".into(),
                ]),
                invite_only: true,
                encrypted: true,
            },
            1002,
        )
        .unwrap();
        db.register_workspace("work").unwrap();
        db.resolve_verified_matrix_session(
            &SessionBinding {
                id: "session".into(),
                engagement_id: engagement.clone(),
                room_id: "!project:example.test".into(),
                thread_root: Some("$gate".into()),
            },
            1003,
        )
        .unwrap();
        db.create_canonical_task("task", "session", "Gate task", 1004)
            .unwrap();
        db.enqueue_dispatch(&DispatchInput {
            id: "dispatch".into(),
            session_id: "session".into(),
            task_id: Some("task".into()),
            resources: vec![ResourceLease {
                id: "work".into(),
                exclusive: true,
            }],
            payload: json!({"instruction":"fixture"}),
        })
        .unwrap();
        Self {
            _root: root,
            db,
            state,
            preset_id: pool.preset_id,
        }
    }
    fn sql(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.state.join("domain.sqlite3")).unwrap()
    }
    /// Binds the provisioned pool to a sign-in folder, as one prepared before
    /// the folders were retired was bound.
    fn bind_to_retired_folder(&self) {
        let sql = self.sql();
        sql.execute("INSERT INTO managed_accounts(id,ordinal,generation,state) VALUES('account_folder',1,1,'uncertain')", []).unwrap();
        sql.execute("INSERT INTO resource_accounts VALUES(?1,'account_folder',1)", [&self.preset_id]).unwrap();
    }
    fn dispatch_state(&self) -> (String, i64) {
        self.sql()
            .query_row(
                "SELECT state,fence FROM runner_dispatches WHERE id='dispatch'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
    }
}

/// A pool on its owner's own sign-in runs: the row is selected and starts.
#[test]
fn dispatch_on_the_owners_sign_in_is_consumed() {
    let mut f = Fixture::new();
    let cap =
        f.db.claim_dispatch("runner_a", 1010, 60_000, 120_000, 128)
            .unwrap()
            .expect("a pool on the owner's sign-in is selected");
    f.db.start_dispatch(&cap, 1011).unwrap();
    assert_eq!(f.dispatch_state(), ("started".into(), 1));
}

/// A row whose pool is bound to a retired folder parks with the named reason,
/// not a failure: the row is not dropped, errored or rewritten, and its inputs
/// and custody are unchanged.
#[test]
fn dispatch_on_a_retired_sign_in_folder_parks_with_named_reason() {
    let mut f = Fixture::new();
    f.bind_to_retired_folder();
    let input_before: String = f
        .sql()
        .query_row("SELECT input FROM runner_dispatches WHERE id='dispatch'", [], |r| r.get(0))
        .unwrap();
    assert!(
        f.db.claim_dispatch("runner_a", 1010, 60_000, 120_000, 128)
            .unwrap()
            .is_none()
    );
    assert_eq!(f.dispatch_state(), ("parked".into(), 0), "the park rewrites nothing; the fence stands");
    let input_after: String = f
        .sql()
        .query_row("SELECT input FROM runner_dispatches WHERE id='dispatch'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(input_before, input_after, "the park leaves the inputs untouched");
    let (outcome, reason): (String, Option<String>) = f
        .sql()
        .query_row(
            "SELECT outcome,park_reason FROM runner_attempts WHERE dispatch_id='dispatch' AND fence=0",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(outcome, "parked");
    assert_eq!(reason.as_deref(), Some("account_readiness_unknown"));
    // Custody untouched: the task stays as it was.
    let task_state: String = f
        .sql()
        .query_row("SELECT json_extract(config,'$.status') FROM canonical_tasks WHERE id='task'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(task_state, "created");
}

/// The park is read-time evaluation, not a retry loop: many selector passes
/// later, the row parked once and stayed parked, with one audit row.
#[test]
fn dispatch_park_is_read_time_not_a_retry_loop() {
    let mut f = Fixture::new();
    f.bind_to_retired_folder();
    let mut now = 1010u64;
    for _ in 0..50 {
        assert!(
            f.db.claim_dispatch("runner_a", now, 60_000, 120_000, 128)
                .unwrap()
                .is_none()
        );
        now += 997;
    }
    assert_eq!(f.dispatch_state(), ("parked".into(), 0));
    let attempts: u64 = f
        .sql()
        .query_row("SELECT COUNT(*) FROM runner_attempts WHERE dispatch_id='dispatch'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(attempts, 1, "fifty passes wrote exactly one park row");
}

/// A start re-checks the rule on the same row rather than trusting the
/// selector: a pool found bound by then parks, and the start is refused.
#[test]
fn dispatch_start_rechecks_the_sign_in_rule() {
    let mut f = Fixture::new();
    let cap =
        f.db.claim_dispatch("runner_a", 1010, 60_000, 120_000, 128)
            .unwrap()
            .expect("selected before the binding is seen");
    f.bind_to_retired_folder();
    assert!(matches!(f.db.start_dispatch(&cap, 1011), Err(Error::State)));
    let reason: Option<String> = f
        .sql()
        .query_row(
            "SELECT park_reason FROM runner_attempts WHERE dispatch_id='dispatch' AND outcome='parked'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(reason.as_deref(), Some("account_readiness_unknown"));
}
