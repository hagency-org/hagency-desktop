//! Run the shipping script on disposable files without mounting, signing or uploading.
#![cfg(target_os = "macos")]

use std::{fs, os::unix::fs::PermissionsExt, process::Command};

#[test]
fn dmg_restores_inputs_and_propagates_assessment_failures() {
    for (stage, status) in [
        ("packager", 41),
        ("mounted", 1),
        ("verify", 42),
        ("success", 0),
    ] {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        fs::create_dir_all(dir.join("packaging/macos")).unwrap();
        let script = "packaging/build-macos-dmg.sh";
        let plist = "packaging/macos/Info.plist";
        for file in [script, plist, "Cargo.toml"] {
            fs::copy(file, dir.join(file)).unwrap();
        }
        for file in ["Entitlements.plist", "dmg-background.png"] {
            fs::write(dir.join("packaging/macos").join(file), "").unwrap();
        }
        let stub = |name: &str, body: &str| {
            let path = dir.join(name);
            fs::write(&path, format!("#!/bin/bash\nset -eu\n{body}\n")).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        };
        for tool in [
            "codesign",
            "xattr",
            "ditto",
            "xcrun",
            "sleep",
            "sync",
            "packaging/fix-dmg-applications-icon.sh",
        ] {
            stub(tool, "exit 0");
        }
        stub(
            "cargo",
            r#"
if [[ "$STAGE" == packager ]]; then exit 41; fi
mkdir -p "dist/Hagency Desktop.app"
touch dist/mock.dmg"#,
        );
        stub(
            "hdiutil",
            r#"
case "$1" in
    convert) touch "${!#}" ;;
    attach) mkdir mount
        if [[ "$STAGE" != mounted ]]; then mkdir "mount/Hagency Desktop.app"; fi
        echo '/dev/mock disk /Volumes/mock' ;;
    detach) touch detached ;;
esac"#,
        );
        // Keep the mount under the fixture even on a Mac with real volumes.
        stub(
            "grep",
            r#"
if [[ "$1" == -oE ]]; then cat >/dev/null; echo "$PWD/mount"; else exec /usr/bin/grep "$@"; fi"#,
        );
        stub(
            "security",
            r#"echo '  1) 0000000000000000000000000000000000000000 "mock"'"#,
        );
        stub("spctl", r#"if [[ "$STAGE" == verify ]]; then exit 42; fi"#);
        let output = Command::new("/bin/bash")
            .arg(script)
            .current_dir(dir)
            .env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", dir.display()))
            .env("TMPDIR", dir)
            .env("STAGE", stage)
            .env("APPLE_ID", "mock")
            .env("APPLE_PASSWORD", "mock")
            .env("APPLE_TEAM_ID", "mock")
            .env("APPLE_SIGNING_IDENTITY", "mock")
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(status), "{stage}: {output:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).contains("==> Done!"),
            status == 0
        );
        for file in [plist, "Cargo.toml"] {
            assert!(
                fs::read(file).unwrap() == fs::read(dir.join(file)).unwrap(),
                "{stage} changed {file}"
            );
            assert!(!dir.join(format!("{file}.bak")).exists());
        }
        assert_eq!(dir.join("detached").exists(), stage != "packager");
    }
}
