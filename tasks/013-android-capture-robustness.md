# 013 android-capture-robustness

## Goal
Two problems found in the lead's device test (Xiaomi, Android 15, service started with `am start-foreground-service`, desktop enabled mic and speaker right after connect):

1. The mic was silenced for the whole session. audioserver logged `App op 27 missing, silencing record ...` and `dumpsys audio` shows `rec update ... src:VOICE_COMMUNICATION silenced pack:dev.pocketperiph`. AudioRecord started about 130 ms after `startForeground(... MICROPHONE)`, before the process's foreground-microphone capability was applied; the silencing is not re-evaluated, so every frame is exact zero (`mic level dbfs=-Infinity`). When the mic started 10 s after the service it was fine.
2. The speaker jitter buffer sat at 100 ms (target 40 ms) after a startup burst (`speaker stats ... buffer_ms=100 resync=1`): playback started after packets had accumulated and nothing trims the backlog. That adds 60 ms latency and moves the echo path.

## Files you may touch
- `android/**` except `android/app/build.gradle.kts`, `android/app/src/main/cpp/**`, `EchoCanceller.kt`, `WebRtcEchoCanceller.kt`.

## Required changes
1. Silenced-capture detection and recovery in `AndroidPcmSource`/`MicStreamer`: after `startRecording`, and then about once a second while capturing, check `record.activeRecordingConfiguration?.isClientSilenced` (API 29+). If silenced: log `mic warning=silenced`, stop and release the AudioRecord, wait (250 ms, then 500 ms, 1 s, max 2 s), create a new one and continue (same encoder, seq continues, STREAM_CONFIG not resent). Also treat 100 consecutive all-zero frames (1 s) as silenced if the API reports nothing. Log `mic recovered after <n> retries` when a non-silenced capture is running.
2. Do not start AudioRecord sooner than 500 ms after the service's `startForeground` with the microphone type (wait the remainder if the enable arrives earlier).
3. Speaker latency trim in `SpeakerJitter`: while playing, if the buffered depth stays above target + 20 ms (60 ms) for 1 s, drop the oldest packets down to the target (40 ms) and count them as `trimmed=<n>` in the stats line. Never trim while in PLC/silence.
4. Unit tests: fake PcmSource that reports silenced for the first N checks -> recovery with backoff, seq continuity, log lines; all-zero fallback; 500 ms start guard with a fake clock; SpeakerJitter trimming after a 100 ms burst (depth returns to 40 ms within about 1 s; no trim on short spikes under 1 s).

## Tests that must pass
From `android/` with `JAVA_HOME=/opt/homebrew/opt/openjdk@17` and `ANDROID_HOME=$HOME/Library/Android/sdk`:
- `./gradlew --no-daemon :app:testDebugUnitTest :app:assembleDebug :app:lintDebug`
- Do not run anything on a connected phone; the lead tests on device.
