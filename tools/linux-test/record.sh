#!/bin/sh
set -eu
duration=${1:-2}
file=${2:-/out/mic.wav}
pactl list short sources | awk '$2 == "pocketperiph_mic" { found=1 } END { exit !found }' || {
    echo 'PocketPeriph microphone is unavailable' >&2; exit 1;
}
status=0
timeout -s INT "$duration" pw-record --target pocketperiph_mic -P '{ node.dont-fallback = true node.dont-reconnect = true }' --rate 48000 --channels 1 --format s16 "$file" || status=$?
[ "$status" -eq 124 ] && [ "$(wc -c < "$file")" -gt 44 ]
