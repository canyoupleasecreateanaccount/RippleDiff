"""Methods taken from builtin classes, texts of deque errors, casefold."""

import collections
import enum
import functools


class Color(str, enum.Enum):
    RED = "Red"


class Name(str):
    def upper(self):
        return "own"


class Bag(dict):
    def update(self, *a, **k):
        super().update(*a, **k)
        self["n"] = len(self)


def a1(n):
    d = collections.deque([1, 2, 3])
    try:
        return d[n]
    except IndexError as e:
        return str(e)


def a2(n):
    d = collections.deque([1, 2, 3])
    out = []
    try:
        d[n] = 4
    except IndexError as e:
        out.append(e.args)
    try:
        del d[n]
    except IndexError as e:
        out.append(e.args)
    b = bytearray(b"ab")
    try:
        b[n] = 4
    except IndexError as e:
        out.append(e.args)
    try:
        del b[n]
    except IndexError as e:
        out.append(e.args)
    return out


def a3(n):
    d = collections.deque(maxlen=1)
    out = []
    try:
        d.pop()
    except IndexError as e:
        out.append(str(e))
    try:
        d.popleft()
    except IndexError as e:
        out.append(str(e))
    d.append(n)
    try:
        d.insert(0, 1)
    except IndexError as e:
        out.append(str(e))
    return out


def a4(n):
    d = collections.deque([1, 2])
    try:
        d.remove(n)
    except ValueError:
        return "gone", list(d), 2 in d, d.count(2)


def b1(s):
    return (
        str.lower(s),
        str.split(s, "l"),
        str.format("{}-{k}", s, k=1),
        str.join("-", [s, s]),
        str.replace(s, "l", "L", 1),
        str.encode(s, encoding="utf-8"),
        str.lower(Color.RED),
        list(map(str.upper, [s, "b", Color.RED])),
    )


def b2(n):
    return (
        bytes.decode(b"abc"),
        bytes.join(b",", [b"a", b"b"]),
        tuple.count((1, 2, 1), 1),
        tuple.index((1, 2, 1), 2),
        int.bit_length(n),
        int.bit_length(True),
        int.to_bytes(n, 2, "big"),
        float.is_integer(2.0),
        frozenset.union(frozenset([1]), [2]),
        set.issubset({1}, [1, 2]),
    )


def b4(n):
    out = []
    for f, x in (
        (str.lower, 3),
        (list.append, (1,)),
        (dict.get, [1]),
        (int.bit_length, "a"),
    ):
        try:
            f(x, 1)
        except TypeError as e:
            out.append(type(e).__name__)
    return out


def b5(n):
    b = Bag(a=1)
    b.update(c=2)
    dict.update(b, d=4)
    return dict(b), dict.get(b, "n"), str.upper("abc")


def c1(n):
    return (
        int("101", base=2),
        sum([1, 2], start=n),
        round(2.567, ndigits=1),
        max("aaa", "bb", key=len),
        min("aaa", "bb", key=len),
        max(3, n, key=lambda x: -x),
        max([1, -5], key=abs),
        min((), default=n),
    )


def c2(n):
    def gen():
        yield 1
        yield 2

    g = gen()
    a = next(g)
    g.close()
    return a, list(g), next(g, "end")


def c3(n):
    return (
        "ß".casefold(),
        "ΑΣ".casefold(),
        "Ǆ".casefold(),
        "Ꭰ".casefold(),
        "ŉ".casefold(),
        "ﬃ".casefold(),
        "İ".casefold(),
        "ẞ".casefold(),
    )


def b6(n):
    d = []
    f = functools.partial(d.append, 1)
    f()
    g = functools.partial("-".join, ["a", "b"])
    h = functools.partial(dict.get, {"a": n})
    i = functools.partial({"a": 1}.get, "z")
    j = functools.partial(str.split, sep="l")
    return (
        d,
        g(),
        h("a"),
        i(5),
        j("hello"),
        functools.reduce(set.union, [{1}, {2}], set()),
        list(map(int.bit_length, [1, 9])),
    )


def c4(n):
    x = 0x_FFFF_FFFF_FFFF_FFFF_FF
    y = -123456789012345678901234567890
    z = 0b1 << 70
    return x, y, z, x % 7, 0o7777777777777777777777777777, x // 3


CASES = [
    ("a1", [7]),
    ("a2", [7]),
    ("a3", [7]),
    ("a4", [7]),
    ("b1", ["heLlo"]),
    ("b2", [7]),
    ("b4", [7]),
    ("b5", [7]),
    ("c1", [7]),
    ("c2", [7]),
    ("c3", [7]),
    ("c4", [7]),
    ("b6", [7]),
]
