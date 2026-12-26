//! The methods of `decimal.Decimal`, in the default context.

use super::super::decimal::{Dec, DecError, Rounding, Special};
use super::super::value::{self, Flow, Value};
use num_bigint::{BigInt, Sign};
use std::cmp::Ordering;

const ROUNDINGS: &str = "valid values for rounding are:\n  [ROUND_CEILING, ROUND_FLOOR, ROUND_UP, ROUND_DOWN,\n   ROUND_HALF_UP, ROUND_HALF_DOWN, ROUND_HALF_EVEN,\n   ROUND_05UP]";

/// `d.method(*args, **kwargs)`; `None` for what this does not follow.
pub(super) fn decimal_method(
    d: &Dec,
    method: &str,
    args: &[Value],
    kwargs: &[(String, Value)],
) -> Option<Flow> {
    let given = |r: Result<Dec, DecError>| Some(value::dec_flow(r));
    let known = |v: Value| Some(Flow::Value(v));
    let text = |t: &str| known(Value::str(t));
    let is = |b: bool| known(Value::Bool(b));
    // The operand of a method that takes another number.
    let other = |v: &Value| match value::as_dec(v) {
        Some(o) => Ok(o),
        None => Err(value::raise(
            "TypeError",
            &format!(
                "conversion from {} to Decimal is not supported",
                v.type_name()
            ),
        )),
    };
    macro_rules! operand {
        ($v:expr) => {
            match other($v) {
                Ok(o) => o,
                Err(e) => return Some(e),
            }
        };
    }
    // `rounding`, given by place or by name, behind `before` others.
    let rounding = |before: usize| -> Result<Rounding, Option<Flow>> {
        let by_name = match kwargs {
            [] => None,
            [(k, v)] if k == "rounding" => Some(v),
            _ => return Err(None),
        };
        match (args.get(before..), by_name) {
            (Some([]), None) | (Some([]), Some(Value::None)) | (Some([Value::None]), None) => {
                Ok(Rounding::HalfEven)
            }
            (Some([]), Some(v)) | (Some([v]), None) => match v {
                Value::Str(name) if let Some(mode) = Rounding::from_name(name) => Ok(mode),
                _ => Err(Some(value::raise("TypeError", ROUNDINGS))),
            },
            _ => Err(None),
        }
    };
    macro_rules! rounding {
        ($before:expr) => {
            match rounding($before) {
                Ok(mode) => mode,
                Err(e) => return e,
            }
        };
    }
    match (method, args) {
        ("quantize", [e, ..]) => {
            let mode = rounding!(1);
            let e = operand!(e);
            if let Some(r) = Dec::nan_of(&[d, &e]) {
                return given(r);
            }
            match (d.is_infinite(), e.is_infinite()) {
                (true, true) => given(Ok(d.clone())),
                (false, true) => known_error(),
                _ => given(d.quantize(e.exp, mode)),
            }
        }
        ("to_integral_value" | "to_integral" | "to_integral_exact", _) => {
            given(d.to_integral(rounding!(0)))
        }
        _ if !kwargs.is_empty() => None,
        ("normalize", []) => given(d.normalize()),
        ("sqrt", []) => given(d.sqrt()),
        ("copy_abs", []) => given(Ok(with_sign(d, false))),
        ("copy_negate", []) => given(Ok(with_sign(d, !d.neg))),
        ("copy_sign", [o]) => given(Ok(with_sign(d, operand!(o).neg))),
        ("canonical" | "conjugate", []) => given(Ok(d.clone())),
        ("is_zero", []) => is(d.is_zero()),
        ("is_nan", []) => is(d.is_nan()),
        ("is_qnan", []) => is(d.special == Some(Special::Quiet)),
        ("is_snan", []) => is(d.special == Some(Special::Signaling)),
        ("is_infinite", []) => is(d.is_infinite()),
        ("is_finite", []) => is(d.special.is_none()),
        ("is_signed", []) => is(d.neg),
        ("is_canonical", []) => is(true),
        ("is_normal", []) => is(d.special.is_none() && !d.is_zero()),
        ("is_subnormal", []) => is(false),
        ("adjusted", []) => known(Value::Int(match d.is_zero() {
            true => d.exp,
            false => d.adjusted(),
        })),
        ("number_class", []) => match (d.special, d.neg) {
            (Some(Special::Quiet), _) => text("NaN"),
            (Some(Special::Signaling), _) => text("sNaN"),
            (kind, neg) => {
                let name = match kind {
                    Some(_) => "Infinity",
                    None if d.is_zero() => "Zero",
                    None => "Normal",
                };
                text(&format!("{}{name}", if neg { '-' } else { '+' }))
            }
        },
        ("as_integer_ratio", []) => {
            if d.special.is_some() {
                return Some(match d.is_nan() {
                    true => value::raise("ValueError", "cannot convert NaN to integer ratio"),
                    false => {
                        value::raise("OverflowError", "cannot convert Infinity to integer ratio")
                    }
                });
            }
            let (above, below) = d.ratio();
            let sign = if d.neg { Sign::Minus } else { Sign::Plus };
            known(Value::tuple(vec![
                value::int_value(BigInt::from_biguint(sign, above)),
                value::int_value(BigInt::from_biguint(Sign::Plus, below)),
            ]))
        }
        ("scaleb", [n]) => {
            let n = operand!(n);
            match n.to_i64(Rounding::Down) {
                Some(by) if n.special.is_none() && n.exp == 0 => given(d.scaled_by(by)),
                _ => None,
            }
        }
        ("compare", [o]) => {
            let o = operand!(o);
            if let Some(r) = Dec::nan_of(&[d, &o]) {
                return given(r);
            }
            given(Ok(Dec::from_i64(match d.cmp_value(&o) {
                Ordering::Less => -1,
                Ordering::Equal => 0,
                Ordering::Greater => 1,
            })))
        }
        ("max" | "min", [o]) => {
            let o = operand!(o);
            // A number wins over NaN.
            let picked = match (d.is_nan(), o.is_nan()) {
                (false, false) => {
                    // Equal numbers written differently: by sign, then by
                    // exponent.
                    let written = || match (d.neg, o.neg) {
                        (true, true) => o.exp.cmp(&d.exp),
                        (false, false) => d.exp.cmp(&o.exp),
                        (a, b) => b.cmp(&a),
                    };
                    match (d.cmp_value(&o).then_with(written), method) {
                        (Ordering::Less, "max") | (Ordering::Greater, "min") => &o,
                        _ => d,
                    }
                }
                _ if Dec::nan_of(&[d, &o]).is_some_and(|r| r.is_err()) => {
                    return known_error();
                }
                (true, false) => &o,
                _ => d,
            };
            given(picked.plus())
        }
        ("same_quantum", [o]) => {
            let o = operand!(o);
            is(match (d.special.is_some(), o.special.is_some()) {
                (false, false) => d.exp == o.exp,
                _ => d.is_nan() == o.is_nan() && d.is_infinite() == o.is_infinite(),
            })
        }
        _ => None,
    }
}

fn known_error() -> Option<Flow> {
    Some(value::raise(
        "InvalidOperation",
        "[<class 'decimal.InvalidOperation'>]",
    ))
}

fn with_sign(d: &Dec, neg: bool) -> Dec {
    Dec { neg, ..d.clone() }
}
