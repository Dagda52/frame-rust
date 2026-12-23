#!/usr/bin/env bash
# Build an Arch package from the exact committed checkout in a disposable Arch container.
# Usage: build-arch-in-container.sh [--out DIRECTORY]
# ARCH_PACMAN_CACHE may name a local directory of downloaded Arch packages.
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
repo=$(git -C "$here" rev-parse --show-toplevel)
out="$repo/dist"
fail() { echo "packaging: $*" >&2; exit 1; }
while (($#)); do
    case "$1" in
        --out) out="${2:?--out needs a directory}"; shift 2 ;;
        *) fail "unknown option: $1" ;;
    esac
done
[[ $(uname -m) == x86_64 ]] || fail 'only x86_64 packages are supported'
[[ $(git -C "$repo" rev-parse --is-shallow-repository) == false ]] ||
    fail 'a full Git checkout is required for the package version (git fetch --unshallow)'

commit=$(git -C "$repo" rev-parse HEAD)
version=$(git -C "$repo" show "$commit:Cargo.toml" | sed -n '/^\[workspace\.package\]/,/^\[/s/^version *= *"\([^"]*\)".*/\1/p')
[[ -n "$version" ]] || fail 'cannot read the workspace version'
revision=$(git -C "$repo" rev-list --count "$commit")
commit_epoch=$(git -C "$repo" show -s --format=%ct "$commit")
mkdir -p "$out"
out=$(realpath "$out")
work=$(mktemp -d "$out/.arch-build.XXXXXX")
trap 'rm -rf -- "$work"' EXIT
mkdir "$work/output"

# A single local ref and all its ancestors also work for detached CI/tag checkouts.
# Materialise the recipe from the same commit, excluding uncommitted edits.
git init --bare -q "$work/frame-rust"
git -C "$work/frame-rust" fetch --quiet --no-tags "$repo" "$commit:refs/heads/build"
git -C "$work/frame-rust" symbolic-ref HEAD refs/heads/build
git -C "$repo" show "$commit:linux/packaging/arch/PKGBUILD" > "$work/PKGBUILD"
git -C "$repo" show "$commit:linux/packaging/arch/.SRCINFO" > "$work/.SRCINFO"
short_commit=$(git -C "$work/frame-rust" rev-parse --short=12 HEAD)
pkgrel=$(sed -n 's/^[[:space:]]*pkgrel = //p' "$work/.SRCINFO")
[[ "$pkgrel" =~ ^[0-9]+([.][0-9]+)?$ ]] || fail 'invalid package release in .SRCINFO'
package="frame-rust-git-$version.r$revision.g$short_commit-$pkgrel-x86_64.pkg.tar.zst"

cache_mount=()
if [[ -n "${ARCH_PACMAN_CACHE:-}" ]]; then
    mkdir -p "$ARCH_PACMAN_CACHE"
    cache_mount=(-v "$(realpath "$ARCH_PACMAN_CACHE"):/var/cache/pacman/pkg")
fi

# shellcheck disable=SC2016 # Variables inside the quoted script belong to the container.
"${CONTAINER_ENGINE:-docker}" run --rm -e CARGO_BUILD_JOBS "${cache_mount[@]}" \
    -v "$work:/input:ro" \
    -v "$work/output:/output" \
    docker.io/library/archlinux:base bash -euo pipefail -c '
        pacman -Syu --noconfirm --needed base-devel git vulkan-swrast
        useradd -m -U framebuild
        # makepkg installs the declared dependencies as container root, then builds as framebuild.
        printf "framebuild ALL=(root) NOPASSWD: /usr/bin/pacman\n" > /etc/sudoers.d/framebuild
        chmod 0440 /etc/sudoers.d/framebuild
        cp -a /input/PKGBUILD /input/.SRCINFO /input/frame-rust /home/framebuild/
        chown -R framebuild:framebuild /home/framebuild
        cd /home/framebuild
        runuser -u framebuild -- makepkg --printsrcinfo | diff -u .SRCINFO -
        runuser -u framebuild -- env SRCDEST=/home/framebuild SOURCE_DATE_EPOCH="$2" \
            makepkg --holdver --syncdeps --noconfirm
        shopt -s nullglob
        packages=(frame-rust-git-*.pkg.tar.zst)
        [[ ${#packages[@]} == 1 && ${packages[0]} == "$1" ]]
        # Validate archive metadata using the filename without the architecture/extension.
        expected=${1#frame-rust-git-}
        [[ $(pacman -Qp "$1") == "frame-rust-git ${expected%-x86_64.pkg.tar.zst}" ]]
        install -m 644 "$1" /output/
        chown "$(stat -c %u:%g /output)" "/output/$1"
    ' -- "$package" "$commit_epoch"
[[ -s "$work/output/$package" ]] || fail "missing expected package: $package"
mv -f -- "$work/output/$package" "$out/$package"
printf 'Built %s from %s\n' "$out/$package" "$commit"
