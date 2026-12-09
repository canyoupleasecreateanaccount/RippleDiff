//! `decimal.Decimal` in the default context (28 significant digits,
//! ROUND_HALF_EVEN), following CPython's `_pydecimal`: exact coefficients,
//! exponents kept as written (`1.10 + 2.2 == Decimal('3.30')`), and results
//! rounded to the context precision. NaN and Infinity are not modeled.

use std::cmp::Ordering;

use num_bigint::BigUint;
use num_integer::Integer;
use num_traits::{One, ToPrimitive, Zero};

/// Context precision of the default context.
pub const PREC: usize = 28;
/// Exponents beyond this are outside the model (CPython's Emax is 999999).
const MAX_EXP: i64 = 999_999;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rounding {
    HalfEven,
    HalfUp,
    HalfDown,
    Down,
    Up,
    Ceiling,
    Floor,
    ZeroFiveUp,
}

impl Rounding {
    /// `decimal.ROUND_*` constants are these strings.
    pub fn from_name(name: &str) -> Option<Rounding> {
        Some(match name {
            "ROUND_HALF_EVEN" => Rounding::HalfEven,
            "ROUND_HALF_UP" => Rounding::HalfUp,
            "ROUND_HALF_DOWN" => Rounding::HalfDown,
            "ROUND_DOWN" => Rounding::Down,
            "ROUND_UP" => Rounding::Up,
            "ROUND_CEILING" => Rounding::Ceiling,
            "ROUND_FLOOR" => Rounding::Floor,
            "ROUND_05UP" => Rounding::ZeroFiveUp,
            _ => return None,
        })
    }
}

/// A finite decimal: (-1)^neg * coef * 10^exp.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dec {
    pub neg: bool,
    pub coef: BigUint,
    pub exp: i64,
}

/// Why an operation has no decimal result.
#[derive(Debug, PartialEq, Eq)]
pub enum DecError {
    /// A Python exception: (type name, message).
    Raise(&'static str, String),
    /// Outside the model (special values, huge exponents).
    Unknown(String),
}

fn pow10(n: u64) -> BigUint {
    BigUint::from(10u32).pow(n as u32)
}

fn ndigits(c: &BigUint) -> usize {
    if c.is_zero() {
        1
    } else {
        c.to_str_radix(10).len()
    }
}

fn invalid(msg: &str) -> DecError {
    DecError::Raise("InvalidOperation", format!("[<class 'decimal.{msg}'>]"))
}

/// Round `coef` dropping `drop` trailing digits.
fn round_coef(coef: &BigUint, drop: u64, neg: bool, mode: Rounding) -> BigUint {
    if drop == 0 {
        return coef.clone();
    }
    // Every digit is dropped and the rest is below one half: zero or one,
    // decided without building `10**drop` (exponents reach a million).
    if drop > ndigits(coef) as u64 {
        let nonzero = !coef.is_zero();
        let up = match mode {
            Rounding::Up | Rounding::ZeroFiveUp => nonzero,
            Rounding::Ceiling => nonzero && !neg,
            Rounding::Floor => nonzero && neg,
            _ => false,
        };
        return if up { BigUint::one() } else { BigUint::zero() };
    }
    let p = pow10(drop);
    let (q, r) = coef.div_rem(&p);
    let half = &p / 2u32;
    let last_digit = (&q % 10u32).to_u32().unwrap_or(0);
    let up = match mode {
        Rounding::HalfEven => r > half || (r == half && last_digit % 2 == 1),
        Rounding::HalfUp => r >= half,
        Rounding::HalfDown => r > half,
        Rounding::Down => false,
        Rounding::Up => !r.is_zero(),
        Rounding::Ceiling => !r.is_zero() && !neg,
        Rounding::Floor => !r.is_zero() && neg,
        Rounding::ZeroFiveUp => !r.is_zero() && (last_digit == 0 || last_digit == 5),
    };
    if up { q + 1u32 } else { q }
}

impl Dec {
    pub fn zero() -> Dec {
        Dec {
            neg: false,
            coef: BigUint::zero(),
            exp: 0,
        }
    }

    pub fn from_i64(i: i64) -> Dec {
        Dec {
            neg: i < 0,
            coef: BigUint::from(i.unsigned_abs()),
            exp: 0,
        }
    }

