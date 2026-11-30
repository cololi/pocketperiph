## Starting from adb

Start or stop the connection service without opening an activity or showing a notification permission dialog:

```sh
adb shell am start-foreground-service -n dev.pocketperiph/.ConnectionService
adb shell am stopservice -n dev.pocketperiph/.ConnectionService
```

To watch connection state and ping messages, filter logcat by the `PocketPeriph` tag: `adb logcat -s PocketPeriph:I`.

For microphone streaming, open the app normally once and grant microphone access. Headless and autostart launches do not request permissions. The desktop turns capture on and off; connecting alone does not start the mic. While streaming, the same log tag reports the RMS level in dBFS every five seconds (`-Infinity` means all-zero samples). If promotion to the microphone foreground-service type is rejected, bring the app into view and ask the desktop to enable capture again. The link stays connected after mic errors.
