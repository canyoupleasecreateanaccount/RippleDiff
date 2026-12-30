//! `bytes` values: repr, `str.encode`, `bytes.decode` and the common
//! methods, following CPython's results and error messages.
//!
//! Codecs: UTF-8, ASCII and Latin-1 with the `strict`, `ignore`,
//! `replace`, `backslashreplace` (and, for encoding, `xmlcharrefreplace`)
//! error handlers; anything else is UNKNOWN.

use std::rc::Rc;

use super::value::{Flow, MAX_STR_LEN, Value, as_index, raise, unknown};

/// Bytes Python treats as whitespace (`bytes.split()`, `strip()`).
fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

pub fn value(b: &[u8]) -> Value {
    Value::Bytes(Rc::from(b))
}

/// One character for each byte.
pub fn latin(b: &[u8]) -> String {
    b.iter().map(|b| char::from(*b)).collect()
}

/// The bytes of such a text.
pub fn of_latin(text: impl IntoIterator<Item = char>) -> Value {
    Value::Bytes(text.into_iter().map(|c| c as u8).collect())
}

fn ok(b: &[u8]) -> Flow {
    if b.len() > MAX_STR_LEN {
        return too_long();
    }
    Flow::Value(value(b))
}

fn too_long() -> Flow {
    unknown(format!(
        "bytes longer than {MAX_STR_LEN} are outside the subset"
    ))
}

/// CPython's `repr(b)`.
pub fn repr(b: &[u8]) -> String {
    let quote = if b.contains(&b'\'') && !b.contains(&b'"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(b.len() + 3);
    out.push('b');
    out.push(quote);
    for &c in b {
        match c {
            b'\\' => out.push_str("\\\\"),
            b'\t' => out.push_str("\\t"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            c if c as char == quote => {
                out.push('\\');
                out.push(quote);
            }
            c if !(0x20..0x7f).contains(&c) => out.push_str(&format!("\\x{c:02x}")),
            c => out.push(c as char),
        }
    }
    out.push(quote);
    out
}

#[derive(Clone, Copy, PartialEq)]
enum Codec {
    Utf8,
    /// UTF-8 with a mark before the text.
    Utf8Sig,
    Ascii,
    Latin1,
}

/// The mark of [`Codec::Utf8Sig`].
const MARK: &[u8] = b"\xef\xbb\xbf";

impl Codec {
    fn name(self) -> &'static str {
        match self {
            Codec::Utf8 | Codec::Utf8Sig => "utf-8",
            Codec::Ascii => "ascii",
            Codec::Latin1 => "latin-1",
        }
    }

    fn limit(self) -> u32 {
        match self {
            Codec::Utf8 | Codec::Utf8Sig => 0x11_0000,
            Codec::Ascii => 0x80,
            Codec::Latin1 => 0x100,
        }
    }
}

fn codec(method: &str, v: Option<&Value>) -> Result<Codec, Flow> {
    let name = match v {
        None => return Ok(Codec::Utf8),
        Some(Value::Str(s)) => s.to_ascii_lowercase().replace(['_', ' '], "-"),
        Some(other) => {
            return Err(raise(
                "TypeError",
                &format!(
                    "{method}() argument 'encoding' must be str, not {}",
                    super::value::argument_type(other)
                ),
            ));
        }
    };
    match name.as_str() {
        "utf-8" | "utf8" | "u8" | "utf" | "cp65001" => Ok(Codec::Utf8),
        "utf-8-sig" => Ok(Codec::Utf8Sig),
        "ascii" | "us-ascii" | "646" => Ok(Codec::Ascii),
        "latin-1" | "latin1" | "latin" | "l1" | "iso-8859-1" | "iso8859-1" | "8859" | "cp819"
        | "iso-ir-100" => Ok(Codec::Latin1),
        _ if !may_be_codec(&name) => {
            let given = match v {
                Some(Value::Str(s)) => s.to_string(),
                _ => name,
            };
            Err(raise("LookupError", &format!("unknown encoding: {given}")))
        }
        _ => Err(unknown(format!("the codec '{name}' is outside the subset"))),
    }
}

/// Whether CPython has a codec of this name, as far as its beginning tells.
fn may_be_codec(name: &str) -> bool {
    const BEGIN: &[&str] = &[
        "ansi", "arabic", "asc", "asmo", "base", "big", "bz", "charmap", "chinese", "cp", "cs",
        "cyrillic", "dbcs", "ebcdic", "ecma", "elot", "euc", "gb", "greek", "hebrew", "hex", "hk",
        "hp", "hz", "ibm", "idna", "iso", "jis", "johab", "koi", "korean", "ks", "kz", "l", "mac",
        "mbcs", "ms", "oem", "palmos", "pc", "pt", "puny", "quo", "r8", "raw", "rk", "roman",
        "rot", "ruscii", "s-jis", "shift", "sjis", "strk", "sun", "thai", "tis", "u", "win", "zip",
        "zlib",
    ];
    let digits = name.len() > 2 && name.bytes().all(|b| b.is_ascii_digit());
    digits || BEGIN.iter().any(|b| name.starts_with(b))
}

fn handler(v: Option<&Value>) -> Result<String, Flow> {
    match v {
        None => Ok("strict".into()),
        Some(Value::Str(s)) => Ok(s.to_string()),
        Some(_) => Err(unknown("a non-str errors argument is outside the subset")),
    }
}

/// Positional and keyword arguments by name; `None` for missing ones.
fn params<'a>(
    names: &[&str],
    args: &'a [Value],
    kwargs: &'a [(String, Value)],
) -> Result<Vec<Option<&'a Value>>, Flow> {
    if args.len() > names.len() {
        return Err(unknown("too many arguments to a bytes method"));
    }
    let mut out: Vec<Option<&Value>> = args.iter().map(Some).collect();
    out.resize(names.len(), None);
    for (k, v) in kwargs {
        match names.iter().position(|n| n == k) {
            Some(i) if out[i].is_none() => out[i] = Some(v),
            _ => {
                return Err(raise(
                    "TypeError",
                    &format!("got an unexpected or repeated keyword argument '{k}'"),
                ));
            }
        }
    }
    Ok(out)
}

