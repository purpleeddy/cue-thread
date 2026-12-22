#!/bin/sh
set -eu
cd "$(dirname "$0")"
if [ -z "${RUSTFLAGS:-}${CARGO_ENCODED_RUSTFLAGS:-}" ]; then
    export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo"
fi
cargo build --locked --workspace --release --target wasm32-unknown-unknown
cp target/wasm32-unknown-unknown/release/cue_browser_core.wasm ../extension/audio/core.wasm
cp target/wasm32-unknown-unknown/release/cue_browser_speakers.wasm ../extension/speaker/voices.wasm
