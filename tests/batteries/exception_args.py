"""`args` and texts of classes over exceptions."""


class K(KeyError):
    pass


class K2(K):
    def __str__(self):
        return "<" + super().__str__() + ">"


class V(ValueError):
    def __init__(self, a, b):
        super().__init__(a)
        self.b = b

    def __str__(self):
        return f"{super().__str__()}|{self.b}"

    def __repr__(self):
        return "V!" + super().__repr__()


class O(OSError):
    def __str__(self):
        return "O:" + super().__str__()


class N(Exception):
    def __init__(self, x):
        self.x = x

    def __str__(self):
        return "N" + super().__str__()


class M(Exception):
    def __init__(self, x):
        self.x = x


class P:
    def __str__(self):
        return "P" + super().__str__()[:3]


class Q:
    def __eq__(self, o):
        return super().__eq__(o)

    def __hash__(self):
        return super().__hash__()

    def __ne__(self, o):
        return super().__ne__(o)

    def __getattribute2__(self, n):
        return super().__getattribute__(n)

    def __setattr__(self, k, v):
        super().__setattr__(k, v)

    def __format__(self, s):
        return super().__format__(s)[:2]

    def __dir__(self):
        return [x for x in super().__dir__() if not x.startswith("_")]


def f1(n):
    return str(K("a")), repr(K("a")), str(K("a", 1)), str(K2("z")), repr(K2("z"))


def f2(n):
    return (
        str(V("a", n)),
        repr(V("a", n)),
        str(V(("t", 1), n)),
        f"{V('q', 1)}",
        "%s" % V("q", 1),
    )


def f3(n):
    return (
        str(O(2, "no")),
        str(O("x")),
        str(O(2, "no", "f.txt")),
        str(N(3)),
        repr(N(3)),
        str(M(3)),
        M(3).args,
    )


def f4(n):
    try:
        raise K2("k")
    except KeyError as e:
        return str(e), e.args, repr(e)


CASES = [
    ("f1", [2]),
    ("f2", [2]),
    ("f3", [2]),
    ("f4", [2]),
]
