"""Classes of the standard library as dict keys."""

import datetime as dt
import decimal, uuid


class F: pass
M = {str: 1, dt.datetime: 2, dt.date: 3, decimal.Decimal: 4, uuid.UUID: 5, F: 6}


def e1():
    return dt.datetime == str


def e2():
    return M[dt.datetime], M[str], M[F], M.get(int), M[uuid.UUID]


def e3():
    return dt.datetime == dt.date, uuid.UUID == F, uuid.UUID == uuid.UUID, F == dt.datetime


def e4():
    return dt.datetime is str, uuid.UUID in (int, str), int in M, len(M)


def e5():
    return {**M, dt.time: 9}[dt.time]


CASES = [
    ("e1", []),
    ("e2", []),
    ("e3", []),
    ("e4", []),
    ("e5", []),
]
