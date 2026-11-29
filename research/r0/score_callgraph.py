"""Score call-graph tools against fixtures/checkout/expected.json.

Usage: python3 -I score_callgraph.py <tool> <binary> <fixture-repo> <out-dir>

<tool> is one of:
  pycg-rs  github.com/nwyin/pycg-rs   ("uses" edges; module-level import
           references are reported separately, not scored as calls)
  pycg2    github.com/vitsalis/PyCG   (Rust engine 2.x, format pycg/1)

The fixture repo is built by fixtures/checkout/make_repo.sh. Both commits are
read with `git archive` into separate directories (no checkout of the repo),
the tool is run on each snapshot, and raw output plus a score are written to
<out-dir>. Only trusted synthetic fixtures are analyzed; nothing is executed
except the tool itself.
"""
import io
import json
import subprocess
import sys
import tarfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
EXPECTED = json.loads((ROOT / "fixtures/checkout/expected.json").read_text())


def export(repo: Path, rev: str, dest: Path) -> None:
    raw = subprocess.check_output(["git", "-C", str(repo), "archive", "--format=tar", rev])
    dest.mkdir(parents=True, exist_ok=True)
    with tarfile.open(fileobj=io.BytesIO(raw)) as tar:
        tar.extractall(dest, filter="data")


def run_tool(tool: str, binary: str, snap: Path) -> dict:
    if tool == "pycg-rs":
        cmd = [binary, "analyze", "shop", "--format", "json", "--root", "."]
    elif tool == "pycg2":
        files = sorted(str(f.relative_to(snap)) for f in snap.rglob("*.py"))
        cmd = [binary, "--package", ".", *files]
    else:
        raise SystemExit(f"unknown tool {tool}")
    out = subprocess.run(cmd, cwd=snap, capture_output=True, text=True, check=True)
    return json.loads(out.stdout)


def edges_of(tool: str, graph: dict) -> dict:
    """Return {"calls": set, "module_refs": set, "builtins": set, "callsite_locations": bool}."""
    if tool == "pycg-rs":
        names = {n["id"]: n["canonical_name"] for n in graph["nodes"]}
        kinds = {n["id"]: n["kind"] for n in graph["nodes"]}
        uses = [e for e in graph["edges"] if e["kind"] == "uses"]
        return {
            "calls": {(names[e["source"]], names[e["target"]]) for e in uses if kinds[e["source"]] != "module"},
            "module_refs": {(names[e["source"]], names[e["target"]]) for e in uses if kinds[e["source"]] == "module"},
            "builtins": set(),
            "callsite_locations": any("location" in e or "line" in e for e in uses),
            "unresolved_with_cause": False,
        }
    calls, builtins = set(), set()
    for caller, sites in graph["calls"].items():
        for site in sites:
            for callee in site["callees"]:
                (builtins if callee.startswith("<builtin>.") else calls).add(
                    (caller, callee.removeprefix("<builtin>.")))
    sites = [s for v in graph["calls"].values() for s in v]
    return {
        "calls": calls, "module_refs": set(), "builtins": builtins,
        "callsite_locations": bool(sites) and all({"line", "col", "end"} <= s.keys() for s in sites),
        "unresolved_with_cause": True,
    }


def callers_of(edges: set, target: str) -> tuple:
    direct = {a for a, b in edges if b == target}
    seen, todo = set(direct), list(direct)
    while todo:
        cur = todo.pop()
        for a, b in edges:
            if b == cur and a not in seen and a != target:
                seen.add(a)
                todo.append(a)
    return sorted(direct), sorted(seen - direct)


def score(tool: str, snapshot: str, graph: dict) -> dict:
    found = edges_of(tool, graph)
    got = found["calls"]
    want = {(e["caller"], e["callee"]) for e in EXPECTED["call_edges"]
            if snapshot in e.get("snapshots", ["before", "after"])}
    forbidden = {(e["caller"], e["callee"]) for e in EXPECTED["forbidden_edges"]}
    tp, fp, fn = got & want, got - want, want - got
    result = {
        "snapshot": snapshot,
        "true_positives": sorted(tp),
        "false_positives": sorted(fp),
        "missed": sorted(fn),
        "forbidden_present": sorted(got & forbidden),
        "precision": round(len(tp) / len(got), 3) if got else None,
        "recall": round(len(tp) / len(want), 3) if want else None,
        "module_import_refs_excluded": sorted(found["module_refs"]),
        "builtin_calls": sorted(found["builtins"]),
        "expected_builtin_calls": sorted((e["caller"], e["callee"]) for e in EXPECTED["builtin_calls"]
                                         if snapshot in e.get("snapshots", ["before", "after"])),
        "diagnostics_summary": graph.get("diagnostics", {}).get("summary"),
        "callsite_locations": found["callsite_locations"],
        "unresolved_with_cause": found["unresolved_with_cause"],
    }
    for target, exp in EXPECTED["impact_of_changed"].items():
        direct, transitive = callers_of(got, target)
        result["impact"] = {
            "target": target,
            "direct": direct, "expected_direct": exp["direct_callers"],
            "transitive": transitive, "expected_transitive": exp["transitive_callers"],
            "exact_match": direct == exp["direct_callers"] and transitive == exp["transitive_callers"],
        }
    return result


def main() -> None:
    tool, binary, repo, out = sys.argv[1], sys.argv[2], Path(sys.argv[3]), Path(sys.argv[4])
    out.mkdir(parents=True, exist_ok=True)
    results = []
    for snapshot, rev in (("before", "HEAD~1"), ("after", "HEAD")):
        snap = out / f"snapshot-{snapshot}"
        export(repo, rev, snap)
        graph = run_tool(tool, binary, snap)
        (out / f"{tool}-{snapshot}.json").write_text(json.dumps(graph, indent=2, sort_keys=True) + "\n")
        results.append(score(tool, snapshot, graph))
    (out / f"{tool}-score.json").write_text(json.dumps(results, indent=2) + "\n")
    print(json.dumps(results, indent=2))


if __name__ == "__main__":
    main()
