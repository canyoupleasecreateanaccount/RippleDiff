"""asyncio.Lock, Semaphore and Event in a single task: their state is
modeled; waiting for another task is not."""

import asyncio

_LOCK = asyncio.Lock()


class Counter:
    def __init__(self):
        self.lock = asyncio.Lock()
        self.n = 0

    async def bump(self, k):
        async with self.lock:
            inside = self.lock.locked()
            self.n += k
        return self.n, inside, self.lock.locked()


async def counted(k):
    c = Counter()
    await c.bump(k)
    return await c.bump(1)


async def manual(x):
    lock = asyncio.Lock()
    got = await lock.acquire()
    held = lock.locked()
    lock.release()
    return got, held, lock.locked(), x


async def double_release(x):
    lock = asyncio.Lock()
    try:
        lock.release()
    except RuntimeError as e:
        return str(e)
    return x


async def event_flow(flag):
    ev = asyncio.Event()
    before = ev.is_set()
    if flag:
        ev.set()
    if ev.is_set():
        r = await ev.wait()
    else:
        r = None
    ev.clear()
    return before, r, ev.is_set()


async def sem(n):
    s = asyncio.Semaphore(n)
    async with s:
        a = s.locked()
    return a, s.locked()


async def bounded(n):
    s = asyncio.BoundedSemaphore(n)
    try:
        s.release()
    except ValueError as e:
        return str(e)
    return "ok"


async def module_lock(x):
    async with _LOCK as v:
        r = (v, _LOCK.locked(), x * 2)
    return r, _LOCK.locked()


async def raising(x):
    lock = asyncio.Lock()
    try:
        async with lock:
            if x:
                raise KeyError(x)
    except KeyError:
        pass
    return lock.locked()


CASES = [
    ("counted", [2]),
    ("counted", [0]),
    ("manual", [1]),
    ("double_release", [1]),
    ("event_flow", [True]),
    ("event_flow", [False]),
    ("sem", [1]),
    ("sem", [3]),
    ("bounded", [2]),
    ("module_lock", [4]),
    ("raising", [1]),
    ("raising", [0]),
]
