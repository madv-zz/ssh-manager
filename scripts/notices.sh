#!/usr/bin/env bash
# Writes the licence notices of everything in the program built for TARGET to
# standard output: notices.sh TARGET [full]. Fails for a part whose notice is unknown.
set -euo pipefail
cd "$(dirname "$0")/.."
[ $# -eq 1 ] || [ "${2:-}" = full ] || { echo "usage: notices.sh TARGET [full]" >&2; exit 2; }
features=()
[ $# -eq 1 ] || features=(--features full)
cargo fetch --locked >&2
registry=${CARGO_HOME:-$HOME/.cargo}/registry/src
list=$(cargo tree --locked -p ssh-manager "${features[@]}" --target "$1" -e normal --prefix none -f '{p}|{l}' |
    sed 's/ (\*)//' | sort -u)

rule() { printf '\n%s\n%s\n%s\n' "$(printf '=%.0s' {1..72})" "$1" "$(printf '=%.0s' {1..72})"; }

echo "Third-party software in ssh-manager ($1)"
echo
echo "ssh-manager itself is MIT or Apache-2.0, see LICENSE-MIT and LICENSE-APACHE."
echo "The Rust standard library is part of the program as well: MIT or Apache-2.0,"
echo "the Rust Project developers. The Apache License 2.0 is at the end."

missing=0 count=0
while IFS='|' read -r package licence; do
    # Our own crates show their folder.
    case $package in *'(/'* | *'(file:'* | *":\\"*) continue ;; esac
    read -r name version _ <<<"$package"
    dirs=("$registry"/*/"$name-${version#v}")
    dir=${dirs[0]}
    [ -d "$dir" ] || { echo "notices: no source of $name $version" >&2; exit 1; }
    count=$((count + 1))
    rule "$name ${version#v} - $licence"
    # The fonts of the window library carry their own licences.
    mapfile -t files < <(find "$dir" -maxdepth 2 -type f \( -iname 'licen[cs]e*' -o -iname 'copying*' \
        -o -iname 'copyright*' -o -iname 'notice*' -o -iname 'unlicense*' -o -path '*/fonts/*.txt' \) |
        LC_ALL=C sort)
    for file in "${files[@]}"; do
        printf '\n--- %s\n' "${file#"$dir"/}"
        tr -d '\r' <"$file"
    done
    if ! find "$dir" -maxdepth 1 -type f \( -iname 'licen[cs]e*' -o -iname 'copying*' \) | grep -q .; then
        authors=$(sed -n '/^authors *=/,/\]/p' "$dir/Cargo.toml" | tr '\n' ' ' | sed 's/^authors *= *//')
        case $licence in
        *Apache-2.0*) printf '\nUsed under the Apache License 2.0 (text at the end).' ;;
        BSL-1.0) printf '\nBoost Software License 1.0; no notice is required with programs.' ;;
        MIT)
            printf '\nMIT License, with its authors as copyright holders:\n\n'
            sed -n '/^Permission is hereby granted/,$p' LICENSE-MIT
            ;;
        *)
            echo "notices: $name $version ($licence) ships no licence text; add it here" >&2
            missing=1
            ;;
        esac
        printf '\nAuthors: %s\n' "${authors:-see the crate}"
    fi
done <<<"$list"

rule "Apache License 2.0"
cat LICENSE-APACHE
[ "$count" -gt 0 ] || { echo "notices: no dependencies found" >&2; exit 1; }
# Without these the fonts built into the program would go out without licence.
for font in OFL.txt UFL.txt; do
    grep -q "^fonts/$font\$" <<<"$(find "$registry"/*/epaint_default_fonts-* -name "$font" -printf 'fonts/%f\n')" ||
        { echo "notices: the licence $font of the built-in fonts is gone" >&2; missing=1; }
done
exit "$missing"
