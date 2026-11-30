"""Trusted oracle for the pipeline fixture: an intermediate function changes.

place_order -> subtotal (unchanged, before it) -> bulk_discount (changed) ->
cap (unchanged, after it). Runs only this synthetic fixture.
"""
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent
# (qty, price) -> (before total, after total) of place_order
CASES = [
    ((5, 20.0), (125.0, 125.0)),      # no discount in either version
    ((10, 20.0), (205.0, 225.0)),     # qty == 10: discounted before only (>= vs >)
    ((11, 50.0), (520.0, 492.5)),     # rate 0.1 -> 0.15 (both below 500, shipping 25 in both)
    ((20, 100.0), (1000.0, 1000.0)),  # both capped at 1000
    ((12, 80.0), (864.0, 816.0)),     # both discounted, different rates
]
CODE = "import sys\nfrom shop2.api import place_order\nprint(repr(place_order(int(sys.argv[1]), float(sys.argv[2]))))\n"
for (qty, price), expected in CASES:
    for version, want in zip(("before", "after"), expected):
        got = float(subprocess.check_output([sys.executable, "-B", "-c", CODE, str(qty), str(price)], cwd=ROOT / version, text=True))
        assert got == want, (version, qty, price, got, want)
        print(version, qty, price, got)
print(f"PASS: {2 * len(CASES)} version/scenario checks")
