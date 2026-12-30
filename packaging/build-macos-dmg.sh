#!/bin/bash
#
# Build a codesigned (and by default notarized + stapled) macOS DMG for
# Hagency Desktop, with the Applications-folder icon fix applied.
#
# Why this script exists:
#   1. cargo-packager's built-in DMG output triggers a macOS Tahoe bug
#      where the Applications folder icon is invisible. We have to fix
#      the DMG layout post-build, which invalidates any DMG signature.
#   2. cargo-packager 0.10.1 hard-codes `--timestamp` with no retry, and
#      Apple's timestamp service occasionally returns "A timestamp was
#      expected but was not found." When that happens, cargo-packager
#      dies and a fresh build re-hits the same flaky service.
#   3. cargo-packager's error reporting (shell.rs:86) reads `errno`
#      after a failed subprocess, which is garbage data -- it surfaces
#      as the misleading "File exists (os error 17)".
#
# Strategy: do all codesign and notarization ourselves so we can retry
# on transient timestamp failures. cargo-packager is reduced to building
# the unsigned .app and DMG layout.
#
# Flow:
#   1. Comment out signing_identity in Cargo.toml so cargo-packager
#      skips both codesign and notarize entirely.
#   2. Run `cargo packager --release --formats app,dmg` with APPLE_* unset.
#      Produces an unsigned .app and unsigned DMG.
#   3. Codesign the standalone .app (binaries first, then bundle) with
#      hardened runtime + entitlements + timestamp, retrying on
#      timestamp-service transient failures.
#   4. Apply the Applications-folder icon fix to the DMG.
#   5. Mount the fixed DMG read-write, replace the unsigned .app inside
#      with our signed copy, recompress.
#   6. Codesign the DMG itself (with retry on timestamp failures).
#   7. Submit the DMG to Apple's notary service via xcrun notarytool
#      (unless --skip-notarize or APPLE_NOTARIZE=false is set).
#   8. Staple the notarization ticket and verify with spctl.
#
# Environment variables:
#   APPLE_SIGNING_IDENTITY  Signing certificate name or SHA-1
#                           (default: "Developer ID Application: GOSIM FOUNDATION LTD. (HMX6XGJZ3R)")
#   APPLE_TEAM_ID           Apple Developer Team ID (default: HMX6XGJZ3R)
#   APPLE_ID                Apple ID email used for notarization (required when notarizing)
#   APPLE_PASSWORD          App-specific password for that Apple ID (required when notarizing)
#   APPLE_NOTARIZE          "true" (default) or "false" (same as --skip-notarize)
#   APPLE_KEYCHAIN          Optional explicit keychain path passed to `codesign --keychain`
#   MACOS_BUILD_NUMBER      Optional CFBundleVersion override (default: YYYYMMDD.HHMM)
#
# Usage:
#   # Production signed + notarized DMG:
#   APPLE_ID=… APPLE_PASSWORD=… ./packaging/build-macos-dmg.sh
#
#   # Local signed DMG test without notarization (e.g. Apple Development cert):
#   APPLE_SIGNING_IDENTITY="Apple Development: …" ./packaging/build-macos-dmg.sh --skip-notarize

set -euo pipefail

export PATH="$PATH:/opt/homebrew/bin:/usr/local/bin${HOME:+:$HOME/.cargo/bin}"

APPLE_NOTARIZE="${APPLE_NOTARIZE:-true}"
while [[ $# -gt 0 ]]; do
    case "$1" in
        --skip-notarize)
            APPLE_NOTARIZE="false"
            shift
            ;;
        -h|--help)
            sed -n '2,55p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            echo "Error: unknown argument: $1" >&2
            exit 2
            ;;
    esac
done

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
PROJECT_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
CARGO_TOML="$PROJECT_DIR/Cargo.toml"
INFO_PLIST="$PROJECT_DIR/packaging/macos/Info.plist"
ENTITLEMENTS="$PROJECT_DIR/packaging/macos/Entitlements.plist"
BG_IMAGE="$PROJECT_DIR/packaging/macos/dmg-background.png"
DEFAULT_PROD_IDENTITY="Developer ID Application: GOSIM FOUNDATION LTD. (HMX6XGJZ3R)"
APPLE_TEAM_ID="${APPLE_TEAM_ID:-HMX6XGJZ3R}"

cd "$PROJECT_DIR"

