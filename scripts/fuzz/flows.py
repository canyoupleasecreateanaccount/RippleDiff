"""Check that reports follow changed values through objects handed around.

    python3 scripts/fuzz/flows.py BINARY SEED COUNT [--reduce]

Writes COUNT random programs (from SEED on) that put dicts into lists, dicts,
attributes and module names, hand them to functions, methods, closures,
lambdas and code of the standard library that keeps or gives them back, keep
them in functions (`rows.get`, `partial(f, rows)`), and write `predict(1)`
into them, also when the module is imported. Methods may be
properties, decorated, functions set on the class, or called by an operator,
a loop or a `with`. Each runs in CPython
in two versions of `predict`; a function whose returned number differs must
have its return value reached in the report, or the report must say it is
partial. Prints how many programs did what ("ok0": nothing differs; "extra":
functions reached that did not differ) and those that miss a function;
`--reduce` prints a small program for each miss. Add them to `tests/flows/`.
"""
import collections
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

# Ways to make a container of `{x}`, and to read an item of `{e}`.
NEW_LIST = ["[{x}]"] * 6 + [
    "list([{x}])",
    "[*[{x}]]",
    "[{x}] + []",
    "list(map(lambda q: q, [{x}]))",
    "collections.deque([{x}])",
    "copy.copy([{x}])",
    "sorted([{x}], key=bool)",
    "[q for q in [{x}]]",
    "[{x}] * 2",
    "[*({x},)]",
    "[] or [{x}]",
    "sum([[{x}]], [])",
    "list(filter(None, [{x}]))",
    "[{x}][:]",
    "[{x}].copy()",
    "list({{'k': {x}}}.values())",
]
NEW_DICT = ["{{'k': {x}}}"] * 4 + [
    "dict(k={x})",
    "dict([('k', {x})])",
    "dict(zip(['k'], [{x}]))",
    "dict.fromkeys(['k'], {x})",
    "collections.OrderedDict(k={x})",
    "collections.ChainMap({{'k': {x}}})",
    "collections.defaultdict(dict, k={x})",
    "{{**{{'k': {x}}}}}",
    "{{q: {x} for q in 'k'}}",
    "dict(**{{'k': {x}}})",
    "{{'k': {x}}} | {{}}",
    "{{'k': {x}}}.copy()",
    "collections.OrderedDict([('k', {x})])",
    "collections.defaultdict(lambda: {x})",
    "{{p: q for p, q in {{'k': {x}}}.items()}}",
]
LIST_ITEM = ["{e}[0]"] * 5 + [
    "{e}[-1]",
    "next(iter({e}))",
    "list({e})[0]",
    "next(map(lambda q: q, {e}))",
    "next(itertools.chain({e}, []))",
    "next(enumerate({e}))[1]",
    "next(zip({e}, [0]))[0]",
    "max({e}, key=bool)",
    "functools.reduce(lambda p, q: p, {e})",
    "copy.copy({e})[0]",
    "[q for q in {e}][0]",
    "next(q for q in {e})",
    "{e}[:1][0]",
    "{e}.__getitem__(0)",
]
DICT_ITEM = ["{e}['k']"] * 5 + [
    "{e}.get('k')",
    "list({e}.values())[0]",
    "list({e}.items())[0][1]",
    "operator.itemgetter('k')({e})",
    "dict({e})['k']",
    "{e}.setdefault('k', None)",
    "copy.copy({e})['k']",
    "[{e}[q] for q in {e}][0]",
    "(lambda k, **more: k)(**{e})",
    "{e}.__getitem__('k')",
]
FIELD = ["{e}.{f}"] * 6 + [
    "getattr({e}, '{f}')",
    "getattr({e}, str('{f}'))",
    "vars({e})['{f}']",
    "operator.attrgetter('{f}')({e})",
    "types.SimpleNamespace(o={e}).o.{f}",
    "copy.copy({e}).{f}",
    "{e}.__getattribute__('{f}')",
]
# What keeps an object, and how to get it back from the name `{h}` of that.
KEPT = [
    ("lambda: {e}", "{h}()"),
    ("functools.partial(lambda q: q, {e})", "{h}()"),
    ("types.MethodType(lambda q: q, {e})", "{h}()"),
    ("itertools.repeat({e}).__next__", "{h}()"),
    ("functools.partial(operator.itemgetter(0), [{e}])", "{h}()"),
    ("[{e}].copy", "{h}()[0]"),
    ("dict(a={e})", "{h}['a']"),
    ("max({e}, {e}, key=bool)", "{h}"),
]
KEPT_LIST = [
    ("{e}.__getitem__", "{h}(0)"),
    ("functools.partial(operator.getitem, {e}, 0)", "{h}()"),
    ("functools.partial(max, {e}, key=bool)", "{h}()"),
    ("{e}.copy", "{h}()[0]"),
    ("{e}.__iter__", "next({h}())"),
]
KEPT_DICT = [
    ("{e}.get", "{h}('k')"),
    ("{e}.__getitem__", "{h}('k')"),
    ("functools.partial(dict.get, {e}, 'k')", "{h}()"),
    ("functools.partial({e}.get, 'k')", "{h}()"),
    ("{e}.items", "list({h}())[0][1]"),
    ("{e}.values", "list({h}())[0]"),
]
# Ways to hand an object to code outside the program.
WHOLE = ["{e}"] * 4 + [
    "[{e}]",
    "({e}, 1)",
    "{{'x': {e}}}",
    "copy.copy({e})",
    "copy.deepcopy({e})",
    "(lambda: {e})()",
    "[q for q in [{e}]]",
    "next(iter([{e}]))",
]
WHOLE_OBJECT = [
    "vars({e})",
    "{e}.__dict__",
    "[getattr({e}, q) for q in vars({e})]",
    "{{q: getattr({e}, q) for q in vars({e})}}",
    "dict(vars({e}))",
    "list(vars({e}).values())",
]
# Decorators that give a function in them.
WRAPPERS = """def kept(f):
    def go(*args, **more):
        return f(*args, **more)
    return go


def named(name):
    def around(f):
        @functools.wraps(f)
        def go(*args):
            LOG.append(name)
            return f(*args)
        return go
    return around
"""
WRAPS = ["kept", "named('x')"]
# Of `SPECIAL`: those that give a number or a truth value.
NUMBERS = ("__len__", "__contains__", "__eq__", "__lt__")
# Methods called without their names: how many arguments they take, and ways
# to call them on `{o}`. `with` and assignments are made by `Gen.stmts`.
SPECIAL = {
    "__add__": (1, ["{o} + {a}"]),
    "__radd__": (1, ["{a} + {o}"]),
    "__mod__": (1, ["{o} % {a}", "operator.mod({o}, {a})"]),
    "__call__": (1, ["{o}({a})", "next(map({o}, [{a}]))"]),
    "__contains__": (1, ["{a} in {o}"]),
    "__enter__": (0, []),
    "__eq__": (1, ["{o} == {a}", "{o} != {a}"]),
    "__getitem__": (1, ["{o}[{a}]", "operator.getitem({o}, {a})"]),
    "__invert__": (0, ["~{o}"]),
    "__iter__": (0, ["next(iter({o}))", "[q for q in {o}][0]", "list({o})[0]", "[*{o}][0]"]),
    "__len__": (0, ["len({o})"]),
    "__lt__": (1, ["{o} < {a}"]),
    "__neg__": (0, ["-{o}", "operator.neg({o})"]),
    "__setitem__": (1, []),
}


