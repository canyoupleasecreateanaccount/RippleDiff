"""`show = traced(show)`, a second `def show`, `show = lambda ...`."""

import functools


def twice(fn):
    def run(*args):
        return [fn(*args), fn(*args)]

    return run


def f(x):
    return x


f = twice(f)


def g(x):
    return x + 1


g = functools.lru_cache(maxsize=None)(g)


def h(x):
    return x + 1


hh = twice(h)


class A:
    def m(self, x):
        return x

    m = twice(m)

    def n(self):
        return 1

    n = property(n)

    def s(x):
        return x

    s = staticmethod(s)

    def c(cls):
        return cls.__name__

    c = classmethod(c)


def k(x):
    return x


old_k = k


def k(x):
    return old_k(x) + 10


def i(x):
    return 1


i = lambda x: x * 100


def j(x):
    return 1


if True:

    def j(x):
        return 2


def l(x):
    return 5


l = 7


def a1(x):
    return f(x)


def a2(x):
    return g(x), hh(x), h(x)


def a3(x):
    return A().m(x), A().n, A.s(3), A().s(4), A.c(), A().c()


def a4(x):
    return k(x), old_k(x)


def a5(x):
    return i(x), j(x), l


def counted(fn):
    calls = []

    def run(*args):
        calls.append(args)
        return len(calls), fn(*args)

    return run


@counted
def m1(x):
    return x


def m2(x):
    return x


m2 = counted(m2)


def early(x):
    return "first", x


table = {"early": early}
kept = twice(early)


def early(x):
    return "second", x


late = [early]


def b1(x):
    return m1(x), m1(x + 1), m2(x), m2(x)


def b2(x):
    return table["early"](x), kept(x), late[0](x), early(x)


CASES = [
    ("a1", [3]),
    ("a2", [3]),
    ("a3", [3]),
    ("a4", [3]),
    ("a5", [3]),
    ("b1", [3]),
    ("b2", [3]),
]
