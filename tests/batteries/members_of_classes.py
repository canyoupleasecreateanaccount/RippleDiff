"""`inspect.getmembers` and `dir` of classes, and what every class has."""

import inspect


class Base:
    kind = "base"

    def shared(self):
        return 1


class Thing(Base):
    """Doc."""

    size: int = 3

    def __init__(self, n=0):
        self.n = n

    def one(self):
        return self.n

    @staticmethod
    def still(x):
        return x

    @classmethod
    def made(cls):
        return cls()

    @property
    def twice(self):
        return self.n * 2


def each(name):
    try:
        v = getattr(Thing, name)
    except AttributeError as e:
        return str(e)
    return callable(v), inspect.isfunction(v), inspect.ismethod(v), inspect.isclass(v), inspect.isroutine(v)


def functions():
    return [n for n, _ in inspect.getmembers(Thing, inspect.isfunction)]


def functions_named():
    return [n for n, f in inspect.getmembers(Thing, predicate=inspect.isfunction) if not n.startswith("_")]


def methods():
    return [(n, m.__name__) for n, m in inspect.getmembers(Thing(4), inspect.ismethod)]


def class_methods():
    return [n for n, m in inspect.getmembers(Thing, inspect.ismethod)]


def called():
    return [m() for n, m in inspect.getmembers(Thing(4), predicate=inspect.ismethod) if n in ("one", "shared")]


def own_callable():
    return [n for n, v in inspect.getmembers(Thing, callable) if not n.startswith("_")]


def props():
    return [n for n, v in inspect.getmembers(Thing, lambda v: isinstance(v, property))]


def by_dir():
    return [n for n in dir(Thing) if callable(getattr(Thing, n)) and not n.startswith("__")]


CASES = [
    ("each", ["__class__"]),
    ("each", ["__delattr__"]),
    ("each", ["__dict__"]),
    ("each", ["__dir__"]),
    ("each", ["__doc__"]),
    ("each", ["__eq__"]),
    ("each", ["__format__"]),
    ("each", ["__ge__"]),
    ("each", ["__getattribute__"]),
    ("each", ["__getstate__"]),
    ("each", ["__gt__"]),
    ("each", ["__hash__"]),
    ("each", ["__init__"]),
    ("each", ["__init_subclass__"]),
    ("each", ["__le__"]),
    ("each", ["__lt__"]),
    ("each", ["__module__"]),
    ("each", ["__ne__"]),
    ("each", ["__new__"]),
    ("each", ["__reduce__"]),
    ("each", ["__reduce_ex__"]),
    ("each", ["__repr__"]),
    ("each", ["__setattr__"]),
    ("each", ["__sizeof__"]),
    ("each", ["__str__"]),
    ("each", ["__subclasshook__"]),
    ("each", ["__weakref__"]),
    ("functions", []),
    ("functions_named", []),
    ("methods", []),
    ("class_methods", []),
    ("called", []),
    ("own_callable", []),
    ("props", []),
    ("by_dir", []),
]
