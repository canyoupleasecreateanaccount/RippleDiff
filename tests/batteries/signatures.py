"""inspect.signature and inspect.getfullargspec of functions and classes of
the analyzed code, and a decorator that reads the signature."""

import inspect
import warnings
from functools import wraps
from inspect import Parameter, signature

LIMIT = 10


def plain(a, b=2, *args, c, d="x", **kw):
    return a


def posonly(a, /, b, *, c=LIMIT):
    return a


class Point:
    def __init__(self, x, y=0):
        self.x = x
        self.y = y

    def move(self, dx, dy=1):
        return self.x + dx


def names(which):
    f = [plain, posonly][which]
    return list(signature(f).parameters)


def kinds(which):
    f = [plain, posonly][which]
    return [str(p.kind) for p in signature(f).parameters.values()]


def defaults(which):
    f = [plain, posonly][which]
    out = []
    for name, p in signature(f).parameters.items():
        out.append((name, None if p.default is p.empty else p.default))
    return out


def counts(which):
    f = [plain, posonly][which]
    sig = inspect.signature(f)
    pos = [n for n, p in sig.parameters.items() if p.kind == Parameter.POSITIONAL_OR_KEYWORD]
    kwonly = [n for n, p in sig.parameters.items() if p.kind is Parameter.KEYWORD_ONLY]
    return pos, kwonly, len(sig.parameters)


def method_sig(x):
    p = Point(x)
    return list(signature(p.move).parameters), list(signature(Point).parameters)


def spec(which):
    f = [plain, posonly][which]
    return inspect.getfullargspec(f)


def spec_method(x):
    s = inspect.getfullargspec(Point(x).move)
    return s.args, s.defaults, s.varargs


def kind_values(x):
    return [int(Parameter.POSITIONAL_ONLY), int(Parameter.VAR_KEYWORD), Parameter.KEYWORD_ONLY == 3, x]


def _deprecate_positional_args(f):
    sig = signature(f)
    all_args = []
    for name, param in sig.parameters.items():
        if param.kind == Parameter.POSITIONAL_OR_KEYWORD:
            all_args.append(name)

    @wraps(f)
    def inner_f(*args, **kwargs):
        extra = len(args) - len(all_args)
        if extra > 0:
            kwargs.update(zip(all_args[len(args) - extra:], args[-extra:]))
            args = args[:-extra]
        kwargs.update(zip(all_args, args))
        return f(**kwargs)

    return inner_f


@_deprecate_positional_args
def scaled(x, factor=2, *, offset=0):
    return x * factor + offset


def use_scaled(x):
    return scaled(x), scaled(x, 3), scaled(x, offset=1)


CASES = [
    ("names", [0]),
    ("names", [1]),
    ("kinds", [0]),
    ("kinds", [1]),
    ("defaults", [0]),
    ("defaults", [1]),
    ("counts", [0]),
    ("counts", [1]),
    ("method_sig", [3]),
    ("spec", [0]),
    ("spec", [1]),
    ("spec_method", [3]),
    ("kind_values", [1]),
    ("use_scaled", [4]),
]
