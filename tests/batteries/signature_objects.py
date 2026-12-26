"""Signatures made, changed and shown."""

import functools
import inspect


def checked(f):
    sig = inspect.signature(f)

    @functools.wraps(f)
    def wrapper(*args, **kwargs):
        bound = sig.bind(*args, **kwargs)
        for name, value in bound.arguments.items():
            note = sig.parameters[name].annotation
            if note is not inspect.Parameter.empty and not isinstance(value, note):
                raise TypeError(f"{name}: {type(value).__name__}")
        return f(*args, **kwargs)

    return wrapper


@checked
def scale(x: int, by: int = 2, *, label: str = "n"):
    return f"{label}{x * by}"


def key_of(f, *args, **kwargs):
    bound = inspect.signature(f).bind(*args, **kwargs)
    bound.apply_defaults()
    return tuple(sorted(bound.arguments.items()))


def cached(f):
    seen = {}

    def inner(*args, **kwargs):
        key = key_of(f, *args, **kwargs)
        if key not in seen:
            seen[key] = f(*args, **kwargs)
        return seen[key], len(seen)

    inner.__signature__ = inspect.signature(f)
    return inner


@cached
def add(a, b=1):
    return a + b


def u1(x):
    return scale(x)


def u2(x):
    return scale(x, by=3, label="q")


def u3(x):
    try:
        return scale(x, 3, 4)
    except TypeError as e:
        return str(e)


def u4(x):
    return add(x), add(x, 1), add(b=1, a=x), add(x, 2)


def u5(x):
    given = {"x": x, "label": "z", "extra": 1}
    sig = inspect.signature(scale)
    return {k: v for k, v in given.items() if k in sig.parameters}


def u6(x):
    sig = inspect.signature(scale)
    b1, b2 = sig.bind(x), sig.bind(x)
    return b1 == b2, repr(b1), b1 != sig.bind(x, 5)


def u7(x):
    params = list(inspect.signature(scale).parameters.values())
    params.append(inspect.Parameter("rest", inspect.Parameter.VAR_KEYWORD))
    sig = inspect.Signature(params, return_annotation=str)
    return str(sig), sig.bind(x, other=1).kwargs, list(sig.parameters)


CASES = [
    ("u1", [4]),
    ("u1", [True]),
    ("u2", [4]),
    ("u3", [4]),
    ("u4", [4]),
    ("u5", [4]),
    ("u6", [4]),
    ("u7", [4]),
]
