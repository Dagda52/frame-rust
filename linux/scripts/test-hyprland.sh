#!/usr/bin/env bash
# Opt-in native smoke tests. Temporarily maps muted wallpapers on this Hyprland session.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

if [[ -z "${HYPRLAND_INSTANCE_SIGNATURE:-}" || -z "${WAYLAND_DISPLAY:-}" ]]; then
    echo 'Run this from a Hyprland Wayland session.' >&2
    exit 2
fi
for command in hyprctl jq ffmpeg timeout; do
    command -v "$command" >/dev/null || { echo "Missing command: $command" >&2; exit 2; }
done

monitors=$(hyprctl monitors -j)
monitor=$(jq -er '.[0].name' <<<"$monitors")
monitor_count=$(jq 'length' <<<"$monitors")
printf 'Commit: %s\n' "$(git rev-parse --short HEAD)"
hyprctl version
jq -r '.[] | "Output: \(.name) \(.width)x\(.height) @ \(.refreshRate) Hz, scale \(.scale)"' <<<"$monitors"

if ! host_result=$(cargo test --locked -p frame-desktop-host --lib layer_shell_host_configures_target_and_restarts -- --ignored --nocapture 2>&1); then
    printf '%s\n' "$host_result" >&2
    exit 1
fi
printf '%s\n' "$host_result"
grep -Fq 'layer_shell_host_configures_target_and_restarts ... ok' <<<"$host_result"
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
{"general":{"orthogonalprojection":{"width":64,"height":64},"clearcolor":"0.1 0.2 0.3"},"objects":[]}
JSON
ffmpeg -nostdin -v error -f lavfi -i 'testsrc2=size=320x180:rate=30:duration=2' \
    -an -c:v libx264 -pix_fmt yuv420p "$scratch/video.mp4"

probe=$(timeout --kill-after=5s 30s "$tools" probe-desktop)
printf '%s\n' "$probe"
grep -Fq 'Backend: WlrLayerShell' <<<"$probe"
grep -Fq "Wallpaper windows that would be created: $monitor_count" <<<"$probe"

# A successful worker must have presented actual Wayland buffers, not just started and exited.
check_wallpaper() {
    local name=$1 expected_outputs=$2
    shift 2
    local trace="$scratch/$name.log" painted
    if ! WAYLAND_DEBUG=client timeout --kill-after=5s 30s "$tools" "$@" >"$scratch/$name.out" 2>"$trace"; then
        cat "$scratch/$name.out"
        tail -100 "$trace" >&2
        return 1
    fi
    painted=$(sed -nE 's/.*(wl_surface[^ ]*)\.attach\(wl_buffer.*/\1/p' "$trace" | sort -u | wc -l)
    if (( painted != expected_outputs )); then
        echo "$name: expected $expected_outputs painted surfaces, got $painted" >&2
        cat "$scratch/$name.out"
        tail -100 "$trace" >&2
        return 1
    fi
    printf '%s: painted %s output(s), clean exit\n' "$name" "$painted"
}

check_wallpaper color-target 1 run-color --monitor "$monitor" --seconds 3 --fps 15 --no-pause
check_wallpaper color-all "$monitor_count" run-color --seconds 3 --fps 15 --no-pause
check_wallpaper scene 1 run-scene "$scratch/scene" --monitor "$monitor" --seconds 3 --fps 15 --no-pause --no-tray --mute
check_wallpaper video 1 run-video "$scratch/video.mp4" --monitor "$monitor" --seconds 3 --no-pause --no-tray --mute

status=0
timeout --kill-after=5s 30s "$tools" run-color --monitor frame-rust-regression-nonexistent --seconds 1 \
    >"$scratch/unknown.out" 2>&1 || status=$?
if (( status != 1 )) || ! grep -Fq "unknown monitor \`frame-rust-regression-nonexistent\`" "$scratch/unknown.out"; then
    cat "$scratch/unknown.out" >&2
    echo "Unknown monitor: expected a named error and exit 1, got $status" >&2
    exit 1
fi
echo 'Unknown monitor: rejected as expected'
echo 'Hyprland native smoke tests passed.'
