"""Attributes of wrapped functions, bound methods and lambdas."""

import functools


def names(**types):
    def deco(f):
        if hasattr(f, "_names"):
            args = f._names
        else:
            args = f.__code__.co_varnames[0 : f.__code__.co_argcount]
        f._names = args
        f._types = [types.get(a, "any") for a in args]
        f._marks = getattr(f, "_marks", []) + ["x"]
        return f

    return deco


@names(a="int")
@names(b="str")
def two(a, b=2, *rest, c=3, **more):
    z = a
    return z


def check(f):
    if hasattr(f, "_names"):
        n = f._names
    else:
        n = f.__code__.co_varnames[: f.__code__.co_argcount]

    @functools.wraps(f)
    def new(*args):
        return dict(zip(n, args)), f(*args)

    new._orig = n
    return new


@check
def add(x, y):
    return x + y


@check
@names(y="int")
def mul(x, y):
    return x * y


def route(info):
    def deco(f):
        f.description = info
        f.requires = getattr(f, "requires", ()) + (info,)
        return f

    return deco


class Api:
    @route("list all")
    def list(self, n):
        return n

    @route("b")
    @route("a")
    def get(self):
        return 1

    def bare(self):
        return 2

    def show(self, name):
        h = getattr(self, name)
        if hasattr(h, "description"):
            return h.description, h.requires
        return "no " + h.__name__


def later(a, *, k=1):
    return a


later.level = 3
later.tags = ["x"]
later.tags.append("y")


def f1():
    return two._names, two._types, two._marks


def f2():
    return add(1, 2), mul(2, 3), add._orig, mul._orig, add.__name__


def f3():
    a = Api()
    return a.show("list"), a.show("get"), a.show("bare")


def f4():
    return Api.list.description, Api().get.requires, hasattr(Api.bare, "description")


def f5():
    return (
        later.level,
        later.tags,
        later.__defaults__,
        later.__kwdefaults__,
        two.__defaults__,
    )


def f6():
    c = two.__code__
    return (
        c.co_name,
        c.co_argcount,
        c.co_kwonlyargcount,
        c.co_posonlyargcount,
        c.co_varnames[:5],
        c.co_varnames[0],
        bool(c.co_flags & 4),
        bool(c.co_flags & 8),
    )


def f7():
    out = []
    for f in (later, Api().list, len):
        try:
            f.zzz = 1
            out.append(f.zzz)
        except AttributeError as e:
            out.append(str(e))
        try:
            out.append(f.nope)
        except AttributeError as e:
            out.append(str(e))
    return out


def f8():
    g = later
    setattr(g, "n", 1)
    g.n += 1
    return later.n, getattr(later, "m", None), getattr(g, "level", 0)


def f9():
    m = Api().bare
    return m.__func__ is Api.bare, isinstance(m.__self__, Api), m.__doc__


def f10():
    def local(p, q=1):
        return p

    out = [hasattr(local, "x"), local.__defaults__, local.__code__.co_argcount]
    local.x = 5
    try:
        local.y()
    except AttributeError as e:
        out.append(str(e))
    return out + [local.x]


def f11():
    later.__name__ = "renamed"
    later.__doc__ = "text"
    return later.__name__, later.__doc__


def f12():
    f = lambda a, b=1: a
    f.tag = 1
    return f.tag, hasattr(f, "__wrapped__"), hasattr(f, "other")


CASES = [
    ("f1", []),
    ("f2", []),
    ("f3", []),
    ("f4", []),
    ("f5", []),
    ("f6", []),
    ("f7", []),
    ("f8", []),
    ("f9", []),
    ("f10", []),
    ("f11", []),
    ("f12", []),
]
