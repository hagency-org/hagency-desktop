#!/usr/bin/env python3
"""Build and stage Hagency's standalone headless Owner Daemon executable for desktop installers.

Usage:
    python3 tools/package-daemon.py desktop [--target <triple>] [--offline] [--app-binary <path>]

Output follows cargo-packager's external-binary naming convention:
    dist/runtime/hagency-daemon-<target>[.exe]
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess

ROOT = Path(__file__).resolve().parents[1]
CLIENT_MANIFEST = ROOT / "crates/hagency-client/Cargo.toml"


def host_target():
    text = subprocess.check_output(["rustc", "-vV"], text=True)
    return next(line.split(": ", 1)[1] for line in text.splitlines() if line.startswith("host: "))


def binary_filename(target, with_target=False):
    stem = f"hagency-daemon-{target}" if with_target else "hagency-daemon"
    return stem + (".exe" if "windows" in target else "")


def build_args(target, manifest=CLIENT_MANIFEST, offline=False):
    args = [
        "cargo",
        "build",
        "--locked",
        "--release",
        "--manifest-path",
        str(manifest),
        "--target",
        target,
        "-p",
        "hagency",
        "--features",
        "shared-budget-execution",
        "--bin",
        "hagency-daemon",
    ]
    if offline:
        args.append("--offline")
    return args


def build_daemon(work, target, manifest=CLIENT_MANIFEST, offline=False):
    env = os.environ.copy()
    # Desktop GUI resource/packager flags must not leak into the standalone daemon build.
    for key in ("MAKEPAD", "MAKEPAD_PACKAGE_DIR", "RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS"):
        env.pop(key, None)
    build_dir = work / "build"
    env["CARGO_TARGET_DIR"] = str(build_dir)
    subprocess.run(build_args(target, manifest=manifest, offline=offline), cwd=ROOT, env=env, check=True)
    return build_dir / target / "release" / binary_filename(target, with_target=False)


def stage(daemon_bin, target, out=ROOT / "dist/runtime", built_by_run=None):
    if not daemon_bin.is_file():
        raise FileNotFoundError(f"Built daemon binary not found: {daemon_bin}")
    out.mkdir(parents=True, exist_ok=True)
    name = binary_filename(target, with_target=True)
    destination = out / name
    shutil.copy2(daemon_bin, destination)
    if os.name != "nt":
        # trusted_sibling_daemon requires owner-executable and non-group/world-writable mode.
        destination.chmod(0o755)
    digest = hashlib.sha256(destination.read_bytes()).hexdigest()
    (out / f"{name}.json").write_text(
        json.dumps(
            {
                "binary": "hagency-daemon",
                "target": target,
                "sha256": digest,
                "sizeBytes": destination.stat().st_size,
                "builtByRun": built_by_run,
            },
            indent=2,
        )
        + "\n",
        encoding="utf-8",
    )
    return destination


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("mode", choices=["desktop"])
    parser.add_argument("--target", default=os.environ.get("CARGO_BUILD_TARGET"))
    parser.add_argument("--offline", action="store_true")
    parser.add_argument("--app-binary", type=Path, help="Also copy beside a development executable")
    args = parser.parse_args(argv)

    target = args.target or host_target()
    work = ROOT / "target/daemon-runtime"
    daemon_bin = build_daemon(work, target, offline=args.offline)
    packaged = stage(daemon_bin, target, built_by_run=os.environ.get("GITHUB_RUN_ID"))
    if args.app_binary:
        sibling = args.app_binary.resolve().parent / binary_filename(target, with_target=False)
        shutil.copy2(packaged, sibling)
        if os.name != "nt":
            sibling.chmod(0o755)
    print(f"Packaged hagency-daemon: {packaged}", flush=True)


if __name__ == "__main__":
    main()