class Gen:
    """Types: LEAF, ("list", T), ("dict", T) with the key 'k', ("obj", class index);
    of names also ("kept", how to get it, T), see `KEPT`."""

    def __init__(self, seed):
        self.r = random.Random(seed)
        self.n = 0
        self.funcs, self.classes, self.globals, self.tables = [], [], [], []
        self.at_import = False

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
            made = ["{'v': 0}", "dict(v=0)", "{'v': 0, 'w': 1}"]
            made += ["{'v': predict(1)}"] if self.at_import else []
            return self.r.choice(made)
        if t[0] == "list":
            x = self.new(t[1], scope)
            return self.r.choice(NEW_LIST).format(x=x)
        if t[0] == "dict":
            x = self.new(t[1], scope)
            return self.r.choice(NEW_DICT).format(x=x)
        c = self.classes[t[1]]
        args = [self.new(ft, scope) for _, ft in c["fields"]]
        if self.r.random() < 0.3:
            args = [f"{f}={a}" for a, (f, _) in zip(args, c["fields"])]
        return f"{c['name']}({', '.join(args)})"

    def keep(self, found, names=True):
        """An expression that keeps one of the things found, and its type."""
        found = [x for x in found if x[1] != INT and x[1][0] != "kept"]
        if not found:
            return None
        e, t = self.r.choice(found)
        ways = [(k, back, t) for k, back in KEPT[0 if names else 1 :]]
        if t[0] in ("list", "dict"):
            more = KEPT_LIST if t[0] == "list" else KEPT_DICT
            ways += [(k, back, t[1]) for k, back in more] * 2
        k, back, t = self.r.choice(ways)
        return k.format(e=e), ("kept", back, t)

    def paths(self, t, scope):
        return [e for e, et in self.things(scope) if et == t]

    def whole(self, scope):
        """What `main` gives other code: something in scope, or a number."""

        def plain(t):
            return t == LEAF or t[0] != "obj" and plain(t[1])

        ways = []
        for e, t in self.things(scope):
            # An object of a class of the program is given away by what it holds.
            if t[0] == "kept":
                continue
            if t[0] == "obj" and all(plain(f) for _, f in self.classes[t[1]]["fields"]):
                ways += [w.format(e=e) for w in WHOLE_OBJECT]
            elif t != INT and plain(t):
                ways += [w.format(e=e) for w in WHOLE]
        return self.r.choice(ways) if ways and self.r.random() < 0.8 else "0"

    def things(self, scope):
        """Expressions for what can be got from the scope, with their types."""
        out = []

        def go(e, et, depth):
            out.append((e, et))
            if depth == 0 or et in (INT, LEAF):
                return
            if et[0] == "list":
                go(self.r.choice(LIST_ITEM).format(e=e), et[1], depth - 1)
            elif et[0] == "dict":
                go(self.r.choice(DICT_ITEM).format(e=e), et[1], depth - 1)
            elif et[0] == "kept":
                go(et[1].format(h=e), et[2], depth - 1)
            else:
                for i, (f, ft) in enumerate(self.classes[et[1]]["fields"]):
                    ways = FIELD + ["{e}[{i}]"] * (3 if self.classes[et[1]]["fixed"] else 0)
                    go(self.r.choice(ways).format(e=e, f=f, i=i), ft, depth - 1)

        for v, vt in scope + self.globals:
            go(v, vt, 3)
        return out

    def call(self, scope):
        """A call, or what can be got from what it gives."""
        c = self.whole_call(scope)
        if c is None or c[1] == INT or self.r.random() < 0.6:
            return c
        return self.r.choice(self.things([c]))

    def whole_call(self, scope):
        if not self.funcs:
            return None
        f = self.r.choice(self.funcs)
        args = [self.new(t, scope) for t in f["params"]]
        n, r = f["name"], self.r.random()
        if f["cls"] is not None:
            o = self.new(("obj", f["cls"]), scope)
            if n in SPECIAL:
                ways = SPECIAL[n][1]
                if not ways:
                    return "0", INT
                return "(" + self.r.choice(ways).format(o=o, a=(args + [""])[0]) + ")", f["ret"]
            if f["property"]:
                return f"getattr({o}, '{n}')" if r < 0.15 else f"{o}.{n}", f["ret"]
            if r < 0.15:
                return f"getattr({o}, '{n}')({', '.join(args)})", f["ret"]
            if r < 0.2:
                given = ", ".join([f"'{n}'"] + args)
                return f"operator.methodcaller({given})({o})", f["ret"]
            if r < 0.3:
                cls = self.classes[f["cls"]]["name"]
                return f"{cls}.{n}({', '.join([o] + args)})", f["ret"]
            if r < 0.4 and args:
                rest = ", ".join(args[1:])
                ways = [f"functools.partial({o}.{n}, {args[0]})({rest})"]
                ways += [f"next(map({o}.{n}, {', '.join(f'[{a}]' for a in args)}))"]
                ways += [f"next(itertools.starmap({o}.{n}, [({', '.join(args)},)]))"]
                return self.r.choice(ways), f["ret"]
            return f"{o}.{n}({', '.join(args)})", f["ret"]
        if f.get("named"):
            given = list(zip(f["named"], args))
            if r < 0.4:
                return f"{n}(**{{{', '.join(f'{k!r}: {a}' for k, a in given)}}})", f["ret"]
            return f"{n}({', '.join(f'{k}={a}' for k, a in given)})", f["ret"]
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
        elif r < 0.8 and args:
            return f"next(map({n}, {', '.join(f'[{a}]' for a in args)}))", f["ret"]
        elif r < 0.83 and args:
            return f"next(itertools.starmap({n}, [({', '.join(args)},)]))", f["ret"]
        elif r < 0.86 and args:
            rest = ", ".join(["q"] + args[1:])
            way = self.r.choice(["[{} for q in [{}]][0]", "next({} for q in [{}])"])
            return way.format(f"{n}({rest})", args[0]), f["ret"]
        return f"{n}({', '.join(args)})", f["ret"]

    def put(self, scope):
        """A statement that puts an object into another."""
        fixed = lambda t: t[0] == "obj" and self.classes[t[1]]["fixed"]
        found = [(e, t) for t in self.containers() for e in self.paths(t, scope)]
        found = [x for x in found if not fixed(x[1])]
        if not found:
            return None
        e, t = self.r.choice(found)
        if t[0] == "obj":
            f, ft = self.r.choice(self.classes[t[1]]["fields"])
            a = self.new(ft, scope)
            ways = [f"{e}.{f} = {a}"] * 5 + [f"setattr({e}, '{f}', {a})"]
            ways += [f"setattr({e}, ''.join(['{f}']), {a})", f"{e}.__setattr__('{f}', {a})"]
            ways += [f"{e}.__dict__.update({f}={a})", f"vars({e})['{f}'] = {a}"]
            for p in self.funcs:
                if p["cls"] == t[1] and p.get("sets"):
                    to = f"{e}[0]" if p["name"] == "__setitem__" else f"{e}.{p['name']}"
                    ways += [f"{to} = {self.new(p['sets'], scope)}"] * 5
            ways += [f"{e}.__dict__['{f}'] = {a}", f"object.__setattr__({e}, '{f}', {a})"]
            ways += [f"vars({e}).update({{'{f}': {a}}})", f"[setattr({e}, '{f}', q) for q in [{a}]]"]
            return self.r.choice(ways)
        a = self.new(t[1], scope)
        if t[0] == "list":
            ways = [f"{e}[0] = {a}", f"{e}.append({a})", f"{e}.insert(0, {a})"]
            ways += [f"{e}.extend([{a}])", f"{e}[0] = {a}", f"operator.setitem({e}, 0, {a})"]
            ways += [f"list.append({e}, {a})", f"operator.iadd({e}, [{a}])", f"{e}[0:1] = [{a}]"]
            ways += [f"b = {e}.append; b({a})", f"list(map({e}.append, [{a}]))"]
            ways += [f"[{e}.append(q) for q in [{a}]]", f"functools.partial({e}.append, {a})()"]
            ways += [f"{e}.__setitem__(0, {a})", f"{e}.__iadd__([{a}])", f"{e}[:] = [{a}]"]
            ways += [f"{e}.pop(); {e}.append({a})", f"{e}.append({a}); {e}.reverse()"]
            ways += [f"{e}.clear(); {e}.extend([{a}])", f"{e}.append({a}); del {e}[0]"]
            return self.r.choice(ways)
        ways = [f"{e}['k'] = {a}", f"{e}.update(k={a})", f"{e}.update({{'k': {a}}})"]
        ways += [f"operator.setitem({e}, 'k', {a})", f"{e}.__setitem__('k', {a})"]
        ways += [f"{e}.__ior__({{'k': {a}}})", f"{e}.update([('k', {a})])"]
        ways += [f"b = {e}.update; b(k={a})", f"{e}.pop('k'); {e}.setdefault('k', {a})"]
        ways += [f"list(map({e}.__setitem__, ['k'], [{a}]))", f"{e}.update(**{{'k': {a}}})"]
        return self.r.choice(ways)

    def stmts(self, scope, indent, depth, count):
        out, r, pad = [], self.r, "    " * indent
        for _ in range(count):
            x = r.random()
            kept = self.keep(self.things(scope)) if x < 0.07 else None
            if kept:
                v = self.name("h")
                out.append(f"{pad}{v} = {kept[0]}")
                scope.append((v, kept[1]))
            elif x < 0.2:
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
                leaves = self.paths(LEAF, scope) if s and r.random() < 0.1 else []
                if leaves:
                    out.append(f"{pad}if {r.choice(leaves)}['v'] > 2:")
                    out.append(f"{pad}    {s}")
                elif s:
                    out.append(pad + s)
            elif x < 0.75:
                leaves = self.paths(LEAF, scope)
                if leaves:
                    item = "{}['v'] = predict(1)"
                    ways = ["{}.update(v=predict(1))", "{}.update([('v', predict(1))])"]
                    ways += ["{}.__setitem__('v', predict(1))", "{0}['v'] = {0}['v'] + predict(1)"]
                    way = r.choice([item] * 8 + ways)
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
            elif x < 0.87 and depth:
                t, v = self.type(), self.name("w")
                out.append(f"{pad}with contextlib.nullcontext({self.new(t, scope)}) as {v}:")
                out += self.stmts(scope + [(v, t)], indent + 1, 0, 2) or [f"{pad}    pass"]
            elif x < 0.89 and depth and any(f["name"] == "__enter__" for f in self.funcs):
                f, v = r.choice([f for f in self.funcs if f["name"] == "__enter__"]), self.name("w")
                bound = [] if f["ret"] == INT else [(v, f["ret"])]
                out.append(f"{pad}with {self.new(('obj', f['cls']), scope)} as {v}:")
                out += self.stmts(scope + bound, indent + 1, 0, 2) or [f"{pad}    pass"]
            elif x < 0.93 and depth:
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
            if depth and r.random() < 0.05:
                k, f, t = self.name("K"), self.name("t"), self.type()
                given = self.new(t, scope)
                out += [f"{pad}class {k}:", f"{pad}    def __init__(self, {f}):"]
                out += [f"{pad}        self.{f} = {f}"]
                leaves = self.paths(LEAF, [(f"self.{f}", t)])
                if leaves:
                    out += [f"{pad}    def m(self):", f"{pad}        return {r.choice(leaves)}['v']"]
                    out.append(f"{pad}{self.name('z')} = {k}({given}).m()")
        return out

    def containers(self):
        out = []

        def go(t):
            if t in (INT, LEAF) or t in out:
                return
            if t[0] == "kept":
                return go(t[2])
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

    def method(self, cls):
        """A method in a way: (lines before the class, in it, after it)."""
        r, owner, way = self.r, self.classes[cls]["name"], self.r.random()
        left = sorted(set(SPECIAL) - self.classes[cls].setdefault("special", set()))
        if r.random() < 0.35 and not self.classes[cls]["fixed"] and left:
            return self.special(cls, r.choice(left))
        if way < 0.55:
            text, f = self.func(cls)
            if r.random() < 0.15:
                text = [f"    @{r.choice(WRAPS)}"] + text
            return [], text, [], f
        if way < 0.75:
            # A property, that may be set too.
            text, f = self.func(cls, none=True)
            f["property"], n, end = True, f["name"], []
            head = {"property": ["    @property"], "call": []}
            how = r.choice(["property", "property", "call"])
            fields = self.classes[cls]["fields"]
            if r.random() < 0.6 and not self.classes[cls]["fixed"]:
                field, ft = r.choice(fields)
                f["sets"] = ft
                if how == "call":
                    end = [f"    def set_{n}(self, q):", f"        self.{field} = q", ""]
                    end += [f"    p{n} = property({n}, set_{n})", ""]
                else:
                    end = [f"    @{n}.setter", f"    def {n}(self, q):"]
                    end += [f"        self.{field} = q", ""]
            elif how == "call":
                end = [f"    p{n} = property({n})", ""]
            f["name"] = f"p{n}" if how == "call" else n
            return [], head[how] + text + end, [], f
        # A function outside the class, set on it.
        text, f = self.func(cls, outside=True)
        n = f["name"]
        given = r.choice([f"o{n}"] * 3 + [f"kept(o{n})", f"functools.partialmethod(o{n})"])
        if r.random() < 0.5:
            return text + [""], [f"    {n} = {given}", ""], [], f
        sets = r.choice([f"{owner}.{n} = {given}", f"setattr({owner}, '{n}', {given})"])
        return text + [""], [], [sets, ""], f

    def special(self, cls, name):
        """A method of `SPECIAL`: as `method` gives it."""
        self.classes[cls]["special"].add(name)
        if name == "__setitem__":
            field, t = self.r.choice(self.classes[cls]["fields"])
            text = ["    def __setitem__(self, k, q):", f"        self.{field} = q", ""]
            made = {"name": name, "params": [t], "ret": INT, "cls": cls, "property": False}
            return [], text, [], dict(made, sets=t)
        text, f = self.func(cls, special=name)
        if name == "__iter__" and self.r.random() < 0.6:
            text[-2] = text[-2].replace("return ", "yield ", 1)
        elif name == "__iter__":
            text[-2] = text[-2].replace("return ", "return iter([", 1) + "])"
        elif name == "__enter__":
            text += ["    def __exit__(self, *error):", "        return None", ""]
        elif name == "__eq__":
            text += ["    __hash__ = object.__hash__", ""]
        return [], text, [], f

    def func(self, cls=None, outside=False, none=False, special=None):
        r, indent = self.r, 1 if cls is None or outside else 2
        count = SPECIAL[special][0] if special else 0 if none else r.randrange(0, 3)
        types = [self.type() for _ in range(count)]
        names = [self.name("a") for _ in types]
        name = special or self.name("f" if cls is None else "m")
        # `*args` or `**kwargs`, read where they are used or first.
        pack = r.choice(["*", "**"]) if r.random() < 0.15 and names and not special else ""
        pack = "" if cls is not None and pack == "**" else pack
        rest, first = self.name("p"), []
        held = [f"{rest}[{i}]" if pack == "*" else f"{rest}[{n!r}]" for i, n in enumerate(names)]
        scope = list(zip(names, types))
        if pack and r.random() < 0.5:
            scope = list(zip(held, types))
        elif pack:
            first = [f"{'    ' * indent}{n} = {h}" for n, h in zip(names, held)]
        if cls is not None:
            scope.append(("self", ("obj", cls)))
        body = self.stmts(scope, indent, 1, r.randrange(0, 4))
        ret = self.type() if r.random() < 0.4 and special not in NUMBERS else INT
        if ret == INT:
            leaves = self.paths(LEAF, scope)
            c = self.whole_call(scope) if self.r.random() < 0.3 else None
            if c is not None and c[1] != INT:
                leaves = self.paths(LEAF, [c]) or leaves
            e = "0"
            if leaves:
                ways = ["{}['v']"] * 7 + ["{}.get('v')"] * 2 + ["sum(q['v'] for q in [{}])"]
                e = r.choice(ways).format(r.choice(leaves))
        else:
            e = self.new(ret, scope)
        given = [pack + rest] if pack else names
        params = given if cls is None else ["self"] + given
        own = f"o{name}" if outside else name
        head = f"{'    ' * (indent - 1)}def {own}({', '.join(params)}):"
        out = [head] + first + body + [f"{'    ' * indent}return {e}", ""]
        f = {"name": name, "params": types, "ret": ret, "cls": cls, "property": False}
        f["named"] = names if pack == "**" else []
        return out, f

    def module_name(self):
        t, v = self.type(), self.name("G")
        self.at_import = self.r.random() < 0.3
        call = self.call([]) if self.at_import and self.r.random() < 0.4 else None
        if self.r.random() < 0.2:
            call = self.keep(self.things([])) or call
        if call and call[1] != INT:
            line, t = f"{v} = {call[0]}", call[1]
        else:
            line = f"{v} = {self.new(t, [])}"
        self.at_import = False
        self.globals.append((v, t))
        return line

    def program(self):
        r = self.r
        used = "collections contextlib copy dataclasses functools itertools operator types typing"
        out = [f"import {m}" for m in used.split()]
        out += ["", "", "def predict(n):", "    return n + 1", ""]
        out += ["", "LOG = []", "", "", WRAPPERS, ""]
        for i in range(r.randrange(0, 3)):
            fields = [(self.name("t"), self.type(1)) for _ in range(r.randrange(1, 3))]
            kind, names, start = r.random(), [f for f, _ in fields], len(out)
            self.classes.append({"name": f"C{i}", "fields": fields, "fixed": kind < 0.25})
            if kind < 0.1:
                out += [f"C{i} = collections.namedtuple('C{i}', '{' '.join(names)}')", ""]
                continue
            if kind < 0.45:
                base = "(typing.NamedTuple)" if kind < 0.25 else ""
                out += [] if base else ["@dataclasses.dataclass"]
                out += [f"class C{i}{base}:"] + [f"    {f}: object" for f in names] + [""]
            else:
                out += [f"class C{i}:", f"    def __init__(self, {', '.join(names)}):"]
                out += [f"        self.{f} = {f}" for f in names] + [""]
            held = []
            if kind >= 0.45 and r.random() < 0.3:
                # An attribute of the class, made when it is.
                t = r.choice([LEAF, ("list", LEAF), ("dict", LEAF)])
                v, self.at_import = self.name("k"), r.random() < 0.5
                out += [f"    {v} = {self.new(t, [])}", ""]
                held, self.at_import = [(f"C{i}.{v}", t)], False
                if r.random() < 0.5:
                    # Another that keeps it.
                    kept, v = self.keep([(v, t)], names=False), self.name("k")
                    out += [f"    {v} = {kept[0]}", ""]
                    held.append((f"C{i}.{v}", kept[1]))
            methods, after = [], []
            for _ in range(r.randrange(0, 3)):
                before, text, end, f = self.method(i)
                out[start:start] = before
                out += text
                after += end
                methods.append(f)
            self.funcs += methods
            self.globals += held
            out += [""] + after
        out += [self.module_name() for _ in range(r.randrange(0, 3))] + ["", ""]
        for _ in range(r.randrange(2, 6)):
            text, f = self.func()
            out += text + [""]
            self.funcs.append(f)
            if r.random() < 0.15:
                # The name holds another function that calls it.
                n = f["name"]
                way = r.choice(["kept({})", "named('y')({})", "functools.partial({})"])
                way = "kept({})" if f["named"] else way
                out += [f"{n} = {way.format(n)}", "", ""]
            if r.random() < 0.3:
                like = (None, f["params"], f["ret"])
                same = [g for g in self.funcs if (g["cls"], g["params"], g["ret"]) == like]
                same = [g for g in same if not g.get("named")]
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
        return "\n".join(out + ["def main():"] + body + [f"    return {self.whole(scope)}", ""])


