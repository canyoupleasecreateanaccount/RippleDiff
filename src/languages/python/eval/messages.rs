//! The texts of exceptions CPython raises itself.
//!
//! `except Exception as e: return str(e)` shows such a text, so it must be
//! the one of CPython. The operations of the evaluator give a text with
//! every error they raise, for the report; only the ones listed here were
//! compared with CPython 3.13 (`tests/batteries/error_texts.py`,
//! `argument_kinds.py`), and only those
//! are known to the analyzed code. The text of any other is unknown.

use super::{Abort, Interp};

/// Texts by exception, `*` for any part. The arguments of the exception are
/// the text alone.
const TEXTS: &[(&str, &[&str])] = &[
    (
        "ZeroDivisionError",
        &[
            "division by zero",
            "float division by zero",
            "integer modulo by zero",
            "float modulo by zero",
            "float modulo",
            "float floor division by zero",
            "integer division or modulo by zero",
            "0.0 cannot be raised to a negative power",
        ],
    ),
    // The end of an iterator.
    ("StopIteration", &[""]),
    (
        "IndexError",
        &[
            "list index out of range",
            "list assignment index out of range",
            "tuple index out of range",
            "string index out of range",
            "bytearray index out of range",
            "deque index out of range",
            "pop from an empty deque",
            "deque already at its maximum size",
            "pop from empty list",
            "index out of range",
            "pop from empty bytearray",
            "pop index out of range",
            "range object index out of range",
            "Replacement index * out of range for positional args tuple",
        ],
    ),
    (
        "RuntimeError",
        &[
            "generator raised StopIteration",
            "Lock is not acquired.",
            "Set changed size during iteration",
            "deque mutated during iteration",
            "OrderedDict mutated during iteration",
            "dictionary changed size during iteration",
        ],
    ),
    (
        "OverflowError",
        &[
            "cannot convert float infinity to integer",
            "cannot convert Infinity to integer",
            "cannot convert Infinity to integer ratio",
            "int too big to convert",
            "can't convert negative int to unsigned",
            "%c arg not in range(256)",
        ],
    ),
    ("UnboundLocalError", &["cannot access local variable '*"]),
    ("NameError", &["name '*' is not defined"]),
    (
        "ValueError",
        &[
            // The validators of `attrs`.
            "'*' must be < *: *",
            "'*' must be <= *: *",
            "'*' must be >= *: *",
            "'*' must be > *: *",
            "Length of '*' must be >= *: *",
            "Length of '*' must be <= *: *",
            "No closing quotation",
            "No escaped character",
            "base is not invertible for the given modulus",
            "pow() 3rd argument cannot be 0",
            "invalid literal for int() with base *",
            "could not convert string to float: *",
            "cannot convert float NaN to integer",
            "incomplete format",
            "unsupported format character '*' (0x*) at index *",
            "I/O operation on closed file",
            "I/O operation on closed file.",
            "Negative seek position *",
            "Negative size value *",
            "BoundedSemaphore released too many times",
            "* is not in list",
            "list.remove(x): x not in list",
            "tuple.index(x): x not in tuple",
            "substring not found",
            "empty separator",
            "max() iterable argument is empty",
            "min() iterable argument is empty",
            "range() arg 3 must not be zero",
            "time data '*' does not match format '*'",
            "unconverted data remains: *",
            "Invalid isoformat string: '*'",
            "year * is out of range",
            "month must be in 1..12",
            "day is out of range for month",
            "hour must be in 0..23",
            "minute must be in 0..59",
            "second must be in 0..59",
            "chr() arg not in range(0x110000)",
            "dictionary update sequence element #* has length *; 2 is required",
            "zip() argument * is longer than argument*",
            "zip() argument * is shorter than argument*",
            "int() base must be >= 2 and <= 36, or 0",
            "not enough values to unpack (expected *, got *)",
            "attempt to assign sequence of size * to extended slice of size *",
            "slice step cannot be zero",
            "too many values to unpack (expected *)",
            "value not found in bytearray",
            "length argument must be non-negative",
            "byteorder must be either 'little' or 'big'",
            "invalid hexadecimal floating-point string",
            "cannot convert NaN to integer",
            "cannot convert NaN to integer ratio",
            "cannot convert signaling NaN to float",
            "* is not a valid *",
            "lo must be non-negative",
            "cannot use UNICODE flag with a bytes pattern",
        ],
    ),
    (
        "TypeError",
        &[
            "vars() argument must have __dict__ attribute",
            "pow() 3rd argument not allowed unless all arguments are integers",
            "__defaults__ must be set to a tuple object",
            "__kwdefaults__ must be set to a dict object",
            "__code__ must be set to a code object",
            "isinstance() arg 2 must be a type, a tuple of types, or a union",
            "Can't instantiate abstract class * without an implementation for abstract method*",
            "not expecting type '<class '*",
            "conversion from * to Decimal is not supported",
            "valid values for rounding are:\n  [ROUND_CEILING, *",
            "cannot pickle 'module' object",
            "cannot pickle 'generator' object",
            "cannot pickle 'coroutine' object",
            "cannot pickle 'dict_keys' object",
            "cannot pickle 'dict_values' object",
            "cannot pickle 'dict_items' object",
            "__getnewargs__ should return a tuple, not '*'",
            "string argument expected, got '*",
            "a bytes-like object is required, not '*",
            "can only concatenate * (not \"*\") to *",
            "unsupported operand type(s) for *: '*' and '*'",
            "can't multiply sequence by non-int of type '*'",
            "bad operand type for *: '*'",
            "'*' object is not subscriptable",
            "'*' object is not iterable",
            "'*' object is not callable",
            "'*' object is not an iterator",
            "'*' object is not reversible",
            "'*' object does not support item assignment",
            "'*' object doesn't support item deletion",
            "'*' object does not support the context manager protocol",
            "'*' object does not support the asynchronous context manager protocol",
            "'*' object cannot be interpreted as an integer",
            "* wants int",
            "can't send non-None value to a just-started generator",
            "string indices must be integers, not '*'",
            "list indices must be integers or slices, not *",
            "tuple indices must be integers or slices, not *",
            "bytearray indices must be integers or slices, not *",
            "object of type '*' has no len()",
            "argument of type '*' is not iterable",
            "'in <string>' requires string as left operand, not *",
            "'*' not supported between instances of '*' and '*'",
            "int() argument must be a string, a bytes-like object or a real number, not '*'",
            "float() argument must be a string or a real number, not '*'",
            "unhashable type: '*'",
            "*() missing * required positional argument*: '*",
            "*() missing * required keyword-only argument*: '*",
            "InitVar '*' must be specified with replace()",
            "*() takes * positional argument* but * given",
            "*() got multiple values for argument '*'",
            "*() got an unexpected keyword argument '*'",
            "field * is declared with init=False, it cannot be specified with replace()",
            "sequence item *: expected str instance, * found",
            "can only join an iterable",
            "must assign iterable to extended slice",
            "slice indices must be integers or None or have an __index__ method",
            "%* format: a real number is required, not *",
            "%* format: an integer is required, not *",
            "not enough arguments for format string",
            "not all arguments converted during string formatting",
            "not all arguments converted during bytes formatting",
            "must be real number, not *",
            "float argument required, not *",
            "%b requires a bytes-like object, or an object that implements __bytes__, not '*'",
            "%c requires an integer in range(256) or a single byte",
            "startswith first arg must be str or a tuple of str, not *",
            "endswith first arg must be str or a tuple of str, not *",
            "the JSON object must be str, bytes or bytearray, not *",
            "Object of type * is not JSON serializable",
            "expected str, bytes or os.PathLike object, not *",
            "join() argument must be str, bytes, or os.PathLike object, not '*'",
            "_path_normpath: path should be string, bytes or os.PathLike, not *",
            "expected *.__fspath__() to return str or bytes, not *",
            "decoding str is not supported",
            "decoding to str: need a bytes-like object, * found",
            "expected string or bytes-like object, got '*'",
            "cannot use a string pattern on a bytes-like object",
            "cannot use a bytes pattern on a string-like object",
            "ord() expected a character, but string of length * found",
            "type * doesn't define __round__ method",
            "cannot convert dictionary update sequence element #* to a sequence",
            "issubclass() arg 1 must be a class",
            "*() takes no arguments (* given)",
            "*() takes exactly one argument (* given)",
            "* expected * argument*, got *",
            "cannot unpack non-iterable * object",
            "expected iterable of integers; got: 'str'",
            "can't concat * to bytearray",
            "replace() argument * must be str, not *",
            "replace() takes at least 2 positional arguments (* given)",
            "must be str or None, not *",
            "strip arg must be None or str",
            "lstrip arg must be None or str",
            "rstrip arg must be None or str",
            "The fill character must be a unicode character, not *",
            "The fill character must be exactly one character long",
            "removeprefix() argument must be str, not *",
            "removesuffix() argument must be str, not *",
            "encode() argument 'encoding' must be str, not *",
            "strftime() argument 1 must be str, not *",
            "strptime() argument * must be str, not *",
            "isoformat() argument 1 must be a unicode character, not *",
            "fromisoformat: argument must be str",
            "unsupported type for timedelta * component: *",
        ],
    ),
    (
        "AttributeError",
        &[
            "'*' object has no attribute '*'",
            "type object '*' has no attribute '*'",
            "__abstractmethods__",
            "module '*' has no attribute '*'",
            "'*' object has no attribute '*' and no __dict__ for setting new attributes",
            "'*' object attribute '*' is read-only",
            "property '*' of '*' object has no setter",
            "property '*' of '*' object has no deleter",
        ],
    ),
    (
        "FrozenInstanceError",
        &[
            "cannot assign to field '*'",
            "cannot delete field '*'",
            // Of `attrs`.
            "can't set attribute",
        ],
    ),
    ("FrozenAttributeError", &["can't set attribute"]),
    (
        "JSONDecodeError",
        &[
            "Expecting property name enclosed in double quotes: *",
            "Expecting value: *",
            "Expecting ',' delimiter: *",
            "Expecting ':' delimiter: *",
            "Extra data: *",
            "Illegal trailing comma before end of *",
            "Unterminated string starting at: *",
        ],
    ),
];

