# 003 desktop-daemon

## Goal
Create the desktop daemon `pocketperiphd` (crate in `desktop/`) for M0: detect phones over adb, set up `adb reverse`, accept the phone's connection, complete the handshake and keep it alive with pings. No audio and no tray icon yet.

## Files you may touch
- `desktop/**`
- `Cargo.lock`

## Interfaces you must honor
- `docs/PROTOCOL.md`. Use the `pocketperiph-proto` crate for all framing and messages; do not re-implement the protocol and do not change `proto/`.
- Permissive-license dependencies only. Suggested: `clap` (CLI), `log` + `env_logger` (logging). Keep it std threads + blocking sockets, or `tokio` if you prefer; justify it in your final message.
- Must build on Windows, macOS and Linux (no Unix-only APIs without a cfg fallback).

## Behavior
- CLI: `pocketperiphd [--port 47800] [--adb <path>] [--name <desktop name>] [--no-adb] [--exit-after-pongs N]`.
  - `--adb` default: `$ADB` env var, else `adb` on PATH.
  - `--name` default: the machine's hostname, truncated to 64 bytes on a UTF-8 boundary.
  - `--no-adb`: skip device detection (for tests and Wi-Fi later).
  - `--exit-after-pongs N`: exit with status 0 after N PONGs have been received on one connection (used by the lead's smoke test and your tests).
- Listen on `127.0.0.1:<port>` only.
- adb watcher: every 1 s run `adb devices`, parse it, and for each serial in state `device` that was not seen before (or reappeared), run `adb -s <serial> reverse tcp:<port> tcp:<port>`. Log failures and retry on the next tick. If adb is missing, log one warning and keep serving.
- Accept one phone at a time. A second connection gets HELLO_ACK status `Busy` and is closed.
- On HELLO: reply HELLO_ACK (`Ok` if proto_version == 1, else `VersionMismatch` and close). Then send PING every 1 s and answer the phone's PINGs with PONG. Log RTT per PONG. Close if no frame arrives for 5 s. On BYE, close. After a connection closes, go back to waiting.
- Per-channel send sequence numbers; `timestamp_us` from a monotonic clock (`Instant` since daemon start).
- Log lines (info level, via env_logger, default level info) the lead greps for:
  - `listening on 127.0.0.1:<port>`
  - `adb reverse ok serial=<serial>`
  - `phone connected name=<name>`
  - `pong rtt_ms=<float>`
  - `phone disconnected reason=<text>`
- Ctrl-C: send BYE (Shutdown) to a connected phone, then exit 0.

## Tests that must pass
Run from the repo root:
- `cargo test -p pocketperiphd`, including:
  - Unit tests for parsing `adb devices` output: empty list, `device`, `unauthorized`, `offline`, the "daemon not running; starting now" preamble lines, and CRLF line endings.
  - An integration test that starts the server on an ephemeral port with adb disabled, connects a fake phone written with `pocketperiph-proto`, completes the handshake, answers 3 PINGs, and checks the server reports 3 PONGs / exits when `exit_after_pongs = 3`. Expose a library entry point (`desktop/src/lib.rs`) so the test does not need to spawn the binary.
  - A test that a second simultaneous connection gets `Busy`.
- `cargo clippy -p pocketperiphd --all-targets -- -D warnings`
- `cargo fmt --check`
