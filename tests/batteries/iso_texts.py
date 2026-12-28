"""`fromisoformat` of `date` and `datetime`: the forms Python reads and the texts of its errors."""
from datetime import date, datetime


def day(text):
    try:
        return date.fromisoformat(text)
    except (ValueError, TypeError) as e:
        return f"{type(e).__name__}: {e}"


def moment(text):
    try:
        return datetime.fromisoformat(text)
    except (ValueError, TypeError) as e:
        return f"{type(e).__name__}: {e}"


CASES = [
    ("day", ["2024-01-02"]), ("day", ["20240102"]), ("day", ["2024-W05-3"]), ("day", ["2024W053"]),
    ("day", ["2024-W05"]), ("day", ["2024W05"]), ("day", ["2024-W53-1"]), ("day", ["2020-W53-1"]),
    ("day", ["2024-W05-8"]), ("day", ["2024-W00-1"]), ("day", ["2024-02-30"]), ("day", ["2024-13-01"]),
    ("day", ["2024-1-2"]), ("day", [""]), ("day", ["2024-01"]), ("day", ["0000-01-01"]),
    ("day", ["2024-01-02T00:00"]), ("day", ["2024/01/02"]), ("day", ["202401021"]), ("day", [" 2024-01-02"]),
    ("day", [None]), ("day", [20240102]), ("day", ["2024-01-0a"]), ("day", ["yesterday"]),
    ("moment", ["2024-01-02"]), ("moment", ["2024-01-02T03"]), ("moment", ["2024-01-02T03:04"]),
    ("moment", ["2024-01-02T03:04:05"]), ("moment", ["2024-01-02 03:04:05"]), ("moment", ["2024-01-02x03:04:05"]),
    ("moment", ["20240102T030405"]), ("moment", ["20240102T0304"]), ("moment", ["2024-01-02T030405"]),
    ("moment", ["2024-01-02T03:04:05.1"]), ("moment", ["2024-01-02T03:04:05.123456789"]),
    ("moment", ["2024-01-02T03:04:05,25"]), ("moment", ["2024-01-02T03:04:05."]), ("moment", ["2024-01-02T"]),
    ("moment", ["2024-01-02T3:04"]), ("moment", ["2024-01-02T25:00"]), ("moment", ["2024-01-02T03:60"]),
    ("moment", ["2024-01-02T03:04:60"]), ("moment", ["2024-01-02T24:00"]), ("moment", ["2024-01-02T03:0405"]),
    ("moment", ["2024-02-30T00:00"]), ("moment", [""]), ("moment", ["now"]), ("moment", [None]), ("moment", [5]),
    ("moment", ["2024-01-02T03:04:05 "]), ("moment", ["2024-01-02T03:04:05x"]), ("moment", ["2024-01"]),
]
