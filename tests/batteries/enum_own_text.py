"""Members with their own `__str__` and `__repr__` in containers."""

from enum import Enum


class Shown(Enum):
    A = "a"
    B = "b"

    def __repr__(self):
        return "R" + self.name

    def __lt__(self, o):
        return self.value < o.value


def f1(n):
    return Shown.A < Shown.B


def f2(n):
    return sorted([Shown.B, Shown.A])


def f3(n):
    return str([Shown.B])


def f4(n):
    return Shown.A > Shown.B


CASES = [
    ("f1", [1]),
    ("f2", [1]),
    ("f3", [1]),
    ("f4", [1]),
]
