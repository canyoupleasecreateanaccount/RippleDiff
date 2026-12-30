//! How two versions of a function use code outside the repository
//! differently: the names of two outside values (`pandas.read_csv('a')#1`,
//! see `Interp::external_call_as`) say how each was made, and where the
//! names part, the versions made another call, passed other arguments or
//! read something else.

use std::collections::BTreeSet;

use crate::languages::python::value::{self, Value};

/// How much of one side is shown.
const MOST: usize = 160;
/// How many values given as arguments are looked into.
const DEEPEST: usize = 8;

/// The parts of a name: `a.b('x')#1.c[0]` is `a`, `b('x')#1`, `c[0]`.
fn parts(name: &str) -> Vec<&str> {
    split(name, |rest| rest.starts_with('.').then_some(1))
}

/// `text` cut at the separators found outside brackets and quotes.
fn split(text: &str, separator: impl Fn(&str) -> Option<usize>) -> Vec<&str> {
    let bytes = text.as_bytes();
    let (mut out, mut start, mut depth, mut i) = (Vec::new(), 0, 0usize, 0);
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let c = bytes[i];
        match quote {
            Some(q) => match c {
                b'\\' => i += 1,
                _ if c == q => quote = None,
                _ => {}
            },
            None => match c {
                b'\'' | b'"' => quote = Some(c),
                b'(' | b'[' | b'{' | b'<' => depth += 1,
                b')' | b']' | b'}' | b'>' => depth = depth.saturating_sub(1),
                _ if depth == 0 && text.is_char_boundary(i) => {
                    if let Some(n) = separator(&text[i..]) {
                        out.push(&text[start..i]);
                        i += n;
                        start = i;
                        continue;
                    }
                }
                _ => {}
            },
        }
        i += 1;
    }
    out.push(&text[start.min(text.len())..]);
    out
}

/// A part cut into what is called, its arguments and the call's number:
/// `b('x')#1` is `b`, `'x'`, `#1`.
fn call(part: &str) -> Option<(&str, &str, &str)> {
    let end = part.rfind(")#")?;
    let open = part.find('(')?;
    (open < end && open > 0).then(|| (&part[..open], &part[open + 1..end], &part[end + 1..]))
}

/// Whether the name is that of what a call or an `await` gave.
pub fn ends_in_call(name: &str) -> bool {
    parts(name).last().is_some_and(|p| {
        // `f()#1[0]` is an item of what the call gave.
        call(p).is_some_and(|(_, _, n)| n[1..].bytes().all(|b| b.is_ascii_digit()))
            || p.starts_with("(await ")
            // The constructor of a base class outside, which gives nothing.
            || p.starts_with("__init__(")
    })
}

/// The names with the arguments left out.
fn bare(name: &str) -> String {
    parts(name)
        .into_iter()
        .map(|p| call(p).map_or(p, |(f, _, _)| f))
        .collect::<Vec<_>>()
        .join(".")
}

/// Whether two outside values with these names were surely made in
/// different ways. Where a name says that an argument is not known, only
/// other calls tell.
pub fn differ(b: &str, a: &str) -> bool {
    let unknown = |n: &str| n.contains(value::UNKNOWN_ARGUMENT);
    b != a && (!(unknown(b) || unknown(a)) || bare(b) != bare(a))
}

/// Whether two outside values with these names differ whatever the code
/// outside gave: `x + 1` and `x + 2`, `x * 1.1` and `x * 1.2` (but for a
/// zero), the same text with another known part. Not of an object that may
/// not have been made.
pub fn surely_other(b: &str, a: &str) -> bool {
    let unknown = |n: &str| n.contains(value::UNKNOWN_ARGUMENT) || n.contains(value::IF_MADE);
    !unknown(b) && !unknown(a) && other(b, a, 0)
}

/// A number or a text as it is written in a name.
#[derive(PartialEq)]
enum Literal<'t> {
    Number(f64),
    Text(&'t str),
}

fn literal(s: &str) -> Option<Literal<'_>> {
    let first = s.chars().next()?;
    if matches!(first, '\'' | '"') {
        let inner = s.get(1..)?.strip_suffix(first)?;
        let mut escaped = false;
        let ends = inner.chars().any(|c| {
            let end = c == first && !escaped;
            escaped = c == '\\' && !escaped;
            end
        });
        return (!ends && !escaped).then_some(Literal::Text(inner));
    }
    let digits = |c: char| c.is_ascii_digit() || matches!(c, '.' | 'e' | '+' | '-');
    (s.contains(|c: char| c.is_ascii_digit()) && s.chars().all(digits))
        .then(|| s.parse().ok().map(Literal::Number))
        .flatten()
}

