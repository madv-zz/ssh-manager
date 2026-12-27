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
cargo build --release --locked

# Collect exactly what gets shipped in dist/. On Windows the FIPS module is a
# pair of shared libraries that cargo leaves in the build directory.
target=${CARGO_TARGET_DIR:-target}
dist=$target/dist
rm -rf "$dist" && mkdir -p "$dist"
if [ -f "$target/release/ssh-manager.exe" ]; then
    cp "$target/release/ssh-manager.exe" "$dist/"
    find "$target/release/build" -name 'aws_lc_fips_*.dll' -exec cp {} "$dist/" \;
    ls "$dist"/*.dll >/dev/null
else
    cp "$target/release/ssh-manager" "$dist/"
fi
