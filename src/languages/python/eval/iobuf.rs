//! `io.StringIO` and `io.BytesIO`: a buffer and a position kept as hidden
//! attributes of a plain object.

use super::*;
use crate::languages::python::value::Object;
use std::rc::Rc;

/// Whether `class` is one of the buffers.
pub fn is_buffer(class: &str) -> bool {
    matches!(class, "io.StringIO" | "io.BytesIO")
}

pub(super) const BUF: &str = "\u{0}buf";
pub(super) const POS: &str = "\u{0}pos";
/// The value from outside that a buffer given to outside code stands for.
const GIVEN: &str = "\u{0}given";

/// Whether code outside the analyzed one has the buffer.
pub(super) fn given(o: &Object) -> bool {
    o.get(GIVEN).is_some()
}

/// Marks a buffer as given to outside code: what it holds is `now`.
pub(super) fn give(o: &Object, now: Value) {
    o.set(GIVEN, now.clone());
    o.set(BUF, now);
    o.set(POS, Value::Int(0));
}

/// What answers the call of `method` on a buffer that outside code has:
/// `None` when the buffer itself does.
pub(super) fn holder(o: &Object, method: &str) -> Option<Value> {
    let own = ["close", "readable", "writable", "seekable", "isatty"];
    let held = o.get(GIVEN)?;
    (!own.contains(&method) && o.get("closed") != Some(Value::Bool(true))).then_some(held)
}

/// The contents as items: chars for text, bytes otherwise.
enum Buf {
    Text(Vec<char>),
    Bytes(Vec<u8>),
}

impl Buf {
    fn len(&self) -> usize {
        match self {
            Buf::Text(v) => v.len(),
            Buf::Bytes(v) => v.len(),
        }
    }
    fn slice(&self, a: usize, b: usize) -> Value {
        let (a, b) = (a.min(self.len()), b.min(self.len()));
        let b = b.max(a);
        match self {
            Buf::Text(v) => Value::str(&v[a..b].iter().collect::<String>()),
            Buf::Bytes(v) => Value::Bytes(Rc::from(&v[a..b])),
        }
    }
    fn value(&self) -> Value {
        self.slice(0, self.len())
    }
    /// Writes `data` at `pos`, padding with NULs past the end.
    fn write(&mut self, pos: usize, data: &Value) -> Option<usize> {
        fn put<T: Copy + Default>(v: &mut Vec<T>, pos: usize, d: &[T]) {
            if v.len() < pos {
                v.resize(pos, T::default());
            }
            let end = (pos + d.len()).min(v.len());
            v.splice(pos..end, d.iter().copied());
        }
        match (self, data) {
            (Buf::Text(v), Value::Str(s)) => {
                let d: Vec<char> = s.chars().collect();
                put(v, pos, &d);
                Some(d.len())
            }
            (Buf::Bytes(v), Value::Bytes(b)) => {
                put(v, pos, b);
                Some(b.len())
            }
            _ => None,
        }
    }
    fn find_newline(&self, from: usize) -> Option<usize> {
        match self {
            Buf::Text(v) => v[from.min(v.len())..].iter().position(|c| *c == '\n'),
            Buf::Bytes(v) => v[from.min(v.len())..].iter().position(|c| *c == b'\n'),
        }
        .map(|i| from + i)
    }
}

fn load(o: &Object) -> Option<(Buf, usize)> {
    let buf = match o.get(BUF)? {
        Value::Str(s) => Buf::Text(s.chars().collect()),
        Value::Bytes(b) => Buf::Bytes(b.to_vec()),
        _ => return None,
    };
    let Value::Int(p) = o.get(POS)? else {
        return None;
    };
    Some((buf, usize::try_from(p).ok()?))
}

fn store(o: &Object, buf: &Buf, pos: usize) {
    o.set(BUF, buf.value());
    o.set(POS, Value::Int(pos as i64));
}

fn raise(exc: &str, msg: impl Into<String>) -> Abort {
    Abort::Raise {
        exc: exc.into(),
        msg: msg.into(),
    }
}

/// A write that would grow the buffer past the string limit (a seek far
/// past the end pads with NULs): the run stops as unknown.
fn too_long(pos: usize, data: &Value) -> Option<Abort> {
    let len = match data {
        Value::Str(s) => s.len(),
        Value::Bytes(b) => b.len(),
        _ => 0,
    };
    (pos.saturating_add(len) > value::MAX_STR_LEN).then(|| {
        Abort::Budget(match data {
            Value::Bytes(_) => format!(
                "bytes longer than {} are outside the subset",
                value::MAX_STR_LEN
            ),
            _ => format!(
                "strings longer than {} bytes are outside the subset",
                value::MAX_STR_LEN
            ),
        })
    })
}

/// A size argument: `None` or a negative int mean "to the end".
fn size(a: Option<&Val>) -> Option<Option<usize>> {
    match a {
        None | Some(Some(Value::None)) => Some(None),
        Some(Some(Value::Int(n))) => Some(usize::try_from(*n).ok()),
        _ => None,
    }
}

