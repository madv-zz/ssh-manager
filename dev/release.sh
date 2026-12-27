#!/usr/bin/env bash
# Run a command where Linux releases are built: dev/release.sh COMMAND...
# The same as dev/run.sh, on the oldest supported system (release.Dockerfile).
# Its build volume is always its own: objects built against a newer C library
# do not link here.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
image=ssh-manager-release
want=$(sha256sum "$root/dev/release.Dockerfile" | cut -c1-16)
have=$(docker image inspect "$image" --format '{{index .Config.Labels "dockerfile"}}' 2>/dev/null || true)
if [ "$want" != "$have" ]; then
    docker build --label "dockerfile=$want" --build-arg "UID=$(id -u)" --build-arg "GID=$(id -g)" \
        -t "$image" -f "$root/dev/release.Dockerfile" "$root/dev"
fi
exec docker run --rm \
    --cap-drop ALL --security-opt no-new-privileges --memory "${SSH_MANAGER_MEMORY:-10g}" \
    -e "CARGO_BUILD_JOBS=${SSH_MANAGER_JOBS:-$(nproc)}" ${SOURCE_DATE_EPOCH:+-e "SOURCE_DATE_EPOCH=$SOURCE_DATE_EPOCH"} \
    -v "$root:/work" -v ssh-manager-cargo-release:/cache/cargo \
    -v "${SSH_MANAGER_TARGET:-ssh-manager-target}-jammy:/cache/target" \
    "$image" "$@"
