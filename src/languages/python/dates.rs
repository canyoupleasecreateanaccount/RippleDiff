//! Naive `datetime.date`, `datetime.datetime` and `datetime.timedelta`
//! with CPython semantics (proleptic Gregorian calendar, microsecond
//! resolution). Time zones and the clock are not modeled: `date.today()`
//! and `datetime.now()` need a stub.

use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Date {
    pub year: i32,
    pub month: u32,
    pub day: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DateTime {
    pub date: Date,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    pub micro: u32,
}

/// `d.isoformat(sep, timespec)`; `None` for an unknown `timespec`.
pub fn isoformat(d: &DateTime, sep: &str, timespec: &str) -> Option<String> {
    let minutes = format!("{}{sep}{:02}:{:02}", d.date, d.hour, d.minute);
    let seconds = format!("{minutes}:{:02}", d.second);
    Some(match timespec {
        "auto" if d.micro == 0 => seconds,
        "auto" | "microseconds" => format!("{seconds}.{:06}", d.micro),
        "milliseconds" => format!("{seconds}.{:03}", d.micro / 1000),
        "seconds" => seconds,
        "minutes" => minutes,
        "hours" => format!("{}{sep}{:02}", d.date, d.hour),
        _ => return None,
    })
}

/// Normalized as in CPython: 0 <= seconds < 86400, 0 <= micro < 10^6.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TimeDelta {
    pub days: i64,
    pub seconds: i64,
    pub micro: i64,
}

const US_PER_DAY: i128 = 86_400_000_000;
const MAX_DAYS: i64 = 999_999_999;

fn is_leap(y: i32) -> bool {
    y % 4 == 0 && (y % 100 != 0 || y % 400 == 0)
}

fn days_in_month(y: i32, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if is_leap(y) => 29,
        _ => 28,
    }
}

fn days_before_year(y: i32) -> i64 {
    let y = (y - 1) as i64;
    y * 365 + y / 4 - y / 100 + y / 400
}

fn days_before_month(y: i32, m: u32) -> i64 {
    (1..m).map(|k| days_in_month(y, k) as i64).sum()
}

impl Date {
    pub fn new(year: i64, month: i64, day: i64) -> Result<Date, String> {
        if !(1..=9999).contains(&year) {
            return Err(format!("year {year} is out of range"));
        }
        if !(1..=12).contains(&month) {
            return Err("month must be in 1..12".into());
        }
        if day < 1 || day > days_in_month(year as i32, month as u32) as i64 {
            return Err("day is out of range for month".into());
        }
        Ok(Date {
            year: year as i32,
            month: month as u32,
            day: day as u32,
        })
    }

    /// Days since 0001-01-01, which is ordinal 1 (`date.toordinal()`).
    pub fn ordinal(self) -> i64 {
        days_before_year(self.year) + days_before_month(self.year, self.month) + self.day as i64
    }

    pub fn from_ordinal(n: i64) -> Option<Date> {
        if !(1..=Date {
            year: 9999,
            month: 12,
            day: 31,
        }
        .ordinal())
            .contains(&n)
        {
            return None;
        }
        let mut y = ((n - 1) as f64 / 365.2425) as i32 + 1;
        while days_before_year(y + 1) < n {
            y += 1;
        }
        while days_before_year(y) >= n {
            y -= 1;
        }
        let mut rest = n - days_before_year(y);
        let mut m = 1;
        while rest > days_in_month(y, m) as i64 {
            rest -= days_in_month(y, m) as i64;
            m += 1;
        }
        Some(Date {
            year: y,
            month: m,
            day: rest as u32,
        })
    }

    /// Monday is 0.
    pub fn weekday(self) -> i64 {
        (self.ordinal() + 6) % 7
    }

    /// The year and the week of ISO 8601, whose weeks belong to the year
    /// their Thursday is in.
    fn iso_week(self) -> (i64, i64) {
        let days = |year: i32| if is_leap(year) { 366 } else { 365 };
        let day = days_before_month(self.year, self.month) + i64::from(self.day) - 1;
        let thursday = day + 3 - self.weekday();
        let (year, thursday) = match thursday {
            t if t < 0 => (self.year - 1, t + days(self.year - 1)),
            t if t >= days(self.year) => (self.year + 1, t - days(self.year)),
            t => (self.year, t),
        };
        (i64::from(year), thursday / 7 + 1)
    }

