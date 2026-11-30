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
| 002 android-skeleton | `task/002-android-skeleton` | — | merged |
| 003 desktop-daemon | `task/003-desktop-daemon` | 001 merged | merged |
| CI workflow | lead | — | green (run 46380734705) |
| USB smoke test on a real phone | lead | 002, 003, 004 | passed |
| 004 android-headless-start | `task/004-android-headless-start` | — | merged |

## M1 tasks

| Task | Branch | Depends on | Status |
| --- | --- | --- | --- |
| STREAM_CONTROL in protocol, MicSink interface | lead | — | done |
| 005 android-mic | `task/005-android-mic` | — | merged |
| 006 desktop-mic-pipeline | `task/006-desktop-mic-pipeline` | — | merged |
| 007 desktop-pipewire-source | `task/007-desktop-pipewire-source` | — | merged |
| 012 android-mic-fgs-early | `task/012-android-mic-fgs-early` | — | merged |
| CI: libpipewire on Linux runner + container test job | lead | 007 | done |
| Real phone -> PipeWire source in a Linux container (OrbStack) | lead | 005-007, 012 | passed |
| Real call app on a Linux desktop | owner | all | todo (needs a Linux machine) |

## M2 tasks

| Task | Branch | Depends on | Status |
| --- | --- | --- | --- |
| AEC_MODE / AEC_STATS protocol, SpeakerSource + EchoCanceller interfaces | lead | — | done |
| 008 aec-native (WebRTC APM for Android + host ERLE test) | `task/008-aec-native` | — | in progress |
| 009 android-speaker-aec | `task/009-android-speaker-aec` | — | merged |
| 010 desktop-speaker (PipeWire sink + test sources, sender) | `task/010-desktop-speaker` | 007 merged | done |
| 011 ERLE harness in tools/latency + on-device measurement | `task/011-erle-harness` | 008-010 | todo |

## M3 tasks

| Task | Branch | Depends on | Status |
| --- | --- | --- | --- |
| Wi-Fi transport spec (PROTOCOL.md) | lead | — | done |
| 014 secure crate + desktop Wi-Fi/mDNS/pairing + Android JNI build | `task/014-secure-wifi-desktop` | — | done (S1-S7 deferred) |
| 015 android Wi-Fi: NSD discovery, pairing UI, USB/Wi-Fi switching | `task/015-android-wifi` | 014 | merged; device test pending |
| 018 Wi-Fi audio: low-latency Wi-Fi lock, adaptive jitter buffer | `task/018-wifi-audio-jitter` | 015 | done |
| 019 macOS + Windows device backends (cpal: BlackHole, VB-CABLE, WASAPI loopback) | `task/019-desktop-device-backends` | — | merged; BlackHole/VB-CABLE untested on real virtual devices |
| 020 capture source per AEC mode, latency breakdown + reduction | `task/020-capture-source-and-latency` | 011 | done |
| 021 mode-1 AGC must not amplify residual echo; measure-aec --near-end-device | `task/021-aec-mode1-agc` | 020 | done |
| 022 docked mode: start trampoline, silenced-mic recovery, boot start | `task/022-docked-mode` | 020 | merged; device test pending (needs screen) |
| 017 desktop Wi-Fi security hardening (S1-S7 in SECURITY-TODO.md) | `task/017-wifi-hardening` | 014 | deferred by owner |

## Risks

- Known, deferred security issues in the desktop Wi-Fi transport and control channel: see `docs/SECURITY-TODO.md` (S1-S7). PROTOCOL.md describes the hardened behaviour; the code does not implement it until task 017.
- Android 14+ "while-in-use" rules: a microphone foreground service started from the background (adb shell, boot) may be refused or get silenced audio. M1 phone test checks this on the Xiaomi; the answer shapes docked mode (criterion 8, M5).
- Clock drift between phone and PC audio clocks: M1 only drops/inserts at the sink ring buffer; proper drift resampling is M5.

## Decisions log

