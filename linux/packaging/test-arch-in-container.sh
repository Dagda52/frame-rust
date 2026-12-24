#!/usr/bin/env bash
# Run the Arch package install/upgrade/removal check in a disposable Arch container.
# Usage: test-arch-in-container.sh CURRENT.pkg.tar.zst [PREVIOUS.pkg.tar.zst]
# ARCH_PACMAN_CACHE may name a local directory of downloaded Arch packages.
set -euo pipefail

current=$(realpath -e -- "${1:?usage: test-arch-in-container.sh CURRENT.pkg.tar.zst [PREVIOUS.pkg.tar.zst]}")
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
mounts=(
    -v "$current:/tmp/current.pkg.tar.zst:ro"
    -v "$here/test-arch-install.sh:/tmp/test-arch-install.sh:ro"
)
if [[ -n "${ARCH_PACMAN_CACHE:-}" ]]; then
    mkdir -p "$ARCH_PACMAN_CACHE"
    mounts+=(-v "$(realpath "$ARCH_PACMAN_CACHE"):/var/cache/pacman/pkg")
fi
args=(/tmp/current.pkg.tar.zst)
if [[ -n "${2:-}" ]]; then
    previous=$(realpath -e -- "$2")
    mounts+=(-v "$previous:/tmp/previous.pkg.tar.zst:ro")
    args+=(/tmp/previous.pkg.tar.zst)
fi

"${CONTAINER_ENGINE:-docker}" run --rm "${mounts[@]}" \
    docker.io/library/archlinux:base bash /tmp/test-arch-install.sh "${args[@]}"
