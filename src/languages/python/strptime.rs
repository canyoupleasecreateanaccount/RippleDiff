//! `datetime.datetime.strptime` for a known text and format: what
//! `_strptime.py` of CPython makes of them in the C locale. A text with a
//! time zone is only refused where it does not fit; week numbers and the
//! directives of a locale are left out.

use super::dates::{DAYS, Date, DateTime, MONTHS};

/// What the call gives.
#[derive(Debug, PartialEq)]
pub enum Parsed {
    Given(DateTime),
    /// The text of the `ValueError`.
    Refused(String),
    /// The format has something that is not followed here.
    Unknown,
}

enum Token {
    Letter(u8),
    /// Any whitespace in the format: one or more of it in the text.
    Space,
    Field(u8),
}

/// Most steps of the search for a match.
const MOST_STEPS: usize = 20_000;

fn is_space(b: u8) -> bool {
    matches!(b, b'\t'..=b'\r' | 0x1c..=0x1f | b' ')
}

/// The format as what a text must have. `None`: not followed.
fn tokens(format: &str) -> Option<Vec<Token>> {
    let mut out = Vec::new();
    let mut seen = Vec::new();
    let mut bytes = format.bytes();
    while let Some(b) = bytes.next() {
        match b {
            b'%' => match bytes.next()? {
                b'%' => out.push(Token::Letter(b'%')),
                f if b"dfHImMSyYAaBbpz".contains(&f) && !seen.contains(&f) => {
                    seen.push(f);
                    out.push(Token::Field(f));
                }
                _ => return None,
            },
            b if is_space(b) => {
                if !matches!(out.last(), Some(Token::Space)) {
                    out.push(Token::Space);
                }
            }
            b => out.push(Token::Letter(b)),
        }
    }
    Some(out)
}

/// The names a field stands for, each with its number.
fn names(field: u8) -> Vec<(&'static str, i64)> {
    let numbered = |names: &[&'static str], short: bool| {
        let cut = |n: &'static str| if short { &n[..3] } else { n };
        (1..).zip(names).map(|(i, n)| (cut(n), i)).collect()
    };
    match field {
        b'A' => numbered(&DAYS, false),
        b'a' => numbered(&DAYS, true),
        b'B' => numbered(&MONTHS, false),
        b'b' => numbered(&MONTHS, true),
        _ => vec![("am", 0), ("pm", 1)],
    }
}

/// How many bytes of `rest` the field may take, in the order CPython tries
/// them, each with the number they are.
fn readings(field: u8, rest: &[u8]) -> Vec<(usize, i64)> {
    let digit = |i: usize| {
        let b = rest.get(i).filter(|b| b.is_ascii_digit())?;
        Some(i64::from(b - b'0'))
    };
    let number = |n: usize| (0..n).try_fold(0, |v, i| Some(v * 10 + digit(i)?));
    let mut out = Vec::new();
    let (least, most, spaced) = match field {
        b'd' => (1, 31, true),
        b'H' => (0, 23, true),
        b'I' => (1, 12, true),
        b'm' => (1, 12, false),
        b'M' => (0, 59, false),
        b'S' => (0, 61, false),
        b'y' => return number(2).map(|v| (2, v)).into_iter().collect(),
        b'Y' => return number(4).map(|v| (4, v)).into_iter().collect(),
        b'f' => {
            let micro = |n: usize| Some((n, number(n)? * 10_i64.pow(6 - n as u32)));
            return (1..=6).rev().filter_map(micro).collect();
        }
        b'z' => return zones(rest).into_iter().map(|n| (n, 0)).collect(),
        _ => {
            // Longer names first.
            let mut names = names(field);
            names.sort_by_key(|(n, _)| std::cmp::Reverse(n.len()));
            let starts = |n: &str| {
                let start = rest.get(..n.len());
                start.is_some_and(|s| s.eq_ignore_ascii_case(n.as_bytes()))
            };
            let fits = names.into_iter().filter(|(n, _)| starts(n));
            return fits.map(|(n, i)| (n.len(), i)).collect();
        }
    };
    let fits = |v: &i64| (least..=most).contains(v);
    out.extend(number(2).filter(fits).map(|v| (2, v)));
    out.extend(digit(0).filter(fits).map(|v| (1, v)));
    if spaced && rest.first() == Some(&b' ') {
        out.extend(digit(1).filter(fits).map(|v| (2, v)));
    }
    out
}

