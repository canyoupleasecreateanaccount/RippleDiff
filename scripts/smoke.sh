#!/usr/bin/env bash
# End-to-end smoke test of a built `ripplediff`: analyze a two-commit
# repository made here and check the three outputs. Used by CI on the
# systems where the full test suite does not run.
#   scripts/smoke.sh path/to/ripplediff
set -euo pipefail
bin="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/repo/shop"
cd "$work/repo"
git init -q
git config user.email smoke@example.invalid
git config user.name smoke
: > shop/__init__.py
cat > shop/pricing.py <<'PY'
def discount(price: int, percent: int) -> int:
    return price * percent // 100


def total(price: int, percent: int) -> int:
    return price - discount(price, percent)
PY
git add -A
git commit -qm before
cat > shop/pricing.py <<'PY'
def discount(price: int, percent: int) -> int:
    return price * min(percent, 20) // 100


def total(price: int, percent: int) -> int:
    return price - discount(price, percent)
PY
git commit -qam after

"$bin" --version
"$bin" analyze --repo . --base HEAD~1 --head HEAD --explore --out "$work/out"
for f in analysis.json report.html summary.md; do
  test -s "$work/out/$f" || { echo "missing $f"; exit 1; }
done
grep -q 'shop.pricing.discount' "$work/out/summary.md"
grep -q 'shop.pricing.total' "$work/out/summary.md"
grep -q '"output_changed"' "$work/out/analysis.json"
# The outputs name files relative to the repository: no temporary or home
# directory of this machine may appear.
if grep -lE 'ripplediff-[A-Za-z0-9_.]{6}[/\\]|AppData|/var/folders/|/private/|/tmp/' "$work"/out/analysis.json "$work"/out/summary.md; then
  echo "a local path leaked into the outputs"
  exit 1
fi
echo "smoke test passed"