    pub fn add_days(self, days: i64) -> Option<Date> {
        Date::from_ordinal(self.ordinal().checked_add(days)?)
    }

    /// `date.fromisoformat` for `YYYY-MM-DD`.
    pub fn parse(s: &str) -> Result<Date, String> {
        let bad = || format!("Invalid isoformat string: '{s}'");
        let b = s.as_bytes();
        if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
            return Err(bad());
        }
        let num = |r: std::ops::Range<usize>| {
            s.get(r)
                .filter(|x| x.bytes().all(|c| c.is_ascii_digit()))
                .and_then(|x| x.parse::<i64>().ok())
        };
        match (num(0..4), num(5..7), num(8..10)) {
            (Some(y), Some(m), Some(d)) => Date::new(y, m, d).map_err(|_| bad()),
            _ => Err(bad()),
        }
    }
}

impl DateTime {
    pub fn new(
        date: Date,
        hour: i64,
        minute: i64,
        second: i64,
        micro: i64,
    ) -> Result<DateTime, String> {
        if !(0..24).contains(&hour) {
            return Err("hour must be in 0..23".into());
        }
        if !(0..60).contains(&minute) {
            return Err("minute must be in 0..59".into());
        }
        if !(0..60).contains(&second) {
            return Err("second must be in 0..59".into());
        }
        if !(0..1_000_000).contains(&micro) {
            return Err("microsecond must be in 0..999999".into());
        }
        Ok(DateTime {
            date,
            hour: hour as u32,
            minute: minute as u32,
            second: second as u32,
            micro: micro as u32,
        })
    }

    /// Microseconds since 0001-01-01T00:00.
    fn total_us(self) -> i128 {
        (self.date.ordinal() as i128) * US_PER_DAY
            + ((self.hour as i128 * 60 + self.minute as i128) * 60 + self.second as i128)
                * 1_000_000
            + self.micro as i128
    }

    fn from_total_us(us: i128) -> Option<DateTime> {
        let days = us.div_euclid(US_PER_DAY);
        let rest = us.rem_euclid(US_PER_DAY);
        let date = Date::from_ordinal(i64::try_from(days).ok()?)?;
        let secs = (rest / 1_000_000) as u32;
        Some(DateTime {
            date,
            hour: secs / 3600,
            minute: secs / 60 % 60,
            second: secs % 60,
            micro: (rest % 1_000_000) as u32,
        })
    }

    pub fn checked_add(self, td: TimeDelta) -> Option<DateTime> {
        DateTime::from_total_us(self.total_us() + td.total_us())
    }

    pub fn diff(self, other: DateTime) -> Option<TimeDelta> {
        TimeDelta::from_us(self.total_us() - other.total_us())
    }

    /// `datetime.fromisoformat` for `YYYY-MM-DD[THH:MM[:SS[.ffffff]]]`.
    pub fn parse(s: &str) -> Result<DateTime, String> {
        let bad = || format!("Invalid isoformat string: '{s}'");
        let (d, t) = match s.find(['T', ' ']) {
            Some(i) => (&s[..i], &s[i + 1..]),
            None => (s, ""),
        };
        let date = Date::parse(d).map_err(|_| bad())?;
        if t.is_empty() {
            return Ok(DateTime {
                date,
                hour: 0,
                minute: 0,
                second: 0,
                micro: 0,
            });
        }
        let (hms, frac) = t.split_once('.').unwrap_or((t, ""));
        let parts: Vec<&str> = hms.split(':').collect();
        let num = |x: &str| {
            (x.len() == 2 && x.bytes().all(|c| c.is_ascii_digit()))
                .then(|| x.parse::<i64>().ok())
                .flatten()
        };
        let (h, m, sec) = match parts.as_slice() {
            [h, m] => (num(h), num(m), Some(0)),
            [h, m, s] => (num(h), num(m), num(s)),
            _ => return Err(bad()),
        };
        let micro = match frac.len() {
            0 => Some(0),
            3 | 6 if frac.bytes().all(|c| c.is_ascii_digit()) => frac
                .parse::<i64>()
                .ok()
                .map(|v| if frac.len() == 3 { v * 1000 } else { v }),
            _ => None,
        };
        match (h, m, sec, micro) {
            (Some(h), Some(m), Some(s), Some(us)) => {
                DateTime::new(date, h, m, s, us).map_err(|_| bad())
            }
            _ => Err(bad()),
        }
    }
}

