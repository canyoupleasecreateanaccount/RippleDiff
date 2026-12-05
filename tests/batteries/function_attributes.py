"""Attributes set on functions: decorators that mark the function they
return (`f.is_idempotent = True`), setattr, reading them back through the
decorated function, and a mark set on a wrapper."""

import functools


def operation(is_idempotent=True, notice=None):
    def decorator(f):
        f.is_idempotent = is_idempotent
        f.notice = notice
        return f

    return decorator


def tagged(f):
    setattr(f, "tag", f.__name__.upper())
    return f


def counted(f):
    @functools.wraps(f)
    def wrapper(*args):
        return f(*args) * 2

    wrapper.calls = 0
    return wrapper


@operation()
def install(name):
    return "install " + name


@operation(is_idempotent=False, notice="always runs")
def restart(name):
    return "restart " + name


@tagged
def shout(x):
    return x


@counted
def size(xs):
    return len(xs)


def fa_flags(name):
    return install(name), install.is_idempotent, install.notice


def fa_flags_false(name):
    return restart(name), restart.is_idempotent, restart.notice


def fa_tag(x):
    return shout(x), shout.tag, hasattr(shout, "tag"), getattr(shout, "tag", 0)


def fa_wrapper(xs):
    return size(xs), size.calls, size.__name__


def fa_local(x):
    def inner():
        return x

    inner.extra = x + 1
    return inner(), inner.extra


def fa_missing(x):
    def inner():
        return x

    return inner.extra


class Holder:
    def method(self):
        return 1


def fa_outer():
    def inner():
        return 1

    return inner


def fa_wrapped(func):
    @functools.wraps(func)
    def wrapper(*args):
        return func(*args)

    return wrapper


def fa_documented(x):
    """One line."""
    return x


def fa_docs(x):
    plain = lambda: x
    wrapped = fa_wrapped(fa_documented)
    return [
        fa_documented.__doc__,
        fa_outer.__doc__,
        plain.__doc__,
        wrapped.__doc__,
        wrapped.__wrapped__(x),
        fa_wrapped(fa_outer).__doc__,
    ]


def fa_qualnames(x):
    return [
        Holder.method.__qualname__,
        Holder().method.__qualname__,
        fa_outer().__qualname__,
        fa_outer.__qualname__,
        getattr(Holder.method, "__qualname__"),
        fa_wrapped(Holder.method).__qualname__,
        fa_wrapped(Holder.method).__name__,
        fa_wrapped(fa_outer()).__qualname__,
        (lambda: x).__name__,
    ]


CASES = [
    ("fa_flags", ["nginx"]),
    ("fa_flags_false", ["db"]),
    ("fa_tag", ["hey"]),
    ("fa_wrapper", [[1, 2, 3]]),
    ("fa_local", [4]),
    ("fa_qualnames", [1]),
    ("fa_docs", [1]),
]
