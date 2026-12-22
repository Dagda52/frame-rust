#!/usr/bin/env bash
# Runs test-deb.sh in a fresh container of each supported Ubuntu release.
#
#   linux/packaging/test-deb-in-containers.sh PACKAGE.deb
#
# CONTAINER_ENGINE selects the program (default: docker; podman works too).

set -euo pipefail
deb="$(realpath -e -- "${1:?usage: test-deb-in-containers.sh PACKAGE.deb}")"
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
for image in ubuntu:24.04 ubuntu:26.04; do
    echo "== $image"
    "${CONTAINER_ENGINE:-docker}" run --rm \
        -v "$deb:/tmp/frame-rust.deb:ro" -v "$here/test-deb.sh:/tmp/test-deb.sh:ro" \
        "docker.io/library/$image" bash /tmp/test-deb.sh /tmp/frame-rust.deb
done
