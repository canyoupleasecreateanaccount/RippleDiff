"""`super().__str__()` and `super().__repr__()` in exceptions."""


class N(Exception):
    def __init__(self, x):
        self.x = x

    def __str__(self):
        return "N" + super().__str__()


class M(Exception):
    def __init__(self, x):
        self.x = x


class O(OSError):
    def __str__(self):
        return "O:" + super().__str__()


class Q:
    def __eq__(self, o):
        return super().__eq__(o)

    def __hash__(self):
        return super().__hash__()

    def __ne__(self, o):
        return super().__ne__(o)


class W:
    def __setattr__(self, k, v):
        super().__setattr__(k, v)

    def __format__(self, s):
        return super().__format__(s)[:2]

    def __repr__(self):
        return "WW"

    def __str__(self):
        return super().__str__() + "!"


def f1(n):
    return M(3).args


def f2(n):
    return str(M(3))


def f3(n):
    return str(N(3))


def f4(n):
    return repr(N(3)), repr(M(n))


def f5(n):
    return str(O(2, "no")), str(O("x")), str(O(2, "no", "f.txt"))


def f6(n):
    q = Q()
    return q == q, q == Q(), q != q, q != Q()


def f7(n):
    q = Q()
    return {q: 1}[q]


def f8(n):
    w = W()
    w.a = 3
    return f"{w}", str(w), w.a, format(w, "")


CASES = [
    ("f1", [2]),
    ("f2", [2]),
    ("f3", [2]),
    ("f4", [2]),
    ("f5", [2]),
    ("f6", [2]),
    ("f7", [2]),
    ("f8", [2]),
]
