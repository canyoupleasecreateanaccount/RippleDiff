"""Check that reports follow changed values through objects handed around.

    python3 scripts/fuzz/flows.py BINARY SEED COUNT [--reduce]

Writes COUNT random programs (from SEED on) that put dicts into lists, dicts,
attributes and module names, hand them to functions, methods, closures,
lambdas and `partial`, and write `predict(1)` into them. Each runs in CPython
in two versions of `predict`; a function whose returned number differs must
have its return value reached in the report, or the report must say it is
partial. Prints how many programs did what ("ok0": nothing differs; "extra":
functions reached that did not differ) and those that miss a function;
`--reduce` prints a small program for each miss. Add them to `tests/flows/`.
"""
import json
import os
import random
import re
import subprocess
import sys
import tempfile
from concurrent.futures import ProcessPoolExecutor

INT = "int"
LEAF = "leaf"  # {'v': int}
MAX_EVENTS = 100_000


class Gen:
    """Types: LEAF, ("list", T), ("dict", T) with the key 'k', ("obj", class index)."""

    def __init__(self, seed):
        self.r = random.Random(seed)
        self.n = 0
        self.funcs, self.classes, self.globals, self.tables = [], [], [], []

    def name(self, prefix):
        self.n += 1
        return f"{prefix}{self.n}"

    def type(self, depth=2):
        r = self.r.random()
        if depth == 0 or r < 0.4:
            return LEAF
        if r < 0.55:
            return ("list", self.type(depth - 1))
        if r < 0.7:
            return ("dict", self.type(depth - 1))
        if self.classes:
            return ("obj", self.r.randrange(len(self.classes)))
        return LEAF

    def new(self, t, scope):
        """An expression of type `t`: something in scope or a new object."""
        have = self.paths(t, scope)
        if have and self.r.random() < 0.7:
            return self.r.choice(have)
        if t == LEAF:
            return self.r.choice(["{'v': 0}", "dict(v=0)", "{'v': 0, 'w': 1}"])
        if t[0] == "list":
            x = self.new(t[1], scope)
            return self.r.choice([f"[{x}]", f"[{x}]", f"list([{x}])"])
        if t[0] == "dict":
            x = self.new(t[1], scope)
            return self.r.choice([f"{{'k': {x}}}", f"dict(k={x})"])
        c = self.classes[t[1]]
        return f"{c['name']}({', '.join(self.new(ft, scope) for _, ft in c['fields'])})"

    def paths(self, t, scope):
        out = []

        def go(e, et, depth):
            if et == t:
                out.append(e)
            if depth == 0 or et in (INT, LEAF):
                return
            if et[0] == "list":
                e = self.r.choice([f"{e}[0]", f"{e}[-1]", f"next(iter({e}))", f"{e}[0]"])
                go(e, et[1], depth - 1)
            elif et[0] == "dict":
                e = self.r.choice([f"{e}['k']", f"{e}.get('k')", f"list({e}.values())[0]"])
                go(e, et[1], depth - 1)
            else:
                for f, ft in self.classes[et[1]]["fields"]:
                    way = [f"{e}.{f}", f"{e}.{f}", f"getattr({e}, '{f}')"]
                    go(self.r.choice(way), ft, depth - 1)

        for v, vt in scope + self.globals:
            go(v, vt, 3)
        return out

    def call(self, scope):
        if not self.funcs:
            return None
        f = self.r.choice(self.funcs)
        args = [self.new(t, scope) for t in f["params"]]
        n, r = f["name"], self.r.random()
        if f["cls"] is not None:
            o = self.new(("obj", f["cls"]), scope)
            if r < 0.15:
                return f"getattr({o}, '{n}')({', '.join(args)})", f["ret"]
            if r < 0.3:
                cls = self.classes[f["cls"]]["name"]
                return f"{cls}.{n}({', '.join([o] + args)})", f["ret"]
            return f"{o}.{n}({', '.join(args)})", f["ret"]
        tables = [t for t in self.tables if f in t["fs"]]
        if tables and r < 0.5:
            t = self.r.choice(tables)
            i = t["fs"].index(f)
            n = f"{t['name']}[{i}]" if t["kind"] == "list" else f"{t['name']}['f{i}']"
        elif r < 0.6 and args:
            rest = ", ".join(args[1:])
            return f"functools.partial({n}, {args[0]})({rest})", f["ret"]
        elif r < 0.7 and args:
            return f"(lambda q: {n}({', '.join(['q'] + args[1:])}))({args[0]})", f["ret"]
        elif r < 0.75 and args:
            return f"{n}(*[{', '.join(args)}])", f["ret"]
        return f"{n}({', '.join(args)})", f["ret"]

    def put(self, scope):
        """A statement that puts an object into another."""
        found = [(e, t) for t in self.containers() for e in self.paths(t, scope)]
        if not found:
            return None
        e, t = self.r.choice(found)
        if t[0] == "obj":
            f, ft = self.r.choice(self.classes[t[1]]["fields"])
            a = self.new(ft, scope)
            return self.r.choice([f"{e}.{f} = {a}", f"{e}.{f} = {a}", f"setattr({e}, '{f}', {a})"])
        a = self.new(t[1], scope)
        if t[0] == "list":
            ways = [f"{e}[0] = {a}", f"{e}.append({a})", f"{e}.insert(0, {a})"]
            return self.r.choice(ways + [f"{e}.extend([{a}])", f"{e}[:] = [{a}]"])
        ways = [f"{e}['k'] = {a}", f"{e}.update(k={a})", f"{e}.update({{'k': {a}}})"]
        return self.r.choice(ways)

    def stmts(self, scope, indent, depth, count):
        out, r, pad = [], self.r, "    " * indent
        for _ in range(count):
            x = r.random()
            if x < 0.2:
                t, v = self.type(), self.name("x")
                out.append(f"{pad}{v} = {self.new(t, scope)}")
                scope.append((v, t))
            elif x < 0.4:
                c = self.call(scope)
                if c:
                    v = self.name("y")
                    out.append(f"{pad}{v} = {c[0]}")
                    if c[1] != INT:
                        scope.append((v, c[1]))
            elif x < 0.65:
                s = self.put(scope)
                if s:
                    out.append(pad + s)
            elif x < 0.75:
                leaves = self.paths(LEAF, scope)
                if leaves:
                    item = "{}['v'] = predict(1)"
                    way = r.choice([item, "{}.update(v=predict(1))", item])
                    out.append(pad + way.format(r.choice(leaves)))
            elif x < 0.85 and depth:
                lists = [t for t in self.containers() if t[0] == "list"]
                found = [(e, t) for t in lists for e in self.paths(t, scope)]
                if found:
                    e, t = r.choice(found)
                    v = self.name("i")
                    body = self.stmts(scope + [(v, t[1])], indent + 1, depth - 1, 2)
                    if body:
                        out += [f"{pad}for {v} in list({e}):"] + body
            elif x < 0.92 and depth:
                g, p, t = self.name("g"), self.name("p"), self.type()
                inner = scope + [(p, t)]
                leaves = self.paths(LEAF, inner)
                if leaves:
                    out.append(f"{pad}def {g}({p}):")
                    out += self.stmts(list(inner), indent + 1, 0, 1)
                    out.append(f"{pad}    return {r.choice(leaves)}['v']")
                    out.append(f"{pad}{self.name('z')} = {g}({self.new(t, scope)})")
            elif depth:
                t, v = self.type(), self.name("c")
                a, b = self.new(t, scope), self.new(t, scope)
                out.append(f"{pad}{v} = {a} if len(LOG) % 2 else {b}")
                scope.append((v, t))
        return out

    def containers(self):
        out = []

        def go(t):
            if t in (INT, LEAF) or t in out:
                return
            out.append(t)
            if t[0] == "obj":
                for _, ft in self.classes[t[1]]["fields"]:
                    go(ft)
            else:
                go(t[1])

        for _, t in self.globals:
            go(t)
        for i in range(len(self.classes)):
            go(("obj", i))
        rows = ("list", LEAF)
        for t in [rows, ("dict", LEAF), ("list", rows), ("dict", rows)]:
            go(t)
        return out

    def func(self, cls=None):
        r, indent = self.r, 1 if cls is None else 2
        types = [self.type() for _ in range(r.randrange(0, 3))]
        names = [self.name("a") for _ in types]
        name = self.name("f" if cls is None else "m")
        scope = list(zip(names, types))
        if cls is not None:
            scope.append(("self", ("obj", cls)))
        body = self.stmts(scope, indent, 1, r.randrange(0, 4))
        ret = self.type() if r.random() < 0.4 else INT
        if ret == INT:
            leaves = self.paths(LEAF, scope)
            e = "0"
            if leaves:
                ways = ["{}['v']"] * 7 + ["{}.get('v')"] * 2 + ["sum(q['v'] for q in [{}])"]
                e = r.choice(ways).format(r.choice(leaves))
        else:
            e = self.new(ret, scope)
        params = names if cls is None else ["self"] + names
        head = f"{'    ' * (indent - 1)}def {name}({', '.join(params)}):"
        out = [head] + body + [f"{'    ' * indent}return {e}", ""]
        return out, {"name": name, "params": types, "ret": ret, "cls": cls}

    def module_name(self):
        t, v = self.type(), self.name("G")
        line = f"{v} = {self.new(t, [])}"
        self.globals.append((v, t))
        return line

    def program(self):
        r = self.r
        out = ["import functools", "", "", "def predict(n):", "    return n + 1", ""]
        out += ["", "LOG = []", ""]
        for i in range(r.randrange(0, 3)):
            fields = [(self.name("t"), self.type(1)) for _ in range(r.randrange(1, 3))]
            out += [f"class C{i}:"]
            out += [f"    def __init__(self, {', '.join(f for f, _ in fields)}):"]
            out += [f"        self.{f} = {f}" for f, _ in fields] + [""]
            self.classes.append({"name": f"C{i}", "fields": fields})
            methods = []
            for _ in range(r.randrange(0, 3)):
                text, f = self.func(i)
                out += text
                methods.append(f)
            self.funcs += methods
            out += [""]
        out += [self.module_name() for _ in range(r.randrange(0, 3))] + ["", ""]
        for _ in range(r.randrange(2, 6)):
            text, f = self.func()
            out += text + [""]
            self.funcs.append(f)
            if r.random() < 0.3:
                like = (None, f["params"], f["ret"])
                same = [g for g in self.funcs if (g["cls"], g["params"], g["ret"]) == like]
                kind, v = r.choice(["list", "dict"]), self.name("T")
                names = [g["name"] for g in same]
                if kind == "list":
                    out.append(f"{v} = [{', '.join(names)}]")
                else:
                    items = ", ".join(f"'f{i}': {n}" for i, n in enumerate(names))
                    out.append(f"{v} = {{{items}}}")
                out += ["", ""]
                self.tables.append({"name": v, "kind": kind, "fs": same})
            if r.random() < 0.2:
                out += [self.module_name(), "", ""]
        scope = []
        body = self.stmts(scope, 1, 1, 3)
        for _ in range(r.randrange(3, 8)):
            c = self.call(scope)
            v = self.name("r")
            body += [f"    {v} = {c[0]}", "    LOG.append(1)"]
            if c[1] != INT:
                scope.append((v, c[1]))
        return "\n".join(out + ["def main():"] + body + ["    return 0", ""])


