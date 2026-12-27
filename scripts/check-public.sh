#!/usr/bin/env bash
# Refuses content that must never be published: real addresses, e-mail addresses,
# private keys, local paths and (locally) a private word list kept outside the repo.
#   check-public.sh tree            all tracked and staged files
#   check-public.sh commits RANGE   identity, time zone and message of commits
set -euo pipefail
words="${PUBLIC_WORDS_FILE:-$HOME/.config/ssh-manager-guard/words.txt}"
fail=0
report() { echo "check-public: $1" >&2; fail=1; }

# Documentation, loopback, unspecified and netmask ranges are allowed.
allowed_ip='^(0\.|127\.|255\.|192\.0\.2\.|198\.51\.100\.|203\.0\.113\.)'
allowed_mail='(^support@github\.com|@users\.noreply\.github\.com|@([a-z0-9-]+\.)*example\.(com|org|net)|^noreply@anthropic\.com|^git@github\.com|^(aes(128|256)-gcm|hmac-sha2-(256|512)-etm|kex-strict-[cs]-v00)@openssh\.com)$'

scan() { # $1 = label, stdin = text
    local text hits
    text=$(cat)
    hits=$(grep -oE '\b([0-9]{1,3}\.){3}[0-9]{1,3}\b' <<<"$text" | grep -vE "$allowed_ip" || true)
    [ -z "$hits" ] || report "$1: IP address outside the documentation ranges"
    hits=$(grep -oE '[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}' <<<"$text" | grep -vE "$allowed_mail" || true)
    [ -z "$hits" ] || report "$1: e-mail address"
    ! grep -qE -- '-----BEGIN [A-Z ]*PRIVATE KEY-----' <<<"$text" || report "$1: private key"
    ! grep -qE '/(home|Users)/[a-z]' <<<"$text" || report "$1: local path"
    if [ -f "$words" ]; then
        ! grep -qiEf "$words" <<<"$text" || report "$1: word from the private list"
    fi
}

case "${1:-tree}" in
tree)
    while IFS= read -r -d '' f; do
        scan "file name $f" <<<"$f"
        # Staged content, so that what gets committed is what gets checked.
        scan "$f" < <(git show ":$f" | tr -d '\0')
    done < <(git ls-files -z)
    ;;
commits)
    for c in $(git rev-list "$2"); do
        scan "commit ${c:0:9}" < <(git log -1 --format='%an%n%cn%n%B' "$c")
        while read -r mail; do
            grep -qE "$allowed_mail|^noreply@github\.com$" <<<"$mail" || report "commit ${c:0:9}: author or committer e-mail"
        done < <(git log -1 --format='%ae%n%ce' "$c")
        ! git log -1 --format='%ad%n%cd' --date=format:%z "$c" | grep -qv '^+0000$' || report "commit ${c:0:9}: time zone is not UTC"
    done
    ;;
*) echo "usage: check-public.sh [tree|commits RANGE]" >&2; exit 2 ;;
esac
exit $fail