    /// The exact value of a finite float (`Decimal(0.1)`).
    pub fn from_f64(f: f64) -> Result<Dec, DecError> {
        if !f.is_finite() {
            return Err(DecError::Unknown(
                "Decimal of nan or inf is outside the model".into(),
            ));
        }
        if f == 0.0 {
            return Ok(Dec {
                neg: f.is_sign_negative(),
                coef: BigUint::zero(),
                exp: 0,
            });
        }
        let bits = f.to_bits();
        let neg = bits >> 63 == 1;
        let exp_bits = ((bits >> 52) & 0x7ff) as i64;
        let frac = bits & ((1u64 << 52) - 1);
        let (mut m, mut e) = if exp_bits == 0 {
            (frac, -1074)
        } else {
            (frac | (1 << 52), exp_bits - 1075)
        };
        while m % 2 == 0 && e < 0 {
            m /= 2;
            e += 1;
        }
        if e >= 0 {
            Ok(Dec {
                neg,
                coef: BigUint::from(m) << (e as usize),
                exp: 0,
            })
        } else {
            // m * 2^e = m * 5^-e * 10^e
            Ok(Dec {
                neg,
                coef: BigUint::from(m) * BigUint::from(5u32).pow((-e) as u32),
                exp: e,
            })
        }
    }

    /// `Decimal(str)`; syntax errors raise InvalidOperation as in Python.
    pub fn parse(s: &str) -> Result<Dec, DecError> {
        let t = s.trim();
        if !t.is_ascii() || t.contains('_') {
            return Err(DecError::Unknown(
                "this Decimal string is outside the model".into(),
            ));
        }
        let (neg, body) = match t.as_bytes().first() {
            Some(b'-') => (true, &t[1..]),
            Some(b'+') => (false, &t[1..]),
            _ => (false, t),
        };
        let lower = body.to_ascii_lowercase();
        if matches!(lower.as_str(), "inf" | "infinity" | "nan" | "snan")
            || lower.starts_with("nan")
            || lower.starts_with("snan")
        {
            return Err(DecError::Unknown(
                "Decimal NaN and Infinity are outside the model".into(),
            ));
        }
        let (mantissa, exp) = match lower.split_once('e') {
            Some((m, e)) => {
                let ev: i64 = match e.parse() {
                    Ok(v)
                        if !e.is_empty()
                            && e.trim_start_matches(['+', '-'])
                                .chars()
                                .all(|c| c.is_ascii_digit()) =>
                    {
                        v
                    }
                    _ => return Err(invalid("ConversionSyntax")),
                };
                (m, ev)
            }
            None => (lower.as_str(), 0),
        };
        let (int_part, frac_part) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        if (int_part.is_empty() && frac_part.is_empty())
            || !int_part.chars().all(|c| c.is_ascii_digit())
            || !frac_part.chars().all(|c| c.is_ascii_digit())
        {
            return Err(invalid("ConversionSyntax"));
        }
        let digits = format!("{int_part}{frac_part}");
        let coef = BigUint::parse_bytes(digits.as_bytes(), 10).unwrap_or_default();
        let exp = exp - frac_part.len() as i64;
        if exp.abs() > MAX_EXP {
            return Err(DecError::Unknown(
                "Decimal exponent outside the model".into(),
            ));
        }
        Ok(Dec { neg, coef, exp })
    }

    pub fn is_zero(&self) -> bool {
        self.coef.is_zero()
    }

    pub fn adjusted(&self) -> i64 {
        self.exp + ndigits(&self.coef) as i64 - 1
    }

    /// Round to the context precision (CPython's `_fix`, default context).
    fn fix(mut self) -> Result<Dec, DecError> {
        let d = ndigits(&self.coef);
        if d > PREC {
            let drop = (d - PREC) as u64;
            self.coef = round_coef(&self.coef, drop, self.neg, Rounding::HalfEven);
            self.exp += drop as i64;
            if ndigits(&self.coef) > PREC {
                self.coef /= 10u32;
                self.exp += 1;
            }
        }
        if self.adjusted().abs() > MAX_EXP {
            return Err(DecError::Unknown(
                "Decimal exponent outside the model".into(),
            ));
        }
        Ok(self)
    }

    /// The coefficient scaled to exponent `exp` (exact, `exp <= self.exp`).
    fn scaled(&self, exp: i64) -> BigUint {
        &self.coef * pow10((self.exp - exp) as u64)
    }

