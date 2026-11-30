# 009 android-speaker-aec

## Goal
Play PC audio on the phone (channel 2, SpeakerDown) and run echo cancellation on the mic with the played audio as the reference. Support AEC_MODE and send AEC_STATS.

## Files you may touch
- `android/**` except: `android/app/src/main/cpp/CMakeLists.txt`, `android/app/build.gradle.kts` (task 008 owns them), `EchoCanceller.kt` (lead), `WebRtcEchoCanceller.kt` (008).
- You may add Opus decoder JNI functions to `android/app/src/main/cpp/encoder.c` (same library; no CMake change needed). Class `dev.pocketperiph.audio.OpusDecoder` (create 48 kHz mono, decode(packet) -> 480 shorts, decodeFec(nextPacket), plc(), close).

## Interfaces you must honor
- `docs/PROTOCOL.md`: read the speaker paragraph, AEC_MODE (0x08) and AEC_STATS (0x09). Add `AecMode` and `AecStats` to the Kotlin `ControlMessage`; the vector test must pass with the new vectors in `proto/vectors.json` (`aec_mode_webrtc`, `aec_stats`, `aec_stats_unknown_erle`, `aec_stats_too_short`).
- `EchoCanceller.kt` as given. Take an `echoFactory: () -> EchoCanceller` in the service/connection setup, defaulting to `NoEchoCanceller`; the lead wires `WebRtcEchoCanceller` in when 008 merges. Do not reference `WebRtcEchoCanceller` directly.

## Behavior
- After HELLO_ACK ok, send `STREAM_CONTROL(channel=2, enable=1)`. Accept STREAM_CONFIG for channel 2 only if Opus/48000/1/10000 (else log `speaker error=unsupported config`). A new STREAM_CONFIG resets the speaker jitter buffer and decoder.
- Speaker jitter buffer: same rules as the desktop mic buffer (see `desktop/src/mic.rs` on main for the reference behaviour): seq-keyed, wrap-safe, 40 ms pre-roll, FEC then PLC then silence after 200 ms, resync when packets arrive late after an underrun, cap 120 ms. Write it as pure Kotlin with unit tests.
- Playback thread (`THREAD_PRIORITY_URGENT_AUDIO`): `AudioTrack` 48 kHz mono PCM16, `USAGE_MEDIA` + `CONTENT_TYPE_SPEECH`, `PERFORMANCE_MODE_LOW_LATENCY`, `MODE_STREAM`, buffer about 3 frames. Loop: take the next frame from the jitter buffer (or silence), call `echo.render(frame)`, then blocking `write` of exactly that frame. Blocking write paces the loop. Do NOT change `AudioManager` mode or routing.
- Mic path (existing MicStreamer): after each `read`, before Opus encode: mode 1 or 3 -> `echo.capture(frame, delayHintMs)`; mode 0 -> untouched; mode 2 -> untouched by WebRTC, with `android.media.audiofx.AcousticEchoCanceler` created on the AudioRecord session and enabled (log `aec error=platform unavailable` if `isAvailable()` is false). Switching modes while running must take effect within one frame and must not restart capture.
- `delayHintMs`: AudioTrack output latency (frames written minus frames presented, from `AudioTrack.getTimestamp`, converted to ms) + AudioRecord input buffering (from the capture timestamp vs read time) + 5 ms acoustic; clamp 10..500; recompute about once a second.
- AEC_STATS: about once a second while the mic is on: current mode, `erleCentiDb()` or `Short.MIN_VALUE`, `estimatedDelayMs()` or the hint.
- Logcat (tag `PocketPeriph`): `speaker state=ON|OFF`, every 5 s `speaker stats recv= lost= late= fec= plc= buffer_ms= resync=`, `aec mode=<n>`, every 5 s `aec erle_db=<x> delay_ms=<n>`.
- Speaker playback runs only while the connection is up; on disconnect stop and release the AudioTrack.

## Tests that must pass
From `android/` with `JAVA_HOME=/opt/homebrew/opt/openjdk@17` and `ANDROID_HOME=$HOME/Library/Android/sdk`:
- `./gradlew --no-daemon :app:testDebugUnitTest :app:assembleDebug :app:lintDebug`
- Unit tests: vectors incl. the new ones; speaker jitter buffer (same cases as the desktop: in-order, reorder, FEC, PLC, silence after 200 ms, wrap, cap, resync under 1 % slow producer); playback loop with fakes calls `render` with exactly the frames written, in order; AEC_MODE routing (0 skips capture processing, 1/3 call configure with the right flags, 2 enables platform AEC and skips WebRTC); AEC_STATS emitted about once a second with `Short.MIN_VALUE` when unknown; ConnectionTest: fake desktop gets STREAM_CONTROL(2, on) after the handshake, sends STREAM_CONFIG(2) + frames, and the fake output receives decoded frames (use a fake decoder in unit tests).
- Do not run anything on a connected phone.
