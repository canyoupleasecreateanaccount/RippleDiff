"""compare.py NAME=RUN ... [--groups] [--partial] [--findings]: compare runs.

Each RUN is the `res` directory of a run of run.sh or a file keep.py wrote
(results/*.jsonl.xz). Prints Markdown tables: every commit, each pilot group
(--groups), and the commits every run finished. With --partial, also what
made the reports partial. With --findings, the functions with a changed
output or error in the first run and none in the last, with what the last
run says about them.
"""
import collections
import glob
import json
import lzma
import os
import statistics
import sys

KEYS = ["same", "same_error", "output_changed", "branch_changed", "error_changed", "outside_changed", "unknown", "external"]
sets = []


def kept(path):
    """The runs of a file keep.py wrote, by id."""
    with lzma.open(path, "rt", encoding="utf-8") as f:
        rs = [json.loads(line) for line in f]
    return {"%s-%s" % (r["repo"].replace("/", "__"), r["sha"][:8]): r for r in rs}


for a in sys.argv[1:]:
    if a.startswith("--"):
        continue
    name, d = a.split("=", 1)
    if os.path.isfile(d):
        sets.append((name, kept(d)))
        continue
    rs = {}
    for f in glob.glob(os.path.join(d, "*.json")):
        try:
            rs[os.path.basename(f)[:-5]] = json.load(open(f))
        except Exception:
            continue
    sets.append((name, rs))
pilot = {}
for _, rs in sets:
    for rid, r in rs.items():
        pilot.setdefault(rid, r.get("src", "?"))


def metrics(rs, ids):
    m = collections.Counter()
    ms = []
    for rid in ids:
        r = rs.get(rid)
        if r is None:
            continue
        m["runs"] += 1
        if r.get("fetch_failed"):
            m["fetch"] += 1
            continue
        rc = r["rc"]
        m["rc%d" % rc if rc in (0, 2, 3, 124, 137) else "rc_other"] += 1
        ms.append(r["ms"])
        if r.get("static"):
            m["st_" + r["static"]] += 1
        m["secrets"] += r.get("secrets", 0)
        m["has_secrets"] += "secrets" in r
        m["config"] += sum((r.get("config_changes") or {}).values())
        ex = r.get("explorations") or []
        if not any("counts" in e for e in ex):
            m["noexp"] += 1
        found = False
        for e in ex:
            if "skipped" in e:
                continue
            m["explored"] += 1
            m["cases"] += e.get("cases", 0)
            for k in KEYS:
                m[k] += e["counts"].get(k, 0)
            found |= bool(e["counts"].get("output_changed") or e["counts"].get("error_changed"))
        m["find_runs"] += found
    ms.sort()
    m["med"] = statistics.median(ms) / 1000 if ms else 0
    m["p90"] = ms[int(0.9 * (len(ms) - 1))] / 1000 if ms else 0
    m["total_h"] = sum(ms) / 3.6e6
    return m


def pct(a, b):
    return f"{100 * a / b:.1f}%" if b else "-"


def status(m, key):
    total = m["st_complete"] + m["st_partial"]
    return "%d (%s)" % (m[key], pct(m[key], total))


ROWS = [
    ("runs", lambda m: m["runs"]),
    ("finished (exit 0)", lambda m: m["rc0"]),
    ("timed out", lambda m: m["rc124"]),
    ("killed (memory)", lambda m: m["rc137"]),
    ("other exit codes", lambda m: m["rc2"] + m["rc3"] + m["rc_other"]),
    ("**complete**", lambda m: "**" + status(m, "st_complete") + "**"),
    ("partial", lambda m: status(m, "st_partial")),
    ("median / p90, s", lambda m: f"{m['med']:.1f} / {m['p90']:.0f}"),
    ("analysis time, h", lambda m: f"{m['total_h']:.1f}"),
    ("functions explored", lambda m: m["explored"]),
    ("cases", lambda m: m["cases"]),
    ("**UNKNOWN**", lambda m: "**" + pct(m["unknown"], m["cases"]) + "**"),
    ("same", lambda m: m["same"]),
    ("same_error", lambda m: m["same_error"]),
    ("output_changed", lambda m: m["output_changed"]),
    ("error_changed", lambda m: m["error_changed"]),
    ("runs with findings", lambda m: m["find_runs"]),
    ("runs without exploration", lambda m: m["noexp"]),
    ("secrets found", lambda m: m["secrets"] if m["has_secrets"] else "not kept"),
    ("configuration changes", lambda m: m["config"]),
]


