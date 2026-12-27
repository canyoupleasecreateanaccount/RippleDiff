//! Cases for changed lines no made-up input came to.
//!
//! Most functions that stop short of the change do so on the shape of an
//! input: a dict without a key the code reads, a number where it reads an
//! attribute. Inputs from outside the analyzed code stand for any value:
//! what is read from them is a further such value, and where the code
//! depends on what one is, the case answers the question itself.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;

use super::ran::{Statements, is_known};
use super::{
    Exploration, ExploreOptions, SPENT, SimEnv, counts_of, explore_rounds, past_deadline,
    past_round_deadline,
};
use crate::languages::python::eval::raising::raised_by;
use crate::languages::python::value::Value;
use crate::model::ExploreCase;

/// Cases added at most, and of them for one statement.
const ADDED: usize = 24;
const EACH: usize = 6;

/// Whether Explore tries all values of the type anyway.
pub(super) fn finite(ty: Option<&str>) -> bool {
    ty.is_some_and(|t| {
        let t = t.strip_prefix("optional:").unwrap_or(t);
        t == "bool"
            || ["enum:", "literal:", "object:", "record:"]
                .iter()
                .any(|p| t.starts_with(p))
    })
}

/// Exceptions of outside calls tried for the changed `except` clauses, and
/// cases added for one of them and one statement.
const RAISED: usize = 4;
const EACH_RAISED: usize = 2;

/// Whether `question` is whether an outside call raises an exception.
pub(super) fn makes_raise(question: &str) -> bool {
    raised_by(question).is_some()
}

/// Whether `call` is known to raise `class`: such a call is tried before
/// the others in the same `try`.
fn is_likely(call: &str, class: &str) -> bool {
    let of_files = ["open()", "os.", "shutil.", "pathlib.", "socket."];
    match class.rsplit('.').next().unwrap_or(class) {
        "ValueError" | "JSONDecodeError" => call.contains("json"),
        "OSError" | "FileNotFoundError" | "PermissionError" | "FileExistsError"
        | "IsADirectoryError" | "NotADirectoryError" => {
            of_files.iter().any(|start| call.starts_with(start))
        }
        "CalledProcessError" | "TimeoutExpired" => call.starts_with("subprocess."),
        _ => false,
    }
}

/// Changed statements no case of `best` with a known outcome came to: runs
/// the entry on inputs that stand for any value, and adds the cases that did.
pub(super) fn the_change(
    before: &dyn SimEnv,
    after: &dyn SimEnv,
    best: &mut Exploration,
    options: &ExploreOptions<'_>,
) -> Result<()> {
    if best.skipped.is_some() || best.cases.is_empty() || past_deadline() || past_round_deadline() {
        return Ok(());
    }
    let entry = best.entry.clone();
    let Some(statements) = Statements::of(&entry, before, after, options.changed) else {
        return Ok(());
    };
    let left = statements.left_by(&best.cases);
    if left.iter().all(BTreeSet::is_empty) {
        return Ok(());
    }
    // What could bring a case to a changed `except` clause, with how the
    // cases that say so were made.
    let mut raises: Vec<(String, bool, bool)> = Vec::new();
    let mut note = |cases: &[ExploreCase], any: bool, unfinished: bool| {
        for question in cases.iter().flat_map(|c| &c.may_raise) {
            if raises.iter().all(|(q, ..)| q != question) {
                raises.push((question.clone(), any, unfinished));
            }
        }
    };
    note(&best.cases, false, false);
    // With a constructor that goes on after what fails in it, for a method.
    let method = before.is_method(&entry) || after.is_method(&entry);
    for unfinished in [false, true] {
        if unfinished && (!method || past_deadline() || past_round_deadline()) {
            break;
        }
        SPENT.with(|s| s.set(0));
        let any = ExploreOptions {
            any_inputs: true,
            untyped_as_objects: true,
            unfinished,
            preferred: &[],
            ..*options
        };
        let next = explore_rounds(before, after, &entry, &any)?;
        note(&next.cases, true, unfinished);
        let came = these(next.cases, &left, EACH);
        if came.is_empty() {
            continue;
        }
        best.notes.push(format!(
            "no made-up input came to {}; {} case(s) with inputs that stand for any value did",
            if left.iter().map(BTreeSet::len).sum::<usize>() == statements.len() {
                "a changed line"
            } else {
                "some of the changed lines"
            },
            came.len()
        ));
        best.cases.extend(came);
        best.counts = counts_of(&best.cases);
        break;
    }
    let mut left = statements.left_by(&best.cases);
    for (left, env) in left.iter_mut().zip([before, after]) {
        left.retain(|n| env.changed_code().is_some_and(|c| c.handled.contains(n)));
    }
    if left.iter().all(BTreeSet::is_empty) {
        return Ok(());
    }
    // One question of each exception first.
    raises.sort_by_key(|(q, ..)| !raised_by(q).is_some_and(|(call, class)| is_likely(call, class)));
    let mut of_class: BTreeMap<String, usize> = BTreeMap::new();
    let mut in_turn: Vec<_> = (raises.into_iter())
        .filter_map(|(question, any, unfinished)| {
            let turn = of_class
                .entry(raised_by(&question)?.1.to_owned())
                .or_default();
            *turn += 1;
            Some((*turn, question, any, unfinished))
        })
        .collect();
    in_turn.sort_by_key(|(turn, ..)| *turn);
    let mut added = 0;
    for (_, question, any, unfinished) in in_turn.into_iter().take(RAISED) {
        if past_deadline() || past_round_deadline() {
            break;
        }
        SPENT.with(|s| s.set(0));
        let mut stubs = options.fixed_stubs.clone();
        stubs.insert(question, Value::Bool(true));
        let raising = ExploreOptions {
            fixed_stubs: &stubs,
            any_inputs: any,
            untyped_as_objects: any || options.untyped_as_objects,
            unfinished,
            preferred: &[],
            ..*options
        };
        let next = explore_rounds(before, after, &entry, &raising)?;
        let came = these(next.cases, &left, EACH_RAISED);
        added += came.len();
        best.cases.extend(came);
    }
    if added > 0 {
        best.notes.push(format!(
            "a changed `except` clause was not reached until a call outside the analyzed code raises what it catches; {added} case(s) where it does were added"
        ));
        best.counts = counts_of(&best.cases);
    }
    Ok(())
}

/// The cases that came to statements `left`, `each` for each of them, those
/// that show a difference first.
fn these(cases: Vec<ExploreCase>, left: &[BTreeSet<u32>; 2], each: usize) -> Vec<ExploreCase> {
    let mut shown: [BTreeMap<u32, usize>; 2] = Default::default();
    let mut out = Vec::new();
    let differs = |c: &ExploreCase| {
        c.output_changed || c.error_changed || c.branch_changed || c.outside_changed
    };
    let (first, then): (Vec<_>, Vec<_>) = (cases.into_iter())
        .filter(is_known)
        .partition(|c| differs(c));
    for case in first.into_iter().chain(then) {
        let mut adds = false;
        for ((ran, left), shown) in case.changed_ran.iter().zip(left).zip(&mut shown) {
            for n in ran.intersection(left) {
                let times = shown.entry(*n).or_default();
                adds |= *times < each;
                *times += 1;
            }
        }
        if adds {
            out.push(case);
        }
        if out.len() == ADDED {
            break;
        }
    }
    out
}
