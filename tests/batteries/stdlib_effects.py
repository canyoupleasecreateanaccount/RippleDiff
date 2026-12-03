"""Standard-library calls whose effects are outside the simulation:
loggers, locks, warning filters and `contextlib.nullcontext` do nothing
to values; `os.path` follows POSIX (`posixpath`)."""

import contextlib
import logging
import os
import os.path
import posixpath
import threading
import warnings
from os.path import basename, join

logger = logging.getLogger(__name__)
_lock = threading.Lock()


class Box:
    def __init__(self):
        self.lock = threading.RLock()
        self.log = logging.getLogger("box")
        self.v = 0

    def put(self, n):
        with self.lock:
            self.log.debug("put %s", n)
            self.v = n
        return self.v


def log_and_add(a, b):
    logger.debug("adding %s %s", a, b)
    logger.info("x")
    logging.warning("module-level %s", a)
    return a + b


def locked(n):
    with _lock:
        n += 1
    return n


def box_put(n):
    return Box().put(n)


def warn_and_return(n):
    warnings.warn("careful", DeprecationWarning)
    with warnings.catch_warnings():
        warnings.simplefilter("ignore")
        n = n + 1
    return n


def nullctx(n):
    with contextlib.nullcontext(n) as v:
        return v * 3


def raise_in_lock(n):
    try:
        with _lock:
            raise ValueError("bad")
    except ValueError:
        return n
    return -1


def acquire(n):
    got = _lock.acquire()
    _lock.release()
    return got, n


def paths(p):
    return (
        os.path.split(p),
        os.path.basename(p),
        os.path.dirname(p),
        os.path.splitext(p),
        os.path.isabs(p),
        os.path.normpath(p),
    )


def joins(a, b, c):
    return os.path.join(a, b), join(a, b, c), posixpath.join(a, "/abs", c)


def join_bad(a):
    return os.path.join(a, 1)


def seps():
    return os.sep, os.path.sep, os.extsep, os.curdir, os.pardir, os.pathsep, basename("/x/y.z")


CASES = [
    ("log_and_add", [1, 2]),
    ("locked", [4]),
    ("box_put", [5]),
    ("warn_and_return", [6]),
    ("nullctx", [7]),
    ("raise_in_lock", [8]),
    ("acquire", [9]),
    ("paths", ["/usr/lib/python3.12/os.py"]),
    ("paths", ["relative/dir/"]),
    ("paths", [""]),
    ("paths", ["/"]),
    ("paths", ["//double//slash/../x/./y"]),
    ("paths", [".bashrc"]),
    ("paths", ["a/b.tar.gz"]),
    ("paths", ["...dots"]),
    ("paths", ["../../up"]),
    ("paths", ["///three"]),
    ("joins", ["a", "b", "c"]),
    ("joins", ["a/", "/b", ""]),
    ("joins", ["", "", ""]),
    ("join_bad", ["a"]),
    ("seps", []),
]
