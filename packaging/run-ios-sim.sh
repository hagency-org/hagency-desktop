#!/usr/bin/env bash
set -euo pipefail

# Build, ad-hoc bundle-sign, install, and launch Hagency (`org.hagency.hagency`)
# on a booted iOS Simulator.
#
# Note: Simulator Keychain entitlements (`application-identifier` and
# `keychain-access-groups`) are embedded into `__TEXT,__entitlements` at link
# time by `build.rs` (matching Xcode's `ENTITLEMENTS_DESTINATION = __entitlements`
# so macOS `amfid` permits ad-hoc execution while Simulator `securityd` grants
# Keychain access without `errSecMissingEntitlement -34018`).

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
cd "$REPO_ROOT"

ORG="${ORG:-org.hagency}"
APP="${APP:-hagency}"
PACKAGE="rinx"
BUNDLE_ID="${ORG}.${APP}"
SIM_TARGET="${IOS_SIM_TARGET:-booted}"

RUSTFLAGS="${RUSTFLAGS:--D warnings -A dead_code -A deprecated}" \
AWS_LC_SYS_CMAKE_BUILDER="${AWS_LC_SYS_CMAKE_BUILDER:-1}" \
cargo makepad apple ios \
  --org="$ORG" \
  --app="$APP" \
  build -p "$PACKAGE" \
  --no-default-features \
  --features mobile \
  "$@"

PROFILE_DIR="debug"
for arg in "$@"; do
    if [[ "$arg" == "--release" ]]; then
        PROFILE_DIR="release"
    fi
done

APP_BUNDLE="${CARGO_TARGET_DIR:-$REPO_ROOT/target/apple}/makepad-apple-app/aarch64-apple-ios-sim/${PROFILE_DIR}/${PACKAGE}.app"
rm -f "$APP_BUNDLE/actool-Info.plist"

codesign --force --sign - --timestamp=none "$APP_BUNDLE"

xcrun simctl terminate "$SIM_TARGET" "$BUNDLE_ID" 2>/dev/null || true
xcrun simctl install "$SIM_TARGET" "$APP_BUNDLE"
xcrun simctl launch "$SIM_TARGET" "$BUNDLE_ID"
