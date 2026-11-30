# 005 android-mic

## Goal
Stream the phone microphone to the desktop: on STREAM_CONTROL enable for channel 1, capture with AudioRecord, encode with Opus, and send one 10 ms Opus packet per MicUp frame. Stop on disable or disconnect.

## Files you may touch
- `android/**` only.

## Interfaces you must honor
- `docs/PROTOCOL.md` (read it again: STREAM_CONTROL 0x07 is new, plus session step 5 and the audio-channel section). Add `StreamControl(channel, enable)` to the Kotlin `ControlMessage`; the vector test must pass with the new `stream_control_enable_mic` and `stream_control_too_short` vectors in `proto/vectors.json`.
- Order on enable: STREAM_CONFIG(channel=1, codec=Opus, 48000, 1 channel, frame_us=10000), then audio frames with `seq` starting at 0. `timestamp_us` = capture time of the frame's first sample, on the same monotonic clock as control frames. Repeated enable while on: ignore. Disable: stop capture, release AudioRecord and the encoder.
- Existing logcat lines stay. New lines (tag `PocketPeriph`):
  - `mic state=ON` / `mic state=OFF reason=<text>`
  - `mic level dbfs=<value> frames=<n>` about every 5 s while on (RMS of the raw PCM; lets the lead tell real audio from OS-silenced zeros)
  - `mic error=<text>` on any failure (permission, AudioRecord init, foreground-service type rejected). A mic failure must not kill the connection.

## Audio details
- `AudioRecord` with `MediaRecorder.AudioSource.VOICE_COMMUNICATION`, 48 kHz, mono, PCM 16-bit, reading exactly 480 samples per frame on a dedicated high-priority thread (`THREAD_PRIORITY_URGENT_AUDIO`). Buffer size: max(minBufferSize, 4 frames).
- Opus: build libopus from source with the NDK through CMake (`externalNativeBuild`, CMake 3.22.1, NDK 28.2 installed). Fetch libopus 1.5.2 at a pinned URL with a SHA-256 check (CMake `FetchContent` with `URL_HASH`), license BSD-3-Clause. ABIs: arm64-v8a, armeabi-v7a, x86_64. Thin JNI wrapper class `dev.pocketperiph.audio.OpusEncoder` (create, encode 480 shorts -> ByteArray, close). Settings: application VOIP, 48 kHz mono, bitrate 32 kbps, complexity 5, in-band FEC on, expected packet loss 5 %, DTX off.
- Permission: `RECORD_AUDIO` (request at runtime from MainActivity on normal launch, alongside notifications; never on `autostart=true`). If not granted when the desktop enables the mic: log `mic error=permission`.
- Foreground service type: declare `connectedDevice|microphone` and `FOREGROUND_SERVICE_MICROPHONE`. Start as before with `connectedDevice` only; when the mic turns on, call `startForeground` again with `CONNECTED_DEVICE or MICROPHONE` (API 29+ overload with type). If that throws (Android 14+ background "while-in-use" rules), catch it and log `mic error=fgs-type: <message>`; when the mic turns off, drop back to `connectedDevice`.

## Structure (so it can be unit-tested without a device)
- Put capture and encoding behind small interfaces (e.g. `PcmSource` producing 480-sample frames with a capture timestamp, `FrameEncoder`) so a pure-Kotlin `MicStreamer` (state machine + framing + seq/timestamps) can be tested with fakes. `Connection` routes STREAM_CONTROL to it and sends what it produces.

## Tests that must pass
Run from `android/` with `JAVA_HOME=/opt/homebrew/opt/openjdk@17` and `ANDROID_HOME=$HOME/Library/Android/sdk`:
- `./gradlew --no-daemon :app:testDebugUnitTest :app:assembleDebug :app:lintDebug`
- Unit tests: vector conformance incl. the two new vectors; `MicStreamer` with fakes: enable -> STREAM_CONFIG then frames with seq 0,1,2 and increasing timestamps; second enable ignored; disable stops frames and releases the source; re-enable sends a new STREAM_CONFIG and restarts seq at 0; a source that throws produces `mic error` state, not a crash; disconnect stops the mic. `ConnectionTest`: fake desktop sends STREAM_CONTROL enable and receives STREAM_CONFIG plus MicUp frames from a fake source.
- The APK must contain `libpocketperiph_opus.so` (or similar) for all three ABIs: check with `unzip -l app/build/outputs/apk/debug/app-debug.apk | grep '\.so'` and paste the output in your report.
- Do not run anything on a connected phone.
