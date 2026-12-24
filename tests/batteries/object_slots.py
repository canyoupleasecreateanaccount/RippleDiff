"""Methods every object has from `object`."""


class C:
    def __init__(self):
        self.v = 1


class P:
    pass


class Q(P):
    def __eq__(self, o):
        return True


def f1(n):
    c = P()
    return c.__init__(), P.__init__(c), object.__init__(c), c.__eq__(c), c.__ne__(P())


def f2(n):
    c = P()
    c.__setattr__("a", 5)
    P.__setattr__(c, "b", 6)
    object.__setattr__(c, "d", 7)
    return c.a, c.b, c.d


def f3(n):
    c = P()
    c.x = 1
    c.__delattr__("x")
    return hasattr(c, "x")


def f6(n):
    return (
        P.__init__.__qualname__,
        P.__new__(P).__class__.__name__,
        P.__init__ is Q.__init__,
        P.__init__ is C.__init__,
    )


def f8(n):
    c = C()
    return (
        c.__getattribute__("v"),
        object.__getattribute__(c, "v"),
        C.__getattribute__(c, "v"),
    )


def f9(n):
    try:
        return P.__init__()
    except TypeError as e:
        return "TE"


CASES = [
    ("f1", [1]),
    ("f2", [1]),
    ("f3", [1]),
    ("f6", [1]),
    ("f8", [1]),
    ("f9", [1]),
]
