"""The class, module and hash of builtin values; `%` with objects that have
`__str__` and `__repr__`; `del` of slices and through `__delitem__`;
modules imported by name; exceptions of `json.loads` caught as ValueError
and as their own class; comparisons of nested sequences."""

import collections
import contextlib
import datetime
import decimal
import importlib
import json


class Shown:
    def __str__(self):
        return "A!"

    def __repr__(self):
        return "<A>"


class Same:
    def __hash__(self):
        return 7


class Plain:
    pass


class Store:
    def __init__(self):
        self.d = {}

    def __setitem__(self, k, v):
        self.d[k] = v

    def __delitem__(self, k):
        del self.d[k]

    def __getitem__(self, k):
        return self.d[k]


class once:
    def __init__(self, func):
        self.func = func
        self.__name__ = func.__name__

    def __get__(self, obj, type=None):
        if obj is None:
            return self
        v = self.func(obj)
        setattr(obj, self.__name__, v)
        return v


class Counted:
    n = 0

    @once
    def x(self):
        self.n += 1
        return self.n + 10


def percent_objects(k):
    return ["%s and %d" % (Shown(), k), "%r" % Shown(), "%s" % (Shown(),)]


def percent_mapping(k):
    return "%(a)s-%(b)d" % {"a": Shown(), "b": k}


def percent_wrong_kind(k):
    return "%d" % "x"


def percent_too_few(k):
    return "%s %s" % (1,)


def percent_too_many(k):
    return "%s" % (1, 2)


def delete_slices(k):
    out = []
    for cut in (
        slice(1, 3),
        slice(None, None, 3),
        slice(None, -4),
        slice(8, 2),
        slice(None, None, -2),
    ):
        x = list(range(10))
        del x[cut]
        out.append(x)
    return out


def delete_wrong_key(k):
    x = [1, 2, 3]
    del x["a"]


def delete_from_tuple(k):
    x = (1, 2)
    try:
        del x[0]
    except TypeError as e:
        return type(e).__name__


def delete_by_method(k):
    s = Store()
    s["a"] = 1
    s["b"] = k
    del s["a"]
    return s.d


def computed_once(k):
    p = Counted()
    return [p.x, p.x, p.n]


def import_by_name(k):
    whole = __import__("os.path", fromlist=["join"])
    return [
        whole.join("a", "b"),
        importlib.import_module("collections").OrderedDict.__name__,
        __import__("json").loads("[1]"),
    ]


def hashes(k):
    return (
        hash(5),
        hash(-1),
        hash(True),
        hash(Same()),
        hash("a") == hash("a"),
        hash((1, "x")) == hash((1, "x")),
    )


def classes_of_values(k):
    r = []
    for x in (None, 1, 1.5, "a", [1], (1,), {}, {1}, b"x", True, len, KeyError("x")):
        r.append((x.__class__.__name__, type(x).__module__, x.__class__ is type(x)))
    return r


def modules_of_values(k):
    values = (
        datetime.date(2020, 1, 1),
        collections.OrderedDict(),
        decimal.Decimal(1),
        ValueError("x"),
        Plain(),
    )
    return [type(x).__module__ == __name__ or type(x).__module__ for x in values]


def with_a_number(k):
    try:
        with 5:
            pass
    except (TypeError, AttributeError) as e:
        return type(e).__name__


def json_errors(k):
    r = []
    try:
        json.loads("x")
    except ValueError as e:
        r.append(type(e).__name__)
    try:
        json.loads("x")
    except (KeyError, json.decoder.JSONDecodeError) as e:
        r.append((e.__class__.__qualname__, isinstance(e, ValueError)))
    with contextlib.suppress(json.JSONDecodeError):
        r = json.loads("{")
    with contextlib.suppress(ValueError):
        r = json.loads("{")
    return r


def raised_again(k):
    try:
        json.loads("x")
    except ValueError as e:
        try:
            raise
        except json.JSONDecodeError as e2:
            return e2 is e, type(e2).__module__


def nested_order(k):
    s = {(1, 2), (1, 2), (2, 1)}
    s.discard((2, 1))
    a = [[2, "b"], [1, "c"], [1, "a"]]
    a.sort()
    a.remove([1, "c"])
    return (
        len(s),
        a,
        sorted(a, reverse=True),
        max(a),
        min((3, 1), (2, 5)),
        a.index([2, "b"]),
        [1, "a"] in a,
    )


def no_keywords(k):
    try:
        return {"a": k}.get("a", default=1)
    except TypeError as e:
        return type(e).__name__


def update_by_keyword(k):
    d = {"a": k}
    d.update(b=1)
    return d


def no_matrix_product(k):
    return k @ 2


CASES = [
    ("percent_objects", [3]),
    ("percent_mapping", [3]),
    ("percent_wrong_kind", [3]),
    ("percent_too_few", [3]),
    ("percent_too_many", [3]),
    ("delete_slices", [3]),
    ("delete_wrong_key", [3]),
    ("delete_from_tuple", [3]),
    ("delete_by_method", [3]),
    ("computed_once", [3]),
    ("import_by_name", [3]),
    ("hashes", [3]),
    ("classes_of_values", [3]),
    ("modules_of_values", [3]),
    ("with_a_number", [3]),
    ("json_errors", [3]),
    ("raised_again", [3]),
    ("nested_order", [3]),
    ("no_keywords", [3]),
    ("update_by_keyword", [3]),
    ("no_matrix_product", [3]),
]
