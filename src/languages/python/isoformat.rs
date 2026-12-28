//! `datetime.date.fromisoformat` and `datetime.datetime.fromisoformat` for
//! a known text, as CPython 3.13 reads it: `2024-01-02T03:04:05`, the forms
//! without separators, ISO weeks, and any character before the time. A
//! time with a zone (`Z`, `+02:00`) makes an aware datetime, which is not
//! modeled.

use super::dates::{Date, DateTime};

/// What the call gives.
#[derive(Debug, PartialEq)]
pub enum Read<T> {
    Given(T),
    /// The text of the `ValueError`.
    Refused(String),
    /// An aware datetime.
    Aware,
    /// A form that is not followed here.
    Unknown,
}

/// `digits` digits at `at`.
fn number(b: &[u8], at: usize, digits: usize) -> Option<i64> {
    let part = b.get(at..at.checked_add(digits)?)?;
    part.iter()
        .all(u8::is_ascii_digit)
        .then(|| part.iter().fold(0, |n, d| n * 10 + i64::from(d - b'0')))
}

/// The date `b` is as a whole. `None`: it is none; the inner error is the
/// one of `date(year, month, day)`.
fn date(b: &[u8]) -> Option<Result<Date, String>> {
    let year = number(b, 0, 4)?;
    let dashed = b.get(4) == Some(&b'-');
    let sep = usize::from(dashed);
    if b.get(4 + sep) == Some(&b'W') {
        let week = number(b, 5 + sep, 2)?;
        let end = 7 + sep;
        let day = match b.len() {
            n if n == end => 1,
            n if n == end + sep + 1 => {
                if dashed && b[end] != b'-' {
                    return None;
                }
                number(b, end + sep, 1)?
            }
            _ => return None,
        };
        return week_date(year, week, day).map(Ok);
    }
    let month = number(b, 4 + sep, 2)?;
    if dashed && b.get(7) != Some(&b'-') {
        return None;
    }
    let day = number(b, 6 + 2 * sep, 2)?;
    (b.len() == 8 + 2 * sep).then(|| Date::new(year, month, day))
}

/// The day `day` (1 is Monday) of an ISO week.
fn week_date(year: i64, week: i64, day: i64) -> Option<Date> {
    if !(1..=7).contains(&day) || !(1..=53).contains(&week) {
        return None;
    }
    // Week 1 has the first Thursday of the year.
    let first = Date::new(year, 1, 1).ok()?;
    let weekday = first.weekday();
    if week == 53 {
        let leap = Date::new(year, 2, 29).is_ok();
        if !(weekday == 3 || weekday == 2 && leap) {
            return None;
        }
    }
    let monday = if weekday > 3 { 7 - weekday } else { -weekday };
    first.add_days(monday + (week - 1) * 7 + day - 1)
}

/// `[hour, minute, second, microsecond]` of `HH[:?MM[:?SS[.f+]]]`, and
/// whether something is left after them: an error at the end of the text,
/// but not before a time zone.
fn time(b: &[u8]) -> Option<([i64; 4], bool)> {
    let mut out = [0; 4];
    let mut at = 0;
    let mut colons = false;
    for i in 0..3 {
        out[i] = number(b, at, 2)?;
        at += 2;
        let Some(&next) = b.get(at) else {
            return Some((out, false));
        };
        if i == 0 {
            colons = next == b':';
        }
        // One more character, whatever it is.
        if at + 1 == b.len() {
            return (!matches!(next, b'.' | b',')).then_some((out, true));
        }
        match next {
            b':' if colons => at += 1,
            b'.' | b',' => {
                at += 1;
                break;
            }
            _ if !colons => {}
            _ => return None,
        }
    }
    let part = &b[at..];
    let kept = part.len().min(6);
    out[3] = number(part, 0, kept)? * 10_i64.pow(6 - kept as u32);
    let digits = part.iter().take_while(|d| d.is_ascii_digit()).count();
    Some((out, digits < part.len()))
}

/// How many bytes of `b` are the date.
fn date_length(b: &[u8]) -> Option<usize> {
    let week = |at: usize| b.get(at) == Some(&b'W');
    Some(match b.get(4)? {
        b'-' if week(5) => return None,
        b'W' => return None,
        b'-' => 10,
        _ => 8,
    })
}

