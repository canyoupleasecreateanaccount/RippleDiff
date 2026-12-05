"""Dates, datetimes and timedeltas: one expression per function (value or exception)."""
from datetime import date, datetime, timedelta

def d0(x):
    return date(2024, 2, 29) + timedelta(days=365)


def d1(x):
    return date(2023, 12, 31) - date(2023, 1, 1)


def d2(x):
    return date(2024, 3, 1) - timedelta(days=1)


def d3(x):
    return date(1, 1, 1) - timedelta(days=1)


def d4(x):
    return date(9999, 12, 31) + timedelta(days=1)


def d5(x):
    return date(2024, 13, 1)


def d6(x):
    return date(2024, 4, 31)


def d7(x):
    return date(0, 1, 1)


def d8(x):
    return date(2024, 1, 15).replace(month=2, day=29)


def d9(x):
    return date(2023, 1, 15).replace(month=2, day=29)


def d10(x):
    return date(2024, 1, 1) < date(2024, 1, 2) <= date(2024, 1, 2)


def d11(x):
    return date(2024, 1, 1) == datetime(2024, 1, 1)


def d12(x):
    return max(date(2024, 5, 1), date(2023, 5, 1))


def d13(x):
    return sorted([date(2024, 5, 1), date(2023, 5, 1)])


def d14(x):
    return date(2024, 5, 17).isoformat()


def d15(x):
    return str(date(5, 1, 2))


def d16(x):
    return repr(date(2024, 5, 17))


def d17(x):
    return date.fromisoformat("2024-02-29")


def d18(x):
    return date.fromisoformat("2024-2-29")


def d19(x):
    return date(2024, 5, 17).toordinal()


def d20(x):
    return date(2024, 5, 17).weekday()


def d21(x):
    return date(2024, 5, 19).isoweekday()


def d22(x):
    return date(2024, 5, 17).strftime("%Y/%m/%d %A %B %j %y %w %u %%")


def d23(x):
    return datetime(2024, 5, 17, 23, 59, 59, 999999) + timedelta(microseconds=1)


def d24(x):
    return datetime(2024, 5, 17, 8, 5) - datetime(2024, 5, 16, 20, 0)


def d25(x):
    return datetime(2024, 5, 17, 8, 5).date()


def d26(x):
    return datetime(2024, 5, 17, 8, 5).replace(hour=0, minute=0)


def d27(x):
    return datetime(2024, 5, 17, 8, 5, 3).isoformat()


def d28(x):
    return datetime(2024, 5, 17, 8, 5, 3, 120).isoformat()


def d29(x):
    return str(datetime(2024, 5, 17, 8, 5, 3, 120))


def d30(x):
    return repr(datetime(2024, 5, 17, 8, 5))


def d31(x):
    return repr(datetime(2024, 5, 17))


def d32(x):
    return datetime.fromisoformat("2024-05-17T08:05:03")


def d33(x):
    return datetime.fromisoformat("2024-05-17 08:05")


def d34(x):
    return datetime.fromisoformat("2024-05-17")


def d35(x):
    return datetime(2024, 5, 17, 13, 5).strftime("%I:%M %p %H %S %f")


def d36(x):
    return datetime(2024, 5, 17, 0, 5).strftime("%I %p")


def d37(x):
    return datetime(2024, 5, 17, 25, 0)


def d38(x):
    return datetime(2024, 5, 17) < datetime(2024, 5, 17, 0, 0, 1)


def d39(x):
    return datetime(2024, 5, 17).weekday()


def d40(x):
    return timedelta(days=1, hours=25, minutes=-30)


def d41(x):
    return timedelta(seconds=-1)


def d42(x):
    return timedelta(weeks=1, days=-8)


def d43(x):
    return timedelta(milliseconds=1500)


def d44(x):
    return str(timedelta(days=-1, seconds=1))


def d45(x):
    return str(timedelta(days=2, microseconds=5))


def d46(x):
    return repr(timedelta(0))


def d47(x):
    return repr(timedelta(days=-1, seconds=86399))


def d48(x):
    return timedelta(days=1) / timedelta(hours=1)


def d49(x):
    return timedelta(days=1) // timedelta(hours=7)


def d50(x):
    return timedelta(days=1) % timedelta(hours=7)


def d51(x):
    return timedelta(days=1) / 4


def d52(x):
    return timedelta(days=1) // 7


def d53(x):
    return 2 * timedelta(minutes=30)


def d54(x):
    return -timedelta(hours=1) + timedelta(hours=3)


def d55(x):
    return abs(timedelta(days=-2))


def d56(x):
    return timedelta(days=1).total_seconds()


def d57(x):
    return timedelta(seconds=90).seconds


def d58(x):
    return timedelta(days=-1).days


def d59(x):
    return timedelta(days=1) == timedelta(hours=24)


def d60(x):
    return timedelta(days=1) > timedelta(hours=23)


def d61(x):
    return bool(timedelta(0))


def d62(x):
    return timedelta(days=1) / 0


def d63(x):
    return timedelta(days=1) + 1


def d64(x):
    return date(2024, 1, 1) + date(2024, 1, 2)


def d65(x):
    return max(timedelta(1), timedelta(hours=30))


CASES = [
    ('d0', [1]),
    ('d1', [1]),
    ('d2', [1]),
    ('d3', [1]),
    ('d4', [1]),
    ('d5', [1]),
    ('d6', [1]),
    ('d7', [1]),
    ('d8', [1]),
    ('d9', [1]),
    ('d10', [1]),
    ('d11', [1]),
    ('d12', [1]),
    ('d13', [1]),
    ('d14', [1]),
    ('d15', [1]),
    ('d16', [1]),
    ('d17', [1]),
    ('d18', [1]),
    ('d19', [1]),
    ('d20', [1]),
    ('d21', [1]),
    ('d22', [1]),
    ('d23', [1]),
    ('d24', [1]),
    ('d25', [1]),
    ('d26', [1]),
    ('d27', [1]),
    ('d28', [1]),
    ('d29', [1]),
    ('d30', [1]),
    ('d31', [1]),
    ('d32', [1]),
    ('d33', [1]),
    ('d34', [1]),
    ('d35', [1]),
    ('d36', [1]),
    ('d37', [1]),
    ('d38', [1]),
    ('d39', [1]),
    ('d40', [1]),
    ('d41', [1]),
    ('d42', [1]),
    ('d43', [1]),
    ('d44', [1]),
    ('d45', [1]),
    ('d46', [1]),
    ('d47', [1]),
    ('d48', [1]),
    ('d49', [1]),
    ('d50', [1]),
    ('d51', [1]),
    ('d52', [1]),
    ('d53', [1]),
    ('d54', [1]),
    ('d55', [1]),
    ('d56', [1]),
    ('d57', [1]),
    ('d58', [1]),
    ('d59', [1]),
    ('d60', [1]),
    ('d61', [1]),
    ('d62', [1]),
    ('d63', [1]),
    ('d64', [1]),
    ('d65', [1]),
]
