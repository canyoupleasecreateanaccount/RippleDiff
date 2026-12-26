"""Attributes exceptions have and lack."""

class Own(ValueError):
    kind = "own"


class Other(KeyError):
    def __init__(self, key, code):
        super().__init__(key)
        self.code = code


def caught(make):
    try:
        raise make()
    except Exception as e:
        return e




def r2():
    return getattr(ValueError("x"), "code", None), getattr(Own("x"), "code", None), getattr(Own("x"), "kind", None)


def r3():
    try:
        ValueError("x").code
    except AttributeError as e:
        return str(e)




def r5():
    return hasattr(OSError(2, "x"), "errno"), hasattr(OSError(2, "x"), "response"), hasattr(KeyError("a"), "key")


def r6():
    try:
        return Other("a", 5).message
    except AttributeError as e:
        return str(e)


def r7():
    try:
        return {}["a"]
    except KeyError as e:
        return getattr(e, "code", "none"), hasattr(e, "args")


def r8():
    e = Own("x")
    e.code = 5
    return e.code, hasattr(e, "nope")


def r9():
    e = ValueError("x")
    e.code = 5
    return e.code, hasattr(e, "nope")


CASES = [
    ("r2", []),
    ("r3", []),
    ("r5", []),
    ("r6", []),
    ("r7", []),
    ("r8", []),
    ("r9", []),
]
