#!/usr/bin/env bash
set -euo pipefail

# Cross-compile Hagency (`rinx`) for HarmonyOS NEXT (aarch64-unknown-linux-ohos),
# stage FontSet::International fonts and crate resources into rawfile/, and
# assemble the Stage-model .hap with DevEco Studio's ohpm + hvigorw.
#
# Usage:
#   packaging/build-harmony-hap.sh [--debug | --release | --hap-release]
#                                  [--skip-cargo] [--skip-prepare] [--hvigor-only]
#                                  [--clean] [--no-daemon] [--unsigned]
#                                  [--signing-config /outside/repo/signing.json]
#                                  [--forward-launch-parameters]
#
# Environment overrides:
#   DEVECO_APP                   DevEco Studio app bundle (default: /Applications/DevEco-Studio.app)
#   DEVECO_SDK_HOME              DevEco SDK home (default: $DEVECO_APP/Contents/sdk)
#   OHOS_NATIVE_DIR              OpenHarmony native NDK dir (default: $DEVECO_SDK_HOME/default/openharmony/native)
#   HVIGORW                      Path to hvigorw (default: $DEVECO_APP/Contents/tools/hvigor/bin/hvigorw)
#   OHPM                         Path to ohpm (default: $DEVECO_APP/Contents/tools/ohpm/bin/ohpm)
#   NODE_HOME                    Bundled Node home (default: $DEVECO_APP/Contents/tools/node)
#   CARGO_TARGET_DIR             Optional Cargo target dir override
#   HAGENCY_OHOS_SIGNING_CONFIG  Optional external signingConfigs JSON path
#                                (default auto-detected: ~/.hagency-signing/harmony-signing-configs.json)

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
OHOS_PROJECT="$REPO_ROOT/packaging/openharmony"

DEVECO_APP="${DEVECO_APP:-/Applications/DevEco-Studio.app}"
DEVECO_SDK_HOME="${DEVECO_SDK_HOME:-$DEVECO_APP/Contents/sdk}"
OHOS_NATIVE_DIR="${OHOS_NATIVE_DIR:-$DEVECO_SDK_HOME/default/openharmony/native}"
OHOS_LLVM_BIN="${OHOS_LLVM_BIN:-$OHOS_NATIVE_DIR/llvm/bin}"
HVIGORW="${HVIGORW:-$DEVECO_APP/Contents/tools/hvigor/bin/hvigorw}"
OHPM="${OHPM:-$DEVECO_APP/Contents/tools/ohpm/bin/ohpm}"
NODE_HOME="${NODE_HOME:-$DEVECO_APP/Contents/tools/node}"

CARGO_BUILD_MODE="debug"
CARGO_PROFILE_DIR="debug"
HVIGOR_BUILD_MODE="debug"
SKIP_CARGO=0
SKIP_PREPARE=0
CLEAN_BUILD=0
HVIGOR_DAEMON_FLAG="--daemon"
if [[ "${CI:-}" == "true" || "${CI:-}" == "1" ]]; then
    HVIGOR_DAEMON_FLAG="--no-daemon"
fi
UNSIGNED_ONLY=0
FORWARD_LAUNCH_PARAMS=0
SIGNING_CONFIG=""
DEFAULT_SIGNING_CONFIG="${HAGENCY_OHOS_SIGNING_CONFIG:-$HOME/.hagency-signing/harmony-signing-configs.json}"
EXTRA_CARGO_ARGS=()

