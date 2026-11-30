//! Values of the simulation subset, with CPython semantics (ADR 0002).
//!
//! Anything outside the subset returns `Flow::Unknown` instead of guessing.
//! Semantics were checked against CPython in R1 (`research/r1/probes`).

use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Value {
    None,
    Bool(bool),
    Int(i64),
    Float(f64),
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

impl Value {
    pub fn type_name(self) -> &'static str {
        match self {
            Value::None => "NoneType",
            Value::Bool(_) => "bool",
            Value::Int(_) => "int",
            Value::Float(_) => "float",
        }
    }

    pub fn truthy(self) -> bool {
        match self {
            Value::None => false,
            Value::Bool(b) => b,
            Value::Int(i) => i != 0,
            Value::Float(f) => f != 0.0,
        }
    }

    /// Exact equality of value *and* type, for comparing engines and oracle.
    pub fn same(self, other: Value) -> bool {
        match (self, other) {
            (Value::Float(a), Value::Float(b)) => {
                a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan())
            }
            (a, b) => a == b,
        }
    }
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
        }
    }
}

/// Integer view of int and bool (bool is a subclass of int in Python).
fn as_int(v: Value) -> Option<i64> {
    match v {
        Value::Int(i) => Some(i),
        Value::Bool(b) => Some(b as i64),
        _ => None,
    }
}

const EXACT_F64_INT: i64 = 1 << 53;

/// Float view of a number. Ints are converted only when the conversion is
/// exact; otherwise CPython's arbitrary-precision behavior could differ.
fn as_float(v: Value) -> Result<f64, Flow> {
    match v {
        Value::Float(f) => Ok(f),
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

pub fn binop(op: BinOp, a: Value, b: Value) -> Flow {
    if matches!(a, Value::None) || matches!(b, Value::None) {
        return raise("TypeError", "unsupported operand type(s): 'NoneType'");
    }
    if let (Some(x), Some(y)) = (as_int(a), as_int(b)) {
        let r = match op {
            BinOp::Add => x.checked_add(y),
            BinOp::Sub => x.checked_sub(y),
            BinOp::Mul => x.checked_mul(y),
            BinOp::Div => {
                if y == 0 {
                    return raise("ZeroDivisionError", "division by zero");
                }
                return match (as_float(Value::Int(x)), as_float(Value::Int(y))) {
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

pub fn compare(op: CmpOp, a: Value, b: Value) -> Flow {
    let ordering = matches!(op, CmpOp::Lt | CmpOp::LtE | CmpOp::Gt | CmpOp::GtE);
    if matches!(a, Value::None) || matches!(b, Value::None) {
        if ordering {
            return raise(
                "TypeError",
                "'<' not supported between instances involving 'NoneType'",
            );
        }
        let eq = matches!((a, b), (Value::None, Value::None));
        return Flow::Value(Value::Bool(if matches!(op, CmpOp::Eq) { eq } else { !eq }));
    }
    let r = if let (Some(x), Some(y)) = (as_int(a), as_int(b)) {
        match op {
            CmpOp::Lt => x < y,
            CmpOp::LtE => x <= y,
            CmpOp::Gt => x > y,
            CmpOp::GtE => x >= y,
            CmpOp::Eq => x == y,
            CmpOp::NotEq => x != y,
        }
    } else {
        let (x, y) = match (as_float(a), as_float(b)) {
            (Ok(x), Ok(y)) => (x, y),
            (Err(e), _) | (_, Err(e)) => return e,
        };
        match op {
            CmpOp::Lt => x < y,
            CmpOp::LtE => x <= y,
            CmpOp::Gt => x > y,
            CmpOp::GtE => x >= y,
            CmpOp::Eq => x == y,
            CmpOp::NotEq => x != y,
        }
    };
    Flow::Value(Value::Bool(r))
}

pub fn negate(v: Value) -> Flow {
    match v {
        Value::Float(f) => Flow::Value(Value::Float(-f)),
        Value::None => raise("TypeError", "bad operand type for unary -: 'NoneType'"),
        _ => match as_int(v).and_then(i64::checked_neg) {
            Some(i) => Flow::Value(Value::Int(i)),
            None => unknown("integer overflow beyond i64"),
        },
    }
}

/// `min`/`max` over two or more positional numbers: CPython keeps the first
/// extreme element on ties.
pub fn min_max(is_min: bool, items: &[Value]) -> Flow {
    if items.len() < 2 {
        return unknown("min/max over an iterable is outside the subset");
    }
    let mut best = items[0];
    for &item in &items[1..] {
        let better = compare(if is_min { CmpOp::Lt } else { CmpOp::Gt }, item, best);
        match better {
            Flow::Value(Value::Bool(true)) => best = item,
            Flow::Value(_) => {}
            other => return other,
        }
    }
    Flow::Value(best)
}
