#!/usr/bin/env bash
set -eu
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
image=pocketperiph-linux-test
docker build -t "$image" "$here"
options=(--rm --init -v "$repo:/repo:ro")
if [[ -n ${OUTPUT_DIR:-} ]]; then
    options+=(-v "$(cd "$OUTPUT_DIR" && pwd):/out")
fi
if [[ ${1:-} == --phone ]]; then
    options+=(-p 127.0.0.1:47800:47800 --name pocketperiph-phone)
fi
exec docker run "${options[@]}" "$image" "$@"
