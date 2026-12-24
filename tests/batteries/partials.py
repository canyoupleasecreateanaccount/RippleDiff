"""`func`, `args` and `keywords` of partials, partials of partials."""

from functools import partial


def f(a, b=1, c=2):
    return a, b, c


def a1(x):
    p = partial(f, b=5)
    q = partial(p, b=6, c=7)
    return q(x), p(x), q(x, b=9), partial(partial(int, base=2), base=16)("ff")


def a2(x):
    p = partial(partial(f, 1), 2)
    return p(x), p.args, p.keywords, p.func is f


def a3(x):
    p = partial(partial(f, x, c=3), b=4, c=5)
    return p(), sorted(p.keywords.items()), p.args


def b1(x):
    p = partial(f, x)
    try:
        return p.__name__
    except AttributeError as e:
        return str(e)


def b2(x):
    p = partial(f, x)
    return (
        getattr(p, "__name__", "none"),
        hasattr(p, "func"),
        hasattr(p, "zzz"),
        p.__module__,
        callable(p),
    )


def b3(x):
    p = partial([x].append, 1)
    return p.func.__name__, p.args, p(), hasattr(p, "__name__")


def b4(x):
    p = partial(f, x)
    p.extra = 3
    return p.extra, p.func.__name__, f"{type(p).__name__}"


CASES = [
    ("a1", [3]),
    ("a2", [3]),
    ("a3", [3]),
    ("b1", [3]),
    ("b2", [3]),
    ("b3", [3]),
    ("b4", [3]),
]
