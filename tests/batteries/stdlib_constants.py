"""Plain standard-library constants (Linux), threading.local and no-op calls."""
import codecs
import contextlib
from contextlib import suppress
import io
import logging
import os
import select
import subprocess
import threading
import warnings


def k1(i):
    return (
        os.SEEK_SET, os.SEEK_CUR, os.SEEK_END, io.SEEK_END, os.O_RDONLY, os.O_WRONLY | os.O_CREAT | os.O_TRUNC,
        os.O_RDWR | os.O_APPEND | os.O_EXCL, os.F_OK, os.R_OK | os.W_OK | os.X_OK, subprocess.PIPE, subprocess.STDOUT,
        subprocess.DEVNULL, select.POLLIN | select.POLLPRI, select.POLLOUT, select.POLLERR | select.POLLHUP | select.POLLNVAL,
        codecs.BOM_UTF8, codecs.BOM_UTF16_LE, codecs.BOM_UTF16_BE, codecs.BOM_UTF32_LE, codecs.BOM_UTF32_BE,
        codecs.BOM_UTF16, codecs.BOM_UTF32, codecs.BOM, b"\xef\xbb\xbfabc".startswith(codecs.BOM_UTF8), i,
    )


def k2(i):
    loc = threading.local()
    loc.value = i
    out = [loc.value, getattr(loc, "missing", "dflt"), hasattr(loc, "value"), hasattr(loc, "other"), type(loc).__name__]
    try:
        loc.other
    except AttributeError as e:
        out.append(str(e))
    warnings.warn_explicit("msg", UserWarning, "f.py", 1) if i < 0 else None
    logging.addLevelName(5, "TRACE")
    return out


class Oops(ValueError):
    pass


def k3(i):
    out = []
    data = {"a": 1}
    with suppress(KeyError):
        out.append(data["a" if i % 2 else "b"])
        out.append("after")
    with contextlib.suppress(LookupError, TypeError):
        [1][i]
    out.append("x")
    with suppress(ValueError):
        if i > 1:
            raise Oops("o")
        out.append("no raise")
    try:
        with suppress(KeyError):
            raise IndexError("i")
    except IndexError as e:
        out.append(str(e))
    with suppress((OSError, ZeroDivisionError)):
        out.append(1 // (i - 1))
    return out


CASES = [
    ('k1', [0]),
    ('k2', [0]),
    ('k2', [3]),
    ('k3', [0]),
    ('k3', [1]),
    ('k3', [2]),
]