def after(src):
    return src.replace("return n + 1", "return n + 2")


def numbers(x, seen):
    """The numbers in an object and in what it holds."""
    if type(x) is int:
        return [x]
    if id(x) in seen:
        return []
    seen.add(id(x))
    if isinstance(x, collections.ChainMap):
        parts = x.maps
    elif isinstance(x, dict):
        parts = x.values()
    elif isinstance(x, (list, tuple, set, collections.deque)):
        parts = x
    elif type(x).__module__ in ("m", "types") and hasattr(x, "__dict__"):
        parts = vars(x).values()
    else:
        parts = []
    return [n for p in list(parts) for n in numbers(p, seen)]


def returned(src):
    """The numbers each function returns when `main` runs, and those in the
    object `main` returns to code outside the program."""
    seen, events = {}, 0

    def profile(frame, event, arg):
        nonlocal events
        events += 1
        if events > MAX_EVENTS:  # loops in functions called in loops
            raise RuntimeError("runs too long")
        if event != "return" or frame.f_code.co_filename != "<m>":
            return
        if type(arg) is int:
            seen.setdefault(frame.f_code.co_qualname, []).append(arg)

    names = {"__name__": "m"}
    exec(compile(src, "<m>", "exec"), names)
    sys.setprofile(profile)
    try:
        given = names["main"]()
    finally:
        sys.setprofile(None)
    seen["main"] = numbers(given, set())
    return seen


def differ(old, new):
    """Whether calls returned something else, not only more or fewer did."""
    return old != new if len(old) == len(new) else set(old) != set(new)


def check(binary, src):
    """(what happened, functions missed or how many more were reached)."""
    try:
        old, new = returned(src), returned(after(src))
    except Exception as e:  # noqa: BLE001 - any error of the program
        return "err", repr(e)
    want = {k.replace(".<locals>", "") for k in old if differ(old[k], new.get(k, []))}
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
        return "predict(1)" in text and after(text) != text and check(binary, text)[0] == "MISS"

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
