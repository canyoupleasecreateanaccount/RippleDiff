#!/usr/bin/env python3
"""Print the findings of a RippleDiff run compactly, for an agent to check.

Usage: python3 -I findings.py <report dir or analysis.json> [--cases N] [--json]

Reads only analysis.json (standard library, Python 3.9+). It lists the
changed symbols, every explored function whose output, branch or exception
differs between the versions with up to N sample cases (inputs, stub values,
both results) and the values tried, the cases whose results could not be
compared, how many cases are UNKNOWN and why, and the functions that were
not explored. With --json it prints the same as one JSON object.
"""

import argparse
import collections
import json
import os
import sys


def load(path):
    if os.path.isdir(path):
        path = os.path.join(path, "analysis.json")
    with open(path, encoding="utf-8") as f:
        return json.load(f)


def args(values):
    return ", ".join("%s=%s" % (k, v["repr"]) for k, v in values.items()) or "none"


def incomparable(case):
    """Unknown, but both versions returned: values from outside calls made
    with different arguments, so a change in what is sent outside."""
    b, a = case["before"], case["after"]
    return (case["unknown"] and b["status"] == "VALUE" and a["status"] == "VALUE"
            and (b.get("result") or {}).get("repr") != (a.get("result") or {}).get("repr"))


def tried(entry, limit=12):
    out = {}
    for d in entry.get("dimensions", []):
        vals = [v["repr"] for v in d["values"]]
        more = len(vals) - limit
        out[d["name"]] = ", ".join(vals[:limit]) + (" … (%d more)" % more if more > 0 else "")
    return out


def sample(c):
    return {
        "kind": kind(c) if differs(c) else "not comparable",
        "inputs": args(c["inputs"]),
        "stubs": args(c["stubs"]) if c["stubs"] else "",
        "before": result(c["before"]),
        "after": result(c["after"]),
        "relies_on_outside_code": c["external"],
        # How much the made-up values decide, and what differs when both
        # results print alike (absent before schema 0.8).
        "confidence": c.get("confidence"),
        "confidence_reason": c.get("confidence_reason"),
        "difference": c.get("difference"),
    }


def outside_changes(e, most):
    """How the versions use outside code differently, with the cases of each."""
    seen = collections.Counter(
        c.get("difference") or "?" for c in e["cases"] if c.get("outside_changed")
    )
    return [{"difference": d, "cases": n} for d, n in seen.most_common(most)]


def differs(case):
    return case["output_changed"] or case["branch_changed"] or case["error_changed"]


RANK = {"high": 0, "medium": 1, "low": 2}


def rank(case):
    return RANK.get(case.get("confidence"), 3)


def kind(case):
    if case["error_changed"]:
        return "error changed"
    if case["output_changed"]:
        return "output changed"
    return "branch changed"


def result(side):
    status = side["status"]
    if status == "VALUE":
        value = side.get("result") or {}
        return "returns " + value.get("repr", "?")
    if status == "ERROR":
        return "raises " + (side.get("reason") or "?")
    if status == "ABSENT":
        return "absent in this version"
    return "UNKNOWN (" + (side.get("reason") or "?") + ")"


def reason_key(reason):
    """Group unknown reasons: drop the quoted names that vary per case."""
    out, quoted = [], False
    for ch in reason or "?":
        if ch == "'":
            quoted = not quoted
            out.append("'…'" if quoted else "")
        elif not quoted:
            out.append(ch)
    return "".join(out)[:160]


