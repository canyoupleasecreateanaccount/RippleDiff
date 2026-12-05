"""sys.exc_info() inside and outside except blocks."""

import sys


class AppError(Exception):
    pass


def inside(x):
    try:
        if x:
            raise AppError("bad")
        1 / 0
    except Exception:
        ty, val, tb = sys.exc_info()
        return ty.__name__, str(val) if x else type(val).__name__, tb is not None


def outside(x):
    return sys.exc_info(), x


def after(x):
    try:
        raise ValueError(x)
    except ValueError:
        pass
    return sys.exc_info()[0], x


CASES = [
    ("inside", [1]),
    ("inside", [0]),
    ("outside", [2]),
    ("after", [3]),
]
