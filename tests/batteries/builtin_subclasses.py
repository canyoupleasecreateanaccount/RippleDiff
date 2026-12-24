"""issubclass and isinstance between classes of the standard library."""

import collections.abc
import numbers
from collections import OrderedDict, defaultdict, deque


def a1(x):
    return [
        issubclass(a, b)
        for a in (int, float, bool, str)
        for b in (
            numbers.Number,
            numbers.Integral,
            numbers.Real,
            numbers.Complex,
            object,
            int,
        )
    ]


def a2(x):
    return [
        issubclass(a, b)
        for a in (numbers.Number, numbers.Integral, numbers.Real)
        for b in (numbers.Number, numbers.Integral, int, float, object)
    ]


def a3(x):
    A = (
        collections.abc.Mapping,
        collections.abc.Sequence,
        collections.abc.Iterable,
        collections.abc.Sized,
        collections.abc.Hashable,
        collections.abc.Callable,
        collections.abc.MutableMapping,
    )
    return [issubclass(a, b) for a in A for b in A]


def a4(x):
    A = (
        collections.abc.Mapping,
        collections.abc.Sequence,
        collections.abc.Iterable,
        collections.abc.Set,
        collections.abc.MutableSequence,
    )
    return [
        issubclass(a, b)
        for a in (
            dict,
            list,
            tuple,
            str,
            set,
            bytes,
            range,
            deque,
            OrderedDict,
            defaultdict,
            int,
        )
        for b in A
    ]


def a5(x):
    A = (collections.abc.Mapping, collections.abc.Iterable)
    return [
        issubclass(a, b) for a in A for b in (dict, str, numbers.Number, list, object)
    ]


def a6(x):
    return [
        issubclass(type(None), b)
        for b in (int, object, collections.abc.Hashable, collections.abc.Iterable)
    ]


CASES = [
    ("a1", [3]),
    ("a2", [3]),
    ("a3", [3]),
    ("a4", [3]),
    ("a5", [3]),
    ("a6", [3]),
]
