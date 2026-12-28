//! `int.to_bytes`, `int.from_bytes`, `float.hex` and `float.fromhex`.

use num_bigint::{BigInt, Sign};
use num_traits::Signed;

use super::value::{self, Flow, Value};
use super::{Abort, Val};

/// The value of a parameter given by its place or by its name.
fn argument<'v>(
    args: &'v [Val],
    kwargs: &'v [(String, Val)],
    at: usize,
    name: &str,
) -> Option<&'v Value> {
    args.get(at)
        .or_else(|| kwargs.iter().find(|(k, _)| k == name).map(|(_, v)| v))?
        .as_ref()
}

/// Whether the arguments are ones the call takes and are all known.
fn fits(args: &[Val], kwargs: &[(String, Val)], most: usize, names: &[&str]) -> bool {
    args.len() <= most
        && args
            .iter()
            .chain(kwargs.iter().map(|(_, v)| v))
            .all(Option::is_some)
        && kwargs.iter().all(|(k, _)| names.contains(&k.as_str()))
}

/// The byte order (`true`: the lowest byte first) and `signed=`.
fn order(args: &[Val], kwargs: &[(String, Val)]) -> Result<Option<(bool, bool)>, Abort> {
    let little = match argument(args, kwargs, 1, "byteorder") {
        None => false,
        Some(Value::Str(s)) => match &**s {
            "little" => true,
            "big" => false,
            _ => {
                return Err(Abort::Raise {
                    exc: "ValueError".into(),
                    msg: "byteorder must be either 'little' or 'big'".into(),
                });
            }
        },
        Some(_) => return Ok(None),
    };
    let signed = match argument(&[], kwargs, 0, "signed") {
        None => false,
        Some(v @ (Value::Bool(_) | Value::Int(_))) => v.truthy(),
        Some(_) => return Ok(None),
    };
    Ok(Some((little, signed)))
}

/// `n.to_bytes(length=1, byteorder="big", *, signed=False)`; `None` for
/// arguments that are not modeled.
pub(super) fn to_bytes(
    n: &BigInt,
    args: &[Val],
    kwargs: &[(String, Val)],
) -> Result<Option<Value>, Abort> {
    let raise = |exc: &str, msg: &str| {
        Err(Abort::Raise {
            exc: exc.into(),
            msg: msg.into(),
        })
    };
    if !fits(args, kwargs, 2, &["length", "byteorder", "signed"]) {
        return Ok(None);
    }
    let length = match argument(args, kwargs, 0, "length").map(value::as_index) {
        None => 1,
        Some(Value::Int(n)) if *n < 0 => {
            return raise("ValueError", "length argument must be non-negative");
        }
        Some(Value::Int(n)) if *n as usize <= value::MAX_ITEMS => *n as usize,
        Some(_) => return Ok(None),
    };
    let Some((little, signed)) = order(args, kwargs)? else {
        return Ok(None);
    };
    if n.is_negative() && !signed {
        return raise("OverflowError", "can't convert negative int to unsigned");
    }
    let mut bytes = match signed {
        true => n.to_signed_bytes_le(),
        false => n.to_bytes_le().1,
    };
    let fill = if n.is_negative() { 0xff } else { 0 };
    if n.sign() == Sign::NoSign {
        bytes.clear();
    }
    if bytes.len() > length {
        return raise("OverflowError", "int too big to convert");
    }
    bytes.resize(length, fill);
    if !little {
        bytes.reverse();
    }
    Ok(Some(Value::Bytes(bytes.into())))
}

/// `int.from_bytes(bytes, byteorder="big", *, signed=False)`.
pub(super) fn from_bytes(args: &[Val], kwargs: &[(String, Val)]) -> Result<Option<Value>, Abort> {
    if !fits(args, kwargs, 2, &["bytes", "byteorder", "signed"]) {
        return Ok(None);
    }
    let bytes: Vec<u8> = match argument(args, kwargs, 0, "bytes") {
        Some(Value::Bytes(b)) => b.to_vec(),
        Some(v @ (Value::List(_) | Value::Tuple(_))) => {
            let items = v.seq_items().unwrap_or_default();
            let bytes = items.iter().map(|x| match x {
                Value::Int(n) => u8::try_from(*n).ok(),
                _ => None,
            });
            match bytes.collect() {
                Some(bytes) => bytes,
                None => return Ok(None),
            }
        }
        _ => return Ok(None),
    };
    let Some((little, signed)) = order(args, kwargs)? else {
        return Ok(None);
    };
    Ok(Some(value::int_value(match (little, signed) {
        (true, true) => BigInt::from_signed_bytes_le(&bytes),
        (false, true) => BigInt::from_signed_bytes_be(&bytes),
        (true, false) => BigInt::from_bytes_le(Sign::Plus, &bytes),
        (false, false) => BigInt::from_bytes_be(Sign::Plus, &bytes),
    })))
}

/// `x.hex()` of a float.
pub(super) fn float_hex(x: f64) -> String {
    if x.is_nan() {
        return "nan".into();
    }
    let sign = if x.is_sign_negative() { "-" } else { "" };
    if x.is_infinite() {
        return format!("{sign}inf");
    }
    if x == 0.0 {
        return format!("{sign}0x0.0p+0");
    }
    let bits = x.to_bits();
    let (exponent, digits) = ((bits >> 52) & 0x7ff, bits & ((1 << 52) - 1));
    // A subnormal number has no leading 1.
    let (first, exponent) = match exponent {
        0 => (0, -1022),
        e => (1, e as i64 - 1023),
    };
    format!("{sign}0x{first}.{digits:013x}p{exponent:+}")
}