fn escape_char(c: char) -> String {
    let n = c as u32;
    if n <= 0xff {
        format!("\\x{n:02x}")
    } else if n <= 0xffff {
        format!("\\u{n:04x}")
    } else {
        format!("\\U{n:08x}")
    }
}

/// `s.encode(encoding="utf-8", errors="strict")`.
pub fn encode(s: &str, args: &[Value], kwargs: &[(String, Value)]) -> Flow {
    let p = match params(&["encoding", "errors"], args, kwargs) {
        Ok(p) => p,
        Err(e) => return e,
    };
    let (codec, errors) = match (codec("encode", p[0]), handler(p[1])) {
        (Ok(c), Ok(e)) => (c, e),
        (Err(e), _) | (_, Err(e)) => return e,
    };
    match codec {
        Codec::Utf8 => return ok(s.as_bytes()),
        Codec::Utf8Sig => return ok(&[MARK, s.as_bytes()].concat()),
        Codec::Ascii | Codec::Latin1 => {}
    }
    let chars: Vec<char> = s.chars().collect();
    let limit = codec.limit();
    let mut out = Vec::with_capacity(chars.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if (c as u32) < limit {
            out.push(c as u32 as u8);
            i += 1;
            continue;
        }
        match errors.as_str() {
            "strict" => {
                let end = (i..chars.len())
                    .find(|&j| (chars[j] as u32) < limit)
                    .unwrap_or(chars.len());
                let args = vec![
                    Value::str(codec.name()),
                    Value::str(s),
                    Value::Int(i as i64),
                    Value::Int(end as i64),
                    Value::str(&format!("ordinal not in range({limit})")),
                ];
                return unicode_error("UnicodeEncodeError", args);
            }
            "ignore" => {}
            "replace" => out.push(b'?'),
            "backslashreplace" => out.extend(escape_char(c).bytes()),
            "xmlcharrefreplace" => out.extend(format!("&#{};", c as u32).bytes()),
            other => {
                return unknown(format!("the error handler '{other}' is outside the subset"));
            }
        }
        i += 1;
    }
    ok(&out)
}

fn decode_error(codec: Codec, b: &[u8], start: usize, end: usize, reason: &str) -> Flow {
    let args = vec![
        Value::str(codec.name()),
        value(b),
        Value::Int(start as i64),
        Value::Int(end as i64),
        Value::str(reason),
    ];
    unicode_error("UnicodeDecodeError", args)
}

thread_local! {
    /// The exception object of the last Unicode error raised here, for a
    /// handler that binds it (`except UnicodeDecodeError as e`).
    static LAST_ERROR: std::cell::RefCell<Option<Value>> = const { std::cell::RefCell::new(None) };
}

