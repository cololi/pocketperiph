# Contributing

Thanks for your interest in PocketPeriph.

1. Open an issue first for anything larger than a small fix.
2. Fork, branch from `main`, and keep changes focused.
3. Run the checks before opening a pull request:
   - `cargo fmt --all -- --check && cargo clippy --workspace && cargo test --workspace`
   - `cd android && ./gradlew :app:testDebugUnitTest`
4. Do not change the public API in `proto/src/lib.rs` or the conformance vectors in `proto/vectors.json` without discussing it in an issue.
5. New dependencies must be permissively licensed (MIT, Apache-2.0, BSD, ISC, Zlib, Unlicense). Name them in the pull request and add them to `secure/DEPENDENCIES.md` when they enter the lockfile.

By contributing you agree your work is licensed under Apache-2.0.
