"""report.py PART.tsv RESULTS: what a run on one part of the corpus gave, by field.

RESULTS is the output directory of research/pilot-base/run.sh. Printed as a
Markdown table; a number that misses its goal (TODO.md, section 2) is bold.
"""

import csv
import glob
import json
import os
import sys
from collections import defaultdict

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from fields import FIELDS  # noqa: E402

GOALS = {"finished": 99, "complete": 60, "unknown": 15, "half": 10, "ninety": 60}


def share(part, whole):
    return 100 * part / whole if whole else None


def numbers(runs):
    """The numbers of some runs; those that were not fetched do not count."""
    ran = [r for r in runs if not r.get("fetch_failed")]
    done = [r for r in ran if r.get("rc") == 0]
    counts = [e["counts"] for r in done for e in r.get("explorations", []) if "counts" in e]
    lines = [e["lines"] for r in done for e in r.get("explorations", []) if e.get("lines")]
    cases = sum(sum(c[k] for k in ("same", "same_error", "output_changed", "branch_changed",
                                   "error_changed", "unknown", "outside_changed") if k in c) for c in counts)
    times = sorted(r["ms"] / 1000 for r in ran)
    sure = sum(any(e.get("confidence") in ("high", "medium") for e in r.get("explorations", [])) for r in done)
    return {
        "runs": len(ran),
        "finished": share(len(done), len(ran)),
        "complete": share(sum(r.get("static") == "complete" for r in done), len(done)),
        "cases": cases,
        "unknown": share(sum(c.get("unknown", 0) for c in counts), cases),
        "reached": share(sum(a for a, _ in lines), sum(b for _, b in lines)),
        "findings": share(sure, len(done)),
        "half": times[len(times) // 2] if times else None,
        "ninety": times[int(len(times) * 0.9)] if times else None,
    }


def cell(name, value):
    if value is None:
        return "-"
    text = f"{value:,}" if name in ("runs", "cases") else f"{value:.1f}"
    goal = GOALS.get(name)
    missed = goal is not None and (value < goal if name in ("finished", "complete") else value > goal)
    return f"**{text}**" if missed else text


def main(part, results):
    fields = {}
    with open(part, encoding="utf-8") as f:
        for r in csv.DictReader(f, delimiter="\t"):
            fields[f"{r['repository'].replace('/', '__')}-{r['commit'][:8]}"] = r["field"]
    runs = defaultdict(list)
    for path in glob.glob(os.path.join(results, "res", "*.json")):
        field = fields.get(os.path.basename(path)[:-5])
        if field:
            with open(path, encoding="utf-8") as f:
                try:
                    runs[field].append(json.load(f))
                except ValueError:  # being written
                    pass
    print("| Field | Runs | Finished, % | Complete, % | Cases | UNKNOWN, % | Changed statements run, % "
          "| With findings, % | Half within, s | 90% within, s |")
    print("|---|---|---|---|---|---|---|---|---|---|")
    order = [f for f in FIELDS if f in runs]
    for field, some in [*((f, runs[f]) for f in order), ("**All**", [r for f in order for r in runs[f]])]:
        n = numbers(some)
        print(f"| {field} | " + " | ".join(cell(k, v) for k, v in n.items()) + " |")


if __name__ == "__main__":
    main(*sys.argv[1:3])
