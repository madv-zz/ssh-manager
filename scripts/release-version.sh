#!/usr/bin/env bash
# Prints the version of a release tag; fails unless the tag is exactly
# v followed by the version in Cargo.toml: release-version.sh TAG
set -euo pipefail
cd "$(dirname "$0")/.."
version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\([0-9]*\.[0-9]*\.[0-9]*\)"$/\1/p' Cargo.toml)
[ -n "$version" ] || { echo "release-version: no version in Cargo.toml" >&2; exit 1; }
[ "${1:-}" = "v$version" ] || { echo "release-version: the tag is not v$version" >&2; exit 1; }
echo "$version"
