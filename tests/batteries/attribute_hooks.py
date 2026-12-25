"""`f.__call__`, `object.__getattribute__` and own attribute hooks."""


def plus(n, k=1):
    return n + k


class Adder:
    def __init__(self, by):
        self.by = by

    def __call__(self, n):
        return n + self.by

    def add(self, n):
        return n - self.by


def a1(n):
    return plus.__call__(n), plus.__call__(n, k=5)


def a2(n):
    f = getattr(plus, "__call__", plus)
    return f(n), f(n, k=3), f.__name__, f.__self__ is plus


def a3(n):
    f = getattr(Adder(3), "__call__")
    return f(n), Adder(4).__call__(n)


def a4(n):
    g = lambda x: x * 2
    m = Adder(1).add
    return g.__call__(n), m.__call__(n), len.__call__([1, 2]), max.__call__(n, 1)


def a5(n):
    return list(map(plus.__call__, [n, 1])), callable(plus.__call__)


class Lazy:
    kind = "lazy"

    def __init__(self):
        self.x = 1

    @property
    def z(self):
        return self.x + 1

    def __getattr__(self, name):
        try:
            return object.__getattribute__(self, name)
        except AttributeError as e:
            return "none:" + str(e)


def a6(name):
    o = Lazy()
    return getattr(o, name) if name != "__class__" else getattr(o, name).__name__


class Guard:
    def __init__(self):
        self.x = 1
        self.asked = []

    def __getattr__(self, name):
        self.asked.append(name)
        return None

    def raw(self, name):
        try:
            return object.__getattribute__(self, name)
        except AttributeError as e:
            return str(e)


def a7(name):
    g = Guard()
    return g.raw(name), g.asked, g.other, g.asked


def a8():
    g = Guard()
    return (
        object.__getattribute__(g, "raw")("x"),
        object.__getattribute__(g, "raw")("q"),
        g.asked,
    )


class Single(type):
    made = {}

    def __call__(cls, *args, **kwargs):
        if cls not in cls.made:
            cls.made[cls] = super().__call__(*args, **kwargs)
        return cls.made[cls]


class Params(metaclass=Single):
    def __init__(self):
        self.held = {"k": 1}

    def __getattr__(self, item):
        try:
            return object.__getattribute__(self, item)
        except AttributeError:
            if item == "held":
                return None
        return self.held.get(item, "missing")


def a9(name):
    return getattr(Params(), name), Params() is Params()


class Empty:
    def __getattr__(self, item):
        if item == "held":
            return None
        return getattr(self.held, item, "deep")


def b1():
    return Empty().held, Empty().other


class Prop:
    @property
    def bad(self):
        return self.lost

    def __getattr__(self, name):
        return "hook " + name


def b2(n):
    p = Prop()
    try:
        return object.__getattribute__(p, "bad")
    except AttributeError as e:
        return str(e)


class Sup:
    def __init__(self):
        self.value = 5

    def __getattr__(self, name):
        return super().__getattribute__(name)


def b3(name):
    try:
        return getattr(Sup(), name)
    except AttributeError as e:
        return str(e)


def b4():
    return (
        hasattr(plus, "__call__"),
        hasattr(Adder(1), "__call__"),
        hasattr(3, "__call__"),
    )


def b5():
    return type(plus.__call__).__name__, type(Adder(1).__call__).__name__


CASES = [
    ("a1", [2]),
    ("a2", [2]),
    ("a3", [2]),
    ("a4", [2]),
    ("a5", [2]),
    ("a6", ["x"]),
    ("a6", ["y"]),
    ("a6", ["z"]),
    ("a6", ["__class__"]),
    ("a7", ["x"]),
    ("a7", ["w"]),
    ("a8", []),
    ("a9", ["k"]),
    ("a9", ["other"]),
    ("b1", []),
    ("b2", [3]),
    ("b3", ["value"]),
    ("b3", ["nope"]),
    ("b4", []),
    ("b5", []),
]
