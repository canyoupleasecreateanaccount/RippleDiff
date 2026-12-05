"""`X | Y` on types (Python 3.10+): isinstance, str and repr."""


class Point:
    pass


NUMBER = int | float


def check_inline(x):
    return isinstance(x, int | str)


def check_optional(x):
    return isinstance(x, dict | None)


def check_local(x):
    t = list | tuple | None
    return isinstance(x, t)


def check_module(x):
    return isinstance(x, NUMBER)


def check_nested(x):
    return isinstance(x, (bytes, int | None))


def check_class(x):
    return isinstance(x, Point | None)


def text(x):
    return str(int | str | None)


def text_repeat(x):
    return repr([int | int, float | None])


def type_name(x):
    return type(int | str).__name__


def none_twice(x):
    return None | None


def number_or(x):
    return x | 2


CASES = [
    ("check_inline", [1]),
    ("check_inline", ["a"]),
    ("check_inline", [1.5]),
    ("check_optional", [None]),
    ("check_optional", [{}]),
    ("check_optional", [[]]),
    ("check_local", [None]),
    ("check_local", [[1]]),
    ("check_local", ["s"]),
    ("check_module", [True]),
    ("check_module", [2.5]),
    ("check_module", ["2"]),
    ("check_nested", [None]),
    ("check_nested", [1.0]),
    ("check_class", [None]),
    ("check_class", [3]),
    ("text", [0]),
    ("text_repeat", [0]),
    ("type_name", [0]),
    ("none_twice", [0]),
    ("number_or", [1]),
]
