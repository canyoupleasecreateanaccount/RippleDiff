"""Classes made by a metaclass that uses the names of the class body."""

import functools


class Joined(type):
    """Joins the tuples `keys` and `flags` with those of the first base."""

    def __new__(mcs, name, bases, body):
        if len(bases) > 1:
            raise TypeError(f"{name} has more than one base")
        above = bases[0] if bases else None
        for part in ("keys", "flags"):
            body[part] = getattr(above, part, ()) + tuple(body.get(part, ()))
        body.setdefault("final", False)
        body["depth"] = getattr(above, "depth", 0) + 1
        return type.__new__(mcs, name, bases, body)


class Entry(metaclass=Joined):
    keys = ("id",)
    final = True

    def shown(self):
        return [f"{k}={getattr(self, k, None)}" for k in self.keys]


class Book(Entry):
    keys = ["title", "year"]
    flags = ["sold"]

    def __init__(self, id, title, year):
        self.id, self.title, self.year = id, title, year


class Atlas(Book):
    keys = ("maps",)


def once(f):
    @functools.wraps(f)
    def run(self, *args):
        kept = self.__dict__.setdefault("_kept", {})
        if f.__qualname__ not in kept:
            kept[f.__qualname__] = f(self, *args)
        return kept[f.__qualname__]

    return run


class RunsOnce(type):
    def __new__(mcs, name, bases, body):
        if "start" in body:
            body["start"] = mcs.wrapped(body["start"])
        return super().__new__(mcs, name, bases, body)

    @classmethod
    def wrapped(mcs, f):
        return once(f)


class Job(metaclass=RunsOnce):
    def start(self, n):
        """Starts."""
        return n * 2


class Night(Job):
    def start(self, n):
        return super().start(n) + 100


class Idle(Job):
    pass


def route(path):
    def mark(f):
        f.path = path
        return f

    return mark


class Router(type):
    def __new__(mcs, name, bases, body):
        table = {v.path: k for k, v in body.items() if hasattr(v, "path")}
        made = super().__new__(mcs, name, bases, body)
        made.table = {**getattr(made, "table", {}), **table}
        return made


class Site(metaclass=Router):
    @route("/")
    def home(self):
        return "home"

    def go(self, path):
        return getattr(self, self.table[path])()


class Shop(Site):
    @route("/cart")
    def cart(self):
        return "cart"

    @route("/")
    def front(self):
        return "front"


class Both(type):
    def __new__(mcs, name, bases, body):
        for k in [k for k in body if not k.startswith("_")]:
            body[k.upper()] = body[k]
        return super().__new__(mcs, name, bases, body)


class Names(metaclass=Both):
    x = 1

    def f(self):
        return self.X + 1

    @property
    def p(self):
        return self.x + 10

    @staticmethod
    def s(n):
        return n + 5


class Lists(type):
    def __init__(cls, name, bases, body):
        super().__init__(name, bases, body)
        cls.own = [k for k in body if not k.startswith("__")]


class Listed(metaclass=Lists):
    b = 1
    a = 2

    def z(self):
        return self.own


class Below(Listed):
    c = 1


class Fills(type):
    def __new__(mcs, name, bases, body):
        body.setdefault("__repr__", lambda self: f"{type(self).__name__}:{self.v}")
        body.setdefault("__eq__", lambda self, other: self.v == other.v)
        body["__len__"] = lambda self: self.v
        return super().__new__(mcs, name, bases, body)


class Num(metaclass=Fills):
    def __init__(self, v):
        self.v = v


class Own(Num):
    def __repr__(self):
        return "own"


class Hidden(type):
    def __new__(mcs, name, bases, body):
        secret = body.pop("secret", None)
        made = super().__new__(mcs, name, bases, body)
        made.has_secret = secret is not None
        return made


class Safe(metaclass=Hidden):
    secret = "abc"
    size = 2


class Open(Safe):
    pass


def joined():
    return Entry.keys, Book.keys, Atlas.keys, Atlas.flags, Entry.final, Book.final, Atlas.depth


def shown(year):
    return Book(1, "a", year).shown(), Atlas(1, "a", year).shown()




def started(n):
    job = Job()
    return job.start(n), job.start(n + 1), Job.start.__name__, Job.start.__doc__


def night(n):
    job = Night()
    return job.start(n), job.start(n + 1), sorted(job._kept)


def idle(n):
    return Idle().start(n), "start" in vars(Idle)


def routes():
    return Site.table, Shop.table


def go(path):
    return Shop().go(path)


def upper():
    n = Names()
    return Names.X, n.f(), n.F(), n.p, n.P, Names.S(1), n.S(2)


def listed():
    return Listed.own, Below.own, Below().z()


def filled(v):
    a, b = Num(v), Num(3)
    return repr(a), a == b, len(a), bool(Num(0)), repr(Own(v))


def kinds():
    return isinstance(Atlas(1, 2, 3), Entry), type(Book) is Joined, isinstance(Book, Joined), type(Joined).__name__


def dicts():
    return [k for k in vars(Atlas) if k[0] != "_"], [k for k in vars(Names) if k[0] != "_"]


def hidden(name):
    c = {"Safe": Safe, "Open": Open}[name]
    return hasattr(c, "secret"), c.has_secret, "secret" in dir(c), getattr(c(), "secret", "none")


def set_later(year):
    b = Book(1, "a", 2)
    b.keys = ("year",)
    b.year = year
    return b.shown(), Book.keys


CASES = [
    ("joined", []),
    ("shown", [1990]),
    ("started", [2]),
    ("night", [2]),
    ("idle", [4]),
    ("routes", []),
    ("go", ['/']),
    ("go", ['/cart']),
    ("go", ['/no']),
    ("upper", []),
    ("listed", []),
    ("filled", [3]),
    ("filled", [0]),
    ("kinds", []),
    ("dicts", []),
    ("hidden", ['Safe']),
    ("hidden", ['Open']),
    ("set_later", [7]),
]
