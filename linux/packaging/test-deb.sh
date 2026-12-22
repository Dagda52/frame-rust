#!/usr/bin/env bash
# Installs the .deb on a clean Ubuntu system, checks what it installed and removes it again.
# It changes the system it runs on, so it refuses to run outside a container: use
# test-deb-in-containers.sh.
#
#   test-deb.sh /absolute/path/frame-rust_<version>_amd64.deb

set -euo pipefail
deb="${1:?usage: test-deb.sh PACKAGE.deb}"
[[ -f /.dockerenv || -f /run/.containerenv ]] || { echo "refusing: not in a container" >&2; exit 2; }
export DEBIAN_FRONTEND=noninteractive
UUID="frame-rust@zamiul-rashid.github.io"
fail() { echo "FAIL: $*" >&2; exit 1; }

apt-get update -qq
# Without Recommends, so that the declared Depends alone have to be enough.
apt-get install -y -qq --no-install-recommends "$deb" >/dev/null
installed="$(dpkg -L frame-rust)"

echo "-- programs"
frame-tools --help >/dev/null || fail "frame-tools --help"
frame-rust --help >/dev/null || fail "frame-rust --help"
for bin in /usr/lib/frame-rust/*; do
    linked="$(ldd "$bin")"
    ! grep -q 'not found' <<<"$linked" || fail "missing libraries for $bin: $linked"
done
# Loaded with dlopen, so ldd does not list them.
cache="$(ldconfig -p)"
for lib in libmpv.so.2 libvulkan.so.1 libEGL.so.1 libwayland-client.so.0 libwayland-egl.so.1; do
    grep -qF "$lib " <<<"$cache" || fail "$lib is not installed"
done

echo "-- desktop files, metainfo and GNOME extension"
# Installed only now, so that they cannot hide a missing dependency above.
apt-get install -y -qq --no-install-recommends desktop-file-utils appstream python3 >/dev/null
for file in /usr/share/applications/io.github.frame_rust.{Manager,Wallpaper}.desktop; do
    desktop-file-validate "$file" || fail "$file"
done
appstreamcli validate --no-net /usr/share/metainfo/io.github.frame_rust.Manager.metainfo.xml
ext="/usr/share/gnome-shell/extensions/$UUID"
[[ -s "$ext/extension.js" ]] || fail "extension.js is missing"
python3 -I -c 'import json, sys
meta = json.load(open(sys.argv[1]))
assert meta["uuid"] == sys.argv[2] and meta["shell-version"]' "$ext/metadata.json" "$UUID" ||
    fail "metadata.json"

echo "-- removal"
apt-get remove -y -qq frame-rust >/dev/null
while IFS= read -r path; do
    [[ ! -L "$path" && ! -f "$path" ]] || fail "left behind: $path"
done <<<"$installed"
left="$(find /usr -iname '*frame?rust*')"
[[ -z "$left" ]] || fail "left behind: $left"
echo "ok"