while [[ $# -gt 0 ]]; do
    case "$1" in
        --release)
            CARGO_BUILD_MODE="release"
            CARGO_PROFILE_DIR="release"
            # Keep Hvigor module debuggable unless --hap-release is requested so
            # DevEco Studio automatic debug (.p7b) signatures install on physical phones.
            shift
            ;;
        --hap-release)
            CARGO_BUILD_MODE="release"
            CARGO_PROFILE_DIR="release"
            HVIGOR_BUILD_MODE="release"
            shift
            ;;
        --debug)
            CARGO_BUILD_MODE="debug"
            CARGO_PROFILE_DIR="debug"
            HVIGOR_BUILD_MODE="debug"
            shift
            ;;
        --skip-cargo)
            SKIP_CARGO=1
            shift
            ;;
        --skip-prepare)
            SKIP_PREPARE=1
            shift
            ;;
        --hvigor-only)
            SKIP_CARGO=1
            SKIP_PREPARE=1
            shift
            ;;
        --clean)
            CLEAN_BUILD=1
            shift
            ;;
        --no-daemon)
            HVIGOR_DAEMON_FLAG="--no-daemon"
            shift
            ;;
        --unsigned)
            UNSIGNED_ONLY=1
            shift
            ;;
        --forward-launch-parameters)
            FORWARD_LAUNCH_PARAMS=1
            shift
            ;;
        --signing-config)
            if [[ $# -lt 2 ]]; then
                echo "Error: --signing-config requires a file path." >&2
                exit 2
            fi
            SIGNING_CONFIG="$2"
            shift 2
            ;;
        -h|--help)
            sed -n '4,26p' "$0"
            exit 0
            ;;
        *)
            EXTRA_CARGO_ARGS+=("$1")
            shift
            ;;
    esac
done

cd "$REPO_ROOT"

# ---- 1. Ensure pinned Makepad sources & optional OHOS HAL patch ----
if [[ ! -d "$REPO_ROOT/.sources/makepad" ]]; then
    echo "==> Initializing .sources/makepad via .jit/sources.sh"
    "$REPO_ROOT/.jit/sources.sh"
fi

if [[ "$SKIP_PREPARE" -eq 0 && -f "$REPO_ROOT/.jit/ohos/prepare-makepad-ohos.sh" ]]; then
    echo "==> Preparing OpenHarmony Makepad HAL via .jit/ohos/prepare-makepad-ohos.sh"
    bash "$REPO_ROOT/.jit/ohos/prepare-makepad-ohos.sh"
fi

# ---- 2. Cross-compile libmakepad.so (rinx cdylib) for aarch64-unknown-linux-ohos ----
TARGET_TRIPLE="aarch64-unknown-linux-ohos"
TARGET_ROOT="${CARGO_TARGET_DIR:-$REPO_ROOT/target}"
STAGED_SO="$OHOS_PROJECT/entry/libs/arm64-v8a/libmakepad.so"

