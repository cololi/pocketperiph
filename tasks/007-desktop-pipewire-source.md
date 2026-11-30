# 007 desktop-pipewire-source

## Goal
Implement `PipeWireSource` in `desktop/src/audio/pipewire.rs`: a PipeWire virtual microphone that call apps (Zoom, Meet, Discord, browsers) list as "PocketPeriph Microphone". Also provide a Linux container test harness so the lead can test it on a Mac with OrbStack/Docker.

## Files you may touch
- `desktop/src/audio/pipewire.rs`
- `desktop/Cargo.toml`: only a `[target.'cfg(target_os = "linux")'.dependencies]` section and the `pipewire` feature line (make it `pipewire = ["dep:pipewire"]` with the dependency `optional = true`).
- `desktop/tests/pipewire.rs` (new, Linux-only test file)
- `tools/linux-test/**` (new)
- `Cargo.lock`

## Interfaces you must honor
- `desktop/src/audio/mod.rs` (`MicSink`, `Frame`, `FRAME_SAMPLES`, `SAMPLE_RATE`) and the constructor signature already in `pipewire.rs`: `PipeWireSource::new(description: &str) -> io::Result<Self>`.
- Use the `pipewire` crate (pipewire-rs, MIT) against libpipewire 0.3. Permissive licenses only.

## Behavior
- On `new`: start a dedicated thread running a PipeWire main loop; create an output stream / node with properties `media.class = Audio/Source/Virtual`, `node.name = pocketperiph_mic`, `node.description = <description>`, `media.type = Audio`, `media.category = Capture`? (choose the combination that makes it show up as a selectable input in pavucontrol / browsers via pipewire-pulse; explain your choice), format F32LE 48 kHz mono, `node.latency = 480/48000`. Return an error (not a panic) if PipeWire is not running.
- `write_frame` pushes into a lock-free or mutex-guarded ring buffer (cap 100 ms). The PipeWire process callback pulls from it; underflow -> silence; overflow -> drop oldest. Never block the PipeWire thread on the writer or vice versa for more than a trivial lock.
- `has_consumers`: true when at least one link from our node's output ports exists / the stream is in the STREAMING state because something reads it. Explain how you detect it.
- `close` and `Drop`: stop the loop, destroy the node, join the thread.

## Linux test harness (`tools/linux-test/`)
- `Dockerfile`: Ubuntu 24.04 with pipewire, wireplumber, pipewire-pulse, pulseaudio-utils, dbus, libpipewire-0.3-dev, libclang-dev, pkg-config, build-essential, cmake, curl and rustup stable. Must work on arm64 (the lead's Mac) and amd64.
- `run.sh`: builds the image, runs a container with the repo mounted read-only (build into a container-local target dir), starts dbus + pipewire + wireplumber + pipewire-pulse as an unprivileged user with `XDG_RUNTIME_DIR` set, then runs a command passed as arguments (default: `cargo test -p pocketperiphd --test pipewire`). Option to publish port 47800 to `127.0.0.1:47800` on the host and run `pocketperiphd --no-adb --mic-sink pipewire` for a real-phone test (the lead keeps `adb reverse` on the Mac).
- `record.sh` (runs inside the container): records N seconds from the `pocketperiph_mic` source with `pw-record` (or `parecord`) to a WAV in a mounted output dir.

## Tests that must pass
- On the Mac (non-Linux): `cargo build -p pocketperiphd`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --check` still pass (all PipeWire code is cfg-gated).
- `tools/linux-test/run.sh` (with Docker available: OrbStack is installed; run `orbctl start` first if Docker is not responding) runs inside the container:
  - `cargo clippy -p pocketperiphd --all-targets -- -D warnings` and `cargo test -p pocketperiphd --test pipewire`, where the test: creates a `PipeWireSource`; checks `pw-dump` (or `pactl list short sources`) lists `pocketperiph_mic`; writes a 1 kHz sine for 2 s while `pw-record` captures from it; checks the recording's dominant frequency is 1 kHz and RMS is non-trivial; checks `has_consumers` is true while recording and false after; drops it and checks the node is gone. Skip (pass with a printed note) when no PipeWire daemon is reachable, so `cargo test` on CI runners without PipeWire stays green.
- Report the exact commands you ran and their output summary.
