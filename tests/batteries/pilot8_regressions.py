"""Gaps found by the eighth pilot: `raise helper(...)` and PEP 479 in generators."""


class AppError(Exception):
    pass


class Validator:
    def _must_implement(self, fn):
        m = "Missing function implementation: {}".format(fn)
        return NotImplementedError(m)

    def _app_error(self, code):
        return AppError("code %d" % code)

    def get_secret(self, key):
        raise self._must_implement("get_secret")

    def check(self, code):
        if code > 1:
            raise self._app_error(code)
        return code


def make_value_error(n):
    return ValueError("bad", n)


def r1(n):
    try:
        Validator().get_secret(n)
    except NotImplementedError as e:
        return ("caught", str(e))


def r2(n):
    Validator().get_secret(n)


def r3(n):
    try:
        return Validator().check(n)
    except AppError as e:
        return ("app", str(e))


def r4(n):
    raise make_value_error(n)


def stops_early(n):
    if n < 1:
        raise StopIteration()
    yield n
    raise StopIteration


def next_inside(xs):
    it = iter(xs)
    while True:
        yield next(it)


def p1(n):
    return list(stops_early(n))


def p2(n):
    try:
        return list(stops_early(n))
    except RuntimeError as e:
        return ("runtime", str(e))


def p3(xs):
    try:
        return list(next_inside(xs))
    except RuntimeError as e:
        return ("runtime", str(e))


def e1(n):
    e = ValueError("bad", n)
    return (str(e), repr(e), e.args, isinstance(e, ValueError), isinstance(e, Exception))


def e2(n):
    return (str(KeyError(n)), repr(NotImplementedError()), str(RuntimeError("x")), type(TypeError("t")).__name__)


def e3(n):
    errors = [ValueError("v%d" % i) for i in range(n)]
    return [str(e) for e in errors]


CASES = [
    ("e1", [3]),
    ("e2", [4]),
    ("e3", [2]),
    ("r1", [1]),
    ("r2", [1]),
    ("r3", [1]),
    ("r3", [5]),
    ("r4", [2]),
    ("p1", [0]),
    ("p1", [2]),
    ("p2", [0]),
    ("p2", [3]),
    ("p3", [[1, 2]]),
]
