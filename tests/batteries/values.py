"""Decimal, dates, ints, bit operations, str and container methods."""
import datetime
from datetime import date, timedelta
from decimal import ROUND_HALF_UP, Decimal


def decimals(x):
    d = Decimal(x)
    price = Decimal("19.99")
    return [d + price, d * price, price / 3, price // 3, price % 3, -price, abs(-price), d - Decimal("0.1"),
            (price * 3).quantize(Decimal("0.1")), price.quantize(Decimal("1"), rounding=ROUND_HALF_UP),
            Decimal("1.10") == Decimal("1.1"), Decimal("2.5") > 2, str(Decimal("1E+2")), str(price.normalize()),
            Decimal("100").normalize(), Decimal(7) / Decimal(8), round(Decimal("2.675"), 2), int(Decimal("-3.9")),
            float(Decimal("0.5")), Decimal("1.30") + Decimal("2.70"), max(Decimal("1"), Decimal("1.5")), sum([price, price]),
            Decimal("0.1") * 3 == Decimal("0.3"), Decimal("-0"), Decimal("3.14159").quantize(Decimal("0.01")), f"{price:.1f}",
            Decimal(x).is_zero(), divmod(Decimal("7.5"), 2)]


def decimal_errors(x):
    return Decimal(x) / 0


def dates(n):
    d = date(2024, 1, 31)
    dt = datetime.datetime(2024, 2, 29, 13, 45, 30)
    td = timedelta(days=n, hours=5, minutes=30)
    return [d + timedelta(days=n), d - timedelta(weeks=1), (date(2024, 3, 1) - d).days, d.isoformat(), str(dt), dt.date(),
            d.weekday(), d.isoweekday(), d.replace(day=1), d.year * 100 + d.month, dt.hour, dt.strftime("%Y-%m-%d %H:%M"),
            d.strftime("%d/%m/%y %a %b %j"), td.total_seconds(), str(td), td * 2, td // 2, -td, abs(-td), td > timedelta(0),
            dt + td, dt - dt.replace(hour=0), d < date(2024, 2, 1), date.fromisoformat("2023-12-25").toordinal(),
            datetime.datetime.fromisoformat("2024-01-02T03:04:05").minute, timedelta(seconds=90).seconds, repr(td), max(d, date(2020, 1, 1))]


def date_errors(n):
    return date(2023, 2, 29 + n)


def ints(x):
    return [x.bit_length(), (-x).bit_length(), x & 6, x | 8, x ^ 5, ~x, x << 3, x >> 1, -x >> 1, 1 << 70, (1 << 70) >> 68,
            hex(x), oct(x), bin(x), hex(-x), int("ff", 16), int("0x1f", 0), int("-101", 2), int("z", 36), chr(65 + x), ord("a"),
            pow(2, 10), pow(2, -2), pow(3, 4, 5), pow(-3, 3), divmod(-7, 3), divmod(7, -3), abs(True), -True, x.real if False else x,
            int(True), float(x), str(x), repr(-x), (x).__class__.__name__ if False else type(x).__name__, x == x + 0.0, 2 ** 0.5,
            10 // 3 * 3 + 10 % 3, (-10) // 3, (-10) % 3, round(x / 3, 3), int(-x / 2), 0.1 + 0.2 == 0.3, 1e300 * 1e10, -(1e300 * 1e10)]


def bit_errors(x):
    return x << -1


def strings(s):
    return [s.casefold(), s.expandtabs(4), s.partition("-"), s.rpartition("-"), s.capitalize(), s.isalnum(), s.isalpha(),
            s.isdigit(), s.isspace(), s.islower(), s.startswith("a", 1), s.endswith("z", 0, 3), s.replace("-", "+", 1),
            s.split(), s.split("-"), s.rsplit("-", 1), "-".join(reversed(s.split("-"))), s.strip().upper(), s[::-1], s[2:],
            s.removeprefix("ab"), s.removesuffix("yz"), s.ljust(12, "."), s.center(11, "*"), len(s), s.lower() < s.upper(),
            sorted(s), min(s), max(s), list(s)[:3], s.count("-"), s.index("-") if "-" in s else -1, s * 2, "%s!" % s,
            "{:>12}".format(s), f"{s!r:^14}", s.encode().decode() if False else s, s.zfill(12), ",".join(map(str.upper, s.split("-")))]


def string_errors(s):
    return s + 1


def dicts(n):
    d = {"b": 2, "a": 1}
    d["c"] = n
    d.setdefault("d", [])
    d["d"].append(n)
    e = dict(d, z=0)
    e.update({"b": 20}, y=1)
    popped = e.pop("z")
    missing = e.pop("nope", None)
    keys = sorted(e)
    items = sorted(e.items(), key=lambda kv: str(kv[1]))
    merged = {**d, "a": 100}
    del merged["b"]
    return [d, e, popped, missing, keys, items, merged, list(d.keys()), list(d.values())[:2], "a" in d, d.get("q", 7),
            len(e), dict.fromkeys("ab", 0), {k: v for k, v in sorted(d.items()) if k != "d"}, d == {"a": 1, "b": 2, "c": n, "d": [n]},
            list(zip(*[(1, "a"), (2, "b")])), e.popitem(), d.copy() is not d, sorted(d.items())[0]]


def lists(n):
    a = [5, 3, 8, 1]
    a.sort()
    b = sorted(a, reverse=True)
    a.insert(1, n)
    a.extend((9, 9))
    a.remove(9)
    last = a.pop()
    first = a.pop(0)
    c = a[:]
    c.reverse()
    words = ["bb", "a", "ccc", "dd"]
    words.sort(key=len)
    m = [[0] * 2 for _ in range(2)]
    m[0][1] = n
    nested = [row[:] for row in m]
    nested[1][0] = 7
    a[1:3] = [100]
    return [a, b, last, first, c, words, m, nested, a.index(100), c.count(3), [1, 2] * 2, list(range(n)), a + b,
            sorted(["b", "A", "a"]), sorted(["b", "A", "a"], key=str.lower), list(enumerate(words))[1], [x for x in a if x > 3]]


def list_errors(n):
    a = [1]
    a.remove(n)
    return a


CASES = [
    ("decimals", ["2.50"]),
    ("decimals", ["-0.000"]),
    ("decimal_errors", ["1"]),
    ("dates", [3]),
    ("dates", [400]),
    ("date_errors", [0]),
    ("ints", [13]),
    ("ints", [1]),
    ("bit_errors", [3]),
    ("strings", ["ab-cd-xyz"]),
    ("strings", ["  Hello World\t"]),
    ("string_errors", ["x"]),
    ("dicts", [3]),
    ("lists", [4]),
    ("list_errors", [5]),
]
