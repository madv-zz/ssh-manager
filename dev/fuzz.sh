#!/usr/bin/env bash
# Usage: dev/fuzz.sh TARGET SECONDS   (targets: terminal, known_hosts, ssh_config, vault_format, telnet, shared_list, the names in fuzz/fuzz_targets)
# SSH_MANAGER_TARGET selects the build volume, as for dev/run.sh.
# SSH_MANAGER_TARGET chooses the build volume, as with dev/run.sh.
set -euo pipefail
cd "$(dirname "$0")/.."
[ $# -eq 2 ] || { echo "usage: dev/fuzz.sh TARGET SECONDS" >&2; exit 2; }
dev/run.sh true >/dev/null
docker build -q --target fuzz --build-arg "UID=$(id -u)" --build-arg "GID=$(id -g)" \
    -t ssh-manager-fuzz -f dev/Dockerfile dev >/dev/null
exec docker run --rm --cap-drop ALL --security-opt no-new-privileges --memory 4g \
    -v ssh-manager-cargo:/cache/cargo -v "${SSH_MANAGER_TARGET:-ssh-manager-target-trixie}:/cache/target" -v "$PWD:/work" \
    -e CARGO_TARGET_DIR=/cache/target/fuzz ssh-manager-fuzz \
    cargo +nightly-2026-12-20 fuzz run "$1" -- -max_total_time="$2" -max_len=4096 -rss_limit_mb=2048 -print_final_stats=1
