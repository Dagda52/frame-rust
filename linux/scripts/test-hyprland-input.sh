#!/usr/bin/env bash
# Opt-in native cursor metadata smoke test; no screen or cursor image capture.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

if [[ -z "${HYPRLAND_INSTANCE_SIGNATURE:-}" || -z "${WAYLAND_DISPLAY:-}" ]]; then
    echo 'Run this from a Hyprland Wayland session.' >&2
    exit 2
fi
for command in jq timeout; do
    command -v "$command" >/dev/null || { echo "Missing command: $command" >&2; exit 2; }
done

cargo build --locked -p frame-tools
target=$(cargo metadata --locked --no-deps --format-version 1 | jq -er '.target_directory')
tools="$target/debug/frame-tools"
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
export XDG_CONFIG_HOME="$scratch/config"
export XDG_DATA_HOME="$scratch/data"
export XDG_CACHE_HOME="$scratch/cache"
mkdir -p "$XDG_CONFIG_HOME" "$XDG_DATA_HOME" "$XDG_CACHE_HOME" "$scratch/scene"
cat > "$scratch/scene/scene.json" <<'JSON'
{
  "general": {
    "clearcolor": "0.03 0.03 0.03",
    "orthogonalprojection": {"width": 256, "height": 128}
  },
  "objects": [{
    "id": 1,
    "name": "Cursor",
    "origin": "128 64 0",
    "size": "240 100",
    "pointsize": 22,
    "horizontalalign": "center",
    "verticalalign": "center",
    "color": "1 1 1",
    "alpha": 1,
    "text": {
      "value": "Cursor",
      "script": "export function update(v) { return Math.round(input.cursorScreenPosition.x * 100) + '% / ' + Math.round(input.cursorScreenPosition.y * 100) + '%'; }"
    }
  }]
}
JSON

WAYLAND_DEBUG=client timeout --kill-after=5s 15s "$tools" probe-desktop >"$scratch/probe.out" 2>"$scratch/probe.log"
if ! grep -Fq 'ext_image_copy_capture_manager_v1' "$scratch/probe.log"; then
    echo 'Cursor metadata protocol unavailable; use the separate IPC fallback diagnostic.'
    exit 0
fi

trace="$scratch/input.log"
if ! WAYLAND_DEBUG=client timeout --kill-after=5s 30s "$tools" run-scene "$scratch/scene" \
    --seconds 5 --fps 30 --no-pause --no-tray --mute >"$scratch/scene.out" 2>"$trace"; then
    cat "$scratch/scene.out"
    tail -80 "$trace" >&2
    exit 1
fi

if ! grep -Eq 'ext_image_copy_capture_manager_v1[^ ]*\.create_pointer_cursor_session\(' "$trace" ||
    ! grep -Eq 'ext_image_copy_capture_cursor_session_v1[^ ]*\.position\(' "$trace"; then
    cat "$scratch/scene.out"
    echo 'Interactive scene did not receive native cursor metadata.' >&2
    exit 1
fi
if grep -Eq 'ext_image_copy_capture_session_v1[^ ]*\.create_frame\(' "$trace"; then
    echo 'Cursor tracking unexpectedly requested an image frame.' >&2
    exit 1
fi
grep -E 'Clean shutdown complete: rendered_frames=[1-9][0-9]*' "$scratch/scene.out"
echo 'Interactive scene received cursor metadata without requesting image frames.'

mkdir -p "$scratch/passive"
cat > "$scratch/passive/scene.json" <<'JSON'
{"general":{"orthogonalprojection":{"width":64,"height":64},"clearcolor":"0.1 0.2 0.3"},"objects":[]}
JSON
trace="$scratch/passive.log"
if ! WAYLAND_DEBUG=client timeout --kill-after=5s 30s "$tools" run-scene "$scratch/passive" \
    --seconds 2 --fps 30 --no-pause --no-tray --mute >"$scratch/passive.out" 2>"$trace"; then
    cat "$scratch/passive.out"
    tail -80 "$trace" >&2
    exit 1
fi
if grep -Eq 'ext_image_copy_capture_manager_v1[^ ]*\.create_pointer_cursor_session\(|wl_seat[^ ]*\.get_pointer\(' "$trace"; then
    echo 'Passive scene unexpectedly subscribed to cursor or pointer input.' >&2
    exit 1
fi
grep -E 'Clean shutdown complete: rendered_frames=[1-9][0-9]*' "$scratch/passive.out"
echo 'Passive scene rendered without cursor or pointer subscriptions.'
