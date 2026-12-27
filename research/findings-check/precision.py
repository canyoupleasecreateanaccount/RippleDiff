"""Precision of RippleDiff's findings on the hand-checked sample.

    python3 research/findings-check/precision.py RUN_DIR [labels.tsv]

RUN_DIR is the output of research/pilot-base/run.sh over the commits of
labels.tsv (res/<id>.json, and full/<id>.json.gz for runs with findings).
For each labelled function it says whether the run still finds a changed
output or error there (a case not unknown), with the best confidence of
those cases, and prints the share of real findings (REAL or BUG) by that
confidence. It only reads the reports.
"""

import collections
import gzip
import json
import os
import sys

RANK = {"high": 3, "medium": 2, "low": 1}


def load_labels(path):
    rows = []
    with open(path) as f:
        header = f.readline().rstrip("\n").split("\t")
        for line in f:
            rows.append(dict(zip(header, line.rstrip("\n").split("\t"))))
    return rows


def run_id(repo, commit):
    return f"{repo.replace('/', '__')}-{commit[:8]}"


THROUGH = "a nested function: explored through "


def entry_of(explorations, entry):
    """The labelled function, or the one that returns it when Explore
    explores it through that one (its cases call what it returned)."""
    for e in explorations:
        if e["entry"] == entry and (e.get("skipped") or "").startswith(THROUGH):
            return e["skipped"][len(THROUGH):]
    return entry


def finding(run_dir, row):
    """('kept', best confidence) / ('gone', None) / ('no run', None)."""
    rid = run_id(row["repository"], row["commit"])
    full = os.path.join(run_dir, "full", rid + ".json.gz")
    if os.path.exists(full):
        with gzip.open(full) as f:
            data = json.load(f)
        entry = entry_of(data.get("explorations", []), row["entry"])
        for e in data.get("explorations", []):
            if e["entry"] != entry:
                continue
            changed = [
                c
                for c in e["cases"]
                if (c.get("output_changed") or c.get("error_changed")) and not c.get("unknown")
            ]
            if not changed:
                return "gone", None
            best = max(RANK.get(c.get("confidence"), 0) for c in changed)
            return "kept", {3: "high", 2: "medium", 1: "low", 0: "none"}[best]
        return "gone", None
    # Without the full report (no finding anywhere in the run, or too large):
    # the summary's counts say whether the function has a finding.
    res = os.path.join(run_dir, "res", rid + ".json")
    if not os.path.exists(res):
        return "no run", None
    with open(res) as f:
        summary = json.load(f)
    if summary.get("rc") != 0:
        return "no run", None
    entry = entry_of(summary.get("explorations", []), row["entry"])
    for e in summary.get("explorations", []):
        if e["entry"] == entry:
            c = e.get("counts") or {}
            if c.get("output_changed") or c.get("error_changed"):
                return "kept", "none"
    return "gone", None


def main():
    run_dir = sys.argv[1]
    labels = sys.argv[2] if len(sys.argv) > 2 else os.path.join(os.path.dirname(__file__), "labels.tsv")
    rows = load_labels(labels)
    real = lambda r: r["label"] in ("REAL", "BUG")
    states = collections.Counter()
    by_conf = collections.defaultdict(list)
    for r in rows:
        state, conf = finding(run_dir, r)
        states[(r["label"], state)] += 1
        if state == "kept":
            by_conf[conf].append(r)
    print("| Label | Kept | Gone | No run |")
    print("|---|---:|---:|---:|")
    for label in ("REAL", "BUG", "ARTIFACT", "WRONG", "UNCLEAR"):
        if any(k[0] == label for k in states):
            print(f"| {label} | {states[(label, 'kept')]} | {states[(label, 'gone')]} | {states[(label, 'no run')]} |")
    print()
    print("| Best confidence | Findings | Real | Precision |")
    print("|---|---:|---:|---:|")
    kept = []
    for conf in ("high", "medium", "low", "none"):
        sub = by_conf.get(conf, [])
        kept += sub
        if sub:
            n = sum(map(real, sub))
            print(f"| {conf} | {len(sub)} | {n} | {n / len(sub):.0%} |")
    if kept:
        n = sum(map(real, kept))
        print(f"| all | {len(kept)} | {n} | {n / len(kept):.0%} |")


if __name__ == "__main__":
    main()
