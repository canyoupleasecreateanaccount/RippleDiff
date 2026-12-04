"""functools.cached_property: computed once, stored on the instance;
map() over several iterables."""

import functools
from dataclasses import dataclass


class Counter:
    def __init__(self, v):
        self.v = v
        self.calls = 0

    @functools.cached_property
    def double(self):
        self.calls += 1
        return self.v * 2


@dataclass
class Area:
    w: int
    h: int

    @functools.cached_property
    def size(self):
        return self.w * self.h


def value(x):
    return Counter(x).double


def once(x):
    c = Counter(x)
    a = c.double
    c.v = 100
    return (a, c.double, c.calls)


def assigned(x):
    c = Counter(x)
    c.double = -1
    return (c.double, c.calls)


def in_dataclass(x):
    a = Area(x, 3)
    return (a.size, a.size)



def map_pairs(x):
    return list(map(lambda a, b: a * b, [x, 2, 3], (4, 5)))


def map_three(x):
    return list(map(min, [x, 9], [5, 1], [7, 7, 7]))

CASES = [
    ("value", [3]),
    ("once", [2]),
    ("assigned", [5]),
    ("in_dataclass", [4]),
    ("map_pairs", [3]),
    ("map_three", [6]),
]
