"""`C.__dict__`, `dir()` and `vars()` of classes."""

import typing
from abc import ABC, abstractmethod
from typing import Generic, TypeVar
from dataclasses import dataclass

T = TypeVar("T")


class A:
    "doc"

    x = 1

    def f(self):
        self.q = 1


class B(A):
    y: int = 2
    z: str

    def g(self):
        pass


class C(ABC):
    @abstractmethod
    def h(self): ...
class D(C):
    def h(self):
        return 1


class G(Generic[T]):
    n = 1


class G2(G[int]):
    m = 1


class E(ValueError):
    code = 3


class E2(E):
    pass


class P:
    @property
    def p(self):
        return 1

    @staticmethod
    def s():
        return 2

    @classmethod
    def c(cls):
        return 3

    class Inner:
        pass

    a, b = 1, 2
    if 1 < 2:
        pass
    if False:
        w = 5


def f1(n):
    return list(vars(A)), list(vars(B))


def f2(n):
    return list(vars(C)), list(vars(D))


def f3(n):
    return list(vars(G)), list(vars(G2))


def f4(n):
    return list(vars(E)), list(vars(E2))


def f7(n):
    return [c.__name__ for c in E2.__mro__ if "__init__" in c.__dict__], [
        c.__name__ for c in D.__mro__ if "h" in vars(c)
    ]


def f8(n):
    out = {}
    for c in reversed(B.__mro__):
        for k, v in vars(c).items():
            if not k.startswith("__") and not callable(v):
                out[k] = v
    return out


def f9(n):
    return [
        k
        for c in E2.__mro__
        for k in c.__dict__
        if k in ("args", "code", "with_traceback")
    ]


def g1(n):
    return dir(A), dir(B())


def g2(n):
    return A.__dict__["x"], A.__dict__.get("nope"), "f" in A.__dict__, "f" in B.__dict__


def g3(n):
    return A.__qualname__, A.__base__.__name__, B.__base__.__name__


def g4(n):
    return list(vars(object))[:3], "__eq__" in object.__dict__, list(vars(Exception))


CASES = [
    ("f1", [1]),
    ("f2", [1]),
    ("f3", [1]),
    ("f4", [1]),
    ("f7", [1]),
    ("f8", [1]),
    ("f9", [1]),
    ("g1", [1]),
    ("g2", [1]),
    ("g3", [1]),
    ("g4", [1]),
]
