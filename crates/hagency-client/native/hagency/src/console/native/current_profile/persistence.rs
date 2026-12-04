use super::*;
pub(super) fn persist_new(state: &Path, bytes: &[u8]) -> Result<(), NativeError> {
    persist_new_with(state, bytes, || Ok(()))
}
fn persist_new_with(
    state: &Path,
    bytes: &[u8],
    before_publish: impl FnOnce() -> Result<(), NativeError>,
) -> Result<(), NativeError> {
    use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt};
    use std::io::Write;
    let dir = cap_std::fs::Dir::open_ambient_dir(state, cap_std::ambient_authority())
        .map_err(|_| descriptor_error())?;
    hagency_store::private::check_handle(
        &dir.try_clone()
            .map_err(|_| descriptor_error())?
            .into_std_file(),
    )
    .map_err(|_| descriptor_error())?;
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|_| descriptor_error())?;
    let name = format!(
        ".current-profile-{}.tmp",
        random
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );
    let mut options = cap_std::fs::OpenOptions::new();
    options
        .read(true)
        .write(true)
        .create_new(true)
        .follow(FollowSymlinks::No);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = (|| {
        let mut file = dir
            .open_with(&name, &options)
            .map_err(|_| descriptor_error())?
            .into_std();
        hagency_store::private::seal_created_file_handle(&file).map_err(|_| descriptor_error())?;
        file.write_all(bytes).map_err(|_| descriptor_error())?;
        file.sync_all().map_err(|_| descriptor_error())?;
        before_publish()?;
        hagency_platform::private_state::publish_new(&dir, &name, INITIALIZER_FILE)
            .map_err(|_| descriptor_error())
    })();
    // A failed publish cannot replace the original name. If publication happened
    // but directory-sync failed, the exact descriptor remains for recovery.
    let _ = dir.remove_file(&name);
    result
}

/// Atomically updates only `original_device` on an existing current-profile
/// descriptor after explicit owner-confirmed device re-authorization.
pub(super) fn persist_reauthorized(
    state: &Path,
    expected: &Descriptor,
    replacement: &Descriptor,
) -> Result<(), NativeError> {
    if expected.version != 4
        || replacement.version != 4
        || !expected.current_profile
        || !replacement.current_profile
        || expected.registry_id != replacement.registry_id
        || expected.initialization_id != replacement.initialization_id
        || expected.origin != replacement.origin
        || expected.owner != replacement.owner
        || expected.profile != replacement.profile
        || expected.original_device == replacement.original_device
        || replacement.original_device.is_empty()
        || replacement.original_device.len() > 128
    {
        return Err(failure(409, "current_profile_review_changed"));
    }
    let dir = cap_std::fs::Dir::open_ambient_dir(state, cap_std::ambient_authority())
        .map_err(|_| descriptor_error())?;
    hagency_store::private::check_handle(
        &dir.try_clone()
            .map_err(|_| descriptor_error())?
            .into_std_file(),
    )
    .map_err(|_| descriptor_error())?;
    let Some(current) = read_descriptor(state)? else {
        return Err(failure(409, "current_profile_review_changed"));
    };
    if current != *expected {
        return Err(failure(409, "current_profile_review_changed"));
    }
    let bytes = serde_json::to_vec(replacement).map_err(|_| descriptor_error())?;
    if bytes.len() > 4096 {
        return Err(descriptor_error());
    }
    hagency_store::private::replace(&state.join(INITIALIZER_FILE), &bytes)
        .map_err(|_| descriptor_error())?;
    if read_descriptor(state)? != Some(replacement.clone()) {
        return Err(descriptor_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn current_profile_atomic_initializer_never_publishes_partial_or_replaces_pending() {
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("private");
        hagency_store::private::directory(&state).unwrap();
        let path = state.join(INITIALIZER_FILE);
        assert!(
            persist_new_with(&state, b"original", || {
                assert!(!path.exists());
                Err(descriptor_error())
            })
            .is_err()
        );
        assert!(!path.exists());
        // An interrupted unpublished temporary has no initializer authority.
        hagency_store::private::write_new(&state.join(".current-profile-orphan.tmp"), b"partial")
            .unwrap();
        persist_new(&state, b"original").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"original");
        assert!(persist_new(&state, b"replacement").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"original");
    }

    #[test]
    fn current_profile_reauthorization_replaces_only_matching_descriptor() {
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("private");
        hagency_store::private::directory(&state).unwrap();
        let expected = Descriptor {
            version: 4,
            registry_id: "r".repeat(64),
            initialization_id: "current_test".into(),
            origin: "https://server.test/".into(),
            owner: "@owner:test".into(),
            profile: "a".repeat(64),
            original_device: "dev_old".into(),
            current_profile: true,
        };
        let replacement = Descriptor {
            original_device: "dev_new".into(),
            ..expected.clone()
        };
        // Refuses when no descriptor exists yet.
        assert_eq!(
            persist_reauthorized(&state, &expected, &replacement)
                .unwrap_err()
                .code,
            "current_profile_review_changed"
        );
        let original_bytes = serde_json::to_vec(&expected).unwrap();
        persist_new(&state, &original_bytes).unwrap();
        // Refuses when expected original_device does not match disk.
        let wrong_expected = Descriptor {
            original_device: "dev_other".into(),
            ..expected.clone()
        };
        assert_eq!(
            persist_reauthorized(&state, &wrong_expected, &replacement)
                .unwrap_err()
                .code,
            "current_profile_review_changed"
        );
        // Refuses when immutable fields like owner or profile differ.
        let wrong_owner = Descriptor {
            owner: "@other:test".into(),
            ..replacement.clone()
        };
        assert_eq!(
            persist_reauthorized(&state, &expected, &wrong_owner)
                .unwrap_err()
                .code,
            "current_profile_review_changed"
        );
        assert_eq!(read_descriptor(&state).unwrap(), Some(expected.clone()));
        // Succeeds atomically when only original_device changes against exact match.
        persist_reauthorized(&state, &expected, &replacement).unwrap();
        assert_eq!(read_descriptor(&state).unwrap(), Some(replacement));
    }
}