/// `x.as_integer_ratio()` of a float.
pub(super) fn integer_ratio(x: f64) -> Flow {
    if x.is_nan() {
        return value::raise("ValueError", "cannot convert NaN to integer ratio");
    }
    if x.is_infinite() {
        return value::raise("OverflowError", "cannot convert Infinity to integer ratio");
    }
    let bits = x.abs().to_bits();
    let (exponent, digits) = ((bits >> 52) & 0x7ff, bits & ((1 << 52) - 1));
    let (mut top, mut power) = match exponent {
        0 => (digits, -1074),
        e => (digits | 1 << 52, e as i64 - 1075),
    };
    if top == 0 {
        return Flow::Value(Value::tuple(vec![Value::Int(0), Value::Int(1)]));
    }
    let twos = i64::from(top.trailing_zeros());
    top >>= twos;
    power += twos;
    let mut top = BigInt::from(top);
    if x < 0.0 {
        top = -top;
    }
    let one = BigInt::from(1);
    let (top, bottom) = match u32::try_from(power) {
        Ok(up) => (top << up, one),
        Err(_) => (top, one << power.unsigned_abs()),
    };
    Flow::Value(Value::tuple(vec![
        value::int_value(top),
        value::int_value(bottom),
    ]))
}

/// `float.fromhex(text)`; `None` for a text that is not modeled (more
/// digits than a float holds).
pub(super) fn from_hex(text: &str) -> Result<Option<f64>, Abort> {
    let bad = || Abort::Raise {
        exc: "ValueError".into(),
        msg: "invalid hexadecimal floating-point string".into(),
    };
    let text = text.trim().to_ascii_lowercase();
    let (negative, rest) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(&text)),
    };
    let signed = |x: f64| Ok(Some(if negative { -x } else { x }));
    match rest {
        "inf" | "infinity" => return signed(f64::INFINITY),
        "nan" => return signed(f64::NAN),
        _ => {}
    }
    let rest = rest.strip_prefix("0x").unwrap_or(rest);
    let (digits, power) = match rest.split_once('p') {
        Some((digits, power)) => {
            let plain = power.strip_prefix(['+', '-']).unwrap_or(power);
            if plain.is_empty() || !plain.bytes().all(|b| b.is_ascii_digit()) {
                return Err(bad());
            }
            match power.parse::<i32>() {
                Ok(power) if power.abs() < 4096 => (digits, power),
                _ => return Ok(None),
            }
        }
        None => (rest, 0),
    };
    let (whole, part) = digits.split_once('.').unwrap_or((digits, ""));
    let all = format!("{whole}{part}");
    if all.is_empty() || !all.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(bad());
    }
    let all = all.trim_start_matches('0');
    if all.len() > 13 {
        return Ok(None);
    }
    let n = u64::from_str_radix(all, 16).unwrap_or(0) as f64;
    let power = power - 4 * part.len() as i32;
    // Exact unless the number is too large or too small for a float.
    let x = n * 2f64.powi(power / 2) * 2f64.powi(power - power / 2);
    match n == 0.0 || x.is_normal() {
        true => signed(x),
        false => Ok(None),
    }
}

/// The int a value is, a `bool` too.
pub(super) fn int_of(v: &Value) -> Option<BigInt> {
    match v {
        Value::Int(n) => Some(BigInt::from(*n)),
        Value::Bool(b) => Some(BigInt::from(i64::from(*b))),
        Value::BigInt(n) => Some((**n).clone()),
        _ => None,
    }
}

/// `pow(base, exponent, modulus)` of ints; `None` for numbers so long that
/// the result takes too much time.
pub(super) fn modular_power(
    base: BigInt,
    exponent: BigInt,
    modulus: BigInt,
) -> Option<Result<BigInt, &'static str>> {
    const MAX_BITS: u64 = 8192;
    let zero = BigInt::from(0);
    if modulus == zero {
        return Some(Err("pow() 3rd argument cannot be 0"));
    }
    let size = BigInt::from(modulus.magnitude().clone());
    if size == BigInt::from(1) {
        return Some(Ok(zero));
    }
    if size.bits() > MAX_BITS || exponent.bits() > MAX_BITS {
        return None;
    }
    let result = if exponent < zero {
        match base.modinv(&size) {
            Some(inverse) => inverse.modpow(&-exponent, &size),
            None => return Some(Err("base is not invertible for the given modulus")),
        }
    } else {
        base.modpow(&exponent, &size)
    };
    // The result has the sign of the modulus.
    Some(Ok(if modulus < zero && result != zero {
        result - size
    } else {
        result
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hexadecimal_floats() {
        for (x, text) in [
            (1.5, "0x1.8000000000000p+0"),
            (-0.1, "-0x1.999999999999ap-4"),
            (0.0, "0x0.0p+0"),
            (5e-324, "0x0.0000000000001p-1022"),
            (1e300, "0x1.7e43c8800759cp+996"),
        ] {
            assert_eq!(float_hex(x), text);
        }
        for (text, x) in [
            ("0x1p3", 8.0),
            ("-1.8", -1.5),
            (" 0xAp-1 ", 5.0),
            ("0", 0.0),
        ] {
            assert!(matches!(from_hex(text), Ok(Some(y)) if y == x), "{text}");
        }
        assert!(from_hex("0xg").is_err() && from_hex("1p").is_err());
    }
}
