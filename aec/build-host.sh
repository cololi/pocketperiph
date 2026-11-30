#!/bin/sh
set -eu
root=$(dirname "$0")
if [ "$#" != 1 ] || [ "$1" != --test ]; then
    exec python3 "$root/build.py" host "$@"
fi
python3 "$root/build.py" host
status=0
"$root/out/host/erle_test" --no-aec || status=$?
if [ "$status" != 3 ]; then
    echo "Expected --no-aec to fail the ERLE gate (exit 3), got $status" >&2
    exit 1
fi
echo 'Negative control failed the ERLE gate as expected.'
exec "$root/out/host/erle_test"
