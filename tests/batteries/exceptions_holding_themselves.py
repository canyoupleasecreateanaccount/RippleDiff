"""Texts of exceptions that are among their own arguments."""


class Both(Exception):
    def __init__(self, message):
        super().__init__(self, message)


class Only(Exception):
    def __init__(self, message):
        super().__init__(self)
        self.message = message


class Key(KeyError):
    def __init__(self, message):
        super().__init__(self, message)


class System(OSError):
    def __init__(self, message):
        super().__init__(self, message)


class Shown:
    def __init__(self, n):
        self.n = n

    def __repr__(self):
        return f"<shown {self.n}>"


class Kept(Exception):
    pass


def texts(m):
    e = Both(m)
    return str(e), repr(e), f"{e}", f"{e!r}", "%s" % e, "{}".format(e)


def endless(m, which):
    e = Only(m) if which else System(m)
    try:
        return str(e)
    except RecursionError:
        return "too deep"


def endless_repr(m):
    try:
        return repr(Only(m))
    except RecursionError as e:
        return type(e).__name__


def key(m):
    e = Key(m)
    return str(e), repr(e)


def inside(m):
    e = Both(m)
    f = Both(e)
    return str(f), repr([f]), str(ValueError(f)), repr(ValueError(e, 1))


def shown(n):
    one = Shown(n)
    return (str(Kept(one)), repr(Kept(one)), str(Kept(one, 2)), str(KeyError(one)),
            repr(Kept([one])), str(ValueError({"a": one})))


def raised(m):
    try:
        raise Both(m)
    except Both as e:
        return e.args[1], e.args[0] is e, len(e.args), str(e)


def uncaught(m):
    raise Both(m)


def chained(m):
    try:
        raise Both(m)
    except Exception as e:
        raise ValueError(f"failed: {e}") from e


def in_a_list(m):
    kept = [m]
    e = ValueError(kept)
    kept.append(e)
    return str(e), len(repr(kept)) > 3


CASES = [
    ("texts", ["x"]),
    ("texts", [3]),
    ("texts", [None]),
    ("endless", ["x", True]),
    ("endless", ["x", False]),
    ("endless_repr", ["x"]),
    ("key", ["x"]),
    ("inside", ["x"]),
    ("inside", [1.5]),
    ("shown", [4]),
    ("raised", ["x"]),
    ("uncaught", ["x"]),
    ("chained", ["x"]),
    ("in_a_list", ["x"]),
]