# --- Validate required env vars and config files ------------------------------

if [[ ! -f "$ENTITLEMENTS" ]]; then
    echo "Error: Entitlements file not found at $ENTITLEMENTS" >&2
    exit 1
fi
if [[ ! -f "$BG_IMAGE" ]]; then
    echo "Error: DMG background image not found at $BG_IMAGE" >&2
    exit 1
fi

# Resolve signing identity: explicit env var -> non-adhoc Cargo.toml entry -> team Developer ID default.
TOML_IDENTITY=$(sed -n 's/^signing_identity[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' "$CARGO_TOML")
if [[ -n "${APPLE_SIGNING_IDENTITY:-}" ]]; then
    SIGNING_IDENTITY="$APPLE_SIGNING_IDENTITY"
elif [[ -n "$TOML_IDENTITY" && "$TOML_IDENTITY" != "-" ]]; then
    SIGNING_IDENTITY="$TOML_IDENTITY"
else
    SIGNING_IDENTITY="$DEFAULT_PROD_IDENTITY"
fi

if [[ "$APPLE_NOTARIZE" == "true" ]]; then
    if [[ "$SIGNING_IDENTITY" == "-" ]]; then
        echo "Error: notarization requires a Developer ID Application certificate, not ad-hoc signing ('-')." >&2
        exit 1
    fi
    for var in APPLE_ID APPLE_PASSWORD APPLE_TEAM_ID; do
        if [[ -z "${!var:-}" ]]; then
            echo "Error: $var is not set (required when APPLE_NOTARIZE=true; pass --skip-notarize for local build testing)." >&2
            exit 1
        fi
    done
fi

if [[ "$SIGNING_IDENTITY" != "-" ]]; then
    FIND_ARGS=(-v -p codesigning)
    if [[ -n "${APPLE_KEYCHAIN:-}" ]]; then
        FIND_ARGS+=("$APPLE_KEYCHAIN")
    fi
    if ! security find-identity "${FIND_ARGS[@]}" | grep -Fq "$SIGNING_IDENTITY"; then
        echo "Error: signing identity '$SIGNING_IDENTITY' was not found in the keychain." >&2
        echo "Available identities:" >&2
        security find-identity "${FIND_ARGS[@]}" >&2 || true
        exit 1
    fi
fi

echo "==> Signing identity: $SIGNING_IDENTITY"
echo "==> Team ID:          $APPLE_TEAM_ID"
echo "==> Notarize:         $APPLE_NOTARIZE"

# --- Codesign helper with timestamp-failure retry -----------------------------
#
# kind=app    : adds --entitlements + --options runtime (for the GUI .app bundle
#               and GUI Mach-O binaries that need app entitlements).
# kind=helper : adds --options runtime without GUI entitlements (for headless
#               Mach-O helpers such as hagency-guardian and hagency-daemon).
# kind=dmg    : timestamp-only (codesigning a DMG file).

codesign_with_retry() {
    local target="$1"
    local kind="$2"
    local cs_args=(--force --sign "$SIGNING_IDENTITY")
    if [[ -n "${APPLE_KEYCHAIN:-}" ]]; then
        cs_args+=(--keychain "$APPLE_KEYCHAIN")
    fi

    if [[ "$SIGNING_IDENTITY" == "-" ]]; then
        if [[ "$kind" == "app" ]]; then
            cs_args+=(--entitlements "$ENTITLEMENTS")
        fi
        codesign "${cs_args[@]}" "$target"
        return 0
    fi

    cs_args+=(--timestamp)
    case "$kind" in
        app)
            cs_args+=(--entitlements "$ENTITLEMENTS" --options runtime)
            ;;
        helper)
            cs_args+=(--options runtime)
            ;;
        dmg)
            ;;
        *)
            echo "Error: unknown codesign kind '$kind'" >&2
            return 1
            ;;
    esac

    local max_attempts=5
    local attempt=1
    local delay=15
    local logfile
    logfile=$(mktemp)

    while (( attempt <= max_attempts )); do
        if codesign "${cs_args[@]}" "$target" >"$logfile" 2>&1; then
            cat "$logfile" >&2
            rm -f "$logfile"
            return 0
        fi

        cat "$logfile" >&2

        if grep -qi 'timestamp' "$logfile"; then
            if (( attempt < max_attempts )); then
                echo "  -> Apple timestamp service transient failure; sleeping ${delay}s before retry $((attempt+1))/${max_attempts}..." >&2
                sleep "$delay"
                delay=$(( delay * 2 ))
            fi
            attempt=$(( attempt + 1 ))
        else
            echo "  -> codesign failed with a non-transient error; giving up." >&2
            rm -f "$logfile"
            return 1
        fi
    done

    echo "  -> codesign still failing after ${max_attempts} attempts; Apple's timestamp service is down. Try again later." >&2
    rm -f "$logfile"
    return 1
}

