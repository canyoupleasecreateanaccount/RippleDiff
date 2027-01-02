"""Functions whose `__defaults__`, `__kwdefaults__` or `__code__` code sets."""


def base(a, b=2, *, c=3):
    return a, b, c


def rebound(a, b=1):
    return a, b


rebound.__defaults__ = (7,)


def kept(a, b=1):
    return a * b


kept.__code__ = kept.__code__.replace(co_name="other")


def at_import(n):
    return rebound(n), kept(n, 5), kept.__code__.co_name, kept.__name__


def new_defaults(n):
    def f(a, b=1):
        return a, b
    f.__defaults__ = (n,)
    return f(0), f(0, 1), f.__defaults__


def none_left(n):
    def f(a=1):
        return a
    f.__defaults__ = None
    try:
        return f()
    except TypeError:
        return "refused", n


def new_kwdefaults(n):
    def f(a, *, b=1):
        return a, b
    f.__kwdefaults__ = {"b": n}
    return f(0), f(0, b=3), f.__kwdefaults__


def set_defaults(f, values):
    f.__defaults__ = values
    return f


def changed_elsewhere(n):
    def f(a, b=1):
        return a, b
    set_defaults(f, (n,))
    return f(0)


def of_module(n):
    old = base.__defaults__, base.__kwdefaults__
    base.__defaults__ = (n,)
    base.__kwdefaults__ = {"c": n + 1}
    try:
        return base(1), base(1, 2), base(1, c=5)
    finally:
        base.__defaults__, base.__kwdefaults__ = old


def back(n):
    of_module(n)
    return base(n)


def of_method(n):
    class Box:
        def put(self, a, b=1):
            return a, b
    Box.put.__defaults__ = (n,)
    return Box().put(0)


class Shelf:
    def put(self, a, b=1, *, c=2):
        return a, b, c


def of_class_method(n):
    old = Shelf.put.__defaults__, Shelf.put.__kwdefaults__
    Shelf.put.__defaults__ = (n, n + 1)
    Shelf.put.__kwdefaults__ = None
    try:
        return Shelf().put(c=0), Shelf().put(5, c=0)
    finally:
        Shelf.put.__defaults__, Shelf.put.__kwdefaults__ = old


def wrong_kind(which):
    def f(a=1):
        return a
    try:
        if which == "defaults":
            f.__defaults__ = [1]
        elif which == "kwdefaults":
            f.__kwdefaults__ = (1,)
        else:
            f.__code__ = "x"
    except TypeError as e:
        return str(e)
    return f()


def generator(n):
    def f(a, b=1):
        yield a
        yield b
    f.__defaults__ = (n,)
    return list(f(3))


def signature(n):
    import inspect

    def f(a, b=1):
        return a, b
    f.__defaults__ = (n,)
    return str(inspect.signature(f)), inspect.signature(f).parameters["b"].default


def fewer(n):
    def f(a=1, b=2, c=3):
        return a, b, c
    f.__defaults__ = (n,)
    try:
        return f(1)
    except TypeError:
        return "refused"


def too_many(n):
    def f(a, b=2):
        return a, b
    f.__defaults__ = (n, n)
    try:
        return f(), f(1, 2, 3)
    except TypeError:
        return "refused"


def flagged(n):
    class Box:
        def put(self, a):
            return a
    Box.put.flag = n
    return Box.put.flag, hasattr(Box().put, "flag"), Box().put(1)


def counted(n):
    class Box:
        def put(self, a):
            Box.put.count = getattr(Box.put, "count", 0) + a
            return Box.put.count
    return Box().put(n), Box().put(n)


CASES = [
    ("flagged", [9]),
    ("counted", [2]),
    ("at_import", [3]),
    ("new_defaults", [9]),
    ("none_left", [9]),
    ("new_kwdefaults", [9]),
    ("of_module", [9]),
    ("changed_elsewhere", [9]),
    ("back", [9]),
    ("of_method", [9]),
    ("of_class_method", [9]),
    ("wrong_kind", ["defaults"]),
    ("wrong_kind", ["kwdefaults"]),
    ("wrong_kind", ["code"]),
    ("generator", [9]),
    ("signature", [9]),
    ("fewer", [9]),
    ("too_many", [9]),
]
