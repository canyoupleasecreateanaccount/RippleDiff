"""Functions defined in branches and in `try`."""

import os


def j(x):
    return 1


if True:

    def j(x):
        return 2


def h(x):
    return 1


if os.environ.get("NOPE") is None:

    def h(x):
        return 2


try:
    import json

    def q(x):
        return 1

except ImportError:

    def q(x):
        return 2


def a1(x):
    return j(x)


def a2(x):
    return h(x)


def a3(x):
    return [j][0](x), [h][0](x)


def a4(x):
    return q(x), [q][0](x)


CASES = [
    ("a1", [3]),
    ("a2", [3]),
    ("a3", [3]),
    ("a4", [3]),
]
