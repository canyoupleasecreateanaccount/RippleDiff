"""Values of `C.__dict__`."""

import inspect


class C:
    v = 3

    def m(self):
        return self.v


def f1(n):
    return [k for k, v in vars(C).items() if inspect.isfunction(v)]


def f2(n):
    return [k for k, v in vars(C).items() if isinstance(v, (staticmethod, classmethod))]


def f3(n):
    return [k for k, v in vars(C).items() if isinstance(v, property)]


def f4(n):
    return [k for k, v in C.__dict__.items() if callable(v)], [
        k for k, v in C.__dict__.items() if type(v).__name__ == "function"
    ]


def f5(n):
    return (
        repr(vars(C)["__dict__"])[:12],
        type(vars(C)["__dict__"]).__name__,
        type(vars(C)["__weakref__"]).__name__,
    )


CASES = [
    ("f1", [2]),
    ("f2", [2]),
    ("f3", [2]),
    ("f4", [2]),
    ("f5", [2]),
]
