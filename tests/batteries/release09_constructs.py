"""Constructs from the causes of UNKNOWN: bytearray, format(), hash(), iter()
with a sentinel, classes made in functions, class attributes set later,
texts of objects, Ellipsis, vars(), dir()."""

import contextlib
import copy
import datetime
import functools
import io
import json
import math


class Base:
    """The base."""

    kind = "base"
    seen = []

    def __init__(self, a=1):
        self.a = a

    def __init_subclass__(cls, **kw):
        super().__init_subclass__(**kw)


class Child(Base):
    kind = "child"

    def __init__(self, a, b):
        Base.__init__(self, a)
        self.b = b


class Other(Base):
    def __init__(self, a):
        super(Other, self).__init__(a)
        self.other = True


def documented(x):
    """Says x."""
    return x


def registered(cls):
    cls.registered = cls.__name__.lower()
    return cls


@registered
class Reg:
    pass


def with_repr(cls):
    def __repr__(self):
        return f"{type(self).__name__}({self.x})"

    cls.__repr__ = __repr__
    return cls


@with_repr
class Shown:
    def __init__(self, x):
        self.x = x


class Money:
    def __init__(self, n):
        self.n = n

    def __format__(self, spec):
        return f"{self.n:{spec or '.2f'}}$"

    def __hash__(self):
        return hash(self.n)

    def __eq__(self, o):
        return isinstance(o, Money) and self.n == o.n

    def __bool__(self):
        return self.n != 0

    def __int__(self):
        return int(self.n)

    def __float__(self):
        return float(self.n)

    def __index__(self):
        return int(self.n)

    def __abs__(self):
        return Money(abs(self.n))

    def __round__(self, nd=0):
        return round(self.n, nd)


def byte_array(n):
    b = bytearray(n)
    b[0] = 255
    b.append(1)
    b.extend(b"xy")
    b += b"z"
    return bytes(b), len(b), b[0], b[1:3], b == b"ab", bool(b)


def byte_array2(s):
    b = bytearray(s, "utf-8")
    b.reverse()
    del b[0]
    return b, b.decode(), [x for x in b], b.hex(), b.upper(), b.find(b"e")


def byte_array3(s):
    b = bytearray(s.encode())
    b.insert(1, 65)
    x = b.pop()
    b[1:2] = b"QQ"
    return b, x, b"Q" in b, b.startswith(b"a"), b + b"1", b * 2


def byte_error(v):
    b = bytearray(2)
    b[0] = v
    return b


def formats(v):
    return format(v, ">8"), format(v), format(v, "05") if isinstance(v, int) else None


def format_custom(n):
    m = Money(n)
    return (
        format(m),
        f"{m}" if False else "",
        f"{m:>8}",
        "{:.1f}".format(m),
        format(m, ""),
    )


def hashes(a, b):
    return (
        hash(a) == hash(b),
        {Money(1): "a"}[Money(a)],
        Money(a) in {Money(1), Money(2)},
        len({Money(a), Money(b)}),
    )


def conversions(n):
    m = Money(n)
    return (
        int(m),
        float(m),
        [10, 20, 30][m],
        abs(m).n,
        round(m),
        round(m, 1),
        bool(m),
        "x" * m if n > 0 else None,
        hex(m),
        range(m),
    )


def sentinel(n):
    it = iter([1, 2, 3, 0, 4])
    return list(iter(lambda: next(it), n))


def class_in_function(x):
    class Local(Base):
        y = x * 2

        def get(self):
            return self.a + self.y + x

    v = Local(3)
    return (
        v.get(),
        Local.__name__,
        Local.y,
        v.kind,
        isinstance(v, Base),
        type(v).__name__,
    )


def class_in_function2(x):
    class Err(ValueError):
        pass

    try:
        if x:
            raise Err(x)
        return "no"
    except ValueError as e:
        return type(e).__name__, str(e), isinstance(e, Err)


def init_of_type(a):
    c = Child(a, 2)
    return c.a, c.b, Other(a).a, Other(a).other


def class_attrs(v):
    Reg.extra = v
    r = Reg()
    return (
        r.registered,
        Reg.registered,
        r.extra,
        Shown(v),
        repr(Shown(v)),
        getattr(Reg, "nope", None),
    )


def docs(x):
    return (
        documented.__doc__,
        documented.__name__,
        Base.__doc__,
        Child.__doc__,
        Base(1).__doc__,
    )


def ellipsis(x):
    return x is ..., [1, ...], ... == Ellipsis, repr(...)


def dirs(a):
    return [n for n in dir(Child(a, 1)) if not n.startswith("_")], "kind" in dir(Child)


def deletes(xs, i):
    xs = list(xs)
    del xs[i]
    ys = list(range(6))
    del ys[1:3], ys[::2]
    d = {"a": {"b": 1, "c": 2}}
    del d["a"]["b"]
    return xs, ys, d


