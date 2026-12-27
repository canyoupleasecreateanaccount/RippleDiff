"""Statements of class bodies: conditions, loops, nested classes, names bound twice."""

import sys
import functools
from dataclasses import dataclass, field
from enum import Enum, IntEnum
from typing import NamedTuple


def traced(f):
    @functools.wraps(f)
    def w(self, *a, **k):
        return ("t", f(self, *a, **k))

    return w


def plain(f):
    return f


def tagged(tag):
    def d(f):
        def w(self, *a):
            return (tag, f(self, *a))

        return w

    return d


class Outer:
    LIMIT = 3

    class Meta:
        name = "meta"
        order = ["a", "b"]

        def __init__(self, v=1):
            self.v = v

        def __eq__(self, o):
            return isinstance(o, Outer.Meta) and self.v == o.v

        def __hash__(self):
            return hash(self.v)

        class Deep:
            x = 5

            def up(self):
                return Outer.Meta.name

    class Error(ValueError):
        def __init__(self, code):
            super().__init__("code %s" % code)
            self.code = code

    class SubError(Error):
        pass

    class Color(Enum):
        RED = 1
        BLUE = 2

        def low(self):
            return self.name.lower()

    class Level(IntEnum):
        LOW = 1
        HIGH = 5

    @dataclass
    class Point:
        x: int
        y: int = 2
        tags: list = field(default_factory=list)

        def dist(self):
            return self.x + self.y

    class Pair(NamedTuple):
        a: int
        b: str = "z"

    DEFAULT = Meta(7)
    TABLE = {"m": Meta, "e": Error}

    def make(self, v):
        return self.Meta(v)

    def fail(self, c):
        raise self.Error(c)

    def sub_fail(self, c):
        raise Outer.SubError(c)

    @classmethod
    def build(cls, x):
        return cls.Point(x)

    def color(self, v):
        return self.Color(v)

    def d(self, m=DEFAULT):
        return m.v


class Child(Outer):
    LIMIT = 4

    class Meta(Outer.Meta):
        name = "child"


class Child2(Outer):
    pass


class Swap:
    def inst(self, x):
        return ("i", x)

    inst = traced(inst)

    def st(x):
        return ("s", x)

    st = staticmethod(st)

    def cl(cls, x):
        return (cls.K, x)

    cl = classmethod(cl)

    def pr(self):
        return self.v * 2

    pr = property(pr)

    def tg(self, x):
        return x

    tg = tagged("T")(tg)

    def pl(self, x):
        return x

    pl = plain(pl)
    alias = pl
    lam = lambda self, x: (self.v, x)
    slam = staticmethod(lambda x: x + 1)
    part = functools.partial(int, "12")
    K = 9

    def __init__(self, v):
        self.v = v

    a, b = 1, "two"
    (c, d), e = (1, 2), 3
    f1 = f2 = "same"

    def now(self):
        return 1

    now = 5
    then = 5

    def then(self):
        return 6

    n = 1
    n += 4


class Cond:
    if sys.version_info >= (3, 9):

        def go(self):
            return "new"

        V = 1
    else:

        def go(self):
            return "old"

        V = 2
    if sys.version_info < (3, 10):

        def old(self):
            return "old"

    else:

        def old(self):
            return "new"

    if sys.version_info[0] == 2:
        text = unicode
    else:
        text = str
    if sys.platform == "win32":
        SEP = "\\"
    else:
        SEP = "/"


class Dup:
    def x(self):
        return 1

    def x(self):
        return 2

    def x(self):
        return 3

    y = x


class SuperBase:
    def hello(self):
        return "base"

    hello = traced(hello)

    def st(x):
        return x * 2

    st = staticmethod(st)


class SuperChild(SuperBase):
    def hello(self):
        return ("child", super().hello())

    def two(self, n):
        return super().st(n)


def f1(n):
    return (
        Outer.Meta(n).v,
        Outer.Meta.name,
        Outer.Meta.order,
        Outer.Meta.Deep.x,
        Outer.Meta.Deep().up(),
    )


def f2(n):
    return (
        Outer().make(n).v,
        Outer().make(n) == Outer.Meta(n),
        Outer().make(n) == Outer.Meta(n + 1),
    )


def f3(n):
    try:
        Outer().fail(n)
    except Outer.Error as e:
        return e.code, str(e), type(e).__name__, isinstance(e, ValueError)


def f4(n):
    try:
        Outer().sub_fail(n)
    except Outer.Error as e:
        return e.code, repr(e), type(e) is Outer.SubError


def f5(n):
    return (
        Outer.Color(n),
        Outer.Color.RED.low(),
        [c.name for c in Outer.Color],
        Outer.Color["BLUE"].value,
    )


