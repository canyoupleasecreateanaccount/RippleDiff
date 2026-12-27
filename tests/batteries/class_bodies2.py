"""Class bodies that use enums, dataclasses and earlier names."""

from enum import Enum
import functools
from dataclasses import dataclass


class Color(Enum):
    RED = 1

    def low(self):
        return self.name.lower()

    @property
    def big(self):
        return self.value * 10

    @classmethod
    def first(cls):
        return cls.RED


class Outer:
    class Color(Enum):
        RED = 1
        BLUE = 2

        def low(self):
            return self.name.lower()

        @property
        def big(self):
            return self.value * 10

        @classmethod
        def first(cls):
            return cls.RED

        @staticmethod
        def st(x):
            return x + 1

    kind = Color.RED
    names = [c.name for c in (1,)] if False else ["x"]
    MAP = {Color.RED: "r", Color.BLUE: "b"}

    def go(self, c=Color.BLUE):
        return c.low(), self.kind.low(), self.MAP[c]

    class Status:
        OK = "ok"
        BAD = "bad"
        ALL = (OK, BAD)

    def st(self, s):
        return s in self.Status.ALL, s == self.Status.OK, s in Outer.Status.ALL

    class Item:
        count = 0

        def __init__(self):
            type(self).count += 1

        def __repr__(self):
            return "Item(%d)" % self.count

    def add(self):
        self.items = [self.Item() for _ in range(3)]
        return self.items

    @staticmethod
    def helper(x):
        return Outer.Status.OK * x

    class Builder:
        def __init__(self, outer):
            self.outer = outer
            self.parts = []

        def part(self, p):
            self.parts.append(p)
            return self

        def build(self):
            return self.outer.__class__.__name__, tuple(self.parts)

    def builder(self):
        return self.Builder(self)

    @functools.lru_cache
    def cached(self, x):
        return x

    @dataclass(frozen=True)
    class Cfg:
        a: int = 1
        b: "Outer.Color" = None

    cfg = Cfg(3)

    @functools.total_ordering
    class Ord:
        def __init__(self, v):
            self.v = v

        def __eq__(self, o):
            return self.v == o.v

        def __lt__(self, o):
            return self.v < o.v

    class Ctx:
        def __enter__(self):
            return 5

        def __exit__(self, *a):
            return True

    class It:
        def __iter__(self):
            return iter([1, 2])

        def __len__(self):
            return 2

        def __getitem__(self, i):
            return i * 2

        def __call__(self, x):
            return x + 100


def a1(n):
    return Color.RED.low(), Color.RED.big, Color.first()


def a2(n):
    return Outer.Color.RED.low()


def a3(n):
    return (
        Outer.Color.BLUE.big,
        Outer.Color.first(),
        Outer.Color.st(n),
        Outer.Color.RED.name,
    )


def a4(n):
    return (
        Outer().go(),
        Outer().go(Outer.Color.RED),
        Outer.kind,
        Outer.kind is Outer.Color.RED,
    )


def a5(n):
    return Outer().st("ok"), Outer().st("no"), Outer.Status.ALL


def a6(n):
    return repr(Outer().add()), Outer.Item.count


def a7(n):
    return Outer().builder().part(n).part(2).build()


def a9(n):
    return (
        Outer.Ord(n) < Outer.Ord(2),
        Outer.Ord(n) >= Outer.Ord(2),
        max([Outer.Ord(1), Outer.Ord(n)], key=lambda o: o.v).v,
    )


def b1(n):
    with Outer.Ctx() as c:
        return c


def b2(n):
    with Outer.Ctx():
        raise ValueError(n)
    return "after"


def b3(n):
    i = Outer.It()
    return list(i), len(i), i[n], i(n)


def b4(n):
    return Outer.helper(n), Outer().helper(n)


def b5(n):
    try:
        Outer.cfg.a = 5
    except Exception as e:
        return type(e).__name__, str(e)


def b6(n):
    return (
        isinstance(Outer.Color.RED, Outer.Color),
        isinstance(Outer.Item(), (Outer.Item, int)),
        issubclass(Outer.Color, Enum),
    )


def b7(n):
    m = {Outer.Color.RED: 1, Outer.Color.BLUE: 2}
    match Outer.Color(n):
        case Outer.Color.RED:
            return "red", m[Outer.Color.RED]
        case Outer.Color.BLUE:
            return "blue", m[Outer.Color.BLUE]


def b8(n):
    match Outer.Cfg(n):
        case Outer.Cfg(a=1):
            return "one"
        case Outer.Cfg(a=x):
            return "x", x


def b9(n):
    return (
        "%s %r %s" % (Outer.Color.RED, Outer.Color.RED, Outer.Color.RED.value),
        f"{Outer.Color.RED}",
    )


def c1(n):
    o = Outer()
    o.Status = n
    return o.Status, Outer.Status.OK


def c2(n):
    return (
        Outer().cached(n),
        [m.value for m in Outer.Color],
        len(Outer.Color),
        "RED" in Outer.Color.__members__,
    )


def c3(n):
    return Outer.Color(n + 5)


def c4(n):
    return Outer.Color["NOPE"]


def c5(n):
    return Outer.Color.GREEN


CASES = [
    ("a1", [1]),
    ("a1", [2]),
    ("a2", [1]),
    ("a2", [2]),
    ("a3", [1]),
    ("a3", [2]),
    ("a4", [1]),
    ("a4", [2]),
    ("a5", [1]),
    ("a5", [2]),
    ("a6", [1]),
    ("a7", [1]),
    ("a7", [2]),
    ("a9", [1]),
    ("a9", [2]),
    ("b1", [1]),
    ("b1", [2]),
    ("b2", [1]),
    ("b2", [2]),
    ("b3", [1]),
    ("b3", [2]),
    ("b4", [1]),
    ("b4", [2]),
    ("b5", [1]),
    ("b5", [2]),
    ("b6", [1]),
    ("b6", [2]),
    ("b7", [1]),
    ("b7", [2]),
    ("b8", [1]),
    ("b8", [2]),
    ("b9", [1]),
    ("b9", [2]),
    ("c1", [1]),
    ("c1", [2]),
    ("c2", [1]),
    ("c2", [2]),
    ("c3", [1]),
    ("c3", [2]),
    ("c4", [1]),
    ("c4", [2]),
    ("c5", [1]),
    ("c5", [2]),
]
