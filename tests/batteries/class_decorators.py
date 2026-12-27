"""Class decorators that change the class they are given."""

from functools import partial, total_ordering

REG = {}


def with_repr(cls):
    def auto(self):
        return "<" + type(self).__name__ + " " + str(self.n) + ">"

    cls.__repr__ = auto
    return cls


def with_method(name):
    def deco(cls):
        def hello(self, x=1):
            return name + str(self.n + x)

        cls.hello = hello
        cls.label = name
        REG[name] = cls
        return cls

    return deco


def with_eq(cls=None, *, by="n"):
    if cls is None:
        return partial(with_eq, by=by)

    def eq(self, other):
        return isinstance(other, cls) and getattr(self, by) == getattr(other, by)

    if not hasattr(cls, "size"):
        cls.size = 7
    cls.__eq__ = eq
    cls.__hash__ = lambda self: hash(getattr(self, by))
    return cls


def props(cls):
    for name in ("a", "b"):
        setattr(cls, "get_" + name, lambda self, name=name: (name, self.n))
    cls.double = property(lambda self: self.n * 2)
    cls.make = classmethod(lambda c, n: c(n))
    cls.util = staticmethod(lambda n: n + 1)
    old = cls.__init__

    def init(self, *args):
        old(self, *args)
        self.extra = len(args)

    cls.__init__ = init
    return cls


@with_repr
class A:
    def __init__(self, n):
        self.n = n


@with_method("hi")
class B:
    def __init__(self, n):
        self.n = n


@with_eq
class C:
    size = 3

    def __init__(self, n):
        self.n = n


@with_eq(by="k")
class D:
    def __init__(self, n):
        self.n = n
        self.k = n % 2


@props
class E:
    def __init__(self, n):
        self.n = n


class F(E):
    pass


@total_ordering
class G:
    def __init__(self, n):
        self.n = n

    def __eq__(self, o):
        return self.n == o.n

    def __lt__(self, o):
        return self.n < o.n


@with_repr
@with_eq
class H(A):
    pass


def a1(n):
    return repr(A(n)), str(A(n)), f"{A(n)}", [A(1)].__repr__()


def a2(n):
    b = B(n)
    return (
        b.hello(),
        b.hello(5),
        B.label,
        b.label,
        REG["hi"] is B,
        hasattr(b, "hello"),
        REG["hi"](3).hello(),
    )


def a3(n):
    return (
        C(n) == C(1),
        C(n) != C(1),
        C(n) in [C(1)],
        len({C(n), C(1)}),
        C.size,
        C(n).size,
        C(n) == 5,
    )


def a4(n):
    return D(n) == D(3), D.size, {D(n): 1}.get(D(1)), hash(D(1)) == hash(D(3))


def a5(n):
    e = E(n)
    return (
        e.get_a(),
        e.get_b(),
        e.double,
        E.make(4).n,
        E.util(2),
        e.extra,
        F(2).get_a(),
        F(3).double,
        F(1).extra,
    )


def a6(n):
    return (
        G(n) > G(1),
        G(n) >= G(1),
        G(n) <= G(2),
        max([G(n), G(2)], key=lambda g: g.n).n,
    )


def a7(n):
    h = H(n)
    return repr(h), h == H(1), h.size, isinstance(h, A)


def l1(n):
    @with_repr
    class A2:
        def __init__(self, n):
            self.n = n

    return repr(A2(n)), str(A2(n)), f"{A2(n)}"


def l2(n):
    @with_method("yo")
    class B2:
        def __init__(self, n):
            self.n = n

    b = B2(n)
    return b.hello(), b.hello(5), B2.label, b.label, hasattr(b, "hello")


def l3(n):
    @with_eq
    class C2:
        def __init__(self, n):
            self.n = n

    return (
        C2(n) == C2(1),
        C2(n) != C2(1),
        C2(n) in [C2(1)],
        len({C2(n), C2(1)}),
        C2.size,
    )


def l5(n):
    @props
    class E2:
        def __init__(self, n):
            self.n = n

    e = E2(n)
    return e.get_a(), e.get_b(), e.double, E2.make(4).n, E2.util(2), e.extra


class Late:
    def __init__(self, n):
        self.n = n


def _late(self):
    return self.n + 100


Late.late = _late
Late.__len__ = lambda self: self.n
setattr(Late, "other", _late)


def b1(n):
    x = Late(n)
    return x.late(), len(x), x.other(), bool(Late(0)), bool(x)


class Base:
    kinds = []

    def __init_subclass__(cls, kind=None, **kw):
        super().__init_subclass__(**kw)
        cls.kinds.append(cls.__name__)
        cls.kind = kind or cls.__name__.lower()

    def show(self):
        return self.kind


class One(Base):
    pass


class Two(Base, kind="second"):
    pass


class Three(Two):
    pass


def c1(n):
    return (
        One().show(),
        Two().show(),
        Three().show(),
        Base.kinds,
        One.kind,
        hasattr(Base, "kind"),
    )


def c2(n):
    class Four(Base, kind="x"):
        def get(self):
            return n

    class Five(One):
        pass

    return Four().show(), Five().show(), Four().get(), Base.kinds[-2:]


CASES = [
    ("a1", [1]),
    ("a1", [3]),
    ("a2", [1]),
    ("a2", [3]),
    ("a3", [1]),
    ("a3", [3]),
    ("a4", [1]),
    ("a4", [3]),
    ("a5", [1]),
    ("a5", [3]),
    ("a6", [1]),
    ("a6", [3]),
    ("a7", [1]),
    ("a7", [3]),
    ("l1", [1]),
    ("l1", [3]),
    ("l2", [1]),
    ("l2", [3]),
    ("l3", [1]),
    ("l3", [3]),
    ("l5", [1]),
    ("l5", [3]),
    ("b1", [1]),
    ("b1", [3]),
    ("c1", [1]),
    ("c1", [3]),
    ("c2", [1]),
    ("c2", [3]),
]
