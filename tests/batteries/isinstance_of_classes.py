"""`isinstance` and `issubclass` where the first argument is a class."""

import abc
import enum
import inspect


class Meta(type):
    pass


class SubMeta(Meta):
    pass


class A(metaclass=Meta):
    pass


class B(A):
    pass


class C(metaclass=SubMeta):
    pass


class P:
    pass


class Color(enum.Enum):
    RED = 1


class Base(abc.ABC):
    pass


class Er(ValueError):
    pass


def a1(x):
    return [
        isinstance(c, type)
        for c in (int, str, P, A, Color, Er, ValueError, Base, type, object)
    ]


def a2(x):
    return [isinstance(c, Meta) for c in (int, P, A, B, C, Color, Er)]


def a3(x):
    return [isinstance(c, SubMeta) for c in (A, B, C)]


def a4(x):
    return [isinstance(c, (str, type)) for c in (int, "a", P(), 3, P)]


def a5(x):
    return [isinstance(c, P) for c in (P, P(), int, A)]


def a6(x):
    return (
        isinstance(Color, enum.EnumMeta),
        isinstance(P, enum.EnumMeta),
        isinstance(Color, P),
    )


def a7(x):
    return isinstance(Base, abc.ABCMeta), isinstance(int, abc.ABCMeta)


def a8(x):
    return [isinstance(c, object) for c in (P, int, Color)], isinstance(int, (int, str))


def a9(x):
    return [callable(c) and not isinstance(c, type) for c in (P, a1, len, 3)]


def b1(x):
    return [inspect.isclass(c) for c in (int, P, P(), a1, Color, Color.RED)]


CASES = [
    ("a1", [1]),
    ("a2", [1]),
    ("a3", [1]),
    ("a4", [1]),
    ("a5", [1]),
    ("a6", [1]),
    ("a7", [1]),
    ("a8", [1]),
    ("a9", [1]),
    ("b1", [1]),
]
