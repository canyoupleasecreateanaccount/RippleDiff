import json, sys, re, collections
path, repo, sha, lines, root, rc, ms, subject = sys.argv[1:9]
out = {"repo": repo, "sha": sha, "lines": int(lines), "root": root, "rc": int(rc), "ms": int(ms), "subject": subject[:120]}
try:
    a = json.load(open(path))
except Exception as e:
    out["error"] = f"no analysis: {type(e).__name__}"
    print(json.dumps(out)); sys.exit()
def norm(r):
    r = r or ""
    r = re.sub(r"'[^']*'", "'X'", r)
    r = re.sub(r"\"[^\"]*\"", '"X"', r)
    r = re.sub(r"\([^()]*\)", "(X)", r)
    r = re.sub(r"\b[\w]+(\.[\w<>#]+)+\b", "SYM", r)
    r = re.sub(r"\d+", "N", r)
    return r[:140]
out["changed"] = len(a.get("changed_symbols", []))
out["completeness"] = a.get("completeness", {}).get("status") if isinstance(a.get("completeness"), dict) else a.get("completeness")
ex = []
reasons = collections.Counter(); raw = collections.Counter(); causes = collections.Counter(); raw_causes = collections.Counter()
case_causes = collections.Counter(); case_raw = collections.Counter()
def first_cause(r):
    if " (first unknown value: " in r:
        return r.split(" (first unknown value: ", 1)[1][:-1]
    return r
for e in a.get("explorations", []):
    item = {"entry": e["entry"], "skipped": norm(e.get("skipped")) if e.get("skipped") else None, "raw_skip": (e.get("skipped") or "")[:200]}
    if not e.get("skipped"):
        item["counts"] = e["counts"]; item["n"] = len(e["cases"])
        for c in e["cases"]:
            for s in ("before", "after"):
                st = c[s]["status"]
                if st in ("UNKNOWN", "ABSENT"):
                    r = c[s].get("reason") or st
                    cause = None
                    if " (first unknown value: " in r:
                        r, cause = r.split(" (first unknown value: ", 1)
                        cause = cause[:-1]
                    reasons[norm(r)] += 1; raw[r[:200]] += 1
                    causes[norm(cause or r)] += 1; raw_causes[(cause or r)[:200]] += 1
            # One cause per case counted UNKNOWN (the first side that is).
            if c.get("unknown"):
                side = next((c[s] for s in ("before", "after") if c[s]["status"] in ("UNKNOWN", "ABSENT")), None)
                r = first_cause((side.get("reason") or side["status"]) if side else "unknown comparison")
                case_causes[norm(r)] += 1; case_raw[r[:200]] += 1
        # interesting differences
        diffs = [c for c in e["cases"] if c.get("output_changed") or c.get("error_changed")]
        item["diffs"] = [{"in": {k: v.get("repr", "")[:60] for k, v in c["inputs"].items()}, "b": (c["before"].get("result") or {}).get("repr", c["before"].get("reason", ""))[:80] if c["before"]["status"]=="VALUE" else (c["before"]["status"]+" "+(c["before"].get("reason") or ""))[:80], "a": (c["after"].get("result") or {}).get("repr", "")[:80] if c["after"]["status"]=="VALUE" else (c["after"]["status"]+" "+(c["after"].get("reason") or ""))[:80]} for c in diffs[:3]]
    ex.append(item)
out["explorations"] = ex
out["unknown_reasons"] = reasons.most_common(30)
out["raw_reasons"] = raw.most_common(15)
out["causes"] = causes.most_common(30)
out["raw_causes"] = raw_causes.most_common(20)
out["case_causes"] = case_causes.most_common(40)
out["case_raw_causes"] = case_raw.most_common(25)
print(json.dumps(out))
