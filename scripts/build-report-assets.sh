#!/usr/bin/env bash
# Rebuild the generated assets that `ripplediff` embeds in report.html:
#   assets/report/simulator.wasm  (wasm/ crate: the evaluator for wasm32)
#   assets/report/app.js, app.css (frontend/: Vite + React + React Flow)
# Needs rustup with the wasm32-unknown-unknown target, Node.js and npm.
# Run after changing src/simulation, src/languages/python/{eval,value,bundle,paths}.rs
# or frontend/; commit the outputs. Tests check the wasm ABI and compare
# browser results with native ones.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
cargo_home="${CARGO_HOME:-$HOME/.cargo}"
# Build from a fixed directory: the wasm crate depends on `..` by path, and
# Cargo hashes that absolute path into symbol names, so a checkout in another
# directory would give different bytes. Remap the remaining local paths so the
# asset is the same on every machine and leaks no local directory names.
build="/tmp/ripplediff-wasm-build"
rm -rf "$build"
# The name is fixed and /tmp is shared: fail if someone else recreates it.
mkdir -m 700 "$build"
cp -R "$root/Cargo.toml" "$root/Cargo.lock" "$root/rust-toolchain.toml" "$root/src" "$build/"
mkdir "$build/wasm"
cp -R "$root/wasm/Cargo.toml" "$root/wasm/Cargo.lock" "$root/wasm/rust-toolchain.toml" "$root/wasm/src" "$build/wasm/"
export RUSTFLAGS="--remap-path-prefix=$cargo_home/registry/src=/cargo/registry --remap-path-prefix=$cargo_home/git/checkouts=/cargo/git --remap-path-prefix=$build=/ripplediff"
(cd "$build/wasm" && cargo build --release --locked --target wasm32-unknown-unknown)
unset RUSTFLAGS
cp "$build/wasm/target/wasm32-unknown-unknown/release/ripplediff_sim.wasm" "$root/assets/report/simulator.wasm"
rm -rf "$build"
(cd "$root/frontend" && npm ci --no-audit --no-fund && npm run build)
echo "assets updated in $root/assets/report"
