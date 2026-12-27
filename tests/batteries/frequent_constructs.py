"""`locals()`, `dir()`, unbound methods, big integers and other constructs pilot repositories use."""

import collections
import contextlib
import functools
import operator
import os
from functools import singledispatch

BIG = 635746069563818933303724671059320780600564128702


def c1(n):
    out = []
    for x in [1], "ab", (1,), {"a": 1}, {3}:
        out.append(x.__class__(x))
        out.append(x.__class__())
    return out, (1).__class__("4"), "a".__class__(5), (1, 2).__class__([3])


def c2(n):
    d = collections.deque([1, 2, 3], maxlen=n)
    e = collections.deque("ab")
    pop = e.popleft
    x = pop()
    push = d.append
    push(9)
    return d.maxlen, e.maxlen, x, list(e), list(d), d[0], d[-1], len(d)


def c3(n):
    d = collections.deque([1, 2, 3])
    try:
        return d[n]
    except IndexError as e:
        return str(e)


def c4(n):
    d = collections.deque([5, 6, 7])
    d[1] = 0
    d.rotate(n)
    d.extendleft("xy")
    d.insert(1, "i")
    r = list(d), d.index(7), d.count(0), list(reversed(d))
    d.remove(7)
    del d[0]
    d.reverse()
    return r, list(d), d == collections.deque(list(d)), d.copy() == d, repr(d), 5 in d


class Box:
    log = []

    @classmethod
    @contextlib.contextmanager
    def held(cls, name):
        cls.log.append(name)
        try:
            yield len(cls.log)
        finally:
            cls.log.append("-" + name)

    @contextlib.contextmanager
    def mine(self, x):
        yield (self.log[-1], x)

    @staticmethod
    @contextlib.contextmanager
    def free(x):
        yield x + 1


def c5(x):
    Box.log = []
    with Box.held("a") as n, Box().held("b") as m:
        z = n, m
    with Box().mine(x) as g, Box.free(3) as h:
        pass
    return z, g, h, Box.log


@singledispatch
def show(x):
    return "any", x


@show.register
def _(x: int):
    return "int", x


@show.register(str)
@show.register(bytes)
def _text(x):
    return "text", x


@show.register(list)
def show_list(x):
    return "list", [show(i) for i in x]


class Animal:
    pass


class Dog(Animal):
    pass


@show.register
def _(x: Animal):
    return "animal", type(x).__name__


show.register(float, lambda x: ("float", x))


def c6(n):
    return (
        show(None),
        show(n),
        show("s"),
        show(b"b"),
        show([1, "a", None]),
        show(Dog()),
        show(1.5),
        show(True),
        show(show_list)[0],
    )


def c7(n):
    return (
        show.dispatch(int)(3),
        show.dispatch(Dog)(Animal()),
        sorted(t.__name__ for t in show.registry),
        show.dispatch(dict) is show.registry[object],
    )


def c8(n):
    return n == BIG, n != BIG, n < BIG, BIG > 5, n in (BIG, 3), BIG == BIG


def c9(n):
    if __debug__:
        return n
    return 0


def d1(a, b=2, *args, k=1, **kw):
    c = 3
    loc = locals()
    d = 4
    return (
        loc == {"a": a, "b": b, "args": args, "k": k, "kw": kw, "c": 3},
        sorted(loc),
        list(loc),
    )


def d2(a, b=2):
    kws = {k: v for k, v in locals().items() if k != "a"}
    x = locals().copy()
    return kws, x["kws"] is kws, "x" in locals()


def d3(a):
    if a:
        z = 1
    return "z" in locals(), locals().get("z", "none")


def d4(a):
    def inner(q):
        return a, sorted(locals())

    return inner(5), "{a}-{b}".format(**dict(locals(), b=2))


def d6(x):
    f = functools.partial(int, base=2)
    return (
        f.func is int,
        f.args,
        f.keywords,
        functools.partial(f, "11")(),
        functools.partial(f, "11").args,
    )


def d7(s):
    return (
        s.title(),
        s.casefold(),
        str.casefold("ẞA"),
        str.title("they're bill's 3rd"),
        list(map(str.casefold, ["A", "B"])),
    )


def d8(x):
    a = {"x": 1}
    dict.update(a, y=2)
    dict.update(a, {"z": 3}, x=5)
    dict.update(a, [("w", 0)])
    list.append(b := [], 4)
    list.extend(b, (1, 2))
    set.add(c := set(), 3)
    dict.setdefault(a, "q", 1)
    dict.pop(a, "x")
    return a, b, c, list.index(b, 1), dict.get(a, "nope", 7), dict.items(a) == a.items()


def e2(x):
    return (
        int.from_bytes(b"\x01\x02", "big"),
        int.from_bytes(b"\xff", "big", signed=True),
        int.from_bytes([1, 2], "little"),
        (258).to_bytes(2, "little"),
        int.from_bytes(b"", "big"),
    )


def e3(x):
    return [
        (1.5).hex(),
        (0.1).hex(),
        float.fromhex("0x1.8p1"),
        (0.0).hex(),
        (-2.0).hex(),
        (5e-324).hex(),
    ]


def e4(x):
    class Local:
        """doc"""

        a: int = 1
        b = [1]

        def __init__(self, v):
            self.v = v

        def get(self):
            return self.v + x

        @property
        def two(self):
            return 2 * self.v

        @staticmethod
        def s(z):
            return z

        @classmethod
        def make(cls):
            return cls(7)

    class Sub(Local):
        def get(self):
            return super().get() + 1

    return (
        Local(3).get(),
        Sub(3).get(),
        Sub.make().two,
        Local.s(1),
        Sub.b,
        isinstance(Sub(1), Local),
        Sub.__name__,
    )


def e5(x):
    return (
        int | None,
        str | int,
        (int | None) == (None | int),
        isinstance(x, int | str),
        {1, 2} | {3},
        {"a": 1} | {"b": 2},
        True | False,
        5 | 2,
    )


CASES = [
    ("c1", [1]),
    ("c2", [2]),
    ("c2", [None]),
    ("c3", [1]),
    ("c3", [7]),
    ("c4", [1]),
    ("c5", [4]),
    ("c6", [4]),
    ("c7", [4]),
    ("c8", [4]),
    ("c9", [4]),
    ("d1", [4]),
    ("d2", [4]),
    ("d3", [0]),
    ("d3", [1]),
    ("d4", [1]),
    ("d6", [1]),
    ("d7", ["hello wOrld"]),
    ("d8", [1]),
    ("e2", [1]),
    ("e3", [1]),
    ("e4", [1]),
    ("e5", [1]),
]
