"""functools.wraps and update_wrapper copy the name and attributes."""
import functools


def target(x):
    return x + 1


def w1(x):
    def deco(f):
        @functools.wraps(f)
        def inner(*a):
            return f(*a) * 2
        return inner
    def local(y):
        return y * 5
    local.flag = "on"
    g = deco(local)
    return g.__name__, g(x), g.__wrapped__(x), g.flag


def w2(x):
    def inner(*a):
        return target(*a) - 1
    g = functools.update_wrapper(inner, target)
    return g is inner, g.__name__, g.__qualname__, g(x)


def w3(x):
    def deco(f):
        @functools.wraps(f)
        def inner(*a):
            return f(*a)
        inner.calls = 0
        return inner
    @deco
    def named(y):
        return y * 3
    return named.__name__, named(x), named.calls


CASES = [("w1", [2]), ("w2", [3]), ("w3", [4])]
