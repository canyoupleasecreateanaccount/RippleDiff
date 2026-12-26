"""`inspect.getmro`, `__mro__` slices and `functools.reduce` over class dicts."""

import functools
import inspect
import operator


class Base:
    x = {"a": 1}


class Child(Base):
    x = {"b": 2}


def pairs(attrs):
    return [(k, v) for k, v in attrs.items()]


def y1():
    mro = inspect.getmro(Child)
    return functools.reduce(operator.iadd, (pairs(getattr(b, "x", {})) for b in mro[:0:-1]), [])


def y2():
    mro = inspect.getmro(Child)
    return functools.reduce(operator.iadd, (pairs(b.__dict__) for b in mro[:0:-1] if b is Base), [])[0]


def y3():
    return functools.reduce(operator.iadd, [[1], [2]], [])


def y4():
    return [b.__name__ for b in Child.__mro__[:0:-1]]


def y5():
    return len(pairs(getattr(object, "y", object.__dict__)))


def y6():
    out = []
    for b in inspect.getmro(Child)[:0:-1]:
        for k, v in getattr(b, "_declared", b.__dict__).items():
            if isinstance(v, type) and issubclass(v, Base):
                out.append(k)
            if isinstance(v, dict):
                out.append(k)
    return out


CASES = [
    ("y1", []),
    ("y2", []),
    ("y3", []),
    ("y4", []),
    ("y5", []),
    ("y6", []),
]
