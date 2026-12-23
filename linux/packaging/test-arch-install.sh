#!/usr/bin/env bash
# Validate an installed Arch package in a disposable container.
# Usage: test-arch-install.sh CURRENT.pkg.tar.zst [PREVIOUS.pkg.tar.zst]
set -euo pipefail

current="${1:?usage: test-arch-install.sh CURRENT.pkg.tar.zst [PREVIOUS.pkg.tar.zst]}"
previous="${2:-}"
[[ -f /.dockerenv || -f /run/.containerenv ]] || {
    echo "refusing: not in a container" >&2
    exit 2
}
[[ $(id -u) == 0 ]] || { echo "refusing: need container root" >&2; exit 2; }

pkg=frame-rust-git
app_id=io.github.frame_rust.Manager
uuid=frame-rust@zamiul-rashid.github.io
fail() { echo "FAIL: $*" >&2; exit 1; }

package_version() {
    local name version
    read -r name version < <(pacman -Qp "$1")
    [[ "$name" == "$pkg" ]] || fail "unexpected package: $name"
    printf '%s\n' "$version"
}

current_version=$(package_version "$current")
if [[ -n "$previous" ]]; then
    previous_version=$(package_version "$previous")
    [[ $(vercmp "$current_version" "$previous_version") == 1 ]] ||
        fail "expected a newer package than $previous_version"
fi

# Update the rolling-release base and choose software Vulkan explicitly. The
# package dependency resolver must install everything else the app needs.
pacman -Syu --noconfirm --needed vulkan-swrast
useradd -m -U frameqa
home=/home/frameqa
runtime="$home/runtime"
settings="$home/.config/frame-rust/settings.json"
wallpaper="$home/.local/share/frame-rust/downloads/synthetic-scene"
install -d -o frameqa -g frameqa -m 700 "$runtime"
as_user() {
    runuser -u frameqa -- env -u DISPLAY -u WAYLAND_DISPLAY -u WAYLAND_SOCKET \
        HOME="$home" XDG_RUNTIME_DIR="$runtime" XDG_CONFIG_HOME="$home/.config" \
        XDG_DATA_HOME="$home/.local/share" XDG_CACHE_HOME="$home/.cache" \
        XDG_STATE_HOME="$home/.local/state" "$@"
}

install_package() {
    pacman -U --noconfirm "$1"
    [[ "$(pacman -Q "$pkg")" == "$pkg $(package_version "$1")" ]] ||
        fail "installed version differs from archive"
    pacman -Qk "$pkg"
}

verify_programs() {
    as_user frame-rust --help >/dev/null
    as_user frame-tools --help >/dev/null
    for program in frame-rust frame-tools; do
        [[ "$(readlink -f "/usr/bin/$program")" == "/usr/lib/frame-rust/$program" ]] ||
            fail "incorrect launcher: $program"
        linked=$(ldd "/usr/bin/$program")
        ! grep -q 'not found' <<<"$linked" || fail "missing libraries: $linked"
    done
    # Dynamically loaded libraries are not reported by ldd.
    cache=$(ldconfig -p)
    for lib in libmpv.so.2 libgtk-layer-shell.so.0 libvulkan.so.1 libEGL.so.1 libwayland-client.so.0; do
        grep -qF "$lib " <<<"$cache" || fail "missing runtime library: $lib"
    done
}

create_user_files() {
    as_user mkdir -p "$(dirname "$settings")" "$wallpaper"
    # shellcheck disable=SC2016 # "$1" is for the inner shell
    as_user bash -c 'printf "%s\n" "{\"master_volume\":37}" > "$1"' _ "$settings"
    # shellcheck disable=SC2016 # "$1" is for the inner shell
    as_user bash -c 'printf "%s\n" "{\"general\":{\"orthogonalprojection\":{\"width\":64,\"height\":64},\"clearcolor\":\"0.1 0.2 0.3\"},\"objects\":[]}" > "$1"' _ "$wallpaper/scene.json"
    settings_hash=$(sha256sum "$settings")
    wallpaper_hash=$(sha256sum "$wallpaper/scene.json")
}

verify_user_files() {
    sha256sum --check <<<"$settings_hash"
    sha256sum --check <<<"$wallpaper_hash"
}

verify_render() {
    local config output="$home/frame.png" signature
    config=$(as_user frame-tools show-config)
    grep -Eq '"master_volume": *37' <<<"$config" || fail "installed worker could not read saved settings"
    as_user frame-tools render-scene "$wallpaper" --out "$output" --size 64x64
    [[ -s "$output" ]] || fail "no rendered frame"
    signature=$(od -An -tx1 -N8 "$output" | tr -d ' \n')
    [[ "$signature" == 89504e470d0a1a0a ]] || fail "renderer did not write a PNG"
}

if [[ -n "$previous" ]]; then
    echo "-- install previous version $previous_version"
    install_package "$previous"
    verify_programs
    create_user_files
    verify_render
    echo "-- upgrade to $current_version"
    install_package "$current"
else
    echo "-- install $current_version"
    install_package "$current"
    create_user_files
fi

verify_programs
verify_user_files
verify_render

# Install diagnostic tools only after verifying the app's declared dependencies.
pacman -S --noconfirm --needed desktop-file-utils appstream
for desktop in "/usr/share/applications/$app_id.desktop" \
    /usr/share/applications/io.github.frame_rust.Wallpaper.desktop; do
    desktop-file-validate "$desktop" || fail "invalid desktop entry: $desktop"
done
appstreamcli validate --no-net "/usr/share/metainfo/$app_id.metainfo.xml"
[[ -s "/usr/share/icons/hicolor/256x256/apps/$app_id.png" ]] || fail "missing icon"
[[ -s "/usr/share/gnome-shell/extensions/$uuid/extension.js" ]] || fail "missing GNOME extension"
[[ -s "/usr/share/gnome-shell/extensions/$uuid/metadata.json" ]] || fail "missing extension metadata"
[[ -s "/usr/share/licenses/$pkg/LICENSE" ]] || fail "missing license"

echo "-- remove $pkg"
installed=$(pacman -Qlq "$pkg")
pacman -R --noconfirm "$pkg"
if pacman -Q "$pkg" >/dev/null 2>&1; then
    fail "package is still registered"
fi
while IFS= read -r path; do
    [[ ! -L "$path" && ! -f "$path" ]] || fail "left behind: $path"
done <<<"$installed"
verify_user_files
echo "ok: Arch installation, installed programs, rendering, metadata and user-data preservation"