def summarize(report, max_cases):
    comp = report["comparison"]
    explored = [e for e in report["explorations"] if not e.get("skipped")]
    skipped = [e for e in report["explorations"] if e.get("skipped")]
    cases = [c for e in explored for c in e["cases"]]
    unknown = sum(1 for c in cases if c["unknown"])
    external = sum(1 for c in cases if c["external"] and not c["unknown"])
    reasons = collections.Counter()
    for c in cases:
        if c["unknown"]:
            for side in (c["before"], c["after"]):
                if side["status"] == "UNKNOWN":
                    reasons[reason_key(side.get("reason"))] += 1
                    break
    findings = []
    for e in explored:
        hits = [c for c in e["cases"] if differs(c)]
        if not hits:
            continue
        picked, seen = [], set()
        hits.sort(key=rank)  # the most trusted first
        for c in hits:  # one of each kind first, then the rest in order
            if kind(c) not in seen:
                seen.add(kind(c))
                picked.append(c)
        picked += [c for c in hits if c not in picked]
        findings.append({
            "entry": e["entry"],
            "counts": {k: v for k, v in e["counts"].items() if v},
            "cases_total": len(e["cases"]),
            "differing": len(hits),
            "confidence": hits[0].get("confidence"),
            "samples": [sample(c) for c in picked[:max_cases]],
            "tried": tried(e),
        })
    findings.sort(key=lambda f: (RANK.get(f["confidence"], 3), -f["differing"]))
    opaque = []
    for e in explored:
        hits = [c for c in e["cases"] if incomparable(c)]
        if hits:
            opaque.append({
                "entry": e["entry"],
                "count": len(hits),
                "cases_total": len(e["cases"]),
                "samples": [sample(c) for c in hits[:max_cases]],
            })
    outside = []
    for e in explored:
        # Absent before schema 0.9.
        n = e["counts"].get("outside_changed", 0)
        if n:
            outside.append({
                "entry": e["entry"],
                "count": n,
                "cases_total": len(e["cases"]),
                "changes": outside_changes(e, max_cases),
            })
    changed = {s["symbol"] for s in report["changed_symbols"]}
    unresolved = []
    for snap in ("before", "after"):
        for u in report["snapshots"][snap].get("unresolved_calls", []):
            src = (u.get("callsite") or {}).get("source") or {}
            unresolved.append("%s: %s line %s in %s (%s)" % (
                snap, src.get("path", "?"), src.get("start_line", "?"),
                u["caller"].split(":", 2)[-1], u.get("cause", "?")))
    return {
        "before": comp["base_sha"],
        "after": comp["head_sha"],
        "mode": comp["mode"],
        "analysis": report["completeness"]["static_status"],
        "partial_reasons": report["completeness"]["reasons"],
        # Functions the change concerns / those the value flow follows fully
        # (absent before schema 0.8).
        "flow_followed": report["completeness"].get("flow"),
        "changed": [
            "%s (%s, %s)" % (s["symbol"], s["kind"].lower(), s["status"].lower())
            for s in report["changed_symbols"]
        ],
        "explored_functions": len(explored),
        "cases": len(cases),
        "unknown": unknown,
        "unknown_share": round(unknown / len(cases), 3) if cases else None,
        "unknown_or_external_share": round((unknown + external) / len(cases), 3) if cases else None,
        "top_unknown_reasons": reasons.most_common(8),
        "unresolved_calls": unresolved,
        "findings": findings,
        "outside_code_used_differently": outside,
        "not_comparable": opaque,
        "new_code": [
            {"entry": e["entry"], "notes": e.get("notes", []), "tried": tried(e)}
            for e in explored if e.get("new_code")
        ],
        "explored_without_difference": [
            {"entry": e["entry"], "unknown": e["counts"]["unknown"], "cases": len(e["cases"]),
             "tried": tried(e)}
            for e in explored
            if not e.get("new_code")
            and not any(differs(c) or incomparable(c) or c.get("outside_changed") for c in e["cases"])
        ],
        # Absent before schema 1.0.
        "likely_errors": [
            {k: e[k] for k in ("path", "line", "function", "error", "cases")}
            for e in report.get("likely_errors", [])
        ],
        # Functions with changed statements no case ran, those of which no
        # case ran any first.
        "changed_lines_not_run": sorted(
            (n for n in map(not_run, explored) if n), key=lambda n: (n["ran"] > 0, n["entry"])),
        "changed_inputs_tried": {
            e["entry"]: tried(e) for e in explored if e["entry"] in changed
        },
        "same_code": [e["entry"] for e in skipped if e.get("same_code")],
        "not_explored": [
            "%s: %s" % (e["entry"], e["skipped"]) for e in skipped if not e.get("same_code")
        ],
        "not_explored_notes": {
            e["entry"]: e["notes"] for e in skipped if e.get("notes") and not e.get("same_code")
        },
    }


def not_run(e):
    """The changed lines no case ran, by version (absent before schema 1.0)."""
    lines = e.get("changed_lines")
    if not lines or not lines["not_run"]:
        return None
    where = ["%s %s:%s%s" % (l["version"], l["function"], l["start"],
                             "-%s" % l["end"] if l["end"] != l["start"] else "")
             for l in lines["not_run"]]
    return {"entry": e["entry"], "ran": lines["ran"], "statements": lines["statements"], "lines": where}


def show_sample(c):
    print("  - %s: %s%s" % (c["kind"], c["inputs"], "; stubs " + c["stubs"] if c["stubs"] else ""))
    print("      before: " + c["before"])
    print("      after:  " + c["after"])
    if c["difference"]:
        print("      what differs: " + c["difference"])
    if c["confidence"]:
        print("      confidence: %s%s" % (
            c["confidence"], " (%s)" % c["confidence_reason"] if c["confidence_reason"] else ""))
    if c["relies_on_outside_code"]:
        print("      (relies on code outside the repository: stub values are assumptions)")


