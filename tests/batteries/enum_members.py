"""Members with attributes set by `__init__`."""

from enum import Enum


class P(Enum):
    A = 1


class Info(Enum):
    A = (1, "a")

    def __init__(self, num, short):
        self.num = num


class Lone(Enum):
    A = "x"

    def go(self):
        return 1


def f1(n):
    try:
        P("x")
    except ValueError as e:
        return str(e)


def f2(n):
    try:
        Info("x")
    except ValueError as e:
        return str(e)


def f3(n):
    try:
        Info(n)
    except ValueError as e:
        return str(e)


def f4(n):
    try:
        Lone(n)
    except ValueError as e:
        return str(e)


def f5(n):
    try:
        Lone(n)
    except ValueError as e:
        return e.args


def f6(n):
    try:
        Info(n)
    except ValueError as e:
        return e.args


CASES = [
    ("f1", [1]),
    ("f2", [1]),
    ("f3", [1]),
    ("f4", [1]),
    ("f5", [1]),
    ("f6", [1]),
]
