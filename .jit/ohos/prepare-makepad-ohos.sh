#!/usr/bin/env bash
# Stage the standalone GLES shell separately from the pinned Desktop/JIT checkout.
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

rev=7c349c6e2aacf258b52b032d5932b92cac7d7d25
url=https://github.com/OctoSense-org/makepad.git
cache=.sources/ohos-upstream
dest=.sources/makepad-ohos
if [[ -L "$cache" || -L .sources/ohos-deps ]]; then
    echo "Expected private OHOS build directories under .sources/" >&2
    exit 1
fi

makepad_head="$(git -C .sources/makepad rev-parse HEAD)"
makepad_stamp="$(
    {
        printf 'makepad=%s\nohos_hal=%s\n' "$makepad_head" "$rev"
        shasum -a 256 .jit/ohos/prepare-makepad-ohos.sh .jit/ohos/ability.patch
    } | shasum -a 256 | awk '{print $1}'
)"
deps_stamp="$(
    shasum -a 256 .jit/ohos/prepare-deps.py Cargo.lock | shasum -a 256 | awk '{print $1}'
)"

NEED_MAKEPAD=1
if [[ "$FORCE" -eq 0 \
    && ! -L "$dest" \
    && -f "$dest/.hagency-ohos" \
    && -f "$dest/.hagency-ohos-stamp" \
    && "$(cat "$dest/.hagency-ohos-stamp")" == "$makepad_stamp" ]]; then
    NEED_MAKEPAD=0
fi

NEED_DEPS=1
if [[ "$FORCE" -eq 0 \
    && -f .sources/ohos-deps/Cargo.lock \
    && -f .sources/ohos-deps/.hagency-ohos-deps-stamp \
    && "$(cat .sources/ohos-deps/.hagency-ohos-deps-stamp)" == "$deps_stamp" ]]; then
    NEED_DEPS=0
fi

if [[ "$NEED_MAKEPAD" -eq 0 && "$NEED_DEPS" -eq 0 ]]; then
    echo "ok       $dest (${makepad_stamp:0:12}, cached)"
    exit 0
fi

if [[ "$NEED_MAKEPAD" -eq 1 ]]; then
    if [[ ! -d "$cache/.git" ]]; then
        git init -q "$cache"
        git -C "$cache" remote add origin "$url"
        # Read identical blobs from the Desktop checkout without writing to it.
        git -C .sources/makepad rev-parse --path-format=absolute --git-path objects > "$cache/.git/objects/info/alternates"
    fi
    if ! git -C "$cache" --no-lazy-fetch cat-file -e "$rev^{commit}" 2>/dev/null; then
        git -C "$cache" fetch --depth=1 --filter=blob:none origin "$rev"
    fi
    git -C "$cache" checkout -q --detach "$rev"
    stage=$(mktemp -d .sources/makepad-stage.XXXXXXXX)
    trap 'rm -rf "$stage"' EXIT
    # Preserve the fork's widgets, Markdown renderer and editor. The phone's GLES
    # core and HAL evolved together and use the newer lock-free queue library.
    git -C .sources/makepad archive HEAD | tar xf - -C "$stage"
    git -C "$cache" archive "$rev" tools/open_harmony | tar xf - -C "$stage"
    (cd "$stage" && bash tools/open_harmony/mark_sites.sh)
    # Apply the automated Linux/Android marking before installing the phone HAL,
    # which still has Android-only JNI calls in its shared GLES code.
    rm -rf "$stage/platform" "$stage/draw" "$stage/libs/"{svg,font_core,remote,tween}
    git -C "$cache" archive "$rev" platform draw libs/svg libs/image_decode \
        libs/lock_free libs/font_core libs/remote libs/tween | tar xf - -C "$stage"
    # Keep the Desktop Splash data-fetch implementation and network callbacks.
    git -C .sources/makepad archive HEAD platform/src/script/{res,std}.rs platform/src/gps.rs | tar xf - -C "$stage"
    python3 "$stage/tools/open_harmony/cfg_linux_desktop.py" --phone "$stage/platform/src/script/res.rs"
    git -C "$cache" archive "$rev" widgets/core/src/{widget,widget_tree}.rs widgets/families/collections/src/svg_select.rs | tar xf - -C "$stage"
    patch -d "$stage" -p1 < .jit/ohos/ability.patch
    # Git archives carry old mtimes. Refresh these so Cargo sees a changed overlay.
    find "$stage" -type f -exec touch {} +
    touch "$stage/.hagency-ohos"
    printf '%s\n' "$makepad_stamp" > "$stage/.hagency-ohos-stamp"
    if [[ -e "$dest" || -L "$dest" ]]; then
        if [[ ! -f "$dest/.hagency-ohos" || -L "$dest" ]]; then
            echo "Refusing to replace unmanaged $dest" >&2
            exit 1
        fi
        mv "$dest" "$stage/previous"
    fi
    mv "$stage" "$dest"
    rm -rf "$dest/previous"
    echo "Prepared $dest with HAL $rev and Hagency N-API exports."
else
    echo "ok       $dest (${makepad_stamp:0:12}, cached)"
fi

if [[ "$NEED_DEPS" -eq 1 ]]; then
    cargo metadata --format-version=1 --locked --filter-platform aarch64-unknown-linux-ohos \
        --no-default-features --features mobile | python3 .jit/ohos/prepare-deps.py
    cp Cargo.lock .sources/ohos-deps/Cargo.lock
    printf '%s\n' "$deps_stamp" > .sources/ohos-deps/.hagency-ohos-deps-stamp
fi
