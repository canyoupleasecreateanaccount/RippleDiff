"""Properties and cached properties read from the class."""

import functools
import inspect


class A:
    def __init__(self, n):
        self.n = n

    @property
    def x(self):
        """Twice n."""
        return self.n * 2

    @property
    def y(self):
        return self.n

    @y.setter
    def y(self, v):
        self.n = v

    @functools.cached_property
    def z(self):
        return self.n + 1

    @staticmethod
    def s(a):
        return a

    @classmethod
    def c(cls, a):
        return cls.__name__, a


class B(A):
    @property
    def x(self):
        return super().x + 1


def p1():
    return type(A.x).__name__, isinstance(A.x, property), callable(A.x)


def p2():
    return A.x.fget(A(3)), A.x.__doc__, A.x.fset


def p3():
    a = A(3)
    A.y.fset(a, 9)
    return a.n, A.y.fget(a), A.y.__get__(a)




def p5():
    return A.x is A.x, A.x == B.x, A.x is B.__mro__[1].x, B(2).x


def p6():
    return isinstance(getattr(A, "x", None), property), inspect.isfunction(A.x), inspect.isroutine(A.x)


def p7():
    return [n for n in ("x", "y", "z", "s", "c", "__init__") if isinstance(getattr(A, n), property)]


def p8():
    return type(A.z).__name__, A.z.attrname, A(1).z


def p9():
    return A.x.__name__


def p10():
    try:
        A.x.fset(A(1), 2)
    except TypeError as e:
        return str(e)


def p11():
    return A.x.__get__(None, A) is A.x, hasattr(A.x, "fget"), hasattr(A.x, "nope")


def p12():
    names = {}
    for n, v in vars(A).items():
        if isinstance(v, (property, staticmethod, classmethod)):
            names[n] = type(v).__name__
    return names


def p13():
    return A.s(1), A.c(2), A(1).s(3), A(1).c(4), A.__dict__["s"].__func__(5)


CASES = [
    ("p1", []),
    ("p2", []),
    ("p3", []),
    ("p5", []),
    ("p6", []),
    ("p7", []),
    ("p8", []),
    ("p9", []),
    ("p10", []),
    ("p11", []),
    ("p12", []),
    ("p13", []),
]
