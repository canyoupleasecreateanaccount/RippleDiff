"""What the attrs package itself offers for its classes (needs the `attrs` package): its validators and converters, `evolve`, `asdict`, `astuple`, classes below others."""

import attr
import attrs
from attr.validators import in_, instance_of, optional
from attrs import Factory, define, evolve, field, frozen, validators
from pathlib import Path


LIMIT = 10
KINDS = ("a", "b")


def first(self):
    return [self.x]


@define
class A:
    x: int = field(validator=instance_of(int))
    y: str = field(default="s", validator=optional(instance_of((str, bytes))))
    z: str = field(default="a", validator=in_(KINDS))


@define
class B:
    x: int = field(validator=[validators.ge(0), validators.lt(LIMIT)])
    names: list = field(factory=list, validator=validators.max_len(2))
    y: list = field(default=Factory(lambda self: [self.x, 1], takes_self=True))
    z: list = Factory(first, takes_self=True)


@define
class C:
    rows: list = field(validator=validators.deep_iterable(instance_of(int), instance_of(list)))


@define
class D:
    x: int = field(converter=attrs.converters.pipe(str, len))
    y: int = field(converter=attrs.converters.default_if_none(7), default=None)
    z: list = field(converter=attrs.converters.default_if_none(factory=list), default=None)
    w: int = field(converter=[int, abs], default="-3")


@define
class E(D):
    more: int = field(converter=int, default="8")

    @more.validator
    def _more(self, attribute, value):
        if value > self.x:
            raise ValueError(f"{attribute.name} is {value}")


class F(E):
    def total(self):
        return self.x + self.more


@frozen
class G:
    x: int = field(converter=int)
    seen: list = field(factory=list, eq=False, repr=False)

    def with_x(self, x):
        return evolve(self, x=x)


@attr.s(frozen=True, auto_attribs=True)
class H:
    a: int = attr.ib(converter=int)
    b: int = attr.ib(default=2, kw_only=True)
    c: int = attr.ib(init=False, default=9)


@attr.s
class I:
    x = attr.ib(converter=int, on_setattr=attr.setters.convert)
    z = attr.ib(default=attr.NOTHING)
    y = attr.ib(default=1, on_setattr=[attr.setters.convert, attr.setters.validate], converter=int)


@define
class J:
    a: int = field(converter=int, on_setattr=attrs.setters.NO_OP)
    shared: list = [1]


@define
class K:
    _hidden: int = field(alias="hidden", converter=int)
    _low: int = field(default=1)

    @staticmethod
    def make(x):
        return K(hidden=x, low=2)


@define(slots=False)
class L:
    x: int = field()
    y: int = field(init=False)
    z: int = field(init=False)

    @y.default
    def _y(self):
        self.extra = "e"
        return self.x * 2

    @z.default
    def _z(self):
        return self.y + 1


def shown(f, *args):
    try:
        return f(*args)
    except (TypeError, AttributeError) as e:
        return type(e).__name__
    except ValueError as e:
        return str(e) if "in" not in str(e) else type(e).__name__


def kind(f):
    try:
        return f()
    except (TypeError, ValueError) as e:
        return type(e).__name__


def a(x, y, z):
    return kind(lambda: repr(A(x, y, z)))


def a_set(x):
    v = A(1)
    return kind(lambda: setattr(v, "z", x)), v.z


@define
class M:
    x: int
    rows: tuple = ()
    b: object = None


def plain(x):
    v = M(x, (1, [2]), M(3, ({"k": M(4)},)))
    return attr.asdict(v), attrs.asdict(v), attr.astuple(v), attrs.has(M), attrs.has(int)


def tuples(x):
    v = M(x, ([M(1), [M(2)]], {"k": M(3), "l": [M(4)]}), {"a": M(5), M: 1})
    return attr.astuple(v), attrs.astuple(v)


def keys(x):
    v = M(x, [], {(1, 2): (3, 4)})
    return attr.asdict(v), attrs.asdict(v), attr.asdict(v, retain_collection_types=True)


def frozen_twice(x):
    @frozen
    class P:
        a: int

    def setit():
        P(x).a = 3

    try:
        setit()
    except AttributeError as e:
        return type(e).__name__, str(e), e.args


def again(x):
    v = K(hidden=x)
    return repr(evolve(v, low=5)), repr(attr.evolve(v)), shown(lambda: evolve(v, other=1))


def b(x, names):
    return shown(lambda: (B(x, names).y, B(x).z, repr(B(x, names))))


def c(rows):
    return shown(lambda: C(rows).rows)


def d(x, y):
    v = D(x, y, y)
    return v.x, v.y, v.z, v.w


def e(x, more):
    return shown(lambda: repr(E(x, more=more)))


def f(x):
    v = F(x)
    v.x = "abcdefghijkl"
    return v.total(), repr(v)


def g(x, y):
    v = G(x, [1])
    w = v.with_x(y)
    return v == w, repr(w), w.seen, G(x) == G(x, [2])


def h(x):
    v = H(x, b=5)
    return repr(v), shown(lambda: H(x, 5)), v < H(x + 1, b=0)


def i(x):
    v = I(x, z=3)
    v.x = "12"
    v.y = "13"
    return v.x, v.y, shown(lambda: I(1))


def j(x):
    v = J(x)
    v.a = x
    return v.a, v.shared, J(1).shared is J(2).shared


def k(x):
    v = K.make(x)
    return v._hidden, v._low, repr(v), shown(lambda: K(x))


def m(x):
    v = L(x)
    return v.x, v.y, v.z, v.extra


def n(x):
    return shown(lambda: L(x, y=1))


CASES = [
    ("a", [1, "s", "a"]),
    ("a", ["1", "s", "a"]),
    ("a", [True, None, "b"]),
    ("a", [1, 2, "a"]),
    ("a", [1, "s", "c"]),
    ("a_set", ["b"]),
    ("a_set", ["q"]),
    ("b", [1, ["a"]]),
    ("b", [-1, []]),
    ("b", [10, []]),
    ("b", [2, [1, 2, 3]]),
    ("b", [2.5, None]),
    ("c", [[1, 2]]),
    ("c", [[1, "2"]]),
    ("c", [(1, 2)]),
    ("d", ["abc", None]),
    ("d", [1234, [3]]),
    ("e", ["abcdefghijk", 3]),
    ("e", ["ab", "3"]),
    ("f", ["abcdefghi"]),
    ("g", ["1", 2]),
    ("g", [1, "x"]),
    ("h", [1]),
    ("i", ["4"]),
    ("j", ["4"]),
    ("k", ["4"]),
    ("m", [4]),
    ("n", [4]),
    ("plain", [4]),
    ("again", ["4"]),
    ("tuples", [4]),
    ("keys", [4]),
    ("frozen_twice", [4]),
]
