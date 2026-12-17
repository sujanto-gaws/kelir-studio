#!/usr/bin/env bash
# Builds Kelir's rules for the browser, into packages/studio-ui/src/wasm.
#
# `wasm-bindgen` must match the crate's version exactly, so it is installed at
# the version in Cargo.lock, under target/.
set -euo pipefail
cd "$(dirname "$0")/.."

out=packages/studio-ui/src/wasm
version=$(sed -n '/^name = "wasm-bindgen"$/{n;s/version = "\(.*\)"/\1/p}' Cargo.lock)
tool=target/tools/bin/wasm-bindgen
if [ "$($tool --version 2>/dev/null || true)" != "wasm-bindgen $version" ]; then
  cargo install --quiet --locked --root target/tools "wasm-bindgen-cli@$version"
fi

rustup target add wasm32-unknown-unknown 2>/dev/null
cargo build --locked --package studio-wasm --profile wasm --target wasm32-unknown-unknown
rm -rf "$out"
$tool --target web --out-dir "$out" target/wasm32-unknown-unknown/wasm/studio_wasm.wasm
