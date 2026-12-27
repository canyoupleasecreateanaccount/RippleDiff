"""`__new__`, `__setattr__` and `__getattr__`, attributes changed on classes,
exceptions with their own `__init__` and `__new__`, options of
`@dataclass`, generic bases."""

from dataclasses import KW_ONLY, dataclass, field
from typing import Generic, List, TypeVar

T = TypeVar("T")


class Single:
    _instance = None
    count = 0

    def __new__(cls, *args, **kwargs):
        if cls._instance is None:
            cls._instance = super().__new__(cls)
        return cls._instance

    def __init__(self, x=1):
        self.x = x
        Single.count += 1


def t_single(k: int):
    a = Single(3)
    b = Single(4)
    r = (a is b, a.x, b.x, Single.count, a.count)
    return r, k


class Point:
    def __new__(cls, x, y):
        self = object.__new__(cls)
        self.x = x
        self.y = y
        return self

    def __repr__(self):
        return "P(%s, %s)" % (self.x, self.y)


class Point3(Point):
    def __new__(cls, x, y, z):
        self = super().__new__(cls, x, y)
        self.z = z
        return self


def t_new(k: int):
    p = Point3(1, 2, 3)
    r = (p.x, p.y, p.z, repr(p), type(p).__name__)
    return r, k


class Factory:
    def __new__(cls, kind):
        if kind == "s":
            return "text"
        return super().__new__(cls)

    def __init__(self, kind):
        self.kind = kind


def t_factory(k: int):
    r = (Factory("s"), Factory("t").kind)
    return r, k


class Frozen:
    def __init__(self, a):
        object.__setattr__(self, "a", a)

    def __setattr__(self, name, value):
        raise AttributeError("immutable")


def t_frozen(k: int):
    f = Frozen(5)
    try:
        f.a = 6
        r = "set"
    except AttributeError as e:
        r = (str(e), f.a)
    return r, k


class Attrs:
    def __init__(self):
        self.__dict__["data"] = {}

    def __setattr__(self, name, value):
        self.data[name] = value

    def __getattr__(self, name):
        if name in self.data:
            return self.data[name]
        raise AttributeError(name)

    def __delattr__(self, name):
        del self.data[name]


def t_attrs(k: int):
    a = Attrs()
    a.x = 1
    a.y = 2
    del a.x
    r = (a.data, hasattr(a, "x"), a.y)
    return r, k


class Upper:
    def __setattr__(self, name, value):
        super().__setattr__(name, value.upper())


def t_upper(k: int):
    u = Upper()
    u.a = "abc"
    setattr(u, "b", "def")
    r = (u.a, u.b)
    return r, k


class Base:
    registry = {}
    limit = 10

    def __init__(self, a):
        self.a = a


class Child(Base):
    def __init__(self, a, b):
        Base.__init__(self, a)
        object.__init__(self)
        self.b = b


def t_baseinit(k: int):
    c = Child(1, 2)
    Child.limit = 20
    r = (c.a, c.b, c.limit, Base(1).limit, Base.limit, Child.limit)
    return r, k


class MyError(ValueError):
    def __init__(self, msg, code):
        ValueError.__init__(self, msg)
        self.code = code


class NewError(Exception):
    def __new__(cls, msg):
        self = Exception.__new__(cls, msg)
        self.extra = 1
        return self


def t_error(k: int):
    e = MyError("bad", 3)
    n = NewError("x")
    r = (str(e), e.args, e.code, n.args, n.extra)
    return r, k


class Bad:
    def __new__(cls, x):
        return super().__new__(cls, x)


@dataclass(slots=True)
class Slot:
    a: int
    b: int = 2


@dataclass(kw_only=True)
class Kw:
    a: int
    b: int = 2


@dataclass
class Kw2:
    a: int
    _: KW_ONLY
    b: int = 5
    c: List[int] = field(default_factory=list, kw_only=True)
    d: int = field(default=7, init=False)


@dataclass(repr=False)
class NoRepr:
    a: int


def t_dc(k: int):
    s = Slot(1)
    kw = Kw(a=1)
    k2 = Kw2(1, b=6)
    r = (s, kw, k2, s == Slot(1, 2), NoRepr(1).a, k2.d)
    return r, k


@dataclass
class Post:
    a: int
    total: int = field(init=False)

    def __post_init__(self):
        self.total = self.a * 2


def t_post(k: int):
    r = Post(4)
    return r, k


class Box(Generic[T]):
    def __init__(self, v: T):
        self.v = v


class IntBox(Box[int]):
    def twice(self):
        return self.v * 2


def t_generic(k: int):
    r = IntBox(4).twice()
    return r, k


@dataclass(frozen=True)
class Fr:
    a: int

    def __post_init__(self):
        object.__setattr__(self, "a", self.a + 1)


def t_fr(k: int):
    r = Fr(1)
    return r, k


def t_blank(k: int):
    b = Base.__new__(Base)
    b.a = 9
    c = object.__new__(Child)
    r = (b.a, hasattr(c, "a"), type(c).__name__)
    return r, k


class Counter:
    total = 0
    handler = None

    @classmethod
    def add(cls, n):
        cls.total += n
        return cls.total


def t_classaug(k: int):
    Counter.add(2)
    Counter.add(3)
    Counter.handler = len
    r = (Counter.total, Counter().total, Counter.handler("abc"))
    return r, k


def helper(self, x):
    return (self.a, x)


def t_patch(k: int):
    Base.extra = helper
    r = Base(3).extra(4)
    return r, k


CASES = [
    ("t_single", [3]),
    ("t_new", [3]),
    ("t_factory", [3]),
    ("t_frozen", [3]),
    ("t_attrs", [3]),
    ("t_upper", [3]),
    ("t_baseinit", [3]),
    ("t_error", [3]),
    ("t_dc", [3]),
    ("t_post", [3]),
    ("t_generic", [3]),
    ("t_fr", [3]),
    ("t_blank", [3]),
    ("t_classaug", [3]),
    ("t_patch", [3]),
]
