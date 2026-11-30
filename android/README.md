## Pairing over Wi-Fi

Wi-Fi audio gets the strongest low-latency benefit with the screen on; screen-off sessions rely on the high-performance lock where supported. Both locks are released on disconnect, USB handoff, or service stop.

For Wi-Fi, put both devices on the same Wi-Fi network, run `pocketperiphd pair` on the desktop, then open the app. Under **Wi-Fi desktops**, tap **Pair** and enter the desktop’s six digits. Pairing saves the desktop key without interrupting an active session. Tap **Start** to connect. Subsequent connections use the pinned desktop key, not the code. **Forget** removes local trust even if the desktop is offline; remove the phone on the desktop separately. Discovery runs while the app is visible or the connection service is running.

While connected over Wi-Fi, the phone checks USB every two seconds with a TCP connection that sends no data. If USB accepts, the phone closes the probe, ends the Wi-Fi session with BYE, and starts a fresh USB handshake. If USB is busy or fails during handoff, the phone reconnects over Wi-Fi.

## Starting from adb

Start through the brief visible activity (no permission dialog). Enable **Docked mode → Start automatically** and unlock the phone if it has a secure lock screen:

```sh
adb shell input keyevent KEYCODE_WAKEUP
adb shell am start -n dev.pocketperiph/.StartActivity
adb shell am stopservice -n dev.pocketperiph/.ConnectionService
```

To watch connection state and ping messages, filter logcat by the `PocketPeriph` tag: `adb logcat -s PocketPeriph:I`.

`mic source=...` identifies the active recorder. Mode 2 requests `VOICE_COMMUNICATION` for platform AEC. Modes 0, 1 (default), and 3 share a recorder: they prefer `UNPROCESSED` when advertised, falling back to `VOICE_RECOGNITION` if unavailable. Switching to or from mode 2 reopens the recorder; skipped packets mark the capture gap without restarting the Opus stream. Use `pocketperiphd latency` for a one-shot timing breakdown; see `tools/latency/README.md` for endpoint definitions and USB/Wi-Fi procedures.

For microphone streaming, open the app normally once and grant microphone and notification access. Automatic launches do not request permissions. The desktop turns capture on and off; connecting alone does not start the mic. While streaming, the same log tag reports the RMS level in dBFS every five seconds (`-Infinity` means all-zero samples). If capture stays silenced, unlock the phone and tap **Tap to re-enable the microphone**. The service restarts and the desktop reconnects. See [Phone setup](../docs/SETUP-phone.md) for reboot and vendor settings.
