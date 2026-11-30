# 018: Wi-Fi audio robustness (low-latency Wi-Fi lock, adaptive jitter buffer)

## Why

Device test on 2026-11-30, Xiaomi 23076RA4BC on home Wi-Fi to a Mac running the desktop daemon:

- Over USB the mic stream is clean: 0 lost, 0 late, buffer 10–30 ms.
- Over Wi-Fi the PING round trip has a median of 5 ms but a p95 of 105 ms and a max of 146 ms. The jitter buffer, which has a fixed 40 ms target, then conceals about 12 % of frames:
  `mic stats recv=3998 lost=473 late=52 plc=473 buffer_ms=70 resync=52`.

These are bursty delays, the signature of Wi-Fi power save on the phone: the radio sleeps and frames arrive in clumps.

Acceptance criterion 5 requires an adaptive jitter buffer, Wi-Fi latency of 120 ms or less each way, and no dropouts in 30 minutes.

## What to build

### 1. Android: hold a low-latency Wi-Fi lock while a Wi-Fi session is active

- Use `WifiManager.createWifiLock(WIFI_MODE_FULL_LOW_LATENCY, "PocketPeriph:audio")`, which exists from API 29 (minSdk is 29).
- Acquire it when a session's transport becomes Wi-Fi.
- Release it when the session ends or switches to USB, and when the service stops.
- Make it reference-safe: `setReferenceCounted(false)`.
- Log `wifi lock=on` and `wifi lock=off`.
- No new permission should be needed (WAKE_LOCK is already declared). If one is needed, add only normal-protection permissions.
- Keep the logic in a small class with an injectable lock, so you can unit-test the acquire and release rules across transport changes (Wi-Fi to USB, USB to Wi-Fi, stop).

### 2. Desktop: adaptive jitter buffer in `desktop/src/mic.rs`

Replace the fixed `TARGET = 4` frames (40 ms) with an adaptive target.

- Estimate arrival jitter per packet: each packet's arrival time against the time its `seq` predicts, as in RFC 3550 interarrival jitter, or a windowed p95 of late arrival. Either is fine; document which you chose.
- Target = clamp(ceil(estimate + one frame), 2 frames, 12 frames), so 20–120 ms.
  - Grow it quickly: as soon as a late packet or an underrun is seen.
  - Shrink it slowly: by at most one frame per 2 s of stable delivery, by dropping or compressing one frame at a time, so latency falls back after a burst without audible jumps.
- USB stays near its current 20–40 ms.
- `CAP` stays at 120 ms. Overflow still trims to the current target.
- Keep everything that exists now: FEC, PLC and silence after 200 ms, resync after underrun, playout clock catch-up and skip, sequence wrap.
- Add `target_ms` to the `mic stats` log line.

### 3. Tests

- Unit tests that feed synthetic arrival patterns into the jitter buffer:
  - Steady 10 ms arrivals: the target stays at 20–40 ms and there are no concealments.
  - Bursts: every 300 ms, a 100 ms gap followed by a clump of 10 packets. After warm-up the target settles at 120 ms or less, and fewer than 1 % of frames are concealed.
  - After the bursts stop, the target returns to 40 ms or less within 30 s.
  - The existing tests still pass.
- Use a fake clock. No sleeps in unit tests.

## Constraints

- Do not change the wire protocol.
- Touch only:
  - `desktop/src/mic.rs` and its tests.
  - The Android connection, transport and service code needed for the Wi-Fi lock, its unit tests, and `android/README.md` (one line about the lock).
- Do not touch `desktop/src/lib.rs`. Another worker is changing it.
- Only add dependencies with permissive licenses (MIT, Apache-2.0 or BSD). No new dependency should be needed.

## Test commands

- `cargo fmt --all --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo test --workspace`
- From `android/`: `./gradlew --no-daemon :app:testDebugUnitTest :app:assembleDebug :app:lintDebug`
