"""Metaclasses that choose the abstract methods of a class."""

import inspect
from abc import ABC, ABCMeta, abstractmethod
from typing import Generic, TypeVar

T = TypeVar("T")


def made_from(other):
    """The method may be left out when `other` is there."""

    def mark(f):
        f.made_from = other
        return f

    return mark


class Pairs(ABCMeta):
    def __new__(mcs, name, bases, body):
        made = super().__new__(mcs, name, bases, body)
        left = set(made.__abstractmethods__)
        for method in sorted(left):
            other = getattr(getattr(made, method), "made_from", None)
            if other and other not in left:
                setattr(made, method, mcs.through(method, other))
                left.discard(method)
        made.__abstractmethods__ = frozenset(left)
        return made

    @staticmethod
    def through(method, other):
        def run(self):
            return method, getattr(self, other)()

        run.__name__ = method
        return run


class Area(metaclass=Pairs):
    """An area."""

    unit = "m"

    @made_from("size")
    @abstractmethod
    def width(self): ...

    @made_from("width")
    @abstractmethod
    def size(self): ...

    @property
    def label(self):
        return type(self).__name__ + self.unit


class Wide(Area):
    def width(self):
        return 5


class Sized(Area):
    def __init__(self, n):
        self.n = n

    def size(self):
        return self.n


class Neither(Area):
    unit = "cm"


class More(Wide):
    @abstractmethod
    def colour(self): ...


class Red(More):
    def colour(self):
        return "red"


class Holder(ABC, Generic[T]):
    kind: str = "h"

    def __init__(self, items):
        self.items = items

    @abstractmethod
    def first(self) -> T: ...

    @property
    @abstractmethod
    def last(self) -> T: ...

    @classmethod
    @abstractmethod
    def empty(cls): ...

    def __len__(self):
        return len(self.items)


class Ints(Holder[int]):
    last = 0

    def first(self):
        return self.items[0]

    @classmethod
    def empty(cls):
        return cls([])


class Plain:
    def f(self): ...


ALL = {c.__name__: c for c in (Area, Wide, Sized, Neither, More, Red, Holder, Ints)}


def call(name, method):
    return getattr(ALL[name](), method)()


def sized(n):
    return Sized(n).width(), Sized(n).size(), Sized.width.__name__


def label(name):
    return ALL[name]().label


def left(name):
    return sorted(ALL[name].__abstractmethods__), inspect.isabstract(ALL[name])


def makes(name):
    try:
        ALL[name]()
    except TypeError as e:
        return str(e)
    return "made"


def ints(items):
    i = Ints(items)
    return i.first(), i.last, len(i), len(Ints.empty()), i.kind


def marked():
    return [getattr(getattr(Holder, n), "__isabstractmethod__", False) for n in ("first", "last", "empty", "__len__", "kind")]


def plain():
    try:
        return Plain.__abstractmethods__
    except AttributeError as e:
        return str(e), hasattr(Plain, "__abstractmethods__"), hasattr(Ints, "__abstractmethods__")


def listed():
    return "__abstractmethods__" in dir(Ints), "__abstractmethods__" in dir(Ints([1])), "__abstractmethods__" in dir(Plain)


def set_later():
    was = Plain.__dict__.get("__abstractmethods__")
    Neither.__abstractmethods__ = Neither.__abstractmethods__ | {"zz"}
    now = sorted(Neither.__abstractmethods__)
    Neither.__abstractmethods__ = frozenset({"width", "size"})
    return was, now, sorted(Area.__abstractmethods__)


CASES = [
    ("call", ['Wide', 'size']),
    ("call", ['Wide', 'width']),
    ("call", ['Red', 'size']),
    ("call", ['Red', 'colour']),
    ("sized", [3]),
    ("label", ['Wide']),
    ("label", ['Red']),
    ("left", ['Area']),
    ("left", ['Wide']),
    ("left", ['Neither']),
    ("left", ['More']),
    ("left", ['Red']),
    ("left", ['Holder']),
    ("left", ['Ints']),
    ("makes", ['Area']),
    ("makes", ['Neither']),
    ("makes", ['More']),
    ("makes", ['Holder']),
    ("makes", ['Red']),
    ("ints", [[4, 5]]),
    ("marked", []),
    ("plain", []),
    ("listed", []),
    ("set_later", []),
]
