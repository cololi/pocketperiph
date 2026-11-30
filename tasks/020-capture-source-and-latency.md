# 020: capture source per AEC mode, latency breakdown and reduction

## Why

These are the results of the first on-device `measure-aec` run on 2026-11-30: a Xiaomi 23076RA4BC on Android 15, over USB, with the desktop on a Mac.

**Finding 1: the mode-0 echo appears about 530 ms late.**

- The far-end signal sent on channel 2 shows up in the mode-0 mic stream about **530 ms** later, with correlation peaks of only 0.17–0.22.
- The phone's own WebRTC delay estimate is about 120–130 ms. That covers the time from a frame written to AudioTrack to its echo in AudioRecord.
- The phone speaker jitter buffer shows `buffer_ms=60-70`.
- The desktop mic jitter buffer runs at about 40–60 ms.

About 250 ms of the round trip is therefore unexplained. Acceptance criterion 5 needs **USB ≤ 80 ms one way** and **Wi-Fi ≤ 120 ms one way**.

**Finding 2: the mic always uses `VOICE_COMMUNICATION`.**

`AndroidPcmSource` always opens the mic with `MediaRecorder.AudioSource.VOICE_COMMUNICATION`. On this phone, as on most, that source runs the vendor's AEC, NS and AGC. As a result:

- AEC mode 0 ("off") is not off.
- Modes 1 and 3 run WebRTC AEC3 on top of the vendor AEC. Two echo cancellers in series hurt double talk, and the mode-0 reference for ERLE is invalid.

## What to build

### A. Capture source follows the AEC mode (Android)

| Mode | Capture source |
| --- | --- |
| 0 off | `VOICE_RECOGNITION` (unprocessed on most devices) |
| 1 WebRTC full | `VOICE_RECOGNITION` |
| 3 WebRTC AEC only | `VOICE_RECOGNITION` |
| 2 platform AEC | `VOICE_COMMUNICATION` |

- Prefer `UNPROCESSED` over `VOICE_RECOGNITION` when `AudioManager.getProperty(PROPERTY_SUPPORT_AUDIO_SOURCE_UNPROCESSED)` is `"true"`.
- Log the chosen source: `mic source=...`.
- Changing modes at runtime restarts the AudioRecord with the new source. Keep all of the following:
  - the 500 ms post-FGS guard
  - silenced-capture detection and recovery
  - the microphone FGS type
  - the stream seq/timestamp rules from `docs/PROTOCOL.md`

  The gap during the restart should be at most about 100 ms. Do not send a new STREAM_CONFIG unless the format changes.
- Default mode stays 1, so the default capture source becomes `VOICE_RECOGNITION` or `UNPROCESSED`.
- Unit tests: the source chosen for each mode, and restart-on-mode-change sequencing, using fakes.

### B. Latency breakdown (both sides)

Instrument every stage of the round trip so it can be measured, not guessed. Each stage logs at most once per 5 s:

| Side | Stage | What to log |
| --- | --- | --- |
| Desktop | speaker | time from the source frame read to the frame written to the socket (writer queue age) |
| Phone | speaker | jitter buffer depth when a frame is written |
| Phone | speaker | AudioTrack queued frames: `AudioTrack.getTimestamp`, so written minus presented |
| Phone | speaker | `track.bufferSizeInFrames` and the burst size |
| Phone | mic | AudioRecord read size and blocking time |
| Phone | mic | `AudioRecord.getTimestamp` capture-to-read latency |
| Phone | mic | encoder and send time |
| Desktop | mic | jitter buffer depth and the playout clock offset |

Add a `pocketperiphd latency` subcommand. It connects like the normal server and prints a one-shot table of these numbers, collected from the phone through the existing control channel.

- No protocol change is allowed (protocol changes need the owner after M1), so collect phone-side numbers by reading logcat through adb, tag `PocketPeriph`.
- Also report:
  - the estimated one-way mic latency, from phone capture to desktop playout
  - the estimated one-way speaker latency, from desktop source to phone speaker output

### C. Reduce latency to meet criterion 5

Using the breakdown, remove avoidable buffering. Likely candidates; verify each with numbers before changing it:

- AudioTrack buffer size: set `bufferSizeInFrames` to about 2 bursts, and grow on underrun with `getUnderrunCount`.
- AudioRecord read size: read 10 ms at a time, not the min buffer.
- Speaker jitter buffer target on USB: it shows 60–70 ms; the target is 40 ms.
- Any writer or socket queueing on the desktop.

Targets on USB:

- mic one way ≤ 80 ms
- speaker one way ≤ 80 ms
- measure-aec loop ≤ 200 ms (this includes the acoustic path)

### D. measure-aec robustness

- Search the loop delay from 0 to 1000 ms.
- Report the per-window peaks.
- With an unprocessed mode-0 source the correlation should be ≥ 0.5. If it is still below 0.25, report the measured delay and peak instead of failing, and mark ERLE as unreliable.

## Constraints

- No wire-protocol change.
- Keep all existing tests green.
- No new dependencies unless permissive.
- Do not run anything on the phone. The lead runs the device tests.

## Tests

- `cargo fmt --all --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo test --workspace`
- From `android/`: `./gradlew --no-daemon :app:testDebugUnitTest :app:assembleDebug :app:lintDebug`
