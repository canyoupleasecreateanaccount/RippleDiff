"""Enum classes: aliases, `_missing_`, `__new__`, own methods."""

import enum
from enum import Enum, IntEnum, StrEnum, Flag, IntFlag, auto, unique


def deco(f):
    def w(self):
        return ("d", f(self))

    return w


class Base(Enum):
    def shout(self):
        return self.name.upper() + "!"

    @classmethod
    def names(cls):
        return [m.name for m in cls]


class Color(Base):
    red = 1
    blue = 2
    navy = 2
    LABELS = "labels"

    def low(self, n=1):
        return self.name * n

    @property
    def big(self):
        return self.value, self.name

    @classmethod
    def first(cls):
        return cls.red

    @classmethod
    def parse(cls, s):
        for m in cls:
            if m.name == s:
                return m
        raise ValueError(f"bad {s}")

    @staticmethod
    def st(x):
        return x + 1

    @deco
    def de(self):
        return self.value

    def next(self):
        return self.blue if self is Color.red else type(self).red

    def is_red(self):
        return self == Color.red


class Shown(Enum):
    A = "a"
    B = "b"

    def __str__(self):
        return "<" + self.value + ">"

    def __repr__(self):
        return "R" + self.name

    def __bool__(self):
        return self is Shown.A

    def __lt__(self, o):
        return self.value < o.value

    def __call__(self, x):
        return self.name, x

    def __len__(self):
        return 3


class Planet(Enum):
    EARTH = (5, 6)
    MARS = (1, 2)

    def __init__(self, mass, radius):
        self.mass = mass
        self.radius = radius

    @property
    def ratio(self):
        return self.mass / self.radius


class Coord(bytes, Enum):
    pass


class S(str, Enum):
    X = "x"
    Y = "y"

    def up(self):
        return self.value.upper()


class SE(StrEnum):
    ONE = auto()
    TWO = "two"


class I(IntEnum):
    LO = 1
    HI = 5

    def dbl(self):
        return self * 2


class F(Flag):
    R = 1
    W = 2
    X = 4
    RW = R | W


class IF(IntFlag):
    A = 1
    B = 2


class Miss(Enum):
    A = 1
    OTHER = 0

    @classmethod
    def _missing_(cls, value):
        return cls.OTHER


@unique
class U(Enum):
    P = auto()
    Q = auto()


class Empty(Enum):
    def f(self):
        return 1


def a1(n):
    return Color.red.low(n), Color(n).low(), Color.red.shout()


def a2(n):
    return Color(n).big, Color.first(), Color.st(n), Color.red.st(n)


def a3(n):
    return Color.parse("red"), Color.names(), Base.names()


def a4(n):
    return Color.parse("zz")


def a5(n):
    return Color(n).de(), Color(n).next(), Color(n).is_red()


def a6(n):
    return (
        str(Shown.A),
        repr(Shown.B),
        f"{Shown.A}",
        "%s" % Shown.B,
        bool(Shown.B),
        [Shown.A],
        str([Shown.B]),
    )


def a7(n):
    return (
        Shown.A < Shown.B,
        sorted([Shown.B, Shown.A]),
        Shown.A(n),
        len(Shown.B),
        Shown.B and 1,
    )


def a8(n):
    return Planet.EARTH.mass, Planet.MARS.ratio, Planet.EARTH.value, Planet((1, 2))


def a9(n):
    return (
        S.X.up(),
        S("y").upper(),
        S.X == "x",
        S.X + "1",
        str(S.X),
        f"{S.X}",
        "x" in {S.X: 1},
    )


def b1(n):
    return (
        SE.ONE,
        SE.ONE == "one",
        str(SE.TWO),
        f"{SE.ONE}-{SE.TWO}",
        SE.TWO.upper(),
        SE("two"),
    )


def b2(n):
    return (
        I.HI.dbl(),
        I(n).dbl() if n in (1, 5) else None,
        I.LO + 1,
        I.HI > n,
        str(I.HI),
        f"{I.LO}",
        int(I.HI),
    )


