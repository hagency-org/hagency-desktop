#!/usr/bin/env bash
# Stage private OHOS dependency overlays under .sources/ohos-deps.
# The pinned .sources/makepad checkout natively includes the OpenHarmony GLES HAL,
# optional N-API export chaining (makepad-hal/ohos-napi-exports), launch parameter
# gate, and GLSL unpack2x16 polyfills.
set -euo pipefail
cd "$(dirname "$0")/../.."

FORCE=0
while [[ $# -gt 0 ]]; do
    case "$1" in
        --force)
            FORCE=1
            shift
            ;;
        *)
            echo "Unknown option: $1 (usage: $0 [--force])" >&2
            exit 2
            ;;
    esac
done

.jit/sources.sh --check

if [[ -L .sources/ohos-deps ]]; then
    echo "Expected a private OHOS dependency directory under .sources/ohos-deps" >&2
    exit 1
fi

deps_stamp="$(
    shasum -a 256 .jit/ohos/prepare-deps.py Cargo.lock | shasum -a 256 | awk '{print $1}'
)"

if [[ "$FORCE" -eq 0 \
    && -f .sources/ohos-deps/Cargo.lock \
    && -f .sources/ohos-deps/.hagency-ohos-deps-stamp \
    && "$(cat .sources/ohos-deps/.hagency-ohos-deps-stamp)" == "$deps_stamp" ]]; then
    echo "ok       .sources/ohos-deps (${deps_stamp:0:12}, cached)"
    exit 0
fi

cargo metadata --format-version=1 --locked --filter-platform aarch64-unknown-linux-ohos \
    --no-default-features --features mobile | python3 .jit/ohos/prepare-deps.py
cp Cargo.lock .sources/ohos-deps/Cargo.lock
printf '%s\n' "$deps_stamp" > .sources/ohos-deps/.hagency-ohos-deps-stamp
echo "Prepared .sources/ohos-deps (${deps_stamp:0:12})."
