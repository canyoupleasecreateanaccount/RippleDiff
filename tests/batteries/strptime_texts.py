"""`datetime.strptime` of known texts: dates, and the errors of texts that
do not fit."""

import datetime as dt
from datetime import datetime


def parsed(text, form):
    try:
        return datetime.strptime(text, form)
    except ValueError as e:
        return str(e)


def texts_00():
    given = [
        ('2012-03-13', '%Y-%m-%d'),
        ('2012-03-13', '%Y-%m-%d'),
        ('1983-06-19', '%Y-%m-%d'),
        ('1983-06-19 x', '%Y-%m-%d'),
        ('1982-07-14', '%Y-%m-%d'),
        ('1982-07-14', '%Y-%m-%d'),
        ('1978-10-04T07:40:40', '%Y-%m-%dT%H:%M:%S'),
        ('1978-10-04T07:40:40 x', '%Y-%m-%dT%H:%M:%S'),
        ('2044-10-13T01:14:02', '%Y-%m-%dT%H:%M:%S'),
        ('2 44-1 -13t 1:14: 2', '%Y-%m-%dT%H:%M:%S'),
        ('1988-05-14T04:34:07', '%Y-%m-%dT%H:%M:%S'),
        ('1988-5-14T4:34:7', '%Y-%m-%dT%H:%M:%S'),
    ]
    return [parsed(t, f) for t, f in given]


def texts_01():
    given = [
        ('2042-11-06 03:37:36.669949', '%Y-%m-%d %H:%M:%S.%f'),
        ('042-11-06 03:37:36.669949', '%Y-%m-%d %H:%M:%S.%f'),
        ('2018-02-18 22:04:36.062496', '%Y-%m-%d %H:%M:%S.%f'),
        ('2018-02-18  22:04:36.062496', '%Y-%m-%d %H:%M:%S.%f'),
        ('1997-08-22 17:27:49.329407', '%Y-%m-%d %H:%M:%S.%f'),
        ('1997-08-22 17:27:49.329407', '%Y-%m-%d %H:%M:%S.%f'),
        ('12/08/45', '%d/%m/%y'),
        ('12/18/45', '%d/%m/%y'),
        ('17/05/44', '%d/%m/%y'),
        ('17/05/44', '%d/%m/%y'),
        ('03/10/07', '%d/%m/%y'),
        (' 3/1 / 7', '%d/%m/%y'),
    ]
    return [parsed(t, f) for t, f in given]


def texts_02():
    given = [
        ('Mar 16, 2014', '%b %d, %Y'),
        ('mar 16, 2 14', '%b %d, %Y'),
        ('Oct 26, 2042', '%b %d, %Y'),
        ('Oct  26,  2042', '%b %d, %Y'),
        ('Oct 26, 2034', '%b %d, %Y'),
        ('Oct 26, 234', '%b %d, %Y'),
        ('December 22 2031', '%B %d %Y'),
        ('December 22 231', '%B %d %Y'),
        ('October 22 2053', '%B %d %Y'),
        ('Octob0r 22 2053', '%B %d %Y'),
        ('June 06 2030', '%B %d %Y'),
        ('une 06 2030', '%B %d %Y'),
    ]
    return [parsed(t, f) for t, f in given]


def texts_03():
    given = [
        ('Saturday, 24 March 2007', '%A, %d %B %Y'),
        ('saturday, 24 march 2  7', '%A, %d %B %Y'),
        ('Monday, 06 February 2034', '%A, %d %B %Y'),
        ('onday, 06 February 2034', '%A, %d %B %Y'),
        ('Wednesday, 09 September 2026', '%A, %d %B %Y'),
        ('WEDNESDAY, 09 SEPTEMBER 2026', '%A, %d %B %Y'),
        ('Fri Mar 03 05:09:14 2000', '%a %b %d %H:%M:%S %Y'),
        ('ri Mar 03 05:09:14 2000', '%a %b %d %H:%M:%S %Y'),
        ('Sun Aug 27 18:11:16 1972', '%a %b %d %H:%M:%S %Y'),
        ('Sun Aug 27 18:11:16 1972 x', '%a %b %d %H:%M:%S %Y'),
        ('Tue Jul 18 11:39:36 1989', '%a %b %d %H:%M:%S %Y'),
        ('ue Jul 18 11:39:36 1989', '%a %b %d %H:%M:%S %Y'),
    ]
    return [parsed(t, f) for t, f in given]


def texts_04():
    given = [
        ('08:43 PM', '%I:%M %p'),
        ('08:43 PM', '%I:%M %p'),
        ('12:25 PM', '%I:%M %p'),
        ('12:25 PM', '%I:%M %p'),
        ('06:04 AM', '%I:%M %p'),
        ('6:04 AM', '%I:%M %p'),
        ('010600', '%H%M%S'),
        ('10600', '%H%M%S'),
        ('190104', '%H%M%S'),
        ('90104', '%H%M%S'),
        ('201622', '%H%M%S'),
        ('21622', '%H%M%S'),
    ]
    return [parsed(t, f) for t, f in given]


def texts_05():
    given = [
        ('20310204', '%Y%m%d'),
        ('23124', '%Y%m%d'),
        ('19810304', '%Y%m%d'),
        ('19810304', '%Y%m%d'),
        ('20590317', '%Y%m%d'),
        ('0590317', '%Y%m%d'),
        ('5909011619', '%y%m%d%H%M'),
        ('5909011619 x', '%y%m%d%H%M'),
        ('6005171158', '%y%m%d%H%M'),
        ('6  5171158', '%y%m%d%H%M'),
        ('9909181621', '%y%m%d%H%M'),
        ('9909181621', '%y%m%d%H%M'),
    ]
    return [parsed(t, f) for t, f in given]


