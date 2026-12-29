"""Options of the fields of attrs classes (needs the `attrs` package): converters, validators, defaults made from the object, `init=False`, `kw_only`, `alias`, `on_setattr`."""

import attr
import attrs
from attrs import define, field, frozen


def twice(x):
    return x * 2


def as_tuple(xs):
    return tuple(xs)


@define
class A:
    x: int = field(converter=int)
    names: tuple = field(converter=as_tuple, factory=list)


@frozen
class B:
    x: int = field(converter=twice, default=3)
    y: str = field(repr=False, default="s")
    z: int = field(eq=False, default=1)


@attr.s
class C:
    x = attr.ib(converter=int)
    y = attr.ib(default=5, converter=lambda v: v + 1)


@define
class D:
    a: int
    b: list = field(init=False)
    c: int = field(kw_only=True, default=2)

    def __attrs_post_init__(self):
        self.b = [self.a, self.c]


@define
class E:
    _p: int
    q: int = field(alias="other", default=0)


@define
class F:
    x: int = field(converter=int)

    @x.validator
    def _check(self, attribute, value):
        if value < 0:
            raise ValueError("negative")


def positive(instance, attribute, value):
    if value <= 0:
        raise ValueError("must be > 0")


def small(instance, attribute, value):
    if value > 100:
        raise ValueError("too big")


@define
class G:
    x: int = field(validator=positive)
    y: int = field(validator=[positive, small], default=1)


@attr.s
class H:
    x = attr.ib(validator=positive)
    y = attr.ib()

    @y.default
    def _y(self):
        return self.x + 1


@define
class I:
    x: int = field(converter=attrs.converters.optional(int), default=None)


@define
class J:
    x: int = field(on_setattr=attrs.setters.frozen, default=1)
    y: int = 2


@define(kw_only=True)
class K:
    x: int
    y: int = 2


def a(x, n):
    v = A(x, n)
    return v.x, v.names, repr(v)


def a_set(x, n):
    v = A(1)
    v.x = x
    v.names = n
    return v.x, v.names


def b(x):
    v = B(x)
    return v.x, repr(v), v == B(x, "t"), v == B(x, z=5), B().x


def c(x):
    v = C(x)
    v.x = "7"
    return v.x, v.y, C(x, 1).y, repr(v)


def d(x):
    v = D(x, c=9)
    return v.b, repr(v), repr(D(x))


def e(x):
    v = E(x, other=4)
    return v._p, v.q, repr(E(p=x))


def f(x):
    return F(x).x


def f_set(x):
    v = F(1)
    v.x = x
    return v.x


def g(x, y):
    v = G(x, y)
    return v.x + v.y


def g_set(x):
    v = G(1)
    try:
        v.y = x
    except ValueError as e:
        return str(e), v.y
    return v.y


def h(x):
    v = H(x)
    v.x = -5
    return v.x, v.y


def i(x):
    return I(x).x, I().x


def j(x):
    v = J(x)
    v.y = 5
    try:
        v.x = 9
    except AttributeError as e:
        return type(e).__name__
    return v.x


def k(x):
    return K(x=x).y, repr(K(y=1, x=x))


CASES = [
    ("a", [1, [1, 2]]),
    ("a", ["12", ["a"]]),
    ("a", ["z", []]),
    ("a", [2.5, None]),
    ("a_set", ["3", [4]]),
    ("a_set", ["q", [4]]),
    ("b", [2]),
    ("b", ["ab"]),
    ("c", ["4"]),
    ("d", [1]),
    ("e", [1]),
    ("f", [1]),
    ("f", ["-1"]),
    ("f_set", ["5"]),
    ("f_set", [-5]),
    ("g", [1, 2]),
    ("g", [0, 2]),
    ("g", [1, 200]),
    ("g_set", [300]),
    ("g_set", [3]),
    ("h", [1]),
    ("h", [0]),
    ("i", ["1"]),
    ("i", [None]),
    ("j", [1]),
    ("k", [1]),
]
