"""Methods of builtin types held in values: `key=d.get`, `out.append` in a
name, `", ".join` passed to `map`, `dict.get` taken from the class."""


class Sink:
    def __init__(self):
        self.rows = []
        self.emit = self.rows.append


def t_max(k: int):
    d = {"x": k, "y": 2, "z": 1}
    return max(d, key=d.get), sorted(d, key=d.get), min(d, key=d.__len__) if k < 0 else k


def t_append(k: int):
    out = []
    add = out.append
    for i in range(3):
        add(i + k)
    return out, add(None), len(out)


def t_attr(k: int):
    s = Sink()
    s.emit(k)
    s.emit("b")
    list(map(s.emit, [1, 2]))
    return s.rows


def t_map(k: int):
    return (
        list(map({"a": k}.get, ["a", "b"])),
        list(map(", ".join, [["a", "b"], []])),
        list(map("{}-{}".format, [1, k], "xy")),
        sorted([3, 1, 2], key=[2, 3, 1].index),
        max("abcab", key="abcab".count),
        list(filter("abc".__contains__, "xaz")) if k < 0 else [],
    )


def t_dedupe(k: int):
    seen = set()
    add = seen.add
    r = [x for x in [1, 2, 1, k] if x not in seen and not add(x)]
    return r, len(seen)


def t_class(k: int):
    f = dict.get
    g = list.append
    xs = [1]
    g(xs, k)
    return f({"x": k}, "x"), f({}, "x", 5), xs, list(map(list.pop, [[1, 2], [k]])), list(map(set.copy, [{1}]))


def t_keywords(k: int):
    xs = ["b", "A", "c"]
    sort = xs.sort
    sort(key=str.lower, reverse=True)
    d = {}
    update = d.update
    update({"a": k}, b=2)
    update([("c", 3)])
    split = "a b c".split
    return xs, d, split(maxsplit=1)


def t_kinds(k: int):
    f = [].append
    return callable(f), type(f).__name__, type("".join).__name__, type(dict.get).__name__ if k < 0 else k


def t_same_object(k: int):
    a = {"n": [k]}
    push = a["n"].append
    push(1)
    a["n"].append(2)
    old = a["n"]
    a["n"] = []
    push(3)
    return a, old


def failing(f, *args):
    try:
        return f(*args)
    except Exception as e:
        return type(e).__name__


def t_errors(k: int):
    return (
        failing([].pop),
        failing({"a": k}.pop, "b"),
        failing({1}.remove, 2),
        failing([1].index, k),
        failing([].append),
        failing("a".split, k),
        failing(dict.get, [k], 1),
        failing(list.append, (), 1),
    )


def t_default(k: int):
    def visit(x, out, add=None):
        add = add or out.append
        if x:
            add(x)
            visit(x - 1, out, add)
        return out

    return visit(k, [])


CASES = [
    ("t_max", [3]),
    ("t_append", [3]),
    ("t_attr", [3]),
    ("t_map", [3]),
    ("t_dedupe", [3]),
    ("t_class", [3]),
    ("t_keywords", [3]),
    ("t_kinds", [3]),
    ("t_same_object", [3]),
    ("t_errors", [3]),
    ("t_default", [3]),
]
