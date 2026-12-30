#!/usr/bin/env bash
set -euo pipefail

# Build (unless --skip-build/--hap is passed), install via hdc, and launch
# Hagency (`org.hagency.hagency` / `EntryAbility`) on an online HarmonyOS NEXT
# emulator or connected device.
#
# Usage:
#   packaging/run-harmony-emu.sh [--skip-build] [--hap <path>] [--target <hdc-target>]
#                                [--device | --emulator] [--allow-unsigned]
#                                [--hilog] [<build-harmony-hap.sh flags>...]
#
# Environment overrides:
#   DEVECO_APP   DevEco Studio app bundle (default: /Applications/DevEco-Studio.app)
#   HDC          Path to hdc binary (default: $DEVECO_APP/Contents/sdk/default/openharmony/toolchains/hdc)
#   HDC_TARGET   Target device/emulator id (default: auto-detected, preferring connected USB device)

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
OHOS_PROJECT="$REPO_ROOT/packaging/openharmony"

DEVECO_APP="${DEVECO_APP:-/Applications/DevEco-Studio.app}"
HDC="${HDC:-$DEVECO_APP/Contents/sdk/default/openharmony/toolchains/hdc}"
BUNDLE_NAME="org.hagency.hagency"
ABILITY_NAME="EntryAbility"

SKIP_BUILD=0
SHOW_HILOG=0
ALLOW_UNSIGNED=0
TARGET_PREF="auto"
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
        --device)
            TARGET_PREF="device"
            shift
            ;;
        --emulator)
            TARGET_PREF="emulator"
            shift
            ;;
        --allow-unsigned)
            ALLOW_UNSIGNED=1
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
            sed -n '4,17p' "$0"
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
    USB_TARGET="$(printf '%s\n' "$TARGETS" | grep -Ev '^(127\.0\.0\.1|localhost):' | head -n 1 || true)"
    EMU_TARGET="$(printf '%s\n' "$TARGETS" | grep -Ex '(127\.0\.0\.1|localhost):[0-9]+' | head -n 1 || true)"
    case "$TARGET_PREF" in
        device)
            if [[ -z "$USB_TARGET" ]]; then
                echo "Error: --device requested, but no physical USB HarmonyOS device is online in hdc list targets." >&2
                exit 1
            fi
            TARGET="$USB_TARGET"
            ;;
        emulator)
            if [[ -z "$EMU_TARGET" ]]; then
                echo "Error: --emulator requested, but no emulator (127.0.0.1:*) is online in hdc list targets." >&2
                exit 1
            fi
            TARGET="$EMU_TARGET"
            ;;
        *)
            if [[ -n "$USB_TARGET" ]]; then
                TARGET="$USB_TARGET"
            elif [[ -n "$EMU_TARGET" ]]; then
                TARGET="$EMU_TARGET"
            else
                TARGET="$(printf '%s\n' "$TARGETS" | head -n 1)"
            fi
            ;;
    esac
fi

IS_PHYSICAL_DEVICE=1
case "$TARGET" in
    127.0.0.1:*|localhost:*)
        IS_PHYSICAL_DEVICE=0
        ;;
esac

echo "==> Target HarmonyOS device: $TARGET ($( [[ "$IS_PHYSICAL_DEVICE" -eq 1 ]] && echo "physical device" || echo "emulator" ))"

# If --skip-build was passed after signing in DevEco Studio, harvest & sign automatically via --hvigor-only.
OUT_DIR="$OHOS_PROJECT/entry/build/default/outputs/default"
DEFAULT_SIGNING_CONFIG="${HAGENCY_OHOS_SIGNING_CONFIG:-$HOME/.hagency-signing/harmony-signing-configs.json}"
REQUESTED_UNSIGNED=0
for arg in ${BUILD_ARGS[@]+"${BUILD_ARGS[@]}"}; do
    if [[ "$arg" == "--unsigned" ]]; then
        REQUESTED_UNSIGNED=1
        break
    fi
done
if [[ "$SKIP_BUILD" -eq 1 && "$REQUESTED_UNSIGNED" -eq 0 && -z "$HAP_PATH" && ! -f "$OUT_DIR/entry-default-signed.hap" ]]; then
    if [[ -f "$OHOS_PROJECT/.sign/sign-config.json5" || -f "$DEFAULT_SIGNING_CONFIG" ]] \
        || ! grep -q '"signingConfigs": \[\]' "$OHOS_PROJECT/build-profile.json5" 2>/dev/null; then
        echo "==> Detected HarmonyOS signing config; assembling signed HAP (--hvigor-only)"
        "$SCRIPT_DIR/build-harmony-hap.sh" --hvigor-only ${BUILD_ARGS[@]+"${BUILD_ARGS[@]}"}
    fi
fi

# ---- 2. Build HAP unless skipped ----
if [[ "$SKIP_BUILD" -eq 0 ]]; then
    "$SCRIPT_DIR/build-harmony-hap.sh" ${BUILD_ARGS[@]+"${BUILD_ARGS[@]}"}
fi

# ---- 3. Locate HAP artifact ----
if [[ -z "$HAP_PATH" ]]; then
    if [[ -f "$OUT_DIR/entry-default-signed.hap" ]]; then
        HAP_PATH="$OUT_DIR/entry-default-signed.hap"
    elif [[ -f "$OUT_DIR/entry-default-unsigned.hap" ]]; then
        HAP_PATH="$OUT_DIR/entry-default-unsigned.hap"
        if [[ "$IS_PHYSICAL_DEVICE" -eq 1 && "$ALLOW_UNSIGNED" -eq 0 ]]; then
            echo "Error: physical HarmonyOS NEXT device ($TARGET) requires a UDID-bound signed HAP (code 9568320 on unsigned HAPs)." >&2
            echo "To generate a debug signature once (auto-saved outside git to $DEFAULT_SIGNING_CONFIG):" >&2
            echo "  1. Open packaging/openharmony in DevEco Studio:" >&2
            echo "     open -a /Applications/DevEco-Studio.app \"$OHOS_PROJECT\"" >&2
            echo "  2. Menu: File -> Project Structure -> Project -> Signing Configs" >&2
            echo "     Sign in with your Huawei ID, check 'Automatically generate signature', and click OK." >&2
            echo "  3. Re-run: ./packaging/run-harmony-emu.sh --skip-cargo" >&2
            exit 1
        fi
        echo "==> Note: using unsigned HAP ($HAP_PATH)." >&2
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
