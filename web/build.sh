#!/bin/sh
# Build the WASM markdown core and place it beside index.html.
# Requires: rustup target add wasm32-unknown-unknown
set -eu
cd "$(dirname "$0")"
cargo build --release --target wasm32-unknown-unknown
cp target/wasm32-unknown-unknown/release/mindvault_web.wasm ./mindvault_web.wasm
echo "built mindvault_web.wasm ($(wc -c < mindvault_web.wasm) bytes)"
echo "serve this folder, e.g.: python3 -m http.server -d . 8000"
