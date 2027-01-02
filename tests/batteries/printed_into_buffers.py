"""What `print` writes when `sys.stdout` is a buffer: set by hand, with
`redirect_stdout` and `redirect_stderr`, nested, and left by an exception."""

import contextlib
import io
import sys
from contextlib import redirect_stdout


def shout(text):
    print(text.upper())


class Log:
    def __init__(self):
        self.parts = []

    def write(self, text):
        self.parts.append(text)
        return len(text)

    def flush(self):
        self.parts.append("(flush)")


def redirected(n):
    out = io.StringIO()
    with contextlib.redirect_stdout(out):
        print(n, n + 1, sep="-")
        shout("a")
    print("not in it", file=sys.stderr)
    return out.getvalue()


def bound(text):
    with redirect_stdout(io.StringIO()) as out:
        print(text, end="")
        sys.stdout.write("|")
    return [out.getvalue(), out.closed]


def nested(n):
    first, second = io.StringIO(), io.StringIO()
    with redirect_stdout(first):
        print("one", n)
        with redirect_stdout(second):
            print("two", n)
        print("three", n)
    return first.getvalue(), second.getvalue()


def both(n):
    out, err = io.StringIO(), io.StringIO()
    with redirect_stdout(out), contextlib.redirect_stderr(err):
        print("out", n)
        print("err", n, file=sys.stderr)
        print("none", n, file=None)
    return out.getvalue(), err.getvalue()


def raised(n):
    out = io.StringIO()
    try:
        with redirect_stdout(out):
            print("before")
            print(10 // n)
            print("after")
    except ZeroDivisionError as e:
        print("gone", file=sys.stderr)
        return [out.getvalue(), str(e)]
    return [out.getvalue()]


def given_up(n):
    out = io.StringIO()
    for i in range(n):
        with redirect_stdout(out):
            if i == 2:
                break
            print(i)
    print("outside", file=sys.stderr)
    return out.getvalue()


def by_hand(n):
    before = sys.stdout
    sys.stdout = io.StringIO()
    try:
        print(n)
        print([n], {"n": n})
        return sys.stdout.getvalue()
    finally:
        sys.stdout = before


def own_writer(n):
    log = Log()
    with redirect_stdout(log):
        print("x", n)
    return log.parts


def given_file(n):
    first, second = io.StringIO(), io.StringIO()
    with redirect_stdout(first):
        print("to second", n, file=second)
        print("to first", n)
    return first.getvalue(), second.getvalue()


CASES = [
    ("redirected", [1]),
    ("redirected", [2.5]),
    ("bound", ["text"]),
    ("bound", [""]),
    ("bound", [None]),
    ("nested", [3]),
    ("both", [4]),
    ("raised", [0]),
    ("raised", [5]),
    ("given_up", [1]),
    ("given_up", [5]),
    ("by_hand", [7]),
    ("by_hand", ["a"]),
    ("own_writer", [8]),
    ("given_file", [9]),
]
