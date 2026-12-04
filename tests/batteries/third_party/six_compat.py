"""The six compatibility package on Python 3 (needs the `six` package)."""

import six
from six import ensure_str, string_types


def binary(x):
    try:
        return six.ensure_binary(x)
    except TypeError as e:
        return str(e)


def text(x):
    return ensure_str(six.ensure_binary(x)), six.ensure_text(x)


def kinds(x):
    return isinstance(x, string_types), isinstance(x, six.text_type), six.PY3, six.PY2


def items(n):
    d = {"a": n, "b": n + 1}
    return sorted(six.iteritems(d)), list(six.iterkeys(d)), sum(six.itervalues(d))


def latin(x):
    return six.b(x), six.u(x)


CASES = [
    ("binary", ["héllo"]),
    ("binary", [3]),
    ("text", ["abc"]),
    ("kinds", ["s"]),
    ("kinds", [3]),
    ("items", [2]),
    ("latin", ["abc"]),
]
