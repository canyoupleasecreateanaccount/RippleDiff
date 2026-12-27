"""functools.singledispatch and singledispatchmethod."""

import collections.abc
import functools
import numbers
from functools import singledispatch, singledispatchmethod


@functools.singledispatch
def size(x, *more):
    raise NotImplementedError(f"no size of {type(x).__name__}")


@size.register(str)
def _size_text(x, *more):
    return "text", len(x), more


@size.register
def _(x: int | float, *more):
    return "number", x


@size.register
def _(x: "collections.abc.Mapping", *more):
    return "map", len(x)


@size.register(collections.abc.Sequence)
def _(x, *more):
    return "seq", len(x)


@size.register(type(None))
def _(x, *more):
    return "none", more


size.register(numbers.Number, lambda x: ("any number", x))


class Base:
    pass


class Mixin:
    pass


class Child(Base, Mixin):
    pass


@size.register
def _(x: Base):
    return "base"


@size.register
def _(x: Mixin):
    return "mixin"


def a1(x):
    return (
        size(x),
        size("ab", 1),
        size(None, 2),
        size([1, 2]),
        size({"a": 1}),
        size((1,)),
        size(2.5),
        size(True),
    )


def a2(x):
    return size(Child()), size(Base()), size(Mixin())


def a3(x):
    return size({x})


def a4(x):
    return size()


def a5(x):
    return (
        [size.dispatch(t)("abc")[0] for t in (str, int)],
        len(size.registry),
        size.registry[str] is _size_text,
        size.__name__,
        size.__wrapped__ is size,
    )


def base(x):
    return "base", x


show = singledispatch(base)


@show.register(int)
def _show_int(x):
    return "int", x


show.register(str)(lambda x: ("lambda", x))


def convert(x):
    return "none", x


convert = singledispatch(convert)
convert.register(list, lambda x: [convert(i) for i in x])


def b1(x):
    return show(x), show("s"), show(None), base(x)


def b2(x):
    return convert([1, [2]]), convert(x)


class Fmt:
    def __init__(self, n):
        self.n = n

    @singledispatchmethod
    def put(self, x, *, w=0):
        return "any", self.n, x, w

    @put.register
    def _(self, x: int, *, w=0):
        return "int", self.n + x, w

    @put.register(str)
    @put.register(bytes)
    def _text(self, x, *, w=0):
        return "text", self.n, len(x), w


class Sub(Fmt):
    pass


def c1(x):
    f = Fmt(10)
    return f.put(x), f.put(None), f.put("ab", w=3), Sub(1).put(b"abc"), f._text("a")


def c2(x):
    return Fmt(1).put()


def d1(x):
    @singledispatch
    def inner(v):
        return "other"

    @inner.register(int)
    def _(v):
        return "int", v

    return inner(x), inner("a")


CASES = [
    ("a1", [3]),
    ("a2", [3]),
    ("a3", [3]),
    ("a4", [3]),
    ("a5", [3]),
    ("b1", [3]),
    ("b2", [3]),
    ("c1", [3]),
    ("c2", [3]),
    ("d1", [3]),
]