impl TimeDelta {
    pub fn total_us(self) -> i128 {
        (self.days as i128) * US_PER_DAY + (self.seconds as i128) * 1_000_000 + self.micro as i128
    }

    /// `None` when |days| exceeds 999999999 (OverflowError in Python).
    pub fn from_us(us: i128) -> Option<TimeDelta> {
        let days = us.div_euclid(US_PER_DAY);
        let rest = us.rem_euclid(US_PER_DAY);
        if days.abs() > MAX_DAYS as i128 {
            return None;
        }
        Some(TimeDelta {
            days: days as i64,
            seconds: (rest / 1_000_000) as i64,
            micro: (rest % 1_000_000) as i64,
        })
    }

    pub fn is_zero(self) -> bool {
        self.total_us() == 0
    }
}

/// Round-half-even integer division (`timedelta / int`).
pub fn div_round_half_even(a: i128, b: i128) -> i128 {
    let (q, r) = (a.div_euclid(b), a.rem_euclid(b));
    let twice = 2 * r;
    let bb = b.abs();
    if twice > bb || (twice == bb && q % 2 != 0) {
        q + 1
    } else {
        q
    }
}

impl fmt::Display for Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

impl fmt::Display for DateTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} {:02}:{:02}:{:02}",
            self.date, self.hour, self.minute, self.second
        )?;
        if self.micro != 0 {
            write!(f, ".{:06}", self.micro)?;
        }
        Ok(())
    }
}

impl fmt::Display for TimeDelta {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.days != 0 {
            write!(
                f,
                "{} day{}, ",
                self.days,
                if self.days.abs() != 1 { "s" } else { "" }
            )?;
        }
        let (h, m, s) = (
            self.seconds / 3600,
            self.seconds / 60 % 60,
            self.seconds % 60,
        );
        write!(f, "{h}:{m:02}:{s:02}")?;
        if self.micro != 0 {
            write!(f, ".{:06}", self.micro)?;
        }
        Ok(())
    }
}

pub fn date_repr(d: Date) -> String {
    format!("datetime.date({}, {}, {})", d.year, d.month, d.day)
}

pub fn datetime_repr(dt: DateTime) -> String {
    let mut parts = vec![
        dt.date.year as i64,
        dt.date.month as i64,
        dt.date.day as i64,
        dt.hour as i64,
        dt.minute as i64,
        dt.second as i64,
        dt.micro as i64,
    ];
    for _ in 0..2 {
        if parts.last() == Some(&0) {
            parts.pop();
        }
    }
    format!(
        "datetime.datetime({})",
        parts
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    )
}

pub fn timedelta_repr(td: TimeDelta) -> String {
    let mut parts = Vec::new();
    if td.days != 0 {
        parts.push(format!("days={}", td.days));
    }
    if td.seconds != 0 {
        parts.push(format!("seconds={}", td.seconds));
    }
    if td.micro != 0 {
        parts.push(format!("microseconds={}", td.micro));
    }
    if parts.is_empty() {
        "datetime.timedelta(0)".into()
    } else {
        format!("datetime.timedelta({})", parts.join(", "))
    }
}

pub const DAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];
pub const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// The week of the year of `d`, `since` days after the one weeks begin with.
fn week(d: Date, since: i64) -> i64 {
    let day = days_before_month(d.year, d.month) + i64::from(d.day) - 1;
    (day + 7 - since) / 7
}

