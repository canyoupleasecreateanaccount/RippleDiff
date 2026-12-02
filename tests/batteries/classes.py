"""Classes: properties and setters, decorators, context managers, dataclass hooks and ordering."""
import functools
from dataclasses import dataclass, field


def twice(fn):
    @functools.wraps(fn)
    def wrapper(*args, **kwargs):
        return fn(*args, **kwargs) * 2
    return wrapper


def tagged(tag):
    def deco(fn):
        def inner(x):
            return f"{tag}:{fn(x)}"
        return inner
    return deco


@twice
def base_value(x):
    return x + 1


@tagged("t")
def labelled(x):
    return x * 3


class Temperature:
    def __init__(self, celsius=0.0):
        self._c = celsius

    @property
    def celsius(self):
        return self._c

    @celsius.setter
    def celsius(self, value):
        if value < -273.15:
            raise ValueError("below absolute zero")
        self._c = value

    @property
    def fahrenheit(self):
        return self._c * 9 / 5 + 32

    @classmethod
    def from_f(cls, f):
        return cls((f - 32) * 5 / 9)

    @staticmethod
    def valid(c):
        return c >= -273.15

    def __repr__(self):
        return f"Temperature({self._c!r})"


class Recorder:
    def __init__(self):
        self.log = []

    def __enter__(self):
        self.log.append("enter")
        return self

    def __exit__(self, exc_type, exc, tb):
        self.log.append("exit" if exc_type is None else f"exit:{exc_type.__name__}")
        return False


class Suppress:
    def __enter__(self):
        return "s"

    def __exit__(self, exc_type, exc, tb):
        return True


@dataclass(order=True)
class Version:
    major: int
    minor: int = 0
    label: str = field(default="")

    def __post_init__(self):
        if self.major < 0:
            raise ValueError("negative")
        self.label = self.label or f"v{self.major}.{self.minor}"

    def bump(self):
        return Version(self.major, self.minor + 1)


class Shape:
    sides = 0

    def __init__(self, size):
        self.size = size

    def area(self):
        raise NotImplementedError

    def describe(self):
        return f"{type(self).__name__}({self.sides}) area={self.area()}"


class Square(Shape):
    sides = 4

    def area(self):
        return self.size ** 2


class Cube(Square):
    def area(self):
        return 6 * super().area()

    def volume(self):
        return self.size ** 3


class Counter:
    total = 0

    def __init__(self):
        self.n = 0

    def add(self, k=1):
        self.n += k
        return self

    def __len__(self):
        return self.n

    def __bool__(self):
        return self.n > 0


def o1(x):
    t = Temperature(x)
    t.celsius = t.celsius + 10
    return [t.celsius, t.fahrenheit, Temperature.from_f(212).celsius, Temperature.valid(-300), t.valid(0), repr(t)]


def o2(x):
    t = Temperature()
    t.celsius = -500


def o3(x):
    return [base_value(x), labelled(x), base_value.__name__]


def o4(x):
    r = Recorder()
    with r as same:
        same.log.append(x)
    return [r.log, same is r]


def o5(x):
    r = Recorder()
    try:
        with r:
            raise KeyError("k")
    except KeyError:
        pass
    return r.log


def o6(x):
    with Suppress() as s:
        raise ValueError("hidden")
    return s


def o7(x):
    a = Version(1, 2)
    b = Version(1, 10, "custom")
    return [a, b, a < b, a == Version(1, 2, "other"), sorted([b, a]), a.bump(), max(a, b).label]


def o8(x):
    return Version(-1)


def o9(x):
    return [Square(x).describe(), Cube(x).describe(), Cube(x).volume(), isinstance(Cube(1), Shape), Shape.sides, Cube.sides]


def o10(x):
    return Shape(x).describe()


def o11(x):
    c = Counter().add().add(x)
    return [len(c), bool(c), bool(Counter()), c.n, Counter.total, "yes" if c else "no"]


def o12(x):
    c = Counter()
    c.extra = x
    setattr(c, "n", 5)
    return [getattr(c, "extra"), c.n, hasattr(c, "missing"), getattr(c, "missing", "dflt")]


CASES = [
    ("o1", [20]),
    ("o2", [0]),
    ("o3", [4]),
    ("o4", [1]),
    ("o5", [1]),
    ("o6", [1]),
    ("o7", [1]),
    ("o8", [1]),
    ("o9", [3]),
    ("o10", [1]),
    ("o11", [2]),
    ("o12", [7]),
]