def lambdas(x):
    fs = {"inc": lambda v: v + 1, "dbl": lambda v: v * 2}
    g = [lambda v, k=k: v + k for k in range(3)]
    return (
        fs["inc"](x),
        fs.get("dbl")(x),
        [f(x) for f in g],
        (lambda *a, **k: (a, k))(x, q=1),
    )


@contextlib.contextmanager
def ctx(log, x):
    log.append(("in", x))
    try:
        yield x * 2
    finally:
        log.append(("out", x))


def contexts(x):
    log = []
    with ctx(log, x) as a, ctx(log, a) as b:
        log.append(b)
    try:
        with ctx(log, 1):
            raise KeyError(x)
    except KeyError as e:
        log.append(repr(e))
    return log


def floats(x):
    return (
        x.hex(),
        float.fromhex("0x1p3"),
        x.is_integer(),
        x.as_integer_ratio(),
        math.isnan(x),
    )


def int_bytes(n):
    return (
        n.to_bytes(4, "big"),
        int.from_bytes(b"\x01\x02", "little"),
        int.from_bytes(n.to_bytes(2, "big"), "big"),
        n.bit_length(),
        n.bit_count(),
    )


def streams(s):
    b = io.BytesIO(s.encode())
    a = b.read(2)
    b.seek(0)
    c = b.readline()
    t = io.StringIO()
    t.write("x")
    print("hello", 1, file=t, end="!")
    return a, c, b.getvalue(), t.getvalue(), b.tell()


def jsons(x):
    return (
        json.dumps({"b": x, "a": [1, None, True]}, sort_keys=True),
        json.dumps([x], indent=2),
        json.dumps("é"),
        json.dumps("é", ensure_ascii=False),
        json.dumps({1: x}, separators=(",", ":")),
        json.loads('{"a": [1, 2.5, null]}'),
    )


def json_default(x):
    return json.dumps({"a": Money(x)}, default=lambda o: o.n), json.dumps(
        {"s": {x}}, default=list
    )


def json_error(x):
    return json.dumps({"a": Money(x)})


def ords(s):
    return ord(s), chr(ord(s) + 1), ord(s.encode()), "%c" % s


def calls(x):
    return (
        callable(documented),
        callable(Money(1)),
        callable(Base),
        callable(x),
        callable(len),
        callable(functools.partial(documented, 1)),
        callable(Base(1).__init__),
    )


def names(x):
    return (
        Base(1).__init__.__name__,
        Child.__mro__[1].__name__,
        type(x).__name__,
        Child.__bases__[0].__name__,
        Money.__format__.__qualname__,
    )


def copies(a):
    c = Child([a], {"k": [a]})
    d = copy.copy(c)
    e = copy.deepcopy(c)
    c.a.append(9)
    return d.a, e.a, d.b is c.b, e.b == c.b


def unary(x):
    return -x, +x, ~x if isinstance(x, int) else None, not x, -(-x)


def imports(name):
    m = __import__(name)
    return m.__name__


def supers(a):
    class A:
        def f(self):
            return ["A"]

    class B(A):
        def f(self):
            return ["B"] + super().f()

    class C(A):
        def f(self):
            return ["C"] + super().f()

    class D(B, C):
        def f(self):
            return ["D"] + super().f()

    return D().f(), [c.__name__ for c in D.__mro__]


CASES = [
    ("byte_array", [1]),
    ("byte_array", [3]),
    ("byte_array2", ["héy"]),
    ("byte_array2", ["abc"]),
    ("byte_array3", ["abc"]),
    ("byte_error", [256]),
    ("byte_error", ["a"]),
    ("byte_error", [3]),
    ("formats", [5]),
    ("formats", ["a"]),
    ("formats", [2.5]),
    ("format_custom", [1.5]),
    ("format_custom", [2]),
    ("hashes", [1, 1]),
    ("hashes", [1, 2]),
    ("hashes", [3, 1]),
    ("conversions", [1]),
    ("conversions", [0]),
    ("conversions", [2]),
    ("sentinel", [0]),
    ("sentinel", [3]),
    ("class_in_function", [1]),
    ("class_in_function", [5]),
    ("class_in_function2", [0]),
    ("class_in_function2", ["bad"]),
    ("init_of_type", [1]),
    ("class_attrs", [1]),
    ("docs", [1]),
    ("ellipsis", [1]),
    ("dirs", [1]),
    ("deletes", [[1, 2, 3], 0]),
    ("deletes", [[1, 2, 3], 5]),
    ("lambdas", [1]),
    ("lambdas", [4]),
    ("contexts", [1]),
    ("floats", [1.5]),
    ("floats", [3.0]),
    ("int_bytes", [1]),
    ("int_bytes", [300]),
    ("streams", ["ab\ncd"]),
    ("jsons", [1]),
    ("jsons", ["a"]),
    ("jsons", [None]),
    ("json_default", [1]),
    ("json_error", [1]),
    ("ords", ["a"]),
    ("ords", ["ab"]),
    ("calls", [1]),
    ("names", [1]),
    ("copies", [1]),
    ("unary", [1]),
    ("unary", [2.5]),
    ("unary", [True]),
    ("imports", ["json"]),
    ("supers", [1]),
]
