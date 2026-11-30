# 016 aec-double-talk-tuning

## Goal
Reduce near-end speech attenuation during double talk without losing echo cancellation. Current host results (`aec/build-host.sh --test`, default WebRTC AEC3 config, NS/AGC off): single-talk ERLE 46.5 dB; strict double-talk near-end attenuation 6.04 dB at +6 dB near/echo ratio, 12.17 dB at 0 dB, 22.7 dB at -6 dB. Targets: ERLE >= 25 dB (hard), near attenuation < 6 dB at +6 dB and < 9 dB at 0 dB, with correlated residual echo during double talk not more than 6 dB worse than today.

## Files you may touch
- `aec/**` (test, scripts, README)
- `android/app/src/main/cpp/aec_processor.h`, `android/app/src/main/cpp/aec_jni.cpp` (the shared processor setup used by both the host test and the app; keep host and Android using the same configuration code)

## Approach
- Use `webrtc::EchoCanceller3Config` with `EchoCanceller3Factory` via `AudioProcessingBuilder().SetEchoControlFactory(...)` if the 2.1 headers expose them (check `aec/out/host/include`); otherwise explain what is available.
- Explore suppressor parameters that govern double talk (e.g. `suppressor.dominant_nearend_detection` thresholds/hold/`use_during_initial_phase`, `suppressor.normal_tuning` / `nearend_tuning` masks, `suppressor.high_bands_suppression`, `ep_strength.default_gain`, `delay` settings) with a small sweep driven by the host test (add a `--config <name>` or parameter flags to `erle_test`). Do not change the signals or the metric to make numbers look better.
- Pick one configuration; make it the default in `aec_processor.h` and document the before/after table and the reasoning in `aec/README.md`. If the targets cannot be met, pick the best trade-off and say so plainly.
- Keep `--no-aec` negative control working. If the targets are met, make the double-talk gate strict by default again (remove the diagnostic downgrade).

## Tests that must pass
- `aec/build-host.sh --test` on this Mac (report full output).
- From `android/` (`JAVA_HOME=/opt/homebrew/opt/openjdk@17`, `ANDROID_HOME=$HOME/Library/Android/sdk`): `./gradlew --no-daemon :app:testDebugUnitTest :app:assembleDebug :app:lintDebug`.
- Do not run anything on a connected phone.
