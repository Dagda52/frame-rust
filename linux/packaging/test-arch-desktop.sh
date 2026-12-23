#!/usr/bin/env bash
# Smoke-test the packaged manager and wallpaper worker in an Arch Wayland session.
# Usage: test-arch-desktop.sh [EXTRACTED_PACKAGE_ROOT]
set -euo pipefail

[[ $(id -u) != 0 && -n "${WAYLAND_DISPLAY:-}" ]] || {
    echo "Run as a regular user in a Wayland session." >&2
    exit 2
}
prefix=""
if [[ -n "${1:-}" ]]; then
    prefix=$(realpath -e -- "$1")
else
    pacman -Q frame-rust-git >/dev/null
fi
tools="$prefix/usr/bin/frame-tools"
manager="$prefix/usr/bin/frame-rust"
[[ -x "$tools" && -x "$manager" ]] || { echo "Missing installed program" >&2; exit 1; }
command -v ffmpeg >/dev/null || { echo "Install ffmpeg to generate test media." >&2; exit 2; }

scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
export XDG_CONFIG_HOME="$scratch/config"
export XDG_DATA_HOME="$scratch/data"
export XDG_CACHE_HOME="$scratch/cache"
export XDG_STATE_HOME="$scratch/state"
mkdir -p "$XDG_CONFIG_HOME" "$XDG_DATA_HOME" "$XDG_CACHE_HOME" "$XDG_STATE_HOME" "$scratch/scene"

cat > "$scratch/scene/scene.json" <<'JSON'
{"general":{"orthogonalprojection":{"width":64,"height":64},"clearcolor":"0.1 0.2 0.3"},"objects":[]}
JSON
cat > "$scratch/index.html" <<'HTML'
<!doctype html><meta charset="utf-8"><body style="background:#246;color:white"><h1>frame-rust web smoke test</h1></body>
HTML
ffmpeg -nostdin -v error -f lavfi -i 'testsrc2=size=320x180:rate=30:duration=2' \
    -an -c:v libx264 -pix_fmt yuv420p "$scratch/video.mp4"
ffmpeg -nostdin -v error -i "$scratch/video.mp4" -frames:v 1 "$scratch/picture.png"
ffmpeg -nostdin -v error -i "$scratch/video.mp4" -vf 'fps=10,scale=160:90' "$scratch/animation.gif"

echo "-- desktop probe"
"$tools" probe-desktop

check_paint() {
    local label=$1 trace="$scratch/$1.log"
    shift
    if ! WAYLAND_DEBUG=client timeout --kill-after=5s 40s "$@" >"$scratch/$label.out" 2>"$trace"; then
        cat "$scratch/$label.out"
        tail -80 "$trace" >&2
        return 1
    fi
    if ! grep -Eq 'wl_surface[^ ]*\.attach\(wl_buffer' "$trace"; then
        echo "FAIL: $label did not present a Wayland buffer" >&2
        cat "$scratch/$label.out"
        tail -80 "$trace" >&2
        return 1
    fi
    echo "$label: presented a buffer and exited cleanly"
}

# Save only into the isolated config so the installed manager can restore it.
check_paint scene "$tools" run-wallpaper "$scratch/scene" --seconds 3 --no-pause --no-tray --mute --save
check_paint video "$tools" run-wallpaper "$scratch/video.mp4" --seconds 3 --no-pause --no-tray --mute
check_paint picture "$tools" run-wallpaper "$scratch/picture.png" --seconds 3 --no-pause --no-tray --mute
check_paint gif "$tools" run-wallpaper "$scratch/animation.gif" --seconds 3 --no-pause --no-tray --mute
check_paint web "$tools" run-wallpaper "$scratch/index.html" --seconds 5 --no-pause --no-tray --mute
check_paint manager "$manager" --seconds 8
grep -Eq 'xdg_surface[^ ]*\.get_toplevel\(' "$scratch/manager.log" ||
    { echo "FAIL: manager did not create a desktop window" >&2; exit 1; }
log="$XDG_STATE_HOME/frame-rust/logs/frame-rust.log"
grep -Eq 'had_assignments=true.*resumed_ok=true' "$log" ||
    { echo "FAIL: manager did not resume saved wallpaper" >&2; tail -80 "$log" >&2; exit 1; }
echo "ok: packaged manager and scene, video, picture, GIF and web workers"
