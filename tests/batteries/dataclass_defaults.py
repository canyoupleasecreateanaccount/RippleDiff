"""Frozen dataclasses with objects as defaults."""

from dataclasses import dataclass


@dataclass(frozen=True)
class Cfg:
    a: int = 1


def f1(n):
    c = Cfg(n)
    try:
        c.a = 5
    except Exception as e:
        return type(e).__name__


def f2(n):
    c = Cfg(n)
    try:
        c.a = 5
    except Exception as e:
        return str(e)


def f3(n):
    c = Cfg(n)
    try:
        c.a = 5
    except AttributeError as e:
        return repr(e)


def f4(n):
    c = Cfg(n)
    c.b = 5


CASES = [
    ("f1", [1]),
    ("f2", [1]),
    ("f3", [1]),
    ("f4", [1]),
]