- 2026-11-29: Desktop listens, phone dials. USB uses `adb reverse tcp:47800 tcp:47800`, so the phone always connects to `127.0.0.1:47800`. Keeps the phone side identical for USB; Wi-Fi direction is decided in M3.
- 2026-11-29: 16-byte fixed binary header (version, channel, length, seq, timestamp_us), max payload 4096. Control messages are a type byte plus fixed fields; unknown types and channels are skipped for forward compatibility.
- 2026-11-29: Kotlin keeps its own protocol implementation (no Rust via JNI for M0); both are held to `proto/vectors.json`.
- 2026-11-29: Workers do not commit. The lead reviews the working-tree diff in each worktree, commits it on the task branch, and squash-merges into `main`.
- 2026-11-29: Test phone: Xiaomi 23076RA4BC, Android 15 (API 35). Android build uses Homebrew openjdk@17 via `JAVA_HOME`; nothing installed system-wide.

- 2026-11-30: Protocol v1 gains STREAM_CONTROL (0x07): audio channels start off; the audio receiver enables/disables them. Desktop disables the mic when no app reads the virtual mic, so the phone mic is not hot all the time. `seq` restarts at 0 after each STREAM_CONFIG.
- 2026-11-30: Opus on the phone via libopus 1.5.2 built with the NDK (not MediaCodec), so 10 ms frames, FEC and settings are under our control; the same JNI library will host WebRTC AEC in M2.
- 2026-11-30: Desktop mic pipeline is push-based: a 10 ms playout clock writes one frame per tick into a MicSink; pulled backends (PipeWire) keep a 100 ms ring. Jitter target 40 ms, cap 120 ms, FEC then PLC then silence.
- 2026-11-30: Linux tested on the Mac in an OrbStack container running PipeWire; the phone reaches it through `adb reverse` on the Mac plus a published port.

- 2026-11-30: M2 echo cancellation: WebRTC APM (AEC3 + NS + AGC2) on the phone, reference = exact PCM handed to AudioTrack (so network jitter is outside the loop). AEC_MODE lets the desktop switch off / WebRTC / platform / AEC-only for measurement; AEC_STATS reports ERLE and delay. Speaker plays with USAGE_MEDIA and never changes the phone's audio mode or routing.
- 2026-11-30: Owner gave standing autonomy until the app is complete ("don't ask me anything; you can do anything"). Milestone reports continue.

- 2026-11-30: Wi-Fi security: SPAKE2 on the 6-digit code (one guess per attempt, no offline brute force) feeding Noise XXpsk3 for pairing; Noise IK for reconnects. One Rust crate (`secure/`) on both sides, Android via JNI, so there is a single implementation of the crypto. USB stays plaintext (adb is already authenticated).
- 2026-11-30: Subagent review capacity hit a weekly usage limit; reviews continue with Codex where needed.

## Log

(newest first)

