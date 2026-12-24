"""`__mro__`, `__bases__` and `issubclass` with ABC and Generic."""

from abc import ABC, ABCMeta
from typing import Generic, TypeVar

T = TypeVar("T")


class A(ABC):
    x = 1


class B:
    pass


class M(metaclass=ABCMeta):
    pass


class G(Generic[T]):
    _own = 3


class E(ValueError):
    msgs = 1


def f1(n):
    return hasattr(A, "register"), hasattr(B, "register"), hasattr(M, "register")


def f3(n):
    return (
        getattr(A, "nope", 5),
        getattr(ABC, "nope", 6),
        getattr(object, "nope", 7),
        getattr(Generic, "nope", 8),
    )


def f5(n):
    try:
        return object.nope
    except AttributeError as e:
        return str(e)


def f9(n):
    return B.__bases__, A.__bases__, G.__bases__, E.__bases__, object.__bases__


def g1(n):
    return [c.__module__ for c in G.__mro__][1:], [c.__qualname__ for c in A.__mro__]


def g2(n):
    return [getattr(c, "msgs", 0) for c in E.__mro__]


def g3(n):
    return (
        ValueError.__bases__,
        int.__bases__,
        bool.__bases__,
        dict.__mro__,
        KeyError.mro(),
    )


def g4(n):
    return B.__subclasses__(), A.__subclasses__()


def g5(n):
    return (
        "x" in A.__dict__,
        "nope" in ABC.__dict__,
        "nope" in object.__dict__,
        "_own" in vars(G),
        "_own" in vars(Generic),
    )


def g6(n):
    out = []
    for c in type(E("a")).__mro__:
        for k in vars(c):
            if k == "msgs":
                out.append(c.__name__)
    return out


CASES = [
    ("f1", [1]),
    ("f3", [1]),
    ("f5", [1]),
    ("f9", [1]),
    ("g1", [1]),
    ("g2", [1]),
    ("g3", [1]),
    ("g4", [1]),
    ("g5", [1]),
    ("g6", [1]),
]
