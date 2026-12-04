"""collections.namedtuple() at module level: fields from a string or a
list, defaults, indexing, unpacking, _replace, _asdict, repr and equality."""

import collections
from collections import namedtuple

Point = namedtuple("Point", "x y")
Color = collections.namedtuple("Color", ["red", "green", "blue"], defaults=[0])
Pair = namedtuple("Pair", "left, right")


def make(a):
    return Point(a, 2)


def fields(a):
    p = Point(x=a, y=a + 1)
    return (p.x, p.y, p[0], p[-1], len(p))


def unpack(a):
    x, y = Point(a, 5)
    return x * y


def defaults(a):
    return Color(a, 1)


def replaced(a):
    return Point(a, 2)._replace(y=9)


def as_dict(a):
    return Point(a, 3)._asdict()


def equal(a):
    return (Point(a, 1) == (a, 1), Point(a, 1) == Point(a, 2))


def pair_text(a):
    return repr(Pair(a, "b"))


def missing(a):
    return Point(a)


def as_tuple(a):
    return isinstance(Point(a, 1), tuple)


CASES = [
    ("make", [1]),
    ("fields", [4]),
    ("unpack", [3]),
    ("defaults", [7]),
    ("replaced", [1]),
    ("as_dict", [2]),
    ("equal", [1]),
    ("pair_text", ["a"]),
    ("missing", [1]),
    ("as_tuple", [1]),
]
