"""Signatures of wrapped functions, partials, bound methods, objects and lambdas."""

import functools
import inspect


def wraps_it(f):
    @functools.wraps(f)
    def wrapper(*args, **kwargs):
        return f(*args, **kwargs)

    return wrapper


def bare(f):
    def wrapper(*args, **kwargs):
        return f(*args, **kwargs)

    return wrapper


@wraps_it
def a1(x: int, y=2, *rest, z=3):
    return x


@bare
def a2(x: int, y=2):
    return x


@wraps_it
@bare
def a3(x, y=2):
    return x


class Box:
    def __init__(self, size, *, name="b"):
        self.size = size

    @wraps_it
    def grow(self, by, times=2):
        return self.size * by

    @bare
    def shrink(self, by):
        return self.size

    @classmethod
    def make(cls, size: int):
        return cls(size)

    @staticmethod
    def add(a, b):
        return a + b

    def __call__(self, one, two=2):
        return one


def text(f):
    return str(inspect.signature(f))


def r1(x):
    return text(a1), text(a2), text(a3)


def r2(x):
    b = Box(x)
    return text(b.grow), text(b.shrink), text(b.make), text(b.add), text(b), text(Box)


def r3(x):
    return text(Box.grow), text(Box.make), text(Box.add), text(Box.__init__)


def r4(x):
    return text(lambda: 1), text(lambda a, b=2, *c, d=x, **e: 1), text(lambda *, k: 1)


def r5(x):
    def f(a, b, c=3, *d, e, g=4, **h):
        return a

    p = functools.partial
    return (
        text(p(f)),
        text(p(f, 1)),
        text(p(f, 1, 2)),
        text(p(f, 1, 2, 3, 4)),
        text(p(f, b=x)),
        text(p(f, 1, c=5)),
        text(p(f, e=5)),
        text(p(f, zz=5)),
        text(p(p(f, 1), 2)),
        text(p(p(f, 1), c=2)),
    )


def r11(x):
    def f(a, b, c=3, *d, e, g=4, **h):
        return a

    return (
        text(functools.partial(f)),
        text(functools.partial(f, 1)),
        text(functools.partial(f, 1, 2)),
        text(functools.partial(f, 1, 2, 3, 4)),
        text(functools.partial(f, b=x)),
        text(functools.partial(f, 1, c=5)),
        text(functools.partial(f, e=5)),
        text(functools.partial(f, zz=5)),
        text(functools.partial(functools.partial(f, 1), 2)),
        text(functools.partial(functools.partial(f, 1), c=2)),
    )


def r6(x):
    p = functools.partial(a1, 1)
    q = functools.partial(Box(1).grow, times=x)
    return text(p), text(q)


def r7(x):
    def f(a, /, b=1):
        return a

    f.__signature__ = inspect.signature(a1)
    return text(f), text(functools.partial(f)), inspect.signature(f) is f.__signature__


def r8(x):
    spec = inspect.getfullargspec(a1)
    return spec.args, spec.varargs, spec.varkw, inspect.getfullargspec(Box(1).grow).args


def r9(x):
    sig = inspect.signature(a1)
    return sig.parameters["x"].annotation is int, sig.parameters["z"].default, sig.bind(x).args


def r10(x):
    f = lambda a, b=2: a
    b = inspect.signature(f).bind(x)
    b.apply_defaults()
    return b.arguments


CASES = [
    ("r1", [1]),
    ("r2", [1]),
    ("r3", [1]),
    ("r4", [1]),
    ("r6", [1]),
    ("r11", [1]),
    ("r8", [1]),
    ("r9", [1]),
    ("r10", [1]),
]
