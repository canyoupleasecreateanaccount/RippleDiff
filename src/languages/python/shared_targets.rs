//! Targets of the calls in functions that are the same in both versions.
//! What the call graph finds for `other.key()` depends on the callers it
//! sees: a new test that compares two objects gives the call a target in
//! one version only. The function did not change by that, so both versions
//! get the same answer.

use ruff_text_size::Ranged;

use super::PythonSnapshot;
use crate::fast::HashMap;

/// The function a callsite id (`b:call:m.f@body[0].value`) is in, and the
/// id without the prefix of its version.
fn function_of(id: &str) -> Option<(&str, &str)> {
    let (_, tail) = id.split_once(':')?;
    let (function, _) = tail.strip_prefix("call:")?.split_once('@')?;
    Some((function, tail))
}

fn text_of<'a>(snap: &'a PythonSnapshot, function: &str) -> Option<&'a str> {
    let (def, _, module) = snap.function(function)?;
    module.text.get(def.range().to_std_range())
}

/// Gives a call that has one target in only one version that target in the
/// other too, when it has the function, and notes the calls whose targets
/// stay different (see `SimEnv::uneven_call`).
pub fn share_call_targets(before: &mut PythonSnapshot, after: &mut PythonSnapshot) {
    let mut alike: HashMap<String, bool> = HashMap::default();
    let mut given: [Vec<(crate::fast::Id, Vec<crate::fast::Id>)>; 2] = Default::default();
    let mut uneven: Vec<String> = Vec::new();
    let sides = [(&*before, &*after), (&*after, &*before)];
    for (side, (one, other)) in sides.into_iter().enumerate() {
        for (id, targets) in &one.call_targets {
            let Some((function, tail)) = function_of(id) else {
                continue;
            };
            let there = format!("{}:{tail}", other.prefix);
            let known = other.call_targets.get(there.as_str());
            if known
                .is_some_and(|k| k.len() == targets.len() && targets.iter().all(|t| k.contains(t)))
            {
                continue;
            }
            let same = match alike.get(function) {
                Some(same) => *same,
                None => {
                    let text = text_of(one, function);
                    let same = text.is_some() && text == text_of(other, function);
                    alike.insert(function.to_owned(), same);
                    same
                }
            };
            if !same {
                continue;
            }
            match (known, targets.as_slice()) {
                (None, [t]) if other.function(t).is_some() => {
                    given[1 - side].push((there.into(), targets.clone()));
                }
                _ => uneven.push(tail.to_owned()),
            }
        }
    }
    for (snap, given) in [&mut *before, &mut *after].into_iter().zip(given) {
        snap.call_targets.extend(given);
        let of = snap.prefix;
        snap.uneven_calls = uneven.iter().map(|tail| format!("{of}:{tail}")).collect();
    }
}
