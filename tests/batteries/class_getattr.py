"""getattr on classes, and the text of exceptions whose __init__ sets
attributes from them."""


class Base(Exception):
    status_code = 500
    quiet = False
    message = ""

    def __init__(self, message=None, status_code=None, *, quiet=None):
        status_code = status_code or getattr(self.__class__, "status_code", None)
        quiet = quiet or getattr(self.__class__, "quiet", None)
        if message is None and self.message:
            message = self.message
        super().__init__(message)
        self.status_code = status_code
        self.quiet = quiet


class Http(Base):
    def __init__(self, message=None, *, quiet=None):
        super().__init__(message, quiet=quiet)


class NotFound(Http):
    status_code = 404
    message = "Not Found"


class Plain:
    kind = "plain"

    @classmethod
    def make(cls, n):
        return cls.kind * n

    @staticmethod
    def twice(n):
        return 2 * n


def g1(x):
    e = NotFound()
    return str(e), repr(e), e.status_code, e.quiet


def g2(x):
    try:
        raise Http("boom %d" % x)
    except Exception as e:
        return str(e), e.status_code


def g3(x):
    return getattr(Plain, "kind"), getattr(Plain, "make")(x), getattr(Plain, "twice")(x)


def g4(x):
    return getattr(NotFound, "status_code", 0) + x, getattr(Plain, "kind", None)


CASES = [
    ("g1", [1]),
    ("g2", [3]),
    ("g3", [2]),
    ("g4", [1]),
]
