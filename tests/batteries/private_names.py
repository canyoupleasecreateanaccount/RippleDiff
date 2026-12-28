"""Names a class makes its own: `__x` in the code of a class `C` is `_C__x`."""
import enum
from collections import namedtuple
from dataclasses import dataclass, field


class A:
    __kind = "a"

    def __init__(self, n):
        self.__v = n

    def a(self):
        return self.__v

    def kind(self):
        return self.__kind

    def __secret(self):
        return "A secret"

    def tell(self):
        return self.__secret()


class B(A):
    __kind = "b"

    def __init__(self, n):
        super().__init__(n)
        self.__v = n + 1

    def b(self):
        return self.__v

    def __secret(self):
        return "B secret"

    def tell_b(self):
        return self.__secret()


def both(n: int):
    b = B(n)
    return [b.a(), b.b(), b.kind(), b.tell(), b.tell_b()]


def names(n: int):
    b = B(n)
    return [sorted(vars(b)), b._A__v, b._B__v, b._A__secret(), hasattr(b, "__v"), getattr(b, "_A__v")]


def outside_read(n: int):
    a = A(n)
    a.__v = 7
    return [a.a(), a.__v, sorted(a.__dict__)]


@dataclass
class Ided:
    __id: str = field(default="k", init=False)

    @property
    def id(self):
        return self.__id

    @id.setter
    def id(self, value):
        self.__id = value


@dataclass
class Year(Ided):
    number: int
    __hidden: int = 3

    def total(self):
        return self.number + self.__hidden


@dataclass(frozen=True)
class Duo:
    __a: int
    b: int = 2


def year(n: int):
    y = Year(n)
    y.id = "z"
    return [y.id, y.total(), Year(n, 5).total(), y == Year(n)]


def shown(n: int):
    return [repr(Year(n)), repr(Duo(n)), Duo(n) == Duo(n, 2)]


def key(n: int):
    return [Year(n, _Year__hidden=9).total()]


class Media:
    __cache = None
    __count = 0

    def __new__(cls, *args, **kwargs):
        if not hasattr(cls, "__tmp"):
            cls.__tmp = [1]
        return super().__new__(cls)

    def __init__(self, n):
        self.n = n

    def path(self):
        return [self.__tmp, self.__cache, self.n]

    def count(self):
        Media.__count += 1
        self.__cache = self.n
        return [self.__count, self.__cache, Media.__cache]

    @classmethod
    def put(cls, v):
        cls.__cache = v
        return cls.__cache


def media(n: int):
    m = Media(n)
    return [m.path(), m.count(), m._Media__cache, hasattr(m, "__cache"), hasattr(m, "_Media__cache")]


def put(n: int):
    m = Media(n)
    Media.put(4)
    return [m.path(), Media._Media__cache]


class Color(enum.Enum):
    RED = 1
    __extra = 5
    BLUE = 2

    def __label(self):
        return self.name + str(self.__extra)

    def label(self):
        return self.__label()

    @classmethod
    def total(cls):
        return cls.__extra + len(cls)


class _Tone(enum.Enum):
    LOW = 1
    __odd = 9


def colors(n: int):
    return [c.label() for c in Color] + [Color.total(), hasattr(Color, "__extra"), Color._Color__extra, [t.name for t in _Tone]]


class Outer:
    __items = [1, 2]
    __twice = [x * 2 for x in __items]
    __first = __items[0]

    class __Inner:
        __v = 3

        def get(self):
            return [self.__v, type(self).__name__, type(self).__qualname__]

    def make(self):
        return self.__Inner().get() + self.__twice + [self.__first]

    def __f(self, __x=__first, *, __k=2):
        __y = __x + __k
        return [__y, __k]

    def call(self):
        return self.__f(4)[0]

    def spelled(self):
        return [self._Outer__f.__name__, Outer.__f.__qualname__, getattr(self, "_Outer__f")(1)[0]]

    @property
    def __p(self):
        return "p"

    def p(self):
        return self.__p + self._Outer__p

    @staticmethod
    def __s(a):
        return a + 1

    @classmethod
    def __c(cls, a):
        return cls.__s(a) + cls.__first

    def statics(self, a):
        return [self.__s(a), self.__c(a), Outer.__s(a), Outer.__c(a)]


class Sub(Outer):
    __first = 100

    def __f(self):
        return "sub"

    def own(self):
        return [self.__f(), self.__first, self.call(), self._Outer__f(2)[0]]


def nested(n: int):
    o = Outer()
    return [o.make(), o.call(), o.spelled(), o.p(), o.statics(n), Sub().own(), Sub().statics(1)]


class ___:
    __x = 1

    def get(self):
        return self.__x


class _Lead:
    __x = 2

    def get(self):
        return self.__x


class Slots:
    __slots__ = ("__a", "b")

    def __init__(self, a):
        self.__a = a
        self.b = a

    def get(self):
        return self.__a

    def drop(self):
        del self.__a
        return hasattr(self, "_Slots__a")


def odd(n: int):
    s = Slots(n)
    return [___().get(), ___.__dict__["__x"], _Lead().get(), _Lead._Lead__x, s.get(), s.drop(), s.b]


class Dyn:
    def __init__(self):
        self.__d = {}
        setattr(self, "__raw", 1)

    def __getattr__(self, name):
        if name.startswith("__"):
            raise AttributeError(name)
        return "got " + name

    def look(self):
        return [self.__missing, self.__d, getattr(self, "__raw"), sorted(self.__dict__)]


def dyn(n: int):
    d = Dyn()
    return [d.look(), d.other]


def func_in(n: int):
    __z = n

    class In:
        def get(self):
            return 1

    def __g(__a):
        return __a + __z

    return [__g(2), In().get()]


Point = namedtuple("Point", "x y")


class P(Point):
    __scale = 3

    def big(self):
        return self.x * self.__scale

    def __eq__(self, other):
        return self.__key() == other.__key()

    def __hash__(self):
        return hash(self.__key())

    def __key(self):
        return self.x


def points(n: int):
    return [P(1, 2).big(), P(1, 2) == P(1, 3), P(1, 2) != P(2, 2), len({P(1, 2), P(1, 5)})]


class Err(Exception):
    __code = 4

    def __init__(self, m):
        super().__init__(m)
        self.__m = m

    def text(self):
        return f"{self.__m}:{self.__code}"


def errs(n: int):
    try:
        raise Err("bad")
    except Err as __e:
        return [__e.text(), str(__e)]


CASES = [
    ("both", [2]),
    ("names", [2]),
    ("outside_read", [2]),
    ("year", [2]),
    ("shown", [2]),
    ("key", [2]),
    ("media", [2]),
    ("put", [2]),
    ("colors", [2]),
    ("nested", [2]),
    ("odd", [2]),
    ("dyn", [2]),
    ("func_in", [2]),
    ("points", [2]),
    ("errs", [2]),
]