def after(src):
    return src.replace("return n + 1", "return n + 2")


def returned(src):
    """The numbers each function returns when `main` runs."""
    seen, events = {}, 0

    def profile(frame, event, arg):
        nonlocal events
        events += 1
        if events > MAX_EVENTS:  # loops in functions called in loops
            raise RuntimeError("runs too long")
        if event == "return" and frame.f_code.co_filename == "<m>" and type(arg) is int:
            seen.setdefault(frame.f_code.co_qualname, []).append(arg)

    names = {"__name__": "m"}
    exec(compile(src, "<m>", "exec"), names)
    sys.setprofile(profile)
    try:
        names["main"]()
    finally:
        sys.setprofile(None)
    return seen


def check(binary, src):
    """(what happened, functions missed or how many more were reached)."""
    try:
        old, new = returned(src), returned(after(src))
    except Exception as e:  # noqa: BLE001 - any error of the program
        return "err", repr(e)
    want = {k.replace(".<locals>", "") for k in old if old[k] != new.get(k)}
    want = {k for k in want if "<" not in k and k != "predict"}
    who = {f"GIT_{w}_{x}": "fuzz" for w in ("AUTHOR", "COMMITTER") for x in ("NAME", "EMAIL")}
    env = dict(os.environ, **who)
    with tempfile.TemporaryDirectory() as d:
        repo, out = os.path.join(d, "repo"), os.path.join(d, "out")

        def git(*args):
            subprocess.run(["git", "-C", repo, *args], check=True, capture_output=True, env=env)

        os.mkdir(repo)
        git("init", "-q")
        for text in (src, after(src)):
            with open(os.path.join(repo, "m.py"), "w") as f:
                f.write(text)
            git("add", ".")
            git("commit", "-qm", "x")
        cmd = [binary, "analyze", "--repo", repo, "--base", "HEAD~1", "--no-html", "--out", out]
        p = subprocess.run(cmd, capture_output=True, text=True, env=env)
        try:
            with open(os.path.join(out, "analysis.json")) as f:
                report = json.load(f)
        except OSError:
            return "fail", p.stderr[-500:]
    nodes = [n for v in report["value_impacts"] for n in v.get("after") or []]
    reached = {n["function"][2:] for n in nodes if n["kind"] == "RETURN"}
    complete = report["completeness"]["static_status"] == "complete"
    if complete and want - reached:
        return "MISS", " ".join(sorted(want - reached))
    kind = ("ok" if complete else "partial") + ("" if want else "0")
    return kind, str(len(reached - want - {"predict"}))


