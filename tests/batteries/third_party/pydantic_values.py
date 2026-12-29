"""What the fields of pydantic models make of the values they are given (needs the `pydantic` package, version 2)."""

import enum
from typing import Annotated, Any, Dict, List, Literal, Optional, Set, Tuple, Union

from pydantic import BaseModel, Field, ValidationError


class Kind(str, enum.Enum):
    TRAIN = "train"
    BUS = "bus"


class Level(enum.IntEnum):
    LOW = 1
    HIGH = 2


class Leg(BaseModel):
    stop: str
    minutes: int = 5


class Values(BaseModel):
    text: Optional[str] = None
    whole: Optional[int] = None
    number: Optional[float] = None
    flag: Optional[bool] = None
    kind: Optional[Kind] = None
    level: Optional[Level] = None
    mode: Literal["all", "train", 3] = "all"
    whatever: Any = None
    leg: Optional[Leg] = None
    legs: List[Leg] = []
    names: list[str] = []
    counts: Dict[str, int] = {}
    pair: Optional[Tuple[int, str]] = None
    many: tuple[int, ...] = ()
    unique: Set[int] = set()
    plain: list = []
    table: dict = {}
    either: Union[int, str] = 0
    late: int | None = None


def told(e):
    return [(x["type"], x["loc"], x["msg"]) for x in e.errors()]


def value(name, v):
    try:
        r = getattr(Values(**{name: v}), name)
        return type(r).__name__, r
    except ValidationError as e:
        return told(e)


def encoded(name, text):
    return value(name, text.encode())


def is_kept(name, v):
    return getattr(Values(**{name: v}), name) is v


class Bounds(BaseModel):
    size: int = Field(3, ge=1, le=10)
    ratio: float = Field(default=0.5, gt=0, lt=1)
    step: int = Field(default=5, multiple_of=5)
    name: str = Field("abc", min_length=2, max_length=4)
    code: str = Field("a1", pattern=r"^[a-z]\d$")
    tags: list[str] = Field(default_factory=list, max_length=2)
    some: Annotated[int, Field(gt=2)] = 4
    more: Annotated[Optional[str], Field(max_length=2)] = None


def bound(name, v):
    try:
        return getattr(Bounds(**{name: v}), name)
    except ValidationError as e:
        return told(e)


def limits(v):
    try:
        return Bounds(size=v)
    except ValidationError as e:
        return [(x["ctx"], x["input"]) for x in e.errors()]


class Order(BaseModel):
    number: int
    title: str
    leg: Leg


def missing(a, b):
    try:
        if a and b:
            return Order(number=a, title=b, leg=Leg(stop="x"))
        if a:
            return Order(number=a)
        return Order()
    except ValidationError as e:
        return told(e), e.error_count(), e.title


def nested(stop):
    try:
        order = Order(number="1", title="t", leg={"stop": stop})
        return order.leg.stop, order.leg.minutes, order.number + 1
    except ValidationError as e:
        return told(e)


def caught(v):
    try:
        return Order(number=v, title="t", leg=Leg(stop="x")).number
    except ValueError as e:
        return isinstance(e, ValidationError), type(e).__name__


def positional(v):
    return Leg(v)


def fresh(v):
    a, b = Values(), Values()
    a.names.append(v)
    a.counts[v] = 1
    return a.names, b.names, a.counts, b.counts, Values().names


