# 019: macOS and Windows audio device backends (M4)

## Goal

Implement `MicSink` and `SpeakerSource` from `desktop/src/audio/mod.rs`, which the lead owns: do not change the traits. The backends sit on top of OS audio devices through **cpal** (Apache-2.0), giving macOS and Windows the same features as the Linux PipeWire backends.

| OS | Virtual mic (`MicSink`: we play into it) | Speaker (`SpeakerSource`: we capture from it) |
| --- | --- | --- |
| macOS 13+ | Output device **"BlackHole 2ch"**. Call apps pick "BlackHole 2ch" as their microphone. | Input device **"BlackHole 16ch"**. The user sets the system or app output to "BlackHole 16ch". |
| Windows 10+ | Output device **"CABLE Input (VB-Audio Virtual Cable)"**. Call apps pick "CABLE Output" as their microphone. | **WASAPI loopback** of a render device, by default the system default output. cpal builds an input stream on an output device for this. No second virtual device is needed. |

The device names are defaults. Any device can be chosen by name.

## What to build

Add `desktop/src/audio/device.rs`, compiled on macOS and Windows only. The lead has already added `#[cfg(any(target_os = "macos", target_os = "windows"))] pub mod device;` to `audio/mod.rs`.

It contains:

### `DeviceMicSink::open(name: Option<&str>) -> io::Result<Self>`

- `None` means the platform default virtual mic from the table.
- Device names match case-insensitively. Exact names win over prefix matches.
- If the device is missing, return an `io::Error` whose message names the expected device and says it must be installed. The setup docs come later; just say "install BlackHole 2ch" or "install VB-CABLE".
- Output stream:
  - Pick the device's supported config closest to 48 kHz f32. Any channel count: copy the mono signal to every channel.
  - If the device rate is not 48 kHz, resample with `rubato` (MIT). 44.1 kHz and 96 kHz must work.
- `write_frame` pushes into a lock-free SPSC ring (`rtrb`, MIT/Apache) of about 100 ms. The device callback pulls from it.
  - Underflow: output silence.
  - Overflow: drop the oldest audio. Keep the ring at 40 ms or less of backlog by dropping whole frames: same policy as the PipeWire source.
  - Never block, never allocate in the callback.
- `has_consumers()` returns true. cpal cannot tell, so the phone mic stays on while the daemon runs with this sink. Document that.
- On a stream error callback, log it once and set a flag. The next `write_frame` returns an error, so the session logs it. Do not panic.

### `DeviceSpeakerSource::open(name: Option<&str>) -> io::Result<Self>`

- macOS: the input device, by default "BlackHole 16ch".
- Windows: `name` is a render device to loopback-capture; `None` means the default output device.
- The callback downmixes all channels to mono (average), resamples to 48 kHz if needed and pushes into an SPSC ring of 100 ms or less, overwriting the oldest audio.
- `read_frame` returns `Ok(false)` while less than one frame is buffered. When more than 60 ms is queued, drop the oldest whole frames down to 30 ms. This bounds latency.

### Pure, unit-tested helpers (run in CI on every OS, including Linux)

Put the format conversion in a separate module that is **not** cfg-gated, for example `audio/convert.rs`:

- mono to N channels
- N channels to mono
- f32/i16/u16 sample conversion
- a streaming resampler wrapper

The lead adds `pub mod convert;` to `mod.rs` as well.

Test:

- Channel mapping.
- Resampling 48 k to 44.1 k to 48 k round trip of a 1 kHz tone: frequency preserved, RMS within 0.5 dB, no discontinuities at block boundaries.
- Ring overflow and underflow policies, with a fake producer and consumer.

### Device tests

On a machine without the virtual devices, the device tests must skip themselves with a message, never fail. A test may use the default output and input devices only if they exist. On CI machines (GitHub macOS and Windows runners) there may be no audio devices: the tests must still pass by skipping.

### `pocketperiphd devices` subcommand

Lists output and input devices with their default configs, and marks which ones match the platform defaults above.

- This is a new `Command` variant in `main.rs`.
- Keep the change to `main.rs` to just that variant and its handler.
- **Do not touch `desktop/src/lib.rs`**: another worker is changing it, and the lead will wire `--mic-sink device[:NAME]` and `--speaker-source device[:NAME]` after both merge.

## Constraints

- Dependencies:
  - `cpal` and `rubato` and `rtrb` (or `ringbuf`), all MIT and/or Apache.
  - Gate cpal to `[target.'cfg(any(target_os = "macos", target_os = "windows"))'.dependencies]`, so the Linux build does not need ALSA headers.
  - `rubato` and the ring crate may be unconditional if `convert.rs` uses them.
- Do not edit CI workflows. Do not install drivers or virtual devices on this machine: no BlackHole install. Test on this Mac with the built-in devices only, when present.
- Do not change protocol, Android or `lib.rs`.

## Test commands

- `cargo fmt --all --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo test --workspace`
- `cargo build --target x86_64-pc-windows-gnu -p pocketperiphd` if the target is installed. Otherwise rely on `cargo check` with `--target x86_64-pc-windows-msvc` if available. If neither works, say so: CI builds Windows.
- Report what you could run.
