#!/usr/bin/env python3
"""Check the OHOS cdylib against DevEco's aarch64 NDK exports and API annotations."""
import mmap
import os
from pathlib import Path
import re
import subprocess
import sys

sdk = Path(os.getenv("OHOS_NATIVE_DIR", "/Applications/DevEco-Studio.app/Contents/sdk/default/openharmony/native"))
lib = sdk / "sysroot/usr/lib/aarch64-linux-ohos"
binary = Path(sys.argv[1] if len(sys.argv) > 1 else "target/aarch64-unknown-linux-ohos/debug/librinx.so")


def readelf(path, flag):
    return subprocess.check_output([sdk / "llvm/bin/llvm-readelf", flag, path], text=True)


def symbols(path):
    for line in readelf(path, "--dyn-syms").splitlines():
        parts = line.split()
        if len(parts) >= 8 and parts[0][:-1].isdigit():
            yield parts[7].split("@")[0], parts[6] == "UND", parts[4] == "WEAK"


def require(condition, message):
    if not condition:
        raise SystemExit(message)


header = readelf(binary, "-h")
require("AArch64" in header and "ELF64" in header and "DYN" in header, "Expected an AArch64 ELF shared library")
dynamic = readelf(binary, "-d")
needed = set(re.findall(r"NEEDED.*?\[(.*?)\]", dynamic))
print("NDK dependencies:", ", ".join(sorted(needed)))
require({"libEGL.so", "libGLESv3.so", "libace_napi.z.so", "libace_ndk.z.so"} <= needed, "Missing GLES or N-API libraries")
require("libvulkan.so" not in needed, "Unexpected Vulkan dependency")
require(re.search(r"SONAME.*?\[libmakepad\.so\]", dynamic), "Expected SONAME libmakepad.so")
provided = set()
for name in needed:
    require(Path(name).name == name and (lib / name).is_file(), f"Not an OHOS NDK library: {name}")
    provided.update(n for n, undefined, _ in symbols(lib / name) if not undefined)
imports = {n for n, undefined, weak in symbols(binary) if undefined and not weak}
exports = {n for n, undefined, _ in symbols(binary) if not undefined}
require("napi_register_module_v1" in exports, "Missing napi-ohos exports")
require({"OH_NativeXComponent_RegisterCallback", "OH_TextEditorProxy_Create", "napi_module_register"} <= imports, "Missing HAL registration")
require(not imports - provided, f"Unresolved NDK imports: {sorted(imports - provided)}")

# Scan actual function declarations, ignoring names in documentation references.
levels = {}
for path in (sdk / "sysroot/usr/include").rglob("*.h"):
    source = path.read_text(errors="replace")
    if "@since" not in source and "__availability__" not in source:
        continue
    for decl in source.split(";"):
        code = decl.rsplit("*/", 1)[-1]
        names = set(re.findall(r"\b(\w+)\s*\(", code)) & imports
        for name in names:
            match = re.search(r"__availability__\s*\(ohos,\s*introduced\s*=\s*(\d+)", code)
            if not match and name.startswith(("OH_", "napi_")):
                match = re.search(r"@since\s+(\d+)", decl.rsplit("/**", 1)[-1])
            if match:
                levels[name] = max(levels.get(name, 0), int(match[1]))
api = {n for n, undefined, _ in symbols(binary) if undefined and n.startswith(("OH_", "napi_"))}
require(not api - levels.keys(), f"Missing API annotations: {sorted(api - levels.keys())}")
newer = {n: v for n, v in levels.items() if v > 12}
require(not newer, f"Requires newer than API 12: {newer}")
print(f"{len(imports)} strong imports resolved, {len(api)} OHOS/N-API functions checked, highest annotated API {max(levels.values())}")

# Registration callbacks are local symbols after stripping. Check the JS names
# embedded by the derive expansion as well as the exported entry point above.
with binary.open("rb") as f, mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as data:
    for name in ("rinxInitOhosEnv", "rinxTakeOpenUrl", "rinxDeliverOpenUrl",
                 "rinxTakePicker", "rinxFinishPicker",
                 "rinxTakeExport", "rinxAuthorizeExport", "rinxWriteExport", "rinxFinishExport"):
        require(data.find(name.encode() + b"\x00") >= 0, f"Missing N-API name: {name}")
print("Found the nine ArkTS bridge names")
