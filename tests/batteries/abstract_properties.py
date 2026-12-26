"""Abstract properties, class and static methods."""

from abc import ABC, abstractmethod


class A(ABC):
    @property
    @abstractmethod
    def x(self): ...

    @staticmethod
    @abstractmethod
    def s(): ...

    @classmethod
    @abstractmethod
    def c(cls):
        return cls.__name__

    @abstractmethod
    def m(self):
        return 3


def a1():
    return type(A.x).__name__, isinstance(A.x, property), A.x.fget.__name__


def a2():
    return A.x.__isabstractmethod__


def a3():
    return A.__dict__["x"] is A.x


def a4():
    return A.m.__isabstractmethod__, A.m(1)


def a5():
    return type(A.__dict__["s"]).__name__, type(A.__dict__["c"]).__name__, A.c()


def a6():
    return A.__dict__["s"].__isabstractmethod__, A.__dict__["c"].__isabstractmethod__


CASES = [
    ("a1", []),
    ("a2", []),
    ("a3", []),
    ("a4", []),
    ("a5", []),
    ("a6", []),
]
