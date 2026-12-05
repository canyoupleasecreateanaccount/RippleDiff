"""inspect predicates on functions, methods, partials and classes."""

import functools
import inspect


async def co(x):
    return x


def gen(x):
    yield x


async def agen(x):
    yield x


def plain(x):
    return x


class K:
    def m(self):
        return 1

    async def am(self):
        return 1

    def gm(self):
        yield 1


def i1(x):
    fs = [co, gen, agen, plain, K().m, K().am, K().gm, K, len, lambda y: y]
    return [
        (inspect.isroutine(f), inspect.iscoroutinefunction(f), inspect.isgeneratorfunction(f), inspect.isasyncgenfunction(f))
        for f in fs
    ]


def i2(x):
    return inspect.isroutine(functools.partial(plain, x)), inspect.isroutine(x), inspect.iscoroutinefunction(x)


def i3(x):
    def deco(f):
        @functools.wraps(f)
        def w(*a):
            return f(*a)
        return w
    return inspect.iscoroutinefunction(deco(co)), inspect.isroutine(deco(co))


CASES = [("i1", [1]), ("i2", [2]), ("i3", [1])]
