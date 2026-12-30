"""Objects of classes with `__slots__`, which have no `__dict__`."""


class A:
    __slots__ = ("a",)

    def __init__(self, a):
        self.a = a


class B(A):
    __slots__ = ()


class C(A):
    pass


def g(v):
    try:
        return v()
    except Exception as e:
        return type(e).__name__, str(e)


def setb(o):
    o.b = 5
    return o.b


def f1(a):
    return g(lambda: setb(A(a))), g(lambda: setb(B(a))), g(lambda: setb(C(a)))


def f2(a):
    return g(lambda: vars(A(a))), g(lambda: vars(C(a)))


def f3(a):
    return hasattr(A(a), "__dict__"), hasattr(B(a), "__dict__"), hasattr(C(a), "__dict__")


class D:
    __slots__ = ("x", "__dict__")

    limit = 3

    def __init__(self, x):
        self.x = x
        self.y = x


class E:
    __slots__ = "one"
    limit = 3


class S(type):
    def __new__(mcs, name, bases, names):
        names.setdefault("__slots__", ())
        return super().__new__(mcs, name, bases, names)


class G(metaclass=S):
    def __init__(self, x):
        self.x = x


class H(G):
    __slots__ = ("x",)


def f4(a):
    return D(a).y, vars(D(a)), hasattr(D(a), "__dict__")


def f5(a):
    e = E()
    e.one = a

    def limit():
        e.limit = a

    return e.one, g(limit), g(lambda: e.__dict__), g(lambda: setattr(e, "two", 2))


def f6(a):
    return g(lambda: G(a).x), g(lambda: H(a).x), hasattr(H(a), "__dict__"), G.__slots__, H.__slots__


def f7(a):
    e = E()
    return g(lambda: e.one), g(lambda: e.two), g(lambda: object.__setattr__(e, "two", 1))


CASES = [("f1", [3]), ("f2", [3]), ("f3", [3]), ("f4", [3]), ("f5", [3]), ("f6", [3]), ("f7", [3])]
