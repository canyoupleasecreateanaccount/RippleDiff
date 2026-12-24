"""Special methods called by name."""

from dataclasses import dataclass


@dataclass
class P:
    x: int = 1


@dataclass(frozen=True)
class F:
    x: int = 1


class E(Exception):
    pass


class E2(ValueError):
    def __str__(self):
        return "S" + super().__str__()


class R:
    def __init__(self, v):
        self.v = v

    def __repr__(self):
        return f"R({self.v})"


def f1(n):
    return (
        P(n).__repr__(),
        P(n).__str__(),
        E("a", n).__repr__(),
        E("a").__str__(),
        E2("q").__str__(),
        E2("q").__repr__(),
    )


def f3(n):
    return R(n).__str__(), R(n).__format__(""), "{}".format(R(n)), R(n).__repr__()


def f4(n):
    return (
        (3).__repr__(),
        "a".__repr__(),
        [1, "b"].__repr__(),
        (1,).__str__(),
        {"a": n}.__repr__(),
        "x".__str__(),
        (2.5).__str__(),
    )


def f5(n):
    return (
        "abc".__len__(),
        [1, 2].__len__(),
        {"a": 1}.__contains__("a"),
        [1, 2].__contains__(3),
        "abc".__contains__("b"),
        [4, 5].__getitem__(1),
        {"a": 3}.__getitem__("a"),
        "abc".__getitem__(0),
    )


def f6(n):
    return (
        (3).__add__(4),
        "a".__add__("b"),
        [1].__add__([2]),
        (3).__eq__(3),
        (3).__eq__("a"),
        "a".__eq__("a"),
        (3).__lt__(4),
        (5).__sub__(n),
        (5).__mul__(n),
        "ab".__mul__(2),
    )


def f7(n):
    d = {"a": 1}
    d.__setitem__("b", 2)
    l = [1, 2]
    l.__setitem__(0, 9)
    d.__delitem__("a")
    it = [1, 2].__iter__()
    return d, l, next(it), it.__next__()


def f8(n):
    return (
        (5).__bool__(),
        (0).__bool__(),
        (5).__int__(),
        (5.5).__int__(),
        (5).__float__(),
        (5).__index__(),
        (-5).__abs__(),
        (-5).__neg__(),
        (7).__floordiv__(2),
        (7).__mod__(2),
        (7).__truediv__(2),
    )


def f9(n):
    try:
        raise KeyError("k")
    except KeyError as e:
        return e.__str__(), e.__repr__(), e.__class__.__name__


CASES = [
    ("f1", [2]),
    ("f3", [2]),
    ("f4", [2]),
    ("f5", [2]),
    ("f6", [2]),
    ("f7", [2]),
    ("f8", [2]),
    ("f9", [2]),
]
