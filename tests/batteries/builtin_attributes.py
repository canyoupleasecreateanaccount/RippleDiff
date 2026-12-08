"""Attributes builtin types do not have raise CPython's AttributeError."""


def missing(x):
    return x.key


def missing_shape(x):
    return x.shape


def present_then_missing(x):
    first = x.upper() if isinstance(x, str) else x
    return first.missing_attribute


def method_missing(x):
    return x.get("a")


def numbered(xs):
    return list(enumerate(xs, start=1))


def first_even(xs):
    return next(x for x in xs if x % 2 == 0)


def first_or_none(xs):
    return next((x * 2 for x in xs), None)


CASES = [
    ("missing", [1]),
    ("missing", [1.5]),
    ("missing", [None]),
    ("missing", [True]),
    ("missing", ["abc"]),
    ("missing", [[1, 2]]),
    ("missing", [{"a": 1}]),
    ("missing", [(1, 2)]),
    ("missing_shape", ["x"]),
    ("missing_shape", [0]),
    ("present_then_missing", ["abc"]),
    ("present_then_missing", [3]),
    ("method_missing", ["abc"]),
    ("method_missing", [[1]]),
    ("method_missing", [(1,)]),
    ("method_missing", [{"a": 2}]),
    ("numbered", [["a", "b"]]),
    ("first_even", [[1, 2, "a"]]),
    ("first_even", [[1, 3]]),
    ("first_or_none", [[]]),
    ("first_or_none", [[4, 5]]),
]
