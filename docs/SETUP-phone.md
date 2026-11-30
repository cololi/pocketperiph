# Phone setup (all desktops)

PocketPeriph runs on Android 10 (API 29) or newer. Set up the phone once, then follow the page for your desktop:

- [Linux](SETUP-linux.md)
- [macOS](SETUP-macos.md)
- [Windows](SETUP-windows.md)

## 1. Install the app

Build the APK (`cd android && ./gradlew :app:assembleDebug`) or take it from a release. Then install it:

```bash
adb install -r -g android/app/build/outputs/apk/debug/app-debug.apk
```

`-g` grants the microphone and notification permissions at install time. If you install it any other way, open the app once and allow **Microphone** and **Notifications** when asked.

## 2. Let it run in the background

The app runs a foreground service with a "PocketPeriph" notification while it is connected. Android and some vendor skins stop background apps aggressively, so:

Open **Docked mode** in PocketPeriph. Leave **Start automatically** on for reboot and desktop USB starts. Choose **Allow display over other apps** for automatic launch after reboot, then **Battery: unrestricted**. On Xiaomi also tap **Xiaomi autostart** and allow PocketPeriph. Check these vendor settings if the system permission screens do not show them:

- **Battery:** Settings → Apps → PocketPeriph → Battery → **Unrestricted** (on some phones: "No restrictions" or "Don't optimise").
- **Xiaomi / HyperOS / MIUI:** enable **Autostart**, then tap **Display pop-up windows while running in the background** in Docked mode and allow that permission. It is separate from the Android overlay permission. If the button opens app details, look under **Other permissions**. If the automatic launch is blocked, tap the start notification. MIUI may reset the battery setting after an app update; check it if the connection stops.
- **Samsung:** Settings → Battery → Background usage limits: make sure PocketPeriph is not in "Sleeping apps" or "Deep sleeping apps".

## 3. Connect

You have two ways to connect. Both can be set up, and the phone switches between them automatically.

### USB (lowest latency)

1. Turn on Developer options (tap Settings → About phone → Build number 7 times), then turn on **USB debugging**.
2. Plug the phone into the computer and accept the "Allow USB debugging?" prompt. Tick "Always allow from this computer".
3. Make sure `adb` is installed on the computer (see your desktop page). The desktop daemon runs `adb reverse` by itself whenever the phone is plugged in.
4. With automatic start enabled, the daemon briefly wakes an idle phone to start the app and restores the screen if it was off. If it reports **phone locked**, unlock once to allow microphone access.

### Wi-Fi (no cable)

1. Put the phone and the computer on the same Wi-Fi network. Guest networks that isolate clients will not work.
2. On the computer, while the daemon is running: `pocketperiphd pair`. It prints a 6-digit code, valid for 2 minutes.
3. In the app, the desktop appears under **Wi-Fi desktops**. Tap **Pair** and enter the code.

You only pair once. After that the phone reconnects on its own, and all Wi-Fi traffic is encrypted. To remove trust, use **Forget** in the app and run `pocketperiphd unpair <phone>` on the computer (`pocketperiphd paired` lists phones).

While on Wi-Fi the phone keeps checking for USB. When you plug in the cable it moves to USB within about a second, and moves back to Wi-Fi when you unplug.

## 4. Start

Tap **Start** in the app. The status line shows `state=CONNECTED` and the transport (`usb` or `wifi`).

After reboot, PocketPeriph tries to start with overlay permission; otherwise tap **Tap to start PocketPeriph**. On a PIN-protected phone unlock once after reboot. Leave notifications enabled: if Android silences capture, tap **Tap to re-enable the microphone** to restart the service from a visible activity. To keep the app stopped while docked, turn off **Start automatically** before tapping **Stop**.

You can also start it without touching the phone:

```bash
adb shell input keyevent KEYCODE_WAKEUP
adb shell am start -n dev.pocketperiph/.StartActivity
```

## What the phone does

- **Mic:** the phone's microphone is only on while some application on the computer has the PocketPeriph microphone open. On Linux this is detected exactly. On macOS and Windows the mic stays on while the daemon is running, because the OS does not tell us whether anyone is listening.
- **Speaker:** audio sent to the PocketPeriph speaker device on the computer plays through the phone's speaker. It uses the **media** volume. Turn the phone's media volume up.
- **Echo cancellation:** the phone removes its own speaker sound from the mic signal (WebRTC AEC3). No setup is needed.

## Troubleshooting

- **The desktop never shows up under Wi-Fi desktops.** The computer and phone are on different networks, or the router blocks multicast (mDNS). Use USB, or check the router's "AP isolation" or "client isolation" setting.
- **Pairing fails with a timeout.** The computer's firewall blocks TCP port 47810. Allow `pocketperiphd` through the firewall.
- **Connected, but no sound from the phone speaker.** The phone's media volume is at 0.
- **The connection drops after a while with the screen off.** Recheck the battery settings in step 2.
- **To see what the app is doing:** `adb logcat -s PocketPeriph:I`
