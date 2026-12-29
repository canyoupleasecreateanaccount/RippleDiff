"""Validators, options and methods of pydantic models (needs the `pydantic` package, version 2)."""

from typing import Annotated, Any, ClassVar, List, Optional

from pydantic import (
    AfterValidator,
    BaseModel,
    BeforeValidator,
    ConfigDict,
    Field,
    PrivateAttr,
    ValidationError,
    ValidationInfo,
    computed_field,
    field_validator,
    model_validator,
)


def told(e):
    return [(x["type"], x["loc"], x["msg"]) for x in e.errors()]


def split(v):
    if isinstance(v, str):
        return [x.strip() for x in v.split(",")]
    return v


def short(v):
    if len(v) > 5:
        raise ValueError(f"{v!r} is too long")
    return v


class Checked(BaseModel):
    name: str
    size: int = 1
    tags: List[str] = []
    total: Optional[int] = None

    @field_validator("name")
    @classmethod
    def lower(cls, v):
        assert v != "bad", "a bad name"
        return v.lower()

    @field_validator("tags", mode="before")
    @classmethod
    def from_text(cls, v):
        return split(v)

    @field_validator("size", "total")
    def positive(cls, v, info):
        if v is not None and v < 0:
            raise ValueError(f"{info.field_name} must be positive")
        return v

    @field_validator("total")
    @classmethod
    def fits(cls, v, info: ValidationInfo):
        if v is None:
            return info.data.get("size", 0) * 2
        return v + info.data.get("size", 100)


def checked(name, size, tags):
    try:
        c = Checked(name=name, size=size, tags=tags, total=size)
        return c.name, c.size, c.tags, c.total
    except ValidationError as e:
        return told(e)


def defaults(name):
    c = Checked(name=name)
    return c.total, c.size


def not_checked(name):
    try:
        return Checked(name=name, total=None).total
    except ValidationError as e:
        return e.error_count()


class Marked(BaseModel):
    words: Annotated[List[str], BeforeValidator(split)]
    key: Annotated[str, AfterValidator(short), AfterValidator(str.upper)] = "key"

    @field_validator("words")
    @classmethod
    def some(cls, v):
        return v or ["none"]


def marked(words, key):
    try:
        m = Marked(words=words, key=key)
        return m.words, m.key
    except ValidationError as e:
        return told(e)


class Whole(BaseModel):
    low: int
    high: int = 10
    _calls: int = PrivateAttr(default=0)
    _seen: list = PrivateAttr(default_factory=list)

    @model_validator(mode="before")
    @classmethod
    def from_pair(cls, data: Any):
        if isinstance(data, dict) and "pair" in data:
            low, high = data["pair"]
            return {"low": low, "high": high}
        return data

    @model_validator(mode="after")
    def ordered(self):
        if self.low > self.high:
            raise ValueError("low is above high")
        self._seen.append(self.low)
        return self

    def model_post_init(self, context):
        self._calls += 1

    def count(self):
        return self._calls, self._seen


def whole(a, b):
    try:
        w = Whole(low=a, high=b)
        return w.low, w.high, w.count(), w
    except ValidationError as e:
        return told(e)


def paired(a, b):
    try:
        w = Whole(pair=(a, b))
        return w.low, w.high
    except ValidationError as e:
        return told(e)


class Strict(BaseModel):
    model_config = ConfigDict(extra="forbid", frozen=True, str_strip_whitespace=True)

    name: str = Field(alias="Name")
    size: int = 1


def strict(**given):
    try:
        s = Strict(**given)
        return s.name, s.size
    except ValidationError as e:
        return told(e)


def with_name(name):
    return strict(Name=name)


def by_field_name(name):
    return strict(name=name)


def with_more(name):
    return strict(Name=name, other=1)


def frozen(name):
    s = Strict(Name=name)
    try:
        s.size = 3
    except ValidationError as e:
        return told(e), hash(s) == hash(Strict(Name=name))


class Loose(BaseModel):
    model_config = {"extra": "allow", "populate_by_name": True, "validate_assignment": True}

    name: str = Field("x", alias="Name", max_length=3)
    size: int = 1

    @field_validator("size")
    @classmethod
    def even(cls, v):
        return v - v % 2


def loose(name, more):
    a = Loose(name=name, more=more)
    return a.name, a.more, a, a.model_dump(), a.model_dump(by_alias=True)


def assigned(v):
    a = Loose()
    try:
        a.size = v
        return a.size
    except ValidationError as e:
        return told(e), a.size


class Classic(BaseModel):
    class Config:
        str_max_length = 5
        extra = "forbid"

    name: str = "abc"


def classic(name):
    try:
        return Classic(name=name).name
    except ValidationError as e:
        return told(e)


class Child(Checked):
    size: int = 7
    extra: str = "e"

    @field_validator("name")
    @classmethod
    def lower(cls, v):
        return v.upper()


