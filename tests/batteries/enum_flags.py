"""Flag, IntFlag, mixins, hidden names and own dunders."""

import enum
from enum import Enum, IntEnum, Flag, IntFlag, auto
from dataclasses import dataclass
import functools


class AutoName(str, Enum):
    def _generate_next_value_(name, start, count, last_values):
        return name.lower()


class Mode(AutoName):
    FAST = auto()
    SLOW = auto()

    @property
    def rate(self):
        return {Mode.FAST: 2, Mode.SLOW: 1}[self]


class Label(Enum):
    def __new__(cls, code, label):
        obj = object.__new__(cls)
        obj._value_ = code
        obj.label = label
        return obj

    ONE = (1, "one")
    TWO = (2, "two")

    def text(self):
        return f"{self.value}:{self.label}"


class StrLabel(str, Enum):
    label: str

    def __new__(cls, value, label=""):
        obj = str.__new__(cls, value)
        obj._value_ = value
        obj.label = label
        return obj

    X = ("x", "Xx")
    Y = "y"


class Info(Enum):
    A = (1, "a")
    B = (2, "b")

    def __init__(self, num, short):
        self.num = num
        self.short = short
        self.both = f"{num}{short}"

    @classmethod
    def by_short(cls, s):
        return next((m for m in cls if m.short == s), None)

    @classmethod
    def table(cls):
        return {m.short: m for m in cls}

    @functools.cached_property
    def c(self):
        return self.num * 100


class Single(Enum):
    P = 3
    Q = 4

    def __init__(self, v):
        self.dbl = v * 2


class Hidden(Enum):
    _ignore_ = ["i"]
    i = 0
    A = 1
    _b = 2
    __c = 3

    def d(self):
        return Hidden._b

    e = lambda self: 5

    class Inner:
        z = 1


class Alias(Enum):
    A = B = 1
    C, D = 2, 3
    E = A
    F = C + D
    G = "g" "h"


class Perm(Flag):
    NONE = 0
    R = auto()
    W = auto()
    X = auto()
    ALL = R | W | X

    def has(self, p):
        return bool(self & p)


class IPerm(IntFlag):
    R = 4
    W = 2
    X = 1


@functools.total_ordering
class Prio(Enum):
    LOW = 1
    HIGH = 2

    def __lt__(self, o):
        if self.__class__ is o.__class__:
            return self.value < o.value
        return NotImplemented


class Eq(Enum):
    A = "a"
    B = "b"

    def __eq__(self, o):
        if isinstance(o, str):
            return self.value == o
        return super().__eq__(o)

    def __hash__(self):
        return hash(self.value)


class Op(Enum):
    ADD = "+"
    SUB = "-"

    def apply(self, a, b):
        match self:
            case Op.ADD:
                return a + b
            case Op.SUB:
                return a - b

    def inverse(self):
        return Op.SUB if self is Op.ADD else Op.ADD


class Describe:
    def describe(self):
        return f"{self.name}={self.value}"


class WithMixin(Describe, Enum):
    A = 1


class Meth(Enum):
    A = 1

    def __getattr__(self, n):
        if n.startswith("__"):
            raise AttributeError(n)
        return "attr " + n


class ISub(int, Enum):
    A = 1
    B = 2


class Weekday(IntEnum):
    MON = 0
    TUE = 1

    @classmethod
    def from_n(cls, n):
        return cls(n % 2)

    def nxt(self):
        return Weekday((self + 1) % 2)

    def __str__(self):
        return self.name.title()


def a1(n):
    return (
        Mode.FAST,
        Mode.SLOW.value,
        Mode.FAST.rate,
        Mode("fast"),
        str(Mode.FAST),
        Mode.FAST == "fast",
        f"{Mode.FAST}",
    )


def a2(n):
    return (
        Label(n),
        Label(n).label,
        Label(n).text(),
        Label.ONE.value,
        [x.label for x in Label],
    )


def a3(n):
    return StrLabel.X.label, StrLabel("y").label, StrLabel.X == "x", StrLabel.X.upper()


def a4(n):
    return (
        Info.A.num,
        Info.B.short,
        Info.A.value,
        Info.by_short("b"),
        Info.by_short("z"),
        Info.table(),
        Info.A.both,
        Info.B.c,
    )


def a5(n):
    return Single(n + 2).dbl, Single.P.value, Single.Q.dbl


def a6(n):
    return list(Hidden), Hidden.A.d(), Hidden.A.e(), Hidden.Inner.z, Hidden._b.value