/// Whether `text` is `pattern` with some text for each `*`.
fn matches(pattern: &str, text: &str) -> bool {
    let mut parts = pattern.split('*');
    let Some(mut rest) = parts.next().and_then(|first| text.strip_prefix(first)) else {
        return false;
    };
    let mut parts = parts.peekable();
    if parts.peek().is_none() {
        return rest.is_empty();
    }
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            return rest.ends_with(part);
        }
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    true
}

/// Whether the text of an error the evaluator raised is the one of CPython.
pub(super) fn trusted(exc: &str, msg: &str) -> bool {
    TEXTS
        .iter()
        .any(|(e, texts)| *e == exc && texts.iter().any(|t| matches(t, msg)))
        || crate::languages::python::bytes::trusted_message(exc, msg)
}

/// `'a'`, `'a' and 'b'`, `'a', 'b', and 'c'`.
fn listed(names: &[String]) -> String {
    let quoted: Vec<String> = names.iter().map(|n| format!("'{n}'")).collect();
    match quoted.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [a, b] => format!("{a} and {b}"),
        [most @ .., last] => format!("{}, and {last}", most.join(", ")),
    }
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

impl Interp<'_> {
    /// How an error about the arguments names a function: by its qualified
    /// name (`Point.move()`). A function made in another one may be known by
    /// the name of what it wraps: that name is written so that the text is
    /// not taken for the one of CPython.
    pub(super) fn called_name(&self, symbol: &str) -> String {
        let plain = symbol.split('#').next().unwrap_or(symbol);
        match self.qualname(symbol) {
            Some(q) if !q.contains('<') && !q.contains('#') => format!("{q}()"),
            _ => format!("{}(...)", plain.rsplit('.').next().unwrap_or(plain)),
        }
    }
}

