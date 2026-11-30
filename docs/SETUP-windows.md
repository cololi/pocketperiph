# Windows setup (VB-CABLE)

Windows 10 or 11.

| Direction | How |
| --- | --- |
| Virtual microphone | The free **VB-CABLE** driver. PocketPeriph plays the phone's mic into **CABLE Input**, and apps record from **CABLE Output**. |
| Virtual speaker | No driver needed. PocketPeriph captures what plays on an output device (WASAPI loopback) and sends it to the phone. By default this is the system default output. |

Set up the phone first: [SETUP-phone.md](SETUP-phone.md).

## 1. Install the tools

1. **VB-CABLE:** download from <https://vb-audio.com/Cable/>, unzip, right-click `VBCABLE_Setup_x64.exe` → *Run as administrator* → *Install Driver*. Reboot.
2. **adb:** download the SDK Platform-Tools for Windows from <https://developer.android.com/tools/releases/platform-tools>, unzip (for example to `C:\platform-tools`), and add that folder to `PATH`. Or run `winget install Google.PlatformTools`.
3. **Rust:** install from <https://rustup.rs> with the MSVC toolchain. Visual Studio Build Tools are needed.

## 2. Build the daemon

```powershell
cargo build --release -p pocketperiphd
mkdir "$env:LOCALAPPDATA\PocketPeriph" -Force
copy target\release\pocketperiphd.exe "$env:LOCALAPPDATA\PocketPeriph\"
```

## 3. Run it

```powershell
& "$env:LOCALAPPDATA\PocketPeriph\pocketperiphd.exe" devices
& "$env:LOCALAPPDATA\PocketPeriph\pocketperiphd.exe"
```

With no options it plays the phone mic into *CABLE Input (VB-Audio Virtual Cable)* and sends the default output device's sound to the phone.

The first time, Windows Defender Firewall asks whether to allow `pocketperiphd` on private networks. Allow it, because Wi-Fi needs it.

## 4. Use it in apps

- **Microphone:** choose **CABLE Output (VB-Audio Virtual Cable)** as the input in Zoom (Settings → Audio → Microphone), Meet (Settings → Audio), Discord (Voice & Video → Input Device), or system-wide in Settings → System → Sound → Input.
- **Speaker:** whatever plays on the captured output device is sent to the phone.
  - To send only one app's audio, pick another output device for that app (Settings → System → Sound → Volume mixer → app → Output device) and capture that device: `--speaker-source "device:Speakers (Realtek(R) Audio)"`.
  - If you want the sound only on the phone, capture an output device you do not listen to, for example a disconnected headphone jack or a second VB-Audio cable. Whether the Windows volume slider of the captured device also changes the level sent to the phone depends on the device driver.

## 5. Start it automatically

`packaging/windows/install-task.ps1` registers a scheduled task that starts the daemon at logon, hidden, and restarts it if it exits. Run it once in a normal PowerShell, no admin needed:

```powershell
powershell -ExecutionPolicy Bypass -File packaging\windows\install-task.ps1
```

To remove it: `Unregister-ScheduledTask -TaskName PocketPeriph -Confirm:$false`. Logs go to `%LOCALAPPDATA%\PocketPeriph\pocketperiphd.log`.

## Options

| Option | Meaning |
| --- | --- |
| `--mic-sink device[:NAME]\|wav:PATH\|none` | Where phone mic audio goes. Default: `device`, which is CABLE Input. |
| `--speaker-source device[:NAME]\|tone:HZ\|wav:PATH\|none` | What the phone speaker plays. Default: `device`, which is a loopback of the default output. |
| `--no-wifi` / `--no-adb` | Turn off one transport. |
| `--adb PATH` | Path to `adb.exe` if it is not on `PATH`. |
| `pocketperiphd devices` | List audio devices. |
| `pocketperiphd pair`, `paired`, `unpair PHONE` | Wi-Fi pairing. |

## Note on the microphone

Windows does not tell an output device whether anyone is recording from the other side. The phone's mic therefore stays on while the daemon is connected, and is not switched on per call as it is on Linux.
