#!/bin/sh
set -eu
if [ -z "${DBUS_SESSION_BUS_ADDRESS:-}" ]; then
    install -d -m 700 "$XDG_RUNTIME_DIR"
    exec dbus-run-session -- "$0" "$@"
fi
# Containers may refuse mlock(); PipeWire then fails port_use_buffers with EIO.
for conf in pipewire client client-rt pipewire-pulse; do
    install -d "$HOME/.config/pipewire/$conf.conf.d"
    printf 'context.properties = {\n    mem.allow-mlock = false\n    mem.warn-mlock = false\n}\n' \
        > "$HOME/.config/pipewire/$conf.conf.d/10-container.conf"
done
pipewire &
wireplumber &
pipewire-pulse &
tries=100
until pw-cli info 0 >/dev/null 2>&1 && pactl info >/dev/null 2>&1 && wpctl status >/dev/null 2>&1; do
    tries=$((tries-1)); [ "$tries" -gt 0 ] || { echo 'Audio services did not start' >&2; exit 1; }
    sleep 0.1
done
pw-metadata -n settings 0 clock.force-rate 48000 >/dev/null
pw-metadata -n settings 0 clock.force-quantum 960 >/dev/null
if [ "${1:-}" = --stress ]; then
    shift
    yes > /dev/null &
fi
if [ "$#" -eq 0 ]; then
    cargo clippy -p pocketperiphd --all-targets -- -D warnings
    cargo test -p pocketperiphd --lib clear_removes_buffered_marker -- --ignored
    set -- cargo test -p pocketperiphd --test pipewire
elif [ "$1" = --phone ]; then
    cargo build -p pocketperiphd
    python3 tools/linux-test/forward.py &
    set -- "$CARGO_TARGET_DIR/debug/pocketperiphd" --port 47801 --no-adb --mic-sink pipewire
fi
exec "$@"
