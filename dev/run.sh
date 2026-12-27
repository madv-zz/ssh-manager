#!/usr/bin/env bash
# Run a command in the development container: dev/run.sh [--offline] cargo test
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
image=ssh-manager-dev
network=()
if [ "${1:-}" = --offline ]; then network=(--network none); shift; fi
# Rebuild only when the Dockerfile changes.
want=$(sha256sum "$root/dev/Dockerfile" | cut -c1-16)
have=$(docker image inspect "$image" --format '{{index .Config.Labels "dockerfile"}}' 2>/dev/null || true)
if [ "$want" != "$have" ]; then
    docker build --label "dockerfile=$want" --build-arg "UID=$(id -u)" --build-arg "GID=$(id -g)" \
        --target dev -t "$image" -f "$root/dev/Dockerfile" "$root/dev"
fi
exec docker run --rm "${network[@]}" \
    --cap-drop ALL --security-opt no-new-privileges --memory 10g \
    -v "$root:/work" -v ssh-manager-cargo:/cache/cargo -v ssh-manager-target-trixie:/cache/target \
    "$image" "$@"
