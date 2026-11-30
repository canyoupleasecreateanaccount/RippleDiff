//! Values of the simulation subset, with CPython semantics (ADR 0002).
//!
//! Anything outside the subset returns `Flow::Unknown` instead of guessing.
//! Semantics were checked against CPython in R1 (`research/r1/probes`).

use std::fmt;
use std::sync::Arc;

/// How an Enum class compares: a plain `Enum` member equals only itself;
/// `IntEnum`/`StrEnum` (and `int`/`str` mixins) behave like their value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EnumKind {
    Plain,
    Int,
    Str,
}

/// One member of an Enum class defined in the analyzed code.
#[derive(Clone, Debug, PartialEq)]
pub struct EnumMember {
    /// Canonical symbol of the class, e.g. `shop.models.Color`.
    pub class: String,
    pub name: String,
    pub kind: EnumKind,
    /// `class C(int, Enum)` / `class C(str, Enum)` rather than IntEnum/StrEnum
    /// (only `str()` differs).
    pub mixin: bool,
    /// `None` when the member value is not a literal (identity still works).
    pub value: Option<Value>,
}

impl EnumMember {
    pub fn symbol(&self) -> String {
        format!("{}.{}", self.class, self.name)
    }
    fn class_name(&self) -> &str {
        self.class.rsplit('.').next().unwrap_or(&self.class)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    None,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(Arc<str>),
    Enum(Arc<EnumMember>),
}

/// Result of evaluating one step: a value, a Python exception, or "the
/// analyzer cannot say" (unsupported construct, missing input, budget).
#[derive(Clone, Debug, PartialEq)]
pub enum Flow {
    Value(Value),
    Raise { exc: String, msg: String },
    Unknown(String),
}

pub fn raise(exc: &str, msg: &str) -> Flow {
    Flow::Raise {
        exc: exc.into(),
        msg: msg.into(),
    }
}

pub fn unknown(reason: impl Into<String>) -> Flow {
    Flow::Unknown(reason.into())
}

/// Longest string the evaluator builds (repetition and concatenation).
pub const MAX_STR_LEN: usize = 10_000;

impl Value {
    pub fn str(s: &str) -> Value {
        Value::Str(Arc::from(s))
    }

    pub fn type_name(&self) -> &str {
        match self {
            Value::None => "NoneType",
            Value::Bool(_) => "bool",
            Value::Int(_) => "int",
            Value::Float(_) => "float",
            Value::Str(_) => "str",
            Value::Enum(m) => m.class_name(),
        }
    }

    /// Type tag used in reports and scenario values.
    pub fn type_tag(&self) -> &'static str {
        match self {
            Value::None => "NoneType",
            Value::Bool(_) => "bool",
            Value::Int(_) => "int",
            Value::Float(_) => "float",
            Value::Str(_) => "str",
            Value::Enum(_) => "enum",
        }
    }

    pub fn truthy(&self) -> bool {
        match self {
            Value::None => false,
            Value::Bool(b) => *b,
            Value::Int(i) => *i != 0,
            Value::Float(f) => *f != 0.0,
            Value::Str(s) => !s.is_empty(),
            Value::Enum(m) => match (&m.kind, &m.value) {
                (EnumKind::Plain, _) | (_, None) => true,
                (_, Some(v)) => v.truthy(),
            },
        }
    }

    /// Exact equality of value *and* type, for comparing engines and oracle.
    pub fn same(&self, other: &Value) -> bool {
        match (self, other) {
            (Value::Float(a), Value::Float(b)) => {
                a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan())
            }
            (Value::Enum(a), Value::Enum(b)) => a.class == b.class && a.name == b.name,
            (a, b) => a == b,
        }
    }

    /// The value an `IntEnum`/`StrEnum` member stands for in arithmetic and
    /// comparisons; other values unchanged. `Err` when it is not known.
    fn underlying(&self) -> Result<&Value, Flow> {
        match self {
            Value::Enum(m) if m.kind != EnumKind::Plain => match &m.value {
                Some(v) => Ok(v),
                None => Err(unknown(format!("value of {} is not a literal", m.symbol()))),
            },
            v => Ok(v),
        }
    }
}

