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
    # Remote Desktop is off by default; its screen is checked on its own.
    cargo clippy -p ssh-manager --features rdp --all-targets --locked -- -D warnings
    cargo test -p ssh-manager --features rdp --locked
    # So is the git source of shared lists.
    cargo clippy -p ssh-manager -p sync --features ssh-manager/git,sync/git --all-targets --locked -- -D warnings
    cargo test -p ssh-manager -p sync --features ssh-manager/git,sync/git --locked
    cargo deny check
    cargo audit --deny warnings
    scripts/build-release.sh
    scripts/check-budgets.sh "$CARGO_TARGET_DIR"/dist/*
'
