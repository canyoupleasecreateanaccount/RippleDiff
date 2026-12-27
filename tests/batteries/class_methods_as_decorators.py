"""Class and static methods used as decorators, also inherited ones."""

from functools import wraps


class Base:
    handlers: dict = {}
    seen = []

    def __init__(self, n=1):
        self.n = n
        self.own = {}

    @classmethod
    def register(cls, kind):
        def deco(f):
            cls.handlers[kind] = f
            cls.seen.append(kind)
            return f
        return deco

    @classmethod
    def twice(cls, f):
        @wraps(f)
        def inner(*a):
            return f(*a), f(*a), cls.__name__
        return inner

    @staticmethod
    def plus(k):
        def deco(f):
            def inner(*a):
                return f(*a), k
            return inner
        return deco

    @classmethod
    def simple(cls, f):
        return f


class Sub(Base):
    handlers = {}


@Base.register("a")
def ha(x):
    return "a", x


@Sub.register("b")
def hb(x):
    return "b", x


@Base.twice
def hc(x):
    return x


@Sub.twice
def hd(x):
    return x + 1


@Base.plus(5)
def he(x):
    return x


@Base.simple
def hf(x):
    return x


def e01():
    return ha(1)


def e02():
    return hb(2)


def e03():
    return hc(3)


def e04():
    return hd(4)


def e05():
    return he(5)


def e06():
    return hf(6)




def e09():
    return hc.__name__, he.__name__



SEEN = []


def reg(kind):
    def deco(f):
        SEEN.append(kind)
        return f
    return deco


@reg("k")
def ka(x):
    return x




class Table:
    rows = {}

    @classmethod
    def add(cls, f):
        cls.rows[f.__name__] = f
        return f

    @staticmethod
    def put(f):
        SEEN.append(f.__name__)
        return f


@Table.add
def ta(x):
    return x, "ta"


@Table.put
def tb(x):
    return x, "tb"


class User:
    @Base.register("in")
    def go(self):
        return "go"

    @Base.twice
    def run(self):
        return "run"




def e13():
    u = User()
    return u.go(), u.run()


CASES = [
    ("e01", []),
    ("e02", []),
    ("e03", []),
    ("e04", []),
    ("e05", []),
    ("e06", []),
    ("e09", []),
    ("e13", []),
]
