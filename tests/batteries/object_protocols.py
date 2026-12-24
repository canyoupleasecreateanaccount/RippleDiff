"""Protocols of objects: the sequence protocol, mappings given to dict() and
**, reversed(), isinstance against abstract classes, bit operators."""

import collections
import collections.abc
import numbers
import operator
from collections import OrderedDict
from collections.abc import (
    Callable,
    Hashable,
    Iterable,
    Iterator,
    Mapping,
    Sequence,
    Sized,
)
from dataclasses import dataclass


class Conf:
    def __init__(self, **kw):
        self.kw = kw

    def keys(self):
        return self.kw.keys()

    def __getitem__(self, k):
        return self.kw[k]


class Rows:
    def __init__(self, n):
        self.n = n

    def __getitem__(self, i):
        if i >= self.n:
            raise IndexError(i)
        return i * i

    def __len__(self):
        return self.n


class Back:
    def __reversed__(self):
        return iter([3, 2, 1])


class Bits:
    def __init__(self, v):
        self.v = v

    def __or__(self, o):
        return Bits(self.v | (o.v if isinstance(o, Bits) else o))

    def __ror__(self, o):
        return Bits(o | self.v)

    def __and__(self, o):
        if not isinstance(o, Bits):
            return NotImplemented
        return Bits(self.v & o.v)

    def __lshift__(self, n):
        return Bits(self.v << n)

    def __matmul__(self, o):
        return self.v * 100 + o

    def __invert__(self):
        return Bits(~self.v)


@dataclass
class Point:
    x: int = 0


@dataclass(frozen=True)
class Fixed:
    x: int = 0


class Eq:
    def __eq__(self, o):
        return True


class EqSub(Eq):
    pass


class EqHash(Eq):
    def __hash__(self):
        return 1


class NoHash:
    __hash__ = None


class It:
    def __init__(self):
        self.i = 0

    def __iter__(self):
        return self

    def __next__(self):
        self.i += 1
        if self.i > 3:
            raise StopIteration
        return self.i


class Call:
    def __call__(self):
        return 1


class Plain:
    pass


def merge(a):
    c = Conf(a=a, b=2)
    d = dict(c)
    d.update(Conf(z=a))
    e = {"q": 1, **c}
    e |= Conf(b=7)
    return d, e, dict(c, k=1)


def show(a, b=0, **kw):
    return a, b, kw


def spread(a):
    return show(**Conf(a=a, b=2)), show(**Conf(a=1, w=a))


def spread_bad(a):
    return {**Plain()}


def pairs(rows):
    d = {}
    d.update(rows)
    return d


def rows(n):
    r = Rows(n)
    return (
        list(r),
        [x for x in r],
        sum(r),
        4 in r,
        list(reversed(r)),
        tuple(zip(r, "ab")),
        max(r, default=None),
    )


def back(n):
    return list(reversed(Back())), list(reversed(Rows(n)))


def not_reversible(n):
    return reversed(Plain())


def bits(a, b):
    x, y = Bits(a), Bits(b)
    z = x | y
    z |= 8
    return (
        z.v,
        (x & y).v,
        (1 | x).v,
        (x << 2).v,
        x @ 5,
        (~x).v,
        operator.or_(x, y).v,
        operator.and_(x, y).v,
    )


def bits_error(a):
    return Bits(a) & 1


def bits_error2(a):
    return Plain() | Bits(a)


def bits_error3(a):
    return a ^ Plain()


def mat_error(a):
    return a @ 2


def abstract(i):
    v = [
        Conf(),
        Rows(1),
        Back(),
        Bits(1),
        Point(),
        Fixed(),
        Eq(),
        EqSub(),
        EqHash(),
        NoHash(),
        It(),
        Call(),
        Plain(),
    ][i]
    return [
        isinstance(v, t)
        for t in (
            Hashable,
            Iterable,
            Iterator,
            Sized,
            Callable,
            Mapping,
            Sequence,
            collections.abc.Container,
            collections.abc.Collection,
            collections.abc.Reversible,
            collections.abc.Awaitable,
            collections.abc.MutableMapping,
            collections.abc.Set,
            numbers.Number,
            OrderedDict,
            collections.UserDict,
            collections.Counter,
        )
    ]


def sub(i):
    c = [Conf, Rows, Point, Eq, EqHash, It, Call][i]
    return [
        issubclass(c, t)
        for t in (Hashable, Iterable, Iterator, Sized, Callable, Mapping)
    ]


def has_dunder(i):
    c = [Conf, Rows, Point, Eq, EqHash, It, Call][i]
    return [
        hasattr(c, n)
        for n in (
            "__getitem__",
            "__missing__",
            "__iter__",
            "__call__",
            "__len__",
            "__name__",
            "__enter__",
            "__dataclass_fields__",
        )
    ]


def same_class(n):
    c = Conf(n=n)
    return (
        c.__class__(x=n).kw,
        type(c)(y=n).kw,
        c.__class__ is Conf,
        c.__class__.__name__,
    )


CASES = [
    ("merge", [1]),
    ("merge", ["x"]),
    ("spread", [1]),
    ("spread", [None]),
    ("spread_bad", [1]),
    ("pairs", [[(1, 2), [3, 4], "ab"]]),
    ("pairs", [{"a": 1}]),
    ("pairs", [[1]]),
    ("pairs", [[(1, 2, 3)]]),
    ("pairs", [5]),
    ("pairs", [[(1, 2), None]]),
    ("rows", [0]),
    ("rows", [3]),
    ("rows", [5]),
    ("back", [0]),
    ("back", [3]),
    ("not_reversible", [0]),
    ("bits", [1, 2]),
    ("bits", [7, 3]),
    ("bits_error", [1]),
    ("bits_error2", [1]),
    ("bits_error3", [1]),
    ("bits_error3", ["a"]),
    ("mat_error", [1]),
    ("mat_error", [[1]]),
    ("abstract", [0]),
    ("abstract", [1]),
    ("abstract", [2]),
    ("abstract", [3]),
    ("abstract", [4]),
    ("abstract", [5]),
    ("abstract", [6]),
    ("abstract", [7]),
    ("abstract", [8]),
    ("abstract", [9]),
    ("abstract", [10]),
    ("abstract", [11]),
    ("abstract", [12]),
    ("sub", [0]),
    ("sub", [1]),
    ("sub", [2]),
    ("sub", [3]),
    ("sub", [4]),
    ("sub", [5]),
    ("sub", [6]),
    ("has_dunder", [0]),
    ("has_dunder", [1]),
    ("has_dunder", [2]),
    ("has_dunder", [3]),
    ("has_dunder", [4]),
    ("has_dunder", [5]),
    ("has_dunder", [6]),
    ("same_class", [1]),
]
