# 008 aec-native

## Goal
Build WebRTC's audio processing module (AEC3, noise suppression, AGC2) for Android and expose it as `dev.pocketperiph.audio.WebRtcEchoCanceller : EchoCanceller`. Prove offline, on the host, that AEC3 reaches ERLE >= 25 dB on a synthetic echo.

## Files you may touch
- `aec/**` (build scripts, host test, README)
- `android/app/src/main/cpp/**` (you own `CMakeLists.txt`; keep `encoder.c` building — task 009 adds Opus decoder functions inside `encoder.c`, so do not restructure that file)
- `android/app/build.gradle.kts`: only what is needed to build/import the AEC libraries (a Gradle task that runs the AEC build script before `externalNativeBuild`, CMake arguments)
- `android/app/src/main/kotlin/dev/pocketperiph/audio/WebRtcEchoCanceller.kt` (new)
- `android/app/src/main/assets/licenses/**` (add webrtc-audio-processing and abseil license texts)
- `.gitignore` entries for build outputs under `aec/`

## Interfaces you must honor
- `android/app/src/main/kotlin/dev/pocketperiph/audio/EchoCanceller.kt` (lead-owned; read its contract: 480-sample frames, render and capture on different threads, never block > ~1 ms).
- Source: freedesktop `webrtc-audio-processing` 2.x (BSD-3-Clause; abseil-cpp Apache-2.0 via its meson wrap). Pin the tarball URL and SHA-256. Permissive licenses only.

## Build
- `aec/build-android.sh`: creates a local Python venv under `aec/.venv` with meson and ninja (no system installs), downloads and verifies the pinned source, writes meson cross files from the NDK (`$ANDROID_HOME/ndk/28.2.13676358`, API 29) and builds static libraries for arm64-v8a, armeabi-v7a and x86_64 into `aec/out/android/<abi>/{lib,include}`. Idempotent: skips ABIs already built for the same source hash. Build with `-Wl,-z,max-page-size=16384` compatible flags.
- `aec/build-host.sh`: same source built for the host (macOS arm64 locally, Linux x86_64 in CI) into `aec/out/host/`, plus the host test below.
- `android/app/src/main/cpp/CMakeLists.txt`: link the static AEC libs into the existing JNI shared library (or a second one, `libpocketperiph_aec.so`); C++17, `-fvisibility=hidden`, static libc++ or `c++_shared` packaged correctly.
- Gradle: running `./gradlew :app:assembleDebug` from a clean checkout must build everything (it may call `aec/build-android.sh`).

## JNI wrapper
- `aec_jni.cpp`: create `webrtc::AudioProcessing` via `AudioProcessingBuilder` with config: high-pass filter on; echo canceller enabled, `mobile_mode = false` (AEC3, not AECM); noise suppression level high; gain_controller2 enabled with adaptive digital; 48 kHz mono `StreamConfig` for both directions. `render` -> `ProcessReverseStream`, `capture` -> `set_stream_delay_ms(delayHint)` then `ProcessStream` in place. `configure(ns, agc)` -> `ApplyConfig`. Stats from `GetStatistics()`: `echo_return_loss_enhancement` (dB -> centi-dB, null if absent), `delay_ms`.
- `WebRtcEchoCanceller` (Kotlin) loads the library, owns the native handle, is safe to call `render` and `capture` concurrently, and makes `close()` safe against concurrent calls (no use-after-free).

## Host test (`aec/test/erle_test.cc`, run by `aec/build-host.sh --test`)
- Far end: 30 s of speech-like signal (e.g. pink-noise bursts with pauses, or band-limited noise modulated at syllable rate), 48 kHz.
- Near end = far end convolved with a synthetic room impulse response (exponential decay, RT60 about 200 ms) delayed by 60 ms, at about -6 dB, plus -60 dBFS white noise. Optionally a second run with near-end speech overlapping (double talk).
- Feed 10 ms frames through APM (AEC only, NS/AGC off for the measurement), compute ERLE over the last 20 s as 10*log10(P(near_end_echo_in) / P(output)) on single-talk segments. Must print ERLE and pass at >= 25 dB. In the double-talk run, print the near-end speech attenuation (output vs clean near-end speech) and require it under 6 dB.

## Tests that must pass
- `aec/build-host.sh --test` on this Mac: prints ERLE >= 25 dB and passes.
- From `android/` (with `JAVA_HOME=/opt/homebrew/opt/openjdk@17`, `ANDROID_HOME=$HOME/Library/Android/sdk`): `./gradlew --no-daemon :app:testDebugUnitTest :app:assembleDebug :app:lintDebug`, then `unzip -l app/build/outputs/apk/debug/app-debug.apk | grep '\.so'` showing the AEC code for all three ABIs (paste it).
- Report the source version, SHA-256, licenses and APK size change.
- Do not run anything on a connected phone.
