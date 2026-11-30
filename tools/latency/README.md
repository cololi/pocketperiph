# Measure one-way latency

Stop any other desktop daemon, grant the phone microphone permission and start its connection service. For USB, run `pocketperiphd --no-wifi latency` (append `--serial SERIAL` if needed). For Wi-Fi, use wireless adb for logcat, disconnect the USB cable, and run `pocketperiphd --no-adb latency` with an already paired phone. `--no-adb` disables reverse setup, not log collection. Check the transport printed above the table.

The probe sends silence, discards decoded mic audio without recording, and finishes after ten heartbeat replies. To test a real sink/source, supply the normal daemon options **before** `latency`; make sure the mic sink has a consumer. The report uses recent stage samples, not averages. `unavailable` means the stage did not produce a sample (e.g. no hardware timestamp); it does not mean zero latency.

The mic estimate uses the lowest-RTT heartbeat to map the capture timestamp to the desktop clock and measures through the desktop sink write, not downstream application playback. The speaker estimate sums desktop source-read to socket-write time, half the lowest heartbeat RTT, and phone receive-to-first-sample presentation time (from AudioTrack). The local intervals use their own clocks; the estimate assumes symmetric transit and may miss socket backlog. The playout deadline offset is desktop scheduling lateness, not clock skew. Don't sum all rows: capture-to-read already includes waiting for a frame.

Compare repeated runs on the same route with the same endpoints. Check ≤80 ms each direction on USB, ≤120 ms on Wi-Fi, and use the separate acoustic test below for the ≤200 ms USB loop target. These thresholds need device measurements; a passing host build does not verify them.

# Measure acoustic echo cancellation

Install the matching Android build, grant microphone permission, enable USB debugging, authorize the desktop, and stop any other desktop daemon. Use the phone's own mic and loudspeaker (disconnect Bluetooth/headsets). Select the Mac/Linux **physical speakers** as the default desktop output; do not route them into PocketPeriph. Put the phone in its normal dock, in a quiet room, and keep positions and volume fixed. The default run plays audible noise from **both** devices.

From the repository root:

```sh
cargo run --release -p pocketperiphd -- measure-aec --json aec-report.json
```

The command waits for an authorized adb device (`--serial SERIAL` if several), sets up USB reverse, starts the service, sets media volume (`--volume 8` by default), and waits for both Opus streams. This intentionally uses USB, not a potentially different paired Wi-Fi phone. Set `ADB` if adb is not on PATH. Volume is restored on success, errors, or Ctrl-C. If the cable was unplugged, reconnect and run `adb -s SERIAL shell am broadcast -a dev.pocketperiph.action.RESTORE_MEDIA_VOLUME -n dev.pocketperiph/.TestHookReceiver`. The app also restores when the service stops. No mic recording is saved.

- **Floor:** 5 s with AEC off and the speaker silent. `noise_floor_dbfs` is mean mic power (first 200 ms excluded).
- **Far end:** seeded 200–4000 Hz noise, roughly −12 dBFS active RMS, modulated at 4 Hz, with 0.5 s silence every 2.5 s. Each mode runs 20 s; the first 5 s are omitted. Defaults: `0` off, `3` WebRTC AEC only, `1` WebRTC with suppression/gain control, `2` platform. `available: false` means the phone reported a different effective mode; `null` means no confirming stats.
- **Loop latency:** `loop_latency_ms` measures desktop socket write → phone speaker → air → mic → desktop packet receipt (including codec and transport, excluding desktop sink buffering). The search covers 0–1000 ms when the recording is long enough. `correlation_windows` lists each delay and normalized peak. A raw-mode peak of at least 0.5 is expected. When all peaks are below 0.25, the report retains the delay and peak for diagnosis, sets `erle_reliable: false`, and leaves ERLE verdicts null. Incomplete streams are still errors.
- **Echo:** `echo_dbfs` is full-rate mic power on 10 ms frames aligned with active far-end audio. ERLE is the mode-0 level minus the tested level (larger is better). Within 3 dB of the floor, the report gives a lower bound, not a precise ERLE. A quiet baseline or loud room may not allow a 25 dB result. `phone_erle_db` and `phone_delay_ms` are the phone's post-convergence averages, not independent loop measurements; unknown ERLE is `null`.
- **Double talk:** `afplay` (macOS) or `paplay` (Linux) plays the same independent generated WAV twice, near-only then both active. `--near-end-volume 0.5` scales that WAV, not system volume. After cross-correlating the two mic recordings, the test projects each active 100 ms mixed block onto its near-only counterpart. `near_attenuation_db` is the loss of that component; the residual is an **upper-bound estimate** of echo, also containing room noise, distortion, and alignment error. Keep playback audible, avoid clipping, and do not talk or move either device. This is a repeatable proxy for speech preservation, not a listening test.
- **Criterion 3:** requires confirmed mode 1, ERLE (or its lower bound) ≥25 dB, and near attenuation <6 dB with usable near-only signal and alignment. The default double-talk mode is 1; with explicit `--modes` it is the **last** entry. For example, `--modes 0,2,3,1` tests all four and evaluates mode 1. `--double-talk=false` is a diagnostic run and cannot pass the combined criterion. A completed command prints JSON even on a criterion miss; automation should check `criterion_3_pass`, not just exit status.

Double talk measures a silent floor in the selected mode, then plays far-end audio alone for an unscored convergence window. Both near recordings exclude the convergence window plus measured loop latency. Projection uses fractional-sample alignment and subtracts the same-mode noise power from the reference energy. `near SNR too low` (below 15 dB) means no verdict. If the near-end player is unavailable, use `--no-double-talk` for far-end results only. A later playback failure is included in the report alongside completed far-end results.

On Unix, SIGTERM and SIGHUP trigger the same volume cleanup as Ctrl-C. The service also checks for a pending restore on startup after process death; it leaves a user-adjusted media level alone.

Override phases with `--floor-seconds`, `--mode-seconds`, `--convergence-seconds`, `--double-talk-seconds` (per segment). Leave enough time for convergence and the phone's once-per-second stats. Record volume, speaker selection, room and placement with the JSON before comparing runs.
