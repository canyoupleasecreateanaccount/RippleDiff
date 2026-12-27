"""`InitVar` parameters of dataclasses."""

import dataclasses
from dataclasses import InitVar, dataclass, field


@dataclass
class Sync:
    absolute: bool = field(init=False)
    tempo: float = field(init=False)
    ori: InitVar[list]
    skip: InitVar[int] = 0
    _tempo: InitVar[float] = 60

    def __post_init__(self, ori, skip, _tempo):
        self.absolute = bool(ori)
        self.tempo = _tempo + skip


@dataclass
class Point:
    x: int
    scale: dataclasses.InitVar[int]
    y: int = 2
    more: InitVar = None

    def __post_init__(self, scale, more):
        self.x = self.x * scale
        self.more_seen = more


@dataclass
class Child(Point):
    z: int = 3
    extra: InitVar[str] = "e"

    def __post_init__(self, scale, more, extra):
        super().__post_init__(scale, more)
        self.z = (self.z, extra)


@dataclass(frozen=True, order=True)
class Frozen:
    a: int
    k: InitVar[int] = 3

    def __post_init__(self, k):
        object.__setattr__(self, "a", self.a + k)


@dataclass
class Text:
    a: int
    b: "InitVar[int]" = 5
    c: "dataclasses.InitVar[int]" = 6

    def __post_init__(self, b, c):
        self.d = b + c


@dataclass
class NoPost:
    a: int
    b: InitVar[int] = 5


@dataclass
class Fac:
    a: int
    kw: InitVar[int] = field(default=4, kw_only=True)
    lst: InitVar[int] = field(default=1, repr=False)

    def __post_init__(self, lst, kw):
        self.a = (self.a, lst, kw)


def e01():
    s = Sync([1])
    return s.absolute, s.tempo, repr(s)


def e02():
    s = Sync([], 3, _tempo=1.5)
    return s, s == Sync([], 3, 1.5)


def e03():
    p = Point(3, 4)
    return p, p.x, p.y, p.more, p.more_seen


def e04():
    return dataclasses.asdict(Point(3, 4, 5, more=6))


def e05():
    c = Child(1, 2)
    return c, c.z, c.extra


def e07():
    t = Text(1)
    return t, t.d, t.b


def e08():
    n = NoPost(1, b=7)
    return n, n.b


def e09():
    try:
        return Point(1)
    except TypeError as e:
        return str(e)


def e10():
    try:
        return Sync(ori=[1]).ori
    except AttributeError as e:
        return str(e)


def e11():
    f = Fac(1, 2, kw=3)
    return f, f.lst, f.kw


def e12():
    try:
        return dataclasses.replace(Point(3, 4), y=9)
    except (TypeError, ValueError) as e:
        return str(e)


def e13():
    return dataclasses.replace(Point(3, 4), y=9, scale=2)


def e14():
    return dataclasses.astuple(Child(1, 2, extra="q"))


def e15():
    try:
        return Point(1, 2, 3, 4, 5)
    except TypeError as e:
        return str(e)


CASES = [
    ("e01", []),
    ("e02", []),
    ("e03", []),
    ("e04", []),
    ("e05", []),
    ("e07", []),
    ("e08", []),
    ("e09", []),
    ("e10", []),
    ("e11", []),
    ("e12", []),
    ("e13", []),
    ("e14", []),
    ("e15", []),
]