fn unicode_error(exc: &str, args: Vec<Value>) -> Flow {
    let obj = super::value::exception_with_args(exc, args.clone());
    match unicode_error_str(exc, &args) {
        Some(msg) => {
            LAST_ERROR.with(|e| *e.borrow_mut() = Some(obj));
            raise(exc, &msg)
        }
        None => unknown("a Unicode error outside the subset"),
    }
}

/// The exception object behind the last `UnicodeEncodeError` or
/// `UnicodeDecodeError` raised with this message.
pub fn take_error(exc: &str, msg: &str) -> Option<Value> {
    let obj = LAST_ERROR.with(|e| e.borrow().clone())?;
    let Value::Object(o) = &obj else { return None };
    let Some(Value::Tuple(args)) = o.get("args") else {
        return None;
    };
    (o.class_name() == exc && unicode_error_str(exc, &args).as_deref() == Some(msg)).then_some(obj)
}

/// `str(e)` of a `UnicodeEncodeError`/`UnicodeDecodeError` with the five
/// constructor arguments.
pub fn unicode_error_str(exc: &str, args: &[Value]) -> Option<String> {
    let [
        Value::Str(enc),
        obj,
        Value::Int(start),
        Value::Int(end),
        Value::Str(reason),
    ] = args
    else {
        return None;
    };
    let (start, end) = (usize::try_from(*start).ok()?, usize::try_from(*end).ok()?);
    match (exc, obj) {
        ("UnicodeEncodeError", Value::Str(s)) => {
            let chars: Vec<char> = s.chars().collect();
            if start >= chars.len() || end > chars.len() || end <= start {
                return None;
            }
            let what = if end == start + 1 {
                format!(
                    "character '{}' in position {start}",
                    escape_char(chars[start])
                )
            } else {
                format!("characters in position {start}-{}", end - 1)
            };
            Some(format!("'{enc}' codec can't encode {what}: {reason}"))
        }
        ("UnicodeDecodeError", Value::Bytes(b)) => {
            if start >= b.len() || end > b.len() || end <= start {
                return None;
            }
            let what = if end == start + 1 {
                format!("byte 0x{:02x} in position {start}", b[start])
            } else {
                format!("bytes in position {start}-{}", end - 1)
            };
            Some(format!("'{enc}' codec can't decode {what}: {reason}"))
        }
        _ => None,
    }
}

/// `b.decode(encoding="utf-8", errors="strict")`.
pub fn decode(b: &[u8], args: &[Value], kwargs: &[(String, Value)]) -> Flow {
    let p = match params(&["encoding", "errors"], args, kwargs) {
        Ok(p) => p,
        Err(e) => return e,
    };
    let (codec, errors) = match (codec("decode", p[0]), handler(p[1])) {
        (Ok(c), Ok(e)) => (c, e),
        (Err(e), _) | (_, Err(e)) => return e,
    };
    if !matches!(
        errors.as_str(),
        "strict" | "ignore" | "replace" | "backslashreplace"
    ) {
        return unknown(format!(
            "the error handler '{errors}' is outside the subset"
        ));
    }
    let (codec, b) = match codec {
        Codec::Utf8Sig => (Codec::Utf8, b.strip_prefix(MARK).unwrap_or(b)),
        codec => (codec, b),
    };
    let bad = |out: &mut String, bytes: &[u8]| match errors.as_str() {
        "replace" => out.push('\u{fffd}'),
        "backslashreplace" => {
            for c in bytes {
                out.push_str(&format!("\\x{c:02x}"));
            }
        }
        _ => {}
    };
    let mut out = String::with_capacity(b.len());
    match codec {
        Codec::Latin1 => out.extend(b.iter().map(|&c| c as char)),
        Codec::Ascii => {
            for (i, &c) in b.iter().enumerate() {
                if c < 0x80 {
                    out.push(c as char);
                } else if errors == "strict" {
                    return decode_error(codec, b, i, i + 1, "ordinal not in range(128)");
                } else {
                    bad(&mut out, &[c]);
                }
            }
        }
        Codec::Utf8 | Codec::Utf8Sig => {
            if errors == "strict" {
                return match std::str::from_utf8(b) {
                    Ok(s) => Flow::Value(Value::str(s)),
                    Err(e) => {
                        let start = e.valid_up_to();
                        match e.error_len() {
                            None => {
                                decode_error(codec, b, start, b.len(), "unexpected end of data")
                            }
                            Some(n) => {
                                let reason = match b[start] {
                                    0x80..=0xc1 | 0xf5..=0xff => "invalid start byte",
                                    _ => "invalid continuation byte",
                                };
                                decode_error(codec, b, start, start + n, reason)
                            }
                        }
                    }
                };
            }
            for chunk in b.utf8_chunks() {
                out.push_str(chunk.valid());
                if !chunk.invalid().is_empty() {
                    bad(&mut out, chunk.invalid());
                }
            }
        }
    }
    Flow::Value(Value::str(&out))
}