def child(name):
    c = Child(name=name)
    return c, list(c), c.model_dump()


class Point(BaseModel):
    x: int
    y: int = 0

    @computed_field
    @property
    def total(self) -> int:
        return self.x + self.y

    def moved(self, by):
        return self.model_copy(update={"x": self.x + by})


class Line(BaseModel):
    start: Point
    end: Optional[Point] = None
    names: dict = {}


def text(x):
    p = Point(x=x)
    return repr(p), str(p), f"{p}", p == Point(x=x, y=0), p == Point(x=x, y=1), p != Point(x=x)


def dumped(x):
    line = Line(start=Point(x=x), names={"a": Point(x=1)})
    return (
        line.model_dump(),
        line.model_dump(exclude_none=True),
        line.model_dump(exclude_unset=True),
        line.model_dump(include={"end"}),
        line.model_dump(exclude={"start", "names"}),
        line.model_dump(exclude_defaults=True),
    )


def as_text(x):
    line = Line(start=Point(x=x))
    return line.model_dump_json(), Point(x=x).model_dump_json(indent=2)


def copied(x):
    p = Point(x=x)
    q = p.moved(2)
    return p.x, q.x, q.total, q == p, q


def unknown_name(x):
    p = Point(x=x)
    try:
        p.z = 1
    except ValueError as e:
        return str(e)


def lacks(x):
    return Point(x=x).z


def unchecked(v):
    p = Point(x=1)
    p.x = v
    return p.x


def given(x):
    p, q = Point(x=x), Point(x=x, y=2)
    p.y = 4
    return sorted(p.model_fields_set), sorted(q.model_fields_set)


def validated(x):
    p = Point.model_validate({"x": x})
    return p, Point.model_validate(p) is p


def refused(v):
    try:
        return Point.model_validate(v)
    except ValidationError as e:
        return told(e)


def from_json(text):
    try:
        return Point.model_validate_json(text)
    except ValidationError as e:
        return [x["type"] for x in e.errors()]


def built(x):
    p = Point.model_construct(x=x)
    return p.x, p.y


def is_model(x):
    p = Point(x=x)
    return isinstance(p, BaseModel), isinstance(p, Point), issubclass(Point, BaseModel)


def hashed(x):
    return {Point(x=x)}


def shares(x):
    p = Point(x=x)
    line = Line(start=p)
    p.x += 1
    return line.start is p, line.start.x


class Bounded(BaseModel):
    n: int = Field(1, le=5)
    k: int = 2
    KIND: ClassVar[str] = "b"


def on_the_class(name):
    try:
        return getattr(Bounded, name)
    except AttributeError as e:
        return str(e)


def class_has(name):
    return hasattr(Bounded, name), hasattr(Bounded(), name)


CASES = [
    ("on_the_class", ["n"]),
    ("on_the_class", ["k"]),
    ("on_the_class", ["KIND"]),
    ("class_has", ["n"]),
    ("class_has", ["k"]),
    ("class_has", ["KIND"]),
    ("class_has", ["none"]),
    ("checked", ["Ab", 2, "a, b"]),
    ("checked", ["Ab", 2, ["a"]]),
    ("checked", ["bad", 2, ["a"]]),
    ("checked", ["bad", -2, 5]),
    ("checked", ["a", "x", []]),
    ("defaults", ["A"]),
    ("not_checked", ["A"]),
    ("not_checked", ["bad"]),
    ("marked", ["a,b", "k"]),
    ("marked", ["", "longer"]),
    ("marked", [[], "abc"]),
    ("marked", [3, "abc"]),
    ("whole", [1, 2]),
    ("whole", [3, 2]),
    ("whole", ["a", 2]),
    ("paired", [1, 2]),
    ("paired", [1, "b"]),
    ("with_name", [" ab "]),
    ("with_name", [5]),
    ("by_field_name", ["ab"]),
    ("with_more", ["ab"]),
    ("frozen", ["ab"]),
    ("loose", ["ab", [1]]),
    ("assigned", [5]),
    ("assigned", ["x"]),
    ("classic", ["abcdef"]),
    ("classic", ["abc"]),
    ("child", ["ab"]),
    ("text", [1]),
    ("dumped", [1]),
    ("as_text", [1]),
    ("copied", [1]),
    ("unknown_name", [1]),
    ("lacks", [1]),
    ("unchecked", ["a"]),
    ("given", [1]),
    ("validated", [1]),
    ("refused", [{}]),
    ("refused", [3]),
    ("refused", [{"x": 1, "y": None}]),
    ("from_json", ['{"x": 1}']),
    ("from_json", ['{"x": "q"}']),
    ("from_json", ["{"]),
    ("built", ["a"]),
    ("is_model", [1]),
    ("hashed", [1]),
    ("shares", [1]),
]