# --- Step 1: Clean prior build artifacts in dist/ -----------------------------

PRODUCT_NAME=$(sed -n 's/^product_name[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' "$CARGO_TOML")
test -n "$PRODUCT_NAME"
PRODUCT_VERSION=$(sed -n 's/^version[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' "$CARGO_TOML" | head -1)
SHORT_VERSION="${PRODUCT_VERSION%%-*}"
BUILD_NUMBER="${MACOS_BUILD_NUMBER:-$(date +%Y%m%d.%H%M)}"
case "$(uname -m)" in
    arm64)  PACKAGER_ARCH=aarch64 ;;
    x86_64) PACKAGER_ARCH=x86_64 ;;
    *)      PACKAGER_ARCH=$(uname -m) ;;
esac
CANONICAL_DMG="$PROJECT_DIR/dist/${PRODUCT_NAME}_${PRODUCT_VERSION}_${PACKAGER_ARCH}.dmg"

echo "==> Cleaning prior build artifacts in dist/..."
rm -rf "$PROJECT_DIR/dist/$PRODUCT_NAME.app" \
       "$PROJECT_DIR/dist/.cargo-packager" \
       "$CANONICAL_DMG"
find "$PROJECT_DIR/dist" -maxdepth 1 -name '*.dmg' -delete 2>/dev/null || true

# --- Step 2: Run cargo-packager with signing disabled -------------------------

BACKUP_DIR=$(mktemp -d)
cp -p "$CARGO_TOML" "$BACKUP_DIR/Cargo.toml"
cp -p "$INFO_PLIST" "$BACKUP_DIR/Info.plist"
DEV_NAME=""
DMG_RW=""
cleanup() {
    local status=$?
    if [[ -n "$DEV_NAME" ]]; then
        hdiutil detach "$DEV_NAME" -force >/dev/null 2>&1 || true
    fi
    if [[ -n "$DMG_RW" ]]; then rm -f "$DMG_RW" || status=1; fi
    mv "$BACKUP_DIR/Cargo.toml" "$CARGO_TOML" || status=1
    mv "$BACKUP_DIR/Info.plist" "$INFO_PLIST" || status=1
    rm -f "$BACKUP_DIR/started" || status=1
    rmdir "$BACKUP_DIR" || status=1
    exit "$status"
}
trap cleanup EXIT

sed -i '' 's/^signing_identity[[:space:]]*=/#&/' "$CARGO_TOML"

# Stamp the custom plist from the package version before cargo-packager copies it.
/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $SHORT_VERSION" "$INFO_PLIST"
/usr/libexec/PlistBuddy -c "Add :HagencyReleaseVersion string $PRODUCT_VERSION" "$INFO_PLIST" 2>/dev/null \
    || /usr/libexec/PlistBuddy -c "Set :HagencyReleaseVersion $PRODUCT_VERSION" "$INFO_PLIST"
/usr/libexec/PlistBuddy -c "Set :CFBundleVersion $BUILD_NUMBER" "$INFO_PLIST"
/usr/libexec/PlistBuddy -c "Delete :CFBundleIconFile" "$INFO_PLIST" 2>/dev/null || true
echo "==> Info.plist version set to $SHORT_VERSION (release $PRODUCT_VERSION, build $BUILD_NUMBER)"

TS_MARKER="$BACKUP_DIR/started"
touch "$TS_MARKER"

echo "==> Running cargo packager (unsigned: we sign + optionally notarize ourselves with retries)..."
env -u APPLE_ID -u APPLE_PASSWORD -u APPLE_TEAM_ID -u APPLE_SIGNING_IDENTITY \
    cargo packager --verbose --release --formats app,dmg --out-dir "$PROJECT_DIR/dist"

APP_PATH="$PROJECT_DIR/dist/$PRODUCT_NAME.app"
DMG_FILE=$(find "$PROJECT_DIR/dist" -maxdepth 1 -name '*.dmg' -newer "$TS_MARKER" -print -quit)
rm -f "$TS_MARKER"

