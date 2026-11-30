# 001 proto-rust

## Goal
Implement the Rust protocol crate `pocketperiph-proto` so it matches `docs/PROTOCOL.md` exactly and passes every vector in `proto/vectors.json`.

## Files you may touch
- `proto/src/**` (implement the `todo!()` bodies; add private helpers and modules)
- `proto/tests/**` (new)
- `proto/Cargo.toml` (dev-dependencies only)
- `Cargo.lock`

## Interfaces you must honor
- The public API already declared in `proto/src/lib.rs`: every public type, variant, function name and signature stays as is.
- Byte layout and error rules from `docs/PROTOCOL.md`. Where the spec and vectors disagree, stop and report it; do not change either.
- No runtime dependencies (std only). `serde_json` as a dev-dependency is already there.

## Behavior details
- `Frame::decode`: return `UnsupportedVersion` / `FrameTooLarge` as soon as the 16 header bytes are present, even if the payload has not arrived. `Ok(None)` when fewer than a whole frame's bytes are present.
- `FrameDecoder`: must handle a frame split across many `push` calls (including 1 byte at a time) and many frames in one `push`. Do not let the internal buffer grow without bound after frames are consumed.
- `ControlMessage::decode`: unknown type -> `Unknown { msg_type }`; known type too short or bad UTF-8 -> `Malformed`; trailing bytes after the known fields are ignored. Empty payload -> `Malformed`.
- `Channel`, `Role`, `HelloStatus`, `ByeReason`, `Codec` map unknown bytes to `Unknown(n)` and back to the same byte.
- `encode` returns `EncodeError::NameTooLong` for names over 64 bytes, `PayloadTooLarge` for payloads over 4096.

## Tests that must pass
Run from the repo root:
- `cargo test -p pocketperiph-proto` with an integration test `proto/tests/vectors.rs` that loads `../proto/vectors.json` (use `env!("CARGO_MANIFEST_DIR")`) and, for each valid vector, checks decoded frame fields, decoded control fields (or `payload_hex`), and byte-exact re-encode (except the Unknown-type vector); for each invalid vector, checks the named error (from `Frame::decode`, or from `ControlMessage::decode` of the decoded payload).
- Unit tests for: split delivery 1 byte at a time; three frames in one push; `Ok(None)` on a partial header; round trip of every `ControlMessage` variant including `Unknown(n)` enum values; name of exactly 64 bytes encodes and 65 fails.
- `cargo clippy -p pocketperiph-proto --all-targets -- -D warnings`
- `cargo fmt --check`