def f6(n):
    return Outer.Level.HIGH > n, Outer.Level(5) == 5, Outer.Level.LOW + n


def f7(n):
    return (
        Outer.Point(n),
        Outer.build(n).dist(),
        Outer.Point(n) == Outer.Point(n, 2),
        Outer.Point(1).tags is Outer.Point(1).tags,
    )


def f8(n):
    return Outer.Pair(n), Outer.Pair(n).b, Outer.Pair(n, "q")[1]


def f9(n):
    return (
        Outer.DEFAULT.v,
        Outer().d(),
        Outer().d(Outer.Meta(n)),
        Outer.DEFAULT is Outer().DEFAULT,
    )


def f10(n):
    return Outer.TABLE["m"](n).v, sorted(Outer.TABLE), Outer.TABLE["m"] is Outer.Meta


def f11(n):
    return (
        Child.Meta.name,
        Child().make(n).name,
        Child2.Meta.name,
        Child2().make(n).v,
        Child2.Meta is Outer.Meta,
    )


def f12(n):
    try:
        Child2().fail(n)
    except Child.Error as e:
        return e.code


def f13(n):
    try:
        raise Child2.Error(n)
    except Outer.Error as e:
        return str(e)


def f14(n):
    return (
        Outer.Meta.__name__,
        Outer.Meta.__qualname__,
        Outer.Meta.Deep.__qualname__,
        Outer.make.__qualname__,
        Outer.Meta.__init__.__qualname__,
    )


def f15(n):
    return Outer.Meta(1, 2, 3)


def f16(n):
    return Outer.Meta(n).nope


def f17(n):
    return Outer.Nope(n)


def f18(n):
    return Outer.Point()


def f19(n):
    return Outer.Color(9)


def f20(n):
    return (
        hasattr(Outer, "Meta"),
        hasattr(Outer(), "Meta"),
        getattr(Outer, "Meta")(n).v,
        getattr(Outer(), "Point")(n).x,
    )


def g2(n):
    return Swap.st(n), Swap(1).st(n), Swap.cl(n), Swap(1).cl(n)


def g3(n):
    return Swap(n).pr


def g4(n):
    return Swap(n).lam(1), Swap(n).slam(n), Swap.slam(n)


def g8(n):
    return Swap(n).inst.__name__, Swap.inst.__name__


def g9(n):
    m = Swap(n).lam
    return m(3), list(map(Swap(n).lam, [1, 2]))


def g10(n):
    return Swap.lam(Swap(n), 4), Swap.inst(Swap(n), 4)


def h1(n):
    return Cond().go(), Cond.V, Cond().old(), Cond.text(n), Cond.SEP


def h2(n):
    return Dup().x(), Dup().y()


def h3(n):
    return SuperChild().hello(), SuperChild().two(n), SuperChild.st(n)


def h4(n):
    return Swap.zz


def h5(n):
    return Swap(n).zz


CASES = [
    ("f1", [1]),
    ("f1", [2]),
    ("f2", [1]),
    ("f2", [2]),
    ("f3", [1]),
    ("f3", [2]),
    ("f4", [1]),
    ("f4", [2]),
    ("f5", [1]),
    ("f5", [2]),
    ("f6", [1]),
    ("f6", [2]),
    ("f7", [1]),
    ("f7", [2]),
    ("f8", [1]),
    ("f8", [2]),
    ("f9", [1]),
    ("f9", [2]),
    ("f10", [1]),
    ("f10", [2]),
    ("f11", [1]),
    ("f11", [2]),
    ("f12", [1]),
    ("f12", [2]),
    ("f13", [1]),
    ("f13", [2]),
    ("f14", [1]),
    ("f14", [2]),
    ("f15", [1]),
    ("f15", [2]),
    ("f16", [1]),
    ("f16", [2]),
    ("f17", [1]),
    ("f17", [2]),
    ("f18", [1]),
    ("f18", [2]),
    ("f19", [1]),
    ("f19", [2]),
    ("f20", [1]),
    ("f20", [2]),
    ("g2", [1]),
    ("g2", [2]),
    ("g3", [1]),
    ("g3", [2]),
    ("g4", [1]),
    ("g4", [2]),
    ("g8", [1]),
    ("g8", [2]),
    ("g9", [1]),
    ("g9", [2]),
    ("g10", [1]),
    ("g10", [2]),
    ("h1", [1]),
    ("h1", [2]),
    ("h2", [1]),
    ("h2", [2]),
    ("h3", [1]),
    ("h3", [2]),
    ("h4", [1]),
    ("h4", [2]),
    ("h5", [1]),
    ("h5", [2]),
]