/// `strftime` in the C locale, with what glibc adds to it; `None` for other
/// directives.
pub fn strftime(dt: DateTime, fmt: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = fmt.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match chars.next()? {
            'Y' => out.push_str(&format!("{:04}", dt.date.year)),
            'm' => out.push_str(&format!("{:02}", dt.date.month)),
            'd' => out.push_str(&format!("{:02}", dt.date.day)),
            'H' => out.push_str(&format!("{:02}", dt.hour)),
            'M' => out.push_str(&format!("{:02}", dt.minute)),
            'S' => out.push_str(&format!("{:02}", dt.second)),
            'f' => out.push_str(&format!("{:06}", dt.micro)),
            // C-locale names, as CPython under the default locale.
            'y' => out.push_str(&format!("{:02}", dt.date.year.rem_euclid(100))),
            'a' => out.push_str(&DAYS[dt.date.weekday() as usize][..3]),
            'A' => out.push_str(DAYS[dt.date.weekday() as usize]),
            'b' => out.push_str(&MONTHS[dt.date.month as usize - 1][..3]),
            'B' => out.push_str(MONTHS[dt.date.month as usize - 1]),
            'j' => out.push_str(&format!(
                "{:03}",
                days_before_month(dt.date.year, dt.date.month) + i64::from(dt.date.day)
            )),
            'I' => out.push_str(&format!("{:02}", (dt.hour + 11) % 12 + 1)),
            'p' => out.push_str(if dt.hour < 12 { "AM" } else { "PM" }),
            'w' => out.push_str(&((dt.date.weekday() + 1) % 7).to_string()),
            'u' => out.push_str(&(dt.date.weekday() + 1).to_string()),
            // Weeks that begin with the first Sunday or Monday of the year.
            'U' => out.push_str(&format!(
                "{:02}",
                week(dt.date, (dt.date.weekday() + 1) % 7)
            )),
            'W' => out.push_str(&format!("{:02}", week(dt.date, dt.date.weekday()))),
            'G' => out.push_str(&format!("{:04}", dt.date.iso_week().0)),
            'V' => out.push_str(&format!("{:02}", dt.date.iso_week().1)),
            'C' => out.push_str(&format!("{:02}", dt.date.year / 100)),
            'e' => out.push_str(&format!("{:2}", dt.date.day)),
            'k' => out.push_str(&format!("{:2}", dt.hour)),
            'l' => out.push_str(&format!("{:2}", (dt.hour + 11) % 12 + 1)),
            'P' => out.push_str(if dt.hour < 12 { "am" } else { "pm" }),
            // Without a time zone.
            'z' | 'Z' => {}
            'n' => out.push('\n'),
            't' => out.push('\t'),
            '%' => out.push('%'),
            // The C library puts these together from the others.
            c @ ('T' | 'X' | 'R' | 'D' | 'x' | 'F' | 'c' | 'h' | 'r') => {
                let parts = match c {
                    'T' | 'X' => "%H:%M:%S",
                    'R' => "%H:%M",
                    'D' | 'x' => "%m/%d/%y",
                    'F' => "%Y-%m-%d",
                    'h' => "%b",
                    'r' => "%I:%M:%S %p",
                    _ => "%a %b %e %H:%M:%S %Y",
                };
                out.push_str(&strftime(dt, parts)?);
            }
            // glibc: the number without what fills it up.
            '-' => {
                let c = chars.next().filter(|c| "dmyHIMSjUWVe".contains(*c))?;
                let filled = strftime(dt, &format!("%{c}"))?;
                let number = filled.trim_start_matches(['0', ' ']);
                out.push_str(if number.is_empty() { "0" } else { number });
            }
            _ => return None,
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calendar_round_trips() {
        for n in [1, 365, 366, 730_120, 738_886, 3_652_059] {
            assert_eq!(Date::from_ordinal(n).unwrap().ordinal(), n);
        }
        let d = Date::new(2024, 2, 29).unwrap();
        assert_eq!(d.ordinal(), 738_945);
        assert_eq!(d.weekday(), 3);
        assert_eq!(d.add_days(1).unwrap().to_string(), "2024-03-01");
        assert!(Date::new(2023, 2, 29).is_err());
        let td = TimeDelta::from_us(-1).unwrap();
        assert_eq!((td.days, td.seconds, td.micro), (-1, 86399, 999_999));
        assert_eq!(td.to_string(), "-1 day, 23:59:59.999999");
    }
}
