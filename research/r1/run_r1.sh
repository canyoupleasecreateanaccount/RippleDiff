#!/usr/bin/env bash
# Reproduce the R1 simulator comparison.
# Usage: research/r1/run_r1.sh <work-dir>
# Needs: research/r0/run_r0.sh <work-dir> run first (fixture snapshots), rustup
# with Rust 1.100.0 and the wasm32-unknown-unknown target, wasm-bindgen-cli
# 0.2.130, node with Playwright and Chromium, python3.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
work="$(cd "${1:?usage: run_r1.sh <work-dir>}" && pwd)"
snap="$work/out/pycg2"
out="$work/r1"
mkdir -p "$out"

# Native: both engines, four scenarios, both versions, against the oracle.
(cd "$here/sim-spike" && CARGO_TARGET_DIR="$work/r1-target" cargo build -q --release --locked)
sim="$work/r1-target/release/sim-spike"
(cd "$out" && "$sim" fixture "$snap/snapshot-before" "$root/research/r0/raw/pycg2-before.json" \
                             "$snap/snapshot-after"  "$root/research/r0/raw/pycg2-after.json")

# Semantics against CPython.
python3 -I "$here/probes/run_probes.py" "$sim" "$out/probes-report.json"

# wasm32 builds and the offline browser harness.
for f in evaluator monty; do
  (cd "$here/wasm-probe" && CARGO_TARGET_DIR="$work/r1-wasm-$f" cargo build -q --release --locked \
     --target wasm32-unknown-unknown --features "$f")
done
wasm-bindgen --target no-modules --no-typescript --out-dir "$work/r1-pkg-monty" --out-name monty_probe \
  "$work/r1-wasm-monty/wasm32-unknown-unknown/release/wasm_probe.wasm"
python3 -I "$here/browser/build_page.py" \
  "$work/r1-wasm-evaluator/wasm32-unknown-unknown/release/wasm_probe.wasm" \
  "$work/r1-pkg-monty/monty_probe_bg.wasm" "$work/r1-pkg-monty/monty_probe.js" \
  "$snap/snapshot-before" "$root/research/r0/raw/pycg2-before.json" \
  "$snap/snapshot-after"  "$root/research/r0/raw/pycg2-after.json" "$out/r1-harness.html"
node "$here/browser/check.mjs" "$out/r1-harness.html" "$out/browser-report.json"
python3 -I "$here/browser/verify.py" "$out/browser-report.json"
echo "results in $out"
