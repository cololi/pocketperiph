# 002 android-skeleton

## Goal
Create the Android app: a Gradle project in `android/`, a Kotlin port of the wire protocol, and a foreground service that connects to the desktop daemon over `adb reverse`, completes the handshake and answers pings. No audio yet.

## Files you may touch
- `android/**` only (create the whole Gradle project there, including the Gradle wrapper: `gradlew`, `gradlew.bat`, `gradle/wrapper/*`).

## Interfaces you must honor
- `docs/PROTOCOL.md` byte for byte. Read `proto/vectors.json` from tests; do not copy it.
- Application id and package: `dev.pocketperiph`. App name: "PocketPeriph".
- `minSdk 29`, `compileSdk 35`, `targetSdk 35`, JVM target 17. Kotlin, no Java sources. Use the Gradle version from a cached distribution (9.4.1, 9.5.0 or 9.7.1) and an Android Gradle Plugin version compatible with it. Version catalog in `android/gradle/libs.versions.toml`.
- Logcat tag `PocketPeriph`. The lead's smoke test greps for these exact lines (other lines are fine):
  - `state=CONNECTING`
  - `state=CONNECTED peer=<desktop name>` after a HELLO_ACK with status ok
  - `ping nonce=<n>` for each PING answered
  - `state=DISCONNECTED reason=<text>`

## Structure
- `dev.pocketperiph.proto`: `Frame`, `FrameDecoder` (streaming), `ControlMessage` (sealed class with Hello, HelloAck, Ping, Pong, Bye, StreamConfig, Unknown), and enums with an unknown fallback. Same rules as the Rust crate: header errors as soon as 16 bytes are present, unknown types/channels skipped, trailing bytes ignored, too-short known messages and bad UTF-8 are errors, names at most 64 UTF-8 bytes. Use unsigned handling carefully (seq is u32, timestamps and nonces are u64).
- `dev.pocketperiph.link.Connection`: pure Kotlin (no Android imports) so it is unit-testable. Given a host and port it connects, sends HELLO (role phone, name = device model passed in), waits for HELLO_ACK (5 s timeout), answers PING with PONG (echo the PING frame's timestamp), sends its own PING about every 1 s, treats 5 s without any frame as dead, sends BYE on stop. Exposes state as a `StateFlow`. Reconnects every 1 s after a failure until stopped. Use coroutines on `Dispatchers.IO` and blocking sockets, or plain threads; your choice.
- `dev.pocketperiph.ConnectionService`: foreground service, `foregroundServiceType="connectedDevice"` with permissions `FOREGROUND_SERVICE`, `FOREGROUND_SERVICE_CONNECTED_DEVICE`, `CHANGE_NETWORK_STATE`, `INTERNET`, `POST_NOTIFICATIONS`. Runs `Connection` against `127.0.0.1:47800`. Ongoing notification showing the state. Stops cleanly.
- `dev.pocketperiph.MainActivity`: status text plus Start / Stop buttons. Requests POST_NOTIFICATIONS on API 33+ but works if denied. If launched with the boolean extra `autostart=true`, starts the service immediately (the lead's smoke test runs `adb shell am start -n dev.pocketperiph/.MainActivity --ez autostart true`).
- No Jetpack Compose required; plain Views are fine. Keep dependencies minimal (AndroidX core/appcompat, kotlinx-coroutines; a JSON library for tests only).

## Tests that must pass
Run from `android/` with `JAVA_HOME=/opt/homebrew/opt/openjdk@17` and `ANDROID_HOME=$HOME/Library/Android/sdk`:
- `./gradlew --no-daemon :app:testDebugUnitTest :app:assembleDebug :app:lintDebug`
- Unit tests must include:
  - Vector conformance: load `proto/vectors.json` (resolve relative to the Gradle root project, e.g. pass the path in via a system property from `build.gradle.kts`) and apply the same checks as the Rust crate: decoded fields, byte-exact re-encode except the Unknown vector, named errors for invalid vectors.
  - FrameDecoder split delivery (1 byte at a time) and several frames in one read.
  - `Connection` against an in-test fake desktop `ServerSocket`: handshake reaches CONNECTED with the right peer name; a PING from the fake server gets a PONG with the same nonce and echoed timestamp; closing the server leads to DISCONNECTED and then a reconnect when the server comes back.
- Do not run anything on a connected phone; the lead does the device test.
