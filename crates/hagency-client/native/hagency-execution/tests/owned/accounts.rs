use super::*;
#[cfg(unix)]
#[tokio::test]
async fn native_local_codex_host() {
    for choice in [
        "selected",
        "preset",
        "seat",
        "replacement",
        "workspace",
        "during",
    ] {
        let f = Fixture::configured(false);
        let root = f.root.path().canonicalize().unwrap();
        let home = root.join("provider-home");
        let codex = root.join("provider-codex");
        fs::create_dir(&home).unwrap();
        fs::create_dir(&codex).unwrap();
        fs::write(codex.join("fixture-account-marker"), "selected-local").unwrap();
        let binding = hagency_execution::LocalCodex::new(
            if choice == "preset" {
                "foreign"
            } else {
                "pool"
            }
            .into(),
            if choice == "seat" { "foreign" } else { "seat" }.into(),
            home.clone(),
            if choice == "workspace" {
                f.work.clone()
            } else {
                codex.clone()
            },
        )
        .unwrap();
        let host = f
            .host(
                if choice == "during" {
                    "silent"
                } else {
                    "local-account"
                },
                "work",
                false,
            )
            .with_local_codex(binding)
            .unwrap();
        if choice == "replacement" {
            fs::rename(&codex, root.join("original-codex")).unwrap();
            fs::create_dir(&codex).unwrap();
        }
        let mut operation =
            Operation::start(f.domain.clone(), f.cap.clone(), host, limits()).unwrap();
        if choice == "during" {
            f.entered().await;
            fs::rename(&codex, root.join("original-codex")).unwrap();
            fs::create_dir(&codex).unwrap();
        }
        let report = operation.wait().await.unwrap();
        match choice {
            // The local login is its seat: a binding naming another preset on
            // the same seat (a console copy of the resource) runs the same way.
            "selected" | "preset" => {
                assert_eq!(report.protocol, Protocol::Completed, "{:?}", report.failure);
                assert_eq!(report.failure, None);
                let observation: serde_json::Value = serde_json::from_slice(
                    &fs::read(f.work.join("local-account-observed.json")).unwrap(),
                )
                .unwrap();
                assert_eq!(
                    observation,
                    json!({"selected":true,"same_home":false,"ambient_key":false})
                );
                assert_eq!(f.count("SELECT COUNT(*) FROM managed_accounts"), 0);
                assert_eq!(
                    f.count("SELECT COUNT(*) FROM account_login_observations"),
                    0
                );
                assert_eq!(report.canonical_status, Some(TaskState::InProgress));
            }
            "during" => {
                // ADR-181: the check that lost the authority and its cause are
                // named, not discarded: the provider directory was replaced.
                assert_eq!(
                    report.failure,
                    Some(Failure::LostAuthority {
                        site: hagency_execution::AuthoritySite::LocalCodexCheck,
                        cause: hagency_execution::AuthorityCause::Io,
                    })
                );
                f.quarantined();
            }
            _ => {
                assert_eq!(report.protocol, Protocol::NotStarted, "{choice}");
                assert!(!f.marker().exists(), "{choice}");
            }
        }
        assert!(fs::read_to_string(home.join("auth.json")).is_err());
        drop(report);
        f.domain.shutdown().await.unwrap();
    }
}

/// A pool found bound to a retired sign-in folder after the selector leased
/// its dispatch is refused by the Host admission before any process starts:
/// neither trusts the other's cache.
#[tokio::test]
async fn native_host_admission_refuses_a_retired_sign_in_folder() {
    let f = Fixture::new();
    let sql = f.sql();
    sql.execute(
        "INSERT INTO managed_accounts(id,ordinal,generation,state) VALUES('account_folder',1,1,'uncertain')",
        [],
    )
    .unwrap();
    sql.execute("INSERT INTO resource_accounts VALUES('pool','account_folder',1)", [])
        .unwrap();
    let host = f.host("normal", "work", false);
    let mut operation = Operation::start(f.domain.clone(), f.cap.clone(), host, limits()).unwrap();
    let report = operation.wait().await.unwrap();
    assert_eq!(report.failure, Some(Failure::Admission));
    assert_eq!(report.protocol, Protocol::NotStarted);
    assert!(!f.marker().exists());
    drop(report);
    drop(operation);
    f.domain.shutdown().await.unwrap();
}
