"""Classes over UserDict, UserList, Mapping and Sequence."""

import abc
import asyncio
import builtins
import collections
import copy
import datetime
import functools
import inspect
import io
import itertools
import json
import operator
import os
import sys
from collections import UserDict, UserList, UserString
from collections.abc import (
    Mapping,
    MutableMapping,
    MutableSequence,
    Sequence,
    Set,
    MutableSet,
    Iterator,
)
from dataclasses import dataclass, field


class Settings(UserDict):
    def __init__(self, *args, **kwargs):
        super().__init__(*args, **kwargs)

    def __setitem__(self, key, value):
        super().__setitem__(key.lower(), value)

    def __missing__(self, key):
        if key.startswith("x"):
            return "missing " + key
        raise KeyError(key)


SETTINGS = Settings({"A": 1, "b": 2})


def user_dict(k):
    s = Settings({"A": 1})
    s[k] = 5
    s.update({"Q": 7})
    return (
        s["a"],
        s.get(k.lower()),
        k in s,
        len(s),
        sorted(s),
        dict(s),
        s.data,
        s == {"a": 1},
        bool(s),
    )


def user_dict_missing(k):
    return SETTINGS[k]


def user_dict_pop(k):
    s = Settings(a=1, b=2)
    v = s.pop(k, None)
    s.setdefault("z", []).append(v)
    return v, list(s.items()), list(s.values()), list(s.keys())


def user_dict_global(k):
    return SETTINGS.get(k, "no"), [x for x in SETTINGS]


def user_dict_copy(k):
    a = Settings(a=1)
    b = a.copy()
    b[k] = 2
    del b["a"]
    return (
        a.data,
        b.data,
        type(b).__name__,
        isinstance(b, dict),
        isinstance(b, UserDict),
        isinstance(b, MutableMapping),
    )


class Low(MutableMapping):
    def __init__(self, data=None, **kwargs):
        self._store = {}
        self.update(data or {}, **kwargs)

    def __setitem__(self, key, value):
        self._store[key.lower()] = (key, value)

    def __getitem__(self, key):
        return self._store[key.lower()][1]

    def __delitem__(self, key):
        del self._store[key.lower()]

    def __iter__(self):
        return (cased for cased, _ in self._store.values())

    def __len__(self):
        return len(self._store)

    def __repr__(self):
        return str(dict(self.items()))


def low_get(k):
    x = Low({"Accept": 1, "Host": 2})
    return x.get(k), x.get(k, 9), k in x, x == {"Accept": 1, "Host": 2}, len(x), list(x)


def low_pop(k):
    x = Low({"Accept": 1, "Host": 2})
    r = x.pop(k, "none")
    x.setdefault("New", 4)
    return r, repr(x), list(x.keys()), list(x.values()), list(x.items())


def low_pop_error(k):
    x = Low(Accept=1)
    return x.pop(k)


def low_popitem(n):
    x = Low({"Accept": 1, "Host": 2})
    a = x.popitem()
    if n:
        x.clear()
    return a, dict(x), {**x}


class Frozen(Mapping):
    def __init__(self, d):
        self.d = d

    def __getitem__(self, k):
        return self.d[k]

    def __iter__(self):
        return iter(self.d)

    def __len__(self):
        return len(self.d)


def frozen_map(k):
    f = Frozen({"a": 1, "b": 2})
    return (
        f.get(k),
        k in f,
        dict(f),
        list(f.items()),
        f == Frozen({"a": 1, "b": 2}),
        f != {"a": 1},
    )


class Rows(Sequence):
    def __init__(self, *xs):
        self.xs = list(xs)

    def __getitem__(self, i):
        return self.xs[i]

    def __len__(self):
        return len(self.xs)


def rows(i):
    r = Rows(3, 1, 2, 1)
    return i in r, r.count(i), list(r), list(reversed(r)), sum(r), r.index(1), max(r)


def rows_index(i):
    return Rows(1, 2).index(i)


class Bag(MutableSequence):
    def __init__(self):
        self.xs = []

    def __getitem__(self, i):
        return self.xs[i]

    def __setitem__(self, i, v):
        self.xs[i] = v

    def __delitem__(self, i):
        del self.xs[i]

    def __len__(self):
        return len(self.xs)

    def insert(self, i, v):
        self.xs.insert(i, v * 2)


def bag(i):
    b = Bag()
    b.append(i)
    b.extend([1, 2])
    b += [3]
    b.reverse()
    x = b.pop()
    b.remove(4)
    return x, b.xs


class Names(UserList):
    def add(self, x):
        self.append(x)
        return self


def names(i):
    n = Names([1, 2])
    n.add(i)
    n.extend([5])
    return (
        n.data,
        len(n),
        list(n),
        n[0],
        i in n,
        n == [1, 2, i, 5],
        n[1:].data,
        (n + [3]).data,
    )


class Tags(MutableSet):
    def __init__(self, xs=()):
        self.xs = list(dict.fromkeys(xs))

    def __contains__(self, x):
        return x in self.xs

    def __iter__(self):
        return iter(self.xs)

    def __len__(self):
        return len(self.xs)

    def add(self, x):
        if x not in self.xs:
            self.xs.append(x)

    def discard(self, x):
        if x in self.xs:
            self.xs.remove(x)


def tags(i):
    t = Tags([1, 2, 3])
    t.add(i)
    t.remove(2)
    u = t | Tags([9])
    n = t & Tags([1, i])
    d = t - Tags([1])
    t |= Tags([7])
    return (
        list(t),
        list(u),
        list(n),
        list(d),
        t <= u,
        n == Tags([1, i]),
        t.isdisjoint([100]),
    )


def tags_remove(i):
    t = Tags([1])
    t.remove(i)
    return list(t)


class Count(Iterator):
    def __init__(self, n):
        self.n = n

    def __next__(self):
        if self.n <= 0:
            raise StopIteration
        self.n -= 1
        return self.n


def count(n):
    return list(Count(n)), iter(Count(n)) is not None


CASES = [
    ("user_dict", ["K"]),
    ("user_dict", ["a"]),
    ("user_dict_missing", ["a"]),
    ("user_dict_missing", ["xq"]),
    ("user_dict_missing", ["q"]),
    ("user_dict_pop", ["a"]),
    ("user_dict_pop", ["c"]),
    ("user_dict_global", ["a"]),
    ("user_dict_global", ["n"]),
    ("user_dict_copy", ["K"]),
    ("low_get", ["accept"]),
    ("low_get", ["x"]),
    ("low_pop", ["HOST"]),
    ("low_pop", ["q"]),
    ("low_pop_error", ["accept"]),
    ("low_pop_error", ["q"]),
    ("low_popitem", [0]),
    ("low_popitem", [1]),
    ("frozen_map", ["a"]),
    ("frozen_map", ["z"]),
    ("rows", [1]),
    ("rows", [7]),
    ("rows_index", [2]),
    ("rows_index", [5]),
    ("bag", [4]),
    ("bag", [2]),
    ("names", [3]),
    ("tags", [4]),
    ("tags", [2]),
    ("tags_remove", [1]),
    ("tags_remove", [3]),
    ("count", [3]),
]
