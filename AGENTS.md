# Rules for worker agents

You are a worker on PocketPeriph. Your task file in `tasks/` is your whole brief. Read it, plus `docs/PROTOCOL.md` and `docs/PLAN.md`.

- Touch only the files and directories your task file lists. If you think another file must change, stop and say so in your final message instead of changing it.
- Never change `docs/PROTOCOL.md`, `proto/vectors.json`, `.github/`, `AGENTS.md`, `docs/PLAN.md` or `tasks/`.
- Never change the public API in `proto/src/lib.rs` (names, signatures, enum variants). Implementing bodies and adding private items and tests is fine when your task owns `proto/`.
- Do not commit, merge, rebase, push or create branches. Leave your changes in the working tree; the lead reviews and commits them.
- Do not install system software, drivers or change OS settings. Downloading Gradle/Maven/crates.io dependencies through the normal build tools is fine.
- Dependencies must be under permissive licenses (MIT, Apache-2.0, BSD, ISC, Zlib, Unlicense). Name every new dependency in your final message.
- Before you finish, run every command under "Tests that must pass" in your task file and make sure they pass. Report the exact commands and results.
- Final message: what you built, files changed, new dependencies, test results, and anything left undone or uncertain.

## Environment (this machine)

- macOS arm64. Java is not on PATH: use `export JAVA_HOME=/opt/homebrew/opt/openjdk@17`.
- Android SDK: `export ANDROID_HOME=$HOME/Library/Android/sdk` (platforms android-35+, build-tools 36/37, NDK 28.2). Gradle distributions 9.4.1, 9.5.0, 9.7.1 are cached in `~/.gradle`.
- Rust stable 1.98 via rustup.
