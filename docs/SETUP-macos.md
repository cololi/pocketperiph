# macOS setup (BlackHole)

macOS 13 Ventura or newer. macOS has no built-in virtual audio devices, so PocketPeriph uses two free **BlackHole** drivers:

| Device | Used for |
| --- | --- |
| **BlackHole 2ch** | The virtual microphone. PocketPeriph plays the phone's mic into it, and apps record from it. |
| **BlackHole 16ch** | The virtual speaker. Apps play into it, and PocketPeriph captures it and sends it to the phone. |

Two separate devices are needed so the phone's mic and the computer's audio never loop into each other.

Set up the phone first: [SETUP-phone.md](SETUP-phone.md).

## 1. Install the tools

```bash
brew install android-platform-tools
brew install --cask blackhole-2ch blackhole-16ch
```

The BlackHole installers ask for your password and install audio drivers. You can also download them from <https://existential.audio/blackhole/>. Restart Core Audio or log out and back in if the devices do not appear: `sudo killall coreaudiod`.

Install Rust from <https://rustup.rs> if you do not have it.

## 2. Build the daemon

```bash
cargo build --release -p pocketperiphd
sudo install -m755 target/release/pocketperiphd /usr/local/bin/pocketperiphd
```

## 3. Run it

```bash
pocketperiphd devices   # should list BlackHole 2ch and BlackHole 16ch
pocketperiphd
```

With no options it plays the phone mic into *BlackHole 2ch* and sends whatever plays on *BlackHole 16ch* to the phone.

If a BlackHole device is missing, the daemon prints which one to install and carries on without that direction.

## 4. Use it in apps

- **Microphone:** choose **BlackHole 2ch** as the input in Zoom (Settings → Audio → Microphone), Meet (Settings → Audio), Discord (Voice & Video → Input Device), or system-wide in System Settings → Sound → Input.
- **Speaker:** choose **BlackHole 16ch** as the output in the app, or system-wide in System Settings → Sound → Output.

  To hear audio on the phone *and* the Mac, create a Multi-Output Device in Audio MIDI Setup that combines your speakers and BlackHole 16ch.

Other device names can be chosen explicitly:

```bash
pocketperiphd --mic-sink "device:BlackHole 2ch" --speaker-source "device:BlackHole 16ch"
```

## 5. Start it automatically

A launchd agent is in `packaging/macos/dev.pocketperiph.daemon.plist`:

```bash
cp packaging/macos/dev.pocketperiph.daemon.plist ~/Library/LaunchAgents/
launchctl load -w ~/Library/LaunchAgents/dev.pocketperiph.daemon.plist
tail -f /tmp/pocketperiphd.log    # logs
```

The plist expects the binary at `/usr/local/bin/pocketperiphd` and `adb` at `/opt/homebrew/bin/adb`. Edit the paths if yours differ.

On first use macOS may ask whether `pocketperiphd` may accept incoming network connections (for Wi-Fi). Allow it.

## Options

| Option | Meaning |
| --- | --- |
| `--mic-sink device[:NAME]\|wav:PATH\|none` | Where phone mic audio goes. Default: `device`, which is BlackHole 2ch. |
| `--speaker-source device[:NAME]\|tone:HZ\|wav:PATH\|none` | What the phone speaker plays. Default: `device`, which is BlackHole 16ch. |
| `--no-wifi` / `--no-adb` | Turn off one transport. |
| `--adb PATH` | Path to `adb` if it is not on `PATH`. |
| `pocketperiphd devices` | List audio devices. |
| `pocketperiphd pair`, `paired`, `unpair PHONE` | Wi-Fi pairing. |

## Note on the microphone

macOS does not tell an output device whether anyone is recording from the other side. The phone's mic therefore stays on while the daemon is connected, and is not switched on per call as it is on Linux.
