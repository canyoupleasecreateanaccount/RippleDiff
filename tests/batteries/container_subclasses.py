"""Classes derived from dict, list, set, OrderedDict and defaultdict."""

import copy
import json
from collections import OrderedDict, defaultdict
from collections.abc import Mapping, MutableMapping, Sequence, Sized, Hashable


class Plain(dict):
    pass


class Attr(dict):
    def __getattr__(self, name):
        try:
            return self[name]
        except KeyError:
            raise AttributeError(name)

    def __setattr__(self, name, value):
        self[name] = value

    def __delattr__(self, name):
        del self[name]


class Short(dict):
    __getattr__ = dict.__getitem__
    __setattr__ = dict.__setitem__


class Own(dict):
    def __init__(self, *args, **kw):
        super().__init__(*args, **kw)
        self.log = []

    def __getitem__(self, key):
        self.log.append(key)
        return super().__getitem__(key)

    def __setitem__(self, key, value):
        self.log.append((key, value))
        super().__setitem__(key, value)


class Missing(dict):
    def __missing__(self, key):
        self[key] = key * 2
        return self[key]


class NoInit(dict):
    def __init__(self, n):
        self.n = n


class Lower(dict):
    def __init__(self, data=()):
        dict.__init__(self)
        self.update(data)

    def __setitem__(self, k, v):
        dict.__setitem__(self, k.lower(), v)

    def __getitem__(self, k):
        return dict.__getitem__(self, k.lower())

    def __contains__(self, k):
        return dict.__contains__(self, k.lower())

    def get(self, k, default=None):
        return self[k] if k in self else default

    def update(self, other):
        for k, v in dict(other).items():
            self[k] = v


class Stack(list):
    def push(self, x):
        self.append(x)
        return self

    def top(self):
        return self[-1]

    def __repr__(self):
        return f"Stack{super().__repr__()}"


class Path(list):
    def __init__(self, *parts):
        super().__init__(parts)
        self.sep = "/"

    def __str__(self):
        return self.sep.join(self)

    def __getitem__(self, i):
        r = super().__getitem__(i)
        return Path(*r) if isinstance(i, slice) else r


class Tags(set):
    def add(self, x):
        super().add(x.lower())

    def both(self, other):
        return sorted(self | other)


class Ord(OrderedDict):
    def __setitem__(self, k, v):
        super().__setitem__(k, v)
        self.move_to_end(k)


class Dd(defaultdict):
    def total(self):
        return sum(self.values())


def f1():
    p = Plain(a=1)
    p["b"] = 2
    return (
        p,
        len(p),
        "a" in p,
        p["b"],
        p.get("c", 3),
        list(p),
        bool(p),
        bool(Plain()),
        p == {"a": 1, "b": 2},
        {"a": 1, "b": 2} == p,
    )


def f2():
    a = Attr(x=1)
    a.y = 2
    try:
        a.z
    except AttributeError as e:
        r = str(e)
    del a.x
    d = a.__dict__
    return a, a.y, r, hasattr(a, "y"), getattr(a, "q", 5), len(d), len(vars(a))


def f3():
    s = Short(a=1)
    s.b = 2
    try:
        s.c
    except KeyError as e:
        return s, s.a, s.b, repr(e)


def f4():
    o = Own(a=1, b=2)
    v = o["a"]
    o["c"] = 3
    return (
        v,
        o.log,
        dict(o),
        {**o},
        o.log,
        list(o.items()),
        o.get("a"),
        o.log,
        len(o.__dict__),
    )


def f5():
    m = Missing()
    return m["ab"], m, m.get("q"), "q" in m, m[3]


def f6():
    n = NoInit(4)
    n[1] = 2
    return n, n.n, len(n), NoInit(0) == {}


def f7():
    c = Lower({"A": 1, "b": 2})
    return c, c["B"], "a" in c, c.get("z", 0), c.get("A"), sorted(c), c.pop("a"), c


def f8():
    s = Stack([1, 2]).push(3)
    s += [4]
    s.insert(0, 9)
    s[1] = 7
    return (
        s,
        s.top(),
        s[1:3],
        type(s[1:3]).__name__,
        len(s),
        s == [9, 7, 2, 3, 4],
        [9, 7, 2, 3, 4] == s,
        3 in s,
        s.index(2),
        sorted(s),
        list(reversed(s)),
        type(s).__name__,
    )


def f9():
    p = Path("a", "b", "c")
    return (
        str(p),
        repr(p),
        p[0],
        str(p[1:]),
        p[-1],
        f"{p}",
        p + ["d"],
        ["z"] + p,
        p * 2,
        "-".join(p),
        p.sep,
    )


def f10():
    t = Tags(["A"])
    t.add("B")
    t.update(["C"])
    return (
        sorted(t),
        t.both({"x"}),
        "b" in t,
        len(t),
        t == {"A", "b", "C"},
        sorted(t - {"A"}),
        type(t | {1}).__name__,
        type(t.copy()).__name__,
        t >= {"b"},
    )


def f11():
    o = Ord(a=1, b=2)
    o["a"] = 5
    return (
        o,
        list(o),
        o == {"a": 5, "b": 2},
        o == OrderedDict(b=2, a=5),
        o == OrderedDict(a=5, b=2),
        o.popitem(last=False),
        o,
        o.copy(),
        type(o.copy()).__name__,
    )


