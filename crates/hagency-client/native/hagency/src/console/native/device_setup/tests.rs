use super::*;
use crate::console::native::reconciliation_sources::tests::Fixture;
fn package() -> ManagementPackage {
    ManagementPackage {
        digest: "a".repeat(64),
        instance: 1,
        account_epoch: 1,
        permissions: vec![
            Permission::ReadResources,
            Permission::PrepareSourceQuiescence,
        ],
    }
}
#[tokio::test]
async fn current_setup_preview_cancel_and_expiry_create_no_profile_or_quota() {
    let f = Fixture::new().await;
    let context = f.owner.device_setup_context(package(), None).await.unwrap();
    assert!(context.initialization_id.is_none());
    let review = f.owner.review_device_setup(package(), None).await.unwrap();
    assert!(!review.expired());
    drop(review);
    let review = f.owner.review_device_setup(package(), None).await.unwrap();
    assert!(
        f.owner
            .confirm_device_setup(review, package(), || false)
            .await
            .is_err()
    );
    let mut review = f.owner.review_device_setup(package(), None).await.unwrap();
    review.expires = Instant::now() - Duration::from_secs(1);
    assert!(
        f.owner
            .confirm_device_setup(review, package(), || true)
            .await
            .is_err()
    );
    assert!(
        !f.owner
            .0
            .host
            .state_directory()
            .join("adopted-management-initializer-v1.json")
            .exists()
    );
    assert!(
        !f.owner
            .0
            .configuration_stopped
            .load(std::sync::atomic::Ordering::Acquire)
    );
    f.stop().await;
}
#[test]
fn current_setup_confirmation_restart_keeps_current_identity_and_command_receipts() {
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "console::native::device_setup::tests::current_setup_process_child",
            "--exact",
            "--nocapture",
        ])
        .env("HAGENCY_CURRENT_SETUP_PROCESS", "1")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{} {}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}
#[tokio::test]
async fn current_setup_process_child() {
    if std::env::var("HAGENCY_CURRENT_SETUP_PROCESS").as_deref() != Ok("1") {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    initialize_resource_activation_fixture(&root.path().join("installation")).unwrap();
    let f = Fixture::with_configured_installation().await;
    let review = f.owner.review_device_setup(package(), None).await.unwrap();
    let selected = f
        .owner
        .confirm_device_setup(review, package(), || true)
        .await
        .unwrap();
    let id = selected.initialization_id.clone();
    let f = f.restart_onboarding(selected.clone()).await;
    assert_eq!(
        selected.device_setup_phase(&f.owner).await.unwrap(),
        "active"
    );
    assert!(
        f.owner
            .review_device_setup(package(), Some(selected.clone()))
            .await
            .is_err()
    );
    let manager = f.owner.management(package()).await.unwrap();
    assert!(manager.account_enrollment_ready());
    assert!(
        manager
            .resources(Default::default())
            .await
            .unwrap()
            .resources
            .is_empty()
    );
    manager.retire();
    drop(manager);
    let f = f.restart_onboarding(selected.clone()).await;
    let again = f
        .owner
        .current_profile_selection(selected.registry.clone())
        .await
        .unwrap();
    assert_eq!(again.initialization_id, id);
    let manager = f.owner.management(package()).await.unwrap();
    assert!(manager.account_enrollment_ready());
    assert!(
        manager
            .resources(Default::default())
            .await
            .unwrap()
            .resources
            .is_empty()
    );
    manager.retire();
    drop(manager);
    let registry = selected.registry.clone();
    drop(again);
    drop(selected);
    f.stop().await;
    registry.shutdown().await.unwrap();
}

#[tokio::test]
async fn device_reauthorization_requires_live_confirmation_and_restores_grant_and_executor_access() {
    let f = Fixture::new().await;
    let registry =
        OwnerResourceRegistry::isolated_for_tests(&f.temp.path().join("canonical")).unwrap();
    let f = f.initialize_current(registry.clone()).await;
    let initial = f
        .owner
        .current_profile_selection(registry.clone())
        .await
        .unwrap();
    let current_device = initial.device.clone();
    let id = initial.initialization_id.clone();

    // Simulate a profile previously initialized by an older device session of
    // the exact same owner on this machine.
    let path = f
        .owner
        .0
        .host
        .state_directory()
        .join("adopted-management-initializer-v1.json");
    let mut raw: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    raw["originalDevice"] = serde_json::json!("dev_previous_session");
    hagency_store::private::replace(&path, &serde_json::to_vec(&raw).unwrap()).unwrap();
    let stale = f
        .owner
        .current_profile_selection(registry.clone())
        .await
        .unwrap();
    assert_eq!(stale.device, "dev_previous_session");
    assert_eq!(
        stale.device_setup_phase(&f.owner).await.unwrap(),
        "reauthorization_required"
    );
    assert_eq!(
        stale
            .grant_access(&f.owner, package())
            .await
            .err()
            .unwrap()
            .code,
        "current_grant_device_reauthorization_required"
    );
    assert_eq!(
        stale
            .check_executor_owner(&f.owner)
            .await
            .unwrap_err()
            .code,
        "current_executor_device_reauthorization_required"
    );

    // Cancelled gate or expired review leaves the previous binding untouched.
    let review = f
        .owner
        .review_device_setup(package(), Some(stale.clone()))
        .await
        .unwrap();
    assert_eq!(
        review.context().replacing_device.as_deref(),
        Some("dev_previous_session")
    );
    assert_eq!(
        review.context().current_device.as_deref(),
        Some(current_device.as_str())
    );
    assert!(
        f.owner
            .confirm_device_setup(review, package(), || false)
            .await
            .is_err()
    );
    let mut expired = f
        .owner
        .review_device_setup(package(), Some(stale.clone()))
        .await
        .unwrap();
    expired.expires = Instant::now() - Duration::from_secs(1);
    assert!(
        f.owner
            .confirm_device_setup(expired, package(), || true)
            .await
            .is_err()
    );
    assert_eq!(
        f.owner
            .current_profile_selection(registry.clone())
            .await
            .unwrap()
            .device,
        "dev_previous_session"
    );

    // Owner-confirmed re-authorization atomically rebinds only originalDevice.
    let review = f
        .owner
        .review_device_setup(package(), Some(stale.clone()))
        .await
        .unwrap();
    let updated = f
        .owner
        .confirm_device_setup(review, package(), || true)
        .await
        .unwrap();
    assert_eq!(updated.initialization_id, id);
    assert_eq!(updated.device, current_device);
    assert_eq!(
        updated.device_setup_phase(&f.owner).await.unwrap(),
        "active"
    );
    assert_eq!(
        f.owner
            .review_device_setup(package(), Some(updated.clone()))
            .await
            .err()
            .unwrap()
            .code,
        "current_profile_already_active"
    );
    updated.check_executor_owner(&f.owner).await.unwrap();
    let access = updated.grant_access(&f.owner, package()).await.unwrap();
    assert!(access.list_existing().await.unwrap().is_empty());
    access.retire();
    drop(access);
    drop(updated);
    drop(stale);
    drop(initial);
    f.stop().await;
    registry.shutdown().await.unwrap();
}