/// Python `repr` of a str.
pub fn str_repr(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(s.len() + 2);
    out.push(quote);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\x{:02x}", c as u32))
            }
            c if c.is_control() && (c as u32) <= 0xff => {
                out.push_str(&format!("\\x{:02x}", c as u32))
            }
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// Python `repr`, close enough for display (floats use the shortest
/// round-trip form, like CPython).
impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::None => write!(f, "None"),
            Value::Bool(true) => write!(f, "True"),
            Value::Bool(false) => write!(f, "False"),
            Value::Int(i) => write!(f, "{i}"),
            Value::Float(x) if x.is_nan() => write!(f, "nan"),
            Value::Float(x) if x.is_infinite() => {
                write!(f, "{}", if *x > 0.0 { "inf" } else { "-inf" })
            }
            Value::Float(x) if x.fract() == 0.0 && x.abs() < 1e16 => write!(f, "{x:.1}"),
            Value::Float(x) => write!(f, "{x:?}"),
            Value::Str(s) => write!(f, "{}", str_repr(s)),
            Value::Enum(m) => match &m.value {
                Some(v) => write!(f, "<{}.{}: {v}>", m.class_name(), m.name),
                None => write!(f, "<{}.{}>", m.class_name(), m.name),
            },
        }
    }
}

/// Python `str(v)`; `None` when it depends on something not modeled.
pub fn to_str(v: &Value) -> Option<String> {
    match v {
        Value::Str(s) => Some(s.to_string()),
        Value::Enum(m) => match m.kind {
            // Python 3.11+: IntEnum/StrEnum format as their value; plain Enum
            // and mixins as `Class.MEMBER`.
            EnumKind::Plain => Some(format!("{}.{}", m.class_name(), m.name)),
            _ if m.mixin => Some(format!("{}.{}", m.class_name(), m.name)),
            _ => m.value.as_ref().and_then(to_str),
        },
        other => Some(other.to_string()),
    }
}

/// Integer view of int and bool (bool is a subclass of int in Python).
fn as_int(v: &Value) -> Option<i64> {
    match v {
        Value::Int(i) => Some(*i),
        Value::Bool(b) => Some(*b as i64),
        _ => None,
    }
}

fn is_number(v: &Value) -> bool {
    matches!(v, Value::Int(_) | Value::Bool(_) | Value::Float(_))
}

const EXACT_F64_INT: i64 = 1 << 53;

/// Float view of a number. Ints are converted only when the conversion is
/// exact; otherwise CPython's arbitrary-precision behavior could differ.
fn as_float(v: &Value) -> Result<f64, Flow> {
    match v {
        Value::Float(f) => Ok(*f),
        _ => match as_int(v) {
            Some(i) if i.abs() <= EXACT_F64_INT => Ok(i as f64),
            Some(_) => Err(unknown("int too large for exact float conversion")),
            None => Err(raise(
                "TypeError",
                &format!("unsupported operand type: '{}'", v.type_name()),
            )),
        },
    }
}

#[derive(Clone, Copy, Debug)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    FloorDiv,
    Mod,
}

impl BinOp {
    fn symbol(self) -> &'static str {
        match self {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::FloorDiv => "//",
            BinOp::Mod => "%",
        }
    }
}

fn unsupported(op: BinOp, a: &Value, b: &Value) -> Flow {
    raise(
        "TypeError",
        &format!(
            "unsupported operand type(s) for {}: '{}' and '{}'",
            op.symbol(),
            a.type_name(),
            b.type_name()
        ),
    )
}

fn repeat(s: &str, n: i64) -> Flow {
    let n = n.max(0) as usize;
    match s.len().checked_mul(n) {
        Some(len) if len <= MAX_STR_LEN => Flow::Value(Value::str(&s.repeat(n))),
        _ => unknown(format!(
            "strings longer than {MAX_STR_LEN} bytes are outside the subset"
        )),
    }
}

