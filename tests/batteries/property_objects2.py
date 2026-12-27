"""`functools.cached_property(f)`, `__set_name__`, docs of properties."""

import functools
import inspect


class A:
    def __init__(self, n):
        self.n = n
        self.calls = 0

    @functools.cached_property
    def z(self):
        """The next."""
        self.calls += 1
        return self.n + 1

    w = functools.cached_property(lambda self: self.n * 3)

    @property
    def x(self):
        return self.n


class B(A):
    @functools.cached_property
    def z(self):
        return super().z * 10


def q1():
    a = A(1)
    return a.z, a.z, a.calls, vars(a)


def q2():
    a = A(2)
    return a.w, a.w, "w" in vars(a)


def q3():
    return type(A.z).__name__, A.z.attrname, A.z.__doc__, A.w.attrname, A.z.func(A(4))


def q4():
    return isinstance(A.z, functools.cached_property), isinstance(A.x, functools.cached_property), isinstance(A.z, property), isinstance(3, functools.cached_property)


def q5():
    return sorted(n for n, v in vars(A).items() if isinstance(v, (property, functools.cached_property)))


def q6():
    a = A(3)
    a.z = 5
    del a.z
    return a.z, a.calls


def q7():
    b = B(1)
    return b.z, vars(b)


def q8():
    try:
        return functools.cached_property(lambda s: 1).__get__(A(1))
    except TypeError as e:
        return str(e)


def q9():
    a = A(3)
    return A.z.__get__(a), a.calls, A.z.__get__(None, A) is A.z


def q10():
    try:
        return A.z.__name__
    except AttributeError as e:
        return str(e)


def q11():
    return A.x.__name__, hasattr(property(None), "__name__"), callable(A.z)


CASES = [
    ("q1", []),
    ("q2", []),
    ("q3", []),
    ("q4", []),
    ("q5", []),
    ("q6", []),
    ("q7", []),
    ("q8", []),
    ("q9", []),
    ("q10", []),
    ("q11", []),
]
