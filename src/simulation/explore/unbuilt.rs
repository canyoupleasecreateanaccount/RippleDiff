//! Inputs whose constructor turns the values made up for it away. A case
//! whose object neither version can build says nothing about the function:
//! once other cases show which values the constructor takes, a last round
//! gives the ones it does not take no more cases.

use super::*;
use crate::model::TypedValue;

/// Values no object was built with, by the name of the input or of the
/// question they answer.
pub(super) type Refused = BTreeMap<String, Vec<TypedValue>>;

/// Whether neither version could build an input of the case.
pub(super) fn neither_built(c: &ExploreCase) -> bool {
    build_failure(&c.before).is_some() && build_failure(&c.after).is_some()
}

/// The values that explain why inputs could not be built: no case with one
/// of them came to the function, and some cases with another value in its
/// place did. The value that explains most of them first, then what is left.
pub(super) fn refused(cases: &[ExploreCase]) -> Refused {
    let mut out = Refused::new();
    let (mut open, built): (Vec<&ExploreCase>, Vec<&ExploreCase>) =
        cases.iter().partition(|c| neither_built(c));
    if built.is_empty() {
        return out;
    }
    // Of an object whose arguments are given one by one, those.
    fn given(c: &ExploreCase) -> impl Iterator<Item = (&String, &TypedValue)> {
        let whole = |name: &str| {
            let part = |f: &String| f.strip_prefix(name).is_some_and(|r| r.starts_with('.'));
            !c.fields.keys().any(part)
        };
        let inputs = c.inputs.iter().filter(move |(name, _)| whole(name));
        inputs.chain(&c.fields).chain(&c.stubs)
    }
    // By name and `repr`.
    let mut came: HashMap<&String, HashSet<&str>> = HashMap::default();
    for (name, v) in built.iter().flat_map(|c| given(c)) {
        came.entry(name).or_default().insert(&v.repr);
    }
    while !open.is_empty() {
        let mut counts: BTreeMap<(&String, &str), (usize, &TypedValue)> = BTreeMap::new();
        for (name, v) in open.iter().flat_map(|c| given(c)) {
            if came.get(name).is_some_and(|all| !all.contains(&*v.repr)) {
                counts.entry((name, &v.repr)).or_insert((0, v)).0 += 1;
            }
        }
        let most = counts.iter().max_by_key(|(_, (n, _))| *n);
        let Some((&(name, repr), &(_, value))) = most else {
            break;
        };
        out.entry(name.clone()).or_default().push(value.clone());
        open.retain(|c| !given(c).any(|(n, v)| n == name && v.repr == repr));
    }
    out
}

/// Leaves the values of `refused` out of the dimensions, as long as others
/// are left. A question no dimension answers gets the other answer.
/// `keeps_last` says which dimensions end with a mark, not a value.
pub(super) fn leave_out(
    dims: &mut Vec<Dimension>,
    refused: &Refused,
    keeps_last: &dyn Fn(usize) -> bool,
) {
    for (d, (name, _, values)) in dims.iter_mut().enumerate() {
        let Some(gone) = refused.get(name) else {
            continue;
        };
        let last = keeps_last(d).then(|| values.pop()).flatten();
        let mut left = values.clone();
        left.retain(|v| !gone.contains(&typed(v)));
        if !left.is_empty() {
            *values = left;
        }
        values.extend(last);
    }
    for (name, gone) in refused {
        let answer = match gone.as_slice() {
            [one] if name.starts_with('?') => match one.repr.as_str() {
                "True" => false,
                "False" => true,
                _ => continue,
            },
            _ => continue,
        };
        if !dims.iter().any(|(n, ..)| n == name) {
            dims.push((name.clone(), "stub", vec![Value::Bool(answer)]));
        }
    }
}

/// Leaves out the cases in which both versions turn an input away with the
/// same error, when the function ran in others.
pub(super) fn drop_refused(best: &mut Exploration) {
    let gone = |c: &ExploreCase| c.same_error && neither_built(c);
    let number = best.cases.iter().filter(|c| gone(c)).count();
    if number == 0 || best.cases.iter().all(neither_built) {
        return;
    }
    let why = (best.cases.iter().filter(|c| gone(c))).find_map(|c| build_failure(&c.after));
    best.cases.retain(|c| {
        let gone = gone(c);
        best.counts.same_error -= u32::from(gone);
        best.counts.external -= u32::from(gone && c.external);
        !gone
    });
    best.notes.push(format!(
        "{number} case(s) left out: neither version makes an object from the values made up for its constructor ({})",
        why.as_deref().unwrap_or("an error")
    ));
}
