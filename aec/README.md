# PocketPeriph native echo cancellation

Run `aec/build-host.sh --test` on macOS or Linux with Python 3.9+, venv/pip,
curl, tar, and a C++17 toolchain. For Android, set `ANDROID_HOME` to an SDK
with NDK `28.2.13676358`, then run `aec/build-android.sh`, or assemble the app
with Gradle. The first build needs network access. Meson 1.7.2 and Ninja
1.11.1.4 (both Apache-2.0 build tools) are isolated in `aec/.venv`.
Set `AEC_JOBS` to control compile parallelism (default 8).

The build verifies the freedesktop WebRTC Audio Processing 2.1 release tarball
(BSD-3-Clause), mirrored by GStreamer. SHA-256:
`ae9302824b2038d394f10213cab05312c564a038434269f11dbf68f511f9f9fe`.
Its own Meson wrap pins Abseil 20240722.0 (Apache-2.0), source SHA-256
`f50e5ac311a81382da7fa75b97310e4b9006474f9560ac46f54a9967f07d4ae3`.
The wrap is forced even when a system Abseil is available. Each prefix in
`aec/out` contains installed headers and a self-contained static APM archive.
Gradle links it and static libc++ into `libpocketperiph_aec.so`, separate
from Opus. Delete `aec/out` to force a rebuild, or also remove `aec/.cache`
and `aec/.venv` for a fresh bootstrap.

The JNI wrapper uses 10 ms mono frames with independent playback and capture
threads. Configuration shares the lifetime read lock with frame processing;
APM synchronizes configuration internally. Only destruction takes the write
lock, so frames arriving during close are bypassed. Closing twice is safe.
JNI copies PCM via fixed-size stack buffers rather than pinning the Java heap.

The deterministic host test uses the same native configuration and processing
functions as JNI. For the AEC-only gates it disables noise suppression and AGC.
It synthesizes 30 s of band-limited, syllable-modulated playback with phrase pauses, convolves it
with a direct tap (gain 0.5, 60 ms delay) and signed reflections decaying by
60 dB in 200 ms, and adds white noise at −60 dBFS RMS. After a 10 s warm-up,
it measures clean echo energy versus processed output energy over all remaining
frames, including pauses. The `--no-aec` negative control must specifically fail
the 25 dB single-talk ERLE gate. Double-talk runs mix independent near-end speech
at +6, 0 and −6 dB relative to echo, calibrated over 10 ms frames where both
clean sources exceed −40 dBFS RMS. Normalized cross-correlation finds the near-end
output lag (0–20 ms). Each aligned output block is projected onto clean speech;
attenuation compares total clean and projected speech energies and must be below
6 dB at +6 dB and below 9 dB at 0 dB. The separate dBFS estimate projects the remaining output
onto the echo reference orthogonal to speech: it measures correlated echo, not
all distortion or noise. At each ratio, correlated residual echo must not rise
more than 6 dB above stock; only attenuation is diagnostic at −6 dB. These
gates run by default. They do not measure acoustic performance or scheduling
latency on a phone.

A separate 30 s mode-1 gate runs AEC3, high noise suppression and AGC2 together.
It scales the render to −12 dBFS RMS, soft-clips a 0.5-gain direct echo and adds
a late reflection (gain 0.11, 333 ms after the direct path). The reflection
extends the echo into phrase pauses. ERLE compares clean echo
with the final capture output after the first 10 s, including pauses and noise.
On macOS arm64, the original adaptive AGC scored **22.05 dB** (fails ≥25 dB);
fixed **0 dB** gain with the AGC2 limiter retained scored **37.05 dB**.

### AEC3 double-talk tuning (macOS arm64)

Each double-talk cell is **near-end attenuation (dB) / correlated residual echo
(dBFS)**; lower is better for both. Reproduce any row after building with
`aec/out/host/erle_test --config NAME`. A failing gate returns nonzero, including
for the `stock` and `detector` comparison rows.

| NAME | Single-talk ERLE (dB) | +6 dB | 0 dB | −6 dB |
|---|---:|---:|---:|---:|
| stock | 46.53 | 6.04 / −37.57 | 12.17 / −45.32 | 22.71 / −59.92 |
| detector | 46.53 | 6.04 / −37.57 | 12.09 / −45.13 | 21.55 / −58.25 |
| tuned (default) | 46.53 | 2.54 / −38.26 | 5.84 / −45.02 | 15.61 / −58.99 |
| combined | 46.53 | 2.54 / −38.26 | 5.69 / −44.80 | 13.44 / −55.61 |

The default relaxes the **near-end mode** high-frequency mask: the transparent
and fully suppressed echo-to-near-end power ratios move from 0.1/0.3 to
0.5/1.5. This leaves the normal-mode mask and the near-end detector alone.
Raising the detector entry threshold from 0.25 to 1.0 did little by itself;
combining it with the mask bought only 0.15 dB at equal levels while leaking
3.38 dB more correlated echo at −6 dB than the mask alone.

The pinned 2.1 release installs `EchoCanceller3Config` and `EchoControlFactory`,
but not a concrete `EchoCanceller3Factory`. The build compiles `echo_factory.cc`
inside the pinned APM library, with its private AEC3 headers and build flags.
Both JNI and the test use `aec_processor.h` to configure and inject this factory;
`--no-aec` disables AEC and omits the factory (injecting one forces AEC on).