/// A method call on a buffer: `None` when the method is not modeled,
/// `Some(Ok(None))` when its arguments are not.
pub(super) fn call(
    o: &Object,
    method: &str,
    args: &[Val],
    kwargs: &[(String, Val)],
) -> Option<R<Val>> {
    const METHODS: &[&str] = &[
        "write",
        "writelines",
        "getvalue",
        "read",
        "readline",
        "readlines",
        "seek",
        "tell",
        "truncate",
        "close",
        "flush",
        "readable",
        "writable",
        "seekable",
        "isatty",
    ];
    if !METHODS.contains(&method) {
        return None;
    }
    let text = o.class == "io.StringIO";
    if method == "close" {
        o.set("closed", Value::Bool(true));
        return Some(Ok(Some(Value::None)));
    }
    if !kwargs.is_empty() || args.iter().any(Option::is_none) {
        return Some(Ok(None));
    }
    if o.get("closed") == Some(Value::Bool(true)) {
        let msg = if text {
            "I/O operation on closed file"
        } else {
            "I/O operation on closed file."
        };
        return Some(Err(raise("ValueError", msg)));
    }
    let Some((mut buf, pos)) = load(o) else {
        return Some(Ok(None));
    };
    let ok = |v: Value| Some(Ok(Some(v)));
    match (method, args) {
        ("readable" | "writable" | "seekable", []) => ok(Value::Bool(true)),
        ("isatty", []) => ok(Value::Bool(false)),
        ("flush", []) => ok(Value::None),
        ("getvalue", []) => ok(buf.value()),
        ("tell", []) => ok(Value::Int(pos as i64)),
        ("write", [Some(d)]) if too_long(pos, d).is_some() => too_long(pos, d).map(Err),
        ("write", [Some(d)]) => match buf.write(pos, d) {
            Some(n) => {
                store(o, &buf, pos + n);
                ok(Value::Int(n as i64))
            }
            None if text => Some(Err(raise(
                "TypeError",
                format!("string argument expected, got '{}'", d.type_name()),
            ))),
            None => Some(Err(raise(
                "TypeError",
                format!("a bytes-like object is required, not '{}'", d.type_name()),
            ))),
        },
        ("writelines", [Some(Value::List(items))]) => {
            let items = items.borrow().clone();
            let mut p = pos;
            for d in &items {
                if let Some(stop) = too_long(p, d) {
                    return Some(Err(stop));
                }
                match buf.write(p, d) {
                    Some(n) => p += n,
                    None => return Some(Ok(None)),
                }
            }
            store(o, &buf, p);
            ok(Value::None)
        }
        ("read", []) | ("read", [_]) => {
            let Some(n) = size(args.first()) else {
                return Some(Ok(None));
            };
            let end = n
                .map_or(buf.len(), |n| pos.saturating_add(n))
                .min(buf.len())
                .max(pos);
            let v = buf.slice(pos, end);
            store(o, &buf, end.max(pos));
            ok(v)
        }
        ("readline", [] | [_]) if let Some(most) = size(args.first()) => {
            let end = buf.find_newline(pos).map_or(buf.len(), |i| i + 1);
            let end = end
                .min(most.map_or(end, |n| pos.saturating_add(n)))
                .max(pos);
            let v = buf.slice(pos, end);
            store(o, &buf, end.max(pos));
            ok(v)
        }
        ("readlines", []) => {
            let mut lines = Vec::new();
            let mut p = pos;
            while p < buf.len() {
                let end = buf.find_newline(p).map_or(buf.len(), |i| i + 1);
                lines.push(buf.slice(p, end));
                p = end;
            }
            store(o, &buf, p.max(pos));
            ok(Value::list(lines))
        }
        ("seek", [Some(Value::Int(n))]) | ("seek", [Some(Value::Int(n)), Some(Value::Int(0))]) => {
            if *n < 0 {
                return Some(Err(raise(
                    "ValueError",
                    format!("Negative seek position {n}"),
                )));
            }
            store(o, &buf, *n as usize);
            ok(Value::Int(*n))
        }
        ("seek", [Some(Value::Int(0)), Some(Value::Int(w @ (1 | 2)))]) => {
            let p = if *w == 1 { pos } else { buf.len() };
            store(o, &buf, p);
            ok(Value::Int(p as i64))
        }
        ("truncate", []) | ("truncate", [_]) => {
            let Some(n) = size(args.first()) else {
                return Some(Ok(None));
            };
            let n = n.unwrap_or(pos);
            if let Some(Some(Value::Int(i))) = args.first()
                && *i < 0
            {
                return Some(Err(raise("ValueError", format!("Negative size value {i}"))));
            }
            if n < buf.len() {
                buf = match buf {
                    Buf::Text(mut v) => {
                        v.truncate(n);
                        Buf::Text(v)
                    }
                    Buf::Bytes(mut v) => {
                        v.truncate(n);
                        Buf::Bytes(v)
                    }
                };
            }
            store(o, &buf, pos);
            ok(Value::Int(n as i64))
        }
        _ => Some(Ok(None)),
    }
}
