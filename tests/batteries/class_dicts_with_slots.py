"""`C.__dict__` of classes with `__slots__`, and of those a decorator changes."""


class A:
    "doc"
    __slots__ = ("b", "a", "__c")
    x = 1

    def f(self):
        self.b = 1


class B(A):
    __slots__ = ("z", "__dict__", "__weakref__")
    y: int = 2


class C(B):
    __slots__ = ()


class D(A):
    y = 1


class E(A):
    __slots__ = ["q"]
    q2 = 1


class F:
    __slots__ = "one"


class G:
    __slots__ = {"one": "doc of one"}


class H:
    __slots__ = ("__weakref__",)


class I(A):
    __slots__ = ("__dict__",)


class J(D):
    __slots__ = ("j",)


def names(n):
    return [list(c.__dict__) for c in (A, B, C, D, E, F, G, H, I, J)][n]


def members(n):
    a = A()
    a.b = n
    held = A.__dict__["b"]
    kinds = [type(v).__name__ for k, v in B.__dict__.items() if k in ("z", "__dict__")]
    return [repr(held), type(held).__name__, held.__get__(a, A), kinds, repr(A.__dict__["_A__c"])]


class flag:
    def __init__(self, func):
        self.flag = func(None)

    def __get__(self, obj, owner):
        return self if obj is None else obj.has(self.flag)

    def __set__(self, obj, on):
        obj.value = obj.value | self.flag if on else obj.value & ~self.flag


def filled(*, inverted=False):
    def decorator(cls):
        cls.FLAGS = {k: v.flag for k, v in cls.__dict__.items() if isinstance(v, flag)}
        cls.DEFAULT = -1 + 2 ** max(cls.FLAGS.values()).bit_length() if inverted else 0
        return cls

    return decorator


class Flags:
    __slots__ = ("value",)

    def __init__(self, **given):
        self.value = self.DEFAULT
        for k, v in given.items():
            if k not in self.FLAGS:
                raise TypeError(f"{k!r} is not a flag")
            setattr(self, k, v)

    def has(self, n):
        return self.value & n == n

    def __iter__(self):
        for k, v in self.__class__.__dict__.items():
            if isinstance(v, flag):
                yield k, self.has(v.flag)


@filled()
class Intents(Flags):
    __slots__ = ()

    @flag
    def guilds(self):
        return 1

    @flag
    def members(self):
        return 2


@filled(inverted=True)
class Channel(Flags):
    @flag
    def joins(self):
        return 1

    @flag
    def tips(self):
        return 4


def flags(n):
    i = Intents(members=n > 1)
    c = Channel(tips=n > 1)
    return [dict(i), dict(c), i.value, c.value, list(Intents.__dict__)[-4:], list(Channel.__dict__)[-5:]]


def refused(n):
    return Intents(bans=n)


CASES = [
    ("names", [0]),
    ("names", [1]),
    ("names", [2]),
    ("names", [3]),
    ("names", [4]),
    ("names", [5]),
    ("names", [6]),
    ("names", [7]),
    ("names", [8]),
    ("names", [9]),
    ("members", [3]),
    ("flags", [1]),
    ("flags", [2]),
    ("refused", [1]),
]