fn other(b: &str, a: &str, depth: usize) -> bool {
    if b == a || depth > DEEPEST {
        return false;
    }
    let (b, a) = (whole(b), whole(a));
    let value = |s: &'_ str| -> String {
        match s
            .strip_prefix("<external ")
            .and_then(|s| s.strip_suffix('>'))
        {
            Some(inner) => inner.to_owned(),
            None => s.to_owned(),
        }
    };
    let (b, a) = (value(&b), value(&a));
    if let (Some(x), Some(y)) = (literal(&b), literal(&a)) {
        return x != y;
    }
    let within = |s: &str, open: &str| -> Option<String> {
        Some(whole(s.strip_prefix(open)?.strip_suffix(')')?))
    };
    if let (Some(x), Some(y)) = (within(&b, "-("), within(&a, "-(")) {
        return other(&x, &y, depth + 1);
    }
    // `x` and `x + 1`.
    if shifted(&b, within(&a, "(")) || shifted(&a, within(&b, "(")) {
        return true;
    }
    if let (Some(x), Some(y)) = (within(&b, "("), within(&a, "(")) {
        let space = |r: &str| r.starts_with(' ').then_some(1);
        let (x, y) = (split(&x, space), split(&y, space));
        let ([l, op, r], [m, too, s]) = (x.as_slice(), y.as_slice()) else {
            return false;
        };
        let nothing = |v: &str| literal(v) == Some(Literal::Number(0.0));
        return op == too
            && match *op {
                "+" | "-" => true,
                "*" | "/" => !nothing(l) && !nothing(r) && !nothing(m) && !nothing(s),
                _ => false,
            }
            && match (l == m, r == s) {
                (true, false) => other(r, s, depth + 1),
                (false, true) => other(l, m, depth + 1),
                _ => false,
            };
    }
    let (x, y) = match (within(&b, "str("), within(&a, "str(")) {
        (Some(x), Some(y)) => (x, y),
        // `x` and `f"{x}.txt"`.
        (Some(text), None) => return adds_to(&text, &a),
        (None, Some(text)) => return adds_to(&text, &b),
        (None, None) => return false,
    };
    let (x, y) = (Pieces::of(&x), Pieces::of(&y));
    // The first place where they part, from either end: unlike there.
    if x.part_unlike(&y, false) || x.part_unlike(&y, true) {
        return true;
    }
    if x.values == y.values {
        // The known texts around the same values: of another length in all,
        // or only one of them another one. An escape is more than one
        // character here: its length says nothing.
        let size = |p: &Pieces| p.known.iter().map(|t| t.chars().count()).sum::<usize>();
        let plain = |p: &Pieces| !p.known.iter().any(|t| t.contains('\\'));
        let changed = x.known.iter().zip(&y.known).filter(|(k, l)| k != l);
        return plain(&x) && plain(&y) && size(&x) != size(&y) || changed.count() == 1;
    }
    x.known == y.known
        && one_differs(
            &x.values.iter().map(String::as_str).collect::<Vec<_>>(),
            &y.values.iter().map(String::as_str).collect::<Vec<_>>(),
        )
        .is_some_and(|(v, w)| other(v, w, depth + 1))
}

/// Whether `sum`, the inside of an operation in parentheses, is `value`
/// with a constant that makes it another one: `value + 1`, `value * 2`.
fn shifted(value: &str, sum: Option<String>) -> bool {
    let Some(sum) = sum else {
        return false;
    };
    let parts = split(&sum, |r: &str| r.starts_with(' ').then_some(1));
    let [l, op, r] = parts.as_slice() else {
        return false;
    };
    let same = |v: &str| {
        let v = whole(v);
        v == value
            || v.strip_prefix("<external ")
                .and_then(|v| v.strip_suffix('>'))
                == Some(value)
    };
    let by = |c: &str| match (*op, literal(c)) {
        ("+" | "-", Some(Literal::Number(n))) => n != 0.0,
        ("+", Some(Literal::Text(t))) => !t.is_empty(),
        ("*" | "/", Some(Literal::Number(n))) => n != 1.0 && n != 0.0,
        _ => false,
    };
    same(l) && by(r) || same(r) && matches!(*op, "+" | "*") && by(l)
}

/// Whether the text of `pieces` is that of the outside value `of` alone,
/// with more text around it.
fn adds_to(pieces: &str, of: &str) -> bool {
    let pieces = Pieces::of(pieces);
    matches!(pieces.values.as_slice(), [v] if *v == format!("<external {of}>"))
        && pieces.known.iter().any(|t| !t.is_empty())
}

/// A text of known texts and values between them, and of such texts.
struct Pieces {
    /// One more than values.
    known: Vec<String>,
    values: Vec<String>,
}

impl Pieces {
    /// Of the arguments of a `str(...)`.
    fn of(arguments: &str) -> Pieces {
        let mut pieces = Pieces {
            known: vec![String::new()],
            values: Vec::new(),
        };
        pieces.add(arguments, 0);
        pieces
    }