/// More positional arguments than parameters. `defaults` of the
/// `parameters` have a default; `keywords` keyword-only parameters were
/// given.
pub(super) fn too_many(
    name: &str,
    parameters: usize,
    defaults: usize,
    given: usize,
    keywords: usize,
) -> Abort {
    let (takes, s) = if defaults > 0 {
        (
            format!("from {} to {parameters}", parameters - defaults),
            "s",
        )
    } else {
        (parameters.to_string(), plural(parameters))
    };
    let beside = match keywords {
        0 => String::new(),
        n => format!(
            " positional argument{} (and {n} keyword-only argument{})",
            plural(given),
            plural(n)
        ),
    };
    let were = if given == 1 && keywords == 0 {
        "was"
    } else {
        "were"
    };
    Abort::Raise {
        exc: "TypeError".into(),
        msg: format!(
            "{name} takes {takes} positional argument{s} but {given}{beside} {were} given"
        ),
    }
}

/// A method of a list, dict or set given a wrong number of arguments: those
/// that take a fixed number are named with their type, the others are not.
pub(super) fn builtin_arity(
    class: &str,
    method: &str,
    least: usize,
    most: usize,
    given: usize,
) -> Abort {
    let msg = match (least, most) {
        (0, 0) => format!("{class}.{method}() takes no arguments ({given} given)"),
        (1, 1) => format!("{class}.{method}() takes exactly one argument ({given} given)"),
        _ => {
            let (bound, n) = match (least == most, given < least) {
                (true, _) => ("", least),
                (_, true) => ("at least ", least),
                _ => ("at most ", most),
            };
            format!(
                "{method} expected {bound}{n} argument{}, got {given}",
                plural(n)
            )
        }
    };
    Abort::Raise {
        exc: "TypeError".into(),
        msg,
    }
}

