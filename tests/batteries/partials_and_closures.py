"""Attributes of partials; closures and partials of one function told apart."""

import functools
import inspect


def p1(x):
    def f(a, b, c=3, *d, e, g=4, **h):
        return a

    return len(inspect.signature(functools.partial(f, 1)).parameters)


def p2(x):
    def f(a, b, c=3, *d, e, g=4, **h):
        return a

    return str(inspect.signature(f))


def p3(x):
    def f(a, b):
        return a

    f.n = 5
    p = functools.partial(f, 1)
    q = functools.partial(p, 2)
    return p.func is f, q.func is f, q.func.n, q(), hasattr(p, "n")




def p4(x):
    def f(a=1, b=2):
        return a, b

    p = functools.partial(f)
    q = functools.partial(p, x)
    return p(), p(5), q(), q(b=7), type(p).__name__, p.func is f, p.args, p.keywords, p == f, p is f, callable(p)


def p5(x):
    p = functools.partial(sorted_by, x)
    return p([3, 1, 2]), inspect.isfunction(p), hasattr(p, "__name__"), hasattr(functools.partial(sorted_by), "__name__")


def sorted_by(sign, items):
    return sorted(items, key=lambda i: i * sign)


def p6(x):
    make = functools.partial
    f = make(sorted_by, x)
    return f([3, 1, 2])


def adder(n):
    def add(x):
        return x + n

    return add


def p7(x):
    a, b = adder(1), adder(2)
    kept = [a]
    return a is b, a == b, a is kept[0], a in [b], a in kept, len({a, b}), (lambda: 1) is (lambda: 1)


CASES = [
    ("p7", [1]),
    ("p1", [1]),
    ("p2", [1]),
    ("p3", [1]),
    ("p4", [1]),
    ("p5", [-1]),
]
