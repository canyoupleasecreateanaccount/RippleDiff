"""Class bodies whose statements and decorators fill containers."""

import collections
import functools


def reg(table, key):
    def deco(fn):
        table[key] = fn
        return fn

    return deco


def counted(log):
    def deco(fn):
        log.append(fn.__name__)

        @functools.wraps(fn)
        def wrapper(self, *a):
            return len(log), fn(self, *a)

        return wrapper

    return deco


class Dispatcher:
    def __init__(self):
        self.table = {}

    def register(self, key):
        def deco(fn):
            self.table[key] = fn
            return fn

        return deco

    def run(self, obj, key, *a):
        return self.table[key](obj, *a)


class Commands:
    _handlers = {}
    order = []

    @reg(_handlers, "a")
    def do_a(self, x):
        return "a", x

    @reg(_handlers, "b")
    @counted(order)
    def do_b(self, x):
        return "b", x

    @counted(order)
    def do_c(self, x):
        return "c", x

    def run(self, key, x):
        return self._handlers[key](self, x)


class Tool:
    _d = Dispatcher()

    @_d.register("one")
    def one(self, x):
        return x + 1

    @_d.register("two")
    def two(self, x):
        return x + 2

    def run(self, key, x):
        return self._d.run(self, key, x)


class Tables:
    names = ["x", "y"]
    first = names.pop(0)
    index = collections.OrderedDict()
    index["a"] = 1
    index["b"] = 2
    copy = dict(index)
    index.update(c=3)
    late = list(index)
    width = height = 0
    width += 5
    if width > height:
        names.append(first)
    seen = set()
    for n in ("p", "q", "p"):
        if n in seen:
            continue
        seen.add(n)
    total = sum(index.values())


class Sub(Tables):
    names = Tables.names + ["sub"]
    names.sort(reverse=True)


def a1(key, x):
    c = Commands()
    return c.run(key, x), sorted(c._handlers), c.order


def a2(x):
    c = Commands()
    return c.do_a(x), c.do_b(x), c.do_c(x), c.do_b.__name__


def b1(key, x):
    return Tool().run(key, x), Tool().one(x)


def c1(x):
    t = Tables
    return (
        t.names,
        t.first,
        list(t.index),
        t.copy,
        t.late,
        t.width,
        t.height,
        sorted(t.seen),
        t.total,
    )


def c2(x):
    return Sub.names, Tables.names, Sub.first, Sub().width


CASES = [
    ("a1", ["a", 1]),
    ("a1", ["b", 1]),
    ("a1", ["z", 1]),
    ("a2", [2]),
    ("b1", ["one", 1]),
    ("b1", ["two", 1]),
    ("c1", [1]),
    ("c2", [1]),
]