    pub fn add(&self, o: &Dec) -> Result<Dec, DecError> {
        let exp = self.exp.min(o.exp);
        if self.is_zero() && o.is_zero() {
            return Dec {
                neg: self.neg && o.neg,
                coef: BigUint::zero(),
                exp,
            }
            .fix();
        }
        if self.is_zero() || o.is_zero() {
            // CPython keeps the smaller exponent, but not more than prec+1
            // digits below the other operand.
            let (z, x) = if self.is_zero() { (self, o) } else { (o, self) };
            let e = z.exp.min(x.exp).max(x.exp - PREC as i64 - 1);
            return Dec {
                neg: x.neg,
                coef: x.scaled(e),
                exp: e,
            }
            .fix();
        }
        // CPython's `_normalize`: an operand entirely below the digits the
        // other keeps rounds like one unit just below them, so exponents
        // far apart do not turn into a huge coefficient.
        let (hi, lo) = if self.exp >= o.exp {
            (self, o)
        } else {
            (o, self)
        };
        let floor = hi.exp + (ndigits(&hi.coef) as i64 - PREC as i64 - 2).min(-1);
        let unit;
        let lo = if lo.adjusted() < floor {
            unit = Dec {
                neg: lo.neg,
                coef: BigUint::one(),
                exp: floor,
            };
            &unit
        } else {
            lo
        };
        let exp = lo.exp;
        let (a, b) = (hi.scaled(exp), lo.scaled(exp));
        let (neg, coef) = if hi.neg == lo.neg {
            (hi.neg, a + b)
        } else {
            match a.cmp(&b) {
                Ordering::Greater => (hi.neg, a - b),
                Ordering::Less => (lo.neg, b - a),
                Ordering::Equal => (false, BigUint::zero()),
            }
        };
        Dec { neg, coef, exp }.fix()
    }

    pub fn negate(&self) -> Result<Dec, DecError> {
        Dec {
            neg: if self.is_zero() { false } else { !self.neg },
            coef: self.coef.clone(),
            exp: self.exp,
        }
        .fix()
    }

    pub fn abs(&self) -> Result<Dec, DecError> {
        Dec {
            neg: false,
            coef: self.coef.clone(),
            exp: self.exp,
        }
        .fix()
    }

    /// Unary plus: rounds to the context and turns -0 into 0.
    pub fn plus(&self) -> Result<Dec, DecError> {
        Dec {
            neg: self.neg && !self.is_zero(),
            coef: self.coef.clone(),
            exp: self.exp,
        }
        .fix()
    }

    pub fn sub(&self, o: &Dec) -> Result<Dec, DecError> {
        let neg_o = Dec {
            neg: !o.neg,
            coef: o.coef.clone(),
            exp: o.exp,
        };
        self.add(&neg_o)
    }

    pub fn mul(&self, o: &Dec) -> Result<Dec, DecError> {
        Dec {
            neg: self.neg != o.neg,
            coef: &self.coef * &o.coef,
            exp: self.exp + o.exp,
        }
        .fix()
    }

    pub fn div(&self, o: &Dec) -> Result<Dec, DecError> {
        let neg = self.neg != o.neg;
        if o.is_zero() {
            return Err(if self.is_zero() {
                invalid("DivisionUndefined")
            } else {
                DecError::Raise(
                    "DivisionByZero",
                    "[<class 'decimal.DivisionByZero'>]".into(),
                )
            });
        }
        if self.is_zero() {
            return Dec {
                neg,
                coef: BigUint::zero(),
                exp: self.exp - o.exp,
            }
            .fix();
        }
        let shift = ndigits(&o.coef) as i64 - ndigits(&self.coef) as i64 + PREC as i64 + 1;
        let mut exp = self.exp - o.exp - shift;
        let (mut coef, rem) = if shift >= 0 {
            (&self.coef * pow10(shift as u64)).div_rem(&o.coef)
        } else {
            self.coef.div_rem(&(&o.coef * pow10((-shift) as u64)))
        };
        if !rem.is_zero() {
            // Not exact: make sure rounding sees a non-zero remainder.
            if (&coef % 5u32).is_zero() {
                coef += 1u32;
            }
        } else {
            let ideal = self.exp - o.exp;
            while exp < ideal && (&coef % 10u32).is_zero() {
                coef /= 10u32;
                exp += 1;
            }
        }
        Dec { neg, coef, exp }.fix()
    }