def show(s):
    print("RippleDiff: before %s -> after %s (%s), analysis %s"
          % (s["before"][:12], s["after"][:12], s["mode"], s["analysis"]))
    for r in s["partial_reasons"]:
        print("  partial: " + r)
    for u in s["unresolved_calls"]:
        print("  unresolved call: " + u)
    print("\nChanged symbols (%d):" % len(s["changed"]))
    for c in s["changed"]:
        print("  " + c)
    if s["cases"]:
        print("\nExplored %d function(s), %d case(s); UNKNOWN %d (%.1f%%; %.1f%% counting cases that rely on code outside the repository)"
              % (s["explored_functions"], s["cases"], s["unknown"],
                 100 * s["unknown_share"], 100 * s["unknown_or_external_share"]))
    else:
        print("\nNothing explored (run with --explore).")
    if s["likely_errors"]:
        print("\nLikely errors in the new version (%d; the line itself is the cause, not the input; check these first):" % len(s["likely_errors"]))
        for e in s["likely_errors"]:
            print("  %s:%s in %s: %s (%d cases)" % (e["path"], e["line"], e["function"], e["error"], e["cases"]))
    print("\nFindings (%d function(s) with a difference; a case can count in more than one kind):" % len(s["findings"]))
    for f in s["findings"]:
        print("\n* %s: %d of %d cases differ %s" % (f["entry"], f["differing"], f["cases_total"], f["counts"]))
        for c in f["samples"]:
            show_sample(c)
        for name, vals in f["tried"].items():
            print("    tried %s: %s" % (name, vals))
    if s["outside_code_used_differently"]:
        print("\nCode outside the repository used differently (what it gives is not known, so the results are not compared; check that each change is intended):")
        for f in s["outside_code_used_differently"]:
            print("\n* %s: %d of %d cases" % (f["entry"], f["count"], f["cases_total"]))
            for c in f["changes"]:
                print("  - %s (%d cases)" % (c["difference"], c["cases"]))
    if s["not_comparable"]:
        print("\nNot comparable (both versions returned values from outside calls with different arguments; check what is sent outside):")
        for f in s["not_comparable"]:
            print("\n* %s: %d of %d cases" % (f["entry"], f["count"], f["cases_total"]))
            for c in f["samples"]:
                show_sample(c)
    if s["new_code"]:
        print("\nNew code, run alone (nothing to compare; check whether each exception is the contract or a bug):")
        for q in s["new_code"]:
            print("\n* " + q["entry"])
            for n in q["notes"]:
                print("    " + n)
            for name, vals in q["tried"].items():
                print("    tried %s: %s" % (name, vals))
    if s["explored_without_difference"]:
        print("\nExplored without a difference:")
        for q in s["explored_without_difference"]:
            print("  %s: %d of %d unknown" % (q["entry"], q["unknown"], q["cases"]))
            for name, vals in q["tried"].items():
                print("    tried %s: %s" % (name, vals))
    if s["changed_lines_not_run"]:
        print("\nChanged lines no case ran (nothing above is about them; review them by reading):")
        for q in s["changed_lines_not_run"]:
            print("  %s: %d of %d changed statements ran; not run: %s" % (
                q["entry"], q["ran"], q["statements"], ", ".join(q["lines"])))
    if s["top_unknown_reasons"]:
        print("\nTop UNKNOWN reasons:")
        for reason, n in s["top_unknown_reasons"]:
            print("  %5d  %s" % (n, reason))
    if s["same_code"]:
        print("\nNot run, the code they run is the same in both versions (%d): %s"
              % (len(s["same_code"]), ", ".join(s["same_code"][:20])
                 + (" ..." if len(s["same_code"]) > 20 else "")))
    if s["not_explored"]:
        print("\nNot explored (%d):" % len(s["not_explored"]))
        for k in s["not_explored"]:
            print("  " + k)
            for n in s["not_explored_notes"].get(k.split(": ", 1)[0], []):
                print("      " + n)


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("path", help="report directory or analysis.json")
    ap.add_argument("--cases", type=int, default=4, help="sample cases per function (default 4)")
    ap.add_argument("--json", action="store_true", help="print JSON")
    args = ap.parse_args()
    try:
        s = summarize(load(args.path), args.cases)
    except (OSError, ValueError, KeyError) as e:
        print("cannot read the report: %s" % e, file=sys.stderr)
        return 2
    if args.json:
        json.dump(s, sys.stdout, indent=2, ensure_ascii=False)
        print()
    else:
        show(s)
    return 0


if __name__ == "__main__":
    sys.exit(main())