- 2026-12-01: CI fully green on main after 022 (Rust ubuntu/macOS/windows, PipeWire container, AEC host gates, Android). Windows Rust job passes again: the single audio-thread fix for cpal/WASAPI resolved the access-violation crash.
- 2026-12-01: M2 criterion 3 PASS on device (USB, Mac, phone volume 13, near end through Mac mini Speakers): mode-1 ERLE >= 53.0 dB (noise-floor limited), double-talk near attenuation 5.87 dB (< 6) at near SNR 28.5 dB, acoustic loop 116 ms. Mode 3 >= 37.8 dB, vendor mode 2 17.2 dB. Fix: mode 1 uses fixed 0 dB AGC2 gain + limiter (adaptive gain had amplified residual echo to 10.6 dB ERLE). Host gate added: mode-1 nonlinear loud echo 37.05 dB. Test hook: explicit RESTORE always restores (HyperOS lowered 13 -> 7 during a run), FORGET action. Owner asleep: audible/screen-waking device tests paused.
- 2026-11-30: macOS end-to-end with BlackHole (USB): phone mic -> BlackHole 2ch recorded by ffmpeg (as a call app would), 0 lost; BlackHole 16ch -> phone speaker, 0 silent frames. Requires the app to be foregrounded when the mic FGS starts (background start -> Android silences capture): docked-mode work.
- 2026-11-30: Task 020 on device (USB): one-way mic 50.4 ms, speaker 44.8 ms (criterion 5 USB <= 80 ms met), acoustic loop 114-118 ms; AudioTrack 576 frames after 2 start-up underruns. measure-aec (phone volume 13): mode 3 (AEC3 only) ERLE >= 37.7 dB (noise-floor limited), mode 1 (AEC3+NS+AGC2) 10.6 dB because AGC2 amplifies residual echo, mode 2 (vendor) 19.6 dB. Double talk not evaluated (near-end SNR 8.5 dB; Mac headphone-jack output too quiet at the phone). -> task 021 (AGC tuning, near-end device option).
- 2026-11-30: Latency root cause (dumpsys media.audio_flinger on the Xiaomi + code audit): our AudioTrack is on the FAST path but its buffer is 3844 frames (80 ms) and kept full by WRITE_BLOCKING -> 101 ms output latency; capture (VOICE_COMMUNICATION, VOIP_TX) 10 ms. Phone loop ~110-125 ms, matching the WebRTC delay. The 530 ms measure-aec figure was most likely a spurious correlation peak (vendor AEC removed the mode-0 echo). Estimated one-way: speaker ~170-180 ms (over budget: AudioTrack 80+20, phone jitter 60-70), mic ~65-80 ms. Fix in task 020: AudioTrack ~2 bursts, lower USB jitter target, unprocessed capture for modes 0/1/3.
- 2026-11-30: 10 min Wi-Fi soak (screen off, latest main): mic 61056 frames 0 lost, speaker 0 dropped on desktop / 8 lost on phone, RTT max 27.9 ms; Mac->phone ping 3000/3000, max 147 ms, no stall. The ~2 s stalls of the 30 min run did not recur (not conclusive).
- 2026-11-30: First measure-aec on device (USB, Mac): mode-0 echo found ~530 ms after send, correlation 0.17-0.22; capture always VOICE_COMMUNICATION (vendor AEC/NS even in mode 0, WebRTC stacked on vendor AEC in modes 1/3). Loop latency far above the criterion-5 budget -> task 020.
- 2026-11-30: Owner: pause Windows and Linux testing, make macOS pass first. CI keeps running the Windows Rust job and the Linux PipeWire container job but they are non-blocking. Windows: cpal WASAPI crash (COM enumerator bound to the first thread) fixed in code by running all cpal calls on one audio thread; verification on Windows CI parked on branch diag/windows-audio.
- 2026-11-30: 30 min Wi-Fi soak (screen off, 018 round-1 build): connection never dropped, 180480 frames, RTT median 7.1 / p95 10.1 / p99 18.2 ms, but two ~2 s network stalls (RTT 2.1 s and 2.7 s) cost 560 frames (0.31%). Mac is wired (en0 Ethernet), so the stall is on the phone/Wi-Fi side; under investigation.
- 2026-11-30: M3 device test (Xiaomi on home Wi-Fi, desktop daemon on the Mac). Pairing with the 6-digit code works after fixing mDNS (desktop advertised loopback/link-local/OrbStack bridge addresses; phone picked an unreachable one). Wi-Fi auto-connect after service start 1.24-1.40 s (3 runs). Wi-Fi off 5 s then on: reconnected 4.55 s after enabling (Wi-Fi association included; 0.8 s from rediscovery). Wi-Fi -> USB (adb reverse appears) 0.65 s, mic gap ~110 ms. USB unplug (adb reconnect) -> Wi-Fi 1.50 s. Wi-Fi quality: RTT median 5 ms, p95 105 ms, max 146 ms; fixed 40 ms jitter buffer conceals ~12 % of mic frames -> task 018. USB mic: 0 lost.
- 2026-11-30: Owner asked to stop the 014 security fix round and record the issues for later. Worker stopped (no partial changes kept); issues S1-S7 recorded in `docs/SECURITY-TODO.md`; 014 merges as reviewed.
- 2026-11-30: M1 done (except a real call app, which needs a Linux desktop). Phone (screen off, service started from adb) -> USB -> daemon in a Linux container -> "PocketPeriph Microphone" PipeWire source -> `pw-record`: mic enabled 10 s after service start when the recorder opened the source, real room audio -34 to -40 dBFS, 494 packets, 0 lost, 0 late, jitter buffer 20-40 ms; mic turned off within 1 s after the recorder exited. Android audio service reports the capture as not silenced. Enable latency about 0.8 s (1 s consumer poll + capture start).

