"""`__init_subclass__`, attributes set on classes and registries filled at import time."""

import functools


class Reg:
    items = {}
    names = []

    @classmethod
    def register(cls, name):
        def deco(f):
            cls.items[name] = f
            cls.names.append(name)
            return f

        return deco

    def get(self, k):
        return self.items[k](k)


@Reg.register("a")
def fa(x):
    return x + "1"


@Reg.register("b")
def fb(x):
    return x + "2"


def k1(n):
    return Reg.items[n](n), Reg().get(n), Reg.names


def k2(n):
    return Reg.items.get(n) is None, len(Reg.names)


class Plug:
    known = {}

    def __init_subclass__(cls, **kw):
        cls.known[cls.__name__] = cls


class PA(Plug):
    def go(self):
        return "pa"


class PB(PA):
    def go(self):
        return "pb"


def k3(n):
    return Plug.known[n]().go(), sorted(Plug.known), len(Plug().known)


def add(x, y=0):
    return x + y


class Late:
    n = 0

    def __init__(self, n):
        self.n = n


Late.plus = functools.partial(add, 5)
Late.size = len
Late.twice = lambda self, k=2: self.n * k
Late.total = []
Late.total.append(1)
Late.names = {"a": 1}


def k4(n):
    x = Late(n)
    return x.plus(n), x.size("abc"), x.twice(), x.twice(3), Late.twice(x), x.names


def k5(n):
    return Late.total


def make(name):
    def f(self):
        return (name, self.n)

    return f


for _m in ("one", "two"):
    setattr(Late, _m, make(_m))


def k6(n):
    return (
        Late(n).one(),
        Late(n).two(),
        hasattr(Late, "three"),
        getattr(Late(n), "two")(),
    )


class Point:
    x = 1


Point.x = 5
Point.y = Point.x + 1


def k7(n):
    return Point.x, Point().x, Point.y, Point().y + n


def patch(cls):
    old = cls.show

    @functools.wraps(old)
    def show(self, *a):
        return "<" + old(self, *a) + ">"

    cls.show = show
    return cls


@patch
class Shown:
    def __init__(self, n):
        self.n = n

    def show(self):
        return str(self.n)


class Shown2(Shown):
    def show(self):
        return "2" + super().show()


def k8(n):
    return Shown(n).show(), Shown2(n).show(), Shown.show(Shown(n)), Shown.show.__name__


def init_by(cls):
    def __init__(self, **kw):
        for k, v in kw.items():
            setattr(self, k, v)

    cls.__init__ = __init__
    return cls


@init_by
class Bag:
    pass


def k9(n):
    b = Bag(a=n, b=2)
    return b.a, b.b, hasattr(b, "c")


CASES = [
    ("k1", ["a"]),
    ("k1", ["b"]),
    ("k2", ["a"]),
    ("k2", ["b"]),
    ("k3", ["PA"]),
    ("k3", ["PB"]),
    ("k4", [1]),
    ("k4", [3]),
    ("k5", [1]),
    ("k5", [3]),
    ("k6", [1]),
    ("k6", [3]),
    ("k7", [1]),
    ("k7", [3]),
    ("k8", [1]),
    ("k8", [3]),
    ("k9", [1]),
    ("k9", [3]),
]
