"""Compare two pilot result directories (scripts/pilot/run.sh) and flag
regressions.

    python3 -I scripts/pilot/check.py BASE_RESULTS NEW_RESULTS [--max-unknown-rise PCT]

Prints the totals of both sides over the runs they share, the UNKNOWN
share, the top causes of UNKNOWN cases in NEW, and then the regressions:

- a run that finished before and now fails or times out;
- a run with more output or error changes than before (new differences
  are false until checked against the code: list them and look);
- an UNKNOWN share that rose by more than --max-unknown-rise points
  (default 0.5).

Exits with 1 when there is a regression, 0 otherwise.
"""

import argparse
import collections
import glob
import json
import sys

KINDS = ("same", "same_error", "output_changed", "error_changed", "branch_changed", "outside_changed", "unknown")


def load(d):
    out = {}
    for f in glob.glob(d.rstrip("/") + "/*.json"):
        try:
            r = json.load(open(f))
        except (OSError, ValueError):
            continue
        out[(r["repo"], r["sha"])] = r
    return out


def totals(r):
    c = collections.Counter()
    for e in r.get("explorations", []):
        if not e.get("skipped"):
            c.update(e["counts"])
    return c


def share(c):
    known = sum(
        c[k] for k in ("same", "same_error", "output_changed", "error_changed", "outside_changed")
    )
    return c["unknown"] / max(1, known + c["unknown"])


def main(argv):
    p = argparse.ArgumentParser(description="Compare two pilot result directories.")
    p.add_argument("base")
    p.add_argument("new")
    p.add_argument("--max-unknown-rise", type=float, default=0.5)
    args = p.parse_args(argv[1:])
    rise = args.max_unknown_rise
    base, new = load(args.base), load(args.new)
    keys = sorted(k for k in base if k in new)
    a, b = collections.Counter(), collections.Counter()
    regressions = []
    for k in keys:
        x, y = base[k], new[k]
        ok_x, ok_y = x.get("rc") == 0, y.get("rc") == 0
        if ok_x and not ok_y:
            regressions.append(f"{k[0]} {k[1][:8]}: rc {x.get('rc')} -> {y.get('rc')}")
            continue
        if not (ok_x and ok_y):
            continue
        tx, ty = totals(x), totals(y)
        a.update(tx)
        b.update(ty)
        for kind in ("output_changed", "error_changed"):
            if ty[kind] > tx[kind]:
                regressions.append(f"{k[0]} {k[1][:8]}: {kind} {tx[kind]} -> {ty[kind]}")
    print(f"shared runs: {len(keys)}")
    for kind in KINDS:
        print(f"{kind:15} {a[kind]:9} -> {b[kind]:9}")
    sa, sb = share(a), share(b)
    print(f"unknown share   {sa:9.1%} -> {sb:9.1%}")
    if (sb - sa) * 100 > rise:
        regressions.append(f"unknown share rose {sa:.1%} -> {sb:.1%}")
    causes, repos = collections.Counter(), collections.defaultdict(set)
    for k in keys:
        for cause, n in new[k].get("case_causes", []):
            causes[cause] += n
            repos[cause].add(k[0])
    if causes:
        print("\ntop causes of UNKNOWN cases in NEW (cases, repositories)")
        for cause, n in causes.most_common(20):
            print(f"{n:8} {len(repos[cause]):4}  {cause}")
    if regressions:
        print("\nREGRESSIONS")
        for r in regressions:
            print("  " + r)
        return 1
    print("\nno regressions")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
