//! The keys of the containers the inputs of a round were looked up in
//! without success (`HANDLERS[kind]`, `if kind not in KINDS: raise ...`),
//! as the runs saw the containers: also of registries that decorators,
//! hooks and calls fill when a module is imported, and of those an object
//! holds. `tables` reads the keys written in the code before any run.

use std::cell::RefCell;
use std::collections::BTreeMap;

use super::{Dimension, MAX_CHANGED_KEYS, MAX_OTHER_KEYS, Parameter};
use crate::languages::python::value::Value;
use crate::model::{Lookup, SideRun};

/// The keys to try, by the name of the input.
type Keys = BTreeMap<String, Vec<Value>>;

thread_local! {
    /// Of the round explored last on this thread.
    static LAST: RefCell<Keys> = const { RefCell::new(BTreeMap::new()) };
}

/// The keys to try after the round explored last.
pub(super) fn last() -> Keys {
    LAST.with(|l| l.take())
}

/// The lookups of one version of values that some dimensions had.
#[derive(Default)]
struct Seen {
    times: usize,
    /// One of the values was there.
    found: bool,
    /// What was there instead.
    keys: Vec<Value>,
}

/// By the dimensions a value looked up may come from, and the version
/// (before, after).
#[derive(Default)]
pub(super) struct LookedUp(BTreeMap<(Vec<usize>, usize), Seen>);

impl LookedUp {
    /// Takes what the runs of a case looked up, whose inputs are the values
    /// `idx` of the dimensions.
    pub(super) fn note(&mut self, dims: &[Dimension], idx: &[usize], runs: [&SideRun; 2]) {
        for (side, run) in runs.iter().enumerate() {
            for l in &run.lookups {
                let given = dims.iter().zip(idx).enumerate();
                let given = given.filter(|(_, ((_, kind, values), i))| {
                    matches!(*kind, "input" | "field") && alike(&l.key, &values[**i])
                });
                let given: Vec<usize> = given.map(|(d, _)| d).collect();
                if given.is_empty() {
                    self.note_part(dims, idx, side, l);
                    continue;
                }
                let seen = self.0.entry((given, side)).or_default();
                seen.times += 1;
                // Two inputs of one value: only one of them was there.
                let missed = |o: &Lookup| !o.found && o.key.same(&l.key);
                seen.found |= l.found && !run.lookups.iter().any(missed);
                add(&mut seen.keys, &l.keys);
            }
        }
    }

    /// Takes a lookup of a text made from an input and what the code writes
    /// around it (`getattr(self, f"do_{action}")`, `TABLE["on_" + kind]`):
    /// the keys that have the same around them give inputs.
    fn note_part(&mut self, dims: &[Dimension], idx: &[usize], side: usize, l: &Lookup) {
        let Value::Str(key) = &l.key else { return };
        let given = dims.iter().zip(idx).enumerate();
        let given = given.filter_map(|(d, ((_, kind, values), i))| match &values[*i] {
            Value::Str(v) if matches!(*kind, "input" | "field") => Some((d, around(key, v)?)),
            _ => None,
        });
        // The input that is most of it.
        let least = |(_, (start, end)): &(usize, (&str, &str))| start.len() + end.len();
        let Some((d, (start, end))) = given.min_by_key(least) else {
            return;
        };
        let part = |k: &Value| match k {
            Value::Str(k) => (k.strip_prefix(start))
                .and_then(|k| k.strip_suffix(end))
                .filter(|k| !k.is_empty())
                .map(Value::str),
            _ => None,
        };
        let keys: Vec<Value> = l.keys.iter().filter_map(part).collect();
        let seen = self.0.entry((vec![d], side)).or_default();
        seen.times += 1;
        seen.found |= l.found;
        add(&mut seen.keys, &keys);
    }

    /// Keeps what to try next for `last`.
    pub(super) fn keep(self, dims: &[Dimension], params: &[Parameter]) {
        let keys = self.keys(dims, params);
        LAST.with(|l| *l.borrow_mut() = keys);
    }

    /// The keys to try, by the name of the dimension: those one version
    /// alone has, then others.
    fn keys(self, dims: &[Dimension], params: &[Parameter]) -> Keys {
        // A case may give two inputs the same value: the one more lookups
        // fit is the one looked up.
        let mut times: BTreeMap<usize, usize> = BTreeMap::new();
        for ((given, _), seen) in &self.0 {
            for d in given {
                *times.entry(*d).or_default() += seen.times;
            }
        }
        let mut by_dim: BTreeMap<usize, (bool, [Vec<Value>; 2])> = BTreeMap::new();
        for ((given, side), seen) in self.0 {
            let most = given.iter().map(|d| times[d]).max();
            for d in given.iter().filter(|d| Some(times[d]) == most) {
                let (found, keys) = by_dim.entry(*d).or_default();
                *found |= seen.found;
                add(&mut keys[side], &seen.keys);
            }
        }
        let mut out = BTreeMap::new();
        for (d, (found, held)) in by_dim {
            let (name, kind, values) = &dims[d];
            if found {
                continue;
            }
            // An annotated parameter takes values of its type alone.
            let any = *kind == "field" || params.iter().any(|(p, ty, _)| p == name && ty.is_none());
            let fits = |k: &&Value| {
                (any || values.iter().any(|v| v.type_name() == k.type_name()))
                    && !values.iter().any(|v| v.same(k))
            };
            let of = |side: usize, k: &Value| held[side].iter().any(|x| x.same(k));
            let one = [0, 1]
                .into_iter()
                .flat_map(|side| held[side].iter().filter(move |k| !of(1 - side, k)));
            let both = held[1].iter().filter(|k| of(0, k));
            let keys: Vec<Value> = one
                .filter(&fits)
                .take(MAX_CHANGED_KEYS)
                .chain(both.filter(&fits).take(MAX_OTHER_KEYS))
                .cloned()
                .collect();
            if !keys.is_empty() {
                out.insert(name.clone(), keys);
            }
        }
        out
    }
}

/// Adds the keys that are not there yet.
fn add(to: &mut Vec<Value>, keys: &[Value]) {
    // The same container again.
    if to.len() == keys.len() && to.iter().zip(keys).all(|(a, b)| a.same(b)) {
        return;
    }
    for k in keys {
        if !to.iter().any(|x| x.same(k)) {
            to.push(k.clone());
        }
    }
}

/// What `key` has before and after `part`, or after that in lower case.
fn around<'k>(key: &'k str, part: &str) -> Option<(&'k str, &'k str)> {
    let part = part.trim();
    if part.is_empty() || part.len() >= key.len() {
        return None;
    }
    let at = (key.find(part)).or_else(|| key.find(part.to_lowercase().as_str()))?;
    Some((&key[..at], key.get(at + part.len()..)?))
}

/// Whether the value looked up is the input, or a text made of it
/// (`HANDLERS[kind.strip().lower()]`).
fn alike(key: &Value, input: &Value) -> bool {
    match (key, input) {
        (Value::Str(k), Value::Str(v)) => {
            let plain = |s: &str| s.trim().to_lowercase();
            !v.trim().is_empty() && plain(k) == plain(v) || k == v
        }
        _ => key.same(input),
    }
}
