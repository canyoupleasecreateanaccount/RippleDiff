"""`match` statements: value, singleton, capture, wildcard, or, sequence,
mapping and class patterns, guards."""

from dataclasses import dataclass
from enum import Enum
from typing import NamedTuple


class Color(Enum):
    RED = 1
    GREEN = 2


@dataclass
class Point:
    x: int
    y: int


class Pair(NamedTuple):
    left: int
    right: int


class Box:
    __match_args__ = ("width", "height")

    def __init__(self, width, height):
        self.width = width
        self.height = height


def literal(v):
    match v:
        case 0:
            return "zero"
        case 1 | 2 | 3:
            return "small"
        case "a":
            return "letter a"
        case None:
            return "none"
        case True:
            return "true"
        case _:
            return "other"


def capture(v):
    match v:
        case [x]:
            return ("one", x)
        case [x, y]:
            return ("two", x, y)
        case [first, *rest]:
            return ("many", first, rest)
        case []:
            return "empty"
        case other:
            return ("not a list", other)


def star_middle(v):
    match v:
        case (a, *mid, z):
            return (a, mid, z)
        case _:
            return None


def guard(v):
    match v:
        case int(n) if n < 0:
            return "negative"
        case int(n) if n > 100:
            return "big"
        case int() | float():
            return "number"
        case str() as s:
            return "text " + s
        case _:
            return "?"


def mapping(v):
    match v:
        case {"type": "circle", "r": r}:
            return ("circle", r)
        case {"type": "rect", **rest}:
            return ("rect", sorted(rest))
        case {}:
            return "some dict"
        case _:
            return "not a dict"


def classes(v):
    match v:
        case Point(x=0, y=0):
            return "origin"
        case Point(0, y):
            return ("on y", y)
        case Point(x, y) if x == y:
            return ("diagonal", x)
        case Pair(left, right):
            return ("pair", left + right)
        case Box(w, h):
            return ("box", w * h)
        case _:
            return "unknown"


def make(kind, a, b):
    if kind == "p":
        return classes(Point(a, b))
    if kind == "t":
        return classes(Pair(a, b))
    return classes(Box(a, b))


def enums(v):
    c = Color.RED if v == 1 else Color.GREEN
    match c:
        case Color.RED:
            return "red"
        case Color.GREEN:
            return "green"


def no_match(v):
    r = "start"
    match v:
        case 1:
            r = "one"
    return r


def text_not_sequence(v):
    match v:
        case [a, b]:
            return "seq"
        case _:
            return "not seq"


def too_many(v):
    match v:
        case int(a, b):
            return a
    return None


CASES = [
    ("literal", [0]),
    ("literal", [2]),
    ("literal", ["a"]),
    ("literal", [None]),
    ("literal", [True]),
    ("literal", [1.0]),
    ("literal", [7]),
    ("capture", [[5]]),
    ("capture", [[1, 2]]),
    ("capture", [[1, 2, 3, 4]]),
    ("capture", [[]]),
    ("capture", ["ab"]),
    ("capture", [(9,)]),
    ("star_middle", [[1, 2, 3, 4]]),
    ("star_middle", [[1, 2]]),
    ("star_middle", [[1]]),
    ("guard", [-5]),
    ("guard", [500]),
    ("guard", [5]),
    ("guard", [2.5]),
    ("guard", ["hi"]),
    ("guard", [[1]]),
    ("guard", [True]),
    ("mapping", [{"type": "circle", "r": 2}]),
    ("mapping", [{"type": "rect", "w": 1, "h": 2}]),
    ("mapping", [{"type": "tri"}]),
    ("mapping", [[1]]),
    ("make", ["p", 0, 0]),
    ("make", ["p", 0, 5]),
    ("make", ["p", 3, 3]),
    ("make", ["p", 3, 4]),
    ("make", ["t", 3, 4]),
    ("make", ["b", 3, 4]),
    ("enums", [1]),
    ("enums", [2]),
    ("no_match", [1]),
    ("no_match", [2]),
    ("text_not_sequence", ["ab"]),
    ("text_not_sequence", [[1, 2]]),
    ("too_many", [1]),
]
