#!/usr/bin/env bash
# CycloneDX list of the parts of the program built for TARGET, without local
# paths: sbom.sh TARGET OUTPUT [full]. Needs cargo-cyclonedx 0.5.10.
set -euo pipefail
cd "$(dirname "$0")/.."
[ $# -eq 2 ] || [ "${3:-}" = full ] || { echo "usage: sbom.sh TARGET OUTPUT [full]" >&2; exit 2; }
features=()
[ $# -eq 2 ] || features=(--features full)
# It writes a file next to every Cargo.toml; only that of the program is kept.
trap 'find crates -maxdepth 2 -name "*.cdx.json" -delete' EXIT
cargo cyclonedx -q --manifest-path crates/app/Cargo.toml --format json --spec-version 1.5 --target "$1" "${features[@]}"
sed "s|file://$PWD|file:///src|g" crates/app/ssh-manager.cdx.json >"$2"
for dir in "$PWD" "${HOME:-/nonexistent}" "${CARGO_HOME:-/nonexistent}"; do
    ! grep -qF "$dir/" "$2" || { echo "sbom: a local path under $dir is left" >&2; exit 1; }
done
