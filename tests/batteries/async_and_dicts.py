"""`async for`, async generators and comprehensions; `vars(x)` and
`x.__dict__` read and changed; types and builtin functions held in
variables."""

import asyncio
import json
import sys
import types
from dataclasses import dataclass, field
from datetime import date, timedelta
from decimal import Decimal


async def nums(n):
    for i in range(n):
        yield i * 2


async def log_nums(n, log):
    log.append("start")
    try:
        for i in range(n):
            log.append(i)
            yield i
    finally:
        log.append("end")


def t_async_for(k: int):
    async def run():
        t = []
        async for x in nums(k % 4 + 1):
            if x == 4:
                continue
            t.append(x)
        else:
            t.append("done")
        return t, [y async for y in nums(3) if y], {y: 1 async for y in nums(2)}

    r = asyncio.run(run())
    return r, k


class It:
    def __init__(self, n):
        self.n = n

    def __aiter__(self):
        return self

    async def __anext__(self):
        if self.n == 0:
            raise StopAsyncIteration
        self.n -= 1
        return self.n


class Gen:
    def __init__(self, xs):
        self.xs = xs

    async def __aiter__(self):
        for x in self.xs:
            yield x + 1


async def co(k):
    a = [x async for x in It(3)]
    b = [x async for x in Gen([1, 2, k])]
    return a, b


def t_aiter(k: int):
    r = asyncio.run(co(k))
    return r, k


async def bad(k):
    async for x in [1, 2]:
        pass


def t_async_bad(k: int):
    try:
        asyncio.run(bad(k))
        r = None
    except TypeError as e:
        r = type(e).__name__
    return r, k


async def early(k, log):
    async for x in log_nums(5, log):
        if x == 1:
            return x


class A:
    kind = "c"

    def __init__(self, a, b=2):
        self.a = a
        self.b = b

    @property
    def p(self):
        return 5

    def clone(self):
        o = A.__new__(A)
        o.__dict__.update(self.__dict__)
        return o

    def js(self):
        d = dict(self.__dict__)
        d["z"] = 1
        return d

    def viewkeys(self):
        d = vars(self)
        return [k for k in d], len(d), "a" in d, d.get("q", 7)


def t_dict(k: int):
    a = A(k)
    c = a.clone()
    c.b = 5
    c.new = 1
    r = (
        a.js(),
        c.js(),
        vars(c) == vars(a),
        a.viewkeys(),
        {**vars(c), "b": 0},
        json.dumps(a.__dict__),
    )
    return r, k


def t_dict_kw(k: int):
    a = A(k)
    b = A(**vars(a))
    b.__dict__.update(a=9, zz=3)
    r = b.a, b.zz, b.b, f"{a.__dict__}", str(vars(b))
    return r, k


@dataclass
class D:
    x: int
    y: list = field(default_factory=list)

    def copy(self, **kw):
        return D(**{**self.__dict__, **kw})


def t_dc_dict(k: int):
    d = D(k)
    e = d.copy(x=4)
    e.y.append(1)
    r = d, e, d.y is e.y
    return r, k


def t_types(k: int):
    def g():
        yield 1

    vals = [1, "a", None, g(), g, len, A(1).js, A, sys, 1.5, [1]]
    ts = [
        types.GeneratorType,
        types.FunctionType,
        types.MethodType,
        types.ModuleType,
        types.NoneType,
        types.BuiltinFunctionType,
    ]
    r = [
        [
            isinstance(v, t)
            for t in (
                types.GeneratorType,
                types.FunctionType,
                types.MethodType,
                types.ModuleType,
                types.NoneType,
                types.BuiltinFunctionType,
            )
        ]
        for v in vals
    ]
    r.append(isinstance(k, (str, types.GeneratorType)))
    r.append(isinstance("s", (str, types.GeneratorType)))
    return r, k


def t_values(k: int):
    f = Decimal
    d = date
    td = timedelta
    conv = {"d": Decimal, "i": int, "l": list, "s": set, "b": bool}
    r = [
        str(f(k) + 1),
        str(d(2020, 1, 2) + td(days=k)),
        conv["i"]("5"),
        conv["l"]((1, 2)),
        conv["s"]([1, 1]),
        conv["b"](k),
        str(conv["d"]("1.5")),
    ]
    return r, k


def t_builtin_values(k: int):
    ops = [reversed, enumerate, zip, sorted]
    r = [
        list(ops[0]([1, 2, k])),
        list(ops[1](["a", "b"])),
        list(ops[2]([1, 2], [3, 4])),
        ops[3]([3, 1, k]),
    ]
    chk = isinstance
    r.append(chk(k, int))
    r.append(list(map(hasattr, [A(1), A], ["a", "a"])))
    return r, k


def t_callable(k: int):
    r = [
        callable(x)
        for x in (len, A, A(1), 1, "a", None, lambda: 1, [].append if k < 0 else 5)
    ]
    return r, k


def t_random(k: int):
    a = Decimal
    r = isinstance(a("1"), Decimal), type(a("1")).__name__
    return r, k


CASES = [
    ("t_async_for", [3]),
    ("t_aiter", [3]),
    ("t_async_bad", [3]),
    ("t_dict", [3]),
    ("t_dict_kw", [3]),
    ("t_dc_dict", [3]),
    ("t_types", [3]),
    ("t_values", [3]),
    ("t_builtin_values", [3]),
    ("t_callable", [3]),
    ("t_random", [3]),
]
