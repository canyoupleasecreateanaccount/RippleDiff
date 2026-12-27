"""Class bodies with loops, conditions, descriptors, lambdas and `+=`."""

import dataclasses
import enum
import functools
import typing

FLAG = True
SEEN = []


def note(x):
    SEEN.append(x)
    return x


class Named:
    def __set_name__(self, owner, name):
        self.name = name

    def __get__(self, obj, owner=None):
        return (self.name, obj is None)


class Data:
    def __init__(self, start):
        self.start = start

    def __set_name__(self, owner, name):
        self.key = "_" + name

    def __get__(self, obj, owner=None):
        if obj is None:
            return self
        return obj.__dict__.get(self.key, self.start)

    def __set__(self, obj, value):
        obj.__dict__[self.key] = value + 1


class Fields:
    if FLAG:
        one = Named()
        size = Data(5)
    two = three = Named()

    def grow(self, n):
        self.size = self.size + n
        return self.size


class Table:
    codes = {}
    for i, k in enumerate(["a", "b", "c"]):
        codes[k] = i
    names = list(codes)
    names.append("z")
    top = max(codes.values())
    del i

    def get(self, k):
        return self.codes[k], self.names, self.top, k

    def has(self):
        return hasattr(self, "i"), hasattr(self, "k"), self.k


class Guard:
    try:
        limit = int("x")
    except ValueError as err:
        limit = -1
    with_default = lambda self, n=limit: n * 2
    twice = lambda self, n: n * 2
    if limit < 0:
        twice = lambda self, n: n * 3


class Base:
    parts = ("a", "b")
    handler = None

    if FLAG:

        @staticmethod
        def make(x):
            return [x]

        @classmethod
        def build(cls, x):
            return cls.__name__, x

        @functools.lru_cache(maxsize=None)
        def heavy(self):
            return 11

    def run(self, x):
        return self.make(x), self.build(x), self.heavy()


class Derived(Base):
    parts = Base.parts + ("c",)
    parts += ("d",)
    handler = other = note("made")

    def run(self, x):
        return super().run(x), self.parts, self.handler, self.other


@dataclasses.dataclass
class Point:
    x: int
    y: int = 2
    if FLAG:
        z: int = 7
    ORIGIN = other = (0, 0)

    def total(self):
        return self.x + self.y, self.other


class Matcher:
    kinds = types = (int, str)
    kinds = kinds + (float,)

    def check(self, v):
        return isinstance(v, self.types), isinstance(v, self.kinds)


class Counter:
    count = 0
    count += 1
    items = more = []

    def __init__(self, x):
        self.items.append(x)
        Counter.count += 1

    @classmethod
    def state(cls):
        return cls.count, cls.more, cls.items is cls.more


def a1(n):
    f = Fields()
    return Fields.one, f.one, f.two, f.three, f.size, f.grow(n), Fields.size.key


def b1(k):
    return Table().get(k)


def d1(n):
    return Derived().run(n), Base().run(n), Derived.make(n), Derived.build(n)


def e1(n):
    p = Point(n)
    return p.total()


def f1(v):
    return Matcher().check(v)


def h1(n):
    Counter(n)
    Counter(n + 1)
    return Counter.state()


CASES = [
    ("a1", [3]),
    ("b1", ["b"]),
    ("b1", ["x"]),
    ("d1", [4]),
    ("e1", [4]),
    ("f1", [1.5]),
    ("f1", ["s"]),
    ("h1", [1]),
]
