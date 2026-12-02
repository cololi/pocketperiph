# PocketPeriph

[![CI](https://github.com/cololi/pocketperiph/actions/workflows/ci.yml/badge.svg)](https://github.com/cololi/pocketperiph/actions/workflows/ci.yml)
[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)

Use an idle Android phone as a microphone and speaker for Windows, macOS and Linux, with echo cancellation on the phone.

> **Status:** in development (milestones M2–M5). Expect rough edges. See the [plan](docs/PLAN.md) and the known, deferred [security issues](docs/SECURITY-TODO.md) before relying on it.

## Features

- Phone microphone appears on the desktop as a virtual microphone; desktop audio plays out of the phone speaker.
- Echo cancellation runs on the phone (WebRTC Audio Processing 2.1), so calls over the phone speaker stay clean.
- Connects over USB (`adb reverse`) or Wi-Fi with pairing, encrypted transport and mDNS discovery.
- Docked mode: starts on boot or when the USB cable is plugged in, shows over the lock screen.
- Targets: ≤ 80 ms latency over USB, ≤ 120 ms over Wi-Fi.

## How it works

| Path | What |
| --- | --- |
| [`android/`](android) | Kotlin app (Android 10+): foreground service, audio capture/playback, AEC |
| [`desktop/`](desktop) | Rust daemon `pocketperiphd`: adb detection, connection handling, virtual audio devices |
| [`proto/`](proto) | Rust crate with the wire protocol (framing, control messages) and conformance vectors |
| [`secure/`](secure) | Rust crate for pairing and the encrypted Wi-Fi handshake |
| [`aec/`](aec) | Build scripts for the native echo canceller |
| [`tools/`](tools) | Latency and echo-return-loss measurement tools |
| [`packaging/`](packaging) | Linux, macOS and Windows packaging |

The wire format is specified in [docs/PROTOCOL.md](docs/PROTOCOL.md).

## Setup

1. [Phone](docs/SETUP-phone.md) (all desktops)
2. Desktop: [Linux (PipeWire)](docs/SETUP-linux.md) · [macOS (BlackHole)](docs/SETUP-macos.md) · [Windows (VB-CABLE)](docs/SETUP-windows.md)

## Building

Requirements: Rust stable, JDK 17, Android SDK (platform 35+, NDK 28.2), `adb`.

```bash
# Desktop daemon and protocol crates
cargo build --workspace
cargo test --workspace

# Android app
cd android && ./gradlew :app:assembleDebug

# Native echo canceller (needs network on first run)
aec/build-host.sh --test
```

Install the APK with `adb install -r -g android/app/build/outputs/apk/debug/app-debug.apk`.

## Documentation

- [Plan and milestones](docs/PLAN.md)
- [Protocol](docs/PROTOCOL.md)
- [Security notes](docs/SECURITY-TODO.md) · [Security policy](SECURITY.md)
- [Contributing](CONTRIBUTING.md)

## License

[Apache-2.0](LICENSE). Third-party components keep their own permissive licenses (for example WebRTC Audio Processing, BSD-3-Clause); see [secure/DEPENDENCIES.md](secure/DEPENDENCIES.md) and [aec/README.md](aec/README.md).