/// `bytes.fromhex(s)`.
pub fn fromhex(s: &str) -> Flow {
    let chars: Vec<char> = s.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let hi = chars[i].to_digit(16).filter(|_| chars[i].is_ascii());
        let lo = chars
            .get(i + 1)
            .and_then(|c| c.to_digit(16).filter(|_| c.is_ascii()));
        match (hi, lo) {
            (Some(h), Some(l)) => out.push((h * 16 + l) as u8),
            (Some(_), None) => {
                let at = i + 1;
                return raise(
                    "ValueError",
                    &format!("non-hexadecimal number found in fromhex() arg at position {at}"),
                );
            }
            (None, _) => {
                return raise(
                    "ValueError",
                    &format!("non-hexadecimal number found in fromhex() arg at position {i}"),
                );
            }
        }
        i += 2;
    }
    ok(&out)
}

/// `bytes(x)` and `bytes(s, encoding[, errors])`.
pub fn construct(args: &[Value], kwargs: &[(String, Value)]) -> Flow {
    match (args, kwargs) {
        ([], []) => ok(b""),
        ([Value::Str(_)], []) => raise("TypeError", "string argument without an encoding"),
        ([Value::Str(s), rest @ ..], kw) => encode(s, rest, kw),
        ([Value::Bytes(b)], []) => Flow::Value(Value::Bytes(b.clone())),
        ([x], []) if let Some(b) = super::value::byte_view(x) => Flow::Value(Value::Bytes(b)),
        ([Value::Int(n)], []) if *n < 0 => raise("ValueError", "negative count"),
        ([Value::Int(n)], []) if *n as usize > MAX_STR_LEN => too_long(),
        ([Value::Int(n)], []) => ok(&vec![0; *n as usize]),
        ([Value::Bool(b)], []) => ok(&vec![0; *b as usize]),
        ([x], []) if matches!(x, Value::Float(_) | Value::None) => raise(
            "TypeError",
            &format!("cannot convert '{}' object to bytes", x.type_name()),
        ),
        ([x], []) => match super::value::iterate(x) {
            Ok(items) => from_ints(&items),
            Err(e) => e,
        },
        _ => unknown("these bytes() arguments are outside the subset"),
    }
}

fn from_ints(items: &[Value]) -> Flow {
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        match as_index(item) {
            Value::Int(n) if (0..256).contains(n) => out.push(*n as u8),
            Value::Bool(b) => out.push(*b as u8),
            Value::Int(_) | Value::BigInt(_) => {
                return raise("ValueError", "bytes must be in range(0, 256)");
            }
            other => {
                return raise(
                    "TypeError",
                    &format!(
                        "'{}' object cannot be interpreted as an integer",
                        other.type_name()
                    ),
                );
            }
        }
    }
    ok(&out)
}

/// A bytes-like argument (`bytes`), or the CPython TypeError.
fn need(v: &Value) -> Result<&[u8], Flow> {
    match v {
        Value::Bytes(b) => Ok(b),
        other => Err(raise(
            "TypeError",
            &format!(
                "a bytes-like object is required, not '{}'",
                other.type_name()
            ),
        )),
    }
}

/// A `find`/`count`/`in` needle: bytes or an int in range(256).
fn needle(v: &Value) -> Result<Vec<u8>, Flow> {
    match v {
        Value::Int(n) if (0..256).contains(n) => Ok(vec![*n as u8]),
        Value::Int(_) => Err(raise("ValueError", "byte must be in range(0, 256)")),
        Value::Bool(b) => Ok(vec![*b as u8]),
        Value::Bytes(b) => Ok(b.to_vec()),
        other => Err(raise(
            "TypeError",
            &format!(
                "argument should be integer or bytes-like object, not '{}'",
                other.type_name()
            ),
        )),
    }
}

fn find_at(h: &[u8], n: &[u8], from: usize) -> Option<usize> {
    if n.is_empty() {
        return (from <= h.len()).then_some(from);
    }
    (from..h.len().saturating_sub(n.len() - 1)).find(|&i| h[i..].starts_with(n))
}