if [[ -z "$DMG_FILE" || ! -f "$DMG_FILE" ]]; then
    echo "Error: cargo packager did not produce a DMG in dist/" >&2
    exit 1
fi
if [[ ! -d "$APP_PATH" ]]; then
    echo "Error: $APP_PATH not found after cargo packager run." >&2
    exit 1
fi
echo "==> Found unsigned DMG: $DMG_FILE"

# --- Step 3: Codesign the standalone .app -------------------------------------

echo "==> Codesigning $APP_PATH..."
xattr -cr "$APP_PATH"
codesign_with_retry "$APP_PATH/Contents/MacOS/octos" app
codesign_with_retry "$APP_PATH/Contents/MacOS/hagency-guardian" helper
codesign_with_retry "$APP_PATH/Contents/MacOS/hagency-daemon" helper
codesign_with_retry "$APP_PATH/Contents/MacOS/hagency" app
codesign_with_retry "$APP_PATH" app
codesign --verify --deep --strict --verbose=2 "$APP_PATH"

# --- Step 4: Apply Applications-folder icon fix to DMG ------------------------

echo "==> Applying Applications folder icon fix to DMG..."
"$SCRIPT_DIR/fix-dmg-applications-icon.sh" "$DMG_FILE" "$BG_IMAGE" "$PRODUCT_NAME.app"

# --- Step 5: Embed signed .app into DMG ---------------------------------------

echo "==> Embedding signed .app into DMG..."
DMG_DIR="$(dirname "$DMG_FILE")"
DMG_BASE="$(basename "$DMG_FILE" .dmg)"
DMG_RW="$DMG_DIR/${DMG_BASE}_signing.dmg"

hdiutil convert "$DMG_FILE" -format UDRW -o "$DMG_RW" >/dev/null
MOUNT_OUTPUT=$(hdiutil attach "$DMG_RW" -readwrite -noverify -noautoopen)
MOUNT_DIR=$(echo "$MOUNT_OUTPUT" | grep -oE '/Volumes/.*' | head -1)
DEV_NAME=$(echo "$MOUNT_OUTPUT" | head -1 | awk '{print $1}')

if [[ -z "$MOUNT_DIR" || -z "$DEV_NAME" ]]; then
    echo "Error: failed to mount $DMG_RW" >&2
    exit 1
fi

if [[ ! -d "$MOUNT_DIR/$PRODUCT_NAME.app" ]]; then
    echo "Error: $PRODUCT_NAME.app not found inside mounted DMG at $MOUNT_DIR" >&2
    exit 1
fi
rm -rf "$MOUNT_DIR/$PRODUCT_NAME.app"
ditto "$APP_PATH" "$MOUNT_DIR/$PRODUCT_NAME.app"

sync
sleep 2
hdiutil detach "$DEV_NAME" >/dev/null
DEV_NAME=""
sleep 1

rm -f "$DMG_FILE"
hdiutil convert "$DMG_RW" -format UDZO -imagekey zlib-level=9 -o "$DMG_FILE" >/dev/null
rm -f "$DMG_RW"
DMG_RW=""

# --- Step 6: Codesign the DMG itself ------------------------------------------

echo "==> Codesigning DMG..."
codesign_with_retry "$DMG_FILE" dmg

# --- Step 7 & 8: Notarize + Staple (when enabled) -----------------------------

if [[ "$APPLE_NOTARIZE" == "true" ]]; then
    echo "==> Submitting DMG for notarization (this can take several minutes)..."
    xcrun notarytool submit "$DMG_FILE" \
        --apple-id "$APPLE_ID" \
        --password "$APPLE_PASSWORD" \
        --team-id "$APPLE_TEAM_ID" \
        --wait

    echo "==> Stapling notarization ticket to DMG..."
    xcrun stapler staple "$DMG_FILE"
    xcrun stapler validate "$DMG_FILE"

    echo "==> Verifying DMG with spctl..."
    spctl --assess --type open --context context:primary-signature --verbose "$DMG_FILE"
else
    echo "==> Skipping notarization and stapling (APPLE_NOTARIZE=false)."
fi

echo ""
echo "==> Done!"
echo "    DMG:      $DMG_FILE"
echo "    App:      $APP_PATH"
echo "    Identity: $SIGNING_IDENTITY"
