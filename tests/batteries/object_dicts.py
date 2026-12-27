"""`obj.__dict__` kept in a variable, changed and replaced."""

class Box:
    def __init__(self, a, b=2):
        self.a = a
        self.b = b

    def state(self):
        return self.__dict__

    def __getstate__(self):
        state = self.__dict__
        if "b" in state:
            state = state.copy()
            del state["b"]
        return state

    def drop(self, name):
        d = self.__dict__
        return d.pop(name, None)


class Shared:
    _all = {}

    def __init__(self, x=None):
        self.__dict__ = self._all
        if x is not None:
            self.x = x


class Pad(dict):
    def __init__(self, **kw):
        super().__init__(**kw)
        self.__dict__ = self


def d1(a):
    b = Box(a)
    d = b.__dict__
    b.a = a + 1
    b.c = "new"
    return d["a"], list(d), d == vars(b)


def d2(a):
    b = Box(a)
    d = vars(b)
    d["a"] = 10
    d["z"] = a
    del d["b"]
    return b.a, b.z, hasattr(b, "b"), sorted(b.__dict__)


def d3(a):
    b = Box(a)
    s = b.state()
    s["a"] = 5
    s.setdefault("q", 7)
    return b.a, b.q, b.state() is s, b.__dict__ is b.__dict__


def d4(a):
    b = Box(a)
    s = b.__getstate__()
    s["a"] = "changed"
    return s, b.a, b.b


def d5(a):
    b = Box(a)
    return b.drop("a"), b.drop("zz"), hasattr(b, "a"), b.__dict__


def d6(a):
    Shared._all.clear()
    x = Shared(a)
    y = Shared()
    y.other = 3
    return x.x, y.x, x.other, x.__dict__ is y.__dict__, sorted(Shared._all)


def d7(a):
    b, c = Box(a), Box(0)
    old = b.__dict__
    b.__dict__ = c.__dict__
    b.a = 9
    old["a"] = "old"
    return c.a, b.a, old, b.__dict__ is c.__dict__


def d8(a):
    b = Box(a)
    d = {"a": 1, "n": a}
    b.__dict__ = d
    d["later"] = 1
    b.n += 1
    return d, b.later, hasattr(b, "b")


def d9(a):
    p = Pad(a=a)
    p["b"] = 2
    p.c = 3
    return p.b, p["c"], p.__dict__ is p, len(p)


def d10(names):
    b = Box(1)
    d = b.__dict__
    for n in names:
        d[n] = len(d)
    out = []
    for k, v in d.items():
        out.append((k, v, getattr(b, k)))
    d.clear()
    return out, vars(b)


def d11(a):
    b = Box(a)
    d = b.__dict__

    def inner():
        b.a = "inner"
        return d["a"]

    return inner(), [d["a"] for _ in range(2)], (setattr(b, "a", 3), d["a"])[1]


def d12(a):
    boxes = [Box(i) for i in range(a)]
    dicts = [b.__dict__ for b in boxes]
    for b in boxes:
        b.a *= 2
    return [d["a"] for d in dicts]


def d13(a):
    b = Box(a)
    rows = []
    for i in range(3):
        b.a = i
        rows.append(b.__dict__)
    return rows, rows[0] is rows[2]


def d14(a):
    b = Box(a)
    d = b.__dict__
    d.update(b=5, k=6)
    d |= {"m": 7}
    try:
        b.nope
    except AttributeError as e:
        return b.b + b.k + b.m, str(e)


CASES = [
    ("d1", [1]),
    ("d2", [1]),
    ("d3", [1]),
    ("d4", [1]),
    ("d5", [1]),
    ("d6", [1]),
    ("d7", [1]),
    ("d8", [1]),
    ("d9", [1]),
    ("d10", [['x', 'y']]),
    ("d11", [1]),
    ("d12", [4]),
    ("d12", [70]),
    ("d13", [1]),
    ("d14", [1]),
]
