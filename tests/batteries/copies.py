"""copy.copy and copy.deepcopy: copy hooks, memo, state."""

import copy
import functools


class Plain:
    def __init__(self, x):
        self.x = x


class Deep:
    def __init__(self, x):
        self.x, self.log = x, []

    def __deepcopy__(self, memo):
        new = type(self)(copy.deepcopy(self.x, memo))
        new.log = self.log + ["deep"]
        return new


class Both:
    def __init__(self, items):
        self.items, self.cached = items, True

    def __copy__(self):
        new = Both(list(self.items))
        new.cached = False
        return new

    def __deepcopy__(self, memo):
        return copy.copy(self)


class Classic:
    def __init__(self, left, right=None):
        self.left, self.right = left, right

    def __deepcopy__(self, memo):
        cls = self.__class__
        new = cls.__new__(cls)
        memo[id(self)] = new
        for k, v in self.__dict__.items():
            setattr(new, k, copy.deepcopy(v, memo))
        return new


class State:
    def __init__(self, n):
        self.n, self.lock = n, "lock"

    def __getstate__(self):
        state = self.__dict__.copy()
        del state["lock"]
        return state

    def __setstate__(self, state):
        self.__dict__.update(state)
        self.lock = "new"


class Reduced:
    def __init__(self, a, b=0):
        self.a, self.b = a, b
        self.made = "init"

    def __reduce__(self):
        return Reduced, (self.a, self.b + 1), {"extra": [self.a]}


class ReducedPlain(Reduced):
    def __reduce__(self):
        return ReducedPlain, (self.a,)


class Named:
    def __reduce__(self):
        return "NAMED"


NAMED = Named()


class ReduceEx:
    def __init__(self, a):
        self.a = a

    def __reduce_ex__(self, protocol):
        return ReduceEx, ([self.a, protocol],)


class Args:
    def __new__(cls, a, b):
        self = super().__new__(cls)
        self.sum = a + b
        return self

    def __getnewargs__(self):
        return self.sum, 1


class Single:
    one = None

    def __new__(cls):
        if cls.one is None:
            cls.one = super().__new__(cls)
        return cls.one


class Asks:
    def __init__(self):
        self.seen = []

    def __getattr__(self, name):
        if name.startswith("__"):
            raise AttributeError(name)
        return name.upper()


class Gives:
    """`__getattr__` that gives something for every name."""

    def __init__(self, inner):
        self.inner = inner

    def __getattr__(self, name):
        if name == "inner":
            raise AttributeError(name)
        return None


class Broken:
    def __init__(self, inner):
        self.inner = inner

    def __getattr__(self, name):
        return getattr(self.inner, name)


class Slots:
    __slots__ = ("a", "b")

    def __init__(self, a, b):
        self.a, self.b = a, b


class Oops(Exception):
    def __init__(self, code, text="?"):
        super().__init__(code)
        self.code, self.text = code, text


class Bad(Exception):
    def __init__(self, code, text):
        super().__init__(f"{code}: {text}")


def show(v):
    if isinstance(v, (list, tuple)):
        return [show(x) for x in v]
    if isinstance(v, dict):
        return {k: show(x) for k, x in v.items()}
    if hasattr(v, "__dict__"):
        return type(v).__name__, {k: show(x) for k, x in vars(v).items()}
    return v


def caught(f):
    try:
        return f()
    except (TypeError, AttributeError) as e:
        return type(e).__name__, str(e)


def d1(x):
    a = Deep([x])
    b, c = copy.deepcopy(a), copy.copy(a)
    return show(b), b.x is a.x, show(c), c.x is a.x


def d2(x):
    a = Deep([x])
    r = copy.deepcopy({"k": [a, a], "t": (a, 1)})
    return show(r), r["k"][0] is r["k"][1], r["t"][0] is r["k"][0], r["k"][0] is a


def d3(x):
    a = Both([x])
    return show(copy.deepcopy(a)), show(copy.copy(a)), show(copy.deepcopy([a])), a.cached


def d4(x):
    a = Classic(x)
    a.right = Classic(a, [x])
    b = copy.deepcopy(a)
    return b.right.left is b, b.right.right, b is a, b.left


def d5(x):
    shared = [x]
    r = copy.deepcopy([Classic(shared), shared, Classic(shared, shared)])
    r[1].append(9)
    return show(r), shared


def d6(x):
    a = State([x])
    b, c = copy.copy(a), copy.deepcopy(a)
    return show(b), b.n is a.n, show(c), c.n is a.n


def d7(x):
    a = Reduced([x], 3)
    b, c = copy.copy(a), copy.deepcopy(a)
    return show(b), b.a is a.a, show(c), c.a is a.a, c.a is c.extra[0]


def d8(x):
    a = ReducedPlain(x, 5)
    return show(copy.copy(a)), show(copy.deepcopy([a]))


def d9(x):
    return copy.copy(NAMED) is NAMED, copy.deepcopy([NAMED])[0] is NAMED


def d10(x):
    return show(copy.copy(ReduceEx(x))), show(copy.deepcopy(ReduceEx([x])))


def d11(x):
    a = Args(x, 2)
    a.more = [x]
    b = copy.deepcopy(a)
    return show(b), b.more is a.more, show(copy.copy(a))


def d12(x):
    Single.one = None
    a = Single()
    a.x = [x]
    return copy.copy(a) is a, copy.deepcopy(a) is a, a.x


