"""known.py LATER OUT [--list KIND | --each]: what the reports of the known regressions
of the corpus say about the code that a later commit had to repair.

LATER is what later.py wrote, OUT what run.sh of the pilot base wrote. Per
regression, the first of these that holds for a function both commits change:

  error      an error only the new version gives, or a likely error in it
  result     another result, state or way through the function
  outside    code outside the repository is used differently
  elsewhere  one of these, but only in another function of the report
  unknown    cases, none of which could be compared
  same       cases, all with the same result in both versions
  not run    no case of the function (skipped, or not in the report)
  new        all such functions are new: there is nothing to compare with
  other      the later commit changes no function that the pull request does
  no report  the run did not finish

--list names the regressions of one kind, --each prints a row for each one.
"""
import collections
import json
import os
import re
import sys

SKIP = re.compile(  # as in pick.py
    r"(^|/)(tests?|testing|docs?|examples?|samples?|benchmarks?|migrations|vendor|vendored|_vendor|third_party|node_modules|site-packages)/"
    r"|(^|/)(test_[^/]*|[^/]*_test|conftest|setup|_version|versioneer|conf)\.py$|_pb2(_grpc)?\.py$")
KINDS = ["error", "result", "outside", "elsewhere", "unknown", "same", "not run", "new", "other", "no report"]


def of(symbol, path, function):
    """Whether `symbol` of a report is `function` of the file, or a function
    around it."""
    module = path.removesuffix(".py").removesuffix("/__init__").replace("/", ".")
    parts = function.split(".")
    for n in range(len(parts), 0, -1):
        end = "." + ".".join(parts[:n])
        if symbol.endswith(end):
            at = symbol[: -len(end)]
            if module == at or module.endswith("." + at):
                return True
    return False


def kind(report, later):
    if report is None or report.get("explorations") is None or report.get("rc") not in (0, 1):
        return "no report"
    repaired = [(p, f) for p, fs in later["functions"].items() if not SKIP.search(p) for f in fs]
    mine = lambda symbol: any(of(symbol, p, f) for p, f in repaired)
    runs = report["explorations"]
    seen = collections.Counter()
    for where, chosen in (("in", True), ("out", False)):
        for e in runs:
            c = e.get("counts")
            if not c or mine(e["entry"]) != chosen:
                continue
            seen[where, "error"] += c["error_changed"]
            seen[where, "result"] += c["output_changed"] + c["branch_changed"]
            seen[where, "outside"] += c["outside_changed"]
            seen[where, "same"] += c["same"] + c["same_error"]
            seen[where, "unknown"] += c["unknown"]
        for e in report["likely_errors"]:
            symbol = e.get("symbol") or e.get("function") or "" if isinstance(e, dict) else str(e)
            seen[where, "error"] += mine(symbol) == chosen
    for k in ("error", "result", "outside"):
        if repaired and seen["in", k]:
            return k
    if not repaired:
        return "other"
    if any(seen["out", k] for k in ("error", "result", "outside")):
        return "elsewhere"
    status = [s for symbol, s in report["symbols"].items() if mine(symbol)]
    if status and all(s == "ADDED" for s in status):
        return "new"
    if seen["in", "same"]:
        return "same"
    return "unknown" if seen["in", "unknown"] else "not run"


def main():
    later, out = sys.argv[1:3]
    listed = sys.argv[4] if sys.argv[3:4] == ["--list"] else None
    each = sys.argv[3:4] == ["--each"]
    table, failed = collections.defaultdict(collections.Counter), 0
    for name in sorted(os.listdir(later)):
        if not name.endswith(".json"):
            continue
        told = json.load(open(os.path.join(later, name)))
        if "failed" in told:
            failed += 1
            continue
        try:
            report = json.load(open(os.path.join(out, "res", name)))
        except FileNotFoundError:
            continue
        k = kind(report, told)
        table[told["how"]][k] += 1
        if each:
            print(told["repo"], told["sha"], told["how"], told["by"], k, sep="\t")
        if k == listed:
            print(told["how"], name[:-5], told["by"][:8], json.dumps(told["functions"])[:300], sep="\t")
    if each:
        return
    print("| | " + " | ".join(table) + " | all |")
    total = sum(table.values(), collections.Counter())
    for k in ["runs", *KINDS]:
        row = []
        for c in [*table.values(), total]:
            n = sum(c.values())
            row.append(str(n) if k == "runs" else f"{c[k]} ({100 * c[k] / max(n, 1):.0f}%)")
        print(f"| {k} | " + " | ".join(row) + " |")
    print(f"{failed} without a later commit")


if __name__ == "__main__":
    main()
