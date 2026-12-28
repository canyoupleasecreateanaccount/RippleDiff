"""`eval` of texts the run puts together, defaults that objects share, and
builtin types called without arguments."""
import functools
import re
from typing import Any, Dict, List, NamedTuple, Optional

CONTROL = re.compile(r"[\x00-\x08\ud800-\udfff]")
NOT = re.compile(r"[^\ud800-\udfff]+")
WIDE = re.compile(r"[\ud000-\ue100]")
ONE = re.compile(r"\ud801|b")


def of_sets(a, b):
    text = "{} & {}".format({1, 2, a}, {2, 3, b})
    return sorted(eval(text))


def numbers(a, op):
    return eval("(%r %s 2) * 3" % (a, op))


def named(text, a):
    return [eval(text, {"a": a, "b": [4, 5]}), eval(text, {"a": 1, "b": [6, 7]}, {"a": a})]


def compound(first, second):
    chunks = ["(", repr(set(first)), "-", repr(set(second)), ")", "|", "{9}"]
    return sorted(eval(" ".join(chunks)))


class State(NamedTuple):
    step: Optional[int] = None
    info: Dict[str, Any] = {}
    seen: List[int] = []

    def update(self, **changes):
        fields = self._asdict()
        fields.update(changes)
        return State(**fields)


def shared(n):
    a = State()
    b = State().update(step=n)
    a.info["n"] = n
    out = [list(a), list(b), a.info is b.info, a.seen is State().seen]
    a.info.clear()
    return out


def empty():
    return [float(), int(), str(), bool(), list(), dict(), tuple()]


def clean(text):
    return [
        CONTROL.sub("?", text),
        NOT.findall(text),
        bool(WIDE.search("\ue000")),
        ONE.sub("-", "abc"),
    ]


@functools.cache
def twice(n):
    return n * 2


class Counter:
    @functools.lru_cache
    def more(self, n):
        return n + 1


def cleared(n):
    before = twice(n)
    result = twice.cache_clear()
    Counter.more.cache_clear()
    clear = twice.cache_clear
    clear()
    return [before, result, twice(n), Counter().more(n)]


CASES = [
    ("of_sets", [3, 1]),
    ("of_sets", [5, 5]),
    ("numbers", [4, "+"]),
    ("numbers", [4.5, "**"]),
    ("numbers", ["ab", "*"]),
    ("numbers", ["ab", "+"]),
    ("numbers", [4, "+ +"]),
    ("numbers", [4, "+ *"]),
    ("named", ["a + b[1]", 3]),
    ("named", ["  b[a]", 1]),
    ("named", ["b[a]", 5]),
    ("named", ["a + c", 3]),
    ("named", ["a +", 3]),
    ("compound", [[1, 2], [2]]),
    ("shared", [3]),
    ("empty", []),
    ("clean", ["a\x01b"]),
    ("clean", ["a"]),
    ("cleared", [3]),
]
