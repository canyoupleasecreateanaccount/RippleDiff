"""attrs classes (needs the `attrs` package; run with scripts/fuzz/run.py): @define, @frozen, @attr.s with attr.ib, defaults, factories, post-init."""

import attr
from attrs import define, field, frozen, Factory


@define
class Point:
    x: int
    y: int = 0

    def norm1(self):
        return abs(self.x) + abs(self.y)


@frozen
class Pair:
    a: str
    b: str = "z"


@attr.s
class Old:
    name = attr.ib()
    size = attr.ib(default=1)
    tags = attr.ib(factory=list)


@attr.s(auto_attribs=True, frozen=True)
class Auto:
    u: int
    v: list = attr.Factory(list)


@define
class Post:
    n: int
    double: int = field(default=0)

    def __attrs_post_init__(self):
        self.double = self.n * 2


@define(order=True)
class Ver:
    major: int
    minor: int = field(default=0)


class Sub(Point):
    def total(self):
        return self.x + self.y


@define
class Child(Point):
    z: int = 5


@attr.s(eq=False)
class Ident:
    v = attr.ib()


@define
class Priv:
    _secret: int
    _very: str = "v"
    public: int = 1

    def show(self):
        return (self._secret, self._very, self.public)


def catch(fn):
    try:
        return fn()
    except Exception as e:  # noqa: BLE001
        return (type(e).__name__, str(e))


def a1(i):
    p = Point(i)
    q = Point(i, y=i + 1)
    return (repr(p), repr(q), p == Point(i, 0), p == q, p.norm1(), q.norm1())


def a2(i):
    p = Pair(str(i))
    q = Pair("a", b=str(i))

    def setit():
        p.a = "x"

    return (repr(p), repr(q), p == Pair(str(i), "z"), {p: 1}[Pair(str(i))], len({p, Pair(str(i)), q}))


def a3(i):
    o = Old("n" + str(i))
    o.tags.append(i)
    o2 = Old("n" + str(i), size=i)
    return (repr(o), repr(o2), o == o2, o < Old("zz"), sorted([Old("b"), Old("a", 3)]), Old("q").tags)


def a4(i):
    a = Auto(i)
    b = Auto(i, [i])
    return (repr(a), repr(b), a == Auto(i), a != b)


def a5(i):
    p = Post(i)
    return (repr(p), p.double, Post(i, 7).double)


def a6(i):
    vs = [Ver(2, i), Ver(1, 9), Ver(2), Ver(i, i)]
    return (sorted(vs), Ver(1) < Ver(1, 1), Ver(3) >= Ver(2, 9), max(vs), catch(lambda: Point(1) < Point(2)))


def a7(i):
    s = Sub(i, 2)
    c = Child(i)
    return (repr(s), s.total(), repr(c), c == Child(i, 0, 5), c.norm1(), Child(1, 2, 3).z)


def a8(i):
    a, b = Ident(i), Ident(i)
    return (a == b, a == a, a != b, repr(a))


def a9(i):
    p = Point(i, 1)
    p.x = i * 10
    return (p.x, repr(p))



def a10(i):
    # Errors: frozen assignment, missing argument, unhashable instance.
    p = Pair(str(i))

    def setit():
        p.a = "x"

    return (catch(setit), catch(lambda: Point()), catch(lambda: hash(Point(i))), catch(lambda: {Point(i)}))


def a11(i):
    p = Priv(i)
    q = Priv(secret=i, very="w", public=2)
    return (repr(p), repr(q), p.show(), q.show(), p == Priv(i), Priv(i, "x", 3).show())


CASES = [
    ('a1', [0]),
    ('a1', [1]),
    ('a1', [3]),
    ('a2', [0]),
    ('a2', [1]),
    ('a2', [3]),
    ('a3', [0]),
    ('a3', [1]),
    ('a3', [3]),
    ('a4', [0]),
    ('a4', [1]),
    ('a4', [3]),
    ('a5', [0]),
    ('a5', [1]),
    ('a5', [3]),
    ('a6', [0]),
    ('a6', [1]),
    ('a6', [3]),
    ('a7', [0]),
    ('a7', [1]),
    ('a7', [3]),
    ('a8', [0]),
    ('a8', [1]),
    ('a8', [3]),
    ('a9', [0]),
    ('a9', [1]),
    ('a9', [3]),
    ('a10', [0]),
    ('a11', [0]),
    ('a11', [2]),
]