    /// Whether the texts are surely unlike at the first place where they
    /// part, read from the start or from the end: the same text before it,
    /// and there two texts of which neither goes on as the other.
    fn part_unlike(&self, other: &Pieces, from_end: bool) -> bool {
        fn at(list: &[String], i: usize, from_end: bool) -> Option<&String> {
            match from_end {
                true => list.iter().rev().nth(i),
                false => list.get(i),
            }
        }
        for i in 0..self.known.len().min(other.known.len()) {
            let known = [&self.known, &other.known].map(|p| at(p, i, from_end));
            let [Some(k), Some(l)] = known else {
                return false;
            };
            if k != l {
                return match from_end {
                    true => !k.ends_with(l.as_str()) && !l.ends_with(k.as_str()),
                    false => !k.starts_with(l.as_str()) && !l.starts_with(k.as_str()),
                };
            }
            if at(&self.values, i, from_end) != at(&other.values, i, from_end) {
                return false;
            }
        }
        false
    }

    /// Adds the arguments of a `str(...)`.
    fn add(&mut self, arguments: &str, depth: usize) {
        for piece in split(arguments, |r| r.starts_with(", ").then_some(2)) {
            if let Some(Literal::Text(t)) = literal(piece) {
                // A quote is escaped or not by what else the text has.
                let t = t.replace("\\'", "'");
                self.known.last_mut().expect("never empty").push_str(&t);
                continue;
            }
            let inner = whole(piece);
            let inner = inner
                .strip_prefix("<external str(")
                .and_then(|s| s.strip_suffix(")>"))
                .filter(|_| depth < DEEPEST)
                .map(whole);
            match inner {
                Some(inner) => self.add(&inner, depth + 1),
                None => {
                    self.values.push(piece.to_owned());
                    self.known.push(String::new());
                }
            }
        }
    }
}

/// What a call did, for [`calls_differ`]: its name with the arguments, or
/// without them where one is not known in either version. Which call of
/// several gave a value (`#2`) says nothing here: a version that reads
/// once more counts on from there.
fn deed(name: &str, known: bool) -> String {
    let text = match known {
        true => plain(&expanded(name, 0)),
        false => bare(name),
    };
    let mut out = String::new();
    let mut rest = text.as_str();
    while let Some(at) = rest.find(")#") {
        out.push_str(&rest[..=at]);
        rest = rest[at + 2..].trim_start_matches(|c: char| c.is_ascii_digit());
    }
    out.push_str(rest);
    out
}

/// The first calls of code outside the repository that only one of two
/// runs made, given the names of all they made, in order. `None`: the runs
/// made the same ones, or it is not known.
pub fn calls_differ(b: &[String], a: &[String]) -> Option<String> {
    // The arguments of a call are not all known: the text it stands for
    // was not kept, or a value in it is not known.
    let unsure = |n: &&String| {
        let whole = expanded(n, 0);
        whole.contains(value::UNKNOWN_ARGUMENT) || whole.contains("...")
    };
    let open: BTreeSet<String> = b
        .iter()
        .chain(a)
        .filter(|n| unsure(n))
        .map(|n| deed(n, false))
        .collect();
    let deeds = |names: &[String]| -> Vec<String> {
        names
            .iter()
            .map(|n| deed(n, !open.contains(&deed(n, false))))
            .collect()
    };
    let (db, da) = (deeds(b), deeds(a));
    // The first one made more often than in the other run.
    let only = |x: &[String], y: &[String]| {
        (0..x.len()).find(|i| {
            let count = |v: &[String]| v.iter().filter(|d| **d == x[*i]).count();
            count(&x[..=*i]) > count(y)
        })
    };
    match (only(&db, &da), only(&da, &db)) {
        (Some(i), Some(k)) => Some(difference(&b[i], &a[k])),
        (Some(i), None) => Some(format!("uses {} only before the change", fit(&b[i]))),
        (None, Some(k)) => Some(format!("uses {} only after the change", fit(&a[k]))),
        (None, None) => {
            let at = db.iter().zip(&da).position(|(x, y)| x != y)?;
            Some(format!(
                "uses the same outside code in another order: {} before the change, {} after",
                fit(&b[at]),
                fit(&a[at])
            ))
        }
    }
}

/// Where the two names part, as shown to a reader: the calls that differ,
/// with the arguments that do.
pub fn difference(b: &str, a: &str) -> String {
    let (b, a) = parting(b, a, 0);
    sides("uses", &b, &a)
}

/// `uses f(1) before the change, f(2) after`.
pub fn sides(how: &str, b: &str, a: &str) -> String {
    let (x, y) = (fit(b), fit(a));
    if x == y {
        return format!("{how} {x} with other values");
    }
    format!("{how} {x} before the change, {y} after")
}

/// The place `name` of an outside object (`resp.headers['X']`).
pub fn place(o: &value::Object, name: &str) -> String {
    let label = value::placeholder_label(&o.class);
    fit(&match name.starts_with('[') {
        true => format!("{label}{name}"),
        false => format!("{label}.{name}"),
    })
}

