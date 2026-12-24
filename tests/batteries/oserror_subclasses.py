"""Classes over OSError, attributes and texts of its instances."""


class Mine(OSError):
    pass


class Io(IOError):
    def __init__(self, path):
        super().__init__(2, "gone", path)
        self.path = path


def a1(x):
    if x:
        raise IOError("bad")
    raise EnvironmentError(x)


def a2():
    try:
        raise IOError(13, "x")
    except PermissionError as e:
        return str(e), repr(e), type(e).__name__


def a3():
    e = Mine(2, "m")
    return str(e), e.errno, e.strerror, e.args, type(e).__name__


def a4():
    e = Io("p")
    return str(e), e.errno, e.filename, e.path, e.args


def a5():
    try:
        raise Io("p")
    except FileNotFoundError:
        return 1
    except OSError as e:
        return str(e)


def a6(x):
    try:
        raise SystemExit(x)
    except SystemExit as e:
        return e.code


def a7(x):
    e = StopIteration(x)
    return e.value, StopIteration().value, SystemExit().code, SystemExit(1, 2).code


def a8():
    return (
        IOError is OSError,
        EnvironmentError.__name__,
        issubclass(FileNotFoundError, IOError),
    )


def b1():
    e = ImportError("m")
    return e.msg, e.name, str(e)


def b2(d):
    try:
        return d["x"]
    except (IOError, KeyError) as e:
        return type(e).__name__


def b3(n):
    e = OSError(n, "text", "f1", None, "f2")
    return str(e), e.filename2, e.args, repr(e)


def b4(n):
    raise PermissionError(n, "text", "f1")


CASES = [
    ("a1", [0]),
    ("a1", [1]),
    ("a2", []),
    ("a3", []),
    ("a4", []),
    ("a5", []),
    ("a6", [3]),
    ("a6", ["t"]),
    ("a6", [None]),
    ("a7", [5]),
    ("a8", []),
    ("b1", []),
    ("b2", [{}]),
    ("b3", [2]),
    ("b3", [5]),
    ("b4", [13]),
]