fn rfind(h: &[u8], n: &[u8]) -> Option<usize> {
    if n.len() > h.len() {
        return None;
    }
    (0..=h.len() - n.len())
        .rev()
        .find(|&i| h[i..].starts_with(n))
}

fn count(h: &[u8], n: &[u8]) -> usize {
    if n.is_empty() {
        return h.len() + 1;
    }
    let (mut i, mut c) = (0, 0);
    while let Some(j) = find_at(h, n, i) {
        c += 1;
        i = j + n.len();
    }
    c
}

/// `needle in haystack` for bytes.
pub fn contains(x: &Value, h: &[u8]) -> Flow {
    match x {
        Value::Str(_) => raise("TypeError", "a bytes-like object is required, not 'str'"),
        other => match needle(other) {
            Ok(n) => Flow::Value(Value::Bool(find_at(h, &n, 0).is_some())),
            Err(e) => e,
        },
    }
}

fn split_space(b: &[u8], max: i64, right: bool) -> Vec<Value> {
    // CPython's algorithm: words separated by whitespace runs; once
    // `max` splits are made the rest is kept as is (minus leading space).
    let mut out = Vec::new();
    let mut left = if max < 0 { usize::MAX } else { max as usize };
    if right {
        let mut j = b.len();
        loop {
            while j > 0 && is_space(b[j - 1]) {
                j -= 1;
            }
            if j == 0 {
                break;
            }
            if left == 0 {
                out.push(value(&b[..j]));
                break;
            }
            let mut i = j;
            while i > 0 && !is_space(b[i - 1]) {
                i -= 1;
            }
            out.push(value(&b[i..j]));
            left -= 1;
            j = i;
        }
        out.reverse();
    } else {
        let mut i = 0;
        loop {
            while i < b.len() && is_space(b[i]) {
                i += 1;
            }
            if i == b.len() {
                break;
            }
            if left == 0 {
                out.push(value(&b[i..]));
                break;
            }
            let mut j = i;
            while j < b.len() && !is_space(b[j]) {
                j += 1;
            }
            out.push(value(&b[i..j]));
            left -= 1;
            i = j;
        }
    }
    out
}

fn split_sep(b: &[u8], sep: &[u8], max: i64, right: bool) -> Vec<Value> {
    let mut cuts = Vec::new();
    if right {
        let mut end = b.len();
        while max < 0 || (cuts.len() as i64) < max {
            match rfind(&b[..end], sep) {
                Some(i) => {
                    cuts.push(i);
                    end = i;
                }
                None => break,
            }
        }
        cuts.reverse();
    } else {
        let mut from = 0;
        while max < 0 || (cuts.len() as i64) < max {
            match find_at(b, sep, from) {
                Some(i) => {
                    cuts.push(i);
                    from = i + sep.len();
                }
                None => break,
            }
        }
    }
    let mut out = Vec::new();
    let mut start = 0;
    for c in cuts {
        out.push(value(&b[start..c]));
        start = c + sep.len();
    }
    out.push(value(&b[start..]));
    out
}

fn trim<'a>(b: &'a [u8], chars: Option<&[u8]>, left: bool, right: bool) -> &'a [u8] {
    let strip = |c: &u8| match chars {
        Some(set) => set.contains(c),
        None => is_space(*c),
    };
    let mut s = 0;
    let mut e = b.len();
    if left {
        while s < e && strip(&b[s]) {
            s += 1;
        }
    }
    if right {
        while e > s && strip(&b[e - 1]) {
            e -= 1;
        }
    }
    &b[s..e]
}

fn int_arg(v: Option<&Value>, default: i64) -> Result<i64, Flow> {
    match v.map(as_index) {
        None => Ok(default),
        Some(Value::Int(n)) => Ok(*n),
        Some(Value::Bool(b)) => Ok(*b as i64),
        Some(other) => Err(raise(
            "TypeError",
            &format!(
                "'{}' object cannot be interpreted as an integer",
                other.type_name()
            ),
        )),
    }
}