/// How the versions gave the outside object other values: what they wrote
/// into the place `name`, or the arguments kept for the call that made it.
pub fn written(o: &value::Object, name: &str, b: &Value, a: &Value) -> String {
    if name == value::ITEM_LOG {
        return items_written(o, b, a);
    }
    if value::is_hidden(name) {
        let (b, a) = narrowed(&b.to_string(), &a.to_string(), 0);
        let call = fit(value::placeholder_label(&o.class));
        return format!("{} in {call}", sides("uses", &b, &a));
    }
    let (b, a) = narrowed(&b.to_string(), &a.to_string(), 0);
    sides(&format!("sets {} to", place(o, name)), &b, &a)
}

/// How the versions gave the outside object other code: `code` is a
/// function or class of the repository that changed, in the place `name` or
/// in the arguments of the call that made the object.
pub fn given(o: &value::Object, name: &str, code: &str) -> String {
    if name == value::ITEM_LOG || value::is_hidden(name) {
        return given_to(value::placeholder_label(&o.class), code);
    }
    format!("sets {} to code that changed: {code}", place(o, name))
}

/// The outside value `label` is, or comes from, the name `full` that the import
/// binds, by `code` of the repository that changed.
pub fn computed(label: &str, full: &str, code: &str) -> String {
    let label = fit(label);
    let which = match code == full {
        true => String::new(),
        false => format!(" ({code})"),
    };
    format!("uses {label}: code that gives {full} its value at import changed{which}")
}

/// The result is or holds code of the repository that changed.
pub fn returned(code: &str) -> String {
    format!("returns code that changed: {code}")
}

/// [`given`] in the arguments of `call`.
pub fn given_to(call: &str, code: &str) -> String {
    format!("gives {} code that changed: {code}", fit(call))
}

/// How the versions gave `call` objects or containers with other values: `b`
/// and `a` are what it got.
pub fn given_other(call: &str, b: &[Value], a: &[Value]) -> String {
    let call = fit(call);
    let found = (b.iter().zip(a)).find_map(|(b, a)| first_other(b, a, 0));
    match found {
        Some((place, b, a)) => {
            let (b, a) = narrowed(&b, &a, 0);
            let what = format!("gives {call} an object with {place}");
            sides(&what, &b, &a)
        }
        None => format!("gives {call} other values"),
    }
}

/// The question `asked` of objects with other values in the two versions:
/// `b` and `a` are what the value it is about was read from. `None` when
/// both hold the same in every place both have.
pub fn asked_of_other(asked: &str, b: &[Value], a: &[Value]) -> Option<String> {
    let (place, b, a) = (b.iter().zip(a)).find_map(|(b, a)| first_other(b, a, 0))?;
    let (b, a) = narrowed(&b, &a, 0);
    let what = format!("asks {} of an object with {place}", fit(asked));
    Some(sides(&what, &b, &a))
}

/// The first place in two values where they show as different (`.k[0]`),
/// and what is there.
fn first_other(b: &Value, a: &Value, depth: usize) -> Option<(String, String, String)> {
    if depth > 6 {
        return None;
    }
    let items = |b: &[Value], a: &[Value]| {
        (b.iter().zip(a).enumerate()).find_map(|(i, (b, a))| {
            let (place, b, a) = first_other(b, a, depth + 1)?;
            Some((format!("[{i}]{place}"), b, a))
        })
    };
    let inner = match (b, a) {
        (Value::List(b), Value::List(a)) => items(&b.borrow(), &a.borrow()),
        (Value::Tuple(b), Value::Tuple(a)) => items(b, a),
        (Value::Dict(b), Value::Dict(a)) => {
            let (b, a) = (b.borrow(), a.borrow());
            b.iter().zip(a.iter()).find_map(|((k, b), (l, a))| {
                let (place, b, a) = first_other(b, a, depth + 1).filter(|_| k.same(l))?;
                Some((format!("[{k}]{place}"), b, a))
            })
        }
        (Value::Object(b), Value::Object(a)) if b.class == a.class => {
            let (b, a) = (b.attrs.borrow(), a.attrs.borrow());
            b.iter().find_map(|(k, x)| {
                let (_, y) = a.iter().find(|(n, _)| n == k && !value::is_hidden(k))?;
                let (place, b, a) = first_other(x, y, depth + 1)?;
                Some((format!(".{k}{place}"), b, a))
            })
        }
        _ => None,
    };
    inner.or_else(|| {
        let (b, a) = (b.to_string(), a.to_string());
        (b != a).then_some((String::new(), b, a))
    })
}

