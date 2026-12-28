"""Members of an IntEnum and an IntFlag where Python takes an integer."""
import datetime
import enum
import itertools
import math
import operator
from collections import deque
from decimal import Decimal


class N(enum.IntEnum):
    ZERO = 0
    TWO = 2
    THREE = 3


class F(enum.IntFlag):
    A = 1
    B = 2


def _all(m, calls):
    out = []
    for call in calls:
        try:
            out.append(call(m))
        except (TypeError, ValueError, OverflowError) as e:
            out.append(f"{type(e).__name__}: {e}")
    return out


def _of(k):
    return {0: N.ZERO, 2: N.TWO, 3: N.THREE, 12: F.B, 13: F.A | F.B}[k]


def sequences(k):
    m = _of(k)
    rows = [5, 6, 7, 8, 9]
    rows.insert(m, "x")
    popped = rows.pop(m)
    rows[m] = "y"
    del rows[m]
    return rows, popped, "abcdef"[m], (1, 2, 3, 4)[m], b"abcd"[m], rows[m:], rows[:m], "abcdef"[::m or 1], range(9)[m]


def repeats(k):
    return _all(_of(k), [
        lambda m: "-" * m,
        lambda m: m * "ab",
        lambda m: [0] * m,
        lambda m: (1,) * m,
        lambda m: b"z" * m,
        lambda m: list(range(m)),
        lambda m: list(range(1, 9, m)),
        lambda m: range(m),
        lambda m: list(itertools.repeat("r", m)),
        lambda m: list(itertools.islice("abcdef", m)),
        lambda m: list(itertools.combinations("abcd", m)),
        lambda m: list(itertools.permutations("abc", m)),
        lambda m: list(itertools.product("ab", repeat=m)),
        lambda m: list(enumerate("ab", m)),
        lambda m: list(enumerate("ab", start=m)),
        lambda m: list(itertools.islice(itertools.count(m), 2)),
        lambda m: deque([1, 2, 3, 4], maxlen=m),
        lambda m: bytes(m),
        lambda m: bytearray(m),
    ])


def numbers(k):
    return _all(_of(k), [
        operator.index,
        hex,
        oct,
        bin,
        chr,
        abs,
        int,
        float,
        bool,
        Decimal,
        lambda m: divmod(17, m),
        lambda m: pow(2, m),
        lambda m: pow(2, 5, m),
        lambda m: round(3.14159, m),
        lambda m: round(m),
        lambda m: round(1234567, -m),
        lambda m: 1 << m,
        lambda m: 255 >> m,
        lambda m: -m,
        lambda m: ~m if isinstance(m, N) else 0,
        lambda m: 7 % m,
        lambda m: 7 // m,
        lambda m: 7 / m,
        lambda m: 2 ** m,
        lambda m: m == int(m),
        lambda m: {int(m): "v"}[m],
        lambda m: sum([m, m]),
        lambda m: max(m, 1),
        lambda m: int("101", m) if m > 1 else 0,
        lambda m: (1000).to_bytes(m, "big"),
        lambda m: int.from_bytes(bytes([m, m]), "big"),
        lambda m: m.bit_length(),
        lambda m: hash(m) == hash(int(m)),
    ])


def maths(k):
    return _all(_of(k), [
        math.factorial,
        math.isqrt,
        math.sqrt,
        math.floor,
        math.ceil,
        lambda m: math.gcd(m, 6),
        lambda m: math.lcm(m, 6),
        lambda m: math.comb(5, m),
        lambda m: math.perm(5, m),
        lambda m: math.pow(2, m),
        lambda m: math.isqrt(m * 50),
        lambda m: math.lcm(m, 4, 6),
        lambda m: math.lcm(),
        lambda m: math.prod([m, 4]),
    ])


def texts(k):
    return _all(_of(k), [
        lambda m: "ab".center(m + 2, "*"),
        lambda m: "ab".ljust(m, "."),
        lambda m: "a".rjust(m, "."),
        lambda m: "7".zfill(m),
        lambda m: "a b c d e".split(" ", m),
        lambda m: "a b c d e".rsplit(" ", m),
        lambda m: "a b c d e".split(maxsplit=m),
        lambda m: "aaaaa".replace("a", "b", m),
        lambda m: "abcabc".find("a", m),
        lambda m: "abcabc".index("c", m),
        lambda m: "abcabc".count("a", m),
        lambda m: "abcabc".startswith("ab", m),
        lambda m: "a\tb".expandtabs(m),
        lambda m: "%d|%5d|%x|%03d" % (m, m, m, m),
        lambda m: "%*d" % (m, 5),
        lambda m: "%.*f" % (m, 2.55555),
        lambda m: f"{'a':>{m}}|{1.23456:.{m}f}|{m:d}|{m:03d}|{m}|{m!r}",
        lambda m: "{:d} {}".format(m, m),
        lambda m: str(m),
        lambda m: "%s" % m,
        lambda m: b"a b c d".split(b" ", m),
        lambda m: b"aaaa".replace(b"a", b"b", m),
    ])


def dates(k):
    return _all(_of(k), [
        lambda m: datetime.timedelta(days=m),
        lambda m: datetime.timedelta(hours=m) * m,
        lambda m: datetime.date(2024, m, m),
        lambda m: datetime.datetime(2024, 1, 2, m, m, m),
        lambda m: datetime.date(2024, 5, 6).replace(day=m),
        lambda m: datetime.datetime(2024, 5, 6).replace(hour=m),
        lambda m: datetime.date(2024, 5, 6) + datetime.timedelta(m),
        lambda m: datetime.timedelta(days=9) / (m + 1),
        lambda m: datetime.timedelta(days=9) // (m + 1),
        lambda m: datetime.date.fromordinal(m + 700000),
    ])


CASES = [
    ("sequences", [0]), ("sequences", [2]), ("sequences", [3]), ("sequences", [12]),
    ("repeats", [0]), ("repeats", [2]), ("repeats", [3]), ("repeats", [12]), ("repeats", [13]),
    ("numbers", [0]), ("numbers", [2]), ("numbers", [3]), ("numbers", [12]), ("numbers", [13]),
    ("maths", [0]), ("maths", [2]), ("maths", [3]), ("maths", [12]), ("maths", [13]),
    ("texts", [0]), ("texts", [2]), ("texts", [3]), ("texts", [12]), ("texts", [13]),
    ("dates", [0]), ("dates", [2]), ("dates", [3]), ("dates", [12]), ("dates", [13]),
]
