"""Methods with several decorators, `@classmethod` above others."""

import contextlib
import functools


def twice(fn):
    @functools.wraps(fn)
    def run(*args, **kwargs):
        return [fn(*args, **kwargs), fn(*args, **kwargs)]

    return run


def plain(fn):
    def run(*args):
        return len(args), fn(*args)

    return run


class A:
    tag = "A"

    def __init__(self, n):
        self.n = n

    @classmethod
    @twice
    def make(cls, x):
        return cls.tag, x

    @staticmethod
    @twice
    def free(x):
        return x + 1

    @staticmethod
    @plain
    def count(x):
        return x

    @classmethod
    @plain
    def kind(cls):
        return cls.__name__

    @property
    @plain
    def size(self):
        return self.n

    @contextlib.contextmanager
    def own(self, x):
        yield self.n + x

    @classmethod
    @contextlib.contextmanager
    def of(cls, x):
        yield cls.tag + x

    @property
    @contextlib.contextmanager
    def lock(self):
        self.n += 1
        yield self.n
        self.n += 10


class B(A):
    tag = "B"


def a1(x):
    return A.make(x), A(1).make(x), B.make(x), B(1).make(x)


def a2(x):
    return A.free(x), A(1).free(x), B.free(x), A.count(x), A(1).count(x)


def a3(x):
    return A.kind(), A(1).kind(), B(2).kind(), A(x).size


def a4(x):
    f = A(1).make
    g = B.make
    h = A(1).free
    return f(x), g(x), h(x), list(map(B(1).kind, []))


def a5(x):
    a = B(x)
    with a.of("q") as p, A.of("r") as q, B.of("s") as r, a.own(3) as s:
        pass
    with a.lock as t:
        u = a.n
    return p, q, r, s, t, u, a.n


def a6(x):
    m = B.of("k")
    with m as v:
        pass
    n = B(2).of("l")
    with n as w:
        return v, w


CASES = [
    ("a1", [1]),
    ("a2", [1]),
    ("a3", [5]),
    ("a4", [5]),
    ("a5", [5]),
    ("a6", [1]),
]