/// The first item the versions wrote into `o` differently.
fn items_written(o: &value::Object, b: &Value, a: &Value) -> String {
    let pairs = |v: &Value| match v {
        Value::Tuple(t) => t.to_vec(),
        _ => Vec::new(),
    };
    let (b, a) = (pairs(b), pairs(a));
    let at = b.iter().zip(&a).take_while(|(x, y)| x.same(y)).count();
    let pair = |v: Option<&Value>| match v {
        Some(Value::Tuple(t)) if t.len() == 2 => Some((t[0].to_string(), t[1].to_string())),
        _ => None,
    };
    let label = fit(value::placeholder_label(&o.class));
    match (pair(b.get(at)), pair(a.get(at))) {
        (Some((k, _)), None) => format!(
            "sets {} only before the change",
            fit(&format!("{label}[{k}]"))
        ),
        (None, Some((k, _))) => format!(
            "sets {} only after the change",
            fit(&format!("{label}[{k}]"))
        ),
        (Some((k1, x)), Some((k2, y))) if k1 == k2 => {
            let (x, y) = narrowed(&x, &y, 0);
            sides(
                &format!("sets {} to", fit(&format!("{label}[{k1}]"))),
                &x,
                &y,
            )
        }
        (Some((k1, _)), Some((k2, _))) => {
            let (x, y) = narrowed(&k1, &k2, 0);
            sides(&format!("sets the items of {label} under"), &x, &y)
        }
        (None, None) => format!("sets the items of {label} in another way"),
    }
}

fn parting(b: &str, a: &str, depth: usize) -> (String, String) {
    let (pb, pa) = (parts(b), parts(a));
    let same = pb.iter().zip(&pa).take_while(|(x, y)| x == y).count();
    // One continues the other: the last part they share, then the rest.
    let i = same.min(pb.len() - 1).min(pa.len() - 1);
    let (sb, sa) = (pb[i], pa[i]);
    if same < pb.len().min(pa.len()) && depth < DEEPEST {
        if let (Some((f, x, n)), Some((g, y, m))) = (call(sb), call(sa))
            && f == g
            && n == m
        {
            let (x, y) = (whole(x), whole(y));
            if let Some((x, y)) = one_differs(&arguments(&x), &arguments(&y))
                && let Some(inner) = inside(x, y, depth)
            {
                return inner;
            }
        } else if let Some(inner) = inside(sb, sa, depth) {
            return inner;
        }
    }
    (shown(&pb, i, sa), shown(&pa, i, sb))
}

/// The value both texts show, without `name=` before it.
fn argument(s: &str) -> &str {
    match s.split_once('=') {
        Some((k, v)) if k.chars().all(|c| c.is_alphanumeric() || c == '_') => v,
        _ => s,
    }
}

/// The only two items that differ.
fn one_differs<'t>(b: &[&'t str], a: &[&'t str]) -> Option<(&'t str, &'t str)> {
    if b.len() != a.len() {
        return None;
    }
    let mut other = b.iter().zip(a).filter(|(x, y)| x != y);
    let (x, y) = other.next()?;
    other.next().is_none().then(|| (argument(x), argument(y)))
}

/// Where two texts of values part, when that is in one value from outside
/// or in one operand.
fn inside(b: &str, a: &str, depth: usize) -> Option<(String, String)> {
    let (b, a) = (whole(b), whole(a));
    let external = |s: &str| {
        let s = s.strip_prefix("<external ")?.strip_suffix('>')?;
        // One value, not `<external a>, <external b>`.
        (split(&format!("<{s}>"), |r| r.starts_with(',').then_some(1)).len() == 1)
            .then(|| s.to_owned())
    };
    if let (Some(x), Some(y)) = (external(&b), external(&a)) {
        return Some(parting(&x, &y, depth + 1));
    }
    // `(<external a> + 1)`, `(1, <external a>)`.
    let inner = |s: &str| Some(s.strip_prefix('(')?.strip_suffix(')')?.to_owned());
    let (x, y) = (inner(&b)?, inner(&a)?);
    let words = |s: &'static str, t: &'_ str| -> Vec<String> {
        split(t, |r| r.starts_with(s).then_some(s.len()))
            .into_iter()
            .map(str::to_owned)
            .collect()
    };
    [", ", " "].into_iter().find_map(|s| {
        let (x, y) = (words(s, &x), words(s, &y));
        let refs = |v: &'_ [String]| v.iter().map(String::as_str).collect::<Vec<_>>().join("\0");
        let (x, y) = (refs(&x), refs(&y));
        let (x, y): (Vec<&str>, Vec<&str>) = (x.split('\0').collect(), y.split('\0').collect());
        let (x, y) = one_differs(&x, &y)?;
        inside(x, y, depth + 1)
    })
}

/// Two texts of values, or of the one outside value in them that differs.
fn narrowed(b: &str, a: &str, depth: usize) -> (String, String) {
    inside(b, a, depth).unwrap_or_else(|| (b.to_owned(), a.to_owned()))
}

fn arguments(text: &str) -> Vec<&str> {
    split(text, |r| r.starts_with(", ").then_some(2))
}

