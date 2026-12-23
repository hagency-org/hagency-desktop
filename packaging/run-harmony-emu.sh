#!/usr/bin/env bash
set -euo pipefail

# Build (unless --skip-build/--hap is passed), install via hdc, and launch
# Hagency (`org.hagency.hagency` / `EntryAbility`) on an online HarmonyOS NEXT
# emulator or connected device.
#
# Usage:
#   packaging/run-harmony-emu.sh [--skip-build] [--hap <path>] [--target <hdc-target>]
#                                [--hilog] [<build-harmony-hap.sh flags>...]
#
# Environment overrides:
#   DEVECO_APP   DevEco Studio app bundle (default: /Applications/DevEco-Studio.app)
#   HDC          Path to hdc binary (default: $DEVECO_APP/Contents/sdk/default/openharmony/toolchains/hdc)
#   HDC_TARGET   Target device/emulator id (default: auto-detected, preferring 127.0.0.1:5555)

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
OHOS_PROJECT="$REPO_ROOT/packaging/openharmony"

DEVECO_APP="${DEVECO_APP:-/Applications/DevEco-Studio.app}"
HDC="${HDC:-$DEVECO_APP/Contents/sdk/default/openharmony/toolchains/hdc}"
BUNDLE_NAME="org.hagency.hagency"
ABILITY_NAME="EntryAbility"

SKIP_BUILD=0
SHOW_HILOG=0
HAP_PATH=""
TARGET="${HDC_TARGET:-}"
BUILD_ARGS=()

while [[ $# -gt 0 ]]; do
    case "$1" in
        --skip-build)
            SKIP_BUILD=1
            shift
            ;;
        --hilog)
            SHOW_HILOG=1
            shift
            ;;
        --hap)
            if [[ $# -lt 2 ]]; then
                echo "Error: --hap requires a path." >&2
                exit 2
            fi
            HAP_PATH="$2"
            SKIP_BUILD=1
            shift 2
            ;;
        --target)
            if [[ $# -lt 2 ]]; then
                echo "Error: --target requires an hdc target id." >&2
                exit 2
            fi
            TARGET="$2"
            shift 2
            ;;
        -h|--help)
            sed -n '4,16p' "$0"
            exit 0
            ;;
        *)
            BUILD_ARGS+=("$1")
            shift
            ;;
    esac
done

if [[ ! -x "$HDC" ]]; then
    echo "Error: hdc not found at $HDC" >&2
    exit 1
fi

# ---- 1. Resolve online hdc target (never stops or restarts the emulator) ----
if [[ -z "$TARGET" ]]; then
    TARGETS="$("$HDC" list targets 2>/dev/null | tr -d '\r' | awk 'NF && $0 != "[Empty]"')"
    if [[ -z "$TARGETS" ]]; then
        echo "Error: no HarmonyOS emulator or device found via hdc list targets." >&2
        exit 1
    fi
    if printf '%s\n' "$TARGETS" | grep -qx '127.0.0.1:5555'; then
        TARGET="127.0.0.1:5555"
    else
        TARGET="$(printf '%s\n' "$TARGETS" | head -n 1)"
    fi
fi

echo "==> Target HarmonyOS device: $TARGET"

# ---- 2. Build HAP unless skipped ----
if [[ "$SKIP_BUILD" -eq 0 ]]; then
    "$SCRIPT_DIR/build-harmony-hap.sh" "${BUILD_ARGS[@]}"
fi

# ---- 3. Locate HAP artifact ----
OUT_DIR="$OHOS_PROJECT/entry/build/default/outputs/default"
if [[ -z "$HAP_PATH" ]]; then
    if [[ -f "$OUT_DIR/entry-default-signed.hap" ]]; then
        HAP_PATH="$OUT_DIR/entry-default-signed.hap"
    elif [[ -f "$OUT_DIR/entry-default-unsigned.hap" ]]; then
        HAP_PATH="$OUT_DIR/entry-default-unsigned.hap"
        echo "==> Note: using unsigned HAP ($HAP_PATH). If installation fails with signature verification error, pass --signing-config or sign in DevEco Studio." >&2
    else
        echo "Error: no HAP found in $OUT_DIR. Build first or pass --hap <path>." >&2
        exit 1
    fi
fi

if [[ ! -f "$HAP_PATH" ]]; then
    echo "Error: HAP not found at $HAP_PATH" >&2
    exit 1
fi

# ---- 4. Install and launch EntryAbility ----
echo "==> Stopping any running $BUNDLE_NAME instance"
"$HDC" -t "$TARGET" shell aa force-stop "$BUNDLE_NAME" >/dev/null 2>&1 || true

echo "==> Installing $HAP_PATH"
"$HDC" -t "$TARGET" install -r "$HAP_PATH"

echo "==> Launching $BUNDLE_NAME / $ABILITY_NAME"
"$HDC" -t "$TARGET" shell aa start -a "$ABILITY_NAME" -b "$BUNDLE_NAME"

if [[ "$SHOW_HILOG" -eq 1 ]]; then
    echo "==> Streaming hilog (Ctrl+C to stop)"
    exec "$HDC" -t "$TARGET" hilog
fi
