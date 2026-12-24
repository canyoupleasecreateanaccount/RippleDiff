"""staticmethod and classmethod objects, `f.__get__`, types of functions."""

import inspect, functools
from types import FunctionType, MethodType


def g(self, x):
    return (self.v, x)


def h(cls):
    return cls.__name__


class C:
    v = 3

    @classmethod
    def c(cls, a=1):
        return cls.__name__, a

    @staticmethod
    def s(a):
        return a

    @property
    def p(self):
        return self.v

    def m(self):
        return self.v


def f1(n):
    return (
        type(g) is FunctionType,
        type(C().m) is MethodType,
        type(C.m) is FunctionType,
        type(len) is FunctionType,
        type(lambda: 1) is FunctionType,
    )


def f2(n):
    return (
        isinstance(g, FunctionType),
        isinstance(C().m, MethodType),
        isinstance(C.c, MethodType),
        isinstance(C.s, FunctionType),
    )


def f3(n):
    class D:
        v = 1

    D.a = staticmethod(lambda x: x + 1)
    D.b = classmethod(h)
    D.c = property(lambda self: self.v)
    D.d = g
    d = D()
    return D.a(1), d.a(2), D.b(), d.b(), d.c, d.d(5)


def f4(n):
    s = staticmethod(g)
    c = classmethod(h)
    return (
        type(s).__name__,
        type(c).__name__,
        isinstance(s, staticmethod),
        isinstance(c, classmethod),
        s.__func__ is g,
        c.__func__ is h,
        s.__wrapped__ is g,
    )


def f5(n):
    c = C()
    return (
        g.__get__(c)(1),
        g.__get__(c, C)(2),
        g.__get__(None, C) is g,
        C.m.__get__(c)(),
        C.__dict__["m"].__get__(c, C)(),
    )


def f6(n):
    return (
        type(staticmethod),
        type(property).__name__,
        staticmethod.__name__,
        callable(staticmethod(g)),
        callable(classmethod(h)),
    )


def f7(n):
    return (
        [k for k, v in vars(C).items() if inspect.isfunction(v)],
        [k for k, v in vars(C).items() if isinstance(v, (staticmethod, classmethod))],
        [k for k, v in vars(C).items() if isinstance(v, property)],
    )


def f8(n):
    out = []
    for k, v in vars(C).items():
        if k.startswith("__"):
            continue
        if isinstance(v, staticmethod):
            out.append((k, "S", v.__func__(1)))
        elif isinstance(v, classmethod):
            out.append((k, "C", v.__func__(C)))
        elif callable(v):
            out.append((k, "F"))
        elif isinstance(v, property):
            out.append((k, "P", v.fget(C()), v.fset))
        else:
            out.append((k, v))
    return out


def f9(n):
    return (
        inspect.isroutine(vars(C)["c"]),
        inspect.isroutine(vars(C)["p"]),
        inspect.isdatadescriptor(vars(C)["p"]),
        inspect.ismethoddescriptor(vars(C)["s"]),
        inspect.ismethod(C.c),
        inspect.ismethod(C().m),
    )


def g1(n):
    return (
        vars(C)["s"] is vars(C)["s"],
        C.__dict__["c"].__get__(None, C)(),
        C.__dict__["s"].__get__(None, C)(4),
        C.__dict__["p"].__get__(C(), C),
    )


def g2(n):
    return MethodType(g, C())(7), MethodType(h, C)()


def g4(n):
    s = staticmethod(g)

    @staticmethod
    def z(a):
        return a + 1

    return z(1), z.__name__, s(C(), 2)


CASES = [
    ("f1", [2]),
    ("f2", [2]),
    ("f3", [2]),
    ("f4", [2]),
    ("f5", [2]),
    ("f6", [2]),
    ("f7", [2]),
    ("f8", [2]),
    ("f9", [2]),
    ("g1", [2]),
    ("g2", [2]),
    ("g4", [2]),
]