/// Whether CPython may add `Did you mean 'max_size'?` for the name of a
/// parameter: the names are close to each other.
pub(super) fn may_be_meant(given: &str, parameter: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (
        given.to_lowercase().chars().take(40).collect(),
        parameter.to_lowercase().chars().take(40).collect(),
    );
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut left_above = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = (left_above + usize::from(x != y))
                .min(above + 1)
                .min(row[j] + 1);
            left_above = above;
        }
    }
    row[b.len()] * 6 <= a.len() + b.len() + 3
}

/// Parameters of a kind (`positional`, `keyword-only`) without a value.
pub(super) fn missing(name: &str, kind: &str, names: &[String]) -> Abort {
    Abort::Raise {
        exc: "TypeError".into(),
        msg: format!(
            "{name} missing {} required {kind} argument{}: {}",
            names.len(),
            plural(names.len()),
            listed(names)
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::{matches, may_be_meant, trusted};

    #[test]
    fn a_star_is_any_part_of_a_text() {
        assert!(matches("a * b *", "a x b y"));
        assert!(matches("a * b", "a x b b"));
        assert!(!matches("a * b", "a x c"));
        assert!(!matches("ab", "abc"));
        assert!(trusted("TypeError", "'int' object is not iterable"));
        assert!(!trusted(
            "TypeError",
            "go(...) takes 1 positional argument but 2 were given"
        ));
        assert!(may_be_meant("alph", "alpha") && may_be_meant("k", "kw"));
        assert!(!may_be_meant("al", "alpha") && !may_be_meant("zz", "kw"));
        assert!(!trusted("ValueError", "'int' object is not iterable"));
    }
}
