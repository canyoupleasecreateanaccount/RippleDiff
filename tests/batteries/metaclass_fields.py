"""Metaclasses that take names out of the class body or give new ones."""

import functools


class FieldsMeta(type):
    def __new__(mcs, name, bases, attrs):
        found = {k: v for k, v in attrs.items() if isinstance(v, int) and not k.startswith("_")}
        for k in found:
            del attrs[k]
        made = super().__new__(mcs, name, bases, attrs)
        made._fields = {}
        for base in reversed(made.__mro__):
            made._fields.update(getattr(base, "_own", {}))
        made._own = found
        made._fields.update(found)
        return made


class Base(metaclass=FieldsMeta):
    low = 1
    title = "base"

    def names(self):
        return sorted(self._fields)


class Child(Base):
    high = 2
    title = "child"


class Again(Base):
    low = "text"


def mark(f):
    f._rule = "r"
    return f


class RuleMeta(type):
    def __new__(mcs, name, bases, attrs):
        rules = [k for k, v in attrs.items() if hasattr(v, "_rule")]
        made = super().__new__(mcs, name, bases, attrs)
        made.rules = rules
        return made


class Rules(metaclass=RuleMeta):
    @mark
    def a(self):
        return 1

    @functools.lru_cache
    def b(self):
        return 2

    def c(self):
        return 3


class CellMeta(type):
    def __new__(mcs, name, bases, attrs):
        kinds = {k: type(v).__name__ for k, v in attrs.items() if k == "__classcell__"}
        made = super().__new__(mcs, name, bases, attrs)
        made.kinds = kinds
        made.line = [c.__name__ for c in type.mro(made)]
        return made


class Cell(metaclass=CellMeta):
    def __init__(self):
        super().__init__()
        self.x = 1


def w1():
    return Child().names(), Base().names()


def w2():
    return hasattr(Child, "high"), hasattr(Child, "low"), hasattr(Child, "title")


def w3():
    return Child.high


def w4():
    return Child().low


def w5():
    return Again.low, Again().low, sorted(Again._fields)


def w6():
    return Rules.rules


def w7():
    return Cell.kinds, Cell.line, Cell().x


def w8():
    return getattr(Child(), "high", "none"), getattr(Child, "low", "none")


CASES = [
    ("w1", []),
    ("w2", []),
    ("w3", []),
    ("w4", []),
    ("w5", []),
    ("w6", []),
    ("w7", []),
    ("w8", []),
]