def run(args):
    binary, seed = args
    return seed, *check(binary, Gen(seed).program())


def reduce(args):
    """Drops lines of a program while it still misses a function."""
    binary, seed = args

    def misses(lines):
        text = "\n".join(lines)
        return "predict(1)" in text and check(binary, text)[0] == "MISS"

    lines = [l for l in Gen(seed).program().split("\n") if l.strip()]
    n = max(1, len(lines) // 3)
    while True:
        changed, i = False, 0
        while i < len(lines):
            fewer = lines[:i] + lines[i + n :]
            if misses(fewer):
                lines, changed = fewer, True
            else:
                i += n
        if n == 1 and not changed:
            break
        n = max(1, n // 2)
    simpler = [(r" if len\(LOG\) % 2 else .*", ""), (r"= .* if len\(LOG\) % 2 else ", "= ")]
    for i in range(len(lines)):
        for old, new in simpler:
            fewer = lines[:i] + [re.sub(old, new, lines[i])] + lines[i + 1 :]
            if fewer != lines and misses(fewer):
                lines = fewer
    return seed, "\n".join(lines)


def main():
    binary, first, count = os.path.abspath(sys.argv[1]), int(sys.argv[2]), int(sys.argv[3])
    seeds = [(binary, s) for s in range(first, first + count)]
    counts, missed, extra = {}, [], 0
    with ProcessPoolExecutor() as pool:
        for seed, kind, what in pool.map(run, seeds, chunksize=8):
            counts[kind] = counts.get(kind, 0) + 1
            if kind.startswith("ok"):
                extra += int(what)
            elif kind in ("MISS", "fail"):
                missed.append((seed, kind, what))
        print(counts, "extra", extra)
        for seed, kind, what in missed:
            print(seed, kind, what)
        if "--reduce" in sys.argv:
            found = [(binary, s) for s, kind, _ in missed if kind == "MISS"]
            for seed, text in pool.map(reduce, found):
                print(f"\n=== {seed}\n{text}")
    sys.exit(bool(missed))


if __name__ == "__main__":
    main()
