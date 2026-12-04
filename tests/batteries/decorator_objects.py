"""Decorators that are classes of the analyzed code, with and without
arguments, and decorators that read the decorated function's signature."""

import functools


class counted:
    def __init__(self, func):
        self.func = func
        self.calls = 0
        functools.update_wrapper(self, func)

    def __call__(self, *args, **kwargs):
        self.calls += 1
        return self.func(*args, **kwargs)


class tagged:
    def __init__(self, tag):
        self.tag = tag

    def __call__(self, func):
        def inner(x):
            return self.tag + ":" + str(func(x))

        return inner


@counted
def double(x):
    return x * 2


@tagged("t")
def ident(x):
    return x


def use_counted(x):
    return double(x), double(x + 1)


def use_tagged(x):
    return ident(x)


CASES = [
    ("use_counted", [3]),
    ("use_tagged", [7]),
]
