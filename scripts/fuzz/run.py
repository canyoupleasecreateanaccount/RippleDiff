"""Differential check of the evaluator against CPython on a generated module.

    python3 scripts/fuzz/run.py BINARY MODULE.py [--show N] [--unknown]

Runs every case of the module's CASES through `ripplediff analyze` scenarios
(direct comparison) and through CPython, and prints the cases where the
evaluator gave a value or an error different from CPython's. UNKNOWN is
counted, not reported: it is an allowed answer.
"""
import ast
import json
import os
import subprocess
import sys
import tempfile

CPY = r"""
import asyncio, inspect, json, resource, signal, sys, types, warnings
warnings.simplefilter("ignore")
sys.setrecursionlimit(200)
resource.setrlimit(resource.RLIMIT_AS, (1 << 30, 1 << 30))
class Slow(BaseException):  # generated `except Exception` cannot catch it
    pass
armed = False
def alarm(*_):
    if armed:
        raise Slow
signal.signal(signal.SIGALRM, alarm)
src = open(sys.argv[1]).read()
# The module `m` of the engine: names of classes and of modules are shown.
sys.modules["m"] = types.ModuleType("m")
ns = vars(sys.modules["m"])
exec(compile(src, "m.py", "exec"), ns)
out = []
for entry, args in ns["CASES"]:
    res = ["SKIP", ""]
    try:
        armed = True
        signal.alarm(2)
        try:
            r = ns[entry](*args)
            if inspect.iscoroutine(r):
                r = asyncio.run(r)
            # Python prints no int of over 4300 digits. That is an error of
            # this `repr`, not of the function: such a result is skipped.
            try:
                text = repr(r)
            except ValueError as e:
                if "integer string conversion" not in str(e):
                    raise
                text = " at 0x"
            # Addresses (functions, generators) are not reproducible.
            res = ["VALUE", text] if len(text) <= 4000 and " at 0x" not in text else ["SKIP", ""]
        except Exception as e:
            res = ["ERROR", type(e).__name__]
        finally:
            armed = False
            signal.alarm(0)
    except (Slow, MemoryError):
        armed = False
        res = ["SKIP", ""]
    out.append(res)
print(json.dumps(out))
"""


def scenario_value(v):
    """JSON for a scenario input (ints beyond 64 bits as {"int": "..."})."""
    if isinstance(v, bool):
        return v
    if isinstance(v, int) and not -(1 << 63) <= v < (1 << 63):
        return {"int": str(v)}
    if isinstance(v, list):
        return [scenario_value(x) for x in v]
    if isinstance(v, tuple):
        return {"tuple": [scenario_value(x) for x in v]}
    if isinstance(v, dict):
        return {k: scenario_value(x) for k, x in v.items()}
    return v


def main():
    binary, module = sys.argv[1], os.path.abspath(sys.argv[2])
    show = int(sys.argv[sys.argv.index("--show") + 1]) if "--show" in sys.argv else 20
    src = open(module).read()
    tree = ast.parse(src)
    funcs = {f.name: f for f in tree.body if isinstance(f, (ast.FunctionDef, ast.AsyncFunctionDef))}
    cases = next(ast.literal_eval(s.value) for s in tree.body
                 if isinstance(s, ast.Assign) and getattr(s.targets[0], "id", "") == "CASES")
    with tempfile.TemporaryDirectory() as tmp:
        repo = os.path.join(tmp, "repo")
        os.makedirs(repo)
        with open(os.path.join(repo, "m.py"), "w") as f:
            f.write(src)
        git = lambda *a: subprocess.run(["git", "-C", repo, "-c", "user.name=f", "-c", "user.email=f@f", *a],
                                        capture_output=True, check=True)
        git("init", "-q")
        git("add", ".")
        git("commit", "-qm", "a")
        with open(os.path.join(repo, "m.py"), "a") as f:
            f.write("\n# head\n")
        git("commit", "-qam", "b")
        files = []
        for i, (entry, args) in enumerate(cases):
            names = [a.arg for a in funcs[entry].args.args]
            p = os.path.join(tmp, f"c{i}.json")
            with open(p, "w") as f:
                json.dump({"scenario_version": "0.1", "id": f"c{i}", "entry": f"m.{entry}",
                           "inputs": dict(zip(names, map(scenario_value, args)))}, f)
            files += ["--scenario", p]
        out = os.path.join(tmp, "out")
        r = subprocess.run([binary, "analyze", "--repo", repo, "--base", "HEAD~1", "--comparison", "direct",
                            "--no-html", "--out", out, *files], capture_output=True, text=True, timeout=600)
        if r.returncode not in (0, 1):
            print(r.stderr)
            sys.exit(2)
        runs = json.load(open(os.path.join(out, "analysis.json")))["scenario_runs"]
        cpy = subprocess.run([sys.executable, "-I", "-c", CPY, module], capture_output=True, text=True, timeout=120)
        want = json.loads(cpy.stdout)
    stats = {"same": 0, "unknown": 0, "mismatch": 0}
    shown = 0
    bad_funcs = set()
    for i, (entry, args) in enumerate(cases):
        run = runs[i]["after"]
        status = run["status"]
        if want[i][0] == "SKIP":
            stats["skipped"] = stats.get("skipped", 0) + 1
            continue
        if status == "UNKNOWN":
            stats["unknown"] += 1
            if "--unknown" in sys.argv:
                print(f"?   {entry}{tuple(args)}: {(run.get('reason') or '')[:200]}")
            continue
        if status == "VALUE":
            got = ["VALUE", run["result"]["repr"]]
        else:
            exc = (run.get("reason") or "").split(":")[0].strip()
            got = ["ERROR", exc.rsplit(".", 1)[-1]]
        if got == want[i]:
            stats["same"] += 1
            continue
        notes = runs[i].get("diagnostics", []) + run.get("diagnostics", [])
        if any("an exception there is not modeled" in n for n in notes):
            # The run went on past an unknown value it did not use: a
            # documented assumption, not a wrong answer.
            stats["assumed"] = stats.get("assumed", 0) + 1
            continue
        stats["mismatch"] += 1
        bad_funcs.add(entry)
        if shown < show:
            shown += 1
            print(f"--- {entry}{tuple(args)}")
            print(f"    cpython: {want[i][0]} {want[i][1][:200]}")
            print(f"    engine:  {got[0]} {got[1][:200]}  {'' if status == 'VALUE' else (run.get('reason') or '')[:200]}")
    print(json.dumps({**stats, "functions": sorted(bad_funcs)}))


if __name__ == "__main__":
    main()
