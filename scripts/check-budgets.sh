#!/usr/bin/env bash
# Fails when the release binary is too large, leaks a build path or the
# dependency tree grew past its budget. Usage: check-budgets.sh [--full] FILE...
set -euo pipefail
cd "$(dirname "$0")/.."
. ./budgets.env
max=$MAX_BINARY_BYTES
if [ "${1:-}" = --full ]; then
    max=$MAX_FULL_BINARY_BYTES
    shift
fi
[ $# -ge 1 ] || { echo "usage: check-budgets.sh [--full] BINARY [LIBRARY...]" >&2; exit 2; }
fail=0
size=$(cat -- "$@" | wc -c)
packages=$(grep -c '^\[\[package\]\]' Cargo.lock)
echo "binary: $size bytes (max $max), locked packages: $packages (max $MAX_LOCKED_PACKAGES)"
[ "$size" -le "$max" ] || { echo "binary too large" >&2; fail=1; }
[ "$packages" -le "$MAX_LOCKED_PACKAGES" ] || { echo "too many dependencies" >&2; fail=1; }
dirs=("$PWD" "${HOME:-/nonexistent}" "${CARGO_HOME:-/nonexistent}")
# The Windows toolchain writes paths as D:\..., not as the shell shows them.
if command -v cygpath >/dev/null; then
    for dir in "${dirs[@]}"; do dirs+=("$(cygpath -w "$dir")"); done
fi
for dir in "${dirs[@]}"; do
    if grep -qaF -e "$dir/" -e "$dir\\" -- "$@"; then
        echo "a shipped file contains a build path under $dir:" >&2
        # Show what was found, so the cause can be fixed rather than guessed.
        for file in "$@"; do
            { grep -aoF -e "$dir/" -e "$dir\\" -- "$file" || true; } | wc -l | sed "s|$| times in ${file##*/}|" >&2
            tr -c '[:print:]' '\n' <"$file" | grep -F -e "$dir/" -e "$dir\\" | cut -c1-160 | sort -u | head -4 >&2 || true
        done
        fail=1
    fi
done
exit $fail
