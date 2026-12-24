"""`self.__dict__ = self` in a class derived from dict."""

from collections import defaultdict


class AttrDict(dict):
    def __init__(self, *a, **k):
        super(AttrDict, self).__init__(*a, **k)
        self.__dict__ = self


class Conf(dict):
    kind = "conf"

    def __init__(self, **kw):
        self.early = 1
        dict.__init__(self, kw)
        self.__dict__ = self
        self.late = 2

    def total(self):
        return sum(v for v in self.values() if isinstance(v, int))

    @property
    def size(self):
        return len(self)


def f1():
    a = AttrDict(a=1)
    a.b = 2
    a["c"] = 3
    return a.a, a["b"], a.c, a, len(a), sorted(a)


def f2():
    a = AttrDict({"x": 1})
    del a.x
    try:
        return a.x
    except AttributeError as e:
        return str(e), a, hasattr(a, "x"), getattr(a, "x", 5)


def f3():
    a = AttrDict({"x": 1, 3: 4})
    del a["x"]
    try:
        del a.x
    except AttributeError as e:
        return "gone", a, vars(a), vars(a) is a, a.__dict__ is a


def f4(k):
    c = Conf(v=k)
    c.v += 1
    return c.total(), c.size, c.kind, c, "early" in c, c.late, "late" in c


def f5():
    a = AttrDict(items=3)
    return a.items, a.keys() == {"items"}, a.pop("items"), callable(a.items)


def f6():
    a = AttrDict(a=AttrDict(b=1))
    a.a.b = 5
    b = dict(a)
    b["z"] = 1
    return a.a["b"], a, b, a == {"a": {"b": 5}}, a | {"q": 1}


def f7():
    a = AttrDict()
    a.update(n=1)
    a.setdefault("m", []).append(2)
    a.m.append(3)
    setattr(a, "k k", 1)
    return a, a.n, a.m, getattr(a, "k k"), {**a}, a.get("zz")


def f8():
    a = AttrDict(a=1)
    out = []
    for k in a.__dict__:
        out.append((k, a.__dict__[k]))
    a.__dict__["w"] = 2
    a.__dict__.update(y=3)
    return out, a.w, a["w"], a


CASES = [
    ("f1", []),
    ("f2", []),
    ("f3", []),
    ("f4", [3]),
    ("f5", []),
    ("f6", []),
    ("f7", []),
    ("f8", []),
]
