#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
case "$(uname -s)" in Darwin) host=darwin-x86_64;; Linux) host=linux-x86_64;; *) echo 'unsupported NDK host' >&2; exit 1;; esac
bin="$1/toolchains/llvm/prebuilt/$host/bin"
out=$2
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}/secure-android"
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
for target in aarch64-linux-android armv7-linux-androideabi x86_64-linux-android; do
    case "$target" in aarch64*) abi=arm64-v8a; clang=$target;; armv7*) abi=armeabi-v7a; clang=armv7a-linux-androideabi;; *) abi=x86_64; clang=$target;; esac
    prefix=CARGO_TARGET_$(echo "$target" | tr '[:lower:]-' '[:upper:]_')
    env "${prefix}_LINKER=$bin/${clang}29-clang" "${prefix}_RUSTFLAGS=-C link-arg=-Wl,-z,max-page-size=16384" cargo build --locked --release -p pocketperiph-secure --features android --target "$target"
    mkdir -p "$out/$abi"
    cp "$CARGO_TARGET_DIR/$target/release/libpocketperiph_secure.so" "$out/$abi/"
done
