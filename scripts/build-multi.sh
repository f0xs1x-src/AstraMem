#!/bin/sh
# Cross-compile arm64 & armv7 (static musl, no NDK), then pack the ZIP.
# Usage: sh scripts/build-multi.sh [release|debug]
set -eu
cd "$(dirname "$0")/.."
MODE="${1:-release}"
FLAG=""
[ "$MODE" = release ] && FLAG="--release"
rm -rf build
mkdir -p build
build() {
  rustup target add "$1"
  env_name="CARGO_TARGET_$(echo "$1" | tr 'a-z-' 'A-Z_')_LINKER"
  env "$env_name=rust-lld" cargo build $FLAG --locked --target "$1"
  cp "target/$1/$MODE/astramem" "build/$2"
}
build aarch64-unknown-linux-musl arm64-v8a
build armv7-unknown-linux-musleabihf armeabi-v7a
sh scripts/pack-zip.sh "$MODE"
