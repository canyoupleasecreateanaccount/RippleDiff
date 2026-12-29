"""What `raise` does with values that are no written class or call: names,
attributes, items and results of functions."""

import json
import queue
import subprocess
import zipfile
from argparse import ArgumentTypeError


class Base(Exception):
    code = 0

    def __init__(self, text, code=1):
        super().__init__(text)
        self.code = code

    @classmethod
    def bad(cls, text):
        return cls(text, 5)

    @staticmethod
    def worse(text):
        return Base(text, 7)


class Sub(Base):
    pass


class Text(str):
    pass


class Holder:
    error = Sub("of the class")
    kind = Base

    def __init__(self, error):
        self.held = error
        self.kinds = [Base, Sub, KeyError]

    def make(self, text):
        return Base(text, 3)

    def by_attribute(self):
        raise self.held

    def by_class_attribute(self):
        raise self.error

    def by_kind(self):
        raise self.kind("k", 9)

    def by_item(self, i):
        raise self.kinds[i]("x")

    def by_item_alone(self, i):
        raise self.kinds[i]


MADE = Sub("of the module", 4)
TABLE = {"a": ValueError("v"), "b": Sub, "c": 1}


def shown(e):
    return type(e).__name__, str(e), e.args, getattr(e, "code", None)


def of(f, *args):
    try:
        f(*args)
    except Base as e:
        return "base", shown(e)
    except Exception as e:
        return "other", shown(e)
    return "none"


def attribute(kind):
    values = {"own": Sub("s", 2), "value": ValueError("v", 1), "none": None, "class": KeyError}
    return of(Holder(values[kind]).by_attribute)


def class_attribute():
    return of(Holder(None).by_class_attribute)


def kind_of():
    return of(Holder(None).by_kind)


def item(i):
    h = Holder(None)
    return of(h.by_item, i), of(h.by_item_alone, i)


def of_module():
    def f():
        raise MADE

    return of(f)


def of_table(key):
    def f():
        raise TABLE[key]

    return of(f)


def by_function(kind):
    makers = {
        "bad": Base.bad,
        "sub": Sub.bad,
        "worse": Sub.worse,
        "bound": Holder(None).make,
        "lambda": lambda text: ValueError(text, 2),
        "none": lambda text: None,
        "class": lambda text: Sub,
        "text": lambda text: text,
    }

    def f():
        make = makers[kind]
        raise make("t")

    return of(f)


def plain(value):
    def f():
        raise value

    return of(f)


def conditional(first):
    def f():
        raise (ValueError if first else KeyError)

    def g():
        raise (ValueError("a") if first else KeyError("b"))

    def h():
        raise None or Sub("c")

    return of(f), of(g), of(h)


def again(kind):
    try:
        try:
            raise {"own": Sub("x", 3), "value": ValueError("y")}[kind]
        except Exception as e:
            err = e
            raise err
    except Exception as e:
        return shown(e), e is err


def stored():
    errors = []
    for text in ("a", "b"):
        try:
            raise Base(text)
        except Base as e:
            errors.append(e)
    try:
        raise errors[-1]
    except Base as e:
        return shown(e), len(errors), e is errors[1]


def after_the_clause():
    last = None
    for i in range(3):
        try:
            raise ValueError(i)
        except ValueError as e:
            last = e
    try:
        raise last
    except ValueError as e:
        return shown(e)


def by_variable():
    error = Sub
    try:
        raise error("n", code=8)
    except Base as e:
        return shown(e), isinstance(e, Sub), type(e) is Sub


def of_stdlib(kind):
    try:
        if kind == "process":
            raise subprocess.CalledProcessError(2, "ls")
        if kind == "timeout":
            raise subprocess.TimeoutExpired("ls", 3)
        raise ArgumentTypeError("bad")
    except subprocess.SubprocessError as e:
        return "process", isinstance(e, subprocess.CalledProcessError), e is None
    except ArgumentTypeError as e:
        return shown(e)


