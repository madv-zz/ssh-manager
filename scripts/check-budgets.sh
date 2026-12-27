#!/usr/bin/env bash
# Fails when the release binary is too large, leaks a build path or the
# dependency tree grew past its budget. Usage: check-budgets.sh BINARY
set -euo pipefail
cd "$(dirname "$0")/.."
. ./budgets.env
binary=$1
fail=0
size=$(wc -c <"$binary")
packages=$(grep -c '^\[\[package\]\]' Cargo.lock)
echo "binary: $size bytes (max $MAX_BINARY_BYTES), locked packages: $packages (max $MAX_LOCKED_PACKAGES)"
[ "$size" -le "$MAX_BINARY_BYTES" ] || { echo "binary too large" >&2; fail=1; }
[ "$packages" -le "$MAX_LOCKED_PACKAGES" ] || { echo "too many dependencies" >&2; fail=1; }
for dir in "$PWD" "${HOME:-/nonexistent}" "${CARGO_HOME:-/nonexistent}"; do
    if grep -qaF -- "$dir" "$binary"; then echo "binary contains a build path" >&2; fail=1; fi
done
exit $fail
