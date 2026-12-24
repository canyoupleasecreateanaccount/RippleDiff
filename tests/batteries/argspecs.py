"""inspect.getfullargspec and slices of named tuples."""

import functools, inspect


class A:
    def __init__(self, a, b=2):
        self.a = a

    def go(self):
        pass

    @functools.wraps(go)
    def w(self):
        pass


class B(A):
    pass


class C:
    pass


def deco(f):
    @functools.wraps(f)
    def wrapper(self, *args, **kwargs):
        self.extra = 1
        return f(self, *args, **kwargs)

    return wrapper


def f1(n):
    return inspect.isclass(A), inspect.isclass(A(1)), inspect.isclass(int)


def f3(n):
    return (
        hasattr(B.__init__, "__wrapped__"),
        hasattr(C.__init__, "__wrapped__"),
        C.__init__ is object.__init__,
    )


def f4(n):
    class K(A):
        pass

    K.__init__ = deco(K.__init__)
    k = K(5)
    return k.a, k.extra, hasattr(K.__init__, "__wrapped__")


def f5(n):
    class K:
        pass

    K.__init__ = deco(K.__init__)
    k = K()
    return k.extra, K.__init__.__name__


def f6(n):
    return (
        inspect.getfullargspec(A.__init__)[:4],
        A.__init__.__name__,
        C.__init__.__name__,
    )


def f7(n):
    return (
        inspect.signature(A.__init__).parameters["b"].default,
        inspect.isfunction(A.__init__),
        inspect.isfunction(C.__init__),
    )


def f8(n):
    try:
        return inspect.getfullargspec(C.__init__)
    except TypeError as e:
        return "TE"


def g1(n):
    c = C()
    C.__init__(c)
    return C.__init__(c), object.__init__(c), c.__init__()


def g2(n):
    return (
        "__init__" in C.__dict__,
        "__init__" in B.__dict__,
        C.__init__ == C.__init__,
        B.__init__ is A.__init__,
    )


def g3(n):
    return (
        C.__new__ is object.__new__,
        C.__setattr__ is object.__setattr__,
        B.__repr__ is object.__repr__,
    )


CASES = [
    ("f1", [1]),
    ("f3", [1]),
    ("f4", [1]),
    ("f5", [1]),
    ("f6", [1]),
    ("f7", [1]),
    ("f8", [1]),
    ("g1", [1]),
    ("g2", [1]),
    ("g3", [1]),
]
