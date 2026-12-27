"""`co_varnames`, `co_flags` and the like of functions."""

import os


def a1(a, b, *c, d=1, **e):
    try:
        x = a
        if b:
            return x
        y = 1
    except (ValueError, KeyError) as err:
        z = err
    else:
        w = 2
    finally:
        done = a
    return done


def a2(items):
    total = 0
    for i, (k, v) in enumerate(items):
        while k:
            try:
                n = v
                if n:
                    break
                m = 1
            finally:
                last = i
        else:
            other = 3
    return total


def a3(p):
    import os.path as osp
    from sys import argv, path as sp

    with open(p) as fh, open(p) as gh:
        line: str = fh.read()
        unset: int
    count = 0
    count += len(line)
    del gh
    if (q := count) > 1:
        r = q
    return osp, argv, sp


def a4(u):
    global GG
    GG = u
    t = [u][0]
    return t if u else s


def a5(x, y):
    f = lambda: x
    return f, [z for z in y]


def names():
    return (
        a1.__code__.co_varnames,
        a2.__code__.co_varnames,
        a3.__code__.co_varnames,
        a4.__code__.co_varnames,
    )


def prefix():
    c = a5.__code__
    return (
        c.co_varnames[: c.co_argcount],
        c.co_varnames[1],
        a5.__code__.co_varnames[1:2],
    )


def counts():
    return (
        a1.__code__.co_nlocals,
        a3.__code__.co_nlocals,
        a1.__code__.co_flags,
        a2.__code__.co_flags,
    )


CASES = [
    ("names", []),
    ("prefix", []),
    ("counts", []),
]
