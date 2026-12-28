#!/usr/bin/env bash
# Proves that the release scripts refuse what they should. Made-up files only.
set -euo pipefail
cd "$(dirname "$0")/.."
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
failures=0
expect() { # $1 = pass|fail, rest = command
    local want=$1 got=pass
    shift
    "$@" >/dev/null 2>&1 || got=fail
    [ "$got" = "$want" ] || { echo "expected $want, got $got: $*" >&2; failures=$((failures + 1)); }
}

version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"$/\1/p' Cargo.toml)
expect pass scripts/release-version.sh "v$version"
for tag in "" "$version" "v$version-rc1" "v9$version" "v$version " main; do
    expect fail scripts/release-version.sh "$tag"
done

export SOURCE_DATE_EPOCH=1800000000
in=$tmp/in
mkdir -p "$in"/{linux,windows}{,-full}
for f in {linux,linux-full}/ssh-manager {windows,windows-full}/{ssh-manager.exe,aws_lc_fips_1_crypto.dll} \
    THIRD-PARTY-NOTICES-{linux,windows}{,-full}.txt \
    ssh-manager-{linux,windows}-x86_64{,-full}.cdx.json; do
    echo "made up: $f" >"$in/$f"
done
expect pass scripts/package.sh 1.2.3 "$in" "$tmp/out"
expect pass sh -c "cd '$tmp/out' && sha256sum -c --strict SHA256SUMS"
listed=$(tar -tzf "$tmp/out/ssh-manager-1.2.3-linux-x86_64.tar.gz")
for f in ssh-manager LICENSE-MIT LICENSE-APACHE THIRD-PARTY-NOTICES.txt; do
    expect pass grep -qx "./ssh-manager-1.2.3/$f" <<<"$listed"
done
listed=$(tar -tzf "$tmp/out/ssh-manager-1.2.3-linux-x86_64-full.tar.gz")
expect pass grep -qx "./ssh-manager-1.2.3/ssh-manager" <<<"$listed"
# Each build updates from its own files only.
expect pass grep -qx "made up: linux-full/ssh-manager" "$tmp/out/ssh-manager-linux-x86_64-full"
expect pass grep -qx "windows-x86_64-full:full-aws_lc_fips_1_crypto.dll:aws_lc_fips_1_crypto.dll" "$tmp/out/files.txt"
expect pass scripts/package.sh 1.2.3 "$in" "$tmp/again"
expect pass cmp "$tmp/out/SHA256SUMS" "$tmp/again/SHA256SUMS"
expect fail scripts/package.sh 1.2.3 "$in" "$tmp/out"
for gone in linux/ssh-manager linux-full/ssh-manager windows/aws_lc_fips_1_crypto.dll windows-full/aws_lc_fips_1_crypto.dll THIRD-PARTY-NOTICES-windows.txt; do
    mv "$in/$gone" "$tmp/gone"
    rm -rf "$tmp/bad"
    expect fail scripts/package.sh 1.2.3 "$in" "$tmp/bad"
    mv "$tmp/gone" "$in/$gone"
done
[ "$failures" -eq 0 ] && echo "release scripts: all cases behave"
exit "$failures"
