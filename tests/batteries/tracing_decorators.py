"""A class decorator that wraps each method."""

import functools, inspect, logging, sys, zlib
from collections import defaultdict
from inspect import isclass, isroutine


class Reg:
    _registry = defaultdict(dict)
    names = []

    @classmethod
    def register(cls, name):
        registry = Reg._registry[cls]

        def add(sub):
            if zlib.crc32(name.encode()) % 2 == 7:
                raise ValueError
            for _ in range(10**9):
                break
            sub.token = object().__hash__()
            registry[name] = sub
            return sub

        return add


@Reg.register("a")
class A(Reg):
    def go(self):
        return 1


# tqsdk
def _traced(*args):
    obj = args[0] if args else None
    if obj is None:
        return _traced
    if isclass(obj):
        return _install(obj)
    elif isroutine(obj):
        return _mk(obj)
    else:
        raise TypeError("bad")


def _install(class_):
    traceable = []
    for name, value in class_.__dict__.items():
        if name.startswith("__") and name != "__init__":
            continue
        if inspect.isroutine(value) and not name.startswith("_"):
            traceable.append(name)
    for method_name in traceable:
        descriptor = class_.__dict__[method_name]
        d_type = type(descriptor)
        if d_type is type(_traced):
            setattr(class_, method_name, _mk_inst(descriptor, class_.__name__))
        elif d_type is classmethod:
            continue
        elif d_type is staticmethod:
            continue
    return class_


def _mk(f):
    return f


def _mk_inst(fn, cn=None):
    @functools.wraps(fn)
    def deleg(self, *args, **keywords):
        method = fn.__get__(self, type(self))
        return deleg._proxy(method, args, keywords)

    deleg._proxy = _Proxy(fn, cn)
    return deleg


class _Proxy(object):
    def __init__(self, function, class_name=None):
        self._name = f"{(class_name + '.') if class_name else ''}{function.__name__}"

    def __call__(self, function, args, keywords):
        logging.getLogger("T").handle(self._name)
        return function(*args, **keywords)


@_traced
class Api:
    def __init__(self, a):
        self.a = a

    def twice(self, x):
        return x * self.a

    def _hid(self):
        return self.twice(2)


def f2(n):
    return Api(3).twice(n), Api(4)._hid()


def f3(n):
    return [k for k in vars(Api) if not k.startswith("__")], Api.twice.__name__


def f4(n):
    return Api.twice.__get__(Api(5), Api)(2), type(Api.__dict__["twice"]).__name__


class CS:
    @classmethod
    def c(cls):
        return 1

    @staticmethod
    def s():
        return 2

    @property
    def p(self):
        return 3


def f5(n):
    return [type(v).__name__ for k, v in vars(CS).items() if not k.startswith("__")]


def f6(n):
    return (
        CS.__dict__["s"].__func__(),
        CS.__dict__["c"].__func__(CS),
        isinstance(CS.__dict__["p"], property),
        isinstance(vars(CS)["s"], staticmethod),
    )


def f7(n):
    return (
        CS.__dict__["p"].fget(CS()),
        isroutine(CS.__dict__["c"]),
        isroutine(CS.__dict__["p"]),
        type(vars(CS)["s"]) is staticmethod,
        inspect.isdatadescriptor(vars(CS)["p"]),
    )


CASES = [
    ("f2", [2]),
    ("f3", [2]),
    ("f4", [2]),
    ("f5", [2]),
    ("f6", [2]),
    ("f7", [2]),
]
