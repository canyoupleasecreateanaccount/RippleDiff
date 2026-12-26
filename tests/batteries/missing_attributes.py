"""Texts of AttributeError for attributes builtin types lack."""

import collections
import datetime
import decimal
import functools


def attr(v):
    try:
        return v.nope
    except AttributeError as e:
        return str(e)


def dunder(v):
    try:
        return v.__nope__
    except AttributeError as e:
        return str(e)


def t1():
    return [attr(v) for v in (1, 1.5, "a", b"a", None, True, [1], (1,), {}, {1}, frozenset(), range(3))]


def t2():
    return [dunder(v) for v in (1, 1.5, "a", b"a", None, True, [1], (1,), {}, {1}, frozenset(), range(3))]


def t3():
    return attr(collections.defaultdict(list)), dunder(collections.defaultdict(list))


def t4():
    return attr(collections.OrderedDict()), dunder(collections.Counter())


def t5():
    return attr(collections.deque()), dunder(collections.deque())


def t6():
    return attr(bytearray(b"a")), attr({}.items()), attr({}.keys()), attr({}.values())


def t7():
    return attr(zip([1])), attr(enumerate([1])), attr(map(str, [1]))


def t8():
    return attr(datetime.date(2020, 1, 1)), attr(datetime.timedelta(1)), attr(datetime.datetime(2020, 1, 1))


def t9():
    return attr(decimal.Decimal(1)), attr(slice(1)), attr(Ellipsis), attr(NotImplemented)


def t10():
    return attr(x for x in "a"), attr(property(len)), attr(staticmethod(len))




def t12():
    return attr(print), attr(len), attr("".join), attr(attr)


CASES = [
    ("t1", []),
    ("t2", []),
    ("t3", []),
    ("t4", []),
    ("t5", []),
    ("t6", []),
    ("t7", []),
    ("t8", []),
    ("t9", []),
    ("t10", []),
    ("t12", []),
]
