#!/usr/bin/env bash
# Release build without local paths, used by CI and in the development container.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo_home=${CARGO_HOME:-$HOME/.cargo}
repo=$PWD
home=$HOME
# The Windows toolchain sees C:\..., not the paths this shell shows.
if command -v cygpath >/dev/null; then
    cargo_home=$(cygpath -w "$cargo_home") repo=$(cygpath -w "$repo") home=$(cygpath -w "$home")
fi
export RUSTFLAGS="--remap-path-prefix=$repo=. --remap-path-prefix=$cargo_home=cargo --remap-path-prefix=$home=~"
# The C code of the cryptographic module embeds source paths too.
case $(uname -s) in
Linux)
    export CFLAGS="-ffile-prefix-map=$cargo_home=cargo -ffile-prefix-map=$repo=."
    ;;
MINGW* | MSYS*)
    # Trim __FILE__ and keep only the file name of the debug database.
    export CFLAGS="-d1trimfile:$cargo_home\\ -d1trimfile:$repo\\"
    export CXXFLAGS="$CFLAGS"
    export LDFLAGS="-PDBALTPATH:%_PDB%"
    export MSYS2_ENV_CONV_EXCL="CFLAGS;CXXFLAGS;LDFLAGS"
    ;;
esac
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
