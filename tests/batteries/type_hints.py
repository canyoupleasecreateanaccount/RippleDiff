"""`typing.get_type_hints` of functions and classes."""

from __future__ import annotations

import dataclasses
import typing
from typing import TYPE_CHECKING, Any, Dict, List, Optional, get_type_hints

if TYPE_CHECKING:
    from decimal import Decimal


class Goal:
    exit_code: int


class Lint(Goal):
    name: str
    exit_code: bool


class Request:
    pass


@dataclasses.dataclass
class Options:
    level: int
    name: "str"
    parent: Request = None


def run(request: Request, /, count: int, *names: str, flag: "bool" = False, **more: int) -> Lint:
    return Lint()


def nothing(a, b=1) -> None:
    return None


def bare(a, b):
    return a


def price(amount: Decimal) -> int:
    return 1


def rows(items: List[int], by: Optional[Dict[str, Any]] = None) -> int:
    return len(items)


RULES = {}


def rule(func):
    hints = get_type_hints(func)
    result = hints.get("return")
    if not isinstance(result, type):
        raise TypeError(f"{func.__name__} has no result")
    kinds = []
    for name, hint in hints.items():
        if name == "return":
            continue
        if not isinstance(hint, type):
            raise TypeError(f"{name} is no type")
        kinds.append((name, hint.__name__))
    RULES[func.__name__] = (result.__name__, issubclass(result, Goal), kinds)
    return func


@rule
def lint(request: Request, count: int) -> Lint:
    return Lint()


@rule
def size(request: Request) -> int:
    return 3


def names_of(f):
    return {k: v.__name__ for k, v in get_type_hints(f).items()}


def test_function():
    return names_of(run), list(typing.get_type_hints(run))


def test_none_is_its_type():
    return get_type_hints(nothing)["return"] is type(None), len(get_type_hints(nothing))


def test_no_annotations():
    return get_type_hints(bare)


def test_class_with_bases():
    return names_of(Lint), list(get_type_hints(Lint))


def test_dataclass():
    return names_of(Options)


def test_result_of_goal(kind):
    f = {"run": run, "rows": rows, "nothing": nothing}[kind]
    hint = get_type_hints(f)["return"]
    return issubclass(hint, Goal), hint is int


def test_rules():
    return RULES


def test_rule_without_result():
    try:
        return rule(bare)
    except TypeError as e:
        return str(e)


def test_method():
    class Local:
        def go(self, x: int) -> "Goal":
            return x

    return names_of(Local.go)


CASES = [
    ("test_function", []),
    ("test_none_is_its_type", []),
    ("test_no_annotations", []),
    ("test_class_with_bases", []),
    ("test_dataclass", []),
    ("test_result_of_goal", ["run"]),
    ("test_result_of_goal", ["rows"]),
    ("test_result_of_goal", ["nothing"]),
    ("test_rules", []),
    ("test_rule_without_result", []),
    ("test_method", []),
]
