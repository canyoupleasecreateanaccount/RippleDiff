"""Async functions and await, callable objects, functions held in attributes."""
import asyncio


async def fetch(n):
    await asyncio.sleep(0)
    return n * 2


async def total(n):
    a = await fetch(n)
    b = await fetch(a)
    return a + b


async def forgot(n):
    coro = fetch(n)
    kind = type(coro).__name__
    value = await coro
    return [kind, value]


async def twice(n):
    coro = fetch(n)
    await coro
    return await coro


async def bad_await(n):
    return await n


class Scale:
    def __init__(self, k):
        self.k = k

    def __call__(self, x, offset=0):
        return x * self.k + offset


class Pipeline:
    def __init__(self, step, check):
        self.step = step
        self.check = check

    def run(self, x):
        y = self.step(x)
        return self.check(y)


def double(x):
    return x * 2


def c1(n):
    s = Scale(3)
    p = Pipeline(s, bool)
    q = Pipeline(double, str)
    r = Pipeline(lambda v: v - n, abs)
    return [s(n), s(n, offset=1), p.run(0), q.run(n), r.run(1), list(map(Scale(2), [1, 2])), callable(s)]


def c2(n):
    p = Pipeline(5, str)
    return p.run(n)


CASES = [
    ("total", [3]),
    ("forgot", [4]),
    ("twice", [1]),
    ("bad_await", [1]),
    ("c1", [5]),
    ("c2", [1]),
]
