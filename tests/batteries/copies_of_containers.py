"""Copies of UserDict, UserList, partials and bound methods."""

import copy
import dataclasses
import re
from collections import Counter, OrderedDict, UserDict, UserList, defaultdict, deque, namedtuple
from decimal import Decimal
from enum import Enum


class Color(Enum):
    RED = 1


class Node:
    def __init__(self, n):
        self.n, self.next = n, None

    def __deepcopy__(self, memo):
        new = Node(self.n * 10)
        memo[id(self)] = new
        new.next = copy.deepcopy(self.next, memo)
        return new


@dataclasses.dataclass(frozen=True)
class Frozen:
    a: list
    n: Node = None


@dataclasses.dataclass
class Data:
    a: list
    n: Node = None

    def __post_init__(self):
        self.extra = len(self.a)


Pair = namedtuple("Pair", "a b")


class Items(UserDict):
    pass


class Many(UserList):
    pass


class Own(dict):
    def __deepcopy__(self, memo):
        return Own({k: copy.deepcopy(v, memo) for k, v in self.items()})


class Quiet(dict):
    pass


class Loud:
    def __deepcopy__(self, memo):
        raise ValueError("no copies")

    def __copy__(self):
        raise KeyError("no copy")


class Child(Node):
    pass


class Mixin:
    def __copy__(self):
        cls = type(self)
        new = cls.__new__(cls)
        new.__dict__.update(self.__dict__)
        new.made = "copy"
        return new


class Mixed(Mixin):
    def __init__(self, a):
        self.a = a


def e1(x):
    c = copy.deepcopy([Color.RED, Node(x), Decimal("1.5"), None, "s", b"b", 1.5, 2**80, range(3)])
    return c[0] is Color.RED, c[1].n, c[2:]


def e2(x):
    a = Frozen([x], Node(x))
    b, c = copy.deepcopy(a), copy.copy(a)
    return b.a is a.a, b.a, b.n.n, c.n is a.n, type(b).__name__


def e3(x):
    a = Data([x], Node(x))
    a.more = {"k": a}
    b = copy.deepcopy(a)
    return b.extra, b.n.n, b.more["k"] is b, b.a is a.a


def e4(x):
    a = Pair([x], Node(x))
    b = copy.deepcopy(a)
    c = copy.copy(a)
    return type(b).__name__, b.a, b.b.n, b.a is a.a, c.b is a.b


def e5(x):
    d = defaultdict(list, {"a": [Node(x)]})
    e = copy.deepcopy(d)
    e["z"].append(1)
    return e["a"][0].n, len(d), type(e).__name__, e["z"]


def e6(x):
    d = deque([Node(x), x], maxlen=2)
    e = copy.deepcopy(d)
    e.append(5)
    return e[0], e.maxlen, d[0].n, type(e).__name__


def e7(x):
    d = OrderedDict([("b", Node(x)), ("a", [x])])
    e = copy.deepcopy(d)
    c = copy.deepcopy(Counter({"q": x, "n": 2}))
    return list(e), e["b"].n, type(e).__name__, c, type(c).__name__


def e8(x):
    d = Items({"a": [x], "n": Node(x)})
    e, f = copy.copy(d), copy.deepcopy(d)
    e["c"] = 1
    return sorted(e), sorted(d), e["a"] is d["a"], f["a"] is d["a"], f["n"].n, type(f).__name__


def e9(x):
    d = Many([[x], Node(x)])
    e, f = copy.copy(d), copy.deepcopy(d)
    e.append(1)
    return len(e), len(d), e[0] is d[0], f[0] is d[0], f[1].n, type(f).__name__


def e10(x):
    d = Own(a=[x], b=Node(x))
    e = copy.deepcopy({"k": d})["k"]
    return type(e).__name__, e["a"], e["a"] is d["a"], e["b"].n


def e11(x):
    try:
        return copy.deepcopy({"a": [x, Loud()]})
    except ValueError as e:
        return str(e)


def e12(x):
    try:
        return copy.copy(Loud())
    except KeyError as e:
        return repr(e)


def e13(x):
    a = Child(x)
    a.next = Node(x + 1)
    a.next.next = a
    b = copy.deepcopy(a)
    return type(b).__name__, b.n, b.next.n, b.next.next is b


def e14(x):
    a = Mixed([x])
    b = copy.copy(a)
    return type(b).__name__, b.made, b.a is a.a, hasattr(a, "made")


def e15(x):
    p = re.compile("a+")
    r = copy.deepcopy([p, Node(x)])
    return r[0] is p, r[1].n, re.escape(f"a.b*{x}")


def e16(x):
    seen = []

    class Local:
        def __deepcopy__(self, memo):
            seen.append(len(memo))
            return self

    a = Local()
    r = copy.deepcopy({"a": a, "b": a})
    return r["a"] is a, len(seen)


def e17(x):
    a = Node(x)
    d = dataclasses.asdict(Data([a, [a]], a))
    return d["a"][0].n, d["a"][1][0].n, d["n"].n


def e18(x):
    class Base:
        kind = "base"

        def __init__(self, v):
            self.v = v

        def __getstate__(self):
            return self.v

        def __setstate__(self, v):
            self.v = [v, "set"]

    a = Base([x])
    b, c = copy.copy(a), copy.deepcopy([a])[0]
    return b.v, b.v[0] is a.v, c.v, c.v[0] is a.v


CASES = [
    ("e1", [2]),
    ("e2", [2]),
    ("e3", [2]),
    ("e4", [2]),
    ("e5", [2]),
    ("e6", [2]),
    ("e7", [2]),
    ("e8", [2]),
    ("e9", [2]),
    ("e10", [2]),
    ("e11", [2]),
    ("e12", [2]),
    ("e13", [2]),
    ("e14", [2]),
    ("e15", [2]),
    ("e16", [2]),
    ("e17", [2]),
    ("e18", [2]),
]
