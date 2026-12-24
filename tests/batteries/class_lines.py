"""`__mro__` of classes."""

import abc


class A:
    pass


class B(A):
    pass


class C(A):
    pass


class D(B, C):
    x = 1


class E(object):
    pass


class F(abc.ABC):
    pass


class G(F):
    pass


class H(ValueError):
    pass


CLS = {"A": A, "B": B, "D": D, "E": E, "G": G, "H": H}


def f1(n, m):
    return CLS[m] in CLS[n].__mro__


def f2(n):
    return [c.__name__ for c in CLS[n].__mro__]


def f3(n):
    return (
        [c.__name__ for c in type(CLS[n]()).__mro__ if "x" in vars(c)]
        if n != "D"
        else 0
    )


def f4(n):
    return getattr(CLS[n], "__mro__")[0] is CLS[n]


def f5(n):
    return len(CLS[n].__mro__), CLS[n].__mro__[-1] is object


CASES = [
    ("f1", ["D", "A"]),
    ("f1", ["A", "D"]),
    ("f1", ["E", "A"]),
    ("f1", ["G", "A"]),
    ("f1", ["H", "A"]),
    ("f2", ["A"]),
    ("f2", ["D"]),
    ("f2", ["E"]),
    ("f2", ["G"]),
    ("f2", ["H"]),
    ("f3", ["D"]),
    ("f4", ["D"]),
    ("f4", ["B"]),
    ("f5", ["D"]),
    ("f5", ["E"]),
]
