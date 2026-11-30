# 010 desktop-speaker

## Goal
Send PC audio to the phone speaker: when the phone enables channel 2, stream 10 ms Opus frames from a `SpeakerSource`. On Linux the source is a PipeWire virtual output "PocketPeriph Speaker" that apps can play into. Test sources (tone, WAV) work on every OS.

## Files you may touch
- `desktop/**` except `desktop/src/audio/mod.rs` (lead). You may edit `desktop/src/audio/pipewire.rs` only to share private helpers; put the sink in a new `desktop/src/audio/pipewire_sink.rs` (declare it in `audio/mod.rs`? No: ask the lead in your report; instead declare it from `pipewire.rs` as `pub mod sink;`-style or re-export, whichever compiles without touching `mod.rs`).
- `desktop/tests/**`, `tools/linux-test/**`, `Cargo.lock`.

## Interfaces you must honor
- `docs/PROTOCOL.md`: the speaker paragraph (phone sends STREAM_CONTROL(2, on); desktop answers with STREAM_CONFIG(2) and 10 ms frames, silence included), and the audio channels section.
- `SpeakerSource` in `desktop/src/audio/mod.rs` (non-blocking `read_frame`, `Ok(false)` when less than a frame is buffered).

## Behavior
- CLI: `--speaker-source <none|tone:HZ|wav:PATH|pipewire>`. Default `pipewire` on Linux with the feature (falling back to `none` with a warning if PipeWire is unavailable, like the mic sink), else `none`. With `none`, ignore the phone's enable.
- On STREAM_CONTROL(2, on): start a sender with its own 10 ms clock (same catch-up rules as the mic playout clock in `mic.rs`: high-resolution sleep to the deadline, catch up after short stalls, skip after >200 ms). Each tick: `read_frame` or silence, Opus encode, send. First send STREAM_CONFIG(2, Opus, 48000, 1, 10000), then frames with seq from 0 and `timestamp_us` = desktop monotonic time of the tick. On disable or disconnect: stop the sender (the source stays open so apps keep a device to play into).
- Opus encoder for channel 2: 48 kHz mono, application AUDIO (music and speech), 64 kbps, complexity 5, in-band FEC on, expected loss 5 %.
- Socket writes from the sender thread must never interleave with session writes (control frames, pings). Use one writer path for the socket (e.g. a writer thread fed by a bounded channel, or a mutex around whole-frame writes). If the socket stalls, drop speaker frames rather than queue unbounded.
- Sources:
  - `tone:HZ`: continuous sine at -12 dBFS.
  - `wav:PATH`: 48 kHz mono 16-bit WAV, looped.
  - `pipewire` (`PipeWireSpeaker`, Linux): node `media.class = Audio/Sink`, `node.name = pocketperiph_speaker`, `node.description = "PocketPeriph Speaker"`, F32 48 kHz mono; apps' audio is captured from it (its monitor or a capture stream on it) into a ring capped at 100 ms; underflow means `read_frame` returns `Ok(false)`. Apply the lessons from task 007's review: clear stale audio, real-time-safe process callback, all errors before ready are fatal, `close` joins.
- Logs: `speaker source=<name>`, `speaker stream on`, `speaker stream off reason=<text>`, every 5 s `speaker stats sent=<n> silence=<n> dropped=<n>`.

## Tests that must pass
- `cargo test -p pocketperiphd` on the Mac, including: fake phone sends STREAM_CONTROL(2, on) after the handshake and receives STREAM_CONFIG(2) then frames at 100 ± 3 per second over 2 s; decoding them (tone:1000 source) gives a dominant 1 kHz; STREAM_CONTROL(2, off) stops frames within 50 ms; a test that slow socket reads cause dropped speaker frames, not unbounded memory, and pings still flow; existing mic tests still pass.
- `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --check`.
- `tools/linux-test/run.sh` runs a Linux test that creates `PipeWireSpeaker`, plays a 1 kHz tone into `pocketperiph_speaker` with `pw-play` (or `paplay`), reads frames from the source, and checks 1 kHz dominance and that no stale audio from before the player started is returned.
- Do not run anything on a connected phone.
