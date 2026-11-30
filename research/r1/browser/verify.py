"""Check browser results against the oracle and require both engines to agree.

Usage: python3 -I verify.py <browser-report.json>
"""
import json
import sys

ORACLE = {0.30: ([30.0, 70.0, 10, 82.0], [20.0, 80.0, 0, 82.0]), 0.40: ([40.0, 60.0, 10, 72.0], [20.0, 80.0, 0, 82.0]),
          0.10: ([10.0, 90.0, 0, 92.0], [10.0, 90.0, 0, 92.0]), 0.25: ([25.0, 75.0, 10, 87.0], [20.0, 80.0, 0, 82.0])}


def cell(events, func, kind, label):
    for e in reversed(events):
        if e[0] == func and e[1] == kind and e[4] == label:
            return (e[5], e[6])
    return None


def main():
    report = json.load(open(sys.argv[1]))
    res, ok = report["results"], True
    for engine in ("evaluator", "monty"):
        for run in res[engine]["runs"]:
            want = ORACLE[round(run["discount"], 2)][0 if run["version"] == "before" else 1]
            got = [cell(run["events"], "shop.pricing.calculate_discount", "return", ""),
                   cell(run["events"], "shop.orders.calculate_total", "return", ""),
                   cell(run["events"], "shop.orders.create_order", "assign", "shipping"),
                   (run["outcome"].get("type"), run["outcome"].get("repr"))]
            exp = [("float", repr(want[0])), ("float", repr(want[1])), ("int", repr(want[2])), ("float", repr(want[3]))]
            if got != exp:
                ok = False
                print("MISMATCH", engine, run["discount"], run["version"], got, exp)
    for a, b in zip(res["evaluator"]["runs"], res["monty"]["runs"]):
        if a["events"] != b["events"] or a["outcome"] != b["outcome"]:
            ok = False
            print("ENGINES DIFFER", a["discount"], a["version"])
    print("blocked requests:", len(report["blocked"]), "console errors:", len(report["consoleErrors"]))
    print("busy loop:", res["busy"])
    print("PASS" if ok and not report["blocked"] else "FAIL")
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
