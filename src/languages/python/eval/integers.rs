//! Arguments of builtin and standard-library calls that Python takes as
//! integers: a member of an `IntEnum` is its number there, and an object of
//! the analyzed code what its `__index__` gives.

use super::*;

/// Which arguments a call takes as integers.
#[derive(Clone, Copy)]
enum Places {
    /// The positions from one on, and these keywords.
    From(usize, &'static [&'static str]),
    /// One position, and these keywords.
    At(usize, &'static [&'static str]),
}

const DATE: &[&str] = &["year", "month", "day"];
const TIMES: &[&str] = &[
    "year",
    "month",
    "day",
    "hour",
    "minute",
    "second",
    "microsecond",
];

fn places(name: &str) -> Option<Places> {
    use Places::{At, From};
    if let Some(func) = name.strip_prefix("math.") {
        return Some(match func {
            // Of a container of numbers.
            "prod" | "fsum" | "dist" | "sumprod" => return None,
            _ => From(0, &[]),
        });
    }
    Some(match name {
        "datetime.date" | "date.replace" => From(0, DATE),
        "datetime.datetime" | "datetime.time" | "datetime.replace" => From(0, TIMES),
        "datetime.date.fromordinal" | "datetime.datetime.fromordinal" => At(0, &[]),
        "itertools.islice" => From(1, &[]),
        "itertools.combinations"
        | "itertools.combinations_with_replacement"
        | "itertools.permutations" => At(1, &["r"]),
        "itertools.repeat" => At(1, &["times"]),
        "itertools.product" => At(usize::MAX, &["repeat"]),
        "itertools.count" => From(0, &["start", "step"]),
        "collections.deque" => At(1, &["maxlen"]),
        "str.center" | "str.ljust" | "str.rjust" | "str.zfill" => At(0, &[]),
        "str.expandtabs" => At(0, &["tabsize"]),
        "str.split" | "str.rsplit" => At(1, &["maxsplit"]),
        "str.replace" => At(2, &["count"]),
        "str.find" | "str.rfind" | "str.index" | "str.rindex" | "str.count" | "str.startswith"
        | "str.endswith" => From(1, &[]),
        "range" | "hex" | "oct" | "bin" | "chr" | "slice" => From(0, &[]),
        "round" | "enumerate" | "int" => At(1, &["start", "base", "ndigits"]),
        _ => return None,
    })
}

impl Interp<'_> {
    /// Makes the arguments that `name` takes as integers ones. `false`: an
    /// `__index__` gave a value that is not known.
    pub(super) fn take_ints(
        &mut self,
        name: &str,
        args: &mut [Value],
        kwargs: &mut [(String, Value)],
    ) -> R<bool> {
        // Everything a `timedelta` or a `Decimal` is made of may be a
        // member, not another object.
        if name == "datetime.timedelta" || name == "decimal.Decimal" {
            let given = args.iter_mut().chain(kwargs.iter_mut().map(|(_, v)| v));
            for v in given {
                *v = value::as_index(v).clone();
            }
            return Ok(true);
        }
        let Some(places) = places(name) else {
            return Ok(true);
        };
        let here = |i: usize| match places {
            Places::From(first, _) => i >= first,
            Places::At(only, _) => i == only,
        };
        let (Places::From(_, named) | Places::At(_, named)) = places;
        let by_position = args.iter_mut().enumerate().filter(|(i, _)| here(*i));
        let by_name = kwargs.iter_mut().filter(|(k, _)| named.contains(&&**k));
        for v in by_position.map(|(_, v)| v).chain(by_name.map(|(_, v)| v)) {
            match self.index_of(v.clone())? {
                Some(n) => *v = n,
                None => return Ok(false),
            }
        }
        Ok(true)
    }
    /// Makes the numbers `bytes()` and `bytearray()` are given ones: a size
    /// (`bytes(n)`) or the items of a list (`bytes([n, m])`). `false`: one
    /// is not known.
    pub(super) fn byte_numbers(&mut self, args: &mut [Value]) -> R<bool> {
        let [one] = args else {
            return Ok(true);
        };
        match one {
            Value::Object(_) | Value::Enum(_) if !self.has_method(one, "__bytes__") => {
                match self.index_of(one.clone())? {
                    Some(n) => *one = n,
                    None => return Ok(false),
                }
            }
            Value::List(l) if l.borrow().iter().any(|v| self.has_method(v, "__index__")) => {
                let items = l.borrow().clone();
                let mut ints = Vec::new();
                for v in items {
                    match self.index_of(v)? {
                        Some(v) => ints.push(v),
                        None => return Ok(false),
                    }
                }
                *one = Value::list(ints);
            }
            _ => {}
        }
        Ok(true)
    }
}
