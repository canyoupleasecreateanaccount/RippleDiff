"""extract.py REPO SHA PILOT ROOT RC MS OUTDIR SUMMARY FULL: summarize one run.

The summary keeps what the comparisons need: exit code and time, the static
status and its reasons, the changed symbols, the likely errors, per explored
function the case counts and the most common reasons of UNKNOWN cases, the
best confidence and a few of the cases whose output or error changed, and the
number of secrets and configuration changes found.
"""
import collections
import gzip
import json
import os
import re
import shutil
import sys

repo, sha, src, root, rc, ms, out, dst, full = sys.argv[1:10]
s = {"repo": repo, "sha": sha, "src": src, "root": root, "rc": int(rc), "ms": int(ms)}
log = out + ".log"
if os.path.exists(log):
    s["log_tail"] = open(log, errors="replace").read()[-600:]
path = os.path.join(out, "analysis.json")


def norm(reason):
    r = re.sub(r"'[^']*'", "'X'", reason or "?")
    r = re.sub(r"\b\d+\b", "N", r)
    return r[:200]


def sample(k):
    side = lambda x: (x["status"], ((x.get("result") or {}).get("repr") or x.get("reason") or "")[:200])
    return {
        "inputs": {n: v["repr"][:120] for n, v in k["inputs"].items()},
        "stubs": {n: v["repr"][:80] for n, v in list(k["stubs"].items())[:8]},
        "before": side(k["before"]),
        "after": side(k["after"]),
        "external": k["external"],
    }


if os.path.exists(path):
    a = json.load(open(path))
    c = a.get("completeness", {})
    s["static"] = c.get("static_status")
    s["partial"] = c.get("reasons", [])
    s["notes"] = c.get("notes", [])
    s["changed"] = len(a.get("changed_symbols", []))
    s["symbols"] = {x["symbol"]: x["status"] for x in a.get("changed_symbols", [])}
    s["likely_errors"] = [{k: e[k] for k in ("function", "path", "line", "error", "cases")} for e in a.get("likely_errors", [])]
    s["unresolved"] = sum(len(a["snapshots"][k].get("unresolved_calls", [])) for k in ("before", "after"))
    s["secrets"] = len(a.get("secrets", []))
    s["config_changes"] = collections.Counter(x["category"] for x in a.get("config_changes", []))
    keep = False
    ex = []
    for e in a.get("explorations", []):
        d = {"entry": e["entry"]}
        if e.get("new_code"):
            d["new_code"] = True
        if e.get("notes"):
            d["notes"] = e["notes"][:12]
        if e.get("changed_lines"):
            d["lines"] = [e["changed_lines"]["ran"], e["changed_lines"]["statements"]]
        if e.get("skipped"):
            d["skipped"] = norm(e["skipped"])
        else:
            d["counts"] = e["counts"]
            d["cases"] = len(e["cases"])
            reasons, rules = collections.Counter(), collections.Counter()
            for k in e["cases"]:
                if not k["unknown"]:
                    continue
                if k.get("unknown_reason"):
                    rules[norm(k["unknown_reason"])] += 1
                rs = [x.get("reason") for x in (k["before"], k["after"]) if x["status"] == "UNKNOWN"]
                if rs:
                    reasons[norm(rs[0])] += 1
                elif k["before"]["status"] == "VALUE" and k["after"]["status"] == "VALUE":
                    reasons["<both returned: not comparable or rule>"] += 1
                else:
                    reasons["<rule: %s/%s>" % (k["before"]["status"], k["after"]["status"])] += 1
            d["unknown_reasons"] = reasons.most_common(8)
            d["unknown_rules"] = rules.most_common(8)
            if e["counts"]["output_changed"] or e["counts"]["error_changed"]:
                keep = True
                levels = {k.get("confidence") for k in e["cases"] if k["output_changed"] or k["error_changed"]}
                d["confidence"] = next((x for x in ("high", "medium", "low") if x in levels), None)
                d["samples"] = [sample(k) for k in e["cases"] if k["output_changed"] or k["error_changed"]][:3]
        ex.append(d)
    s["explorations"] = ex
    if keep or os.path.getsize(path) < 5_000_000:
        with open(path, "rb") as fi, gzip.open(full, "wb") as fo:
            shutil.copyfileobj(fi, fo)
json.dump(s, open(dst, "w"))
