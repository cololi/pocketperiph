# 021: mode-1 tuning: keep AGC from amplifying residual echo; near-end device option

## Why

On-device `measure-aec` (Xiaomi, USB, phone media volume 13; mode-0 echo -34.7 dBFS; noise floor -69.4 dBFS):

| Mode | Processing | Output during far end | ERLE |
| --- | --- | --- | --- |
| 3 | AEC3 only | -72.3 dBFS | ≥ 37.7 dB (noise-floor limited) |
| 1 (default) | AEC3 + NS + AGC2 | **-45.3 dBFS** | **10.6 dB** |
| 2 | vendor `VOICE_COMMUNICATION` | -54.3 dBFS | 19.6 dB |

AGC2's adaptive digital gain raises the suppressed residual echo by about 27 dB. The far end hears it. Criterion 3 requires ERLE ≥ 25 dB in the default mode.

At phone volume 8 mode 1 was fine: output -75.6 dBFS against a mode-0 echo of -47.0 dBFS, an ERLE of at least 28.5 dB. The problem therefore shows when the echo is loud.

## What to build

### A. Native: `android/app/src/main/cpp/aec_processor.h`

The tuned AEC3 config lives here.

1. Keep AEC3 and NS exactly as tuned in task 016. The `aec/build-host.sh --test` gates must stay green: ERLE ≥ 25 dB, double-talk near attenuation < 6 dB at +6 dB SER and < 9 dB at 0 dB SER.
2. Change AGC2 so it cannot amplify echo. Prefer the first option that works:
   - **a.** `adaptive_digital.enabled = false`, keep a modest `fixed_digital.gain_db` (0–6 dB), and keep the limiter.
   - **b.** Keep adaptive digital, but cap `max_gain_db` and `max_gain_change_db_per_second` low (≤ 6 dB and ≤ 3 dB/s), and freeze or skip gain updates while the far end is active. You can use `AudioProcessing::set_stream_analog_level`, or skip AGC processing while render energy is high.
3. Extend `aec/test/erle_test.cc` with a **mode-1 ERLE** gate in the host test:
   - Run the full mode-1 config: AEC3 + NS + AGC2.
   - Use a loud echo: render at -12 dBFS, echo gain 0.5 or higher with a nonlinear (soft-clip) component, at least 30 s.
   - Assert ERLE ≥ 25 dB measured on the processed output, including AGC.
   - Show that the test **fails** with the current AGC settings and passes with the new ones.
   - Keep the existing gates.
4. Rebuild the Android libraries through the normal Gradle build. `aec/build.py` is already wired in.

### B. Desktop: `pocketperiphd measure-aec --near-end-device NAME`

- On macOS, play the near-end WAV through a named output device instead of `afplay`. Reuse the cpal device backend in `desktop/src/audio/device.rs` through `on_audio_thread`, for example by writing the near-end PCM into a `DeviceMicSink`-style output.
- Without the option, keep `afplay`/`paplay`.
- `--near-end-volume` stays in the range 0–1.
- Document it in `tools/latency/README.md`, including the advice to place the phone within about 30 cm of the near-end speaker so that near-end SNR is ≥ 15 dB.

## Files you may edit

- `android/app/src/main/cpp/aec_processor.h`, `aec_jni.cpp` (only if needed)
- `aec/test/erle_test.cc`, `aec/README.md`
- `desktop/src/measure/**`, `desktop/src/main.rs` (the new option only), `desktop/src/audio/device.rs` (add a small public helper only)
- `tools/latency/README.md`

Do not touch Android Kotlin, the protocol, CI or `secure/`.

## Tests

- `aec/build-host.sh --test` (all gates, including the new mode-1 gate)
- `cargo fmt --all --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo test --workspace`
- From `android/`: `./gradlew --no-daemon :app:testDebugUnitTest :app:assembleDebug :app:lintDebug`

No phone use.