CASES = [
    ("value", ["text", "a"]),
    ("value", ["text", 1]),
    ("encoded", ["text", "ab"]),
    ("encoded", ["whole", "12"]),
    ("encoded", ["flag", "true"]),
    ("value", ["whole", 3]),
    ("value", ["whole", True]),
    ("value", ["whole", 3.0]),
    ("value", ["whole", 3.5]),
    ("value", ["whole", "12"]),
    ("value", ["whole", " 12 "]),
    ("value", ["whole", "1_000"]),
    ("value", ["whole", "12.0"]),
    ("value", ["whole", "1.5"]),
    ("value", ["whole", "x"]),
    ("value", ["whole", ""]),
    ("value", ["whole", "+5"]),
    ("value", ["whole", "007"]),
    ("value", ["whole", "1__0"]),
    ("value", ["whole", "12."]),
    ("value", ["whole", [1]]),
    ("value", ["whole", None]),
    ("value", ["number", 1]),
    ("value", ["number", True]),
    ("value", ["number", "1.5"]),
    ("value", ["number", " 1e3 "]),
    ("value", ["number", "x"]),
    ("value", ["number", "1_0.5"]),
    ("value", ["number", []]),
    ("value", ["flag", 1]),
    ("value", ["flag", 0]),
    ("value", ["flag", 2]),
    ("value", ["flag", 1.0]),
    ("value", ["flag", 0.5]),
    ("value", ["flag", "yes"]),
    ("value", ["flag", "NO"]),
    ("value", ["flag", " true"]),
    ("value", ["flag", "t"]),
    ("value", ["flag", []]),
    ("value", ["kind", "train"]),
    ("value", ["kind", "plane"]),
    ("value", ["kind", 1]),
    ("value", ["level", 1]),
    ("value", ["level", "2"]),
    ("value", ["level", 3]),
    ("value", ["mode", "train"]),
    ("value", ["mode", 3]),
    ("value", ["mode", "bus"]),
    ("value", ["mode", "3"]),
    ("value", ["whatever", [1, "a"]]),
    ("value", ["leg", {"stop": "x"}]),
    ("value", ["leg", {"stop": "x", "minutes": "7", "other": 1}]),
    ("value", ["leg", {"minutes": "q"}]),
    ("value", ["leg", 5]),
    ("value", ["leg", None]),
    ("value", ["legs", [{"stop": "a"}, {"stop": "b"}]]),
    ("value", ["legs", [{"stop": "a"}, {}, {"stop": 1}]]),
    ("value", ["names", ["a", "b"]]),
    ("value", ["names", ("a", "b")]),
    ("value", ["names", "ab"]),
    ("value", ["names", {"a": 1}]),
    ("value", ["names", None]),
    ("value", ["names", ["a", 1, None]]),
    ("value", ["counts", {"a": "1"}]),
    ("value", ["counts", {"a": "x", "b": 2, 3: 4}]),
    ("value", ["counts", [["a", 1]]]),
    ("value", ["pair", (1, "a")]),
    ("value", ["pair", ["2", "a"]]),
    ("value", ["pair", (1,)]),
    ("value", ["pair", (1, "a", 2)]),
    ("value", ["pair", "ab"]),
    ("value", ["many", [1, "2"]]),
    ("value", ["many", [1, "z"]]),
    ("value", ["unique", [1, "1"]]),
    ("value", ["unique", "ab"]),
    ("value", ["plain", (1, "a")]),
    ("value", ["plain", 1]),
    ("value", ["table", {"a": 2}]),
    ("value", ["table", [1]]),
    ("value", ["either", 1]),
    ("value", ["either", "1"]),
    ("value", ["either", "a"]),
    ("value", ["late", None]),
    ("value", ["late", "5"]),
    ("value", ["late", "a"]),
    ("is_kept", ["whatever", [1]]),
    ("is_kept", ["names", ["a"]]),
    ("is_kept", ["plain", [1]]),
    ("is_kept", ["table", {"a": 1}]),
    ("bound", ["size", 1]),
    ("bound", ["size", 0]),
    ("bound", ["size", 11]),
    ("bound", ["size", "11"]),
    ("bound", ["ratio", 0]),
    ("bound", ["ratio", 1]),
    ("bound", ["ratio", 0.25]),
    ("bound", ["step", 10]),
    ("bound", ["step", 7]),
    ("bound", ["name", "a"]),
    ("bound", ["name", "abcde"]),
    ("bound", ["name", "abcd"]),
    ("bound", ["code", "b2"]),
    ("bound", ["code", "b"]),
    ("bound", ["tags", ["a", "b", "c"]]),
    ("bound", ["tags", ["a"]]),
    ("bound", ["some", 2]),
    ("bound", ["some", 3]),
    ("bound", ["more", "abc"]),
    ("bound", ["more", None]),
    ("limits", [5]),
    ("limits", [50]),
    ("missing", [1, "a"]),
    ("missing", [1, ""]),
    ("missing", [0, ""]),
    ("nested", ["x"]),
    ("nested", [4]),
    ("caught", [1]),
    ("caught", ["a"]),
    ("positional", ["a"]),
    ("fresh", ["a"]),
]
