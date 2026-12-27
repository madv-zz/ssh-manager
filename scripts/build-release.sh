#!/usr/bin/env bash
# Release build without local paths, used by CI and in the development container.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo_home=${CARGO_HOME:-$HOME/.cargo}
export RUSTFLAGS="--remap-path-prefix=$PWD=. --remap-path-prefix=$cargo_home=cargo --remap-path-prefix=$HOME=~"
# The C code of the cryptographic module embeds source paths too.
if [ "$(uname -s)" = Linux ]; then
    export CFLAGS="-ffile-prefix-map=$cargo_home=cargo -ffile-prefix-map=$PWD=."
fi
exec cargo build --release --locked
