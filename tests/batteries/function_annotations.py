"""`__annotations__` of functions: a dict of what the annotations name."""

import functools
import inspect


class Unit:
    def scaled(self, by: int, other: "Unit" = None) -> "Unit":
        return self

    @staticmethod
    def of(text: str) -> bool:
        return bool(text)


def add(a: int, /, b: Unit, *rest: str, flag: bool = False, **more: float) -> Unit:
    return b


def plain(a, b):
    return a


KINDS = {}


def example(func):
    KINDS[func.__name__] = func.__annotations__["return"]
    return func


@example
def small() -> Unit:
    return Unit()


@example
def count(n: int) -> int:
    return n


def names(notes):
    return {k: v if v is None or isinstance(v, str) else v.__name__ for k, v in notes.items()}


def test_function():
    return names(add.__annotations__), list(add.__annotations__)


def test_plain():
    return plain.__annotations__, "a" in add.__annotations__, "c" in add.__annotations__


def test_methods():
    return names(Unit.scaled.__annotations__), names(Unit.of.__annotations__)


def test_bound():
    return names(Unit().scaled.__annotations__)


def test_kinds():
    return {k: v.__name__ for k, v in KINDS.items()}, KINDS["small"] is Unit


def test_one_dict():
    return add.__annotations__ is add.__annotations__


def test_changed_in_the_run():
    count.__annotations__["n"] = Unit
    try:
        return names(count.__annotations__), inspect.signature(count).parameters["n"].annotation.__name__
    finally:
        count.__annotations__["n"] = int


def test_missing(name):
    try:
        return add.__annotations__[name].__name__
    except KeyError as e:
        return repr(e)


def test_result_is(kind):
    f = {"small": small, "count": count}[kind]
    return issubclass(f.__annotations__["return"], Unit)


def test_items():
    return [k for k, v in add.__annotations__.items() if v is Unit]


def test_wrapped():
    @functools.wraps(add)
    def inner(*args):
        return add(*args)

    return inner.__name__


CASES = [
    ("test_function", []),
    ("test_plain", []),
    ("test_methods", []),
    ("test_bound", []),
    ("test_kinds", []),
    ("test_one_dict", []),
    ("test_changed_in_the_run", []),
    ("test_missing", ["a"]),
    ("test_missing", ["z"]),
    ("test_result_is", ["small"]),
    ("test_result_is", ["count"]),
    ("test_items", []),
    ("test_wrapped", []),
]
