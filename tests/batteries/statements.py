"""Statements, comprehensions, closures, classes, exceptions, math and formatting."""
import math
from dataclasses import dataclass, field
from enum import Enum, IntEnum
from functools import partial, total_ordering
from typing import NamedTuple


class Color(Enum):
    RED = 1
    GREEN = 2


class Level(IntEnum):
    LOW = 1
    HIGH = 5


@dataclass
class Item:
    name: str
    qty: int = 1
    tags: list = field(default_factory=list)

    @property
    def label(self):
        return f"{self.name} x{self.qty}"

    def total(self, price):
        return self.qty * price


@dataclass(frozen=True, order=True)
class Point:
    x: int
    y: int = 0


class Pair(NamedTuple):
    a: int
    b: str = "b"


@total_ordering
class Money:
    rate = 100

    def __init__(self, cents):
        self.cents = cents

    def __eq__(self, other):
        return isinstance(other, Money) and self.cents == other.cents

    def __lt__(self, other):
        return self.cents < other.cents

    def __add__(self, other):
        if isinstance(other, int):
            return Money(self.cents + other)
        if not isinstance(other, Money):
            return NotImplemented
        return Money(self.cents + other.cents)

    __radd__ = __add__

    def __repr__(self):
        return f"Money({self.cents})"

    def __str__(self):
        return f"${self.cents / self.rate:.2f}"

    def __bool__(self):
        return self.cents != 0

    def __len__(self):
        return len(str(self.cents))

    @classmethod
    def zero(cls):
        return cls(0)

    @staticmethod
    def parse(text):
        return Money(int(text.replace(".", "")))


class Base:
    kind = "base"

    def __init__(self, v):
        self.v = v

    def describe(self):
        return f"{self.kind}:{self.v}"


class Child(Base):
    kind = "child"

    def __init__(self, v, w):
        super().__init__(v)
        self.w = w

    def describe(self):
        return super().describe() + f"/{self.w}"


class AppError(ValueError):
    pass


def comprehensions(n):
    sq = [i * i for i in range(n) if i % 2]
    nested = [(i, j) for i in range(3) for j in range(i)]
    d = {k: v for k, v in zip("abc", range(n))}
    inv = {v: k for k, v in d.items()}
    flat = [x for row in [[1, 2], [3]] for x in row]
    gen = sum(x for x in range(n) if x > 1)
    return [sq, nested, d, inv, flat, gen, any(x > 3 for x in sq), all(x for x in []), max((x % 5 for x in range(n)), default=-1),
            sorted(d, key=lambda k: -d[k]), list(map(str, range(3))), list(filter(None, [0, 1, "", "a"])), ",".join(str(i) for i in sq)]


def loops(n):
    out = []
    i = 0
    while True:
        i += 1
        if i % 2 == 0:
            continue
        if i > n:
            break
        out.append(i)
    else:
        out.append("never")
    for j in range(2):
        pass
    else:
        out.append("done")
    total = 0
    for a, (b, c) in [(1, (2, 3)), (4, (5, 6))]:
        total += a * b - c
    first, *rest = [1, 2, 3]
    *init, last = "abc"
    x = y = 5
    x += 1
    (p := n * 2)
    return [out, total, first, rest, init, last, x, y, p, j]


def closures(n):
    def adder(k):
        def add(x):
            return x + k
        return add

    def counter(start):
        state = {"count": start}

        def inc():
            state["count"] += 1
            return state["count"]
        return inc

    c = counter(n)
    c()
    add3 = adder(3)
    mul = partial(lambda a, b, c=1: a * b * c, 2)
    fns = [lambda x, i=i: x + i for i in range(3)]
    return [add3(n), c(), mul(5), mul(5, c=3), [f(10) for f in fns], sorted([3, -1, 2], key=lambda v: (v % 2, -v))]


def kwargs_calls(n):
    def f(a, b=2, *args, c, d=4, **kw):
        return [a, b, args, c, d, sorted(kw.items())]

    def g(x, /, y):
        return x - y

    args = [1, 2, 3]
    opts = {"c": 9, "e": 5}
    return [f(n, c=1), f(*args, **opts), f(1, 2, 3, 4, c=5, d=6, z=7), g(5, y=n), g(*[3], **{"y": 1})]