- 2026-11-30: Phone -> Linux PipeWire test (OrbStack container): phone connects to the daemon in Linux, but the mic is refused: Android 15 rejects promoting the FGS to type microphone when the desktop enables it seconds after the service started (`requires ... eligible state`). Earlier success was inside the short exemption window after the adb start. Task 012: take the microphone FGS type at service start and keep it; STREAM_CONTROL only starts/stops AudioRecord. (Review of 005 had raised this; its verifier set it aside because the brief prescribed late promotion. The brief was wrong.)
- 2026-11-30: MIUI re-applies its battery restriction (RUN_ANY_IN_BACKGROUND=ignore) after an app update. Re-set via appops and added the app to the doze whitelist (`cmd deviceidle whitelist +dev.pocketperiph`). M5 needs an in-app flow that sends the user to battery settings ("No restrictions") and MIUI Autostart.
- 2026-11-30: 007 merged after review (6 of 11 findings confirmed and fixed: consumer detection via links from the mic, stale-audio flush, fatal startup errors, stronger audio assertions). 009 merged after review (3 minor fixes). Worker-reported: 008 host ERLE 46.5 dB; review fixes in progress.

- 2026-11-30: Owner approved `pm grant dev.pocketperiph android.permission.RECORD_AUDIO` (appop RECORD_AUDIO=foreground). First real-audio test (pre-review builds of 005 + 006, WAV sink on the Mac): screen off, service started from adb shell, mic promoted to FGS type microphone without error; 10 s of room audio at about -34 dBFS, no OS-silenced zeros; 995 packets, 0 lost, 0 late, buffer 40 ms. Recording deleted after analysis. Risk on while-in-use is answered for shell starts on this phone; boot start is still open (M5).

- 2026-11-30: M0 done. Owner approved lifting the battery restriction (`cmd appops set dev.pocketperiph RUN_ANY_IN_BACKGROUND allow`). Device test of 004 with screen off, app force-stopped and the stale permission dialog on top: headless start connects, duplicate start keeps one connection, stop/start reconnects; ping RTT 7-9 ms over USB; phone receives BYE on close; desktop name shows as macOS ComputerName. 004 merged.

- 2026-11-30: Smoke test on main failed on the Xiaomi: MIUI's POST_NOTIFICATIONS dialog (separate process) stays on top of our task after force-stop, so `am start --ez autostart true` is delivered to the dialog and MainActivity never runs. Task 004: shell-only headless start (ConnectionService exported, guarded by android.permission.DUMP) and no permission prompt on autostart launches.
- 2026-11-30: 004 device test blocked: MIUI set appop RUN_ANY_IN_BACKGROUND=ignore (battery restricted) on the app, so even the adb shell gets "Background start not allowed". Waiting for the owner's OK to change this phone setting. Must go in SETUP docs for docked use (criterion 8): battery saver "No restrictions" and MIUI Autostart on.

- 2026-11-30: Repo pushed to private GitHub `cololi/pocketperiph`. Commits use the GitHub noreply email (repo-local git config) because the account blocks pushes exposing the private email. First CI run green on all jobs: Rust on ubuntu, macos, windows; Android build, unit tests and lint.

- 2026-11-29: 002 and 003 merged after one fix round each. Independent review (4 lenses + adversarial verify): 13 findings, 10 confirmed, 3 rejected; Kotlin protocol had none. Fixed: accept errors no longer fatal; graceful half-close so Busy/VersionMismatch ACK and BYE are not lost to RST; BYE on every deliberate close; adb calls time out after 5 s; reverse rule re-checked each tick; serials with spaces; desktop name from macOS ComputerName / Windows COMPUTERNAME; singleTop autostart; non-flaky heartbeat test.
- 2026-11-29: USB smoke test on Xiaomi 23076RA4BC (Android 15), branch builds: handshake in ~30 ms after start, ping RTT 6-8 ms over USB, reconnect within ~1 s after daemon restart and after `adb reverse --remove-all`. Service foreground with type connectedDevice. Rerun on the main build was blocked: phone disappeared from `adb devices`.
- 2026-11-29: Local checks on main: cargo fmt/clippy/test (17 tests) and Gradle test/assemble/lint (5 tests, 0 lint errors) pass on macOS arm64. Windows and Linux builds not yet run; CI has not run because the repo is not on GitHub yet.
- 2026-11-29: 001 merged. Reviewed full diff; all 12 vectors pass. Lead change: made enum `from_u8`/`to_u8` public (API addition) so callers need not re-map bytes.