def a7(n):
    return (
        list(Alias),
        Alias.B is Alias.A,
        Alias.E,
        Alias.F.value,
        Alias.G.value,
        Alias.D,
    )


def a8(n):
    return (
        Perm.R,
        Perm.X.value,
        Perm.ALL,
        Perm.R | Perm.W,
        bool(Perm.NONE),
        Perm.R.has(Perm.W),
        Perm.ALL.has(Perm.W),
        list(Perm),
        len(Perm),
    )


def a9(n):
    p = Perm.R | Perm.W
    return (
        [x.name for x in p],
        p.name,
        str(p),
        Perm.X in p,
        Perm.W in p,
        len(p),
        p & ~Perm.R,
        Perm(0),
        Perm.NONE.name,
    )


def b1(n):
    return (
        IPerm.R | IPerm.X,
        IPerm(6),
        (IPerm.R | IPerm.W).name,
        IPerm.R | 8,
        IPerm(0),
        IPerm(5) & 4,
        IPerm.R + 1,
        str(IPerm.R),
        ~IPerm.R,
        IPerm(16),
    )


def b2(n):
    return (
        Prio.LOW < Prio.HIGH,
        Prio.LOW >= Prio.HIGH,
        max(Prio),
        sorted([Prio.HIGH, Prio.LOW]),
        max([Prio.LOW, Prio.HIGH]),
        Prio.LOW == 1,
    )


def b3(n):
    return Prio.LOW < 3


def b4(n):
    return (
        Eq.A == "a",
        "a" == Eq.A,
        Eq.A != "b",
        Eq.A == Eq.A,
        Eq.B in ["b"],
        Eq.A in ("x", "a"),
    )


def b5(n):
    return {Eq.A: 1}.get("a"), {"a": 1}.get(Eq.A)


def b6(n):
    return Op("+").apply(n, 2), Op.SUB.apply(n, 2), Op.ADD.inverse()


def b7(n):
    return (
        WithMixin.A.describe(),
        isinstance(WithMixin.A, Describe),
        issubclass(WithMixin, Describe),
    )


def b9(n):
    return (
        ISub.A + 1,
        ISub.B > 1,
        str(ISub.A),
        f"{ISub.A}",
        ISub.A == 1,
        ISub(2),
        "%d" % ISub.B,
        "%s" % ISub.B,
        [10, 20, 30][ISub.A],
    )


def c1(n):
    return (
        Weekday.from_n(n),
        Weekday.MON.nxt(),
        str(Weekday.TUE),
        f"{Weekday.TUE}",
        "%s" % Weekday.TUE,
        repr(Weekday.TUE),
        Weekday(1) == 1,
        sorted(Weekday),
    )


def c2(n):
    return Perm(9)


def c3(n):
    return Perm.R | 1


def c4(n):
    return 1 in Perm.ALL


def c5(n):
    return Info.C


def c6(n):
    return Info.A.zzz


def c7(n):
    return Label("one")


def c8(n):
    return Info((1, "a")), Info(1)


def c9(n):
    return (
        Mode.FAST.rate + n,
        Mode["SLOW"].rate,
        getattr(Mode, "FAST").name,
        getattr(Mode.FAST, "zz", None),
    )


def d1(n):
    return (
        {m: m.rate for m in Mode},
        {m.value: i for i, m in enumerate(Mode)},
        dict(zip(Mode, range(2))),
    )


def d2(n):
    return (
        isinstance(Perm.R, Flag),
        isinstance(Perm.R, Enum),
        isinstance(IPerm.R, int),
        isinstance(IPerm.R, IntFlag),
        isinstance(Weekday.MON, IntEnum),
        issubclass(Perm, Flag),
    )


def d4(n):
    return Color2.RED


class Color2(Enum):
    RED = enum.auto()

    @staticmethod
    def pick(x):
        return Color2.RED if x else None


def d5(n):
    return Color2.pick(n), Color2.RED.pick(0), Color2.RED.value


def d6(n):
    return (
        Weekday.MON or "zero",
        Weekday.TUE and "one",
        not Weekday.MON,
        bool(Weekday.MON),
        any(Weekday),
        all(Weekday),
    )


def d7(n):
    try:
        Info("x")
    except ValueError as e:
        return str(e)


def d8(n):
    try:
        return Info["zz"]
    except KeyError as e:
        return str(e), e.args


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
]
