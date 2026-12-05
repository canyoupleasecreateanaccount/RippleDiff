import datetime
from dataclasses import dataclass
from decimal import Decimal
from enum import Enum
from typing import Dict, List, Literal, Mapping, NamedTuple, Optional, Sequence, SupportsFloat, SupportsInt, Tuple, Union

LIMIT = 10
Number = Union[int, float]


class Mode(Enum):
    FAST = "fast"
    SLOW = "slow"


@dataclass
class Item:
    name: str
    qty: int = 1
    price: float = 0.0


class Pair(NamedTuple):
    a: int
    b: str


def f_opt(x: Optional[int], y: "int | None" = None) -> int:
    if x is None:
        return -1
    return x + (y or 0) + LIMIT + 1


def f_union(v: Union[int, str], w: Number) -> str:
    if isinstance(v, str):
        return v.lower()
    return str(v * w)


def f_lists(xs: List[int], ys: Sequence[str], zs: list[float]) -> int:
    return len(xs) + len(ys) + len(zs) + (xs[-1] if xs else 0)


def f_dicts(d: Dict[str, int], m: Mapping[str, float], e: dict[int, str]) -> int:
    return sum(d.values()) + 1 + len(m) + len(e)


def f_tuples(t: Tuple[int, str], u: tuple[int, ...], v: tuple[()]) -> int:
    return t[0] - len(u) + len(v)


def f_literal(kind: Literal["a", "b", 3], flag: bool) -> str:
    return f"{kind}+{flag}"


def f_enum(mode: Mode, items: list[Item]) -> int:
    return len(items) * (3 if mode is Mode.FAST else 1)


def f_record(item: Item, pair: Pair) -> float:
    return item.qty * item.price - pair.a


def f_numbers(d: Decimal, n: SupportsInt, f: SupportsFloat, b: bytes) -> str:
    return f"{d}|{int(n)}|{float(f)}"


def f_dates(day: datetime.date, at: datetime.datetime, span: datetime.timedelta) -> int:
    return (day - span).day + at.hour


def f_str(name: str, sep: str = "-", count: int = 3) -> str:
    return sep.join([name] * (count + 1))


def f_floats(x: float, y: float = 1.5) -> float:
    return x / y if y > 0 else 0.0
