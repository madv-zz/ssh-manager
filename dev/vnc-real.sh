#!/usr/bin/env bash
# The VNC tab against a real TigerVNC server, in a container of its own.
set -euo pipefail
cd "$(dirname "$0")/.."
dev/run.sh true
docker build -q -t ssh-manager-vnc - >/dev/null <<'DOCKER'
FROM ssh-manager-dev
USER root
RUN apt-get update && apt-get install -y --no-install-recommends tigervnc-standalone-server xterm
USER dev
DOCKER
exec docker run --rm --cap-drop ALL --security-opt no-new-privileges --memory "${SSH_MANAGER_MEMORY:-10g}" \
    -v ssh-manager-cargo:/cache/cargo -v "${SSH_MANAGER_TARGET:-ssh-manager-target-trixie}:/cache/target" \
    -v "$PWD:/work" ssh-manager-vnc \
    cargo test --locked -p ssh-manager --features full --test vnc_real -- --ignored --test-threads=1