def table(title, ids):
    ms = [(n, metrics(rs, ids)) for n, rs in sets]
    print(f"\n#### {title}\n")
    print("| | " + " | ".join(n for n, _ in ms) + " |")
    print("|---|" + "---|" * len(ms))
    for label, f in ROWS:
        print(f"| {label} | " + " | ".join(str(f(m)) for _, m in ms) + " |")


CATS = [
    ("writes", "changed values are written"),
    ("unresolved names", "unresolved targets use the name"),
    ("PyCG not narrowed", "PyCG could not narrow"),
    ("files not analyzed", "could not be analyzed"),
    ("source root", "source root does not match"),
]


def partial(ids):
    print(f"\n#### What made reports partial ({len(ids)} commits with a status in every run)\n")
    print("| | " + " | ".join(n for n, _ in sets) + " |")
    print("|---|" + "---|" * len(sets))
    rows = {}
    for n, rs in sets:
        c = collections.Counter()
        for rid in ids:
            r = rs[rid]
            if r["static"] == "complete":
                c["complete"] += 1
                continue
            c["partial"] += 1
            text = [p if isinstance(p, str) else json.dumps(p) for p in r.get("partial", [])]
            hit = [k for k, s in CATS if any(s in t for t in text)]
            for k in hit:
                c[k] += 1
            if len(hit) == 1:
                c["only " + hit[0]] += 1
            if not hit:
                c["other"] += 1
        rows[n] = c
    keys = ["complete", "partial"] + [x for k, _ in CATS for x in (k, "only " + k)] + ["other"]
    for k in keys:
        print(f"| {k} | " + " | ".join(f"{rows[n][k]} ({pct(rows[n][k], len(ids))})" for n, _ in sets) + " |")


everything = set().union(*[set(rs) for _, rs in sets])
table("Every commit", everything)
if "--groups" in sys.argv:
    groups = collections.defaultdict(set)
    for rid in everything:
        groups[pilot.get(rid, "?")].add(rid)
    for g in sorted(groups):
        table(g, groups[g])
common = {
    rid
    for rid in everything
    if all(rs.get(rid) and not rs[rid].get("fetch_failed") and rs[rid]["rc"] == 0 for _, rs in sets)
}
table(f"Commits every run finished ({len(common)})", common)
if "--partial" in sys.argv:
    partial({rid for rid in everything if all(rs.get(rid, {}).get("static") for _, rs in sets)})


def findings(r):
    """The explored functions of a run, and those with a finding."""
    ex = {e["entry"]: e for e in r.get("explorations") or [] if "counts" in e and not e.get("new_code")}
    return ex, {n for n, e in ex.items() if e["counts"].get("output_changed") or e["counts"].get("error_changed")}


if "--findings" in sys.argv:
    (old, first), (new, last) = sets[0], sets[-1]
    lost, gained, both = [], 0, 0
    for rid in sorted(common):
        _, a = findings(first[rid])
        ex, b = findings(last[rid])
        both += len(a & b)
        gained += len(b - a)
        for n in sorted(a - b):
            c = ex[n]["counts"] if n in ex else {}
            lost.append((rid, n, ", ".join(f"{k} {c[k]}" for k in KEYS if c.get(k)) or "not run"))
    print(f"\n#### Functions with findings, {old} to {new}\n")
    print(f"in both {both}, only in {new} {gained}, only in {old} {len(lost)}\n")
    if lost:
        print(f"| Commit | Function | In {new} |\n|---|---|---|")
    for row in lost:
        print("| %s | `%s` | %s |" % row)
