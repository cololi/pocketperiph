# 004 android-headless-start

## Goal
Starting the connection service must not depend on MainActivity being created or on top. Found in the lead's smoke test on a Xiaomi (MIUI, Android 15): the POST_NOTIFICATIONS dialog (`com.lbe.security.miui/...GrantPermissionsActivity`, a separate process) stays on top of our task after `am force-stop dev.pocketperiph`, so `am start -n dev.pocketperiph/.MainActivity --ez autostart true` is "delivered to currently running top-most instance" and MainActivity never runs; the service never starts. This also matters for docked use later (screen off, criterion 8).

## Files you may touch
- `android/**` only.

## Required changes
1. Shell-only headless start: make `ConnectionService` startable from adb shell without any activity: `android:exported="true"` with `android:permission="android.permission.DUMP"` (held by the adb shell, not grantable to normal apps). The lead's smoke test will use:
   - start: `adb shell am start-foreground-service -n dev.pocketperiph/.ConnectionService`
   - stop: `adb shell am stopservice -n dev.pocketperiph/.ConnectionService`
   The service must call startForeground promptly in onStartCommand (it already should) and must handle repeated start commands without creating a second Connection.
2. MainActivity: when launched with `autostart=true`, do not request POST_NOTIFICATIONS (a scripted launch must never leave a dialog behind). Keep requesting it on a normal launcher start.
3. Keep the existing `autostart` extra working as before (singleTop + onNewIntent).
4. Add a short `android/README.md` section "Starting from adb" listing the commands above and the logcat tag.

## Interfaces you must honor
- Same logcat lines as task 002 (`state=CONNECTING`, `state=CONNECTED peer=<name>`, `ping nonce=<n>`, `state=DISCONNECTED reason=<text>`).
- No new dependencies.

## Tests that must pass
Run from `android/` with `JAVA_HOME=/opt/homebrew/opt/openjdk@17` and `ANDROID_HOME=$HOME/Library/Android/sdk`:
- `./gradlew --no-daemon :app:testDebugUnitTest :app:assembleDebug :app:lintDebug` (lint must not report new errors; an "exported service" lint warning is acceptable only if the DUMP permission is set).
- If you add logic for "already running" in the service, cover it with a unit test where practical (pure Kotlin), otherwise explain in your report.
- Do not run anything on a connected phone; the lead does the device test.
