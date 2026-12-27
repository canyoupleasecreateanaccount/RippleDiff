"""`__doc__` of functions, classes and methods."""

import functools
import inspect

BASE = "\n\n    Args:\n        df: frame\n"


def add_doc(*args, **kwargs):
    base = BASE

    def deco(f):
        if f.__doc__ is not None:
            f.__doc__ += base
        return f

    return deco(*args, **kwargs)


@add_doc
def one(x):
    """First line.

    More about it
        and deeper.
    """
    return x + 1


def two(x):
    "plain"
    return x


def three(x):
    return x


@add_doc
def four(x):
    return x * 4


class K:
    def m(self):
        """Of m.

        Text
        tab
        """
        return 1

    @staticmethod
    def s():
        "static"
        return 2


def fmt(f):
    f.__doc__ = f.__doc__ % {"x": 3} if f.__doc__ else "none"
    return f


@fmt
def five():
    """Value %(x)d."""
    return 5


def f1():
    return one(1), one.__doc__


def f2():
    return two.__doc__, three.__doc__, four.__doc__, four(2)


def f3():
    return K.m.__doc__, K().m.__doc__, K.s.__doc__


def f4():
    return five(), five.__doc__


def f5():
    def inner():
        """In.

        deep
        """
        return 1

    return inner.__doc__, (lambda: 1).__doc__


def f8():
    def g():
        f"""not a doc {1}"""

    def h():
        b"bytes"

    def i():
        """a""" """b"""

    return g.__doc__, h.__doc__, i.__doc__


COUNT = 0


def f9():
    two.calls = 1
    two.calls += 2
    return two.calls


def f10():
    try:
        two.nope += 1
    except AttributeError as e:
        return str(e)


CASES = [
    ("f1", []),
    ("f2", []),
    ("f3", []),
    ("f4", []),
    ("f5", []),
    ("f8", []),
    ("f9", []),
    ("f10", []),
]