def plain_of_stdlib(args):
    try:
        raise zipfile.BadZipFile(*args)
    except zipfile.error as e:
        return shown(e), repr(e)


def two_of_stdlib():
    try:
        raise zipfile.BadZipFile("a", 2)
    except Exception as e:
        return shown(e), repr(e), isinstance(e, zipfile.BadZipFile), isinstance(e, ValueError)


def without_arguments(written):
    try:
        if written:
            raise queue.Empty()
        raise queue.Empty
    except queue.Empty as e:
        return shown(e), repr(e)


def key_error(way):
    kind = KeyError
    try:
        if way == 0:
            raise KeyError
        if way == 1:
            raise KeyError()
        if way == 2:
            raise kind
        if way == 3:
            raise kind()
        if way == 4:
            raise kind("a")
        raise kind("a", "b")
    except LookupError as e:
        return shown(e), repr(e)


def kept(way):
    try:
        if way == 0:
            raise subprocess.CalledProcessError(2, ["ls", "x"])
        if way == 1:
            raise subprocess.CalledProcessError(returncode=1, cmd="ls", output="o", stderr=b"e")
        raise subprocess.CalledProcessError(3, "ls", "o", "e")
    except subprocess.CalledProcessError as e:
        return e.returncode, e.cmd, e.output, e.stdout, e.stderr


def kept_by_others(way):
    try:
        if way == 0:
            raise subprocess.TimeoutExpired("ls", timeout=3)
        raise json.JSONDecodeError("bad", "{x", 1)
    except subprocess.TimeoutExpired as e:
        return e.cmd, e.timeout, e.stderr
    except json.JSONDecodeError as e:
        return e.msg, e.doc, e.pos


def outside_a_clause():
    try:
        raise
    except RuntimeError as e:
        return "runtime"


def spread(args):
    try:
        raise Base(*args)
    except Base as e:
        return shown(e)
    except TypeError:
        return "type"


def order(log):
    def make(x):
        log.append(x)
        return x

    try:
        raise Base(make("a"), code=make(2))
    except Base as e:
        return shown(e), log


CASES = [
    ("attribute", ["own"]),
    ("attribute", ["value"]),
    ("attribute", ["none"]),
    ("attribute", ["class"]),
    ("class_attribute", []),
    ("kind_of", []),
    ("item", [0]),
    ("item", [1]),
    ("item", [2]),
    ("of_module", []),
    ("of_table", ["a"]),
    ("of_table", ["b"]),
    ("of_table", ["c"]),
    ("by_function", ["bad"]),
    ("by_function", ["sub"]),
    ("by_function", ["worse"]),
    ("by_function", ["bound"]),
    ("by_function", ["lambda"]),
    ("by_function", ["none"]),
    ("by_function", ["class"]),
    ("by_function", ["text"]),
    ("plain", [None]),
    ("plain", [1]),
    ("plain", ["x"]),
    ("plain", [[1]]),
    ("plain", [{"a": 1}]),
    ("plain", [1.5]),
    ("plain", [True]),
    ("conditional", [True]),
    ("conditional", [False]),
    ("again", ["own"]),
    ("again", ["value"]),
    ("stored", []),
    ("after_the_clause", []),
    ("by_variable", []),
    ("of_stdlib", ["process"]),
    ("of_stdlib", ["timeout"]),
    ("of_stdlib", ["type"]),
    ("plain_of_stdlib", [["a"]]),
    ("two_of_stdlib", []),
    ("without_arguments", [True]),
    ("without_arguments", [False]),
    ("key_error", [0]),
    ("key_error", [1]),
    ("key_error", [2]),
    ("key_error", [3]),
    ("key_error", [4]),
    ("key_error", [5]),
    ("kept", [0]),
    ("kept", [1]),
    ("kept", [2]),
    ("kept_by_others", [0]),
    ("kept_by_others", [1]),
    ("outside_a_clause", []),
    ("spread", [["a"]]),
    ("spread", [["a", 2]]),
    ("spread", [[]]),
    ("order", [[]]),
]
