"""Compare both simulator candidates with CPython on semantics.py.

Usage: python3 -I run_probes.py <sim-spike-binary> <out.json>

CPython runs the trusted probe module in a subprocess with the boundary
functions replaced by stubs; engines get the same stubs. A result is MATCH
(same status, type and repr), UNKNOWN (engine declined: acceptable), or
WRONG (any other difference: a hard failure).
"""
import json
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
STUBS = {"side": 5, "rate": 2.5}
CASES = [
    ("short_circuit_and", [0]), ("short_circuit_and", [1]),
    ("short_circuit_or", [0]), ("short_circuit_or", [3]),
    ("or_returns_operand", [0, 2.5]),
    ("chained", [2]), ("chained", [5]),
    ("true_division", [7, 2]), ("floor_and_mod", [-7, 2]),
    ("zero_division", [0]), ("bool_arithmetic", [1]), ("float_sum", [0.1]),
    ("big_int", [10_000_000_000]),
    ("recursion", [0]), ("loop_sum", [4]), ("infinite_loop", [0]), ("busy_loop", [0]),
    ("defaults", [2]), ("none_ordering", [None]), ("min_tie", [1]),
    ("conditional_expression", [-3]), ("lazy_branch", [1]), ("lazy_branch", [0]),
    ("string_value", [0]), ("elif_chain", [0]), ("elif_chain", [7]),
]

CPYTHON = r'''
import json, sys
import semantics as m
calls = {"n": 0}
def stub(v):
    def f(*a, **k):
        calls["n"] += 1
        return v
    return f
for name, v in json.loads(sys.argv[3]).items():
    setattr(m, name, stub(v))
try:
    r = getattr(m, sys.argv[1])(*json.loads(sys.argv[2]))
    out = {"status": "VALUE", "value": {"type": type(r).__name__, "repr": repr(r)}}
except BaseException as e:
    out = {"status": "ERROR", "exc": type(e).__name__}
out["stub_calls"] = calls["n"]
print(json.dumps(out))
'''


def cpython(entry, args):
    try:
        p = subprocess.run([sys.executable, "-I", "-c", "import sys; sys.path.insert(0, '.')\n" + CPYTHON,
                            entry, json.dumps(args), json.dumps(STUBS)],
                           cwd=HERE, capture_output=True, text=True, timeout=5)
        return json.loads(p.stdout)
    except subprocess.TimeoutExpired:
        return {"status": "TIMEOUT"}


def verdict(ref, eng):
    o = eng["outcome"]
    if o["status"] == "UNKNOWN":
        return "UNKNOWN"
    if ref["status"] == "TIMEOUT":
        return "MATCH" if o["status"] == "ERROR" else "WRONG"  # a limit stopped it: acceptable
    if o["status"] != ref["status"]:
        return "WRONG"
    if o["status"] == "ERROR":
        same = o["exc"] == ref["exc"] or (ref["exc"] == "RecursionError" and o["exc"] in ("RecursionError",))
        return "MATCH" if same and eng["stub_calls"] == ref["stub_calls"] else "WRONG"
    same = o["value"] == ref["value"] and eng["stub_calls"] == ref["stub_calls"]
    return "MATCH" if same else "WRONG"


def main():
    binary, out = sys.argv[1], sys.argv[2]
    rows, wrong = [], 0
    for entry, args in CASES:
        ref = cpython(entry, args)
        p = subprocess.run([binary, "probe", str(HERE / "semantics.py"), "semantics", entry, json.dumps(args), json.dumps(STUBS)],
                           capture_output=True, text=True, timeout=30)
        eng = json.loads(p.stdout)
        row = {"entry": entry, "args": args, "cpython": ref}
        for name in ("evaluator", "monty"):
            row[name] = eng[name]
            row[name + "_verdict"] = verdict(ref, eng[name])
            wrong += row[name + "_verdict"] == "WRONG"
        rows.append(row)
        def show(o):
            o = o.get("outcome", o)
            if o["status"] == "VALUE":
                return f"{o['value']['repr']} ({o['value']['type']})"
            return o["status"] + " " + (o.get("exc") or o.get("reason") or "")[:48]
        print(f"{entry + str(args):<34} cpython={show(ref):<28} evaluator={row['evaluator_verdict']:<7} {show(eng['evaluator']):<52} monty={row['monty_verdict']:<7} {show(eng['monty'])}")
    Path(out).write_text(json.dumps(rows, indent=2) + "\n")
    print(f"WRONG results: {wrong}")
    sys.exit(1 if wrong else 0)


if __name__ == "__main__":
    main()