/// The text a shortened one (`...8f148bea`) stands for, when the run kept
/// it.
fn whole(text: &str) -> String {
    value::long_text(text).unwrap_or_else(|| text.to_owned())
}

/// The part `i` of a name with the module path before it, its arguments
/// without those that `other`, the same part in the other version, has too.
fn shown(parts: &[&str], i: usize, other: &str) -> String {
    let plain = |p: &str| p.chars().all(|c| c.is_alphanumeric() || c == '_');
    let mut from = i;
    while from > 0 && plain(parts[from - 1]) {
        from -= 1;
    }
    let mut out = String::new();
    if from > 0 {
        out.push_str("...");
    }
    for p in &parts[from..i] {
        out.push_str(p);
        out.push('.');
    }
    let part = parts[i];
    match (call(part), call(other)) {
        (Some((f, x, n)), Some((g, y, m))) if f == g && x != y => {
            let (x, y) = (whole(x), whole(y));
            let (x, y) = (arguments(&x), arguments(&y));
            let mut args: Vec<&str> = Vec::new();
            for (k, v) in x.iter().enumerate() {
                let kept = if argument(v) != *v {
                    !y.contains(v)
                } else {
                    y.get(k) != Some(v)
                };
                match args.last() {
                    _ if kept => args.push(v),
                    Some(&"...") => {}
                    _ => args.push("..."),
                }
            }
            out.push_str(&format!("{f}({})", args.join(", ")));
            if n != m {
                out.push_str(n);
            }
        }
        (Some((f, x, n)), other) => {
            out.push_str(&format!("{f}({})", whole(x)));
            // The same call made another time.
            if other.is_some_and(|(g, y, _)| f == g && x == y) {
                out.push_str(n);
            }
        }
        _ => out.push_str(part),
    }
    // A module or an attribute alone (`sys`) says little: on to the call
    // or to the end of the name.
    let mut at = i;
    while at + 1 < parts.len() && ((at == i && other == part) || plain(parts[at])) {
        at += 1;
        out.push('.');
        out.push_str(parts[at]);
    }
    out
}

/// A text of outside values for a reader: what was cut out of names is
/// back, `<external x>` is `x`, and arguments deep inside give way to `...`
/// until it is short enough.
pub fn fit(text: &str) -> String {
    let text = plain(&expanded(text, 0));
    if text.chars().count() <= MOST {
        return text;
    }
    for depth in (0..DEEPEST).rev() {
        let short = collapsed(&text, depth);
        if short.chars().count() <= MOST {
            return short;
        }
    }
    let text = collapsed(&text, 0);
    match text.char_indices().nth(MOST) {
        Some((at, _)) => format!("{}...", &text[..at]),
        None => text,
    }
}

/// The text with the names of `module` as its own code writes them.
pub fn within(text: &str, module: &str) -> String {
    let prefix = format!("{module}.");
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(&prefix) {
        out.push_str(&rest[..at]);
        let own = !out.ends_with(|c: char| c.is_alphanumeric() || c == '_' || c == '.')
            || out.ends_with("...");
        if !own {
            out.push_str(&prefix);
        }
        rest = &rest[at + prefix.len()..];
    }
    out.push_str(rest);
    out
}