def texts_06():
    given = [
        ('27 Apr 1995 12:47:51 PM', '%d %b %Y %I:%M:%S %p'),
        ('7 Apr 1995 12:47:51 PM', '%d %b %Y %I:%M:%S %p'),
        ('12 Aug 2037 11:01:01 PM', '%d %b %Y %I:%M:%S %p'),
        ('12 Aug 237 11:1:1 PM', '%d %b %Y %I:%M:%S %p'),
        ('07 May 2031 10:38:22 PM', '%d %b %Y %I:%M:%S %p'),
        (' 7 may 2 31 1 :38:22 pm', '%d %b %Y %I:%M:%S %p'),
        ('06/03', '%m/%d'),
        ('6/03', '%m/%d'),
        ('04/16', '%m/%d'),
        ('04/16 x', '%m/%d'),
        ('11/12', '%m/%d'),
        ('11/12 x', '%m/%d'),
    ]
    return [parsed(t, f) for t, f in given]


def texts_07():
    given = [
        ('100% 25-12-2020', '100%% %d-%m-%Y'),
        ('100% 25-12-2020', '100%% %d-%m-%Y'),
        ('100% 03-06-2052', '100%% %d-%m-%Y'),
        ('1-0% 03-06-2052', '100%% %d-%m-%Y'),
        ('100% 05-03-1991', '100%% %d-%m-%Y'),
        ('100% 05-03-1991', '100%% %d-%m-%Y'),
        ('2054  03', '%Y  %m'),
        ('254  3', '%Y  %m'),
        ('1990  09', '%Y  %m'),
        ('1890  09', '%Y  %m'),
        ('1988  07', '%Y  %m'),
        ('1988  07 x', '%Y  %m'),
    ]
    return [parsed(t, f) for t, f in given]


def texts_08():
    given = [
        ('10.04.2003 16:15', '%d.%m.%Y %H:%M'),
        ('1.4.23 16:15', '%d.%m.%Y %H:%M'),
        ('14.09.2004 04:03', '%d.%m.%Y %H:%M'),
        ('14.9.24 4:3', '%d.%m.%Y %H:%M'),
        ('19.11.2029 16:26', '%d.%m.%Y %H:%M'),
        ('19.11.2029  16:26', '%d.%m.%Y %H:%M'),
        ('09051987', '%m%d%Y'),
        ('09051987', '%m%d%Y'),
        ('10011994', '%m%d%Y'),
        ('10011994', '%m%d%Y'),
        ('09021986', '%m%d%Y'),
        ('09021986', '%m%d%Y'),
    ]
    return [parsed(t, f) for t, f in given]


def texts_09():
    given = [
        ('01.15', '%H.%M'),
        ('01.15 x', '%H.%M'),
        ('17.01', '%H.%M'),
        ('17.01 x', '%H.%M'),
        ('16.38', '%H.%M'),
        ('16738', '%H.%M'),
        ('15733183', '%S%f'),
        ('15733183', '%S%f'),
        ('26127529', '%S%f'),
        ('26127529', '%S%f'),
        ('27076672', '%S%f'),
        ('7076672', '%S%f'),
    ]
    return [parsed(t, f) for t, f in given]


def texts_10():
    given = [
        ('03 03', '%H %I'),
        ('03203', '%H %I'),
        ('07 07', '%H %I'),
        ('07 07', '%H %I'),
        ('07 07', '%H %I'),
        ('07  07', '%H %I'),
        ('2023-02-29', '%Y-%m-%d'),
        ('29 Feb', '%d %b'),
        ('0000-01-01', '%Y-%m-%d'),
        ('12:00:60', '%H:%M:%S'),
        ('12:00:61', '%H:%M:%S'),
        ('12 AM', '%I %p'),
    ]
    return [parsed(t, f) for t, f in given]


def texts_11():
    given = [
        ('12 PM', '%I %p'),
        ('1 pm', '%I %p'),
        ('may 5 2020', '%B %d %Y'),
        ('May 5 2020', '%b %d %Y'),
        ('', '%Y'),
        ('', ''),
        ('x', ''),
        ('2024-1-2', '%Y-%m-%d'),
        ('20241-2', '%Y%m-%d'),
        ('1112', '%m%d'),
        ('112', '%m%d'),
        ("it's 5", "it's %d"),
    ]
    return [parsed(t, f) for t, f in given]


def texts_12():
    given = [
        ('2024\t01', '%Y %m'),
        ('2024-01-02 ', '%Y-%m-%d'),
        (' 2024-01-02', '%Y-%m-%d'),
        ('2024-01-02 ', '%Y-%m-%d '),
        ('sunday 5', '%A %d'),
        ('99', '%y'),
        ('68', '%y'),
        ('69', '%y'),
        ('1:2:3.5', '%H:%M:%S.%f'),
        ('7 June 2021 March', '%d %B %Y %b'),
    ]
    return [parsed(t, f) for t, f in given]


def through_the_module():
    d = dt.datetime.strptime("2024-02-29 10:30", "%Y-%m-%d %H:%M")
    return d.year, d.date(), d.isoformat(), d.strftime("%d %b"), d - dt.datetime(2024, 1, 1)


def raised():
    return dt.datetime.strptime("2024-02-30", "%Y-%m-%d")


def refused():
    return datetime.strptime("yesterday", "%Y-%m-%d")


CASES = [
    ("texts_00", []),
    ("texts_01", []),
    ("texts_02", []),
    ("texts_03", []),
    ("texts_04", []),
    ("texts_05", []),
    ("texts_06", []),
    ("texts_07", []),
    ("texts_08", []),
    ("texts_09", []),
    ("texts_10", []),
    ("texts_11", []),
    ("texts_12", []),
    ("through_the_module", []),
    ("raised", []),
    ("refused", []),
]
