# PocketPeriph plan

Turn an idle Android phone into a microphone and speaker for Windows, macOS and Linux, with echo cancellation on the phone. Webcam (Iriun or Android's built-in USB webcam) and touchpad (Bluke) are out of scope.

## Layout

| Path | What | Owner |
| --- | --- | --- |
| `proto/` | Rust crate `pocketperiph-proto`: framing and control messages; `vectors.json` conformance vectors | Lead owns API and vectors; workers implement |
| `android/` | Kotlin app (minSdk 29): foreground service, Kotlin port of the protocol, later audio + AEC | Workers |
| `desktop/` | Rust daemon `pocketperiphd`: adb detection, `adb reverse`, connection handling; later virtual devices and tray | Workers |
| `aec/` | webrtc-audio-processing build for Android ABIs (M2) | Workers |
| `tools/latency/` | Latency and ERLE harness (M2) | Workers |
| `docs/` | PLAN.md (this file), PROTOCOL.md, SETUP-*.md | Lead |
| `tasks/` | One file per worker task | Lead |
| `.github/workflows/` | CI | Lead |

## Milestones

- **M0**: repo skeleton, PROTOCOL.md, CI green, empty app and daemon that connect over USB.
- **M1**: Linux end to end over USB: phone mic as a PipeWire virtual source in a real call app.
- **M2**: speaker path plus AEC on the phone; ERLE test passes criterion 3 (≥ 25 dB).
- **M3**: Wi-Fi with pairing, encryption, mDNS discovery and auto-connect.
- **M4**: Windows (VB-CABLE) and macOS (BlackHole) parity.
- **M5**: latency targets (USB ≤ 80 ms, Wi-Fi ≤ 120 ms), docked mode, setup docs.

## M0 tasks

| Task | Branch | Depends on | Status |
| --- | --- | --- | --- |
| 001 proto-rust | `task/001-proto-rust` | — | merged |
| 002 android-skeleton | `task/002-android-skeleton` | — | in progress |
| 003 desktop-daemon | `task/003-desktop-daemon` | 001 merged | in progress |
| CI workflow | lead | — | written, not yet run on GitHub |
| USB smoke test on a real phone | lead | 002, 003 | todo |

## Decisions log

- 2026-11-29: Desktop listens, phone dials. USB uses `adb reverse tcp:47800 tcp:47800`, so the phone always connects to `127.0.0.1:47800`. Keeps the phone side identical for USB; Wi-Fi direction is decided in M3.
- 2026-11-29: 16-byte fixed binary header (version, channel, length, seq, timestamp_us), max payload 4096. Control messages are a type byte plus fixed fields; unknown types and channels are skipped for forward compatibility.
- 2026-11-29: Kotlin keeps its own protocol implementation (no Rust via JNI for M0); both are held to `proto/vectors.json`.
- 2026-11-29: Workers do not commit. The lead reviews the working-tree diff in each worktree, commits it on the task branch, and squash-merges into `main`.
- 2026-11-29: Test phone: Xiaomi 23076RA4BC, Android 15 (API 35). Android build uses Homebrew openjdk@17 via `JAVA_HOME`; nothing installed system-wide.

## Log

(newest first)

- 2026-11-29: 001 merged. Reviewed full diff; all 12 vectors pass. Lead change: made enum `from_u8`/`to_u8` public (API addition) so callers need not re-map bytes.
