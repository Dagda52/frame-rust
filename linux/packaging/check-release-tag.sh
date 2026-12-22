#!/usr/bin/env bash
# Fails unless the release tag is "v" followed by the workspace version in Cargo.toml.
#
#   linux/packaging/check-release-tag.sh TAG

set -euo pipefail
# shellcheck source=common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

tag="${1:?usage: check-release-tag.sh TAG}"
version="$(workspace_version)"
[[ "$tag" == "v$version" ]] || die "tag $tag does not match the workspace version $version"