    /// `(self // o, self % o)`: the quotient truncates toward zero and the
    /// remainder has the sign of `self`, as for Decimal in CPython.
    /// `self ** n` for an integer `n`: the exact power, correctly rounded
    /// to the context precision once (as CPython's decimal).
    pub fn pow_int(&self, n: i64) -> Result<Dec, DecError> {
        if self.is_zero() {
            return Err(DecError::Unknown(
                "Decimal powers of zero are outside the subset".into(),
            ));
        }
        if n == 0 {
            return Ok(Dec::one());
        }
        let e = n.unsigned_abs();
        let digits = ndigits(&self.coef) as u64;
        if e > 10_000 || digits.saturating_mul(e) > 2_000 {
            return Err(DecError::Unknown(
                "Decimal power too large for the model".into(),
            ));
        }
        let exp = self
            .exp
            .checked_mul(e as i64)
            .ok_or_else(|| DecError::Unknown("Decimal exponent outside the model".into()))?;
        let exact = Dec {
            neg: self.neg && e % 2 == 1,
            coef: num_traits::pow(self.coef.clone(), e as usize),
            exp,
        };
        if n > 0 {
            exact.fix()
        } else {
            Dec::one().div(&exact)
        }
    }

    pub fn divmod(&self, o: &Dec) -> Result<(Dec, Dec), DecError> {
        if o.is_zero() {
            return Err(if self.is_zero() {
                invalid("DivisionUndefined")
            } else {
                invalid("InvalidOperation")
            });
        }
        let neg = self.neg != o.neg;
        let ideal = self.exp.min(o.exp);
        let expdiff = self.adjusted() - o.adjusted();
        if self.is_zero() || expdiff <= -2 {
            let r = Dec {
                neg: self.neg,
                coef: self.scaled(ideal),
                exp: ideal,
            };
            return Ok((
                Dec {
                    neg,
                    coef: BigUint::zero(),
                    exp: 0,
                },
                r.fix()?,
            ));
        }
        if expdiff <= PREC as i64 {
            let (a, b) = (self.scaled(ideal), o.scaled(ideal));
            let (q, r) = a.div_rem(&b);
            if q < pow10(PREC as u64) {
                return Ok((
                    Dec {
                        neg,
                        coef: q,
                        exp: 0,
                    },
                    Dec {
                        neg: self.neg,
                        coef: r,
                        exp: ideal,
                    }
                    .fix()?,
                ));
            }
        }
        Err(invalid("DivisionImpossible"))
    }

    /// Numeric comparison (`-0 == 0`).
    pub fn cmp_value(&self, o: &Dec) -> Ordering {
        match (self.is_zero(), o.is_zero()) {
            (true, true) => return Ordering::Equal,
            (true, false) => {
                return if o.neg {
                    Ordering::Greater
                } else {
                    Ordering::Less
                };
            }
            (false, true) => {
                return if self.neg {
                    Ordering::Less
                } else {
                    Ordering::Greater
                };
            }
            _ => {}
        }
        if self.neg != o.neg {
            return if self.neg {
                Ordering::Less
            } else {
                Ordering::Greater
            };
        }
        // Different magnitudes decide without scaling to a common exponent.
        let mag = match self.adjusted().cmp(&o.adjusted()) {
            Ordering::Equal => {
                let exp = self.exp.min(o.exp);
                self.scaled(exp).cmp(&o.scaled(exp))
            }
            other => other,
        };
        if self.neg { mag.reverse() } else { mag }
    }

    /// `quantize(Decimal('1e{exp}'), rounding)`.
    pub fn quantize(&self, exp: i64, mode: Rounding) -> Result<Dec, DecError> {
        if exp.abs() > MAX_EXP {
            return Err(DecError::Unknown(
                "Decimal exponent outside the model".into(),
            ));
        }
        let coef = if exp <= self.exp {
            // More digits than the context holds: invalid, as below.
            if !self.is_zero() && self.exp - exp > PREC as i64 {
                return Err(invalid("InvalidOperation"));
            }
            self.scaled(exp)
        } else {
            round_coef(&self.coef, (exp - self.exp) as u64, self.neg, mode)
        };
        if ndigits(&coef) > PREC {
            return Err(invalid("InvalidOperation"));
        }
        Ok(Dec {
            neg: self.neg,
            coef,
            exp,
        })
    }

