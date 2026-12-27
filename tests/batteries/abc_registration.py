"""`ABC.register` and `__subclasshook__`."""

from abc import ABC, ABCMeta, abstractmethod
import collections.abc
from collections.abc import Sequence, Mapping
from numbers import Number


class A(ABC):
    x = 1


class A2(A):
    pass


class B:
    def hi(self):
        return "hi"


A.register(B)


class B2(B):
    pass


class C:
    pass


A2.register(C)


@A.register
class D:
    n = 4

    def hi(self):
        return "D"


class S:
    def __len__(self):
        return 1

    def __getitem__(self, i):
        return i


Sequence.register(S)


@Mapping.register
class M:
    def keys(self):
        return ["a"]

    def __getitem__(self, k):
        return 1


class Hook(ABC):
    @classmethod
    def __subclasshook__(cls, other):
        if cls is Hook:
            return hasattr(other, "hi")
        return NotImplemented


class N:
    pass


Number.register(N)


class Plain(metaclass=ABCMeta):
    pass


Plain.register(int)


def f1(n):
    return (
        isinstance(B(), A),
        isinstance(B2(), A),
        isinstance(C(), A),
        isinstance(C(), A2),
        isinstance(B(), A2),
        isinstance(S(), A),
    )


def f2(n):
    return isinstance(D(), A), D().hi(), D.n, issubclass(D, A), D.__name__


def f3(n):
    return (
        isinstance(S(), Sequence),
        isinstance(S(), collections.abc.Iterable),
        isinstance(M(), Mapping),
        isinstance(M(), collections.abc.Sized),
    )


def f5(n):
    return isinstance(N(), Number), isinstance(C(), Number)


def f6(n):
    return isinstance(n, Plain), isinstance("a", Plain), issubclass(bool, Plain)


def f7(n):
    try:
        raise ValueError(1)
    except Exception as e:
        return isinstance(e, A)


def g1(n):
    return issubclass(A, A2), issubclass(B2, A), issubclass(C, A2)


CASES = [
    ("f1", [1]),
    ("f2", [1]),
    ("f3", [1]),
    ("f5", [1]),
    ("f6", [1]),
    ("f7", [1]),
    ("g1", [1]),
]
