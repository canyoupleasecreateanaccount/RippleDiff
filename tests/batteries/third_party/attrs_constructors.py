"""Constructors written in classes of attrs and in classes derived from them."""
import attr
from attr import define, field, frozen


@define
class Point:
    x: int
    y: int = 2
    tags: list = field(factory=list)

    def total(self):
        return self.x + self.y


class Named(Point):
    def __init__(self, name, x):
        super().__init__(x, tags=[name])
        self.name = name

    def label(self):
        return self.name + str(self.total())


@attr.s
class Step:
    name = attr.ib()
    kind = attr.ib(default="step")
    size = attr.ib(default=1, converter=int, validator=attr.validators.instance_of(int))

    def __attrs_post_init__(self):
        self.shown = self.name + ":" + self.kind


class Processing(Step):
    def __init__(self, name, size=3, extra=None):
        super(Processing, self).__init__(name, "processing", size)
        self.extra = extra or []


class Blank(Step):
    def __init__(self, name):
        self.name = name


@define
class Own:
    a: int
    b: int = 4

    def __init__(self, a):
        self.a = a * 2
        self.b = 1


class OfOwn(Own):
    pass


@frozen
class Cold:
    a: int


class Colder(Cold):
    def __init__(self, a):
        super().__init__(a * 2)


def texts(n):
    return repr(Named("a", n)), Named("a", n).label(), repr(Colder(n))


def steps(n):
    p = Processing("p", str(n))
    return repr(p), p.shown, p.extra, attr.asdict(p), p == Processing("p", n)


def blank(n):
    b = Blank("b")
    try:
        return b.name, b.kind
    except AttributeError as e:
        return str(e)


def bad(n):
    try:
        return repr(Processing("p", "x"))
    except ValueError as e:
        return str(e)


def own(n):
    return Own(n).a, OfOwn(n).b, repr(OfOwn(n))


CASES = [("texts", [1]), ("steps", [2]), ("blank", [3]), ("bad", [4]), ("own", [5])]
