#!/usr/bin/env bash
# Puts the files of a release together: package.sh VERSION INPUT OUTPUT
# INPUT holds linux/, windows/, linux-full/ and windows-full/ (the dist folders),
# THIRD-PARTY-NOTICES-*.txt and ssh-manager-*.cdx.json. Writes SHA256SUMS and the list of files for
# release-tool to OUTPUT/files.txt.
set -euo pipefail
cd "$(dirname "$0")/.."
[ $# -eq 3 ] || { echo "usage: package.sh VERSION INPUT OUTPUT" >&2; exit 2; }
version=$1
in=$(cd "$2" && pwd)
mkdir -p "$3"
out=$(cd "$3" && pwd)
[ -z "$(ls -A "$out")" ] || { echo "package: $3 is not empty" >&2; exit 1; }
epoch=${SOURCE_DATE_EPOCH:?package: SOURCE_DATE_EPOCH is not set}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

need() { [ -s "$1" ] || { echo "package: missing ${1#"$in"/}" >&2; exit 1; }; }
for v in linux linux-full; do need "$in/$v/ssh-manager"; done
for v in windows windows-full; do
    need "$in/$v/ssh-manager.exe"
    compgen -G "$in/$v/aws_lc_fips_*.dll" >/dev/null || { echo "package: missing the FIPS libraries of $v" >&2; exit 1; }
done
for f in THIRD-PARTY-NOTICES-{linux,windows}{,-full}.txt \
    ssh-manager-linux-x86_64{,-full}.cdx.json ssh-manager-windows-x86_64{,-full}.cdx.json; do
    need "$in/$f"
    cp "$in/$f" "$out/"
done

# What a person downloads: the program with its licences, in one archive.
folder() { # $1 = linux|windows|linux-full|windows-full
    local dir=$work/$1/ssh-manager-$version
    mkdir -p "$dir"
    cp "$in/$1"/* LICENSE-MIT LICENSE-APACHE "$dir/"
    cp "$in/THIRD-PARTY-NOTICES-$1.txt" "$dir/THIRD-PARTY-NOTICES.txt"
    chmod 644 "$dir"/*
    find "$dir" -type f \( -name ssh-manager -o -name '*.exe' -o -name '*.dll' \) -exec chmod 755 {} +
    find "$work/$1" -exec touch -d "@$epoch" {} +
}
list=
for full in "" -full; do
    folder "linux$full"
    folder "windows$full"
    tar -C "$work/linux$full" --sort=name --owner=0 --group=0 --numeric-owner -cf - . |
        gzip -n >"$out/ssh-manager-$version-linux-x86_64$full.tar.gz"
    (cd "$work/windows$full" && find . -type f | LC_ALL=C sort |
        TZ=UTC zip -qX "$out/ssh-manager-$version-windows-x86_64$full.zip" -@)

    # What the program downloads to update itself: the bare files. Each build
    # has its own names, so neither can take a file of the other.
    cp "$in/linux$full/ssh-manager" "$out/ssh-manager-linux-x86_64$full"
    cp "$in/windows$full/ssh-manager.exe" "$out/ssh-manager-windows-x86_64$full.exe"
    list+="linux-x86_64$full:ssh-manager-linux-x86_64$full:ssh-manager"$'\n'
    list+="windows-x86_64$full:ssh-manager-windows-x86_64$full.exe:ssh-manager.exe"$'\n'
    for dll in "$in/windows$full"/aws_lc_fips_*.dll; do
        name=${dll##*/}
        asset=${full:+full-}$name
        cp "$dll" "$out/$asset"
        list+="windows-x86_64$full:$asset:$name"$'\n'
    done
done
(cd "$out" && find . -type f -printf '%f\n' | LC_ALL=C sort | xargs sha256sum >"$work/sums")
cp "$work/sums" "$out/SHA256SUMS"
printf '%s' "$list" >"$out/files.txt"
