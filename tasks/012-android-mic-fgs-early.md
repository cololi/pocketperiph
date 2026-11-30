# 012 android-mic-fgs-early

## Goal
Make the phone mic work when the desktop enables it long after the service started (the normal case: the mic turns on only when a PC app opens the virtual microphone). Today `MicStreamer` promotes the foreground service to type `microphone` at enable time; on Android 14+ that is refused unless the app is in an eligible state at that moment. Lead's device test (Xiaomi, Android 15): enable 4 s after `am start-foreground-service` -> `mic error=fgs-type: Starting FGS with type microphone ... the app must be in the eligible state/exemptions to access the foreground only permission`. Enable 0.2 s after start worked (temporary exemption window).

## Files you may touch
- `android/**` except `android/app/build.gradle.kts`, `android/app/src/main/cpp/**`, `EchoCanceller.kt`, `WebRtcEchoCanceller.kt`.

## Required changes
1. `ConnectionService.onStartCommand`: if RECORD_AUDIO is granted, call `startForeground` with `CONNECTED_DEVICE or MICROPHONE` right away (the start request is the eligible moment: activity launch, adb shell start, or later the boot/USB triggers in M5). If that throws, log `fgs error=<message>` and fall back to `CONNECTED_DEVICE` only. Log `fgs types=<names>` with what was granted.
2. Keep that type for the service's lifetime. Remove the promote/demote calls from `MicStreamer`: STREAM_CONTROL only starts and stops `AudioRecord` (the system privacy indicator follows actual recording, not the FGS type).
3. If the mic is enabled while the service does not hold the microphone type (permission was missing at start, or the fallback happened): try once to upgrade the type; if refused, log `mic error=fgs-type: ...` as today and stay connected.
4. When RECORD_AUDIO is granted later from MainActivity's permission result, re-issue `startForeground` with the microphone type (the activity is in the foreground, so it is eligible).

## Tests that must pass
From `android/` with `JAVA_HOME=/opt/homebrew/opt/openjdk@17` and `ANDROID_HOME=$HOME/Library/Android/sdk`:
- `./gradlew --no-daemon :app:testDebugUnitTest :app:assembleDebug :app:lintDebug`
- Unit tests (pure Kotlin, with a fake foreground controller): MicStreamer never changes FGS types on enable/disable; service start requests mic type only when permission is granted; fallback path logs and continues; late upgrade attempted once.
- Do not run anything on a connected phone; the lead tests on device.
