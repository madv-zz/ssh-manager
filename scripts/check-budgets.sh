#!/usr/bin/env bash
# Fails when the release binary is too large, leaks a build path or the
# dependency tree grew past its budget. Usage: check-budgets.sh FILE...
set -euo pipefail
cd "$(dirname "$0")/.."
. ./budgets.env
[ $# -ge 1 ] || { echo "usage: check-budgets.sh BINARY [LIBRARY...]" >&2; exit 2; }
fail=0
size=$(cat -- "$@" | wc -c)
packages=$(grep -c '^\[\[package\]\]' Cargo.lock)
echo "binary: $size bytes (max $MAX_BINARY_BYTES), locked packages: $packages (max $MAX_LOCKED_PACKAGES)"
[ "$size" -le "$MAX_BINARY_BYTES" ] || { echo "binary too large" >&2; fail=1; }
[ "$packages" -le "$MAX_LOCKED_PACKAGES" ] || { echo "too many dependencies" >&2; fail=1; }
dirs=("$PWD" "${HOME:-/nonexistent}" "${CARGO_HOME:-/nonexistent}")
# The Windows toolchain writes paths as D:\..., not as the shell shows them.
if command -v cygpath >/dev/null; then
    for dir in "${dirs[@]}"; do dirs+=("$(cygpath -w "$dir")"); done
fi
for dir in "${dirs[@]}"; do
    if grep -qaF -- "$dir" "$@"; then echo "a shipped file contains a build path" >&2; fail=1; fi
done
exit $fail