def d13(x):
    a = Asks()
    a.seen.append(x)
    b, c = copy.copy(a), copy.deepcopy(a)
    return b.seen is a.seen, c.seen is a.seen, c.seen, c.other


def d14(x):
    a = Gives([x])
    b = copy.deepcopy(a)
    return b.inner, b.inner is a.inner, copy.copy(a).inner is a.inner


def d15(x):
    a = Slots([x], 2)
    b, c = copy.copy(a), copy.deepcopy([a, a])
    return b.a is a.a, c[0].a, c[0].a is a.a, c[0] is c[1], c[0].b


def d16(x):
    a = Oops(x, "text")
    b, c = copy.copy(a), copy.deepcopy(a)
    return b.args, b.code, b.text, c.args, c.text, type(c).__name__


def d17(x):
    a = Bad(x, "text")
    return caught(lambda: str(copy.copy(a)))


def d18(x):
    def gen():
        yield x

    g = gen()
    return (
        caught(lambda: copy.copy(g)),
        caught(lambda: copy.deepcopy([g])),
        caught(lambda: copy.deepcopy({"m": copy})),
        caught(lambda: copy.copy({1: 2}.keys())),
        len(copy.copy([g])),
    )


def d19(x):
    a = Plain([x])
    a.go = a.x.append
    a.me = functools.partial(show, a.x)
    b = copy.deepcopy(a)
    return b.x is a.x, b.me() == show(b.x), b.me.args[0] is b.x, b.me.args[0] is a.x


class Method:
    def __init__(self, x):
        self.x = x

    def go(self):
        return self


def d20(x):
    a = Method([x])
    a.held = a.go
    b, c = copy.deepcopy(a), copy.copy(a)
    return b.held() is b, b.held() is a, c.held() is a


def d21(x):
    a, memo = Deep([x]), {}
    b = copy.deepcopy(a, memo)
    c = copy.deepcopy(a, memo)
    d = copy.deepcopy(a, memo=memo)
    e = copy.deepcopy(a, None)
    return b is c, c is d, b is e, memo[id(a)] is b




def d23(x):
    s = copy.deepcopy([{1, 2, x}, frozenset([x]), Deep(1)])
    return sorted(s[0]), sorted(s[1]), type(s[1]).__name__


class Kept:
    """A class that says it is never copied."""

    def __init__(self, x):
        self.x = x

    def __copy__(self):
        return self

    def __deepcopy__(self, memo):
        return self


def d24(x):
    a = Kept([x])
    r = copy.deepcopy({"a": a, "b": [a], "c": [x]})
    return r["a"] is a, r["b"][0] is a, r["c"], copy.copy(a) is a


def d25(x):
    a = Broken(Plain(x))
    try:
        return show(copy.copy(a))
    except RecursionError:
        return "recursion"


class Order:
    log = []

    def __init__(self, n):
        self.n = n

    def __hash__(self):
        return self.n

    def __eq__(self, other):
        return self.n == other.n

    def __deepcopy__(self, memo):
        Order.log.append(self.n)
        return Order(self.n)


def d26(x):
    Order.log = []
    r = copy.deepcopy({Order(1): Order(x), Order(2): [Order(4), Order(5)]})
    return Order.log, [k.n for k in r], [v.n if isinstance(v, Order) else len(v) for v in r.values()]


class NoneState(Plain):
    def __getstate__(self):
        return None

    def __setstate__(self, state):
        self.set = state


class TwoState(Plain):
    def __getstate__(self):
        return {"x": self.x}, {"y": 5}


class Empty:
    def __setstate__(self, state):
        self.set = state


def d27(x):
    e = Empty()
    f = Empty()
    f.x = [x]
    return (
        show(copy.copy(NoneState(x))),
        show(copy.copy(TwoState(x))),
        show(copy.copy(e)),
        show(copy.deepcopy(f)),
    )


CASES = [
    ("d1", [1]),
    ("d1", [7]),
    ("d2", [1]),
    ("d2", [7]),
    ("d3", [1]),
    ("d3", [7]),
    ("d4", [1]),
    ("d4", [7]),
    ("d5", [1]),
    ("d5", [7]),
    ("d6", [1]),
    ("d6", [7]),
    ("d7", [1]),
    ("d7", [7]),
    ("d8", [1]),
    ("d8", [7]),
    ("d9", [1]),
    ("d9", [7]),
    ("d10", [1]),
    ("d10", [7]),
    ("d11", [1]),
    ("d11", [7]),
    ("d12", [1]),
    ("d12", [7]),
    ("d13", [1]),
    ("d13", [7]),
    ("d14", [1]),
    ("d14", [7]),
    ("d15", [1]),
    ("d15", [7]),
    ("d16", [1]),
    ("d16", [7]),
    ("d17", [1]),
    ("d17", [7]),
    ("d18", [1]),
    ("d18", [7]),
    ("d19", [1]),
    ("d19", [7]),
    ("d20", [1]),
    ("d20", [7]),
    ("d21", [1]),
    ("d21", [7]),
    ("d23", [1]),
    ("d23", [7]),
    ("d24", [1]),
    ("d24", [7]),
    ("d25", [1]),
    ("d25", [7]),
    ("d26", [1]),
    ("d26", [7]),
    ("d27", [1]),
    ("d27", [7]),
]
