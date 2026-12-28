"""timedelta with fractional and wrong arguments; names read by globals()."""

from datetime import date, datetime, timedelta

LIMIT = 10
_small = "s"


class Shape:
    pass


def helper(x):
    return x + 1


def span(parts):
    d = timedelta(**parts)
    return d.days, d.seconds, d.microseconds


def positional(parts):
    return repr(timedelta(*parts))


def back(days):
    return datetime(2024, 6, 30, 12) - timedelta(days=days)


def day_of(year, month, day):
    return date(year, month, day)


def named(key):
    return globals()[key]


def got(key, other):
    return globals().get(key, other)


def got_none(key):
    return globals().get(key)


def held(key):
    return key in globals(), key not in globals()


def called(key, x):
    return globals()[key](x)


def made(key):
    return type(globals().get(f"{key}ape", None)()).__name__


CASES = [
    ("span", [{"days": 0.0}]),
    ("span", [{"days": 1.5}]),
    ("span", [{"days": -0.1}]),
    ("span", [{"hours": 1.1, "weeks": 0.3}]),
    ("span", [{"microseconds": 0.5}]),
    ("span", [{"microseconds": 1.5}]),
    ("span", [{"microseconds": 2.5, "seconds": 1}]),
    ("span", [{"seconds": 0.0000015, "microseconds": 1}]),
    ("span", [{"milliseconds": 0.3335, "minutes": 0.1}]),
    ("span", [{"seconds": 1e-7}]),
    ("span", [{"days": True, "hours": False}]),
    ("span", [{"days": 1e10}]),
    ("span", [{"days": -1e9}]),
    ("span", [{"days": 999999999, "hours": 24}]),
    ("span", [{"days": 1e300}]),
    ("span", [{"days": "a"}]),
    ("span", [{"hours": None}]),
    ("span", [{"seconds": 1, "years": 2}]),
    ("positional", [[1, 2.25, 3.7]]),
    ("positional", [[1.1, 1.1, 1.1, 1.1, 1.1, 1.1, 1.1]]),
    ("positional", [[[]]]),
    ("back", [0.0]),
    ("back", [0.75]),
    ("back", [-30]),
    ("day_of", [2020.0, 1, 1]),
    ("day_of", [2020, 2, 30]),
    ("named", ["LIMIT"]),
    ("named", ["_small"]),
    ("named", ["missing"]),
    ("got", ["LIMIT", 3]),
    ("got", ["nothing", 3]),
    ("got_none", ["nothing"]),
    ("held", ["LIMIT"]),
    ("held", ["helper"]),
    ("held", ["nothing"]),
    ("called", ["helper", 4]),
    ("called", ["helper", "a"]),
    ("made", ["Sh"]),
]
