# 022: docked mode: microphone capture that survives a background start, screen off and reboot (criterion 8)

## Why

On a Xiaomi running Android 15 (HyperOS), if the app process has sat in the background for a while, `adb shell am start-foreground-service -n dev.pocketperiph/.ConnectionService` gives a **silenced** microphone:

- the log shows `mic warning=silenced`
- the level is -Infinity dBFS
- the desktop receives only a fraction of the frames

If MainActivity is opened first and the service is started right after, capture is perfect: 0 lost.

Android 14+ while-in-use rules grant microphone access to a microphone-type foreground service (FGS) only when it starts while the app is visible or exempt. Starting it from a cached background process is not exempt.

Criterion 8: works with the screen off on a charger, and starts after reboot.

## What to build

### A. Start trampoline (Android)

- Add `StartActivity`: a translucent, `excludeFromRecents`, no-history activity. It starts `ConnectionService` while it is visible and calls `finish()` within about 300 ms.
- Make it the documented way to start the service:
  - Keep `ConnectionService` exported with the DUMP permission for test tooling.
  - The desktop's adb auto-start uses the activity. Today's start is `adb shell am start-foreground-service`.
- The mic FGS type is still taken at service start (task 012).

### B. Desktop adb auto-start (`desktop/src/adb.rs`)

When the desktop sees an online device with no connected session, it must start the app through the trampoline.

1. Wake the screen: `input keyevent KEYCODE_WAKEUP`.
2. `am start -n dev.pocketperiph/.StartActivity`.
3. Return the screen to its previous state if it was off: `input keyevent KEYCODE_SLEEP` after the service is up.

Rate-limit this to once per 30 s per device, and never do it while a session is active. Log each step.

If the phone is locked with a secure lock screen, an activity cannot show. In that case:

- log `phone locked: unlock once to start PocketPeriph` (detect it with `dumpsys window | grep mDreamingLockscreen/isKeyguardShowing` or by the activity failing to resume);
- fall back to `start-foreground-service`.

### C. Recovery when the mic is silenced (Android)

If capture stays silenced (the existing detection) for more than 3 s:

1. Post a high-priority notification: "Tap to re-enable the microphone". Its content intent is `StartActivity`.
2. Send a control-channel log so the desktop can print it. There is no wire change, so log only on the phone and have the desktop read it through logcat in `latency.rs`/`adb.rs` if that is easy. Otherwise only the notification.

When the trampoline runs, the service restarts capture, so a fresh FGS microphone type is granted. Unit-test the decision logic.

### D. Start after reboot

- `BootReceiver` for `BOOT_COMPLETED` and `LOCKED_BOOT_COMPLETED`: start `StartActivity` if the app holds `SYSTEM_ALERT_WINDOW` (an exemption that allows a background activity start). Otherwise post the "Tap to start PocketPeriph" notification.
- MainActivity gets a "Docked mode" section with buttons. Each opens the system screen and shows its current state where it can be read:
  - **Allow display over other apps**: `ACTION_MANAGE_OVERLAY_PERMISSION`
  - **Battery: unrestricted**: `ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS`, with the matching permission in the manifest
  - **Xiaomi autostart**: `miui.intent.action.OP_AUTO_START` with fallbacks; only shown on Xiaomi devices
- A setting "Start automatically" (default on) controls both the boot start and the desktop-triggered start.

### E. Docs

Update `docs/SETUP-phone.md`, sections 2–4, with the docked-mode steps: overlay permission, battery unrestricted, Xiaomi autostart, and what happens on reboot. Update `android/README.md` with the new start command.

## Files you may edit

- `android/app/src/main/kotlin/**`, `android/app/src/main/AndroidManifest.xml`, `android/app/src/main/res/**`, `android/app/src/test/**`
- `desktop/src/adb.rs`, plus `desktop/src/lib.rs` only where adb auto-start is wired
- `docs/SETUP-phone.md`, `android/README.md`

Do not touch `cpp/`, `build.gradle.kts`, the protocol, CI, `secure/` or `desktop/src/measure/`.

## Tests

- From `android/`: `./gradlew --no-daemon :app:testDebugUnitTest :app:assembleDebug :app:lintDebug`
- `cargo fmt --all --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo test --workspace`: adb auto-start sequencing and rate limiting, using a fake adb script like the existing adb tests

No phone use.