/// Methods of a `bytes` value; `None` for a method the subset lacks.
pub fn method(b: &[u8], name: &str, args: &[Value], kwargs: &[(String, Value)]) -> Option<Flow> {
    let r = (|| -> Result<Flow, Flow> {
        let simple = || -> Result<(), Flow> {
            if kwargs.is_empty() {
                Ok(())
            } else {
                Err(unknown(
                    "keyword arguments to this bytes method are outside the subset",
                ))
            }
        };
        Ok(match (name, args) {
            ("decode", _) => decode(b, args, kwargs),
            ("hex", []) => {
                simple()?;
                Flow::Value(Value::str(
                    &b.iter().map(|c| format!("{c:02x}")).collect::<String>(),
                ))
            }
            ("lower", []) => ok(&b.to_ascii_lowercase()),
            ("upper", []) => ok(&b.to_ascii_uppercase()),
            ("swapcase", []) => ok(&b
                .iter()
                .map(|c| match c {
                    b'a'..=b'z' => c.to_ascii_uppercase(),
                    b'A'..=b'Z' => c.to_ascii_lowercase(),
                    _ => *c,
                })
                .collect::<Vec<u8>>()),
            ("isdigit", []) => bool_of(b, |c| c.is_ascii_digit()),
            ("isalpha", []) => bool_of(b, |c| c.is_ascii_alphabetic()),
            ("isalnum", []) => bool_of(b, |c| c.is_ascii_alphanumeric()),
            ("isspace", []) => bool_of(b, |c| is_space(*c)),
            ("isascii", []) => Flow::Value(Value::Bool(b.is_ascii())),
            ("islower", []) => Flow::Value(Value::Bool(
                b.iter().any(|c| c.is_ascii_lowercase())
                    && !b.iter().any(|c| c.is_ascii_uppercase()),
            )),
            ("isupper", []) => Flow::Value(Value::Bool(
                b.iter().any(|c| c.is_ascii_uppercase())
                    && !b.iter().any(|c| c.is_ascii_lowercase()),
            )),
            ("startswith" | "endswith", [prefix]) => {
                simple()?;
                let cands: Vec<Value> = match prefix {
                    Value::Bytes(_) => vec![prefix.clone()],
                    Value::Tuple(items) => items.to_vec(),
                    other => {
                        return Err(raise(
                            "TypeError",
                            &format!(
                                "{name} first arg must be bytes or a tuple of bytes, not {}",
                                other.type_name()
                            ),
                        ));
                    }
                };
                let mut hit = false;
                for c in &cands {
                    let Value::Bytes(p) = c else {
                        return Err(raise(
                            "TypeError",
                            &format!("a bytes-like object is required, not '{}'", c.type_name()),
                        ));
                    };
                    hit |= if name == "startswith" {
                        b.starts_with(p)
                    } else {
                        b.ends_with(p)
                    };
                }
                Flow::Value(Value::Bool(hit))
            }
            ("split" | "rsplit", _) => {
                let p = params(&["sep", "maxsplit"], args, kwargs)?;
                let max = int_arg(p[1], -1)?;
                let right = name == "rsplit";
                let parts = match p[0] {
                    None | Some(Value::None) => split_space(b, max, right),
                    Some(sep) => {
                        let sep = need(sep)?;
                        if sep.is_empty() {
                            return Err(raise("ValueError", "empty separator"));
                        }
                        split_sep(b, sep, max, right)
                    }
                };
                Flow::Value(Value::list(parts))
            }
            ("strip" | "lstrip" | "rstrip", [] | [_]) => {
                simple()?;
                let chars = match args.first() {
                    None | Some(Value::None) => None,
                    Some(v) => Some(need(v)?),
                };
                ok(trim(b, chars, name != "rstrip", name != "lstrip"))
            }
            ("removeprefix", [p]) => {
                let p = need(p)?;
                ok(b.strip_prefix(p).unwrap_or(b))
            }
            ("removesuffix", [p]) => {
                let p = need(p)?;
                ok(b.strip_suffix(p).unwrap_or(b))
            }
            ("replace", [old, new] | [old, new, _]) => {
                simple()?;
                let (old, new) = (need(old)?, need(new)?);
                let limit = int_arg(args.get(2), -1)?;
                let limit = if limit < 0 {
                    usize::MAX
                } else {
                    limit as usize
                };
                let mut out = Vec::new();
                let mut done = 0;
                if old.is_empty() {
                    for &c in b {
                        if done < limit {
                            out.extend_from_slice(new);
                            done += 1;
                        }
                        out.push(c);
                        if out.len() > MAX_STR_LEN {
                            return Ok(too_long());
                        }
                    }
                    if done < limit {
                        out.extend_from_slice(new);
                    }
                } else {
                    let mut i = 0;
                    while done < limit {
                        match find_at(b, old, i) {
                            Some(j) => {
                                out.extend_from_slice(&b[i..j]);
                                out.extend_from_slice(new);
                                i = j + old.len();
                                done += 1;
                            }
                            None => break,
                        }
                        if out.len() > MAX_STR_LEN {
                            return Ok(too_long());
                        }
                    }
                    out.extend_from_slice(&b[i..]);
                }
                ok(&out)
            }
            ("find" | "index" | "rfind" | "rindex" | "count", [sub]) => {
                simple()?;
                let n = needle(sub)?;
                let found = match name {
                    "count" => return Ok(Flow::Value(Value::Int(count(b, &n) as i64))),
                    "find" | "index" => find_at(b, &n, 0),
                    _ => rfind(b, &n),
                };
                match (found, name) {
                    (Some(i), _) => Flow::Value(Value::Int(i as i64)),
                    (None, "find" | "rfind") => Flow::Value(Value::Int(-1)),
                    (None, _) => raise("ValueError", "subsection not found"),
                }
            }
            ("partition" | "rpartition", [sep]) => {
                simple()?;
                let sep = need(sep)?;
                if sep.is_empty() {
                    return Err(raise("ValueError", "empty separator"));
                }
                let at = if name == "partition" {
                    find_at(b, sep, 0)
                } else {
                    rfind(b, sep)
                };
                let parts = match (at, name) {
                    (Some(i), _) => [&b[..i], sep, &b[i + sep.len()..]],
                    (None, "partition") => [b, b"", b""],
                    (None, _) => [b"", b"", b],
                };
                Flow::Value(Value::tuple(parts.iter().map(|p| value(p)).collect()))
            }
            ("join", [items]) => {
                simple()?;
                let items = super::value::iterate(items)?;
                let mut out = Vec::new();
                for (i, item) in items.iter().enumerate() {
                    let view = super::value::byte_view(item).map(Value::Bytes);
                    let Value::Bytes(x) = view.as_ref().unwrap_or(item) else {
                        return Err(raise(
                            "TypeError",
                            &format!(
                                "sequence item {i}: expected a bytes-like object, {} found",
                                item.type_name()
                            ),
                        ));
                    };
                    if i > 0 {
                        out.extend_from_slice(b);
                    }
                    out.extend_from_slice(x);
                    if out.len() > MAX_STR_LEN {
                        return Ok(too_long());
                    }
                }
                ok(&out)
            }
            _ => return Err(Flow::Unknown(String::new())),
        })
    })();
    match r {
        Ok(f) => Some(f),
        Err(Flow::Unknown(s)) if s.is_empty() => None,
        Err(e) => Some(e),
    }
}

