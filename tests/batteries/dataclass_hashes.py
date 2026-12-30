"""What dataclasses are hashed by: `frozen`, `unsafe_hash`, unhashable fields."""
from collections.abc import Hashable
from dataclasses import dataclass, field


@dataclass(unsafe_hash=True)
class Key:
    a: int
    b: str = "x"
    seen: list = field(default_factory=list, compare=False)


@dataclass(unsafe_hash=True, eq=False)
class ById:
    a: int


@dataclass(frozen=True)
class Listed:
    items: list


@dataclass
class Plain:
    a: int


class Sub(Key):
    pass


def used(n):
    d = {Key(n): 1, Key(n, "y"): 2}
    d[Key(n)] = 3
    return len(d), d[Key(n, "y")], Key(n) in d, len({Sub(1), Sub(1), Key(1)}), len({ById(1), ById(1)})


def not_hashed(n):
    out = []
    for v in (Listed([n]), Plain(n), Listed((n,)), (1, Listed([n])), Key([n])):
        try:
            out.append(len({v}))
        except TypeError as e:
            out.append(str(e))
    return out


def asked(n):
    return [isinstance(v, Hashable) for v in (Key(n), Plain(n), Listed([n]), ById(n))]


CASES = [("used", [1]), ("not_hashed", [2]), ("asked", [3])]
