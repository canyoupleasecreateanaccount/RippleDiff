"""`async with` and `with` over classes and generators, tracebacks in `__exit__`."""

import asyncio
from contextlib import asynccontextmanager, contextmanager, suppress


class Client:
    def __init__(self, n):
        self.n = n
        self.log = []

    async def __aenter__(self):
        self.log.append("in")
        return self

    async def __aexit__(self, *exc):
        self.log.append(("out", exc[0].__name__ if exc[0] else None))
        return self.n > 5

    async def get(self, k):
        if k < 0:
            raise ValueError(k)
        return self.n + k


@asynccontextmanager
async def session(n):
    c = Client(n)
    c.log.append("open")
    try:
        yield c
    finally:
        c.log.append("close")


async def a1(n):
    async with Client(n) as c:
        r = await c.get(1)
    return r, c.log


async def a2(n):
    async with Client(n) as c:
        r = await c.get(-1)
    return c.log


async def a3(n):
    async with session(n) as c:
        r = await c.get(1)
    return r, c.log


async def a4(n):
    keep = []
    try:
        async with session(n) as c:
            keep.append(c)
            await c.get(-1)
    except ValueError as e:
        return str(e), keep[0].log


def run(f, n):
    return asyncio.run(f(n))


def b1(n):
    return run(a1, n)


def b2(n):
    return run(a2, n)


def b3(n):
    return run(a3, n)


def b4(n):
    return run(a4, n)


class Holder:
    def __init__(self):
        self.count = 0

    @asynccontextmanager
    async def busy(self, by):
        self.count += by
        try:
            yield self.count
        finally:
            self.count -= by

    async def use(self, by):
        async with self.busy(by) as n:
            seen = (n, self.count)
        return seen, self.count


def b5(n):
    return asyncio.run(Holder().use(n))


@asynccontextmanager
async def quiet(n):
    try:
        yield n
    except ValueError:
        pass


async def a6(n):
    async with quiet(n) as q:
        raise ValueError(q)
    return "after"


def b6(n):
    return run(a6, n)


async def a7(n):
    cm = session(n)
    c = await cm.__aenter__()
    c.log.append("mid")
    await cm.__aexit__(None, None, None)
    return c.log


async def a8(n):
    async with session(n) as c, quiet(c.n) as q:
        return c.log + [q]


def b8(n):
    return run(a8, n)


class Quiet:
    def __init__(self, *skip):
        self.skip = skip
        self.seen = []

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        kind, err, tb = exc
        self.seen.append((kind and kind.__name__, str(err), tb is None))
        return kind is not None and issubclass(kind, self.skip)


def c1(n):
    q = Quiet(ValueError, KeyError)
    with q as inner:
        if n > 2:
            raise ValueError("big")
        inner.seen.append(n)
    return q.seen


def c2(n):
    q = Quiet(KeyError)
    try:
        with q:
            {}[n]
        with q:
            raise TypeError(n)
    except TypeError as e:
        return q.seen, e.args


def c3(n):
    out = []

    @contextmanager
    def inner(k):
        out.append(("in", k))
        yield k + n
        out.append("out")

    with inner(1) as v:
        out.append(v)
    cm = inner(5)
    out.append("made")
    with cm as w, inner(7) as z:
        out.append((w, z))
    return out


def c4(n):
    async def go():
        @asynccontextmanager
        async def inner(k):
            yield k + n

        async with inner(1) as v:
            return v

    return asyncio.run(go())


def c5(n):
    with suppress(KeyError):
        return {}[n]
    return "gone"


async def outer(n):
    async with session(n) as c:
        for k in range(3):
            if k == n:
                return k, c.log
        else:
            c.log.append("none")
    return c.log


def c6(n):
    return asyncio.run(outer(n))


class Pool:
    def __init__(self):
        self.free = [1, 2]

    @asynccontextmanager
    async def take(self):
        item = self.free.pop()
        try:
            yield item
        finally:
            self.free.append(item)

    @asynccontextmanager
    async def two(self):
        async with self.take() as a, self.take() as b:
            yield a, b


async def pooled():
    p = Pool()
    async with p.two() as got:
        inside = list(p.free)
    return got, inside, p.free


def c7(n):
    return asyncio.run(pooled())


async def bad(n):
    try:
        async with n:
            pass
    except TypeError as e:
        return str(e)


def c8(n):
    return asyncio.run(bad(n))


CASES = [
    ("b1", [3]),
    ("b2", [3]),
    ("b2", [9]),
    ("b3", [3]),
    ("b4", [3]),
    ("b5", [2]),
    ("b6", [2]),
    ("b8", [2]),
    ("c1", [1]),
    ("c1", [5]),
    ("c2", [1]),
    ("c3", [1]),
    ("c4", [1]),
    ("c5", [1]),
    ("c6", [1]),
    ("c6", [5]),
    ("c7", [1]),
    ("c8", [1]),
]
