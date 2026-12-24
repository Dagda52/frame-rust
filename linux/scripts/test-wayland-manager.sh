#!/usr/bin/env bash
# Manager lifecycle smoke test using a disposable headless Sway session.
set -euo pipefail
script=$(realpath "${BASH_SOURCE[0]}")
cd "$(dirname "$script")/../.."
for command in sway swaymsg jq dbus-run-session timeout; do
    command -v "$command" >/dev/null || { echo "Missing command: $command" >&2; exit 2; }
done

if [[ ${1:-} != --private-bus ]]; then
    cargo build --locked -p frame-ui -p frame-tools
    bus_config=$(mktemp)
    trap 'rm -f -- "$bus_config"' EXIT
    cat > "$bus_config" <<'XML'
<busconfig>
  <type>session</type>
  <listen>unix:tmpdir=/tmp</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*"/>
    <allow receive_sender="*"/>
    <allow own="*"/>
  </policy>
</busconfig>
XML
    dbus-run-session --config-file="$bus_config" -- "$script" --private-bus
    exit
fi

target=$(cargo metadata --locked --no-deps --format-version 1 | jq -er '.target_directory')
manager="$target/debug/frame-ui"
tools="$target/debug/frame-tools"
scratch=$(mktemp -d)
manager_pid=
compositor_pid=
worker_pid=
cleanup() {
    local status=$?
    if [[ -n "$manager_pid" ]]; then
        kill -TERM "$manager_pid" 2>/dev/null || true
        wait "$manager_pid" 2>/dev/null || true
    fi
    if [[ -n "$compositor_pid" ]]; then
        kill -TERM "$compositor_pid" 2>/dev/null || true
        wait "$compositor_pid" 2>/dev/null || true
    fi
    if (( status != 0 )); then
        tail -80 "$scratch"/{seed,manager,compositor}.log "$scratch/state/frame-rust/logs/"*.log >&2 || true
        echo "Diagnostics retained in $scratch" >&2
    else
        rm -rf -- "$scratch"
    fi
}
trap cleanup EXIT

export XDG_RUNTIME_DIR="$scratch/runtime"
export XDG_CONFIG_HOME="$scratch/config"
export XDG_DATA_HOME="$scratch/data"
export XDG_CACHE_HOME="$scratch/cache"
export XDG_STATE_HOME="$scratch/state"
export XDG_CURRENT_DESKTOP=sway XDG_SESSION_TYPE=wayland GDK_BACKEND=wayland
export DBUS_SYSTEM_BUS_ADDRESS="$DBUS_SESSION_BUS_ADDRESS"
export PULSE_SERVER="unix:$scratch/no-pulse"
unset DISPLAY WAYLAND_DISPLAY WAYLAND_SOCKET SWAYSOCK HYPRLAND_INSTANCE_SIGNATURE
mkdir -m 700 "$XDG_RUNTIME_DIR"
mkdir -p "$XDG_CONFIG_HOME" "$XDG_DATA_HOME" "$XDG_CACHE_HOME" "$XDG_STATE_HOME" "$scratch/scene"
printf '%s\n' 'output HEADLESS-1 resolution 1280x720' > "$scratch/sway.conf"
WLR_BACKENDS=headless WLR_RENDERER=gles2 WLR_LIBINPUT_NO_DEVICES=1 \
    sway -c "$scratch/sway.conf" >"$scratch/compositor.log" 2>&1 &
compositor_pid=$!

wait_until() {
    local description=$1
    shift
    for ((attempt=0; attempt<150; attempt++)); do
        if "$@"; then return 0; fi
        sleep 0.2
    done
    echo "Timed out: $description" >&2
    return 1
}
compositor_ready() {
    [[ -S "$XDG_RUNTIME_DIR/wayland-1" && -S "$XDG_RUNTIME_DIR/sway-ipc.$UID.$compositor_pid.sock" ]]
}
wait_until "headless compositor" compositor_ready
export WAYLAND_DISPLAY=wayland-1
export SWAYSOCK="$XDG_RUNTIME_DIR/sway-ipc.$UID.$compositor_pid.sock"
swaymsg -t get_outputs | jq -e 'length == 1 and .[0].name == "HEADLESS-1"' >/dev/null

cat > "$scratch/scene/scene.json" <<'JSON'
{"general":{"orthogonalprojection":{"width":64,"height":64},"clearcolor":"0.1 0.2 0.3"},"objects":[]}
JSON
config="$XDG_CONFIG_HOME/frame-rust/settings.json"
timeout --kill-after=5s 30s "$tools" run-wallpaper "$scratch/scene" --seconds 2 --no-pause --no-tray --mute --save --config "$config" >"$scratch/seed.log" 2>&1
jq '.global_hotkeys_enabled = false | .check_for_updates = false | .start_with_windows = false | .close_to_tray = true' "$config" > "$scratch/settings.json"
mv "$scratch/settings.json" "$config"

log="$XDG_STATE_HOME/frame-rust/logs/frame-rust.log"
worker_log="$XDG_STATE_HOME/frame-rust/logs/worker-last.log"
worker_child() {
    worker_pid=$(pgrep -P "$manager_pid" -x frame-tools) && [[ "$worker_pid" =~ ^[0-9]+$ ]]
}
worker_painted() {
    worker_child && grep -Eq 'wl_surface[^ ]*\.attach\(wl_buffer' "$worker_log"
}
window_count() {
    swaymsg -t get_tree | jq -er --argjson pid "$manager_pid"         '[.. | objects | select(.pid == $pid and .app_id == "io.github.frame_rust.Manager")] | length'
}
window_visible() { [[ $(window_count) == 1 ]]; }
window_hidden() { [[ $(window_count) == 0 ]]; }
process_stopped() {
    local state
    state=$(ps -o stat= -p "$1")
    [[ -z "$state" || "$state" == Z* ]]
}
launch_duplicate() {
    timeout --kill-after=5s 10s "$manager" --config "$config"
}

WAYLAND_DEBUG=client "$manager" --minimized --config "$config" >"$scratch/manager.log" 2>&1 &
manager_pid=$!
wait_until "saved wallpaper restoration" worker_painted
grep -Eq 'had_assignments=true.*resumed_ok=true' "$log"
window_hidden
echo "Minimized startup: restored wallpaper without manager window"
launch_duplicate
wait_until "existing manager window opened" window_visible
grep -Fq 'duplicate frame-rust launch detected' "$log"
swaymsg "[pid=$manager_pid]" kill >/dev/null
wait_until "manager window closed" window_hidden
grep -Fq "closing UI window to system tray" "$log"
kill -0 "$manager_pid"
kill -0 "$worker_pid"
launch_duplicate
wait_until "existing manager window reopened" window_visible
echo "Single instance: opened, closed to tray and reopened with wallpaper still running"

old_worker=$worker_pid
kill -KILL "$old_worker"
worker_recovered() {
    worker_painted && [[ "$worker_pid" != "$old_worker" ]] &&
        grep -Fq 'startup auto-resume succeeded on retry' "$log"
}
wait_until "worker recovery after crash" worker_recovered
echo "Worker crash: restored wallpaper and painted a new buffer"
kill -KILL "$manager_pid"
wait "$manager_pid" 2>/dev/null || true
manager_pid=
wait_until "worker stopped after manager crash" process_stopped "$worker_pid"
echo "Manager crash: worker stopped"
