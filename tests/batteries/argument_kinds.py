"""Arguments of a kind a method does not take: the texts of the errors."""

import datetime


def call_00():
    try:
        return 'abc'.replace(0,'x')
    except TypeError as e:
        return str(e)


def call_01():
    try:
        return 'abc'.replace('x',0)
    except TypeError as e:
        return str(e)


def call_02():
    try:
        return 'abc'.replace('x',None)
    except TypeError as e:
        return str(e)


def call_03():
    try:
        return 'abc'.replace('x','y','z')
    except TypeError as e:
        return str(e)


def call_04():
    try:
        return 'abc'.replace('x')
    except TypeError as e:
        return str(e)


def call_05():
    try:
        return 'abc'.split(0)
    except TypeError as e:
        return str(e)


def call_06():
    try:
        return 'a'.join(3)
    except TypeError as e:
        return str(e)


def call_07():
    try:
        return 'a'.join([1])
    except TypeError as e:
        return str(e)


def call_08():
    try:
        return 'a'.startswith(0)
    except TypeError as e:
        return str(e)


def call_09():
    try:
        return 'a'.endswith([1])
    except TypeError as e:
        return str(e)


def call_10():
    try:
        return 'a'.strip(0)
    except TypeError as e:
        return str(e)


def call_11():
    try:
        return 'a'.lstrip(1.5)
    except TypeError as e:
        return str(e)


def call_12():
    try:
        return 'a'.zfill('x')
    except TypeError as e:
        return str(e)


def call_13():
    try:
        return 'a'.ljust('x')
    except TypeError as e:
        return str(e)


def call_14():
    try:
        return 'a'.ljust(3,0)
    except TypeError as e:
        return str(e)


def call_15():
    try:
        return 'a'.center(3,'ab')
    except TypeError as e:
        return str(e)


def call_16():
    try:
        return 'a'.removeprefix(0)
    except TypeError as e:
        return str(e)


def call_17():
    try:
        return 'a'.removesuffix(0)
    except TypeError as e:
        return str(e)


def call_18():
    try:
        return 'a'.rsplit(0)
    except TypeError as e:
        return str(e)


def call_19():
    try:
        return 'a'.split(' ','x')
    except TypeError as e:
        return str(e)


def call_20():
    try:
        return 'a'.encode(0)
    except TypeError as e:
        return str(e)


def call_21():
    try:
        return 'a'.splitlines('x')
    except TypeError as e:
        return str(e)


def call_22():
    try:
        return 'a'.expandtabs('x')
    except TypeError as e:
        return str(e)


def call_23():
    try:
        return datetime.datetime(2020,1,1).strftime(0)
    except TypeError as e:
        return str(e)


def call_24():
    try:
        return datetime.date(2020,1,1).strftime(0)
    except TypeError as e:
        return str(e)


def call_25():
    try:
        return datetime.datetime.strptime(0,'a')
    except TypeError as e:
        return str(e)


def call_26():
    try:
        return datetime.datetime.strptime('a',0)
    except TypeError as e:
        return str(e)


def call_27():
    try:
        return datetime.datetime.fromisoformat(0)
    except TypeError as e:
        return str(e)


def call_28():
    try:
        return datetime.date.fromisoformat(0)
    except TypeError as e:
        return str(e)


def call_29():
    try:
        return datetime.datetime(2020,1,1).isoformat(0)
    except TypeError as e:
        return str(e)


def call_30():
    try:
        return 'a' in 'abc' and 0 in 'abc'
    except TypeError as e:
        return str(e)


def call_31():
    try:
        return 'abc'[ 'x']
    except TypeError as e:
        return str(e)


def call_32():
    try:
        return '%d' % 'x'
    except TypeError as e:
        return str(e)


def call_33():
    try:
        return datetime.timedelta(hours='x')
    except TypeError as e:
        return str(e)


def call_34():
    try:
        return 'abc'.format_map(0)
    except TypeError as e:
        return str(e)


def call_35():
    try:
        return 'abc'.casefold(1)
    except TypeError as e:
        return str(e)


def call_36():
    try:
        return 'abc'.upper(1)
    except TypeError as e:
        return str(e)


def call_37():
    try:
        return datetime.datetime(2020,1,1).replace(year='x')
    except TypeError as e:
        return str(e)


CASES = [
    ("call_00", []),
    ("call_01", []),
    ("call_02", []),
    ("call_03", []),
    ("call_04", []),
    ("call_05", []),
    ("call_06", []),
    ("call_07", []),
    ("call_08", []),
    ("call_09", []),
    ("call_10", []),
    ("call_11", []),
    ("call_12", []),
    ("call_13", []),
    ("call_14", []),
    ("call_15", []),
    ("call_16", []),
    ("call_17", []),
    ("call_18", []),
    ("call_19", []),
    ("call_20", []),
    ("call_21", []),
    ("call_22", []),
    ("call_23", []),
    ("call_24", []),
    ("call_25", []),
    ("call_26", []),
    ("call_27", []),
    ("call_28", []),
    ("call_29", []),
    ("call_30", []),
    ("call_31", []),
    ("call_32", []),
    ("call_33", []),
    ("call_34", []),
    ("call_35", []),
    ("call_36", []),
    ("call_37", []),
]