def b3(n):
    return (
        F.R | F.W,
        F.RW,
        F.R in F.RW,
        F.RW & F.W,
        bool(F.R & F.W),
        F(n),
        ~F.R,
        F.R ^ F.RW,
    )


def b4(n):
    return IF.A | IF.B, IF.A + 1, IF(n), IF.A & n, int(IF.B | IF.A)


def b5(n):
    return Miss(n), Miss(99), Miss("q")


def b6(n):
    return U.P.value, U.Q.value, list(U), len(U), U(n)


def b7(n):
    return (
        issubclass(Color, Enum),
        isinstance(Color.red, Enum),
        issubclass(I, int),
        isinstance(I.LO, int),
        isinstance(S.X, str),
        issubclass(Color, Base),
    )


def b8(n):
    return (
        list(Color.__members__),
        Color.__members__["navy"],
        Color.navy is Color.blue,
        dict(Color.__members__.items())["red"].value,
    )


def b9(n):
    return (
        "red" in Color.__members__,
        Color.red in Color,
        n in Color,
        Color.red.name in ("red",),
        77 in Color,
    )


def c1(n):
    return Color.red.nope


def c2(n):
    return Color.nope


def c3(n):
    return Color.red.nope()


def c6(n):
    return Color["zz"]


def c7(n):
    return (
        Color.red == 1,
        Color.red != Color.blue,
        Color.red is Color(1),
        {Color.red: n}[Color.red],
        hash(Color.red) == hash(Color(1)),
    )


def c8(n):
    return Color.red < Color.blue


def c9(n):
    return I["HI"], I(9)


def d1(n):
    return (
        [c.value for c in Color],
        [c for c in reversed(Color)][0],
        tuple(Color)[n - 1],
        Color.LABELS.value,
    )


def d2(n):
    return (
        getattr(Color, "red"),
        getattr(Color.red, "low")(n),
        getattr(Color.red, "big"),
        hasattr(Color.red, "low"),
        hasattr(Color, "zz"),
    )


def d3(n):
    return (
        Color.low(Color.red, n),
        list(map(Color.low, [Color.red])),
        Color.red.low.__name__,
    )


def d4(n):
    return (
        Color.red.__class__ is Color,
        type(Color.red) is Color,
        type(Color.red).__name__,
        Color.__name__,
        Color.red.__class__.first(),
    )


def d5(n):
    return (
        Color._value2member_map_.get(n),
        Color._member_names_,
        Color.red._value_,
        Color.red._name_,
    )


def d6(n):
    return Enum("Dyn", "a b")("a") if n == 9 else None


def d7(n):
    return max(I), min(I), sum(I), sorted(I, reverse=True), I.LO in (1, 2)


def d8(n):
    return {c.name: c.value for c in Color}, any(c is Color.red for c in Color)


def d9(n):
    return (
        S.X in ["x"],
        ["x"].index(S.X),
        S.X.value,
        S.X.name,
        S.X.startswith("x"),
        S.X in ("x", "z"),
    )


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
    ("a6", [2]),
    ("a7", [1]),
    ("a7", [2]),
    ("a8", [1]),
    ("a8", [2]),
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
    ("c6", [1]),
    ("c6", [2]),
    ("c7", [1]),
    ("c7", [2]),
    ("c8", [1]),
    ("c8", [2]),
    ("c9", [1]),
    ("c9", [2]),
    ("d1", [1]),
    ("d1", [2]),
    ("d2", [1]),
    ("d2", [2]),
    ("d3", [1]),
    ("d3", [2]),
    ("d4", [1]),
    ("d4", [2]),
    ("d5", [1]),
    ("d5", [2]),
    ("d6", [1]),
    ("d6", [2]),
    ("d7", [1]),
    ("d7", [2]),
    ("d8", [1]),
    ("d8", [2]),
    ("d9", [1]),
    ("d9", [2]),
]
