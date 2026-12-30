mod sdk_resume_tests {
    use super::*;

    #[test]
    fn ohos_resume_binds_the_entire_sandbox_and_owner_path() {
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let haps = root.path().join("data/storage/el2/base/haps");
        let state = haps.join("entry/files/native-owner/owner_a");
        std::fs::create_dir_all(&state).unwrap();
        let origin = "https://example.org/";
        let owner = "@owner:test";
        NativeOwner::write_test_resume_record(&state, origin, owner, "sdk-client", true);
        assert_eq!(
            NativeOwner::matrix_resume_client_id(&state, origin, owner).unwrap(),
            "sdk-client"
        );
        let file = "server-login-sdk-resume.json";
        let bytes = std::fs::read(state.join(file)).unwrap();
        let record: Value = serde_json::from_slice(&bytes).unwrap();
        let canonical = state.canonicalize().unwrap();
        assert_eq!(record["version"], 1);
        assert_eq!(
            record["scope"],
            URL_SAFE_NO_PAD.encode(Sha256::digest(canonical.to_str().unwrap().as_bytes()))
        );
        for other in ["entry/files/native-owner/owner_b", "other/files/native-owner/owner_a"] {
            let copy = haps.join(other);
            std::fs::create_dir_all(&copy).unwrap();
            hagency_store::private::write_new(&copy.join(file), &bytes).unwrap();
            assert_eq!(
                NativeOwner::matrix_resume_client_id(&copy, origin, owner).unwrap_err().code,
                "native_resume_unavailable"
            );
        }
    }

    fn source() -> Arc<Source> {
        Arc::new(Source {
            token: std::sync::Mutex::new("sdk-first".into()),
            current: Arc::new(AtomicBool::new(true)),
            error_code: "matrix_account_changed",
            calls: std::sync::atomic::AtomicUsize::new(0),
            refreshes: std::sync::atomic::AtomicUsize::new(0),
        })
    }

    fn assert_revocation(state: &std::path::Path, reason: &str) {
        let history: Vec<Value> = serde_json::from_slice(
            &std::fs::read(state.join("server-login-revocation-history.json")).unwrap(),
        ).unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0]["reason"], reason);
        assert!(history[0]["unix_ms"].as_u64().unwrap() > 0);
        assert_eq!(history[0].as_object().unwrap().len(), 2);
    }

    fn count(records: &Arc<std::sync::Mutex<Vec<(String, Value)>>>, suffix: &str) -> usize {
        records
            .lock()
            .unwrap()
            .iter()
            .filter(|(p, _)| p.ends_with(suffix))
            .count()
    }

    struct ExplicitSignIn(Arc<Source>, AtomicBool);
    impl MatrixTokenSource for ExplicitSignIn {
        fn permits_explicit_reenrollment(&self) -> bool {
            self.0.current.load(Ordering::Acquire) && self.1.load(Ordering::Acquire)
        }
        fn consume_explicit_reenrollment(&self) -> bool {
            self.0.current.load(Ordering::Acquire) && self.1.swap(false, Ordering::AcqRel)
        }
        fn access_token(
            &self,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<Output = Result<MatrixAccessToken, NativeError>>
                    + Send
                    + '_,
            >,
        > {
            self.0.access_token()
        }
    }

    struct SingleSignIn {
        source: Arc<Source>,
        available: AtomicBool,
    }
    impl MatrixTokenSource for SingleSignIn {
        fn permits_explicit_reenrollment(&self) -> bool {
            self.source.current.load(Ordering::Acquire) && self.available.load(Ordering::Acquire)
        }
        fn consume_explicit_reenrollment(&self) -> bool {
            self.source.current.load(Ordering::Acquire)
                && self.available.swap(false, Ordering::AcqRel)
        }
        fn access_token(
            &self,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<Output = Result<MatrixAccessToken, NativeError>>
                    + Send
                    + '_,
            >,
        > {
            self.source.access_token()
        }
    }

    #[tokio::test]
    async fn slow_local_clock_allows_owner_session_and_project_adoption() {
        use crate::native_owner::{ManagementCommand, ManagementPackage, ManagementPermission};
        let mode = Arc::new(std::sync::atomic::AtomicU16::new(SERVER_CLOCK_32_SECONDS_AHEAD));
        let (origin, requests, task) = fixture_controlled("@owner:test", None, mode).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let state = root.path().join("state");
        let owner = NativeOwner::open_with_matrix(&state, &origin, "@owner:test", source()).await.unwrap();
        owner.suspend().await.unwrap();
        drop(owner);
        let owner = NativeOwner::open_with_matrix(&state, &origin, "@owner:test", source()).await.unwrap();
        let manager = owner.management(ManagementPackage {
            digest: "a".repeat(64),
            instance: 1,
            account_epoch: 1,
            permissions: vec![ManagementPermission::ReadConnections],
        }).await.unwrap();
        assert_eq!(manager.central(ManagementCommand::Session {}).await.unwrap()["account"], "@owner:test");
        let project = owner.execute(Command::AdoptProject {
            space_id: "!space:test".into(),
            project_folder: None,
        }).await.unwrap();
        assert_eq!(project["id"], "project_1");
        assert_eq!(count(&requests, "/devices"), 1);
        assert_eq!(count(&requests, "/projects/adopt"), 1);
        owner.shutdown().await;
        task.abort();
    }

    #[tokio::test]
    async fn a_restore_on_a_clock_behind_the_servers_holds_its_proof_to_where_the_devices_count_ends() {
        let mode = Arc::new(std::sync::atomic::AtomicU16::new(0));
        let (origin, requests, task) = fixture_controlled("@owner:test", None, mode.clone()).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let state = root.path().join("state");
        let owner = NativeOwner::open_with_matrix(&state, &origin, "@owner:test", source()).await.unwrap();
        owner.suspend().await.unwrap();
        drop(owner);
        // This computer's clock is now 32 s behind the server's, which dates
        // its answers: the end the device's proof states reads 32 s late
        // here. The restore's renewal is granted two minutes, so the restored
        // proof ends with the device's. Held to its stated end, a proof that
        // a sleep soon after the restore ran past would be kept up to 32 s
        // past the server's end.
        mode.store(SERVER_CLOCK_32_SECONDS_AHEAD_DEVICE_ENDS_FIRST, Ordering::Release);
        let renewals = count(&requests, "/renew");
        let owner = NativeOwner::open_with_matrix(&state, &origin, "@owner:test", source()).await.unwrap();
        // The end the restore gave, after its own renewal and no other.
        assert_eq!(count(&requests, "/renew"), renewals + 1);
        assert_eq!(count(&requests, "/devices/current"), 1);
        held_to_its_count(held_end_ms(&owner).await, Duration::from_secs(30), "restore");
        owner.shutdown().await;
        task.abort();
    }

    #[tokio::test]
    async fn sdk_successful_authorization_consumes_signin_before_later_remote_revocation() {
        for restore in [false, true] {
            let mode = Arc::new(std::sync::atomic::AtomicU16::new(0));
            let (origin, records, task) =
                fixture_controlled("@owner:test", None, mode.clone()).await;
            let root =
                hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
            let state = root.path().join("state");
            if restore {
                let first = NativeOwner::open_with_matrix(&state, &origin, "@owner:test", source())
                    .await
                    .unwrap();
                first.suspend().await.unwrap();
                drop(first);
            }
            let sdk = Arc::new(SingleSignIn {
                source: source(),
                available: AtomicBool::new(true),
            });
            let native = NativeOwner::open_with_matrix(&state, &origin, "@owner:test", sdk.clone())
                .await
                .unwrap();
            assert_eq!(count(&records, "/devices"), 1);
            let console = native.test_console();
            let login = &console.0.server_login;
            mode.store(9, Ordering::Release);
            assert_eq!(
                login
                    .authorize_matrix(console, &origin, "@owner:test", sdk.clone())
                    .await
                    .err(),
                Some("sign_in_required")
            );
            mode.store(0, Ordering::Release);
            assert_eq!(
                login
                    .authorize_matrix(console, &origin, "@owner:test", sdk.clone())
                    .await
                    .err(),
                Some("native_resume_revoked"),
                "an old explicit sign-in cannot replace a subsequently revoked native device"
            );
            assert_eq!(count(&records, "/devices"), 1);
            native.shutdown_checked().await.unwrap();
            task.abort();
        }
    }
    struct WithdrawnSignIn {
        source: Arc<Source>,
        checks: std::sync::atomic::AtomicUsize,
    }

    struct AdvertisedOnly(Arc<Source>);
    impl MatrixTokenSource for AdvertisedOnly {
        fn permits_explicit_reenrollment(&self) -> bool {
            true
        }
        fn access_token(
            &self,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<Output = Result<MatrixAccessToken, NativeError>>
                    + Send
                    + '_,
            >,
        > {
            self.0.access_token()
        }
    }
    #[tokio::test]
    async fn sdk_explicit_reenrollment_requires_atomic_permission_before_device_post() {
        let (origin, records, task) = fixture("@owner:test", None).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let state = root.path().join("state");
        let first = NativeOwner::open_with_matrix(&state, &origin, "@owner:test", source())
            .await
            .unwrap();
        first.shutdown_checked().await.unwrap();
        drop(first);
        let denied = NativeOwner::open_with_matrix(
            &state,
            &origin,
            "@owner:test",
            Arc::new(AdvertisedOnly(source())),
        )
        .await
        .err()
        .unwrap();
        assert_eq!(denied.code, "matrix_account_changed");
        assert_eq!(
            count(&records, "/devices"),
            1,
            "a readable true flag alone cannot replace the device"
        );
        task.abort();
    }
    impl MatrixTokenSource for WithdrawnSignIn {
        fn permits_explicit_reenrollment(&self) -> bool {
            self.checks.fetch_add(1, Ordering::AcqRel) == 0
        }
        fn access_token(
            &self,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<Output = Result<MatrixAccessToken, NativeError>>
                    + Send
                    + '_,
            >,
        > {
            self.source.access_token()
        }
    }

    #[tokio::test]
    async fn sdk_source_loss_during_renewal_closes_local_proof_without_revoking_saved_account() {
        let (origin, records, task) = fixture("@owner:test", None).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let state = root.path().join("state");
        let sdk = source();
        let native = NativeOwner::open_with_matrix(&state, &origin, "@owner:test", sdk.clone())
            .await
            .unwrap();
        let login = &native.test_console().0.server_login;
        let old = login.authorized_device().await.unwrap();
        let original = std::fs::read(state.join("server-login-sdk-resume.json")).unwrap();
        for session in login.sessions.lock().await.values_mut() {
            session.checked = Instant::now() - Duration::from_secs(6);
        }
        // Reproduce the window before NativeOwner retirement observes the
        // trusted SDK service changing account. No host-ordering assumption.
        sdk.current.store(false, Ordering::Release);
        assert!(login.authorized_device().await.is_err());
        assert!(old.bearer().is_err());
        assert_eq!(
            std::fs::read(state.join("server-login-sdk-resume.json")).unwrap(),
            original
        );
        assert!(login.revocations.lock().await.is_empty());
        assert_eq!(count(&records, "/sessions/current"), 0);
        native.suspend().await.unwrap();
        drop(native);
        let resumed = NativeOwner::open_with_matrix(&state, &origin, "@owner:test", source())
            .await
            .unwrap();
        let current = resumed
            .test_console()
            .0
            .server_login
            .authorized_device()
            .await
            .unwrap();
        assert_eq!(current.device_id(), old.device_id());
        assert_eq!(current.generation(), old.generation());
        assert_eq!(count(&records, "/devices"), 1);
        resumed.shutdown_checked().await.unwrap();
        task.abort();
    }

    #[tokio::test]
    async fn sdk_normal_restart_renews_same_original_device_without_registration() {
        let (origin, records, task) = fixture("@owner:test", None).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let state = root.path().join("state");
        let native = NativeOwner::open_with_matrix(&state, &origin, "@owner:test", source())
            .await
            .unwrap();
        let old = native
            .test_console()
            .0
            .server_login
            .authorized_device()
            .await
            .unwrap();
        let original = std::fs::read(state.join("server-login-sdk-resume.json")).unwrap();
        native.suspend().await.unwrap();
        assert!(
            old.bearer().is_err(),
            "retired process capability cannot be restored"
        );
        drop(native);
        let resumed = NativeOwner::open_with_matrix(&state, &origin, "@owner:test", source())
            .await
            .unwrap();
        let new = resumed
            .test_console()
            .0
            .server_login
            .authorized_device()
            .await
            .unwrap();
        assert_eq!(new.device_id(), old.device_id());
        assert_eq!(new.generation(), old.generation());
        assert_eq!(new.token, old.token);
        assert_eq!(
            std::fs::read(state.join("server-login-sdk-resume.json")).unwrap(),
            original
        );
        assert_eq!(count(&records, "/devices"), 1);
        assert_eq!(count(&records, "/sessions/pasion"), 1);
        assert_eq!(count(&records, "/devices/current"), 1);
        assert!(count(&records, "/renew") >= 1);
        resumed.shutdown().await;
        task.abort();
    }

    #[tokio::test]
    async fn sdk_resume_unavailable_preserves_exact_credentials_and_never_rotates() {
        // A device proof without the server's date that the local clock reads
        // as longer than the default window (12) is not among them: a restore
        // reads it as a renewal does (see
        // `sdk_resume_holds_an_undated_long_device_proof_to_the_default_window`).
        for mode_value in [2, 6, 7] {
            let mode = Arc::new(std::sync::atomic::AtomicU16::new(0));
            let (origin, records, task) =
                fixture_controlled("@owner:test", None, mode.clone()).await;
            let root =
                hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
            let state = root.path().join("state");
            let native = NativeOwner::open_with_matrix(&state, &origin, "@owner:test", source())
                .await
                .unwrap();
            native.suspend().await.unwrap();
            drop(native);
            let original = std::fs::read(state.join("server-login-sdk-resume.json")).unwrap();
            mode.store(mode_value, Ordering::Release);
            let error = NativeOwner::open_with_matrix(&state, &origin, "@owner:test", source())
                .await
                .err()
                .unwrap();
            assert!(
                ServerLogin::preserves_sdk_resume(&error.code),
                "{}",
                error.code
            );
            assert_eq!(
                std::fs::read(state.join("server-login-sdk-resume.json")).unwrap(),
                original
            );
            assert_eq!(count(&records, "/devices"), 1);
            assert_eq!(count(&records, "/sessions/pasion"), 1);
            mode.store(0, Ordering::Release);
            let resumed = NativeOwner::open_with_matrix(&state, &origin, "@owner:test", source())
                .await
                .unwrap();
            assert_eq!(
                resumed
                    .test_console()
                    .0
                    .server_login
                    .authorized_device()
                    .await
                    .unwrap()
                    .generation(),
                1
            );
            resumed.shutdown().await;
            task.abort();
        }
    }

    /// Behind a proxy that drops the server's date, a computer whose clock is
    /// behind reads the device proof of a restore as longer than the default
    /// window. It is held to that window from its request, as a renewal's
    /// proof is, and the same device resumes; it used to be refused, and a
    /// computer more than a second behind could not restore at all.
    #[tokio::test]
    async fn sdk_resume_holds_an_undated_long_device_proof_to_the_default_window() {
        let mode = Arc::new(std::sync::atomic::AtomicU16::new(0));
        let (origin, records, task) = fixture_controlled("@owner:test", None, mode.clone()).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let state = root.path().join("state");
        let native = NativeOwner::open_with_matrix(&state, &origin, "@owner:test", source())
            .await
            .unwrap();
        native.suspend().await.unwrap();
        drop(native);
        let original = std::fs::read(state.join("server-login-sdk-resume.json")).unwrap();
        // The device proof reads 120 s, without the server's date.
        mode.store(12, Ordering::Release);
        let resumed = NativeOwner::open_with_matrix(&state, &origin, "@owner:test", source())
            .await
            .unwrap();
        let device = resumed
            .test_console()
            .0
            .server_login
            .authorized_device()
            .await
            .unwrap();
        assert_eq!(device.generation(), 1);
        assert!(device.valid_until() <= Instant::now() + Duration::from_secs(31));
        assert_eq!(
            std::fs::read(state.join("server-login-sdk-resume.json")).unwrap(),
            original
        );
        assert_eq!(count(&records, "/devices"), 1);
        assert_eq!(count(&records, "/sessions/pasion"), 1);
        resumed.shutdown().await;
        task.abort();
    }

    /// Restores a session behind a proxy that drops the date, on a server
    /// that grants two minutes when asked, renews it once more, and checks
    /// that each renewal asked for the longer window and that the proof is
    /// held to 30 s from the later request. The restore's renewal reaches
    /// the server `restore_ms` late and the one after it `renewal_ms` late,
    /// or their answers come back that late.
    async fn undated_restore_keeps_a_proof(restore_ms: u64, renewal_ms: u64, late_answers: bool) {
        let mode = Arc::new(std::sync::atomic::AtomicU16::new(GRANTED_AS_ASKED_UNDATED));
        let delays = Arc::new(FixtureDelays::default());
        delays.late_answers.store(late_answers, Ordering::Release);
        let (origin, records, task) = fixture_delayed("@owner:test", mode, delays.clone()).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let state = root.path().join("state");
        let native = NativeOwner::open_with_matrix(&state, &origin, "@owner:test", source())
            .await
            .unwrap();
        native.suspend().await.unwrap();
        drop(native);
        delays.renewal_ms.store(restore_ms, Ordering::Release);
        let resumed = NativeOwner::open_with_matrix(&state, &origin, "@owner:test", source())
            .await
            .unwrap();
        delays.renewal_ms.store(renewal_ms, Ordering::Release);
        let login = &resumed.test_console().0.server_login;
        tokio::time::sleep(Duration::from_millis(300)).await;
        let sent = Instant::now();
        login.forget_recent_check().await;
        let device = login.authorized_device().await.unwrap();
        assert!(
            device.valid_until() + STATED_IN_WHOLE_MILLISECONDS >= sent + Duration::from_secs(30),
            "restore {restore_ms} ms, renewal {renewal_ms} ms, late answers {late_answers}"
        );
        assert_eq!(count(&records, "/sessions/pasion"), 1);
        let windows = renewal_windows(&records);
        assert!(windows.len() >= 2, "{windows:?}");
        assert!(windows.iter().all(|window| window == "120000"), "{windows:?}");
        resumed.shutdown().await;
        task.abort();
    }

    #[tokio::test]
    async fn sdk_resume_without_the_servers_date_asks_for_the_longer_window_and_keeps_a_proof() {
        // As after a sign-in: once a renewal asked for 120 s, renewals that
        // asked for less were held to its end while the server kept its own.
        // A restore whose renewal reached the server late held the renewal
        // after it short by as much, beyond two seconds.
        for restore_ms in [0, 500, 2_000, 5_000] {
            undated_restore_keeps_a_proof(restore_ms, 0, false).await;
        }
        undated_restore_keeps_a_proof(5_000, 0, true).await;
    }

    #[tokio::test]
    async fn sdk_resume_without_the_servers_date_keeps_a_proof_through_a_slow_renewal() {
        // A renewal that the caller waits for gets no answer after 8 s: the
        // longest delay leaves that room for a loaded machine.
        for renewal_ms in [500, 2_000, 4_000] {
            undated_restore_keeps_a_proof(0, renewal_ms, false).await;
        }
        undated_restore_keeps_a_proof(0, 2_000, true).await;
    }

    #[tokio::test]
    async fn sdk_resume_on_a_clock_ahead_by_the_whole_window_names_it_and_keeps_the_saved_credential() {
        let mode = Arc::new(std::sync::atomic::AtomicU16::new(0));
        let (origin, _records, task) = fixture_controlled("@owner:test", None, mode.clone()).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let state = root.path().join("state");
        let native = NativeOwner::open_with_matrix(&state, &origin, "@owner:test", source())
            .await
            .unwrap();
        native.suspend().await.unwrap();
        drop(native);
        let original = std::fs::read(state.join("server-login-sdk-resume.json")).unwrap();
        // By the server's date this computer's clock is now forty seconds
        // ahead. The restore read the server's proof as over, and said only
        // that it was unavailable.
        mode.store(SERVER_CLOCK_40_SECONDS_BEHIND, Ordering::Release);
        let error = NativeOwner::open_with_matrix(&state, &origin, "@owner:test", source())
            .await
            .err()
            .expect("a proof read as over cannot restore the session");
        assert_eq!((error.status, error.code.as_str()), super::super::super::CLOCK_AHEAD_FAILURE);
        assert_eq!(
            std::fs::read(state.join("server-login-sdk-resume.json")).unwrap(),
            original
        );
        // Once the clock is set, the same credential is restored.
        mode.store(0, Ordering::Release);
        let resumed = NativeOwner::open_with_matrix(&state, &origin, "@owner:test", source())
            .await
            .unwrap();
        resumed.shutdown().await;
        task.abort();
    }

    #[tokio::test]
    async fn sdk_resume_replaced_or_revoked_device_cannot_become_new_authority() {
        for mode_value in [5, 9] {
            let mode = Arc::new(std::sync::atomic::AtomicU16::new(0));
            let (origin, records, task) =
                fixture_controlled("@owner:test", None, mode.clone()).await;
            let root =
                hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
            let state = root.path().join("state");
            let native = NativeOwner::open_with_matrix(&state, &origin, "@owner:test", source())
                .await
                .unwrap();
            native.suspend().await.unwrap();
            drop(native);
            mode.store(mode_value, Ordering::Release);
            let error = NativeOwner::open_with_matrix(&state, &origin, "@owner:test", source())
                .await
                .err()
                .unwrap();
            assert!(matches!(
                error.code.as_str(),
                "matrix_account_mismatch" | "sign_in_required"
            ));
            assert_eq!(count(&records, "/devices"), 1);
            assert_eq!(count(&records, "/sessions/pasion"), 1);
            let value: Value = serde_json::from_slice(
                &std::fs::read(state.join("server-login-sdk-resume.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(
                value["state"],
                if mode_value == 9 { "revoked" } else { "active" }
            );
            if mode_value == 9 {
                assert_revocation(&state, "device_proof_rejected");
            } else {
                assert!(!state.join("server-login-revocation-history.json").exists());
            }
            task.abort();
        }
    }

    #[tokio::test]
    async fn sdk_initial_registration_is_private_and_uncertain_registration_never_repeats() {
        let mode = Arc::new(std::sync::atomic::AtomicU16::new(8));
        let (origin, records, task) = fixture_controlled("@owner:test", None, mode.clone()).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let state = root.path().join("state");
        let result = NativeOwner::open_with_matrix(&state, &origin, "@owner:test", source()).await;
        assert_eq!(
            result.err().unwrap().code,
            "native_device_registration_unknown"
        );
        mode.store(0, Ordering::Release);
        let result = NativeOwner::open_with_matrix(&state, &origin, "@owner:test", source()).await;
        assert_eq!(
            result.err().unwrap().code,
            "native_device_registration_unknown"
        );
        assert_eq!(count(&records, "/devices"), 1);
        assert_eq!(count(&records, "/sessions/pasion"), 1);
        let bytes = std::fs::read(state.join("server-login-sdk-resume.json")).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("sdk-first"));
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["state"], "registering");
        task.abort();
    }

    #[tokio::test]
    async fn sdk_logout_persists_original_revocation_before_any_network() {
        let (origin, records, task) = fixture("@owner:test", None).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let state = root.path().join("state");
        let native = NativeOwner::open_with_matrix(&state, &origin, "@owner:test", source())
            .await
            .unwrap();
        let login = &native.test_console().0.server_login;
        let old = login.authorized_device().await.unwrap();
        native.retire();
        login.revoke_sdk_resume().unwrap();
        assert!(old.bearer().is_err());
        let value: Value = serde_json::from_slice(
            &std::fs::read(state.join("server-login-sdk-resume.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(value["state"], "revoked");
        assert_eq!(
            count(&records, "/sessions/current"),
            0,
            "tombstone precedes revoke RPC"
        );
        native.shutdown().await;
        assert_revocation(&state, "owner_shutdown");
        drop(native);
        let next = NativeOwner::open_with_matrix(&state, &origin, "@owner:test", source()).await;
        assert_eq!(next.err().unwrap().code, "native_resume_revoked");
        assert_eq!(count(&records, "/devices"), 1);
        task.abort();
    }

    #[tokio::test]
    async fn sdk_device_replacement_requires_consent_and_reuses_the_current_matrix_session() {
        let (origin, records, task) = fixture("@owner:test", None).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let state = root.path().join("state");
        let sdk = source();
        let native = NativeOwner::open_with_matrix(&state, &origin, "@owner:test", sdk.clone())
            .await
            .unwrap();
        native.shutdown_checked().await.unwrap();
        assert_eq!(
            count(&records, "/sessions/current"),
            1,
            "saved and live native session queue one original revoke"
        );
        drop(native);
        let restored = NativeOwner::open_with_matrix(&state, &origin, "@owner:test", sdk.clone())
            .await
            .err()
            .unwrap();
        assert_eq!(restored.code, "native_resume_revoked");
        assert_eq!(count(&records, "/devices"), 1);
        let approved = Arc::new(ExplicitSignIn(sdk.clone(), AtomicBool::new(true)));
        let fresh = NativeOwner::open_with_matrix(
            &state,
            &origin,
            "@owner:test",
            approved.clone(),
        )
        .await
        .unwrap();
        assert!(!approved.permits_explicit_reenrollment());
        assert_eq!(sdk.refreshes.load(Ordering::Acquire), 0);
        assert_eq!(count(&records, "/devices"), 2);
        assert_eq!(count(&records, "/sessions/pasion"), 2);
        let history = records.lock().unwrap().clone();
        let last_register = history
            .iter()
            .rposition(|(p, _)| p.ends_with("/devices"))
            .unwrap();
        let last_revoke = history
            .iter()
            .rposition(|(p, _)| p.ends_with("/sessions/current"))
            .unwrap();
        assert!(
            last_revoke < last_register,
            "old remote native session is revoked before fresh registration"
        );
        fresh.shutdown_checked().await.unwrap();
        let before = count(&records, "/sessions/current");
        fresh.shutdown_checked().await.unwrap();
        assert_eq!(
            count(&records, "/sessions/current"),
            before + 1,
            "a later explicit cleanup may retry the saved original, but never queues it twice in one drain"
        );
        task.abort();
    }

    #[tokio::test]
    async fn sdk_logout_wins_a_late_original_device_restore_reply() {
        let mode = Arc::new(std::sync::atomic::AtomicU16::new(0));
        let gate = Arc::new(ProjectResponseGate::default());
        let (origin, records, task) =
            fixture_with_project_gate("@owner:test", None, mode.clone(), Some(gate.clone())).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let state = root.path().join("state");
        let native = NativeOwner::open_with_matrix(&state, &origin, "@owner:test", source())
            .await
            .unwrap();
        native.suspend().await.unwrap();
        drop(native);
        mode.store(10, Ordering::Release);
        let pending = Arc::new(std::sync::Mutex::new(None::<NativeOwner>));
        let saved = pending.clone();
        let next_state = state.clone();
        let next_origin = origin.clone();
        let open = tokio::spawn(async move {
            NativeOwner::open_with_matrix_guarded(
                &next_state,
                &next_origin,
                "@owner:test",
                source(),
                move |owner| {
                    *saved.lock().unwrap() = Some(owner.clone());
                    Ok(())
                },
            )
            .await
        });
        tokio::time::timeout(Duration::from_secs(10), gate.entered.notified())
            .await
            .unwrap();
        let pending = pending.lock().unwrap().take().unwrap();
        pending.retire();
        pending
            .test_console()
            .0
            .server_login
            .revoke_sdk_resume()
            .unwrap();
        gate.release.notify_one();
        assert_eq!(
            open.await.unwrap().err().unwrap().code,
            "matrix_account_changed"
        );
        pending.shutdown_checked().await.unwrap();
        drop(pending);
        let record: Value = serde_json::from_slice(
            &std::fs::read(state.join("server-login-sdk-resume.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(record["state"], "revoked");
        assert_eq!(count(&records, "/devices"), 1);
        task.abort();
    }

    #[tokio::test]
    async fn sdk_unopened_saved_account_logout_is_exact_locked_and_durable() {
        let (origin, records, task) = fixture("@owner:test", None).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let absent = root.path().join("absent");
        assert!(
            !NativeOwner::revoke_saved_matrix_resumption(&absent, &origin, "@owner:test").unwrap()
        );
        assert!(!absent.exists());
        let state = root.path().join("state");
        let native = NativeOwner::open_with_matrix(&state, &origin, "@owner:test", source())
            .await
            .unwrap();
        let before = std::fs::read(state.join("server-login-sdk-resume.json")).unwrap();
        assert_eq!(
            NativeOwner::revoke_saved_matrix_resumption(&state, &origin, "@owner:test")
                .unwrap_err()
                .code,
            "native_owner_state_busy"
        );
        assert_eq!(
            std::fs::read(state.join("server-login-sdk-resume.json")).unwrap(),
            before
        );
        native.suspend().await.unwrap();
        drop(native);
        assert_eq!(
            NativeOwner::revoke_saved_matrix_resumption(&state, &origin, "@other:test")
                .unwrap_err()
                .code,
            "matrix_account_mismatch"
        );
        assert_eq!(
            std::fs::read(state.join("server-login-sdk-resume.json")).unwrap(),
            before
        );
        assert!(
            NativeOwner::revoke_saved_matrix_resumption(&state, &origin, "@owner:test").unwrap()
        );
        assert!(
            NativeOwner::revoke_saved_matrix_resumption(&state, &origin, "@owner:test").unwrap()
        );
        assert_eq!(
            count(&records, "/sessions/current"),
            0,
            "saved-account logout performs no network call"
        );
        assert_revocation(&state, "saved_account_logout");
        let pending: Value = serde_json::from_slice(
            &std::fs::read(state.join("server-login-revocations.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(pending.as_array().unwrap().len(), 1);
        let error = NativeOwner::open_with_matrix(&state, &origin, "@owner:test", source())
            .await
            .err()
            .unwrap();
        assert_eq!(error.code, "native_resume_revoked");
        assert_eq!(count(&records, "/devices"), 1);
        task.abort();
    }

    #[tokio::test]
    async fn sdk_resume_record_cannot_be_copied_to_another_owner_root() {
        let (origin, records, task) = fixture("@owner:test", None).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let state = root.path().join("original");
        let native = NativeOwner::open_with_matrix(&state, &origin, "@owner:test", source())
            .await
            .unwrap();
        native.suspend().await.unwrap();
        drop(native);
        let other = root.path().join("other");
        crate::owner_host::initialize(&other).unwrap();
        hagency_store::private::replace(
            &other.join("server-login-sdk-resume.json"),
            &std::fs::read(state.join("server-login-sdk-resume.json")).unwrap(),
        )
        .unwrap();
        assert!(
            NativeOwner::revoke_saved_matrix_resumption(&other, &origin, "@owner:test").is_err()
        );
        assert!(
            NativeOwner::open_with_matrix(&other, &origin, "@owner:test", source())
                .await
                .is_err()
        );
        assert_eq!(count(&records, "/devices"), 1);
        let resumed = NativeOwner::open_with_matrix(&state, &origin, "@owner:test", source())
            .await
            .unwrap();
        resumed.shutdown().await;
        task.abort();
    }

    #[tokio::test]
    async fn sdk_missing_saved_credential_never_silently_registers_a_known_owner() {
        let (origin, records, task) = fixture("@owner:test", None).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let state = root.path().join("state");
        let native = NativeOwner::open_with_matrix(&state, &origin, "@owner:test", source())
            .await
            .unwrap();
        native.suspend().await.unwrap();
        drop(native);
        std::fs::remove_file(state.join("server-login-sdk-resume.json")).unwrap();
        let error = NativeOwner::open_with_matrix(&state, &origin, "@owner:test", source())
            .await
            .err()
            .unwrap();
        assert_eq!(error.code, "native_resume_missing");
        assert_eq!(count(&records, "/devices"), 1);
        let withdrawn = Arc::new(WithdrawnSignIn {
            source: source(),
            checks: std::sync::atomic::AtomicUsize::new(0),
        });
        let error = NativeOwner::open_with_matrix(&state, &origin, "@owner:test", withdrawn)
            .await
            .err()
            .unwrap();
        assert_eq!(error.code, "matrix_account_changed");
        assert_eq!(
            count(&records, "/devices"),
            1,
            "fresh-login provenance is rechecked before the generation-changing POST"
        );
        let explicit = NativeOwner::open_with_matrix(
            &state,
            &origin,
            "@owner:test",
            Arc::new(ExplicitSignIn(source(), AtomicBool::new(true))),
        )
        .await
        .unwrap();
        assert_eq!(count(&records, "/devices"), 2);
        explicit.shutdown_checked().await.unwrap();
        task.abort();
    }

    #[tokio::test]
    async fn sdk_legacy_explicit_logout_command_tombstones_the_saved_credential() {
        let (origin, _, task) = fixture("@owner:test", None).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let state = root.path().join("state");
        let native = NativeOwner::open_with_matrix(&state, &origin, "@owner:test", source())
            .await
            .unwrap();
        native.execute(Command::Logout).await.unwrap();
        let value: Value = serde_json::from_slice(
            &std::fs::read(state.join("server-login-sdk-resume.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(value["state"], "revoked");
        native.suspend().await.unwrap();
        drop(native);
        assert_eq!(
            NativeOwner::open_with_matrix(&state, &origin, "@owner:test", source())
                .await
                .err()
                .unwrap()
                .code,
            "native_resume_revoked"
        );
        task.abort();
    }

    #[tokio::test]
    async fn ios_container_uuid_rotation_preserves_resumed_device_and_rejects_cross_root_copy() {
        let (origin, records, task) = fixture("@owner:test", None).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let apps_dir = root.path().join("Devices/3C0AA924-214A-498C-A3B3-ACA76D82E644/data/Containers/Data/Application");
        let container_v1 = apps_dir.join("11111111-2222-3333-4444-555555555555");
        let state_v1 = container_v1.join("Library/Application Support/org.hagency.desktop/native-owner/owner_a");

        let native = NativeOwner::open_with_matrix(&state_v1, &origin, "@owner:test", source())
            .await
            .unwrap();
        let old_device = native
            .test_console()
            .0
            .server_login
            .authorized_device()
            .await
            .unwrap();
        let v2_json: Value = serde_json::from_slice(
            &std::fs::read(state_v1.join("server-login-sdk-resume.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(v2_json["version"], 2);
        native.suspend().await.unwrap();
        drop(native);

        // Simulate iOS reinstalling/updating the app by rotating the Data Container UUID.
        let container_v2 = apps_dir.join("8AB79164-E855-4303-91F2-F8E759C78F77");
        std::fs::rename(&container_v1, &container_v2).unwrap();
        let state_v2 = container_v2.join("Library/Application Support/org.hagency.desktop/native-owner/owner_a");

        assert_eq!(
            NativeOwner::matrix_resume_client_id(&state_v2, &origin, "@owner:test").unwrap(),
            "sdk-client"
        );
        let resumed = NativeOwner::open_with_matrix(&state_v2, &origin, "@owner:test", source())
            .await
            .unwrap();
        let new_device = resumed
            .test_console()
            .0
            .server_login
            .authorized_device()
            .await
            .unwrap();
        assert_eq!(new_device.device_id(), old_device.device_id());
        assert_eq!(new_device.generation(), old_device.generation());
        assert_eq!(count(&records, "/devices"), 1);
        resumed.suspend().await.unwrap();
        drop(resumed);

        // Copying the v2 record (even alongside server-login.json) to another owner root inside
        // the same iOS container is still rejected.
        let other_root = container_v2.join("Library/Application Support/org.hagency.desktop/native-owner/owner_b");
        crate::owner_host::initialize(&other_root).unwrap();
        for name in ["server-login-sdk-resume.json", "server-login.json"] {
            hagency_store::private::replace(
                &other_root.join(name),
                &std::fs::read(state_v2.join(name)).unwrap(),
            )
            .unwrap();
        }
        assert!(NativeOwner::revoke_saved_matrix_resumption(&other_root, &origin, "@owner:test").is_err());
        assert!(NativeOwner::open_with_matrix(&other_root, &origin, "@owner:test", source()).await.is_err());
        assert_eq!(count(&records, "/devices"), 1);
        task.abort();
    }

    #[tokio::test]
    async fn legacy_v1_ios_container_record_upgrades_across_uuid_rotation() {
        let (origin, records, task) = fixture("@owner:test", None).await;
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let apps_dir = root.path().join("Devices/3C0AA924-214A-498C-A3B3-ACA76D82E644/data/Containers/Data/Application");
        let container_v1 = apps_dir.join("22222222-3333-4444-5555-666666666666");
        let state_v1 = container_v1.join("Library/Application Support/org.hagency.desktop/native-owner/b5f9d5278644d5fb208ddff942eb2cbe122456dac8ee420aba4f9b73b69d623d");

        let native = NativeOwner::open_with_matrix(&state_v1, &origin, "@owner:test", source())
            .await
            .unwrap();
        let old_device = native
            .test_console()
            .0
            .server_login
            .authorized_device()
            .await
            .unwrap();
        native.suspend().await.unwrap();
        drop(native);

        // Rewrite `server-login-sdk-resume.json` to pre-fix v1 raw-container-UUID format, then rotate container UUID.
        let canon_v1 = state_v1.canonicalize().unwrap();
        let raw_v1_scope = URL_SAFE_NO_PAD.encode(Sha256::digest(canon_v1.to_str().unwrap().as_bytes()));
        let mut legacy: Value = serde_json::from_slice(
            &std::fs::read(state_v1.join("server-login-sdk-resume.json")).unwrap(),
        )
        .unwrap();
        legacy["version"] = json!(1);
        legacy["scope"] = json!(raw_v1_scope);
        hagency_store::private::replace(
            &state_v1.join("server-login-sdk-resume.json"),
            &serde_json::to_vec(&legacy).unwrap(),
        )
        .unwrap();

        let container_v2 = apps_dir.join("99999999-aaaa-bbbb-cccc-dddddddddddd");
        std::fs::rename(&container_v1, &container_v2).unwrap();
        let state_v2 = container_v2.join("Library/Application Support/org.hagency.desktop/native-owner/b5f9d5278644d5fb208ddff942eb2cbe122456dac8ee420aba4f9b73b69d623d");

        // Copying the legacy v1 record alone into an unmatching root is rejected.
        let foreign = container_v2.join("Library/Application Support/org.hagency.desktop/native-owner/foreign_root");
        crate::owner_host::initialize(&foreign).unwrap();
        hagency_store::private::replace(
            &foreign.join("server-login-sdk-resume.json"),
            &std::fs::read(state_v2.join("server-login-sdk-resume.json")).unwrap(),
        )
        .unwrap();
        assert!(NativeOwner::open_with_matrix(&foreign, &origin, "@owner:test", source()).await.is_err());

        // Opening the legitimate rotated container upgrades the record to v2 and resumes without re-registering.
        let resumed = NativeOwner::open_with_matrix(&state_v2, &origin, "@owner:test", source())
            .await
            .unwrap();
        let new_device = resumed
            .test_console()
            .0
            .server_login
            .authorized_device()
            .await
            .unwrap();
        assert_eq!(new_device.device_id(), old_device.device_id());
        assert_eq!(new_device.generation(), old_device.generation());
        assert_eq!(count(&records, "/devices"), 1);
        let upgraded: Value = serde_json::from_slice(
            &std::fs::read(state_v2.join("server-login-sdk-resume.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(upgraded["version"], 2);
        resumed.shutdown().await;
        task.abort();
    }
}
