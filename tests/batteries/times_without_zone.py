"""`tzinfo=None` and `fold=0`, given by name or by position."""
from datetime import date, datetime


def made(day):
    return datetime(2024, 1, day, 0, 0, 0, 0, None), datetime(2024, 1, day, tzinfo=None, fold=0)


def stripped(day):
    when = datetime(2024, 1, day, 4, 5)
    return when.replace(tzinfo=None), when.replace(tzinfo=None, minute=7), when.replace(fold=0) == when


def a_date(day):
    return date(2024, 1, day).replace(tzinfo=None)


def by_name(day):
    return date(2024, 1, day, tzinfo=None)


def too_many(day):
    return date(2024, 1, day, None)


CASES = [
    ("made", [3]),
    ("made", [40]),
    ("stripped", [6]),
    ("a_date", [7]),
    ("by_name", [8]),
    ("too_many", [9]),
]
