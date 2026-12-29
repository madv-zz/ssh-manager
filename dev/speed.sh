#!/usr/bin/env bash
# Size, start time, idle processor time, memory and key-to-glyph time of the
# basic release program, in a virtual screen against a local sshd.
# Usage: dev/speed.sh [emulator command, e.g. qemu-x86_64 -cpu core2duo]
# SPEED_CPUSET pins the container to some processors, for example "16,17".
# SPEED_SIZE is the size of the window, default 1920x1080.
# SPEED_PROGRAM is another build inside the container to measure instead.
# SPEED_SCROLLBACK sets the scrollback setting, for example 50000.
# Screenshots are left in target/speed.
set -euo pipefail
cd "$(dirname "$0")/.."
dev/run.sh scripts/build-release.sh >/dev/null
docker build -q --target e2e --build-arg "UID=$(id -u)" --build-arg "GID=$(id -g)" \
    -t ssh-manager-e2e -f dev/Dockerfile dev >/dev/null
mkdir -p target/speed
pin=()
if [ -n "${SPEED_CPUSET:-}" ]; then pin=(--cpuset-cpus "$SPEED_CPUSET"); fi
exec docker run --rm --network none "${pin[@]}" \
    --cap-drop ALL --security-opt no-new-privileges --memory "${SSH_MANAGER_MEMORY:-10g}" \
    -e SPEED_SIZE -e SPEED_PROGRAM -e SPEED_SCROLLBACK \
    -v ssh-manager-cargo:/cache/cargo -v "${SSH_MANAGER_TARGET:-ssh-manager-target-trixie}:/cache/target" \
    -v "$PWD:/work" ssh-manager-e2e python3 -I dev/speed-inside.py "$@"
