"""`with_traceback` and `add_note` of exceptions, also of copies, and
`isinstance` with classes of their family."""

import copy


class Bad(Exception):
    def __init__(self, text, *, code=None):
        super().__init__(text)
        self.code = code


class Loud(Exception):
    def with_traceback(self, tb):
        return "own"


def direct(v):
    e = ValueError(v)
    return e.with_traceback(None) is e, e.args


def copied(n):
    e = Bad("no", code=n)
    c = copy.copy(e).with_traceback(None)
    return type(c).__name__, c.args, c.code, str(c), c is e


def again(n):
    e = Bad("no", code=n)
    try:
        raise copy.copy(e).with_traceback(None)
    except Bad as c:
        return c.code, c is e, str(c)


def refused(v):
    return Bad("x").with_traceback(v)


def own(v):
    return Loud("x").with_traceback(v)


def noted(notes):
    e = KeyError("k")
    for n in notes:
        e.add_note(n)
    return e.__notes__, str(e), e.args


def noted_on_the_way(n):
    try:
        try:
            return 10 // n
        except ZeroDivisionError as e:
            e.add_note(f"n was {n}")
            raise
    except ArithmeticError as e:
        return e.__notes__, str(e)


def no_notes(n):
    e = Bad("x", code=n)
    return hasattr(e, "__notes__"), hasattr(e, "add_note"), hasattr(e, "with_traceback")


def what_it_has(kind, name):
    e = Bad("x") if kind else OSError(2, "x")
    return hasattr(e, name)


def read_without_notes(own, n):
    try:
        raise Bad("x", code=n) if own else IndexError(n)
    except Exception as e:
        return e.__notes__


def notes_or_none(n):
    e = TypeError(n)
    first = getattr(e, "__notes__", None)
    e.add_note("a")
    return first, getattr(e, "__notes__", None)


def bad_note(v):
    OSError("x").add_note(v)


CASES = [
    ("direct", [1]),
    ("direct", ["a"]),
    ("copied", [1]),
    ("again", [4]),
    ("refused", [5]),
    ("refused", ["tb"]),
    ("own", [5]),
    ("noted", [["a", "b"]]),
    ("noted", [["a"]]),
    ("noted_on_the_way", [0]),
    ("noted_on_the_way", [3]),
    ("no_notes", [1]),
    ("what_it_has", [True, "with_traceback"]),
    ("what_it_has", [True, "errno"]),
    ("what_it_has", [True, "code"]),
    ("what_it_has", [True, "nothing"]),
    ("what_it_has", [False, "add_note"]),
    ("what_it_has", [False, "errno"]),
    ("what_it_has", [False, "code"]),
    ("read_without_notes", [True, 1]),
    ("read_without_notes", [False, 1]),
    ("notes_or_none", [1]),
    ("bad_note", [1]),
    ("bad_note", [None]),
]
