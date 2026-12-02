"""Generators with keywords, field() defaults, exception objects, math, Enum classes, NamedTuple helpers and lambda defaults."""
from dataclasses import dataclass, field
from enum import Enum
from typing import NamedTuple
import math


@dataclass
class Item:
    name: str
    tags: list = field(default_factory=list)


class AppError(ValueError):
    pass


def g1(n):
    return max((x % 5 for x in range(n)), default=-1)


def g2(n):
    return [x for row in [[1, 2], [3]] for x in row]


def g3(n):
    return list(map(str, range(3)))


def g4(n):
    return sorted('abc', key=lambda k: -n)


def g5(n):
    it = Item('p')
    it.tags.append('x')
    return it


def g6(n):
    try:
        raise AppError('bad', n)
    except ValueError as e:
        return [str(e), e.args]


def g7(n):
    try:
        {}['k']
    except (IndexError, LookupError) as e:
        return repr(e)


def g8(n):
    try:
        assert n < 0, 'positive'
    except AssertionError as e:
        return str(e)


def g9(n):
    return [math.log(8, 2), math.log10(1000), math.pow(2, 3), math.hypot(3, 4), math.copysign(2, -1)]


def g10(n):
    return [math.factorial(5), math.prod([1, 2, n]), math.comb(5, 2), math.exp(0), math.fsum([0.1] * 10), math.gcd(12, n)]


class Color(Enum):
    RED = 1
    GREEN = 2


class Pair(NamedTuple):
    a: int
    b: str = 'b'


def e1(n):
    return Color


def e2(n):
    return list(Color)


def e3(n):
    return Color.RED in Color


def e4(n):
    return [c.name for c in Color]


def e5(n):
    return len(Color)


def p1(n):
    return Pair(n)._replace(b='z')


def p2(n):
    return Pair(n)._asdict()


def l1(n):
    fns = []
    for i in range(3):
        fns.append(lambda x, i=i: x + i)
    return [f(10) for f in fns]


def l2(n):
    fns = [lambda x, i=i: x + i for i in range(3)]
    return fns[1](10)


def l3(n):
    k = 5
    f = lambda x, k=k: x + k
    return f(1)


CASES = [
    ('g1', [6]),
    ('g2', [1]),
    ('g3', [1]),
    ('g4', [1]),
    ('g5', [1]),
    ('g6', [1]),
    ('g7', [1]),
    ('g8', [1]),
    ('g9', [1]),
    ('g10', [4]),
    ('e2', [1]),
    ('e3', [1]),
    ('e4', [1]),
    ('e5', [1]),
    ('p1', [1]),
    ('p2', [1]),
    ('l1', [1]),
    ('l2', [1]),
    ('l3', [1]),
]
