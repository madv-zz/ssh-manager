#!/usr/bin/env bash
# Proves that check-public.sh rejects each forbidden kind of content.
# Bad samples are assembled at run time so this file passes the check itself.
set -euo pipefail
check="$(cd "$(dirname "$0")" && pwd)/check-public.sh"
tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
cd "$tmp"
git init -q
printf 'secretword\n' > "$tmp/../words.$$"; export PUBLIC_WORDS_FILE="$tmp/../words.$$"
trap 'rm -rf "$tmp" "$PUBLIC_WORDS_FILE"' EXIT
failures=0
expect() { # $1 = pass|fail, $2 = content
    printf '%s\n' "$2" > sample.txt; git add sample.txt
    if "$check" tree 2>/dev/null; then got=pass; else got=fail; fi
    [ "$got" = "$1" ] || { echo "expected $1, got $got: $2" >&2; failures=$((failures + 1)); }
}
expect pass 'host 192.0.2.10 and user@example.com'
expect pass 'admin@new.example.com'
# A domain that only ends in the same letters is not the example one.
expect fail "mail someone@$(printf 'notexample').com"
expect pass 'aes256-gcm@openssh.com hmac-sha2-512-etm@openssh.com'
# Only the listed algorithm names, not any address at that domain.
expect fail "mail someone@$(printf 'openssh').com"
expect fail "host 10.$((1)).2.3"
expect fail "mail someone@$(printf 'corp').nl"
expect fail "-----BEGIN OPENSSH $(printf PRIVATE) KEY-----"
expect fail "path /$(printf home)/someone/x"
expect fail "a $(printf SecretWord) here"
[ "$failures" -eq 0 ] && echo "check-public: all cases behave"
exit "$failures"
