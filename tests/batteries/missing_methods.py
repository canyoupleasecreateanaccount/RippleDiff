"""Python looks for the method before it evaluates the arguments of the call."""

import collections
import dataclasses
import datetime
import decimal
import enum
import functools


class Color(enum.Enum):
    RED = 1


class Plain:
    size = 3

    def __init__(self):
        self.seen = []


@dataclasses.dataclass
class Item:
    name: str = "a"


class Table(dict):
    pass


Point = collections.namedtuple("Point", "x y")
LOG = []


def fail(text="argument"):
    LOG.append(text)
    raise ValueError(text)


def order(v):
    LOG.clear()
    try:
        return v.nope(fail())
    except (AttributeError, ValueError) as e:
        return type(e).__name__, str(e), list(LOG)


def keyword(v):
    LOG.clear()
    try:
        return v.nope(by=fail("keyword"), *fail("star"))
    except (AttributeError, ValueError) as e:
        return type(e).__name__, str(e), list(LOG)


def join_of(v, at):
    try:
        return v.join([str(at)][at])
    except (AttributeError, IndexError) as e:
        return type(e).__name__, str(e)


def formatted(n):
    return ("%d" % (n)).join(["a", "b"][n]) if n < 5 else (n,).join(["a", "b"][n])


def numbers():
    return [order(v) for v in (1, True, 1.5, 10**30, None)]


def containers():
    return [order(v) for v in ("a", b"a", bytearray(b"a"), [1], (1,), {1: 2}, {1}, frozenset({1}), range(3))]


def of_library():
    return [
        order(v)
        for v in (
            collections.deque(),
            collections.OrderedDict(),
            collections.Counter(),
            collections.defaultdict(list),
            decimal.Decimal(1),
            datetime.date(2024, 1, 2),
            datetime.timedelta(1),
            Point(1, 2),
        )
    ]


def of_classes():
    return [order(v) for v in (Color.RED, Plain(), Item(), Table(a=1), Color, Plain)]


def of_functions():
    return [order(v) for v in (fail, len, functools.partial(fail), Plain().seen.append)]


def of_iterators():
    return [order(v) for v in ((x for x in [1]), {}.items(), {}.keys(), zip([1]), map(str, [1]))]


def by_keyword():
    return [keyword(v) for v in (1, "a", [1], None, Plain(), Color.RED, len)]


def after_the_receiver():
    LOG.clear()
    try:
        fail("receiver").nope(fail())
    except ValueError as e:
        return str(e), list(LOG)


def not_callable():
    LOG.clear()
    try:
        Plain().size(fail())
    except (TypeError, ValueError) as e:
        return type(e).__name__, str(e), list(LOG)


def dunder(v):
    LOG.clear()
    try:
        return v.__nope__(fail())
    except (AttributeError, ValueError) as e:
        return type(e).__name__, str(e), list(LOG)


def dunders():
    return [dunder(v) for v in (1, "a", None, [1], 1.5, Plain())]


CASES = [
    ("join_of", [",", 0]),
    ("join_of", [",", 1]),
    ("join_of", [(1,), 0]),
    ("join_of", [(1,), 1]),
    ("join_of", [5, 1]),
    ("join_of", [None, 1]),
    ("formatted", [1]),
    ("formatted", [2]),
    ("formatted", [5]),
    ("numbers", []),
    ("containers", []),
    ("of_library", []),
    ("of_classes", []),
    ("of_functions", []),
    ("of_iterators", []),
    ("by_keyword", []),
    ("after_the_receiver", []),
    ("not_callable", []),
    ("dunders", []),
]
