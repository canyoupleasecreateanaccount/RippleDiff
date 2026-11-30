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
# Remap local paths so the asset is the same on every machine and leaks no
# local directory names (panic locations keep only neutral prefixes).
export RUSTFLAGS="--remap-path-prefix=$cargo_home/registry/src=/cargo/registry --remap-path-prefix=$cargo_home/git/checkouts=/cargo/git --remap-path-prefix=$root=/ripplediff"
(cd "$root/wasm" && cargo build --release --locked --target wasm32-unknown-unknown)
unset RUSTFLAGS
cp "$root/wasm/target/wasm32-unknown-unknown/release/ripplediff_sim.wasm" "$root/assets/report/simulator.wasm"
(cd "$root/frontend" && npm ci --no-audit --no-fund && npm run build)
echo "assets updated in $root/assets/report"
