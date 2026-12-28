#!/usr/bin/env bash
# Release build without local paths, used by CI and in the development container.
# build-release.sh [full]: the basic program in target/dist, or the program with
# VNC, Remote Desktop and git in target/dist-full.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo_home=${CARGO_HOME:-$HOME/.cargo}
repo=$PWD
home=$HOME
case $(uname -s) in
MINGW* | MSYS*)
    # The Windows C compiler embeds source paths in the FIPS library and has no
    # dependable way to rewrite them, so build from a directory without a user
    # name in it.
    export CARGO_HOME='C:\ssh-manager-cargo'
    cargo_home=$CARGO_HOME repo=$(cygpath -w "$repo") home=$(cygpath -w "$home")
    ;;
*)
    export CFLAGS="-ffile-prefix-map=$cargo_home=cargo -ffile-prefix-map=$repo=."
    ;;
esac
export RUSTFLAGS="--remap-path-prefix=$repo=. --remap-path-prefix=$cargo_home=cargo --remap-path-prefix=$home=~"
case ${1:-basic} in
basic) features=() dist_name=dist ;;
full) features=(--features full) dist_name=dist-full ;;
*) echo "usage: build-release.sh [full]" >&2 && exit 2 ;;
esac
cargo build --release --locked -p ssh-manager "${features[@]}"

# Collect exactly what gets shipped in dist/. On Windows the FIPS module is a
# pair of shared libraries that cargo leaves in the build directory.
target=${CARGO_TARGET_DIR:-target}
dist=$target/$dist_name
rm -rf "$dist" && mkdir -p "$dist"
if [ -f "$target/release/ssh-manager.exe" ]; then
    cp "$target/release/ssh-manager.exe" "$dist/"
    find "$target/release/build" -name 'aws_lc_fips_*.dll' -exec cp {} "$dist/" \;
    ls "$dist"/*.dll >/dev/null
else
    cp "$target/release/ssh-manager" "$dist/"
fi
