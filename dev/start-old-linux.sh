#!/usr/bin/env bash
# Proves that a Linux program starts on the oldest systems we support, in clean
# containers without network: dev/start-old-linux.sh BINARY
set -euo pipefail
if [ $# -ne 1 ] || [ ! -f "$1" ]; then
    echo "usage: start-old-linux.sh BINARY" >&2
    exit 2
fi
binary=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
for image in \
    ubuntu:22.04@sha256:f8094bc50f643efc04935a4bc01e4050c7e117cfaefc6653c8215aa876f7762f \
    debian:12-slim@sha256:8fc23199a66929a35c183c2592c022cd5a99f07fd512fc0e1b9cee4b7329fe2c; do
    echo "starting on ${image%@*}"
    docker run --rm --network none --cap-drop ALL --security-opt no-new-privileges \
        -v "$binary:/ssh-manager:ro" "$image" /ssh-manager --version
done
