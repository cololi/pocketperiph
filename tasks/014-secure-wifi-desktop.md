# 014 secure-wifi-desktop

## Goal
Implement the Wi-Fi transport from `docs/PROTOCOL.md` ("Wi-Fi transport (M3)") as one Rust crate used by both sides, integrate it into the desktop daemon, and build it for Android with a JNI layer and Kotlin wrapper (the Android app integration itself is task 015).

## Files you may touch
- `secure/**` (new crate `pocketperiph-secure`; add it to the workspace members in the root `Cargo.toml`)
- `desktop/**` except `desktop/src/audio/mod.rs`
- `android/app/build.gradle.kts` (only a task that builds `secure` for Android ABIs and packages the .so, like the AEC build), `android/app/src/main/kotlin/dev/pocketperiph/secure/**` (Kotlin wrapper + unit tests that do not need the native lib), `android/app/src/main/assets/licenses/**`
- `Cargo.toml` (workspace members only), `Cargo.lock`, `.gitignore`

## Crate `secure`
- Dependencies (permissive only): `snow` (Noise), `spake2` (+ its curve deps), `rand_core`/`getrandom`, `sha2`. Name every dependency and license in your report.
- API (Rust): `Identity` (generate, load/save with 0600, public key, desktop id = first 16 hex of SHA-256(pubkey)); pairing code generation and a `PairingCode` with expiry, single use and 5-attempt limit; initiator/responder state machines for pair (SPAKE2 then Noise_XXpsk3) and reconnect (Noise_IK) that work over any `Read + Write` with the u16-length framing and the `PPW1` preface; a `SecureStream` that implements `Read + Write` of plaintext frame bytes (so the existing frame decoder runs on top unchanged), splitting writes into Noise messages <= 65535 bytes.
- Constant-time comparisons where secrets are compared. No panics on malformed input; return errors.
- JNI layer (feature `android`, `secure/src/jni.rs`) and Kotlin wrapper `dev.pocketperiph.secure.SecureNative`/`SecureSession` exposing: identity generate/public key; pair as initiator given code (returns peer static key on success); reconnect as initiator given desktop static key; after handshake, `encrypt(plaintext) -> message` and `decrypt(message) -> plaintext` (the Kotlin side owns the socket). Handles are released explicitly; no use-after-free on concurrent close.
- Build for Android: `rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android` is allowed. A Gradle task builds `libpocketperiph_secure.so` for the three ABIs with the NDK 28.2 linkers (API 29), 16 KB page alignment, and packages it.

## Desktop integration
- Wi-Fi listener on `0.0.0.0:47810` (`--wifi-port`, `--no-wifi`), mDNS advertisement with the `mdns-sd` crate (or another permissive one), TXT per spec.
- `pocketperiphd pair` subcommand: talks to the running daemon through a local control socket (Unix domain socket / Windows named pipe, or 127.0.0.1 with a random token file in the config dir) to create a pairing code; prints the code and waits up to 120 s for a successful pairing, then prints the phone name. If no daemon runs, it may run pairing itself.
- `pocketperiphd unpair <name|id>` and `pocketperiphd paired` (list).
- A Wi-Fi session runs exactly like a USB session on top of `SecureStream` (same one-phone rule: second phone gets Busy; if the same phone connects over USB while on Wi-Fi, prefer USB and close the Wi-Fi session with BYE).
- Log lines: `wifi listening on 0.0.0.0:<port>`, `mdns advertised id=<id>`, `pairing code issued (expires in 120 s)`, `paired phone name=<name>`, `wifi phone connected name=<name>`, `wifi auth failed reason=<text>`.

## Tests that must pass
- `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --check` on the Mac.
- `secure` tests: pairing succeeds with the right code and both sides learn each other's static key; wrong code fails on both sides without leaking which digit was wrong; 5 failures invalidate the code; expired code rejected; reconnect with an unknown phone key is rejected without a reply; tampered ciphertext is rejected; `SecureStream` round-trips frames larger and smaller than one Noise message; malformed lengths/preface do not panic (a small fuzz-style loop over random inputs).
- Desktop integration test: fake phone pairs over loopback Wi-Fi port using the crate, then reconnects with IK and completes HELLO/PING; a second unpaired phone is rejected.
- From `android/`: `./gradlew --no-daemon :app:testDebugUnitTest :app:assembleDebug :app:lintDebug` with `JAVA_HOME=/opt/homebrew/opt/openjdk@17` and `ANDROID_HOME=$HOME/Library/Android/sdk`; show `unzip -l app/build/outputs/apk/debug/app-debug.apk | grep secure`.
- Do not run anything on a connected phone.
