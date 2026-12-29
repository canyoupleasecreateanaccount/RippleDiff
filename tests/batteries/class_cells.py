"""`__class__` in methods, sizes given to `readline()`, what generators
return, class dictionaries, dataclasses checked after their fields are set, the
classes of classes."""
import abc
import enum
import io
from dataclasses import dataclass, fields


class Base:
    kind = "base"

    def own(self):
        return __class__.__name__

    def both(self):
        return __class__.__name__, type(self).__name__, self.__class__ is __class__

    @staticmethod
    def static():
        return __class__.kind

    @classmethod
    def by_class(cls):
        return __class__.__name__, cls.__name__

    def nested(self, n):
        def inner(x):
            return __class__.kind * x

        return [inner(i) for i in range(n)], (lambda: __class__.__name__)()

    def listed(self):
        return [__class__.kind for _ in range(2)]


class Derived(Base):
    kind = "derived"
    size = 3

    def both(self):
        return super().both(), __class__.__name__


def cells(n):
    b, d = Base(), Derived()
    return (b.own(), d.own(), b.both(), d.both(), Derived.static(), Derived.by_class(), d.nested(n), d.listed())


def in_dict(name):
    return name in Derived.__dict__, name in Base.__dict__, Derived.__dict__.get(name) == Base.__dict__.get(name)


def shadowed(__class__):
    return __class__


def text_lines(text, n):
    f = io.StringIO(text)
    return f.readline(n), f.readline(n), f.readline(), f.readline(None), f.tell()


def byte_lines(text, n):
    f = io.BytesIO(text.encode())
    return f.readline(n), f.readline(n), f.readline(), f.readline(-1), f.tell()


def gives(n):
    if n > 2:
        return "big"
    got = yield n
    return got, n


def delegates(n):
    result = yield from gives(n)
    yield result


def returned(n):
    g = delegates(n)
    return list(g)


def stopped(n):
    g = gives(n)
    try:
        next(g)
        next(g)
    except StopIteration as e:
        return e.value
    return None


@dataclass(frozen=True)
class Checked:
    def __post_init__(self):
        for f in fields(self):
            if check := getattr(self, f"check_{f.name}", None):
                object.__setattr__(self, f.name, check())


@dataclass(frozen=True)
class Place(Checked):
    name: str
    code: int

    def check_name(self):
        if not self.name:
            raise ValueError("a name is needed")
        return self.name.title()

    def check_code(self):
        return self.code * 2


def places(name, code):
    p = Place(name, code)
    return p.name, p.code, p == Place(name, code)


class Meta(type):
    def names(cls):
        return cls.__name__ + "!"


class Plain:
    pass


class Made(metaclass=Meta):
    pass


class Sub(Made):
    pass


class Abstract(abc.ABC):
    pass


class Color(enum.Enum):
    RED = 1


def classes_of_classes():
    classes = (Plain, Made, Sub, Abstract, Color, int, ValueError)
    return [(c.__class__.__name__, type(c).__name__) for c in classes]


def checked(cls):
    assert cls != Plain.__class__
    return cls.__class__.__class__ is type, cls.__class__ is Meta, type(cls).__class__ == type


def of_class(n):
    return checked([Plain, Sub, Color][n]), Made.names()


CASES = [
    ("cells", [0]),
    ("cells", [2]),
    ("in_dict", ["size"]),
    ("in_dict", ["kind"]),
    ("in_dict", ["own"]),
    ("in_dict", ["both"]),
    ("in_dict", ["nothing"]),
    ("shadowed", [5]),
    ("text_lines", ["ab\ncdef\n\ng", 1]),
    ("text_lines", ["ab\ncdef\n\ng", 3]),
    ("text_lines", ["ab\ncdef\n\ng", 0]),
    ("text_lines", ["", 2]),
    ("text_lines", ["одна\nдві", 2]),
    ("byte_lines", ["ab\ncdef\n\ng", 1]),
    ("byte_lines", ["ab\ncdef\n\ng", 4]),
    ("byte_lines", ["ab\ncdef\n\ng", -1]),
    ("byte_lines", ["", 2]),
    ("returned", [1]),
    ("returned", [3]),
    ("stopped", [1]),
    ("stopped", [3]),
    ("places", ["ab cd", 4]),
    ("places", ["", 4]),
    ("classes_of_classes", []),
    ("of_class", [0]),
    ("of_class", [1]),
    ("of_class", [2]),
]
