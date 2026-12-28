#!/usr/bin/env bash
# The real program in a virtual screen against a real sshd, with a simulated
# keyboard. Look at target/e2e/*.png afterwards.
# Usage: dev/e2e.sh [emulator command, e.g. qemu-x86_64 -cpu core2duo]
set -euo pipefail
cd "$(dirname "$0")/.."
dev/run.sh true >/dev/null
docker build -q --target e2e --build-arg "UID=$(id -u)" --build-arg "GID=$(id -g)" \
    -t ssh-manager-e2e -f dev/Dockerfile dev >/dev/null
mkdir -p target/e2e
exec docker run --rm --cap-drop ALL --security-opt no-new-privileges --memory 10g \
    -v ssh-manager-cargo:/cache/cargo -v "${SSH_MANAGER_TARGET:-ssh-manager-target-trixie}:/cache/target" -v "$PWD:/work" \
    ssh-manager-e2e dev/e2e-inside.sh "$@"
