"""Classes made inside functions: closures over the parameters, bases and
`super()`, exceptions, dataclasses, decorators that return objects."""

from dataclasses import dataclass

BASE = 10


class Top:
    kind = "top"

    def __init__(self, n):
        self.n = n

    def run(self):
        return self.n + self.extra()

    def extra(self):
        return 0


def make(n):
    class Local(Top):
        kind = "local"
        size = n * 2

        def extra(self):
            return n + BASE

        def me(self):
            return Local(self.n + 1)

        def up(self):
            return super().extra()

    return Local


def t_closure(k: int):
    c = make(k)
    o = c(5)
    r = (
        o.run(),
        o.kind,
        c.size,
        o.me().run(),
        o.up(),
        isinstance(o, Top),
        isinstance(o, c),
    )
    return r, k


def t_errors(k: int):
    class Stop(Exception):
        pass

    class Other(Exception):
        def __init__(self, v):
            super().__init__("other %s" % v)
            self.v = v

    out = []
    for i in range(2):
        try:
            if i:
                raise Stop("a")
            raise Other(k)
        except Stop as e:
            out.append(str(e))
        except Other as e:
            out.append((str(e), e.v))
    r = out
    return r, k


def t_data(k: int):
    @dataclass
    class P:
        x: int
        y: int = 2

        def total(self):
            return self.x + self.y + k

    p = P(k)
    r = p.total(), p == P(k), p.y
    return r, k


def deco(f):
    class Wrapper:
        def __init__(self, fn):
            self.fn = fn
            self.calls = 0

        def __call__(self, *args):
            self.calls += 1
            return self.fn(*args) + self.calls

    return Wrapper(f)


@deco
def twice(x):
    return x * 2


def t_deco(k: int):
    r = twice(k), twice(k), twice.calls
    return r, k


def t_later(k: int):
    class A:
        def go(self):
            return helper(self)

    def helper(a):
        return z + 1

    z = k
    a = A()
    v = a.go()
    z = 100
    r = v, a.go()
    return r, k


def t_local_base(k: int):
    class A:
        x = 1

        def f(self):
            return self.x

    class B(A):
        x = 2

        @property
        def g(self):
            return self.f() * k

        @staticmethod
        def s(v):
            return v + k

        @classmethod
        def c(cls):
            return cls().g

    b = B()
    r = b.g, B.s(3), B.c(), A().f()
    return r, k


def t_name(k: int):
    c = make(k)
    r = c.__name__, type(c(1)).__name__
    return r, k


def outer(n):
    def inner(m):
        class Deep:
            def both(self):
                return n, m

        return Deep()

    return inner


def t_deep(k: int):
    r = outer(k)(3).both()
    return r, k


def t_gen(k: int):
    class It:
        def __init__(self, n):
            self.n = n

        def __iter__(self):
            for i in range(self.n):
                yield i + k

        def __len__(self):
            return self.n

    r = list(It(3)), len(It(2)), sum(It(4))
    return r, k


def t_ctx(k: int):
    log = []

    class Ctx:
        def __enter__(self):
            log.append("in")
            return k

        def __exit__(self, *a):
            log.append("out")
            return True

    with Ctx() as c:
        log.append(c)
        raise ValueError("x")
    r = log
    return r, k


CASES = [
    ("t_closure", [3]),
    ("t_errors", [3]),
    ("t_data", [3]),
    ("t_deco", [3]),
    ("t_later", [3]),
    ("t_local_base", [3]),
    ("t_name", [3]),
    ("t_deep", [3]),
    ("t_gen", [3]),
    ("t_ctx", [3]),
]