fn invalid(repr: &str) -> String {
    format!("Invalid isoformat string: {repr}")
}

/// `date.fromisoformat(text)`; `repr` writes a text as Python does.
pub fn read_date(text: &str, repr: impl Fn(&str) -> String) -> Read<Date> {
    let b = text.as_bytes();
    // CPython looks at the length first, and not at what follows a date
    // without separators.
    let read = match b.len() {
        10 if b[4] != b'-' => date(&b[..8]),
        _ => date(b),
    };
    match read {
        Some(Ok(d)) => Read::Given(d),
        Some(Err(why)) => Read::Refused(why),
        None => Read::Refused(invalid(&repr(text))),
    }
}

/// `datetime.fromisoformat(text)`.
pub fn read_datetime(text: &str, repr: impl Fn(&str) -> String) -> Read<DateTime> {
    let refused = || Read::Refused(invalid(&repr(text)));
    let b = text.as_bytes();
    let (day, clock) = if let Some(day) = date(b) {
        (day, None)
    } else if b.get(4) == Some(&b'W') || b.get(4..6) == Some(b"-W") {
        // A week and a time: where the time starts is a guess of CPython's.
        return match number(b, 0, 4) {
            Some(_) if b.len() > 8 => Read::Unknown,
            _ => refused(),
        };
    } else {
        let Some(at) = date_length(b).filter(|n| text.is_char_boundary(*n)) else {
            return refused();
        };
        let Some(day) = date(&b[..at.min(b.len())]) else {
            return refused();
        };
        // Any one character is the separator.
        let rest = &text[at..];
        let sep = rest.chars().next().map_or(0, char::len_utf8);
        (day, Some(&rest[sep..]))
    };
    let mut parts = [0; 4];
    let mut zone = None;
    if let Some(clock) = clock {
        let cut = clock.find(['+', '-', 'Z']);
        let read = time(&clock.as_bytes()[..cut.unwrap_or(clock.len())]);
        let Some((read, _)) = read.filter(|(_, left)| !left || cut.is_some()) else {
            return refused();
        };
        parts = read;
        if let Some(cut) = cut {
            let after = &clock.as_bytes()[cut + 1..];
            zone = if clock.as_bytes()[cut] == b'Z' {
                if !after.is_empty() {
                    return refused();
                }
                Some(0)
            } else {
                let Some(([h, m, s, _], false)) = time(after) else {
                    return refused();
                };
                Some(h * 3600 + m * 60 + s)
            };
        }
    }
    // The zone is made first; its errors name a `timedelta`.
    if zone.is_some_and(|s| s >= 86_400) {
        return Read::Unknown;
    }
    let [h, m, s, us] = parts;
    match day.and_then(|d| DateTime::new(d, h, m, s, us)) {
        Err(why) => Read::Refused(why),
        Ok(_) if zone.is_some() => Read::Aware,
        Ok(d) => Read::Given(d),
    }
}

#[cfg(test)]
mod tests {
    use super::{Read, read_date, read_datetime};

    fn quoted(text: &str) -> String {
        format!("'{text}'")
    }

    /// The forms with a known result are compared with CPython in
    /// `tests/batteries/iso_texts.py`.
    #[test]
    fn a_text_with_an_offset_is_an_aware_time() {
        for text in [
            "2024-01-02T03:04:05+00:00",
            "2024-01-02T03:04:05Z",
            "20240102T030405-0330",
            "2024-01-02T03:04:05.123456+05:45",
        ] {
            assert!(read_datetime(text, quoted) == Read::Aware, "{text}");
        }
        // The error names what a `timedelta` may hold; a week with a time
        // has a form of its own.
        for text in ["2024-01-02T03:04+25:00", "2024-W01-2T03:04"] {
            assert_eq!(read_datetime(text, quoted), Read::Unknown);
        }
    }

    #[test]
    fn a_refused_text_has_the_message_of_python() {
        let message = |text: &str| format!("Invalid isoformat string: '{text}'");
        for text in ["2024-01-02T03:04:05+", "2024-01-02T03:04Zx", "2024-01-02T"] {
            assert_eq!(read_datetime(text, quoted), Read::Refused(message(text)));
        }
        let text = "2024-01-02T03:04";
        assert_eq!(read_date(text, quoted), Read::Refused(message(text)));
    }
}
