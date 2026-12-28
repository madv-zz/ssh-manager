#!/usr/bin/env bash
# Everything CI checks on Linux, before pushing. Runs in the container.
set -euo pipefail
cd "$(dirname "$0")/.."
scripts/test-check-public.sh
scripts/check-public.sh tree
exec dev/run.sh sh -ec '
    cargo fmt --all --check
    cargo clippy --workspace --all-targets --locked -- -D warnings
    cargo test --workspace --locked
    # The workspace run is the basic program; the full one has VNC, Remote
    # Desktop and git.
    cargo clippy -p ssh-manager -p sync --features ssh-manager/full,sync/git --all-targets --locked -- -D warnings
    cargo test -p ssh-manager -p sync -p update --features ssh-manager/full,sync/git --locked
    cargo deny check
    cargo audit --deny warnings
    scripts/build-release.sh
    scripts/check-budgets.sh "$CARGO_TARGET_DIR"/dist/*
    scripts/build-release.sh full
    scripts/check-budgets.sh --full "$CARGO_TARGET_DIR"/dist-full/*
'
