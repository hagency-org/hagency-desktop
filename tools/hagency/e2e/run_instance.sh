#!/bin/bash
# Start one hidden desktop instance under the Makepad JIT with its own profile,
# ready for oauth_login.py. Never touches the default data directory or the
# installed app's hosting service.
#
#   MAKEPAD=/path/to/makepad run_instance.sh DIR [keep]
#
# DIR receives data/, daemon/, run.log, runner.pid and the authorize URL file.
# `keep` reuses DIR's profile, to restart a signed-in instance.
# Optional: HAGENCY_NATIVE_HELPER and RINX_OCTOS_BIN name existing helper
# binaries (for example those inside an installed Hagency Desktop.app).
set -euo pipefail
DIR=${1:?usage: run_instance.sh DIR [keep]}
: "${MAKEPAD:?set MAKEPAD to the makepad runner}"
APP=$(cd "$(dirname "$0")/../../.." && pwd)
if [ "${2:-}" != keep ]; then rm -rf "$DIR"; fi
mkdir -p "$DIR/data" "$DIR/daemon"; chmod 700 "$DIR"
rm -f "$DIR/authorization-url"
cd "$APP"
export MAKEPAD_RUN_ALLOW_C=1 MAKEPAD_RUN_TRUST_PROC_MACROS=1 RUST_MIN_STACK=16777216
export MAKEPAD_HIDE_WINDOWS=1 MAKEPAD_NO_FOCUS=1
export HAGENCY_DESKTOP_DATA_DIR="$DIR/data" HAGENCY_OWNER_DAEMON_HOME="$DIR/daemon"
export HAGENCY_NATIVE_CREDENTIAL_IO=development-files HAGENCY_INSTRUMENT_LOGIN_URL="$DIR/authorization-url"
export NO_PROXY=127.0.0.1,localhost no_proxy=127.0.0.1,localhost
nohup "$MAKEPAD" run --allow-c rinx \
  --features palpo-instrument,development-credential-files,development-native-helper \
  >> "$DIR/run.log" 2>&1 &
echo $! > "$DIR/runner.pid"
echo "runner $(cat "$DIR/runner.pid")"
