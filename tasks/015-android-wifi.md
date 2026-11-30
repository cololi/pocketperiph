# 015 android-wifi

## Goal
Make the phone connect over Wi-Fi as well as USB, per `docs/PROTOCOL.md` "Wi-Fi transport (M3)": discover desktops with NSD, pair with the 6-digit code, reconnect automatically to paired desktops, prefer USB when present, and switch transports without user action (acceptance criteria 6 and 7: connect within 3 s of USB plug-in or of the phone joining the same Wi-Fi; reconnect after cable replug or network drop; Wi-Fi requires a one-time pairing code and encrypts traffic).

## Files you may touch
- `android/app/src/main/kotlin/**`, `android/app/src/main/res/**`, `android/app/src/main/AndroidManifest.xml`, `android/app/src/test/**`, `android/README.md`.
- Not: `cpp/`, `build.gradle.kts`, `EchoCanceller.kt`, `WebRtcEchoCanceller.kt`, the Rust `secure/` crate. Use the Kotlin wrapper in `dev.pocketperiph.secure` from task 014 as is; if its API blocks you, stop and say so in your report.

## Behavior
- Phone identity: a Curve25519 static key generated on first run with the native library; private key wrapped with an Android Keystore AES-256-GCM key (no user auth required) and stored in app-private files. Paired desktops (id, name, static public key) stored in app-private storage. Phone id = first 16 hex of SHA-256 of its static public key (same rule as the desktop id).
- Discovery: `NsdManager` browse for `_pocketperiph._tcp`, resolve host/port and TXT (`v`, `id`, `name`). Hold a `WifiManager.MulticastLock` only while browsing. Restart discovery when Wi-Fi connects (`ConnectivityManager.registerNetworkCallback` with TRANSPORT_WIFI) and every 30 s while not connected.
- Transport policy in the connection loop (pure Kotlin, unit-tested with fakes): try USB `127.0.0.1:47800` first; if refused/closed, connect over Wi-Fi to a discovered *paired* desktop (preface `PPW1` + `2`, Noise IK with the stored desktop key, then the normal session). While on Wi-Fi, probe USB every 2 s and move to USB when it answers HELLO_ACK (close Wi-Fi with BYE). Log `link transport=usb|wifi peer=<name>`. Mic and speaker continue after a switch (new session sends STREAM_CONTROL again; the desktop re-enables the mic).
- Pairing UI (MainActivity): a list of discovered desktops (paired ones marked), "Pair" opens a 6-digit code field; pairing = preface `PPW1` + `1`, SPAKE2 + Noise XXpsk3 via the wrapper, then HELLO; the pairing becomes permanent only after the first decrypted message is HELLO_ACK Ok (provisional otherwise; show "Wrong or expired code"). "Forget" removes a paired desktop. Keep the UI plain (Views) and accessible (content descriptions, 48 dp targets).
- The service keeps running across transport switches; reconnect delays: USB 1 s, Wi-Fi 1 s then backoff to 5 s.
- Logcat (tag `PocketPeriph`): `nsd found id=<id> name=<name> paired=<bool>`, `wifi connecting id=<id>`, `wifi connected`, `pair ok desktop=<name>`, `pair failed reason=<text>`, `link transport=...`.

## Tests that must pass
From `android/` (`JAVA_HOME=/opt/homebrew/opt/openjdk@17`, `ANDROID_HOME=$HOME/Library/Android/sdk`):
- `./gradlew --no-daemon :app:testDebugUnitTest :app:assembleDebug :app:lintDebug`
- Unit tests (pure Kotlin with fakes for sockets, NSD and the secure session): transport policy (USB preferred; fall back to Wi-Fi; probe and switch back to USB; network loss leads to reconnect within the backoff); paired-store add/remove/lookup and id derivation; provisional pairing is not stored unless the first message is HELLO_ACK Ok; NSD restarts on Wi-Fi connect.
- Do not run anything on a connected phone; the lead tests on device.
