"""Module-level compatibility code: version checks choose the Python 3
branch for aliases and constants, and `try: import ... except
ImportError:` takes the import that cannot fail."""

import os
import sys

PY2 = sys.version_info[0] == 2
PY3 = not PY2

if PY3:
    string_types = (str,)
    text_type = str
    integer_types = (int,)
else:
    string_types = (basestring,)  # noqa: F821
    text_type = unicode  # noqa: F821
    integer_types = (int, long)  # noqa: F821

if sys.version_info >= (3,):
    LABEL = "py3"
else:
    LABEL = "py2"

if sys.version_info[:2] >= (3, 6):
    ORDERED = True
else:
    ORDERED = False

try:
    import json
except ImportError:
    json = None

try:
    from collections.abc import Mapping
except ImportError:
    from collections import Mapping

try:
    from functools import reduce
except ImportError:
    reduce = None


def is_string(x):
    return isinstance(x, string_types)


def to_text(x):
    if isinstance(x, text_type):
        return x
    return text_type(x)


def is_int(x):
    return isinstance(x, integer_types)


def label():
    return LABEL, ORDERED, PY3


def dumps(x):
    return json.dumps(x)


def is_mapping(x):
    return isinstance(x, Mapping)


def total(xs):
    return reduce(lambda a, b: a + b, xs, 0)


def abc_direct(x):
    from collections.abc import Hashable, Iterable, Sequence, Sized

    return (
        isinstance(x, Sequence),
        isinstance(x, Iterable),
        isinstance(x, Hashable),
        isinstance(x, (Sized, int)),
    )


def abc_gen(n):
    from collections.abc import Iterator, Sized

    g = (i for i in range(n))
    return isinstance(g, Iterator), isinstance(g, Sized)


try:
    unicode_type = basestring  # noqa: F821
except NameError:
    unicode_type = str

COMPARABLE, CALLABLE, OTHER = range(3)
PAIR_A, PAIR_B = "x", 2
[LIST_A, LIST_B] = [1.5, None]


def compat_name(x):
    return isinstance(x, unicode_type)


def unpacked(x):
    return x == COMPARABLE, x < OTHER, CALLABLE, PAIR_A, PAIR_B, LIST_A, LIST_B


def version_checks(x):
    # Inside a function, decided for Python 3 as at module level.
    return (sys.version_info[0] == 3, sys.version_info < (3,), sys.version_info.major >= 3,
            sys.version_info[:2] >= (3, 6), x)


PYPY = hasattr(sys, "pypy_version_info")
WINDOWS = sys.platform.startswith("win") or (sys.platform == "cli" and os.name == "nt")
POSIX = os.name == "posix" and not PYPY


def describe(x):
    return "generic %d" % x


if PYPY:
    def describe(x):  # noqa: F811
        return "pypy %d" % x
elif WINDOWS:
    def describe(x):  # noqa: F811
        return "windows %d" % x


if sys.platform in ("win32", "cygwin"):
    def sep_name():
        return "backslash"
else:
    def sep_name():
        return "slash"


def platform_checks(x):
    return (describe(x), sep_name(), PYPY, WINDOWS, POSIX)


CASES = [
    ("is_string", ["a"]),
    ("is_string", [1]),
    ("to_text", [5]),
    ("to_text", ["s"]),
    ("is_int", [3]),
    ("is_int", [3.5]),
    ("label", []),
    ("dumps", [{"a": [1, 2]}]),
    ("is_mapping", [{"a": 1}]),
    ("is_mapping", [[1]]),
    ("total", [[1, 2, 3]]),
    ("abc_direct", ["s"]),
    ("abc_direct", [[1]]),
    ("abc_direct", [(1, 2)]),
    ("abc_direct", [{"a": 1}]),
    ("abc_direct", [3]),
    ("abc_direct", [None]),
    ("abc_gen", [3]),
    ("compat_name", ["s"]),
    ("compat_name", [1]),
    ("unpacked", [0]),
    ("unpacked", [2]),
    ("version_checks", [1]),
    ("platform_checks", [2]),
]
