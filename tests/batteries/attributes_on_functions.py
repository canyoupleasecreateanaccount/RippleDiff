"""Attributes set on functions, by decorators and by the module."""

import functools
import sys


def count(x):
    count.calls += 1
    return x + count.calls


count.calls = 0


def memo(n):
    if n in memo.cache:
        return memo.cache[n]
    memo.cache[n] = n * 2
    return memo.cache[n]


memo.cache = {}


def mark(**kw):
    def deco(f):
        for k, v in kw.items():
            setattr(f, k, v)
        return f

    return deco


@mark(short=True, help="text")
def cmd():
    return 1


def lazy():
    if not hasattr(lazy, "value"):
        lazy.value = 7
    lazy.value += 1
    return lazy.value


def plain():
    return 0


def f1():
    return count(1), count(1), count.calls


def f2():
    return memo(3), memo(3), memo.cache


def f3():
    return cmd.short, cmd.help, cmd(), getattr(cmd, "nope", 5)


def f4():
    return lazy(), lazy(), lazy.value


def f5():
    try:
        plain.nope
    except AttributeError as e:
        return str(e)


def f6():
    me = sys.modules[__name__]
    return getattr(plain, "calls", None), hasattr(plain, "calls"), plain.__name__


def f7():
    plain.calls = 1
    plain.calls += 2
    g = plain
    return g.calls, plain.__dict__, vars(plain)


def f8():
    try:
        plain.nope += 1
    except AttributeError as e:
        return str(e)


def f9():
    def inner():
        inner.n += 1
        return inner.n

    inner.n = 0
    inner()
    return inner(), inner.n


class K:
    def act(self):
        return self.act.label, getattr(self.act, "other", 0)

    act.label = "A"


def f10():
    return K().act(), K.act.label


def f11():
    return sorted(vars(cmd)), K.act.__dict__


def f12():
    def deco(f):
        def new(*a):
            new.count += 1
            return f(*a)

        new.count = 0
        return new

    g = deco(plain)
    g(), g()
    return g.count, sorted(g.__dict__)


CASES = [
    ("f1", []),
    ("f2", []),
    ("f3", []),
    ("f4", []),
    ("f5", []),
    ("f6", []),
    ("f7", []),
    ("f8", []),
    ("f9", []),
    ("f10", []),
    ("f11", []),
    ("f12", []),
]
