"""`await` of an object whose class has its own `__await__`."""

import asyncio


class Given:
    def __init__(self, v):
        self.v = v
        self.seen = []

    def __await__(self):
        self.seen.append(self.v)
        if self.v is None:
            raise ValueError("nothing")
        return self.v
        yield


class Waits:
    def __init__(self, v):
        self.v = v

    def __await__(self):
        yield
        yield from asyncio.sleep(0).__await__()
        return self.v * 2


class Handed:
    def __init__(self, v):
        self.v = v

    async def _run(self):
        await asyncio.sleep(0)
        return [self.v]

    def __await__(self):
        return self._run().__await__()


class Inner:
    def __init__(self, v):
        self.v = v

    def __await__(self):
        got = yield from Handed(self.v).__await__()
        more = yield from Waits(self.v)._own().__await__()
        return got + [more]


async def _own(self):
    return "own", self.v


Waits._own = _own


class Wrong:
    def __await__(self):
        return 3


class NoAwait:
    pass


async def given(v):
    g = Given(v)
    try:
        return await g, g.seen
    except ValueError as e:
        return str(e), g.seen


async def waits(v):
    return await Waits(v)


async def handed(v):
    return await Handed(v)


async def inner(v):
    return await Inner(v)


async def wrong(v):
    try:
        return await (Wrong() if v else NoAwait())
    except TypeError as e:
        return type(e).__name__


async def gathered(a, b):
    return await asyncio.gather(Handed(a), Waits(b))


async def twice(v):
    h = Handed(v)
    return await h, await h


CASES = [
    ("given", [3]),
    ("given", [None]),
    ("waits", [3]),
    ("handed", [3]),
    ("inner", [3]),
    ("wrong", [True]),
    ("wrong", [False]),
    ("gathered", [1, "b"]),
    ("twice", [1]),
]