fn bool_of(b: &[u8], f: impl Fn(&u8) -> bool) -> Flow {
    Flow::Value(Value::Bool(!b.is_empty() && b.iter().all(f)))
}

/// `b1 + b2` and `b * n`; `None` when the operands are not bytes.
pub fn binop_add(a: &[u8], other: &Value) -> Flow {
    match other {
        Value::Bytes(x) => {
            let mut out = a.to_vec();
            out.extend_from_slice(x);
            ok(&out)
        }
        o => raise(
            "TypeError",
            &format!("can't concat {} to bytes", o.type_name()),
        ),
    }
}

/// `fmt % args` for bytes; `outside` tells the values whose content is not
/// known, which are taken to fit where they are given.
pub fn percent(fmt: &[u8], args: &Value, outside: &dyn Fn(&Value) -> bool) -> Flow {
    let unknown =
        |why: &str| Flow::Unknown(format!("bytes % formatting {why} is outside the subset"));
    let raise = |exc: &str, msg: String| Flow::Raise {
        exc: exc.into(),
        msg,
    };
    let given: Vec<Value> = match args {
        Value::Tuple(items) => items.to_vec(),
        one => vec![one.clone()],
    };
    // The same as text, where each byte is one character.
    let (mut text, mut values) = (String::new(), Vec::new());
    let mut rest = fmt.iter().copied().peekable();
    let mut wrong = None;
    while let Some(b) = rest.next() {
        text.push(char::from(b));
        if b != b'%' {
            continue;
        }
        while let Some(b) = rest.next_if(|b| b"-+ 0#123456789.hlL".contains(b)) {
            text.push(char::from(b));
        }
        let Some(conv) = rest.next() else { break };
        if b"(*".contains(&conv) {
            return unknown("with names or `*`");
        }
        let Some(v) = (conv != b'%').then(|| given.get(values.len())).flatten() else {
            text.push(char::from(conv));
            continue;
        };
        let bytes = match v {
            Value::Bytes(b) => Some(b.clone()),
            v => super::value::byte_view(v),
        };
        let (conv, v) = match (conv, v) {
            (b's' | b'b' | b'c', v) if outside(v) => ('s', Value::str("")),
            (
                b'd' | b'i' | b'u' | b'x' | b'X' | b'o' | b'e' | b'E' | b'f' | b'F' | b'g' | b'G',
                v,
            ) if outside(v) => (char::from(conv), Value::Int(0)),
            (b'r' | b'a', v) if outside(v) => ('s', Value::str("")),
            (b's' | b'b' | b'c', Value::Object(_) | Value::Enum(_) | Value::Class(_)) => {
                return unknown("of an object");
            }
            (b's' | b'b', v) => match bytes {
                Some(b) => ('s', Value::str(&latin(&b))),
                None => {
                    wrong = Some(raise(
                        "TypeError",
                        format!(
                            "%b requires a bytes-like object, or an object that implements __bytes__, not '{}'",
                            v.type_name()
                        ),
                    ));
                    break;
                }
            },
            (b'c', v) => {
                let one = match (bytes.as_deref(), v) {
                    (Some([b]), _) => Some(i64::from(*b)),
                    (_, Value::Int(n)) => Some(*n),
                    (_, Value::Bool(b)) => Some(i64::from(*b)),
                    _ => None,
                };
                match one.map(u8::try_from) {
                    Some(Ok(b)) => ('s', Value::str(&latin(&[b]))),
                    Some(Err(_)) => {
                        wrong = Some(raise("OverflowError", "%c arg not in range(256)".into()));
                        break;
                    }
                    None => {
                        wrong = Some(raise(
                            "TypeError",
                            "%c requires an integer in range(256) or a single byte".into(),
                        ));
                        break;
                    }
                }
            }
            (b'r', v) => ('a', v.clone()),
            (conv, v) => (char::from(conv), v.clone()),
        };
        text.push(conv);
        values.push(v);
    }
    // What stands before the wrong value comes first.
    if wrong.is_some() {
        text.truncate(text.rfind('%').unwrap_or(0));
    }
    let used = values.len();
    match super::value::percent_format(&text, &Value::tuple(values)) {
        Flow::Value(_) if let Some(wrong) = wrong => wrong,
        // A container could be asked for names.
        Flow::Value(_)
            if used < given.len()
                && (matches!(args, Value::Tuple(_))
                    || super::value::byte_view(args).is_some()
                    || !matches!(args, Value::Dict(_) | Value::List(_))) =>
        {
            raise(
                "TypeError",
                "not all arguments converted during bytes formatting".into(),
            )
        }
        Flow::Value(Value::Str(s)) => ok(&s.chars().map(|c| c as u8).collect::<Vec<u8>>()),
        // A byte that cannot be shown is written another way than in text.
        Flow::Raise { msg, .. }
            if msg.starts_with(super::value::UNSUPPORTED_CONVERSION)
                && msg.contains("'?'")
                && !msg.contains("(0x3f)") =>
        {
            unknown("with this conversion")
        }
        Flow::Raise { exc, msg } if msg.starts_with("must be real number, not ") => Flow::Raise {
            exc,
            msg: msg.replace("must be real number", "float argument required"),
        },
        other => other,
    }
}

