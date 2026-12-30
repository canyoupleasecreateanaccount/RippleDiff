"""Class decorators that read members of the class they are given."""


def seen(cls):
    out = []
    for n in dir(cls):
        try:
            v = getattr(cls, n)
        except AttributeError:
            continue
        out.append(n)
    cls.found = out
    return cls


def one(name):
    def of(cls):
        cls.found = callable(getattr(cls, name))
        return cls
    return of


@seen
class A:
    def one(self):
        return 1


@one("__dict__")
class B:
    pass


@one("__weakref__")
class C:
    pass


@one("__init_subclass__")
class D:
    pass


@one("__class__")
class E:
    pass


@one("__doc__")
class F:
    pass


@one("__eq__")
class G:
    def x(self):
        return 1


def a():
    return "one" in A.found


def b():
    return B.found


def c():
    return C.found


def d():
    return D.found


def e():
    return E.found


def f():
    return F.found


def g():
    return G.found


def documented(text):
    def of(cls):
        cls.__doc__ = text
        return cls
    return of


def shared(cls):
    cls.__doc__ = (cls.__doc__ or "") + " more"
    return cls


@documented("given")
class H:
    pass


@documented("given")
class I:
    """Own."""


@shared
class J:
    """Own."""


@shared
class K:
    pass


def docs():
    return H.__doc__, I.__doc__, J.__doc__, K.__doc__, H().__doc__, getattr(J, "__doc__"), getattr(K(), "__doc__")


def undecorated():
    return A.__doc__, B().__doc__


CASES = [("a", []), ("b", []), ("c", []), ("d", []), ("e", []), ("f", []), ("g", []), ("docs", []), ("undecorated", [])]
