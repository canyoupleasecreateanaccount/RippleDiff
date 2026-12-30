"""Constructors written in classes derived from dataclasses: `super().__init__()`,
fields they leave out, several bases."""
import dataclasses
from dataclasses import dataclass, field


@dataclass
class Point:
    x: int
    y: int = 2
    tags: list = field(default_factory=list)

    def total(self):
        return self.x + self.y


class Named(Point):
    def __init__(self, name, x):
        super().__init__(x, tags=[name])
        self.name = name

    def label(self):
        return self.name + str(self.total())


class Blank(Point):
    kind = "blank"

    def __init__(self, x=5):
        self.x = x


class Deep(Named):
    pass


@dataclass
class Again(Named):
    z: int = 3


@dataclass(frozen=True)
class Cold:
    a: int


class Colder(Cold):
    def __init__(self, a):
        super().__init__(a * 2)


def texts(n):
    return repr(Named("a", n)), str(Deep("b", n)), repr(Again(n)), repr(Colder(n))


def equal(n):
    return (
        Named("a", n) == Named("a", n),
        Named("a", n) == Point(n, 2, ["a"]),
        Deep("a", n) == Named("a", n),
        Blank(n) != Point(n),
        Colder(n) == Colder(n),
        Colder(n) == Cold(n * 2),
    )


def used(n):
    p = Named("a", n)
    q = dataclasses.asdict(p)
    return p.label(), q, [f.name for f in dataclasses.fields(p)], Deep("c", n).label(), Again(1, z=n).total()


def left(n):
    b = Blank(n)
    try:
        return repr(b), b.kind
    except AttributeError as e:
        return str(e), b.y, b.x


def replaced(n):
    try:
        return repr(dataclasses.replace(Named("a", 1), x=n))
    except TypeError as e:
        return str(e)


def frozen(n):
    c = Colder(n)
    try:
        c.a = 1
    except dataclasses.FrozenInstanceError as e:
        return str(e), c.a
    return "set"


def bad(n):
    out = []
    for f in (lambda: Named(1), lambda: Named(name="a", x=n, y=1), lambda: Deep(), lambda: Again()):
        try:
            out.append(repr(f()))
        except TypeError as e:
            out.append(str(e))
    return out





def left_all(n):
    b = Part(n)
    return b.y, dataclasses.asdict(b), Part.y


@dataclass
class Whole:
    x: int
    y: int = 2


class Part(Whole):
    def __init__(self, x):
        self.x = x


class Explicit(Whole):
    def __init__(self, x):
        self.before = x
        Whole.__init__(self, x, y=self.before + 1)


@dataclass
class Checked:
    x: int
    log: list = field(default_factory=list)

    def __post_init__(self):
        self.log.append(self.kind())

    def kind(self):
        return "checked"


class Loud(Checked):
    def __init__(self, x):
        super().__init__(x)
        self.log.append("loud")

    def kind(self):
        return "loud kind"


@dataclass
class First:
    a: int = 1


@dataclass
class Second:
    b: int = 2

    def __init__(self, b=7):
        self.b = b


class Both(First, Second):
    pass


class Other(Second, First):
    pass


def explicit(n):
    e = Explicit(n)
    return repr(e), vars(e)


def loud(n):
    return repr(Loud(n)), Loud(n).log


def both(n):
    return vars(Both(n)), vars(Other(n))




CASES = [("texts", [1]), ("equal", [2]), ("used", [3]), ("left", [4]), ("replaced", [5]), ("frozen", [6]), ("bad", [7]), ("left_all", [4]), ("explicit", [2]), ("loud", [1]), ("both", [3])]