pub fn repeat(a: &[u8], n: i64) -> Flow {
    let n = n.max(0) as usize;
    match a.len().checked_mul(n) {
        Some(len) if len <= MAX_STR_LEN => ok(&a.repeat(n)),
        _ => too_long(),
    }
}

/// Messages of exceptions raised by the operations here whose `args` is
/// the message alone (checked against CPython by the bytes battery).
pub fn trusted_message(exc: &str, msg: &str) -> bool {
    match exc {
        "IndexError" => msg == "index out of range",
        "ValueError" => {
            matches!(
                msg,
                "subsection not found"
                    | "empty separator"
                    | "bytes must be in range(0, 256)"
                    | "byte must be in range(0, 256)"
                    | "negative count"
            ) || msg.starts_with("non-hexadecimal number found in fromhex() arg at position ")
        }
        "TypeError" => {
            msg == "string argument without an encoding"
                || msg.starts_with("a bytes-like object is required, not '")
                || msg.starts_with("can't concat ") && msg.ends_with(" to bytes")
                || msg.starts_with("argument should be integer or bytes-like object, not '")
                || msg.starts_with("byte indices must be integers or slices, not ")
                || msg.starts_with("sequence item ")
                    && msg.contains(": expected a bytes-like object, ")
        }
        _ => false,
    }
}
