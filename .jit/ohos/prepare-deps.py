"""Stage only private copies of the dependency sources selected by Cargo.lock."""
import json
import shutil
import sys
from pathlib import Path


packages = {p["name"]: Path(p["manifest_path"]).parent
            for p in json.load(sys.stdin)["packages"]}
out = Path(".sources/ohos-deps")
out.mkdir(exist_ok=True)


def stage(source, name):
    dest = out / name
    if dest.exists():
        shutil.rmtree(dest)
    shutil.copytree(source, dest, ignore=shutil.ignore_patterns(".git", "target"))
    return dest


def replace(path, old, new):
    text = path.read_text()
    if old not in text:
        raise ValueError(f"OHOS overlay needs review: {path} no longer contains {old!r}")
    path.write_text(text.replace(old, new))


# prettyplease 0.2 and bindgen must use the same syn::File.
bindgen = stage(packages["bindgen"], "bindgen")
replace(bindgen / "Cargo.toml", '[dependencies.syn]\nversion = ">=2, <4"',
        '[dependencies.syn]\nversion = "2"')

# Makepad registers the sole N-API module and chains to napi_register_module_v1.
# Keep #[napi]'s per-function registration, suppress its separate "entry" module.
derive = stage(packages["napi-derive-ohos"], "napi-derive-ohos")
replace(derive / "src/lib.rs", "AtomicBool::new(true)", "AtomicBool::new(false)")

# Linux desktop handlers use GeoClue and xdg-open. Select Robius's own
# unsupported backend until these operations have a native ability bridge.
robius = stage(packages["robius-location"].parents[1], "robius") / "crates"
for file in ("location/Cargo.toml", "location/src/sys.rs", "location/src/lib.rs", "open/src/sys.rs"):
    replace(robius / file, 'target_os = "linux"', 'all(target_os = "linux", not(target_env = "ohos"))')

# Parley's Linux backend requires desktop fontconfig. Preserve its explicit
# font registration path, just as on targets without a system font backend.
fontique = stage(packages["fontique"], "fontique")
for file in ("Cargo.toml", "src/backend/mod.rs"):
    replace(fontique / file, 'target_os = "linux"', 'all(target_os = "linux", not(target_env = "ohos"))')