def f12():
    d = Dd(int, {"a": 2})
    d["b"] += 3
    e = Dd(list)
    e["x"].append(1)
    return (
        d,
        d.total(),
        e,
        d.get("zz"),
        "zz" in d,
        d["zz"],
        d,
        d.default_factory,
        d.copy(),
    )


def f13():
    p = Plain(a=1)
    return (
        isinstance(p, dict),
        isinstance(p, Mapping),
        isinstance(p, MutableMapping),
        isinstance(p, (list, tuple)),
        issubclass(Plain, dict),
        isinstance(Stack(), Sequence),
        isinstance(p, Sized),
        isinstance(p, Hashable),
        isinstance(Stack(), list),
        isinstance(Ord(), OrderedDict),
        isinstance(Ord(), dict),
        type(p) is dict,
        type(p).__name__,
        Plain.__mro__[1:],
        Plain.__bases__,
        Plain.__base__,
    )


def f14():
    p = Plain(a=[1])
    q = copy.copy(p)
    r = copy.deepcopy(p)
    p["a"].append(2)
    q["z"] = 1
    return p, q, r, type(q).__name__, type(r).__name__, type(p.copy()).__name__


def f15():
    return (
        json.dumps(Plain(a=Stack([1, 2]), b=None)),
        json.dumps({"k": Attr(q=1)}, sort_keys=True),
        "%(a)s" % Plain(a=1),
        "{a}".format(**Plain(a=2)),
        "{a}".format_map(Plain(a=3)),
    )


def g(a, b=0, **kw):
    return a, b, kw


def f16():
    p = Plain(a=1, b=2, c=3)
    return (
        g(**p),
        {**p, "a": 0},
        {"z": 0} | p,
        p | {"z": 0},
        type(p | {}).__name__,
        dict(p),
        dict(p, a=9),
        [*Stack([1, 2])],
        (lambda *a: a)(*Stack([1])),
    )


def f17():
    p = Plain(a=1)
    p |= {"b": 2}
    p.update(c=3)
    p.setdefault("d", []).append(4)
    p.update([("e", 5)])
    x = p.pop("a"), p.pop("nope", None), p.popitem()
    try:
        p.pop("nope")
    except KeyError as e:
        y = repr(e)
    return p, x, y, type(p).__name__, list(p.keys()), list(p.values())


def f18():
    p = Plain(a=1)
    del p["a"]
    try:
        del p["a"]
    except KeyError as e:
        x = str(e)
    try:
        p["nope"]
    except KeyError as e:
        y = e.args
    try:
        p[[1]]
    except TypeError as e:
        z = str(e)
    try:
        hash(p)
    except TypeError as e:
        w = str(e)
    p.clear()
    return p, x, y, z, w, not p


def f19():
    for s in (Stack([3, 1, 2]),):
        s.sort()
        a = list(s)
        s.sort(key=lambda v: -v)
        b = s.pop(), s.pop(0), s
        s.extend((7, 8))
        s.remove(7)
        s.reverse()
        c = (
            s.count(8),
            max(s),
            min(s),
            sum(s),
            any(s),
            tuple(s),
            set(s) == {8, 2},
            [x for x in s],
            list(enumerate(s)),
            list(zip(s, s)),
            s < [9],
            s.copy(),
        )
    try:
        s[10]
    except IndexError as e:
        d = str(e)
    return a, b, c, d


def f20():
    d = Plain.fromkeys("ab", 1)
    a, *b = Stack([1, 2, 3])
    match Plain(k=1):
        case {"k": v}:
            m = v
    match Stack([1, 2]):
        case [x, y]:
            n = x + y
    return d, type(d).__name__, a, b, m, n


def f21():
    s = Stack()
    if not s:
        s.push(1)
    return (
        s,
        s.__class__.__name__,
        repr(s),
        str(s),
        f"{s}",
        s.__len__(),
        len(s.__dict__),
    )


def f22():
    try:
        Plain(1, 2)
    except TypeError as e:
        a = str(e)
    try:
        Stack(5)
    except TypeError as e:
        b = str(e)
    try:
        Plain(a=1).a
    except AttributeError as e:
        c = str(e)
    try:
        Stack([1]) + 1
    except TypeError as e:
        d = str(e)
    return a, b, c, d


def f23():
    o = Own({"k": 1})
    return (
        sorted(o),
        max(o),
        o.log,
        [k for k in o],
        len(o),
        str(o),
        repr(o),
        o == Own({"k": 1}),
        o != {"k": 1},
    )


class Rec(dict):
    kind = "rec"

    def __init__(self, name, **kw):
        super().__init__(name=name, **kw)

    @property
    def name(self):
        return self["name"]

    @classmethod
    def of(cls, text):
        return cls(*text.split(","))

    def __eq__(self, other):
        return self.name == other.name

    def __bool__(self):
        return False


def f24():
    r = Rec("a", x=1)
    return (
        r,
        r.name,
        Rec.of("q"),
        r == Rec("a"),
        r != Rec("a"),
        r != Rec("b"),
        bool(r),
        r.kind,
        len(r),
    )


CASES = [
    ("f1", []),
    ("f2", []),
    ("f3", []),
    ("f4", []),
    ("f5", []),
    ("f6", []),
    ("f7", []),
    ("f8", []),
    ("f9", []),
    ("f10", []),
    ("f11", []),
    ("f12", []),
    ("f13", []),
    ("f14", []),
    ("f15", []),
    ("f16", []),
    ("f17", []),
    ("f18", []),
    ("f19", []),
    ("f20", []),
    ("f21", []),
    ("f22", []),
    ("f23", []),
    ("f24", []),
]
