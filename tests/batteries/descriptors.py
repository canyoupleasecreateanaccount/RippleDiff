"""Descriptors of the analyzed code: `__get__`, `__set__` and
`__set_name__` on class attributes, and classes that decorate methods."""
import functools


class lazy:
    """Computes once and keeps the value in the instance."""

    def __init__(self, func):
        self.func = func

    def __get__(self, obj, cls):
        if obj is None:
            return self
        value = obj.__dict__[self.func.__name__] = self.func(obj)
        return value


class once:
    """Computes once and keeps the value in the descriptor."""

    def __init__(self, func):
        self.func = func
        self.done = False

    def __get__(self, obj, cls):
        if not self.done:
            self.value = self.func(obj)
            self.done = True
        return self.value


class Header:
    def __init__(self, name, default=0):
        self.name, self.default = name, default

    def __get__(self, obj, cls):
        if obj is None:
            return self
        return obj.headers.get(self.name, self.default)

    def __set__(self, obj, value):
        obj.headers[self.name] = value * 2


class Typed:
    """Keeps a converted value in the instance under its own name."""

    def __init__(self, kind):
        self.kind = kind

    def __set_name__(self, owner, name):
        self.name = name
        self.owner = owner.__name__

    def __get__(self, obj, cls):
        if obj is None:
            return self
        return [self.owner, self.name, obj.__dict__[self.name]]

    def __set__(self, obj, value):
        obj.__dict__[self.name] = self.kind(value)


class bound:
    """A method decorator kept as an object."""

    def __init__(self, func):
        self.func = func

    def __get__(self, obj, cls):
        return functools.partial(self.func, obj, 10)


class named:
    def __init__(self, func):
        self.func = func

    def __set_name__(self, owner, name):
        self.label = owner.__name__ + "." + name

    def __get__(self, obj, cls):
        return self.label


class lazyproperty:
    """Keeps the value in the instance, looks it up there, and takes the
    function's name."""

    def __init__(self, fget):
        self._fget = fget
        self._name = fget.__name__
        functools.update_wrapper(self, fget)

    def __get__(self, obj, type=None):
        if obj is None:
            return self
        value = obj.__dict__.get(self._name)
        if value is None:
            value = self._fget(obj)
            obj.__dict__[self._name] = value
        return value

    def __set__(self, obj, value):
        raise AttributeError("can't set attribute")


class Plain:
    def __init__(self, n):
        self.n = n


class Upload:
    size = Header("size", 7)
    age = Typed(int)
    plain = Plain(3)

    def __init__(self, raw):
        self.raw = raw
        self.headers = {}
        self.calls = 0

    @lazy
    def filename(self):
        self.calls += 1
        return self.raw + 1

    @once
    def first(self):
        self.calls += 1
        return self.raw * 2

    @bound
    def add(self, ten, x):
        return self.raw + ten + x

    @named
    def label(self):
        return None

    @lazyproperty
    def parts(self):
        self.calls += 1
        return [self.raw]


class Child(Upload):
    pass


def lazy_read(n):
    u = Upload(n)
    return [u.filename, u.filename, u.calls]


def once_read(n):
    u, w = Upload(n), Upload(n + 5)
    return [u.first, w.first, u.calls, w.calls]


def data_descriptor(n):
    u = Upload(n)
    before = u.size
    u.size = n
    return [before, u.size, u.headers]


def set_name(n):
    u = Upload(n)
    u.age = str(n)
    return [u.age, u.label, Child(n).label]


def unset(n):
    return Upload(n).age


def not_a_number(n):
    u = Upload(n)
    u.age = "x" * n
    return u.age


def on_class(n):
    return [Upload.size.name, isinstance(Upload.filename, lazy), Upload.plain.n + n]


def bound_method(n):
    u = Upload(n)
    return [u.add(1), getattr(u, "add")(2), getattr(u, "size"), u.plain.n]


def instance_wins(n):
    u = Upload(n)
    u.__dict__["filename"] = "kept"
    u.__dict__["size"] = "hidden"
    return [u.filename, u.calls, u.size, u.__dict__["size"]]


def set_by_setattr(n):
    u = Child(n)
    setattr(u, "size", n)
    return [u.headers, u.size]


def missing_key(n):
    return Upload(n).__dict__["nothing"]


def wrapped_lazy(n):
    u = Upload(n)
    first = u.parts
    first.append(1)
    return [
        u.parts,
        u.calls,
        "parts" in u.__dict__,
        "raw" in u.__dict__,
        "zz" not in u.__dict__,
        Upload.parts.__name__,
        Upload.parts.__qualname__,
        Upload.parts.__wrapped__(u),
        u.__dict__.get("zz", 5),
        u.__dict__.get("zz"),
        u.__dict__.get("raw"),
    ]


def cannot_set(n):
    u = Upload(n)
    u.parts = n
    return u.parts


CASES = [
    ("lazy_read", [3]),
    ("once_read", [3]),
    ("data_descriptor", [4]),
    ("set_name", [12]),
    ("unset", [1]),
    ("not_a_number", [2]),
    ("on_class", [5]),
    ("bound_method", [1]),
    ("instance_wins", [2]),
    ("set_by_setattr", [6]),
    ("missing_key", [0]),
    ("wrapped_lazy", [4]),
    ("cannot_set", [4]),
]