/// The text with what the run cut out of it (`...8f148bea`, `...#8f148bea`).
fn expanded(text: &str, depth: usize) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("...") {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        let hash = usize::from(tail[3..].starts_with('#'));
        let end = 3 + hash + 8;
        match tail.get(..end).and_then(value::long_text) {
            Some(t) if depth < DEEPEST && out.len() < 4000 => {
                out.push_str(&expanded(&t, depth + 1));
                rest = &tail[end..];
            }
            _ => {
                out.push_str("...");
                rest = &tail[3..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// The text without the marks of outside values and the number of a first
/// call.
fn plain(text: &str) -> String {
    const MARK: &str = "<external ";
    let mut out = String::new();
    // Whether each `<` that is open starts a mark.
    let mut open: Vec<bool> = Vec::new();
    let mut i = 0;
    while i < text.len() {
        let rest = &text[i..];
        let c = rest.chars().next().unwrap_or(' ');
        if rest.starts_with(MARK) {
            open.push(true);
            i += MARK.len();
            continue;
        }
        if rest.starts_with("#1") && !rest[2..].starts_with(|c: char| c.is_ascii_digit()) {
            i += 2;
            continue;
        }
        match c {
            // `a < b` is no bracket.
            '<' if !rest[1..].starts_with([' ', '=']) => {
                open.push(false);
                out.push(c);
            }
            '>' if !out.ends_with(' ') && !out.ends_with('-') => {
                if open.pop() != Some(true) {
                    out.push(c);
                }
            }
            c => out.push(c),
        }
        i += c.len_utf8();
    }
    out
}

/// The text with the arguments of calls more than `depth` brackets deep
/// left out.
fn collapsed(text: &str, depth: usize) -> String {
    /// Arguments this short stay.
    const SHORT: usize = 8;
    let mut out = String::new();
    // Where each open bracket starts in `out`, and whether it is a call.
    let mut open: Vec<(usize, bool)> = Vec::new();
    for c in text.chars() {
        match c {
            '(' | '[' => {
                let called = c == '('
                    && out.ends_with(|c: char| c.is_alphanumeric() || c == '_' || c == ']');
                out.push(c);
                open.push((out.len(), called));
            }
            ')' | ']' => {
                if let Some((at, called)) = open.pop()
                    && called
                    && open.len() >= depth
                    && out.len() - at > SHORT
                {
                    out.truncate(at);
                    out.push_str("...");
                }
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_moved_by_a_constant_is_surely_another_one() {
        for (b, a, surely) in [
            ("load()#1", "(<external load()#1> + 1)", true),
            ("load()#1", "(<external load()#1> * 2)", true),
            ("load()#1", "(<external load()#1> + 0)", false),
            ("load()#1", "(<external load()#1> * 1)", false),
            ("load()#1", "(<external load()#1> * 0)", false),
            ("load()#1", "(<external other()#1> + 1)", false),
            ("load()#1", "str(<external load()#1>, '!')", true),
            ("str('a', <external load()#1>)", "load()#1", true),
            ("load()#1", "str(<external load()#1>)", false),
            ("load()#1", "str(<external other()#1>, '!')", false),
            (
                "load()#1",
                "str(<external load()#1>, <external load()#1>)",
                false,
            ),
        ] {
            assert_eq!(surely_other(b, a), surely, "{b} / {a}");
        }
    }

    #[test]
    fn the_calls_that_part_are_shown() {
        for (b, a, expected) in [
            (
                "pandas.read_csv('a')#1.assign(Country='DE', x=1)#1.rename()#1",
                "pandas.read_csv('a')#1.assign(Country='FR', x=1)#1.rename()#1",
                "uses ...assign(Country='DE', ...) before the change, ...assign(Country='FR', ...) after",
            ),
            (
                "requests.get('u')#1.json()#1",
                "requests.post('u')#1.json()#1",
                "uses requests.get('u') before the change, requests.post('u') after",
            ),
            (
                "f(<external g(1)#1>, 2)#1",
                "f(<external g(3)#1>, 2)#1",
                "uses g(1) before the change, g(3) after",
            ),
            (
                "(<external m.a> + 1)",
                "(<external m.b> + 1)",
                "uses m.a before the change, m.b after",
            ),
            (
                "m.f()#1",
                "m.f()#2",
                "uses m.f() before the change, m.f()#2 after",
            ),
            (
                "m.f('(')#1",
                "m.f('(')#1.g",
                "uses m.f('(') before the change, m.f('(').g after",
            ),
            (
                "m.a.b",
                "m.a.c",
                "uses m.a.b before the change, m.a.c after",
            ),
        ] {
            assert!(differ(b, a), "{b} / {a}");
            assert_eq!(difference(b, a), expected);
        }
    }

    #[test]
    fn calls_of_one_run_only_are_named() {
        let names = |v: &[&str]| v.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
        for (b, a, expected) in [
            (&["r.get('a')#1"][..], &["r.get('a')#1"][..], None),
            // The numbers tell calls apart, not versions.
            (&["r.get('a')#2"], &["r.get('a')#1"], None),
            (
                &["r.post('a', json=1)#1"],
                &["r.post('a', json=2)#1"],
                Some("uses r.post(..., json=1) before the change, r.post(..., json=2) after"),
            ),
            (
                &["r.get('a')#1"],
                &["r.get('a')#1", "r.get('a')#2"],
                Some("uses r.get('a')#2 only after the change"),
            ),
            (
                &["r.get('a')#1", "r.get('b')#1"],
                &["r.get('b')#1"],
                Some("uses r.get('a') only before the change"),
            ),
            (
                &["r.get('a')#1", "r.get('b')#1"],
                &["r.get('b')#1", "r.get('a')#1"],
                Some(
                    "uses the same outside code in another order: r.get('a') before the change, r.get('b') after",
                ),
            ),
        ] {
            assert_eq!(
                calls_differ(&names(b), &names(a)).as_deref(),
                expected,
                "{b:?} / {a:?}"
            );
        }
        // An argument that is not known tells nothing.
        let unknown = format!("r.get({})#1", value::UNKNOWN_ARGUMENT);
        assert_eq!(calls_differ(&[unknown], &names(&["r.get('a')#1"])), None);
    }

    #[test]
    fn a_long_text_leaves_out_what_is_deep_inside() {
        let deep = "a.f(<external b.g('0123456789')#1>, <external b.h('0123456789')#2>)#1";
        assert_eq!(fit(deep), "a.f(b.g('0123456789'), b.h('0123456789')#2)");
        let long = format!("size=({deep}.shape[0], {deep}.shape[1], {deep}.shape[2])");
        assert_eq!(
            fit(&long),
            "size=(a.f(b.g(...), b.h(...)#2).shape[0], a.f(b.g(...), b.h(...)#2).shape[1], a.f(b.g(...), b.h(...)#2).shape[2])"
        );
        value::begin_case();
        value::keep_long_text("...0123abcd", "<external m.a>, 1");
        assert_eq!(fit("f(...0123abcd)#1 < 5"), "f(m.a, 1) < 5");
    }

    #[test]
    fn names_of_the_module_are_short() {
        assert_eq!(
            within("uses a.b.f(a.b.c, x.a.b.d)", "a.b"),
            "uses f(c, x.a.b.d)"
        );
        assert_eq!(within("data.x", "a"), "data.x");
    }

    #[test]
    fn values_with_another_known_part_surely_differ() {
        let (x, y) = ("<external f(1)#1>", "<external g(1)#1>");
        for (b, a) in [
            (format!("({x} + 1)"), format!("({x} + 2)")),
            (format!("(2 - {x})"), format!("(3 - {x})")),
            (format!("({x} * 1.1)"), format!("({x} * 1.2)")),
            (format!("({x} + 'a')"), format!("({x} + 'b')")),
            (
                format!("-(<external ({x} + 1)>)"),
                format!("-(<external ({x} + 2)>)"),
            ),
            (
                format!("str('a ', {x}, 'b')"),
                format!("str('a ', {x}, 'c')"),
            ),
            (format!("str('a ', {x})"), format!("str('a ', {x}, '\\n')")),
            (
                format!("str(<external ({x} + 1)>, 'b')"),
                format!("str(<external ({x} + 2)>, 'b')"),
            ),
            // The value itself and what a constant makes of it.
            (x.to_owned(), format!("<external ({x} + 1)>")),
            ("f(1)#1".to_owned(), format!("({x} - 2)")),
            (format!("('a' + {x})"), x.to_owned()),
            (format!("(2 * {x})"), x.to_owned()),
            // Two places, of the same length.
            (
                format!("str('a1', {x}, 'b1')"),
                format!("str('a2', {x}, 'b2')"),
            ),
            // The same up to there, whatever follows, from either end.
            (
                format!("str('a1', {x}, 'b')"),
                format!("str('a2', {y}, 'b', {x})"),
            ),
            (
                format!("str({x}, 'b1', {y})"),
                format!("str('a', {y}, 'b2', {y})"),
            ),
            // Texts made of texts.
            (
                format!("str(<external str('a1', {x})>, <external str('b', {y})>)"),
                format!("str(<external str('a2', {x})>, <external str('bc', {y})>)"),
            ),
        ] {
            assert!(surely_other(&b, &a), "{b} {a}");
        }
        for (b, a) in [
            (format!("({x} + 1)"), format!("({x} + 1.0)")),
            (x.to_owned(), format!("({x} + 0)")),
            (x.to_owned(), format!("({x} * 1)")),
            (x.to_owned(), format!("({x} + '')")),
            (x.to_owned(), format!("({y} + 1)")),
            (x.to_owned(), format!("({x} % 2)")),
            (format!("({x} * 0)"), format!("({x} * 1)")),
            (format!("({x} % 2)"), format!("({x} % 3)")),
            (format!("({x} + 1)"), format!("({x} - 1)")),
            (format!("({x} + (1,))"), format!("({x} + (2,))")),
            // 'ab' + 'c' + '' and 'a' + 'c' + 'b' for some values of `x`.
            (format!("str('ab', {x})"), format!("str('a', {x}, 'b')")),
            (format!("str({x}, {y})"), format!("str({y}, {x})")),
            (format!("str({x}, 'a', {y})"), format!("str({y}, 'b', {x})")),
            // The same start, its quote escaped or not.
            (
                format!("str('it\\'s \"', {x})"),
                format!("str(\"it's \", {y})"),
            ),
            (
                format!("(<external m.A object{}.x> + 1)", value::IF_MADE),
                format!("(<external m.A object{}.x> + 2)", value::IF_MADE),
            ),
            ("f(1)#1".to_owned(), "f(2)#1".to_owned()),
            (format!("f({x}, 1)#2"), format!("f({x}, 2)#2")),
            (
                format!("(<external f({})#1> + 1)", value::UNKNOWN_ARGUMENT),
                format!("(<external f({})#1> + 2)", value::UNKNOWN_ARGUMENT),
            ),
        ] {
            assert!(!surely_other(&b, &a), "{b} {a}");
        }
    }

    #[test]
    fn an_unknown_argument_says_nothing() {
        let u = value::UNKNOWN_ARGUMENT;
        assert!(!differ(
            &format!("f({u}...1a)#1"),
            &format!("f({u}...2b)#1")
        ));
        assert!(differ(&format!("f({u})#1.g"), &format!("f({u})#1.h")));
    }
}
