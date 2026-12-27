"""`%` on bytes and bytearray, augmented attributes, deleted cached properties and other small forms."""

from dataclasses import dataclass
from functools import cached_property


def f(fmt, a):
    try:
        return fmt % a
    except Exception as e:
        return type(e).__name__, str(e)


def c(n):
    if n < 60:
        return f(*FMT[n])
    return None


FMT = [(b"%s", "x"), (b"%b", 5), (b"%s", None), (b"%c", "x"), (b"%c", b"ab"), (b"%c", 256), (b"%c", -1), (b"%c", 1.0),
       (b"%c", b"a"), (b"%c", bytearray(b"a")), (b"%d", "x"), (b"%d", 1.5), (b"%x", 1.5), (b"%x", 255), (b"%a", "\u20ac"),
       (b"%r", "\u20ac"), (b"%r", b"q"), (b"%s", b"\xff"), (b"%5s|%-5b|%.1s", (b"ab", b"cd", b"ef")), (b"%s %s", (b"a",)),
       (b"%s", (b"a", b"b")), (b"%s", b"a"), (b"x", b"a"), (b"x", {}), (b"x", []), (b"x", ()), (b"%%", ()), (b"%s", [1]),
       (b"%s", bytearray(b"ba")), (b"%5.2f", 3.14159), (b"%z", 3), (b"%i", True), (b"%", 3), (b"%05d", 42), (b"%+d", 42),
       (b"%#x", 42), (b"%c", 65), (b"%b", True), (bytearray(b"%s"), b"q"), (b"\xe9%s", b"\xe9"), (b"%c", True), (b"%5c", 65),
       (b"%-5d|", 3), (b"%o", 8), (b"%u", 8), (b"%f", "a"), (b"%x", "a"), (b"%d %s", ("a", "b")), (b"%s %d", ("a", "b")),
       (b"%s", 5), (b"%d", b"5"), (b"HTTP/1.1 %d %s\r\n", (200, b"OK")), (b"x", {1}), (b"x", 5), (b"x", None), (b"x", "s"),
       (b"%s%s", b"a"), (b"%d%%", 5), (b"%r %a", ("\xe9", "\xe9")), (b"%.3d", 7)]


@dataclass
class W:
    n: int

    @cached_property
    def spec(self):
        return [self.n]

    def m(self):
        return 1


@dataclass(frozen=True)
class Z:
    n: int

    @cached_property
    def spec(self):
        return [self.n]


class P:
    def __init__(self, n):
        self.n = n

    @cached_property
    def spec(self):
        return [self.n]


def w(k, n):
    o = [W, P][k](n)
    out = []
    try:
        del o.spec
    except AttributeError as e:
        out.append(str(e))
    out.append(o.spec)
    o.n += 1
    out.append(o.spec)
    del o.spec
    out.append(o.spec)
    out.append("spec" in o.__dict__)
    del o.spec
    out.append("spec" in o.__dict__)
    out.append(hasattr(o, "spec"))
    return out


class D:
    def __init__(self, a=None):
        if self.__dict__:
            return
        self.a = a

    def alive(self):
        return bool(self.__dict__), not self.__dict__, 1 if self.__dict__ else 2, [x for x in (1, 2) if self.__dict__]


def d(n):
    o = D(n)
    first = o.a
    o.__init__(5)
    e = D.__new__(D)
    out = [first, o.a, o.alive(), e.alive()]
    while not e.__dict__:
        e.__init__(n)
    assert e.__dict__ and n
    return out, e.a


CASES = [
    ("c", [0]),
    ("c", [1]),
    ("c", [2]),
    ("c", [3]),
    ("c", [4]),
    ("c", [5]),
    ("c", [6]),
    ("c", [7]),
    ("c", [8]),
    ("c", [9]),
    ("c", [10]),
    ("c", [11]),
    ("c", [12]),
    ("c", [13]),
    ("c", [14]),
    ("c", [15]),
    ("c", [16]),
    ("c", [17]),
    ("c", [18]),
    ("c", [19]),
    ("c", [20]),
    ("c", [21]),
    ("c", [22]),
    ("c", [23]),
    ("c", [24]),
    ("c", [25]),
    ("c", [26]),
    ("c", [27]),
    ("c", [28]),
    ("c", [29]),
    ("c", [30]),
    ("c", [31]),
    ("c", [32]),
    ("c", [33]),
    ("c", [34]),
    ("c", [35]),
    ("c", [36]),
    ("c", [37]),
    ("c", [38]),
    ("c", [39]),
    ("c", [40]),
    ("c", [41]),
    ("c", [42]),
    ("c", [43]),
    ("c", [44]),
    ("c", [45]),
    ("c", [46]),
    ("c", [47]),
    ("c", [48]),
    ("c", [49]),
    ("c", [50]),
    ("c", [51]),
    ("c", [52]),
    ("c", [53]),
    ("c", [54]),
    ("c", [55]),
    ("c", [56]),
    ("c", [57]),
    ("c", [58]),
    ("c", [59]),
    ("w", [0, 1]),
    ("w", [0, 2]),
    ("w", [1, 1]),
    ("w", [1, 2]),
    ("d", [1]),
    ("d", ['x']),
]
