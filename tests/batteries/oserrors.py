"""OSError chooses its class by errno."""

import errno
import os


def f1(n):
    try:
        raise OSError(n, "msg")
    except FileNotFoundError:
        return "missing"
    except PermissionError:
        return "denied"
    except OSError as e:
        return type(e).__name__, e.errno, e.strerror, str(e)


def f2(n, name):
    e = OSError(n, "msg", name)
    return type(e).__name__, str(e), e.filename, isinstance(e, FileExistsError)


def f3(n):
    raise OSError(n, "text")


def f5():
    e = FileNotFoundError(2, "no", "a.txt")
    return e.errno, e.strerror, e.filename, str(e), e.args


def f6(n):
    e = IOError(n, "x")
    return type(e).__name__, repr(e)


def f7(x):
    e = OSError(x)
    return e.errno, str(e), e.args, repr(e)


def f8():
    e = OSError(errno.EEXIST, "x")
    return type(e) is FileExistsError, type(e) is OSError


CASES = [
    ("f1", [2]),
    ("f1", [13]),
    ("f1", [17]),
    ("f1", [5]),
    ("f1", [1]),
    ("f1", [104]),
    ("f2", [17, "a"]),
    ("f2", [2, None]),
    ("f2", [22, "b"]),
    ("f3", [2]),
    ("f3", [111]),
    ("f3", [99]),
    ("f5", []),
    ("f6", [13]),
    ("f6", [0]),
    ("f7", ["text"]),
    ("f7", [2]),
    ("f8", []),
]
