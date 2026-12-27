"""keep.py RES OUT.jsonl.xz [--full DIR]: the results of a run, small enough for Git.

RES is the `res` directory of a run of run.sh. The file has one line per
commit: exit code, time, static status with its reasons, and for every
explored function its name, case counts and, when an output or error
changed, the best confidence of such a case (read from the reports in
--full DIR when the summaries do not have it). compare.py reads it like a
`res` directory.

Left out on purpose: sample inputs, results and quoted source, which are the
analyzed project's code, logs, and the number of secrets, which would point
at a leak in someone's repository.
"""
import glob
import gzip
import json
import lzma
import os
import re
import sys

res, out = sys.argv[1:3]
full = sys.argv[sys.argv.index("--full") + 1] if "--full" in sys.argv else None
FIELDS = ["repo", "sha", "src", "root", "rc", "ms", "fetch_failed", "static", "changed", "unresolved", "config_changes"]
LEVELS = ["high", "medium", "low"]


def confidences(rid):
    """The best confidence of the changed cases of each function."""
    path = os.path.join(full, rid + ".json.gz") if full else ""
    if not os.path.exists(path):
        return {}
    best = {}
    for e in json.load(gzip.open(path)).get("explorations", []):
        levels = {k.get("confidence") for k in e.get("cases") or [] if k.get("output_changed") or k.get("error_changed")}
        best[e["entry"]] = next((x for x in LEVELS if x in levels), None)
    return best


def reason(text):
    """A reason without names and quoted source."""
    text = text if isinstance(text, str) else json.dumps(text)
    return re.sub(r"\s*\([^()]*\)", "", re.sub(r"`[^`]*`", "`...`", text))[:200]


def line(path):
    r = json.load(open(path))
    s = {k: r[k] for k in FIELDS if k in r}
    s["partial"] = [reason(p) for p in r.get("partial") or []]
    known = None
    s["explorations"], s["not_run"] = [], 0
    for e in r.get("explorations") or []:
        if "counts" not in e:
            s["not_run"] += 1
            continue
        d = {"entry": e["entry"], "cases": e["cases"], "counts": {k: n for k, n in e["counts"].items() if n}}
        if e.get("new_code"):
            d["new_code"] = True
        if d["counts"].get("output_changed") or d["counts"].get("error_changed"):
            if "confidence" not in e and known is None:
                known = confidences(os.path.basename(path)[:-5])
            c = e.get("confidence") or (known or {}).get(e["entry"])
            if c:
                d["confidence"] = c
        s["explorations"].append(d)
    return json.dumps(s, separators=(",", ":"), ensure_ascii=False)


paths = sorted(glob.glob(os.path.join(res, "*.json")))
with lzma.open(out, "wt", preset=9 | lzma.PRESET_EXTREME, encoding="utf-8") as f:
    for p in paths:
        f.write(line(p) + "\n")
print(f"{len(paths)} commits, {os.path.getsize(out) / 1e6:.1f} MB")
