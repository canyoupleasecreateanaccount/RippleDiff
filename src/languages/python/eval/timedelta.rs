//! `datetime.timedelta(...)` with whole and fractional arguments, as
//! CPython's `_datetime` adds them up.

use super::super::dates::TimeDelta;
use super::super::value::{self, Flow, Value};

/// The parameters in their order, with the microseconds one is.
const UNITS: [(&str, i128); 7] = [
    ("days", 86_400_000_000),
    ("seconds", 1_000_000),
    ("microseconds", 1),
    ("milliseconds", 1_000),
    ("minutes", 60_000_000),
    ("hours", 3_600_000_000),
    ("weeks", 604_800_000_000),
];

/// The order in which CPython adds them up, by position in [`UNITS`]: what
/// is lost to rounding depends on it.
const ADDED: [usize; 7] = [2, 3, 1, 4, 5, 0, 6];

/// More of any unit than a `timedelta` can hold.
const TOO_MANY: f64 = 1e22;

pub(super) fn timedelta(args: &[Value], kwargs: &[(String, Value)]) -> Flow {
    if args.len() + kwargs.len() > UNITS.len() {
        return value::raise(
            "TypeError",
            &format!(
                "__new__() takes at most {} arguments ({} given)",
                UNITS.len(),
                args.len() + kwargs.len()
            ),
        );
    }
    let mut given: [Option<&Value>; 7] = [None; 7];
    for (place, v) in given.iter_mut().zip(args) {
        *place = Some(v);
    }
    for (k, v) in kwargs {
        let Some(i) = UNITS.iter().position(|(name, _)| name == k) else {
            return value::raise(
                "TypeError",
                &format!("__new__() got an unexpected keyword argument '{k}'"),
            );
        };
        if given[i].is_some() {
            return value::raise(
                "TypeError",
                &format!(
                    "argument for __new__() given by name ('{k}') and position ({})",
                    i + 1
                ),
            );
        }
        given[i] = Some(v);
    }
    let too_large = || value::raise("OverflowError", "Python int too large to convert to C int");
    let alone = args.len() + kwargs.len() == 1;
    let mut us: i128 = 0;
    // The part of a microsecond, of all fractional arguments.
    let mut rest = 0.0f64;
    for i in ADDED {
        let (name, unit) = UNITS[i];
        match given[i] {
            None => {}
            Some(Value::Int(n)) => us += i128::from(*n) * unit,
            Some(Value::Bool(b)) => us += i128::from(*b) * unit,
            Some(Value::Float(x)) if x.is_nan() => {
                return value::raise("ValueError", "cannot convert float NaN to integer");
            }
            Some(Value::Float(x)) if x.is_infinite() => {
                return value::raise("OverflowError", "cannot convert float infinity to integer");
            }
            Some(Value::Float(x)) => {
                if x.abs() > TOO_MANY {
                    if alone {
                        return too_large();
                    }
                    return value::unknown(
                        "a timedelta of several arguments this large is outside the simulation subset",
                    );
                }
                us += x.trunc() as i128 * unit;
                if x.fract() != 0.0 {
                    let part = unit as f64 * x.fract();
                    us += part.trunc() as i128;
                    rest += part.fract();
                }
            }
            Some(Value::BigInt(_)) => {
                if alone {
                    return too_large();
                }
                return value::unknown(
                    "a timedelta of several arguments this large is outside the simulation subset",
                );
            }
            Some(other) => {
                return value::raise(
                    "TypeError",
                    &format!(
                        "unsupported type for timedelta {name} component: {}",
                        other.type_name()
                    ),
                );
            }
        }
    }
    if rest != 0.0 {
        // To the nearest microsecond; halfway, to an even total.
        let mut whole = rest.round();
        if (whole - rest).abs() == 0.5 {
            let odd = (us & 1) as f64;
            whole = 2.0 * ((rest + odd) * 0.5).round() - odd;
        }
        us += whole as i128;
    }
    match TimeDelta::from_us(us) {
        Some(td) => Flow::Value(Value::TimeDelta(td)),
        None => {
            let days = us.div_euclid(UNITS[0].1);
            match i32::try_from(days) {
                Ok(days) => value::raise(
                    "OverflowError",
                    &format!("days={days}; must have magnitude <= 999999999"),
                ),
                Err(_) => too_large(),
            }
        }
    }
}
