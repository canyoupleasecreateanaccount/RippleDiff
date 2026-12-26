"""`with make().method() as x`: the receiver is evaluated once."""

import contextlib

LOG = []


class Box:
    def __init__(self, n):
        self.n = n

    @contextlib.contextmanager
    def tx(self):
        LOG.append("in")
        yield self.n
        LOG.append("out")

    def plain(self):
        return Plain(self.n)


class Plain:
    def __init__(self, n):
        self.n = n

    def __enter__(self):
        LOG.append("enter")
        return self.n

    def __exit__(self, *a):
        LOG.append("exit")


def make(n):
    LOG.append("make")
    return Box(n)


def a01():
    LOG.clear()
    with make(3).tx() as x:
        LOG.append(x)
    return list(LOG)


def a02():
    LOG.clear()
    with make(3).plain() as x:
        LOG.append(x)
    return list(LOG)


def a03():
    LOG.clear()
    boxes = [Box(1), Box(2)]
    with boxes.pop().plain() as x:
        LOG.append(x)
    return list(LOG), len(boxes)


def a04():
    LOG.clear()
    it = iter([Box(1), Box(2), Box(3)])
    with next(it).plain() as x, next(it).tx() as y:
        LOG.append((x, y))
    return list(LOG), next(it).n


CASES = [
    ("a01", []),
    ("a02", []),
    ("a03", []),
    ("a04", []),
]
