"""Stage only private copies of the dependency sources selected by Cargo.lock."""
import json
import shutil
import sys
from pathlib import Path


packages = {p["name"]: Path(p["manifest_path"]).parent
            for p in json.load(sys.stdin)["packages"]}
out = Path(".sources/ohos-deps")
out.mkdir(parents=True, exist_ok=True)


def stage(source, name, patch_tag):
    dest = out / name
    marker = dest / ".hagency-ohos-patched"
    expected = f"{source}:{patch_tag}"
    if dest.exists() and marker.is_file() and marker.read_text().strip() == expected:
        return None
    if dest.exists():
        shutil.rmtree(dest)
    shutil.copytree(source, dest, ignore=shutil.ignore_patterns(".git", "target"))
    return dest, marker, expected


def finish(staged):
    _, marker, expected = staged
    marker.write_text(expected + "\n")


def replace(path, old, new):
    text = path.read_text()
    if old not in text:
        raise ValueError(f"OHOS overlay needs review: {path} no longer contains {old!r}")
    path.write_text(text.replace(old, new))


# prettyplease 0.2 and bindgen must use the same syn::File.
if staged := stage(packages["bindgen"], "bindgen", "v1"):
    bindgen = staged[0]
    replace(bindgen / "Cargo.toml", '[dependencies.syn]\nversion = ">=2, <4"',
            '[dependencies.syn]\nversion = "2"')
    finish(staged)

# Makepad registers the sole N-API module and chains to napi_register_module_v1.
# Keep #[napi]'s per-function registration, suppress its separate "entry" module.
if staged := stage(packages["napi-derive-ohos"], "napi-derive-ohos", "v1"):
    derive = staged[0]
    replace(derive / "src/lib.rs", "AtomicBool::new(true)", "AtomicBool::new(false)")
    finish(staged)

# Linux desktop handlers use GeoClue and xdg-open. Select Robius's own
# unsupported backend until these operations have a native ability bridge.
if staged := stage(packages["robius-location"].parents[1], "robius", "v1"):
    robius = staged[0] / "crates"
    for file in ("location/Cargo.toml", "location/src/sys.rs", "location/src/lib.rs", "open/src/sys.rs"):
        replace(robius / file, 'target_os = "linux"', 'all(target_os = "linux", not(target_env = "ohos"))')
    finish(staged)

# Parley's Linux backend requires desktop fontconfig. Preserve its explicit
# font registration path, just as on targets without a system font backend.
if staged := stage(packages["fontique"], "fontique", "v1"):
    fontique = staged[0]
    for file in ("Cargo.toml", "src/backend/mod.rs"):
        replace(fontique / file, 'target_os = "linux"', 'all(target_os = "linux", not(target_env = "ohos"))')
    finish(staged)

# Commercial HarmonyOS NEXT phones enforce a strict app seccomp filter (like Android)
# that terminates callers of `openat2` (syscall 437), `statx` (397), `faccessat2` (439),
# and `copy_file_range` (285) with SIGSYS(SYS_SECCOMP). Route OHOS through cap-primitives'
# Android-compatible manual `openat` / `fstatat` / `io::copy` paths.
if staged := stage(packages["cap-primitives"], "cap-primitives", "ohos-seccomp-v1"):
    cap = staged[0]
    replace(cap / "src/rustix/linux/fs/mod.rs",
            '#[cfg(target_os = "linux")]',
            '#[cfg(all(target_os = "linux", not(target_env = "ohos")))]')
    replace(cap / "src/rustix/linux/fs/mod.rs",
            '#[cfg(target_os = "android")]',
            '#[cfg(any(target_os = "android", target_env = "ohos"))]')
    for file in (
        "src/rustix/linux/fs/open_impl.rs",
        "src/rustix/fs/stat_unchecked.rs",
        "src/rustix/fs/metadata_ext.rs",
    ):
        replace(cap / file,
                '#[cfg(target_os = "linux")]',
                '#[cfg(all(target_os = "linux", not(target_env = "ohos")))]')
    replace(cap / "src/fs/manually/open.rs",
            '#[cfg(any(target_os = "emscripten", target_os = "android"))]',
            '#[cfg(any(target_os = "emscripten", target_os = "android", target_env = "ohos"))]')
    replace(cap / "src/fs/manually/open.rs",
            '#[cfg(not(any(target_os = "emscripten", target_os = "android")))]',
            '#[cfg(not(any(target_os = "emscripten", target_os = "android", target_env = "ohos")))]')
    replace(cap / "src/rustix/fs/copy_impl.rs",
            '#[cfg(any(target_os = "android", target_os = "linux"))]',
            '#[cfg(any(target_os = "android", all(target_os = "linux", not(target_env = "ohos"))))]')
    replace(cap / "src/rustix/fs/copy_impl.rs",
            '    target_os = "linux",',
            '    all(target_os = "linux", not(target_env = "ohos")),')
    finish(staged)
