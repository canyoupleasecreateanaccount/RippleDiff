"""`__name__`, `__qualname__` and class names of generic and protocol classes."""

import typing, abc
from typing import Generic, TypeVar, Protocol
from abc import ABC

T = TypeVar("T")
U = TypeVar("U")


class F(Generic[T]):
    msgs = {"a": 1}


class S(F[str]):
    msgs = {"b": 2}


class L(F[typing.List[T]]):
    pass


class A(ABC):
    x = 1


class B(A, Generic[T]):
    y = 2


class M1:
    pass


class C(F[int], M1):
    z = 3


class P(Protocol):
    def go(self): ...
class PI(P):
    def go(self):
        return 1


class G2(Generic[T], F[T]):
    pass


class H(A, F[int]):
    pass


class K(M1, metaclass=abc.ABCMeta):
    pass


def names(c):
    return [k.__name__ for k in c.__mro__]


def f1(n):
    return names(F), names(S), names(L)


def f2(n):
    return names(A), names(B), names(C)


def f3(n):
    return names(P), names(PI), names(G2)


def f4(n):
    return names(H), names(K)


def f5(n):
    out = {}
    for c in reversed(S.__mro__):
        out.update(getattr(c, "msgs", {}))
    return out


def f6(n):
    return [getattr(c, "nope", 0) for c in B.__mro__], [
        hasattr(c, "x") for c in B.__mro__
    ]


def f8(n):
    return (
        S.mro() == list(S.__mro__),
        F.__mro__[-1] is object,
        F.__mro__[1] is Generic,
        Generic in S.__mro__,
    )


def g1(n):
    return [("msgs" in vars(c)) for c in S.__mro__], [
        "msgs" in c.__dict__ for c in S.__mro__
    ]


def g3(n):
    class Q(F[int]):
        pass

    return [c.__name__ for c in Q.__mro__]


CASES = [
    ("f1", [1]),
    ("f2", [1]),
    ("f3", [1]),
    ("f4", [1]),
    ("f5", [1]),
    ("f6", [1]),
    ("f8", [1]),
    ("g1", [1]),
    ("g3", [1]),
]
