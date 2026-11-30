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
functions as JNI, with noise suppression and AGC disabled. It synthesizes 30 s
of band-limited, syllable-modulated playback with phrase pauses, convolves it
with a direct tap (gain 0.5, 60 ms delay) and signed reflections decaying by
60 dB in 200 ms, and adds white noise at −60 dBFS RMS. After a 10 s warm-up,
it measures clean echo energy versus processed output energy over all remaining
frames, including pauses. The `--no-aec` negative control must specifically fail
the 25 dB single-talk ERLE gate. Double-talk runs mix independent near-end speech
at +6, 0 and −6 dB relative to echo, calibrated over 10 ms frames where both
clean sources exceed −40 dBFS RMS. Normalized cross-correlation finds the near-end
output lag (0–20 ms). Each aligned output block is projected onto clean speech;
attenuation compares total clean and projected speech energies and must be below
6 dB at +6 and 0 dB. The separate dBFS estimate projects the remaining output
onto the echo reference orthogonal to speech: it measures correlated echo, not
all distortion or noise. The −6 dB case is diagnostic only. These tests do not
measure acoustic performance or scheduling latency on a phone.
