"""Enum classes inside classes."""

from enum import Enum


class Outer:
    class Color(Enum):
        RED = 1
        BLUE = 2

        def low(self):
            return self.name.lower()

    kind = Color.RED
    other = Color(2)
    both = (Color.RED, Color.BLUE)
    MAP = {Color.RED: "r", Color.BLUE: "b"}

    def go(self, c=Color.BLUE):
        return c.low(), self.kind.low(), self.MAP[c]


def f1(n):
    return Outer.kind


def f2(n):
    return Outer().kind


def f3(n):
    return Outer().go()


def f4(n):
    return Outer.kind is Outer.Color.RED


def f5(n):
    return Outer.other, Outer.both, Outer.MAP


def f6(n):
    return Outer.Color.RED


CASES = [
    ("f1", [1]),
    ("f2", [1]),
    ("f3", [1]),
    ("f4", [1]),
    ("f5", [1]),
    ("f6", [1]),
]