if [[ "$SKIP_CARGO" -eq 0 ]]; then
    OHOS_CLANG="$OHOS_LLVM_BIN/aarch64-unknown-linux-ohos-clang"
    OHOS_CLANGXX="$OHOS_LLVM_BIN/aarch64-unknown-linux-ohos-clang++"
    OHOS_AR="$OHOS_LLVM_BIN/llvm-ar"
    OHOS_RANLIB="$OHOS_LLVM_BIN/llvm-ranlib"

    if [[ ! -x "$OHOS_CLANG" ]]; then
        echo "Error: OpenHarmony clang wrapper not found at $OHOS_CLANG" >&2
        echo "       Set DEVECO_APP or OHOS_NATIVE_DIR to a valid DevEco Studio SDK." >&2
        exit 1
    fi

    if ! rustup target list --installed | grep -qx "$TARGET_TRIPLE"; then
        echo "Error: Rust target $TARGET_TRIPLE is not installed." >&2
        echo "       Run: rustup target add $TARGET_TRIPLE" >&2
        exit 1
    fi

    CARGO_CMD=(
        cargo
        --config "$REPO_ROOT/.jit/ohos/cargo-ohos.toml"
        rustc
        -p rinx
        --lib
        --crate-type=cdylib
        --target "$TARGET_TRIPLE"
        --no-default-features
        --features mobile
    )
    if [[ "$CARGO_BUILD_MODE" == "release" ]]; then
        CARGO_CMD+=(--release)
    fi
    if [[ ${#EXTRA_CARGO_ARGS[@]} -gt 0 ]]; then
        CARGO_CMD+=("${EXTRA_CARGO_ARGS[@]}")
    fi

    EXTRA_ENV=(
        "CARGO_TARGET_AARCH64_UNKNOWN_LINUX_OHOS_LINKER=$OHOS_CLANG"
        "CC_aarch64_unknown_linux_ohos=$OHOS_CLANG"
        "CXX_aarch64_unknown_linux_ohos=$OHOS_CLANGXX"
        "AR_aarch64_unknown_linux_ohos=$OHOS_AR"
        "RANLIB_aarch64_unknown_linux_ohos=$OHOS_RANLIB"
        "BINDGEN_EXTRA_CLANG_ARGS_aarch64_unknown_linux_ohos=--target=aarch64-linux-ohos --sysroot=$OHOS_NATIVE_DIR/sysroot -D__MUSL__"
    )
    if [[ "$FORWARD_LAUNCH_PARAMS" -eq 1 ]]; then
        EXTRA_ENV+=("MAKEPAD_OHOS_FORWARD_LAUNCH_PARAMETERS=1")
    fi

    echo "==> Building rinx ($CARGO_BUILD_MODE) for $TARGET_TRIPLE"
    env "${EXTRA_ENV[@]}" "${CARGO_CMD[@]}"

    BUILT_SO="$TARGET_ROOT/$TARGET_TRIPLE/$CARGO_PROFILE_DIR/librinx.so"
    if [[ ! -f "$BUILT_SO" ]]; then
        echo "Error: expected cdylib at $BUILT_SO" >&2
        exit 1
    fi
    mkdir -p "$(dirname "$STAGED_SO")"
    cp -f "$BUILT_SO" "$STAGED_SO"
    if [[ -x "$OHOS_LLVM_BIN/llvm-strip" ]]; then
        "$OHOS_LLVM_BIN/llvm-strip" --strip-unneeded "$STAGED_SO"
    fi
    if [[ -f "$REPO_ROOT/.jit/ohos/verify-elf.py" ]]; then
        OHOS_NATIVE_DIR="$OHOS_NATIVE_DIR" python3 "$REPO_ROOT/.jit/ohos/verify-elf.py" "$STAGED_SO"
    fi
    echo "==> Staged & verified native library: $STAGED_SO"
fi

# ---- 3. Stage FontSet::International fonts and crate resources into rawfile/makepad ----
RAW_MAKEPAD_DIR="$OHOS_PROJECT/entry/src/main/resources/rawfile/makepad"
if [[ "$CLEAN_BUILD" -eq 1 ]]; then
    rm -rf "$RAW_MAKEPAD_DIR"
fi

WIDGETS_RES_SRC="$REPO_ROOT/.sources/makepad/widgets/resources"
WIDGETS_RES_DST="$RAW_MAKEPAD_DIR/makepad_widgets/resources"
mkdir -p "$WIDGETS_RES_DST"

INTERNATIONAL_FONTS=(
    "IBMPlexSans-Text.ttf"
    "IBMPlexSans-SemiBold.ttf"
    "IBMPlexSans-Italic.ttf"
    "IBMPlexSans-BoldItalic.ttf"
    "LXGWWenKaiRegular.ttf"
    "LXGWWenKaiBold.ttf"
    "LiberationMono-Regular.ttf"
    "NotoColorEmoji.ttf"
    "fa-solid-900.ttf"
    "RobotoFlex.ttf"
    "Inter.ttf"
    "NotoSans-Regular.ttf"
    "NewCMMath-Regular.otf"
    "jetbrains_mono_variable.ttf"
)

COPIED_FONTS=0
for font in "${INTERNATIONAL_FONTS[@]}"; do
    src="$WIDGETS_RES_SRC/$font"
    dst="$WIDGETS_RES_DST/$font"
    if [[ ! -f "$src" ]]; then
        echo "Error: missing required font resource: $src" >&2
        exit 1
    fi
    if [[ ! -f "$dst" || "$src" -nt "$dst" ]]; then
        cp -pf "$src" "$dst"
        COPIED_FONTS=$((COPIED_FONTS + 1))
    fi
done
if [[ "$COPIED_FONTS" -gt 0 ]]; then
    echo "==> Staged $COPIED_FONTS updated FontSet::International font(s) into $WIDGETS_RES_DST"
fi

if [[ -d "$WIDGETS_RES_SRC/icons" ]]; then
    if command -v rsync >/dev/null 2>&1; then
        mkdir -p "$WIDGETS_RES_DST/icons"
        rsync -a --delete "$WIDGETS_RES_SRC/icons/" "$WIDGETS_RES_DST/icons/"
    else
        rm -rf "$WIDGETS_RES_DST/icons"
        cp -R "$WIDGETS_RES_SRC/icons" "$WIDGETS_RES_DST/icons"
    fi
fi

stage_crate_resources() {
    local crate_name="$1"
    local src_dir="$2"
    if [[ ! -d "$src_dir" ]]; then
        return 0
    fi
    local dst_dir="$RAW_MAKEPAD_DIR/$crate_name/resources"
    mkdir -p "$dst_dir"
    if command -v rsync >/dev/null 2>&1; then
        rsync -a --delete \
            --exclude 'android/' \
            --exclude 'ios/' \
            --exclude '*.icns' \
            --exclude '*.ico' \
            "$src_dir/" "$dst_dir/"
    else
        cp -R "$src_dir/." "$dst_dir/"
        rm -rf "$dst_dir/android" "$dst_dir/ios" "$dst_dir"/*.icns "$dst_dir"/*.ico
    fi
}

echo "==> Staging Hagency & workspace crate resources"
stage_crate_resources "rinx" "$REPO_ROOT/resources"
stage_crate_resources "article_makepad" "$REPO_ROOT/crates/article-makepad/resources"
stage_crate_resources "article_core" "$REPO_ROOT/crates/article-core/resources"

# ---- 4. Prepare DevEco Studio toolchain environment ----
if [[ ! -x "$HVIGORW" ]]; then
    echo "Error: hvigorw not found at $HVIGORW" >&2
    exit 1
fi

export DEVECO_SDK_HOME
export NODE_HOME
if [[ -d "$NODE_HOME/bin" ]]; then
    export PATH="$NODE_HOME/bin:$PATH"
fi
if [[ -z "${JAVA_HOME:-}" && -d "$DEVECO_APP/Contents/jbr/Contents/Home" ]]; then
    export JAVA_HOME="$DEVECO_APP/Contents/jbr/Contents/Home"
    export PATH="$JAVA_HOME/bin:$PATH"
fi

# ---- 5. Temporary build-profile signing & launch-parameter staging with guaranteed cleanup ----
PROFILE_PATH="$OHOS_PROJECT/build-profile.json5"
DEVECO_SIGN_CONFIG_PATH="$OHOS_PROJECT/.sign/sign-config.json5"
ABILITY_PATH="$OHOS_PROJECT/entry/src/main/ets/entryability/EntryAbility.ets"
PROFILE_BACKUP=""
DEVECO_SIGN_BACKUP=""
ABILITY_BACKUP=""

cleanup() {
    if [[ -n "$PROFILE_BACKUP" && -f "$PROFILE_BACKUP" ]]; then
        mv -f "$PROFILE_BACKUP" "$PROFILE_PATH"
        PROFILE_BACKUP=""
    fi
    if [[ -n "$DEVECO_SIGN_BACKUP" && -f "$DEVECO_SIGN_BACKUP" ]]; then
        mkdir -p "$(dirname "$DEVECO_SIGN_CONFIG_PATH")"
        chmod 700 "$(dirname "$DEVECO_SIGN_CONFIG_PATH")"
        mv -f "$DEVECO_SIGN_BACKUP" "$DEVECO_SIGN_CONFIG_PATH"
        chmod 600 "$DEVECO_SIGN_CONFIG_PATH"
        DEVECO_SIGN_BACKUP=""
    fi
    if [[ -n "$ABILITY_BACKUP" && -f "$ABILITY_BACKUP" ]]; then
        mv -f "$ABILITY_BACKUP" "$ABILITY_PATH"
        ABILITY_BACKUP=""
    fi
}
trap cleanup EXIT
trap 'cleanup; exit 130' INT
trap 'cleanup; exit 143' TERM
trap 'cleanup; exit 129' HUP

# If DevEco Studio wrote automatic debug signingConfigs into `.sign/sign-config.json5` (DevEco 26+)
# or `build-profile.json5`, mirror them into ~/.hagency-signing/harmony-signing-configs.json (mode 600)
# so all worktrees share them, and keep `build-profile.json5` clean (`"signingConfigs": []`).
python3 - "$PROFILE_PATH" "$DEVECO_SIGN_CONFIG_PATH" "$DEFAULT_SIGNING_CONFIG" <<'PY'
import json
import os
import re
import sys
import tempfile

profile_path, deveco_sign_path, out_path = sys.argv[1], sys.argv[2], sys.argv[3]

def save_external(configs):
    out_dir = os.path.dirname(out_path)
    os.makedirs(out_dir, mode=0o700, exist_ok=True)
    os.chmod(out_dir, 0o700)
    serialized = json.dumps(configs, indent=2, ensure_ascii=False) + "\n"
    fd, tmp_path = tempfile.mkstemp(prefix=".harmony-signing.", dir=out_dir)
    try:
        os.chmod(tmp_path, 0o600)
        with os.fdopen(fd, "w", encoding="utf-8") as f:
            f.write(serialized)
            f.flush()
            os.fsync(f.fileno())
        os.replace(tmp_path, out_path)
        os.chmod(out_path, 0o600)
    except Exception:
        if os.path.exists(tmp_path):
            os.unlink(tmp_path)
        raise

if os.path.isfile(deveco_sign_path):
    try:
        os.chmod(os.path.dirname(deveco_sign_path), 0o700)
        os.chmod(deveco_sign_path, 0o600)
        cleaned_sign = re.sub(r"(?m)^\s*//.*$", "", open(deveco_sign_path, "r", encoding="utf-8").read())
        sign_parsed = json.loads(cleaned_sign)
        sign_configs = sign_parsed.get("signingConfigs")
        if isinstance(sign_configs, list) and len(sign_configs) > 0:
            save_external(sign_configs)
    except Exception:
        pass

raw = open(profile_path, "r", encoding="utf-8").read()
cleaned = re.sub(r"(?m)^\s*//.*$", "", raw)
try:
    parsed = json.loads(cleaned)
except Exception:
    sys.exit(0)

configs = parsed.get("app", {}).get("signingConfigs")
if isinstance(configs, list) and len(configs) > 0:
    save_external(configs)
    parsed["app"]["signingConfigs"] = []
    restored = json.dumps(parsed, indent=2, ensure_ascii=False) + "\n"
    with open(profile_path, "w", encoding="utf-8") as f:
        f.write(restored)
    print(f"==> Saved DevEco signingConfigs outside repo to {out_path} and restored clean build-profile.json5")
PY

if [[ "$UNSIGNED_ONLY" -eq 1 && -f "$DEVECO_SIGN_CONFIG_PATH" ]]; then
    DEVECO_SIGN_BACKUP="$(mktemp "${TMPDIR:-/tmp}/hagency-ohos-sign.XXXXXX")"
    mv -f "$DEVECO_SIGN_CONFIG_PATH" "$DEVECO_SIGN_BACKUP"
elif [[ "$UNSIGNED_ONLY" -eq 0 && -z "$SIGNING_CONFIG" && ! -f "$DEVECO_SIGN_CONFIG_PATH" && -f "$DEFAULT_SIGNING_CONFIG" ]]; then
    SIGNING_CONFIG="$DEFAULT_SIGNING_CONFIG"
    echo "==> Using external HarmonyOS signing config: $SIGNING_CONFIG"
fi

if [[ -n "$SIGNING_CONFIG" ]]; then
    if [[ ! -f "$SIGNING_CONFIG" ]]; then
        echo "Error: signing config not found: $SIGNING_CONFIG" >&2
        exit 1
    fi
    # Refuse signing files (or symlinks resolving) inside the repository checkout.
    ABS_SIGNING="$(python3 - "$REPO_ROOT" "$SIGNING_CONFIG" <<'PY'
import os, sys
repo = os.path.realpath(sys.argv[1])
signing = os.path.realpath(sys.argv[2])
if signing == repo or signing.startswith(repo + os.sep):
    sys.exit("Error: keep signing config outside the repository checkout.")
print(signing)
PY
)"
    PROFILE_BACKUP="$(mktemp "${TMPDIR:-/tmp}/hagency-ohos-profile.XXXXXX")"
    cp -pf "$PROFILE_PATH" "$PROFILE_BACKUP"
    chmod 600 "$PROFILE_PATH"
    python3 - "$PROFILE_PATH" "$ABS_SIGNING" <<'PY'
import json
import sys
profile_path, signing_path = sys.argv[1], sys.argv[2]
profile = open(profile_path, 'r', encoding='utf-8').read()
raw_configs = open(signing_path, 'r', encoding='utf-8').read().strip()
try:
    parsed = json.loads(raw_configs)
except json.JSONDecodeError as exc:
    sys.exit(f"Error: signing config is not valid JSON: {exc}")
if not isinstance(parsed, list):
    sys.exit("Error: signing config must be a JSON array of signingConfigs")
configs = json.dumps(parsed, indent=2, ensure_ascii=False)
needle = '"signingConfigs": []'
if profile.count(needle) != 1:
    sys.exit("Error: build-profile.json5 must contain empty signingConfigs: [] to inject --signing-config")
open(profile_path, 'w', encoding='utf-8').write(profile.replace(needle, f'"signingConfigs": {configs}', 1))
PY
fi

if [[ "$FORWARD_LAUNCH_PARAMS" -eq 1 ]]; then
    ABILITY_BACKUP="$(mktemp "${TMPDIR:-/tmp}/hagency-ohos-ability.XXXXXX")"
    cp -pf "$ABILITY_PATH" "$ABILITY_BACKUP"
    python3 - "$ABILITY_PATH" <<'PY'
import sys
path = sys.argv[1]
text = open(path, 'r', encoding='utf-8').read()
old = 'const FORWARD_LAUNCH_PARAMETERS: boolean = false;'
new = 'const FORWARD_LAUNCH_PARAMETERS: boolean = true;'
if text.count(old) != 1:
    sys.exit("Error: expected single FORWARD_LAUNCH_PARAMETERS gate in EntryAbility.ets")
open(path, 'w', encoding='utf-8').write(text.replace(old, new, 1))
PY
fi

# ---- 6. Install ohpm local dependencies & assemble HAP ----
cd "$OHOS_PROJECT"

if [[ -x "$OHPM" ]]; then
    if [[ "$CLEAN_BUILD" -eq 1 \
        || ! -d "$OHOS_PROJECT/entry/oh_modules" \
        || "$OHOS_PROJECT/oh-package.json5" -nt "$OHOS_PROJECT/entry/oh_modules" \
        || "$OHOS_PROJECT/entry/oh-package.json5" -nt "$OHOS_PROJECT/entry/oh_modules" ]]; then
        echo "==> Running ohpm install"
        "$OHPM" install --all
    fi
fi

OUT_DIR="$OHOS_PROJECT/entry/build/default/outputs/default"
SIGNED_HAP="$OUT_DIR/entry-default-signed.hap"
UNSIGNED_HAP="$OUT_DIR/entry-default-unsigned.hap"
rm -f "$SIGNED_HAP" "$UNSIGNED_HAP"

if [[ "$CLEAN_BUILD" -eq 1 ]]; then
    echo "==> Running hvigorw clean"
    "$HVIGORW" clean "$HVIGOR_DAEMON_FLAG"
fi

echo "==> Running hvigorw assembleHap (cargo=$CARGO_BUILD_MODE, hvigor=$HVIGOR_BUILD_MODE)"
"$HVIGORW" assembleHap \
    --mode module \
    -p product=default \
    -p "buildMode=$HVIGOR_BUILD_MODE" \
    "$HVIGOR_DAEMON_FLAG"

if [[ -f "$SIGNED_HAP" ]]; then
    echo "==> Built signed HAP: $SIGNED_HAP"
elif [[ -f "$UNSIGNED_HAP" ]]; then
    echo "==> Built unsigned HAP: $UNSIGNED_HAP"
else
    echo "Error: no .hap artifact found under $OUT_DIR" >&2
    exit 1
fi
