//! `decimal.Decimal` in the default context (28 significant digits,
//! ROUND_HALF_EVEN), following CPython's `_pydecimal`: exact coefficients,
//! exponents kept as written (`1.10 + 2.2 == Decimal('3.30')`), and results
//! rounded to the context precision. NaN and Infinity have no digits, and
//! of the arithmetic with them only the common cases are modeled.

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

/// What a decimal without digits is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Special {
    Infinity,
    /// `NaN`.
    Quiet,
    /// `sNaN`, which most operations refuse.
    Signaling,
}

/// A finite decimal: (-1)^neg * coef * 10^exp, unless it is `special`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dec {
    pub neg: bool,
    pub coef: BigUint,
    pub exp: i64,
    pub special: Option<Special>,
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

fn not_with_infinity() -> DecError {
    DecError::Unknown("this operation on Decimal NaN or Infinity is outside the subset".into())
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
            special: None,
        }
    }

    pub fn from_i64(i: i64) -> Dec {
        Dec {
            neg: i < 0,
            coef: BigUint::from(i.unsigned_abs()),
            exp: 0,
            special: None,
        }
    }

    pub fn special(neg: bool, special: Special) -> Dec {
        Dec {
            neg,
            coef: BigUint::zero(),
            exp: 0,
            special: Some(special),
        }
    }

    pub fn is_nan(&self) -> bool {
        matches!(self.special, Some(Special::Quiet | Special::Signaling))
    }

    pub fn is_infinite(&self) -> bool {
        self.special == Some(Special::Infinity)
    }

    /// What an operation with NaN among its operands gives: the first one,
    /// or the error of a signaling one.
    pub fn nan_of(of: &[&Dec]) -> Option<Result<Dec, DecError>> {
        if of.iter().any(|d| d.special == Some(Special::Signaling)) {
            return Some(Err(invalid("InvalidOperation")));
        }
        of.iter().find(|d| d.is_nan()).map(|d| Ok((*d).clone()))
    }

    /// The exact value of a float (`Decimal(0.1)`).
    pub fn from_f64(f: f64) -> Result<Dec, DecError> {
        if !f.is_finite() {
            return Ok(match f.is_nan() {
                true => Dec::special(false, Special::Quiet),
                false => Dec::special(f < 0.0, Special::Infinity),
            });
        }
        if f == 0.0 {
            return Ok(Dec {
                neg: f.is_sign_negative(),
                coef: BigUint::zero(),
                exp: 0,
                special: None,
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
                special: None,
            })
        } else {
            // m * 2^e = m * 5^-e * 10^e
            Ok(Dec {
                neg,
                coef: BigUint::from(m) * BigUint::from(5u32).pow((-e) as u32),
                exp: e,
                special: None,
            })
        }
    }

    /// `Decimal(str)`; syntax errors raise InvalidOperation as in Python.
    pub fn parse(s: &str) -> Result<Dec, DecError> {
        let t = s.trim().replace('_', "");
        let t = t.as_str();
        if t.chars().any(|c| !c.is_ascii() && c.is_numeric()) {
            return Err(DecError::Unknown(
                "this Decimal string is outside the model".into(),
            ));
        }
        if !t.is_ascii() {
            return Err(invalid("ConversionSyntax"));
        }
        let (neg, body) = match t.as_bytes().first() {
            Some(b'-') => (true, &t[1..]),
            Some(b'+') => (false, &t[1..]),
            _ => (false, t),
        };
        let lower = body.to_ascii_lowercase();
        let special = match lower.as_str() {
            "inf" | "infinity" => Some(Special::Infinity),
            "nan" => Some(Special::Quiet),
            "snan" => Some(Special::Signaling),
            _ => None,
        };
        if let Some(special) = special {
            return Ok(Dec::special(neg, special));
        }
        // `NaN123` carries digits.
        if let Some(rest) = lower.trim_start_matches('s').strip_prefix("nan")
            && rest.chars().all(|c| c.is_ascii_digit())
        {
            return Err(DecError::Unknown(
                "a Decimal NaN with digits is outside the model".into(),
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
        Ok(Dec {
            neg,
            coef,
            exp,
            special: None,
        })
    }

    pub fn is_zero(&self) -> bool {
        self.special.is_none() && self.coef.is_zero()
    }

    pub fn adjusted(&self) -> i64 {
        if self.special.is_some() {
            return 0;
        }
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
        if let Some(r) = Dec::nan_of(&[self, o]) {
            return r;
        }
        match (self.is_infinite(), o.is_infinite()) {
            (true, true) if self.neg != o.neg => return Err(invalid("InvalidOperation")),
            (true, _) => return Ok(self.clone()),
            (_, true) => return Ok(o.clone()),
            _ => {}
        }
        let exp = self.exp.min(o.exp);
        if self.is_zero() && o.is_zero() {
            return Dec {
                neg: self.neg && o.neg,
                coef: BigUint::zero(),
                exp,
                special: None,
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
                special: None,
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
                special: None,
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
        Dec {
            neg,
            coef,
            exp,
            special: None,
        }
        .fix()
    }

    pub fn negate(&self) -> Result<Dec, DecError> {
        if let Some(r) = Dec::nan_of(&[self]) {
            return r;
        }
        if self.is_infinite() {
            return Ok(Dec::special(!self.neg, Special::Infinity));
        }
        Dec {
            neg: if self.is_zero() { false } else { !self.neg },
            coef: self.coef.clone(),
            exp: self.exp,
            special: None,
        }
        .fix()
    }

    pub fn abs(&self) -> Result<Dec, DecError> {
        if let Some(r) = Dec::nan_of(&[self]) {
            return r;
        }
        if self.is_infinite() {
            return Ok(Dec::special(false, Special::Infinity));
        }
        Dec {
            neg: false,
            coef: self.coef.clone(),
            exp: self.exp,
            special: None,
        }
        .fix()
    }

    /// Unary plus: rounds to the context and turns -0 into 0.
    pub fn plus(&self) -> Result<Dec, DecError> {
        if let Some(r) = Dec::nan_of(&[self]) {
            return r;
        }
        if self.is_infinite() {
            return Ok(self.clone());
        }
        Dec {
            neg: self.neg && !self.is_zero(),
            coef: self.coef.clone(),
            exp: self.exp,
            special: None,
        }
        .fix()
    }

    pub fn sub(&self, o: &Dec) -> Result<Dec, DecError> {
        if let Some(r) = Dec::nan_of(&[self, o]) {
            return r;
        }
        let neg_o = Dec {
            neg: !o.neg,
            ..o.clone()
        };
        self.add(&neg_o)
    }

    pub fn mul(&self, o: &Dec) -> Result<Dec, DecError> {
        if let Some(r) = Dec::nan_of(&[self, o]) {
            return r;
        }
        if self.is_infinite() || o.is_infinite() {
            return match self.is_zero() || o.is_zero() {
                true => Err(invalid("InvalidOperation")),
                false => Ok(Dec::special(self.neg != o.neg, Special::Infinity)),
            };
        }
        Dec {
            neg: self.neg != o.neg,
            coef: &self.coef * &o.coef,
            exp: self.exp + o.exp,
            special: None,
        }
        .fix()
    }

    pub fn div(&self, o: &Dec) -> Result<Dec, DecError> {
        if let Some(r) = Dec::nan_of(&[self, o]) {
            return r;
        }
        match (self.is_infinite(), o.is_infinite()) {
            (true, true) => return Err(invalid("InvalidOperation")),
            (true, _) => return Ok(Dec::special(self.neg != o.neg, Special::Infinity)),
            (_, true) => return Err(not_with_infinity()),
            _ => {}
        }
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
                special: None,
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
        Dec {
            neg,
            coef,
            exp,
            special: None,
        }
        .fix()
    }

    /// `self ** n` for an integer `n`: the exact power, correctly rounded
    /// to the context precision once (as CPython's decimal).
    pub fn pow_int(&self, n: i64) -> Result<Dec, DecError> {
        if self.special.is_some() {
            return Err(not_with_infinity());
        }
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
            special: None,
        };
        if n > 0 {
            exact.fix()
        } else {
            Dec::one().div(&exact)
        }
    }

    /// `(self // o, self % o)`: the quotient truncates toward zero and the
    /// remainder has the sign of `self`, as for Decimal in CPython.
    pub fn divmod(&self, o: &Dec) -> Result<(Dec, Dec), DecError> {
        if self.special.is_some() || o.special.is_some() {
            return Err(not_with_infinity());
        }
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
                special: None,
            };
            return Ok((
                Dec {
                    neg,
                    coef: BigUint::zero(),
                    exp: 0,
                    special: None,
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
                        special: None,
                    },
                    Dec {
                        neg: self.neg,
                        coef: r,
                        exp: ideal,
                        special: None,
                    }
                    .fix()?,
                ));
            }
        }
        Err(invalid("DivisionImpossible"))
    }

    /// Numeric comparison (`-0 == 0`) of decimals that are not NaN.
    pub fn cmp_value(&self, o: &Dec) -> Ordering {
        let end = |d: &Dec| match (d.is_infinite(), d.neg) {
            (false, _) => 0,
            (true, true) => -1,
            (true, false) => 1,
        };
        if self.is_infinite() || o.is_infinite() {
            return end(self).cmp(&end(o));
        }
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
        if let Some(r) = Dec::nan_of(&[self]) {
            return r;
        }
        if self.is_infinite() {
            return Err(invalid("InvalidOperation"));
        }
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
            special: None,
        })
    }

    /// Strip trailing zeros (after rounding to the context).
    pub fn normalize(&self) -> Result<Dec, DecError> {
        if let Some(r) = Dec::nan_of(&[self]) {
            return r;
        }
        if self.is_infinite() {
            return Ok(self.clone());
        }
        let mut d = self.clone().fix()?;
        if d.is_zero() {
            return Ok(Dec {
                neg: d.neg,
                coef: BigUint::zero(),
                exp: 0,
                special: None,
            });
        }
        while (&d.coef % 10u32).is_zero() {
            d.coef /= 10u32;
            d.exp += 1;
        }
        Ok(d)
    }

    /// `sqrt()`: correctly rounded, with the digits of an exact result.
    pub fn sqrt(&self) -> Result<Dec, DecError> {
        if let Some(r) = Dec::nan_of(&[self]) {
            return r;
        }
        if self.is_zero() {
            return Dec {
                exp: self.exp.div_euclid(2),
                ..self.clone()
            }
            .fix();
        }
        if self.neg {
            return Err(invalid("InvalidOperation"));
        }
        if self.is_infinite() {
            return Ok(self.clone());
        }
        let digits = ndigits(&self.coef) as i64;
        let (mut c, half) = match self.exp.rem_euclid(2) {
            1 => (&self.coef * 10u32, digits / 2 + 1),
            _ => (self.coef.clone(), (digits + 1) / 2),
        };
        let shift = PREC as i64 + 1 - half;
        let mut exact = true;
        if shift >= 0 {
            c *= pow10(2 * shift as u64);
        } else {
            let (q, rest) = c.div_rem(&pow10(2 * (-shift) as u64));
            (c, exact) = (q, rest.is_zero());
        }
        let mut n = c.sqrt();
        let mut exp = self.exp.div_euclid(2) - shift;
        if exact && &n * &n == c {
            if shift >= 0 {
                n /= pow10(shift as u64);
            } else {
                n *= pow10((-shift) as u64);
            }
            exp += shift;
        } else if (&n % 5u32).is_zero() {
            // Not exact: rounding sees that something is left.
            n += 1u32;
        }
        Dec {
            neg: false,
            coef: n,
            exp,
            special: None,
        }
        .fix()
    }

    /// `to_integral_value()`: a decimal without digits after the point.
    pub fn to_integral(&self, mode: Rounding) -> Result<Dec, DecError> {
        if let Some(r) = Dec::nan_of(&[self]) {
            return r;
        }
        if self.special.is_some() || self.exp >= 0 {
            return Ok(self.clone());
        }
        Ok(Dec {
            neg: self.neg,
            coef: round_coef(&self.coef, (-self.exp) as u64, self.neg, mode),
            exp: 0,
            special: None,
        })
    }

    /// `scaleb(n)`.
    pub fn scaled_by(&self, n: i64) -> Result<Dec, DecError> {
        if let Some(r) = Dec::nan_of(&[self]) {
            return r;
        }
        if self.is_infinite() {
            return Ok(self.clone());
        }
        if n.abs() > MAX_EXP {
            return Err(DecError::Unknown(
                "Decimal exponent outside the model".into(),
            ));
        }
        Dec {
            exp: self.exp + n,
            ..self.clone()
        }
        .fix()
    }

    /// The numerator and the denominator of a finite decimal, in lowest
    /// terms.
    pub fn ratio(&self) -> (BigUint, BigUint) {
        if self.exp >= 0 {
            return (self.scaled(0), BigUint::one());
        }
        let below = pow10((-self.exp) as u64);
        let common = self.coef.gcd(&below);
        (&self.coef / &common, below / common)
    }

    /// `format(self, spec)` without the sign and the padding: the digits
    /// before the point, and the rest. `ty`: `e`, `E`, `f`, `F`, `g`, `G` or
    /// `%`; `None` is as `G`.
    pub fn digits(&self, precision: Option<usize>, ty: char) -> (String, String) {
        let mut d = self.clone();
        if ty == '%' {
            d.exp += 2;
        }
        let round_to = |d: &Dec, keep: usize| {
            let n = ndigits(&d.coef);
            let mut out = d.clone();
            if n > keep {
                out.coef = round_coef(&d.coef, (n - keep) as u64, d.neg, Rounding::HalfEven);
                out.exp += (n - keep) as i64;
                if ndigits(&out.coef) > keep {
                    out.coef /= 10u32;
                    out.exp += 1;
                }
            }
            out
        };
        let rescale = |d: &Dec, exp: i64| Dec {
            coef: match exp <= d.exp {
                true => d.scaled(exp),
                false => round_coef(&d.coef, (exp - d.exp) as u64, d.neg, Rounding::HalfEven),
            },
            exp,
            ..d.clone()
        };
        let fixed = matches!(ty, 'f' | 'F' | '%');
        match (precision, ty) {
            (Some(p), 'e' | 'E') => {
                let zero = d.is_zero();
                d = round_to(&d, p + 1);
                // `format(Decimal(1), ".2e")` shows `1.00e+0`.
                let short = (p + 1).saturating_sub(ndigits(&d.coef));
                if !zero && short > 0 {
                    d.coef *= pow10(short as u64);
                    d.exp -= short as i64;
                }
            }
            (Some(p), _) if fixed => d = rescale(&d, -(p as i64)),
            (Some(p), _) if ndigits(&d.coef) > p => d = round_to(&d, p.max(1)),
            _ => {}
        }
        if d.is_zero() && d.exp > 0 && fixed {
            d = rescale(&d, 0);
        }
        let int = d.coef.to_str_radix(10);
        let len = int.len() as i64;
        let left = d.exp + len;
        let dot = match ty {
            'e' | 'E' if d.is_zero() && precision.is_some() => 1 - precision.unwrap_or(0) as i64,
            'e' | 'E' => 1,
            _ if fixed => left,
            _ if d.exp <= 0 && left > -6 => left,
            _ => 1,
        };
        let zeros = |n: i64| "0".repeat(n.max(0) as usize);
        let (whole, part) = if dot < 0 {
            ("0".to_owned(), format!("{}{int}", zeros(-dot)))
        } else if dot > len {
            (format!("{int}{}", zeros(dot - len)), String::new())
        } else {
            let (a, b) = int.split_at(dot as usize);
            let whole = if a.is_empty() { "0" } else { a };
            (whole.to_owned(), b.to_owned())
        };
        let mut rest = match part.is_empty() {
            true => String::new(),
            false => format!(".{part}"),
        };
        let exp = left - dot;
        if exp != 0 || matches!(ty, 'e' | 'E') {
            let e = if matches!(ty, 'e' | 'g') { 'e' } else { 'E' };
            rest.push_str(&format!("{e}{exp:+}"));
        }
        if ty == '%' {
            rest.push('%');
        }
        (whole, rest)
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
        if let Some(special) = self.special {
            let text = match special {
                Special::Infinity => "Infinity",
                Special::Quiet => "NaN",
                Special::Signaling => "sNaN",
            };
            return format!("{}{text}", if self.neg { "-" } else { "" });
        }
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

    pub fn to_f64(&self) -> f64 {
        self.to_sci_string().parse().unwrap_or(f64::NAN)
    }

    pub fn one() -> Dec {
        Dec {
            neg: false,
            coef: BigUint::one(),
            exp: 0,
            special: None,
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
        let digits = |s: &str, p, ty| {
            let (whole, rest) = d(s).digits(p, ty);
            format!("{whole}{rest}")
        };
        assert_eq!(digits("1.005", Some(2), 'f'), "1.00");
        assert_eq!(digits("1", Some(2), 'e'), "1.00e+0");
        assert_eq!(digits("0", Some(2), 'e'), "0.00e+2");
        assert_eq!(digits("1E+3", None, 'f'), "1000");
        assert_eq!(digits("1E+3", None, 'G'), "1E+3");
        assert_eq!(digits("0.125", Some(0), '%'), "12%");
        assert_eq!(
            d("2").sqrt().unwrap().to_sci_string(),
            "1.414213562373095048801688724"
        );
        assert_eq!(d("2.25").sqrt().unwrap().to_sci_string(), "1.5");
    }

    #[test]
    fn special_values_have_no_digits() {
        let (inf, nan) = (d("-inf"), d("NaN"));
        assert_eq!(inf.to_sci_string(), "-Infinity");
        assert_eq!(inf.add(&d("1")).unwrap(), inf);
        assert!(inf.add(&d("inf")).is_err());
        assert!(nan.add(&inf).unwrap().is_nan());
        assert!(d("sNaN").add(&inf).is_err());
        assert_eq!(inf.cmp_value(&d("-1E+9")), Ordering::Less);
        assert!(!inf.is_zero() && !nan.is_zero());
    }
}
