"""Idioms of classes derived from dict and list: attributes as items, `__missing__`, own stores."""

from collections import OrderedDict, defaultdict


class P:
    kind = "k"

    def __init__(self, x):
        self.x = x

    @property
    def dbl(self):
        return self.x * 2

    def __getitem__(self, k):
        return f"<{k}>"


class Safe(dict):
    def __missing__(self, key):
        return "{" + key + "}"


class dotdict(dict):
    __getattr__ = dict.get
    __setattr__ = dict.__setitem__
    __delattr__ = dict.__delitem__


class AttrDict(dict):
    def __init__(self, *a, **k):
        super(AttrDict, self).__init__(*a, **k)
        self.__dict__ = self


class CaseInsensitive(OrderedDict):
    def __init__(self, *args, **kwargs):
        super().__init__()
        self.update(*args, **kwargs)

    def __setitem__(self, k, v):
        super().__setitem__(k.upper(), v)

    def __getitem__(self, k):
        return super().__getitem__(k.upper())


class Tree(defaultdict):
    def __init__(self):
        super().__init__(Tree)


class Uniq(list):
    def append(self, x):
        if x not in self:
            super().append(x)

    def __contains__(self, x):
        return any(x == y for y in self)

    def extend(self, xs):
        for x in xs:
            self.append(x)


class Vec(list):
    def __add__(self, other):
        return Vec(a + b for a, b in zip(self, other))

    def __mul__(self, k):
        return Vec([a * k for a in self])

    def __eq__(self, other):
        return isinstance(other, Vec) and list(self) == list(other)

    def __hash__(self):
        return hash(tuple(self))


class Reg(dict):
    def register(self, name):
        def deco(f):
            self[name] = f
            return f

        return deco


class Cfg(dict):
    defaults = {"a": 1}

    def __init__(self, **kw):
        super().__init__({**self.defaults, **kw})

    def __getattr__(self, k):
        if k in self:
            return self[k]
        raise AttributeError(k)


def a1():
    p = P(3)
    return (
        "{0.x} {0.dbl} {0[k]} {p.kind}".format(p, p=p),
        "{a[0]} {a[1].x}".format(a=[1, p]),
        "{x:>{w}}".format(x=1, w=4),
    )


def a2():
    return (
        "{a} {b}".format_map(Safe(a=1)),
        "{a}".format_map({"a": 5}),
        "{a}".format_map(defaultdict(int)),
    )


def b2():
    a = AttrDict(a=1)
    a.b = 2
    a["c"] = 3
    return a.a, a["b"], a.c


def b3():
    c = CaseInsensitive({"a": 1}, b=2)
    c["A"] = 5
    return (
        c,
        c["a"],
        list(c),
        "A" in c,
        "a" in c,
        c.get("a"),
        c.get("A"),
        dict(c),
        c.pop("A"),
        c.setdefault("z", 1),
        c,
    )


def b4():
    t = Tree()
    t["a"]["b"]["c"] = 1
    return dict(t["a"]["b"]), len(t), "x" in t


def b5():
    u = Uniq()
    u.append(1)
    u.append(1)
    u.extend([2, 1, 2])
    u += [2]
    return u, len(u), 2 in u, 3 in u


def b6():
    v = Vec([1, 2])
    return (
        v + Vec([3, 4]),
        v * 2,
        v == Vec([1, 2]),
        v == [1, 2],
        type(v + v).__name__,
        {v: 1}[Vec([1, 2])],
        [1, 2] == v,
    )


def b7():
    r = Reg()

    @r.register("x")
    def f(a):
        return a + 1

    return r["x"](1), sorted(r), f(2)


def b8():
    c = Cfg(b=2)
    try:
        c.zz
    except AttributeError as e:
        x = str(e)
    return c, c.a, c.b, x, c.defaults, Cfg().a


def c1():
    d = dict(b=1, a=2)
    k = d.keys()
    return (
        k & {"a"},
        sorted(k | {"z"}),
        k ^ {"a"},
        {"a", "q"} - k,
        k - ["a"],
        k >= {"a"},
        k == {"a", "b"},
        d.items() & {("a", 2)},
        k.isdisjoint({"q"}),
        d.items() >= {("b", 1)},
        "a" in k,
        k < {"a", "b", "c"},
    )


def c2():
    a, b = {"x": 1}, {"x": 1}
    return (
        a.keys() == b.keys(),
        a.items() == b.items(),
        a.keys() != b.keys(),
        a.keys() == ["x"],
        len(a.items() - b.items()),
        sorted(a.keys() | b.keys()),
        a.values() == [1],
    )


def c3():
    try:
        {1: 2}.keys() < [1]
    except TypeError as e:
        a = str(e)
    try:
        {1: 2}.keys() - 5
    except TypeError as e:
        b = str(e)
    try:
        {1: 2}.values() - {5}
    except TypeError as e:
        c = str(e)
    try:
        {1: 2}.keys()[0]
    except TypeError as e:
        d = str(e)
    return a, b, c, d


class Bag(set):
    def __init__(self, xs=()):
        super().__init__(x.lower() for x in xs)

    def __contains__(self, x):
        return super().__contains__(x.lower())


def d1():
    b = Bag(["A", "b"])
    b |= {"c"}
    b.discard("a")
    b.add("Z")
    return (
        "B" in b,
        sorted(b),
        len(b & {"b"}),
        b.issubset({"b", "c", "Z"}),
        b == {"b", "c", "Z"},
        type(b).__name__,
        sorted(b.union(["q"])),
        bool(Bag()),
        b.pop() in ("b", "c", "Z"),
    )


CASES = [
    ("a1", []),
    ("a2", []),
    ("b2", []),
    ("b3", []),
    ("b4", []),
    ("b5", []),
    ("b6", []),
    ("b7", []),
    ("b8", []),
    ("c1", []),
    ("c2", []),
    ("c3", []),
    ("d1", []),
]
