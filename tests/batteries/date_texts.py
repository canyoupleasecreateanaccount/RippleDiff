"""isoformat(timespec=...), html and classes of exceptions."""

import html
import re
from datetime import date, datetime, time, timedelta, timezone
from typing import Callable, Match, cast

_replace = cast(Callable[[Match[str]], str], getattr(html, "_replace_charref"))
_pat = re.compile(r"&(#[0-9]+;)")


def f1(s):
    return datetime(2024, 1, 2, 3, 4, 5, 678901).isoformat(timespec=s)


def f2(s):
    return datetime(2024, 1, 2, 3, 4, 5).isoformat(s)


def f3(s, t):
    return datetime(2024, 1, 2, 3, 4, 5).isoformat(sep=s, timespec=t)


def f4(t):
    return time(3, 4, 5, 1).isoformat(t)


def f5(name):
    e = {
        "a": ValueError("x"),
        "b": UnicodeDecodeError("utf-8", b"x", 0, 1, "r"),
        "c": OSError(1, "x"),
    }[name]
    return [c.__name__ for c in type(e).__mro__]


def f6(name):
    e = {"a": KeyError("x"), "b": ConnectionResetError()}[name]
    return any(c.__name__ in {"LookupError", "OSError"} for c in type(e).__mro__)


def f7(s):
    if "&" not in s:
        return s
    return _pat.sub(_replace, s)


def f8(x):
    return [c.__name__ for c in type(x).__mro__], int.__mro__[1] is object


class Mine(ValueError):
    pass


class More(Mine):
    pass


def f9(name):
    c = {"m": Mine, "n": More}[name]
    return [x.__name__ for x in c.__mro__], ValueError in c.__mro__, c.__mro__[0] is c


def g1():
    e = ConnectionResetError()
    return (
        type(e).__mro__[0] is ConnectionResetError,
        OSError in type(e).__mro__,
        type(e).__mro__[1] is ConnectionError,
    )


CASES = [
    ("f9", ["m"]),
    ("f9", ["n"]),
    ("g1", []),
    ("f1", ["auto"]),
    ("f1", ["hours"]),
    ("f1", ["minutes"]),
    ("f1", ["seconds"]),
    ("f1", ["milliseconds"]),
    ("f1", ["microseconds"]),
    ("f1", ["x"]),
    ("f2", [" "]),
    ("f3", [" ", "minutes"]),
    ("f3", ["T", "auto"]),
    ("f5", ["a"]),
    ("f5", ["b"]),
    ("f5", ["c"]),
    ("f6", ["a"]),
    ("f6", ["b"]),
    ("f7", ["abc"]),
    ("f8", [True]),
    ("f8", ["s"]),
    ("f8", [1.5]),
]