def classes(n):
    it = Item("pen", n)
    it.tags.append("x")
    p = Point(1, 2)
    q = Point(1)
    pair = Pair(n)
    m = Money(150) + Money(25)
    return [repr(it), it.label, it.total(2.5), it == Item("pen", n, ["x"]), p > q, sorted([p, q]), repr(p), p.x + q.y,
            pair, pair.b, pair[0], pair._replace(b="z"), tuple(pair), repr(m), str(m), m == Money(175), m > Money(1),
            m >= Money(175), sum([Money(1), Money(2)], Money(0)), 5 + Money(1), bool(Money(0)), len(m), Money.zero(),
            Money.parse("1.25"), Money.rate, Child(1, 2).describe(), isinstance(Child(1, 2), Base), type(p).__name__,
            Color.RED, Color(2), Color["GREEN"].name, Color.RED.value, Level.HIGH > 3, Level(1) + 1, list(Color),
            Color.RED in Color, Level.LOW.name.lower(), getattr(it, "qty"), hasattr(it, "nope"), getattr(it, "nope", 0)]


def frozen_error(n):
    p = Point(1)
    p.x = n
    return p


def exceptions(n):
    log = []
    try:
        try:
            if n > 0:
                raise AppError("bad", n)
            log.append("no")
        except KeyError:
            log.append("key")
        finally:
            log.append("finally")
    except ValueError as e:
        log.append([type(e).__name__, str(e), e.args, repr(e), isinstance(e, Exception)])
    else:
        log.append("else")
    try:
        {}["k"]
    except (IndexError, LookupError) as e:
        log.append(repr(e))
    try:
        [][1]
    except Exception as e:
        log.append(str(e))
    try:
        int("x")
    except ValueError as e:
        log.append(str(e))
    try:
        assert n < 0, "positive"
    except AssertionError as e:
        log.append(str(e))
    try:
        1 / 0
    except ZeroDivisionError as e:
        log.append(str(e))
    return log


def reraise(n):
    try:
        raise KeyError(n)
    except KeyError:
        raise


def custom_raise(n):
    raise AppError(f"value {n}")


def math_fns(x):
    return [math.floor(x / 3), math.ceil(x / 3), math.sqrt(abs(x)), math.isclose(0.1 + 0.2, 0.3), math.pi > 3,
            math.gcd(12, x), math.fabs(-x), math.trunc(-x / 4), math.isnan(float("nan")), math.isinf(math.inf),
            math.log(8, 2), math.log10(1000), math.pow(2, 3), math.hypot(3, 4), math.copysign(2, -1), math.factorial(5),
            math.prod([1, 2, x]), math.comb(5, 2), math.exp(0), math.fsum([0.1] * 10), math.e > 2]


def formatting(x):
    v = x * 1.2345
    return [f"{x:>5}|{x:<5}|{x:^5}|{x:05}|{x:+}|{x:,}|{x * 1000:_}", f"{v:.2f}|{v:10.3f}|{v:e}|{v:.1%}|{v:g}", f"{x:x}|{x:#b}|{x:o}",
            f"{'s':*^7}|{'abc'!r}|{x!s:>3}|{[x]}|{x=}", "{} {}".format(x, "a"), "{1}-{0}".format("a", "b"), "{k}:{k!r}".format(k="v"),
            "{:>6.2f}".format(v), "{0[0]}{0[1]}".format("ab"), format(x, "08.3f"), format(v, ".3"), format("t", "^5"),
            str(1.0), str(0.1 + 0.2), repr(1e-7), str(2 ** 64), str(-0.0), str(1e16), str(123456.789e3), f"{x:{'>'}{6}}"]


KINDS = (int, str)


def starred_membership(x):
    small = [1, 2]
    return [
        x in (*small, 5),
        x not in [0, *small],
        x in {*small, *range(7, 9)},
        type(x) in (*KINDS, type(None)),
        x in (*small,) in (True,),
    ]


def raise_not_an_exception(kind):
    try:
        if kind == 0:
            raise NotImplemented
        if kind == 1:
            raise NotImplemented("no")
        if kind == 2:
            raise "text"
        raise None
    except TypeError as e:
        return str(e)


CASES = [
    ("comprehensions", [6]),
    ("comprehensions", [0]),
    ("loops", [7]),
    ("closures", [4]),
    ("kwargs_calls", [3]),
    ("classes", [3]),
    ("frozen_error", [2]),
    ("exceptions", [1]),
    ("exceptions", [-1]),
    ("reraise", [1]),
    ("custom_raise", [2]),
    ("math_fns", [12]),
    ("math_fns", [-7]),
    ("formatting", [42]),
    ("formatting", [-3]),
    ("starred_membership", [2]),
    ("starred_membership", [5]),
    ("starred_membership", [8]),
    ("starred_membership", [None]),
    ("starred_membership", ["a"]),
    ("raise_not_an_exception", [0]),
    ("raise_not_an_exception", [1]),
    ("raise_not_an_exception", [2]),
    ("raise_not_an_exception", [3]),
]
