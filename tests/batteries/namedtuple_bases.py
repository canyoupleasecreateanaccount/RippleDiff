"""Classes over `namedtuple(...)` with their own methods, names only
`global` statements bind."""

from collections import namedtuple


class Desc(namedtuple("Desc", ["a", "b"])):
    kind = "desc"

    def total(self):
        return self.a + self.b


class Pair(namedtuple("P", "left right")):
    def __str__(self):
        return f"{self.left}|{self.right}"


def desc(k):
    d = Desc(k, 2)
    e = Desc(a=1, b=k)
    return d.total(), e, d == (k, 2), d._replace(b=5), list(d), d.kind, Desc._fields


def pair(k):
    p = Pair(k, "x")
    a, b = p
    return str(p), p, a, b, isinstance(p, tuple)


def missing_field(k):
    return Desc(k)


def start(k):
    global server
    server = k
    return read(), read()


def read():
    return server




CASES = [
    ("desc", [3]),
    ("pair", [3]),
    ("missing_field", [3]),
    ("start", [3]),
]
