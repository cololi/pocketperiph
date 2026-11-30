## Starting from adb

Start or stop the connection service without opening an activity or showing a notification permission dialog:

```sh
adb shell am start-foreground-service -n dev.pocketperiph/.ConnectionService
adb shell am stopservice -n dev.pocketperiph/.ConnectionService
```

To watch connection state and ping messages, filter logcat by the `PocketPeriph` tag: `adb logcat -s PocketPeriph:I`.
