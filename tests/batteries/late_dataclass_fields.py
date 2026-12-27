"""Dataclass fields without a value: read before and after they are set."""

from dataclasses import dataclass, field


def limit():
    return 1


@dataclass
class Gen:
    options: str
    tick: int = field(init=False)


@dataclass
class Post:
    a: int
    b: int = field(init=False)
    c: int = field(init=False)

    def __post_init__(self):
        self.b = self.a + 1


@dataclass(slots=True)
class Slot:
    a: int
    b: int = field(init=False)


def k01():
    g = Gen("x")
    try:
        return g.tick
    except AttributeError as e:
        return str(e), limit()


def k02():
    g = Gen("x")
    try:
        return repr(g)
    except AttributeError as e:
        return str(e), limit()


def k03():
    g = Gen("x")
    return hasattr(g, "tick"), getattr(g, "tick", 5), vars(g), limit()


def k04():
    p = Post(1)
    try:
        return p.b, p.c
    except AttributeError as e:
        return p.b, str(e), limit()


def k05():
    s = Slot(1)
    try:
        return s.b
    except AttributeError as e:
        return str(e), limit()


def k06():
    a, b = Gen("x"), Gen("x")
    try:
        return a == b
    except AttributeError as e:
        return str(e), limit()


def k07():
    a, b = Post(1), Post(1)
    a.c = b.c = 4
    return a == b, repr(a), limit()


def k08():
    import dataclasses
    a = Gen("x")
    a.tick = 5
    b = dataclasses.replace(a, options="y")
    return b.options, hasattr(b, "tick"), dataclasses.asdict(a), limit()


def k09():
    a = Gen("x")
    a.tick = 5
    del a.tick
    return hasattr(a, "tick"), limit()


def k10():
    import copy
    a = Gen("x")
    b = copy.copy(a)
    return hasattr(b, "tick"), b.options, limit()


def k11():
    import dataclasses
    a = Gen("x")
    try:
        dataclasses.replace(a, tick=3)
    except TypeError as e:
        return str(e), limit()


def k12():
    import dataclasses
    a = Gen("x")
    try:
        dataclasses.asdict(a)
    except AttributeError as e:
        return str(e), limit()


@dataclass
class Dee:
    a: int = 3
    b: list = field(default_factory=list)
    c: int = field(init=False, default=7)


def k13():
    d = Dee()
    d.a = 5
    b = Dee(b=[1])
    del b.b
    try:
        return b.b
    except AttributeError as e:
        return str(e), hasattr(Dee, "b"), hasattr(Dee, "a"), Dee.c, d.c, limit()


def k14():
    a, b = Gen("x"), Gen("y")
    return a == b, a != b, limit()


def k15():
    try:
        return Gen.tick
    except AttributeError as e:
        return str(e), limit()


class Sub(Gen):
    tick = 9


def k16():
    return Sub("x").tick, limit()


class Up:
    tick = 4


@dataclass
class Low(Up):
    tick: int = field(init=False)


def k17():
    return Low().tick, limit()


CASES = [
    ("k01", []),
    ("k02", []),
    ("k03", []),
    ("k04", []),
    ("k05", []),
    ("k06", []),
    ("k07", []),
    ("k08", []),
    ("k09", []),
    ("k10", []),
    ("k11", []),
    ("k12", []),
    ("k13", []),
    ("k14", []),
    ("k15", []),
    ("k16", []),
    ("k17", []),
]