pub fn binop(op: BinOp, a: &Value, b: &Value) -> Flow {
    let (ua, ub) = match (a.underlying(), b.underlying()) {
        (Ok(x), Ok(y)) => (x, y),
        (Err(e), _) | (_, Err(e)) => return e,
    };
    match (ua, ub) {
        (Value::Str(x), Value::Str(y)) => {
            return match op {
                BinOp::Add if x.len() + y.len() <= MAX_STR_LEN => {
                    Flow::Value(Value::str(&format!("{x}{y}")))
                }
                BinOp::Add => unknown(format!(
                    "strings longer than {MAX_STR_LEN} bytes are outside the subset"
                )),
                BinOp::Mod => unknown("%-formatting is outside the simulation subset"),
                _ => unsupported(op, a, b),
            };
        }
        (Value::Str(s), n) | (n, Value::Str(s))
            if matches!(op, BinOp::Mul) && as_int(n).is_some() =>
        {
            return repeat(s, as_int(n).unwrap_or(0));
        }
        (Value::Str(_), _) if matches!(op, BinOp::Add) => {
            return raise(
                "TypeError",
                &format!(
                    "can only concatenate str (not \"{}\") to str",
                    b.type_name()
                ),
            );
        }
        (Value::Str(_), _) if matches!(op, BinOp::Mod) => {
            return unknown("%-formatting is outside the simulation subset");
        }
        (x, y) if !is_number(x) || !is_number(y) => return unsupported(op, a, b),
        _ => {}
    }
    let (a, b) = (ua, ub);
    if let (Some(x), Some(y)) = (as_int(a), as_int(b)) {
        let r = match op {
            BinOp::Add => x.checked_add(y),
            BinOp::Sub => x.checked_sub(y),
            BinOp::Mul => x.checked_mul(y),
            BinOp::Div => {
                if y == 0 {
                    return raise("ZeroDivisionError", "division by zero");
                }
                return match (as_float(&Value::Int(x)), as_float(&Value::Int(y))) {
                    (Ok(fx), Ok(fy)) => Flow::Value(Value::Float(fx / fy)),
                    _ => unknown("int too large for exact true division"),
                };
            }
            BinOp::FloorDiv | BinOp::Mod => {
                if y == 0 {
                    return raise("ZeroDivisionError", "integer division or modulo by zero");
                }
                let (q, r) = (x.div_euclid(y), x.rem_euclid(y));
                // Python floors toward negative infinity; euclid differs when y < 0.
                let (q, r) = if y < 0 && r != 0 {
                    (q + 1, r + y)
                } else {
                    (q, r)
                };
                Some(if matches!(op, BinOp::FloorDiv) { q } else { r })
            }
        };
        return match r {
            Some(v) => Flow::Value(Value::Int(v)),
            None => unknown("integer overflow beyond i64 (CPython has arbitrary precision)"),
        };
    }
    let (x, y) = match (as_float(a), as_float(b)) {
        (Ok(x), Ok(y)) => (x, y),
        (Err(e), _) | (_, Err(e)) => return e,
    };
    match op {
        BinOp::Add => Flow::Value(Value::Float(x + y)),
        BinOp::Sub => Flow::Value(Value::Float(x - y)),
        BinOp::Mul => Flow::Value(Value::Float(x * y)),
        BinOp::Div if y == 0.0 => raise("ZeroDivisionError", "float division by zero"),
        BinOp::Div => Flow::Value(Value::Float(x / y)),
        BinOp::FloorDiv | BinOp::Mod => {
            unknown("float floor division and modulo are outside the subset")
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum CmpOp {
    Lt,
    LtE,
    Gt,
    GtE,
    Eq,
    NotEq,
}

fn ordered<T: PartialOrd>(op: CmpOp, x: T, y: T) -> bool {
    match op {
        CmpOp::Lt => x < y,
        CmpOp::LtE => x <= y,
        CmpOp::Gt => x > y,
        CmpOp::GtE => x >= y,
        CmpOp::Eq => x == y,
        CmpOp::NotEq => x != y,
    }
}

/// Python `==` (`None` when it cannot be decided).
pub fn equals(a: &Value, b: &Value) -> Result<bool, Flow> {
    match compare(CmpOp::Eq, a, b) {
        Flow::Value(v) => Ok(v.truthy()),
        other => Err(other),
    }
}

pub fn compare(op: CmpOp, a: &Value, b: &Value) -> Flow {
    let ordering = matches!(op, CmpOp::Lt | CmpOp::LtE | CmpOp::Gt | CmpOp::GtE);
    let result =
        |eq: bool| Flow::Value(Value::Bool(if matches!(op, CmpOp::Eq) { eq } else { !eq }));
    let not_supported = || {
        let sym = match op {
            CmpOp::Lt => "<",
            CmpOp::LtE => "<=",
            CmpOp::Gt => ">",
            _ => ">=",
        };
        raise(
            "TypeError",
            &format!(
                "'{sym}' not supported between instances of '{}' and '{}'",
                a.type_name(),
                b.type_name()
            ),
        )
    };
    // Plain Enum members: identity only, no ordering.
    match (a, b) {
        (Value::Enum(x), Value::Enum(y))
            if x.kind == EnumKind::Plain || y.kind == EnumKind::Plain =>
        {
            if ordering {
                return not_supported();
            }
            return result(x.class == y.class && x.name == y.name);
        }
        (Value::Enum(x), _) | (_, Value::Enum(x)) if x.kind == EnumKind::Plain => {
            if ordering {
                return not_supported();
            }
            return result(false);
        }
        _ => {}
    }
    let (a, b) = match (a.underlying(), b.underlying()) {
        (Ok(x), Ok(y)) => (x, y),
        (Err(e), _) | (_, Err(e)) => return e,
    };
    match (a, b) {
        (Value::None, Value::None) if !ordering => return result(true),
        (Value::Str(x), Value::Str(y)) => return Flow::Value(Value::Bool(ordered(op, x, y))),
        (x, y) if !is_number(x) || !is_number(y) => {
            return if ordering {
                not_supported()
            } else {
                result(false)
            };
        }
        _ => {}
    }
    let r = if let (Some(x), Some(y)) = (as_int(a), as_int(b)) {
        ordered(op, x, y)
    } else {
        let (x, y) = match (as_float(a), as_float(b)) {
            (Ok(x), Ok(y)) => (x, y),
            (Err(e), _) | (_, Err(e)) => return e,
        };
        ordered(op, x, y)
    };
    Flow::Value(Value::Bool(r))
}

/// Python `a is b` where it does not depend on object caching: `None`,
/// `bool` and Enum members are singletons; values of different types are
/// never identical. Two equal ints, floats or strs may or may not be.
pub fn identical(a: &Value, b: &Value) -> Flow {
    match (a, b) {
        (Value::None, Value::None) => Flow::Value(Value::Bool(true)),
        (Value::Bool(x), Value::Bool(y)) => Flow::Value(Value::Bool(x == y)),
        (Value::Enum(x), Value::Enum(y)) => {
            Flow::Value(Value::Bool(x.class == y.class && x.name == y.name))
        }
        (Value::None | Value::Bool(_) | Value::Enum(_), _)
        | (_, Value::None | Value::Bool(_) | Value::Enum(_)) => Flow::Value(Value::Bool(false)),
        (x, y) if std::mem::discriminant(x) != std::mem::discriminant(y) => {
            Flow::Value(Value::Bool(false))
        }
        _ => unknown("identity of equal int, float or str objects depends on the interpreter"),
    }
}

/// Python `needle in haystack` for a str haystack.
pub fn contains_str(needle: &Value, haystack: &str) -> Flow {
    match needle.underlying() {
        Ok(Value::Str(n)) => Flow::Value(Value::Bool(haystack.contains(&**n))),
        Ok(other) => raise(
            "TypeError",
            &format!(
                "'in <string>' requires string as left operand, not {}",
                other.type_name()
            ),
        ),
        Err(e) => e,
    }
}

/// The str inside a str value or `StrEnum` member.
pub fn as_str(v: &Value) -> Option<&str> {
    match v.underlying() {
        Ok(Value::Str(s)) => Some(s),
        _ => None,
    }
}

pub fn negate(v: &Value) -> Flow {
    let v = match v.underlying() {
        Ok(v) => v,
        Err(e) => return e,
    };
    match v {
        Value::Float(f) => Flow::Value(Value::Float(-f)),
        Value::Int(_) | Value::Bool(_) => match as_int(v).and_then(i64::checked_neg) {
            Some(i) => Flow::Value(Value::Int(i)),
            None => unknown("integer overflow beyond i64"),
        },
        other => raise(
            "TypeError",
            &format!("bad operand type for unary -: '{}'", other.type_name()),
        ),
    }
}

/// `min`/`max` over two or more positional values: CPython keeps the first
/// extreme element on ties.
pub fn min_max(is_min: bool, items: &[Value]) -> Flow {
    if items.len() < 2 {
        return unknown("min/max over an iterable is outside the subset");
    }
    let mut best = &items[0];
    for item in &items[1..] {
        let better = compare(if is_min { CmpOp::Lt } else { CmpOp::Gt }, item, best);
        match better {
            Flow::Value(Value::Bool(true)) => best = item,
            Flow::Value(_) => {}
            other => return other,
        }
    }
    Flow::Value(best.clone())
}

/// ASCII-only str methods with exact CPython results.
pub fn str_method(s: &str, method: &str, args: &[Value]) -> Flow {
    let ascii = s.is_ascii();
    match (method, args) {
        ("lower", []) if ascii => Flow::Value(Value::str(&s.to_ascii_lowercase())),
        ("upper", []) if ascii => Flow::Value(Value::str(&s.to_ascii_uppercase())),
        ("strip", []) if ascii => Flow::Value(Value::str(s.trim_matches(is_py_ascii_space))),
        ("lstrip", []) if ascii => Flow::Value(Value::str(s.trim_start_matches(is_py_ascii_space))),
        ("rstrip", []) if ascii => Flow::Value(Value::str(s.trim_end_matches(is_py_ascii_space))),
        ("startswith", [p]) => match as_str(p) {
            Some(p) => Flow::Value(Value::Bool(s.starts_with(p))),
            None => unknown("startswith with a non-str argument is outside the subset"),
        },
        ("endswith", [p]) => match as_str(p) {
            Some(p) => Flow::Value(Value::Bool(s.ends_with(p))),
            None => unknown("endswith with a non-str argument is outside the subset"),
        },
        _ => unknown(format!(
            "str.{method}() with these arguments is outside the simulation subset"
        )),
    }
}

/// `str.isspace` for ASCII: space, \t \n \v \f \r and \x1c-\x1f.
fn is_py_ascii_space(c: char) -> bool {
    matches!(
        c,
        ' ' | '\t' | '\n' | '\x0b' | '\x0c' | '\r' | '\x1c'..='\x1f'
    )
}

/// `format(v, spec)` for the specs `""`, `"d"` and `".Nf"`.
pub fn format_value(v: &Value, spec: &str) -> Flow {
    let v = match v.underlying() {
        Ok(u) if !matches!(v, Value::Enum(m) if m.kind == EnumKind::Plain) => u,
        Ok(_) => v,
        Err(e) => return e,
    };
    if spec.is_empty() {
        return match to_str(v) {
            Some(s) => Flow::Value(Value::str(&s)),
            None => unknown(format!("formatting {v} is outside the simulation subset")),
        };
    }
    if spec == "d" {
        return match v {
            Value::Int(_) | Value::Bool(_) => {
                Flow::Value(Value::str(&as_int(v).unwrap_or(0).to_string()))
            }
            other => raise(
                "ValueError",
                &format!(
                    "Unknown format code 'd' for object of type '{}'",
                    other.type_name()
                ),
            ),
        };
    }
    if let Some(digits) = spec.strip_prefix('.').and_then(|s| s.strip_suffix('f'))
        && let Ok(n) = digits.parse::<usize>()
        && n <= 50
    {
        let x = match v {
            Value::Float(f) => *f,
            Value::Int(_) | Value::Bool(_) => match as_float(v) {
                Ok(f) => f,
                Err(e) => return e,
            },
            other => {
                return raise(
                    "ValueError",
                    &format!(
                        "Unknown format code 'f' for object of type '{}'",
                        other.type_name()
                    ),
                );
            }
        };
        let s = if x.is_nan() {
            "nan".to_owned()
        } else if x.is_infinite() {
            (if x > 0.0 { "inf" } else { "-inf" }).to_owned()
        } else {
            // Rust rounds the exact binary value half-to-even, like CPython.
            format!("{x:.n$}")
        };
        return Flow::Value(Value::str(&s));
    }
    unknown(format!(
        "format spec {spec:?} is outside the simulation subset"
    ))
}

/// Python `int(v)` for numbers and decimal strings.
pub fn to_int(v: &Value) -> Flow {
    let v = match v.underlying() {
        Ok(u) => u,
        Err(e) => return e,
    };
    match v {
        Value::Int(_) | Value::Bool(_) => Flow::Value(Value::Int(as_int(v).unwrap_or(0))),
        Value::Float(f) if f.is_nan() => raise("ValueError", "cannot convert float NaN to integer"),
        Value::Float(f) if f.is_infinite() => {
            raise("OverflowError", "cannot convert float infinity to integer")
        }
        Value::Float(f) if f.abs() < 9.2e18 => Flow::Value(Value::Int(f.trunc() as i64)),
        Value::Float(_) => unknown("integer overflow beyond i64 (CPython has arbitrary precision)"),
        Value::Str(s) => {
            let t = s.trim_matches(is_py_ascii_space);
            if !s.is_ascii() {
                return unknown("int() of a non-ASCII string is outside the subset");
            }
            let (sign, digits) = match t.as_bytes().first() {
                Some(b'-') => (-1, &t[1..]),
                Some(b'+') => (1, &t[1..]),
                _ => (1, t),
            };
            let valid = !digits.is_empty()
                && !digits.starts_with('_')
                && !digits.ends_with('_')
                && !digits.contains("__")
                && digits.chars().all(|c| c.is_ascii_digit() || c == '_');
            if !valid {
                return raise(
                    "ValueError",
                    &format!("invalid literal for int() with base 10: {}", str_repr(s)),
                );
            }
            match digits.replace('_', "").parse::<i64>() {
                Ok(n) => Flow::Value(Value::Int(sign * n)),
                Err(_) => unknown("integer overflow beyond i64 (CPython has arbitrary precision)"),
            }
        }
        other => raise(
            "TypeError",
            &format!(
                "int() argument must be a string, a bytes-like object or a real number, not '{}'",
                other.type_name()
            ),
        ),
    }
}

/// Python `float(v)` for numbers and decimal strings.
pub fn to_float(v: &Value) -> Flow {
    let v = match v.underlying() {
        Ok(u) => u,
        Err(e) => return e,
    };
    match v {
        Value::Float(f) => Flow::Value(Value::Float(*f)),
        Value::Int(_) | Value::Bool(_) => match as_float(v) {
            Ok(f) => Flow::Value(Value::Float(f)),
            Err(e) => e,
        },
        Value::Str(s) => {
            if !s.is_ascii() {
                return unknown("float() of a non-ASCII string is outside the subset");
            }
            let t = s.trim_matches(is_py_ascii_space);
            let lower = t.to_ascii_lowercase();
            let (neg, body) = match lower.as_bytes().first() {
                Some(b'-') => (true, &lower[1..]),
                Some(b'+') => (false, &lower[1..]),
                _ => (false, lower.as_str()),
            };
            let special = match body {
                "inf" | "infinity" => Some(f64::INFINITY),
                "nan" => Some(f64::NAN),
                _ => None,
            };
            if let Some(x) = special {
                return Flow::Value(Value::Float(if neg { -x } else { x }));
            }
            if body.contains('_') {
                return unknown("underscores in float() strings are outside the subset");
            }
            let mut seen_digit = false;
            let mut seen_dot = false;
            let mut seen_exp = false;
            let mut exp_digits = true;
            for (i, c) in body.char_indices() {
                match c {
                    '0'..='9' => {
                        if seen_exp {
                            exp_digits = true;
                        } else {
                            seen_digit = true;
                        }
                    }
                    '.' if !seen_dot && !seen_exp => seen_dot = true,
                    'e' if seen_digit && !seen_exp => {
                        seen_exp = true;
                        exp_digits = false;
                    }
                    '+' | '-' if seen_exp && body[..i].ends_with('e') => {}
                    _ => {
                        seen_digit = false;
                        break;
                    }
                }
            }
            match (seen_digit && exp_digits, t.parse::<f64>()) {
                (true, Ok(x)) => Flow::Value(Value::Float(x)),
                _ => raise(
                    "ValueError",
                    &format!("could not convert string to float: {}", str_repr(s)),
                ),
            }
        }
        other => raise(
            "TypeError",
            &format!(
                "float() argument must be a string or a real number, not '{}'",
                other.type_name()
            ),
        ),
    }
}

/// Python `round(v)` and `round(v, ndigits)` for ints and floats.
pub fn round_value(v: &Value, ndigits: Option<&Value>) -> Flow {
    let v = match v.underlying() {
        Ok(u) => u,
        Err(e) => return e,
    };
    let nd = match ndigits {
        None | Some(Value::None) => None,
        Some(n) => match as_int(n) {
            Some(n) => Some(n),
            None => {
                return raise(
                    "TypeError",
                    &format!(
                        "'{}' object cannot be interpreted as an integer",
                        n.type_name()
                    ),
                );
            }
        },
    };
    match (v, nd) {
        (Value::Int(_) | Value::Bool(_), None) => Flow::Value(Value::Int(as_int(v).unwrap_or(0))),
        (Value::Int(_) | Value::Bool(_), Some(n)) if n >= 0 => {
            Flow::Value(Value::Int(as_int(v).unwrap_or(0)))
        }
        (Value::Float(f), None) => {
            if f.is_nan() {
                raise("ValueError", "cannot convert float NaN to integer")
            } else if f.is_infinite() {
                raise("OverflowError", "cannot convert float infinity to integer")
            } else if f.abs() < 9.2e18 {
                Flow::Value(Value::Int(f.round_ties_even() as i64))
            } else {
                unknown("integer overflow beyond i64 (CPython has arbitrary precision)")
            }
        }
        (Value::Float(f), Some(n)) if (0..=15).contains(&n) => {
            if !f.is_finite() {
                return Flow::Value(Value::Float(*f));
            }
            // CPython rounds the exact value to n decimals, half to even,
            // which is what Rust's fixed-precision formatting does.
            let s = format!("{f:.prec$}", prec = n as usize);
            match s.parse::<f64>() {
                Ok(x) => Flow::Value(Value::Float(x)),
                Err(_) => unknown("round() result could not be parsed"),
            }
        }
        (Value::Int(_) | Value::Bool(_) | Value::Float(_), Some(_)) => {
            unknown("round() with these ndigits is outside the simulation subset")
        }
        (other, _) => raise(
            "TypeError",
            &format!("type {} doesn't define __round__ method", other.type_name()),
        ),
    }
}
