#!/usr/bin/env bash
# Reproduce the R0 call-graph comparison.
# Usage: research/r0/run_r0.sh <work-dir>
# Clones the candidates at pinned revisions into <work-dir>, builds them with
# --locked, builds the checkout fixture repository and scores each tool.
# Needs: git, cargo with rustup (PyCG pins Rust 1.100.0), python3.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
work="${1:?usage: run_r0.sh <work-dir>}"
mkdir -p "$work"
work="$(cd "$work" && pwd)"

clone() { # url dir sha
  [ -d "$work/$2" ] || git clone -q "$1" "$work/$2"
  git -C "$work/$2" checkout -q "$3"
}
clone https://github.com/nwyin/pycg-rs   pycg-rs  450609d974abf7311c3ebbfe029d9a9cc4b0a725
clone https://github.com/nwyin/pycfg-rs  pycfg-rs 6eb76a89421d2d1e78b649b67d657003299d6b2a
clone https://github.com/vitsalis/PyCG   PyCG     b9c8fdfc6ce1b62ed2c3c46a4b6d93b321edcd1f

(cd "$work/pycg-rs"  && cargo build --release --locked -q)
(cd "$work/pycfg-rs" && cargo build --release --locked -q)
(cd "$work/PyCG"     && cargo build --release --locked -q -p pycg)

rm -rf "$work/fixture-repo" "$work/out"
"$root/fixtures/checkout/make_repo.sh" "$work/fixture-repo"

python3 -I "$here/score_callgraph.py" pycg-rs "$work/pycg-rs/target/release/pycg" "$work/fixture-repo" "$work/out/pycg-rs"
python3 -I "$here/score_callgraph.py" pycg2   "$work/PyCG/target/release/pycg"    "$work/fixture-repo" "$work/out/pycg2"

# Control flow of the branch that depends on the changed value.
(cd "$work/out/pycg2/snapshot-after" && "$work/pycfg-rs/target/release/pycfg" --format json shop/orders.py::create_order) \
  > "$work/out/pycfg-create_order.json"

# Probe cases (research/r0/probes/expected.json).
mkdir -p "$work/out/probes"
(cd "$here/probes" && "$work/PyCG/target/release/pycg" --package . $(find probe -name '*.py' | sort)) > "$work/out/probes/pycg2.json"
(cd "$here/probes" && "$work/pycg-rs/target/release/pycg" analyze probe --format json --root . 2>/dev/null) > "$work/out/probes/pycg-rs.json"

# PyCG as a library: every callsite span must map to one Ruff AST node.
(cd "$here/pycg-lib-spike" && CARGO_TARGET_DIR="$work/spike-target" cargo build -q --locked)
spike="$work/spike-target/debug/pycg-lib-spike"
(cd "$work/out/pycg2/snapshot-after" && "$spike" shop) > "$work/out/lib-spike-checkout.txt"
(cd "$here/probes" && "$spike" probe) > "$work/out/lib-spike-probes.txt"

echo "results in $work/out"
