"""Release checks for the standalone hagency-guardian executable (no compiler needed)."""
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import stat
import tempfile
import unittest

spec = importlib.util.spec_from_file_location(
    "package_guardian", Path(__file__).with_name("package-guardian.py")
)
package_guardian = importlib.util.module_from_spec(spec)
spec.loader.exec_module(package_guardian)


class GuardianPackagingTests(unittest.TestCase):
    def test_build_args_targets_minimal_platform_package_only(self):
        args = package_guardian.build_args("aarch64-apple-darwin", offline=True)
        self.assertEqual(
            args[:5],
            ["cargo", "build", "--locked", "--release", "--manifest-path"],
        )
        self.assertIn("-p", args)
        self.assertEqual(args[args.index("-p") + 1], "hagency-platform")
        self.assertIn("--bin", args)
        self.assertEqual(args[args.index("--bin") + 1], "hagency-guardian")
        self.assertIn("--offline", args)

    def test_stage_enforces_trusted_sibling_permissions_and_records_sha256(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            fake_bin = root / "hagency-guardian"
            payload = b"\xcf\xfa\xed\xfeminimal-guardian"
            fake_bin.write_bytes(payload)
            if os.name != "nt":
                # Even if umask or source had group-write, stage() must sanitize to 0o755.
                fake_bin.chmod(0o775)
            staged = package_guardian.stage(
                fake_bin, "aarch64-apple-darwin", out=root / "dist/runtime", built_by_run="42"
            )
            self.assertEqual(staged.name, "hagency-guardian-aarch64-apple-darwin")
            self.assertEqual(staged.read_bytes(), payload)
            if os.name != "nt":
                mode = stat.S_IMODE(staged.stat().st_mode)
                self.assertTrue(mode & 0o111, "staged guardian must be executable")
                self.assertEqual(mode & 0o022, 0, "staged guardian must not be group/world-writable")
            receipt = json.loads((root / "dist/runtime/hagency-guardian-aarch64-apple-darwin.json").read_text())
            self.assertEqual(receipt["sha256"], hashlib.sha256(payload).hexdigest())
            self.assertEqual(receipt["sizeBytes"], len(payload))
            self.assertEqual(receipt["builtByRun"], "42")

    def test_windows_target_uses_exe_extension(self):
        self.assertEqual(
            package_guardian.binary_filename("x86_64-pc-windows-msvc", with_target=True),
            "hagency-guardian-x86_64-pc-windows-msvc.exe",
        )
        self.assertEqual(
            package_guardian.binary_filename("x86_64-unknown-linux-gnu", with_target=True),
            "hagency-guardian-x86_64-unknown-linux-gnu",
        )

    def test_cargo_packager_and_macos_signing_scripts_include_hagency_guardian(self):
        root = package_guardian.ROOT
        cargo_toml = (root / "Cargo.toml").read_text(encoding="utf-8")
        self.assertIn("./dist/runtime/hagency-guardian", cargo_toml)
        self.assertIn("python3 tools/package-guardian.py desktop", cargo_toml)

        dmg_script = (root / "packaging/build-macos-dmg.sh").read_text(encoding="utf-8")
        octos_pos = dmg_script.index('codesign_with_retry "$APP_PATH/Contents/MacOS/octos" app')
        guardian_pos = dmg_script.index('codesign_with_retry "$APP_PATH/Contents/MacOS/hagency-guardian" helper')
        bundle_pos = dmg_script.index('codesign_with_retry "$APP_PATH" app')
        self.assertLess(octos_pos, guardian_pos)
        self.assertLess(guardian_pos, bundle_pos, "guardian Mach-O must be signed before outer .app bundle")
        self.assertIn("helper)\n            cs_args+=(--options runtime)\n            ;;", dmg_script)

        dev_runner = (root / "packaging/run-macos.sh").read_text(encoding="utf-8")
        self.assertIn("Contents/MacOS/hagency-guardian", dev_runner)


daemon_spec = importlib.util.spec_from_file_location(
    "package_daemon", Path(__file__).with_name("package-daemon.py")
)
package_daemon = importlib.util.module_from_spec(daemon_spec)
daemon_spec.loader.exec_module(package_daemon)


class DaemonAndAssetPackagingTests(unittest.TestCase):
    def test_daemon_build_args_targets_headless_hagency_binary_with_budget_features(self):
        args = package_daemon.build_args("aarch64-apple-darwin", offline=True)
        self.assertEqual(
            args[:5],
            ["cargo", "build", "--locked", "--release", "--manifest-path"],
        )
        self.assertEqual(args[args.index("-p") + 1], "hagency")
        self.assertEqual(args[args.index("--bin") + 1], "hagency-daemon")
        self.assertEqual(args[args.index("--features") + 1], "shared-budget-execution")
        self.assertIn("--offline", args)

    def test_daemon_stage_enforces_trusted_sibling_permissions_and_records_sha256(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            fake_bin = root / "hagency-daemon"
            payload = b"\xcf\xfa\xed\xfeheadless-daemon"
            fake_bin.write_bytes(payload)
            if os.name != "nt":
                fake_bin.chmod(0o775)
            staged = package_daemon.stage(
                fake_bin, "aarch64-apple-darwin", out=root / "dist/runtime", built_by_run="99"
            )
            self.assertEqual(staged.name, "hagency-daemon-aarch64-apple-darwin")
            self.assertEqual(staged.read_bytes(), payload)
            if os.name != "nt":
                mode = stat.S_IMODE(staged.stat().st_mode)
                self.assertTrue(mode & 0o111, "staged daemon must be executable")
                self.assertEqual(mode & 0o022, 0, "staged daemon must not be group/world-writable")
            receipt = json.loads((root / "dist/runtime/hagency-daemon-aarch64-apple-darwin.json").read_text())
            self.assertEqual(receipt["binary"], "hagency-daemon")
            self.assertEqual(receipt["sha256"], hashlib.sha256(payload).hexdigest())
            self.assertEqual(receipt["sizeBytes"], len(payload))
            self.assertEqual(receipt["builtByRun"], "99")

    def test_daemon_windows_target_uses_exe_extension(self):
        self.assertEqual(
            package_daemon.binary_filename("x86_64-pc-windows-msvc", with_target=True),
            "hagency-daemon-x86_64-pc-windows-msvc.exe",
        )
        self.assertEqual(
            package_daemon.binary_filename("x86_64-unknown-linux-gnu", with_target=True),
            "hagency-daemon-x86_64-unknown-linux-gnu",
        )

    def test_cargo_packager_macos_signing_and_pdf_preview_resources_are_wired(self):
        root = package_daemon.ROOT
        cargo_toml = (root / "Cargo.toml").read_text(encoding="utf-8")
        self.assertIn("./dist/runtime/hagency-daemon", cargo_toml)
        self.assertIn("python3 tools/package-daemon.py desktop", cargo_toml)
        self.assertIn('src = "./resources/pdf-preview", target = "resources/pdf-preview"', cargo_toml)

        dmg_script = (root / "packaging/build-macos-dmg.sh").read_text(encoding="utf-8")
        guardian_pos = dmg_script.index('codesign_with_retry "$APP_PATH/Contents/MacOS/hagency-guardian" helper')
        daemon_pos = dmg_script.index('codesign_with_retry "$APP_PATH/Contents/MacOS/hagency-daemon" helper')
        app_bin_pos = dmg_script.index('codesign_with_retry "$APP_PATH/Contents/MacOS/hagency" app')
        bundle_pos = dmg_script.index('codesign_with_retry "$APP_PATH" app')
        self.assertLess(guardian_pos, daemon_pos)
        self.assertLess(daemon_pos, app_bin_pos)
        self.assertLess(app_bin_pos, bundle_pos, "daemon Mach-O must be signed before outer .app bundle")

        dev_runner = (root / "packaging/run-macos.sh").read_text(encoding="utf-8")
        self.assertIn("Contents/MacOS/hagency-daemon", dev_runner)
        self.assertIn("Contents/Resources/resources/pdf-preview", dev_runner)

        build_rs = (root / "build.rs").read_text(encoding="utf-8")
        self.assertNotIn('include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/{directory}/{file}"))', build_rs)


if __name__ == "__main__":
    unittest.main()