/// The lengths `rest` may have as a zone: `+0200`, `+02:00`, `-02:00:30`,
/// `Z`.
fn zones(rest: &[u8]) -> Vec<usize> {
    let digits = |at: usize, n: usize| {
        let part = rest.get(at..at + n);
        part.is_some_and(|p| p.iter().all(u8::is_ascii_digit))
    };
    // `:?[0-5]\d` from `at`: where it ends.
    let sixty = |at: usize| {
        let at = at + usize::from(rest.get(at) == Some(&b':'));
        (digits(at, 2) && rest[at] <= b'5').then_some(at + 2)
    };
    if rest.first() == Some(&b'Z') {
        return vec![1];
    }
    if !matches!(rest.first(), Some(b'+' | b'-')) || !digits(1, 2) {
        return Vec::new();
    }
    let Some(minutes) = sixty(3) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if let Some(seconds) = sixty(minutes) {
        if rest.get(seconds) == Some(&b'.') {
            let all = (1..=6).rev().filter(|n| digits(seconds + 1, *n));
            out.extend(all.map(|n| seconds + 1 + n));
        }
        out.push(seconds);
    }
    out.push(minutes);
    out
}

/// The first way `tokens` match the start of `text`: where it ends and the
/// numbers of the fields.
fn matched(
    tokens: &[Token],
    text: &[u8],
    at: usize,
    fields: &mut Vec<(u8, i64)>,
    steps: &mut usize,
) -> Option<usize> {
    *steps += 1;
    if *steps > MOST_STEPS {
        return None;
    }
    let Some((first, more)) = tokens.split_first() else {
        return Some(at);
    };
    let rest = &text[at..];
    match first {
        Token::Letter(b) => rest
            .first()
            .filter(|x| x.eq_ignore_ascii_case(b))
            .and_then(|_| matched(more, text, at + 1, fields, steps)),
        Token::Space => {
            let most = rest.iter().take_while(|b| is_space(**b)).count();
            (1..=most)
                .rev()
                .find_map(|n| matched(more, text, at + n, fields, steps))
        }
        Token::Field(f) => readings(*f, rest).into_iter().find_map(|(n, v)| {
            fields.push((*f, v));
            let end = matched(more, text, at + n, fields, steps);
            if end.is_none() {
                fields.pop();
            }
            end
        }),
    }
}

/// `datetime.datetime.strptime(text, format)`; `repr` writes a text as
/// `repr()` does.
pub fn strptime(text: &str, format: &str, repr: impl Fn(&str) -> String) -> Parsed {
    // Other digits and other cases of letters match too.
    if !text.is_ascii() || !format.is_ascii() {
        return Parsed::Unknown;
    }
    let Some(tokens) = tokens(format) else {
        return Parsed::Unknown;
    };
    let (mut fields, mut steps) = (Vec::new(), 0);
    let end = matched(&tokens, text.as_bytes(), 0, &mut fields, &mut steps);
    if steps > MOST_STEPS {
        return Parsed::Unknown;
    }
    let Some(end) = end else {
        return Parsed::Refused(format!(
            "time data {} does not match format {}",
            repr(text),
            repr(format)
        ));
    };
    if end != text.len() {
        return Parsed::Refused(format!("unconverted data remains: {}", &text[end..]));
    }
    if fields.iter().any(|(f, _)| *f == b'z') {
        return Parsed::Unknown;
    }
    // The last of `%b` and `%B`, as of `%y` and `%Y`, in the format counts.
    let last = |of: &[u8]| {
        let mut given = fields.iter().rev();
        given.find(|(f, _)| of.contains(f)).copied()
    };
    let number = |f: u8, other: i64| last(&[f]).map_or(other, |(_, v)| v);
    let year = match last(b"yY") {
        Some((b'y', v)) if v <= 68 => v + 2000,
        Some((b'y', v)) => v + 1900,
        Some((_, v)) => v,
        None => 1900,
    };
    let month = last(b"mbB").map_or(1, |(_, v)| v);
    let hour = match last(b"HI") {
        Some((b'I', v)) => v % 12 + 12 * number(b'p', 0),
        Some((_, v)) => v,
        None => 0,
    };
    let made = Date::new(year, month, number(b'd', 1))
        .and_then(|d| DateTime::new(d, hour, number(b'M', 0), number(b'S', 0), number(b'f', 0)));
    match made {
        Ok(d) => Parsed::Given(d),
        Err(why) => Parsed::Refused(why),
    }
}
