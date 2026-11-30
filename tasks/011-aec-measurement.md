# 011 aec-measurement

## Goal
Wire the WebRTC echo canceller into the app and build an automated on-device measurement of echo cancellation (acceptance criterion 3: ERLE >= 25 dB with the phone playing PC audio at normal volume, speech intelligible in double talk) plus the loop latency, so the lead can run one command against the real phone.

## Files you may touch
- Android: `android/app/src/main/kotlin/**`, `android/app/src/main/AndroidManifest.xml`, `android/app/src/test/**` (not `cpp/`, not `build.gradle.kts`, not `EchoCanceller.kt`/`WebRtcEchoCanceller.kt`).
- Desktop: `desktop/**` except `desktop/src/audio/mod.rs`; `tools/latency/**`; `Cargo.lock`.

## Part A: Android
1. Use `WebRtcEchoCanceller` as the default `echoFactory` (fall back to `NoEchoCanceller` and log `aec error=native unavailable: ...` if the library fails to load or create).
2. Test hook (adb shell only): an exported `BroadcastReceiver` `dev.pocketperiph.TestHookReceiver` guarded by `android:permission="android.permission.DUMP"`. Actions:
   - `dev.pocketperiph.action.SET_MEDIA_VOLUME` with int extra `level`: remember the current STREAM_MUSIC volume (only the first time), then `AudioManager.setStreamVolume(STREAM_MUSIC, level, 0)`. Log `test volume set=<n> previous=<m>`.
   - `dev.pocketperiph.action.RESTORE_MEDIA_VOLUME`: restore the remembered volume. Also restore automatically when the service stops.
   Background: on this Xiaomi, `cmd media_session volume --set` and volume keys with the screen off do not change the volume; the phone's media volume is 0, so the speaker is silent unless the test raises it.
3. Unit tests for the hook's remember/restore logic (pure Kotlin with a fake volume control) and for the echo factory fallback.

## Part B: Desktop measurement (`pocketperiphd measure-aec`)
A subcommand that runs the normal server (adb reverse etc.), waits for the phone, then runs a scripted session and prints a report (and `--json PATH`):
1. Set test volume via `adb -s <serial> shell am broadcast -a dev.pocketperiph.action.SET_MEDIA_VOLUME --ei level <N> -n dev.pocketperiph/.TestHookReceiver` (`--volume N`, default 8 of 15). Always restore at the end, including on error or Ctrl-C.
2. Far-end test signal sent on channel 2 (replace the normal speaker source during the measurement): speech-like signal, band-limited noise 200-4000 Hz with syllable-rate amplitude modulation (4 Hz) and 0.5 s pauses every ~2.5 s, at -12 dBFS. Deterministic (seeded).
3. Phases (durations configurable): noise floor (speaker silent, AEC mode 0, 5 s); then for each mode in `--modes 0,3,1,2` (default): send AEC_MODE, play the far-end signal 20 s, ignore the first 5 s (convergence), record the decoded mic stream. Mode 2 may be unavailable; report it.
4. Metrics per mode, computed on frames where the far-end signal is active (from the known sent signal, aligned by the measured delay):
   - `echo_dbfs`: mic power during far-end activity.
   - `erle_db = echo_dbfs(mode 0) - echo_dbfs(mode)`; if the mode's level is within 3 dB of the noise floor, report `>= X dB (noise-floor limited)` instead of a number.
   - phone-reported ERLE and delay (AEC_STATS averages).
5. Loop latency: cross-correlate the sent far-end signal with the mic recording in mode 0 (desktop send time -> phone speaker -> air -> phone mic -> desktop receive). Report ms and the correlation peak quality.
6. Double talk (`--double-talk`, default on): play a different deterministic near-end signal from the Mac speakers (spawn `afplay` on macOS / `paplay` on Linux with a generated temp WAV; `--near-end-volume`) in two segments for the final mode in the list (mode 1 by default): near-end only (phone speaker silent) and double talk (both). Report near-end preservation: project the double-talk mic segment onto the near-only mic segment (time-aligned by cross-correlation) per 100 ms block and report `near_attenuation_db = 10*log10(P(near-only)/P(projected component))` (pass < 6 dB) and residual echo in double talk.
7. Pass/fail summary for criterion 3: mode 1 ERLE >= 25 dB (or noise-floor limited at >= 25 dB) and near_attenuation < 6 dB.
8. `tools/latency/README.md`: how to run it, what each number means, and the caveats (room, volume, noise floor).

## Tests that must pass
- Android (from `android/`, `JAVA_HOME=/opt/homebrew/opt/openjdk@17`, `ANDROID_HOME=$HOME/Library/Android/sdk`): `./gradlew --no-daemon :app:testDebugUnitTest :app:assembleDebug :app:lintDebug`.
- Desktop: `cargo test -p pocketperiphd`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --check`. Unit tests with synthetic signals: delay estimation by cross-correlation (known 87 ms delay found within 2 ms), ERLE math with a known attenuation, noise-floor-limited reporting, projection-based near attenuation (known 3 dB loss reported within 0.5 dB), far-end activity gating. An integration test with a fake phone that echoes channel 2 back as the mic with a known delay and gain per AEC mode, checking the report numbers.
- Do not run anything on a connected phone; the lead runs the measurement.