    /// Strip trailing zeros (after rounding to the context).
    pub fn normalize(&self) -> Result<Dec, DecError> {
        let mut d = self.clone().fix()?;
        if d.is_zero() {
            return Ok(Dec {
                neg: d.neg,
                coef: BigUint::zero(),
                exp: 0,
            });
        }
        while (&d.coef % 10u32).is_zero() {
            d.coef /= 10u32;
            d.exp += 1;
        }
        Ok(d)
    }

    /// The integer `round(self)` / `int(self)` give (`None` beyond i64).
    pub fn to_i64(&self, mode: Rounding) -> Option<i64> {
        let c = if self.exp >= 0 {
            // 10**19 is past i64.
            if !self.is_zero() && self.adjusted() > 18 {
                return None;
            }
            self.scaled(0)
        } else {
            round_coef(&self.coef, (-self.exp) as u64, self.neg, mode)
        };
        let v = c.to_i64()?;
        Some(if self.neg { -v } else { v })
    }

    /// CPython's `str(Decimal)` (to-scientific-string).
    pub fn to_sci_string(&self) -> String {
        let c = self.coef.to_str_radix(10);
        let left = self.exp + c.len() as i64;
        let dot = if self.exp <= 0 && left > -6 { left } else { 1 };
        let (int_part, frac_part) = if dot <= 0 {
            (
                "0".to_owned(),
                format!(".{}{c}", "0".repeat((-dot) as usize)),
            )
        } else if dot as usize >= c.len() {
            (
                format!("{c}{}", "0".repeat(dot as usize - c.len())),
                String::new(),
            )
        } else {
            (
                c[..dot as usize].to_owned(),
                format!(".{}", &c[dot as usize..]),
            )
        };
        let exp = if left == dot {
            String::new()
        } else {
            format!("E{:+}", left - dot)
        };
        format!(
            "{}{int_part}{frac_part}{exp}",
            if self.neg { "-" } else { "" }
        )
    }

    /// `format(self, '.Nf')`: rounded half to even, never in exponent form.
    pub fn format_fixed(&self, places: usize) -> String {
        let q = Dec {
            neg: self.neg,
            coef: if -(places as i64) <= self.exp {
                self.scaled(-(places as i64))
            } else {
                round_coef(
                    &self.coef,
                    (-(places as i64) - self.exp) as u64,
                    self.neg,
                    Rounding::HalfEven,
                )
            },
            exp: -(places as i64),
        };
        let c = q.coef.to_str_radix(10);
        let c = if c.len() <= places {
            format!("{}{c}", "0".repeat(places + 1 - c.len()))
        } else {
            c
        };
        let (i, f) = c.split_at(c.len() - places);
        let sign = if q.neg { "-" } else { "" };
        if places == 0 {
            format!("{sign}{i}")
        } else {
            format!("{sign}{i}.{f}")
        }
    }

    pub fn to_f64(&self) -> f64 {
        self.to_sci_string().parse().unwrap_or(f64::NAN)
    }

    pub fn one() -> Dec {
        Dec {
            neg: false,
            coef: BigUint::one(),
            exp: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> Dec {
        Dec::parse(s).unwrap()
    }

    #[test]
    fn strings_and_exponents_follow_cpython() {
        assert_eq!(d("1.10").add(&d("2.2")).unwrap().to_sci_string(), "3.30");
        assert_eq!(
            d("1").div(&d("3")).unwrap().to_sci_string(),
            "0.3333333333333333333333333333"
        );
        assert_eq!(d("10").div(&d("4")).unwrap().to_sci_string(), "2.5");
        assert_eq!(d("1E+3").to_sci_string(), "1E+3");
        assert_eq!(d("0.0000001").to_sci_string(), "1E-7");
        assert_eq!(
            Dec::from_f64(0.1).unwrap().to_sci_string(),
            "0.1000000000000000055511151231257827021181583404541015625"
        );
        assert_eq!(
            d("2.675")
                .quantize(-2, Rounding::HalfUp)
                .unwrap()
                .to_sci_string(),
            "2.68"
        );
        assert_eq!(d("-7").divmod(&d("2")).unwrap().0.to_sci_string(), "-3");
        assert_eq!(d("-7").divmod(&d("2")).unwrap().1.to_sci_string(), "-1");
        assert_eq!(d("1.005").format_fixed(2), "1.00");
    }
}
