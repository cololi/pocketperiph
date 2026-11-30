# 006 desktop-mic-pipeline

## Goal
Receive the phone's MicUp stream in `pocketperiphd`, decode Opus, run it through a jitter buffer with packet-loss concealment, and push 10 ms frames into a `MicSink`. Provide a WAV file sink so the whole path can be tested on any OS. Ask the phone to start and stop capture with STREAM_CONTROL.

## Files you may touch
- `desktop/**` except `desktop/src/audio/mod.rs` and `desktop/src/audio/pipewire.rs` (task 007 owns the PipeWire file; the lead owns `audio/mod.rs`). You may add the PipeWire wiring in the sink factory behind `#[cfg(all(target_os = "linux", feature = "pipewire"))]`, calling `audio::pipewire::PipeWireSource::new("PocketPeriph Microphone")`.
- `Cargo.lock`

## Interfaces you must honor
- `docs/PROTOCOL.md` incl. the new STREAM_CONTROL (0x07) and session step 5. Use `pocketperiph-proto` (`ControlMessage::StreamControl { channel, enable }`).
- `desktop/src/audio/mod.rs`: `MicSink`, `Frame`, `FRAME_SAMPLES`, `SAMPLE_RATE` as given.
- Permissive licenses only. For Opus use the `opus` crate (MIT/Apache-2.0, bundles libopus via `audiopus_sys`, BSD-3) or `audiopus`; it must build on Windows, macOS and Linux CI runners (CMake is available there). Name what you chose and why.

## Behavior
- CLI: `--mic-sink <none|wav:PATH|pipewire>`. Default: `pipewire` on Linux builds with the `pipewire` feature, else `none`. `--exit-after-mic-seconds N`: exit 0 (sending BYE Shutdown) after N seconds of mic audio have been written to the sink. Keep `--exit-after-pongs`.
- After a successful HELLO_ACK, if a sink is configured and `has_consumers()` is true, send `STREAM_CONTROL(channel=MicUp, enable=true)`. Poll `has_consumers()` about once a second and send disable/enable on change. On disconnect, the sink stays open (the virtual mic must not disappear between phone reconnects) and outputs silence.
- STREAM_CONFIG for channel 1: accept only Opus/48000/1/10000; otherwise log `mic error=unsupported config ...` and send STREAM_CONTROL disable. A new STREAM_CONFIG resets the jitter buffer and decoder.
- Jitter buffer: keyed by `seq` (u32 wrap-safe). Playout starts once 40 ms is buffered. A playout thread (or loop) ticks every 10 ms on a monotonic clock, independent of network arrival, and always writes exactly one frame per tick to the sink: the next packet if present; else Opus FEC from the following packet if it has arrived; else Opus PLC; after 200 ms of nothing, silence (and do not grow latency). Late packets (seq already played) are dropped. If the buffer exceeds 120 ms, drop the oldest frames to get back to the target.
- WAV sink (`desktop/src/audio/wav.rs`): 48 kHz mono 16-bit PCM, header patched with the final length on close and every second (so a killed process still leaves a readable file).
- Log lines (info): `mic sink=<name>`, `mic stream config ok`, and every 5 s while streaming `mic stats recv=<n> lost=<n> late=<n> fec=<n> plc=<n> buffer_ms=<n>`. The session socket loop must not block on decoding or the sink: decode and sink writes happen off the socket thread (channel between them).

## Tests that must pass
Run from the repo root:
- `cargo test -p pocketperiphd`, including:
  - Jitter buffer unit tests: in-order; reordered; a single lost packet uses FEC when the next has arrived, else PLC; burst loss beyond 200 ms gives silence; seq wrap at u32::MAX; buffer cap at 120 ms.
  - WAV sink unit test: header fields and length correct after close.
  - Integration test: fake phone completes the handshake, receives STREAM_CONTROL enable, sends STREAM_CONFIG then 2 s of a 1 kHz sine encoded with Opus at real-time pace (10 ms per frame) with 2 % random loss (seeded); the daemon runs with a WAV sink and `exit_after_mic_seconds`; the test reads the WAV and checks the duration within ±60 ms, and that the dominant frequency is 1 kHz (simple DFT/Goertzel is enough).
  - A test that an unsupported STREAM_CONFIG leads to STREAM_CONTROL disable.
- `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --check`.
- Do not run anything on a connected phone.
