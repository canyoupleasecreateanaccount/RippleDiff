//! Cases for changed lines no made-up input came to.
//!
//! Most functions that stop short of the change do so on the shape of an
//! input: a dict without a key the code reads, a number where it reads an
//! attribute. Inputs from outside the analyzed code stand for any value:
//! what is read from them is a further such value, and where the code
//! depends on what one is, the case answers the question itself.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use anyhow::Result;

use super::ran::{Statements, fails_alike, is_known};
use super::towards::{Answers, Towards};
use super::{
    Exploration, ExploreOptions, SPENT, SimEnv, carry_changed, counts_of, explore_rounds,
    extend_share, fails_everywhere, past_deadline, share_used_up,
};
use super::{MethodKind, beside_share, explore_round, method_kind, objects, places};
use crate::languages::python::eval::endless::is_interrupt;
use crate::languages::python::eval::raising::raised_by;
use crate::languages::python::eval::{HAS_ITEMS, SECOND_ITEM, SET_BEFORE, environ, second_item};
use crate::languages::python::value::Value;
use crate::languages::python::way::{Following, Way};
use crate::model::ExploreCase;

/// Cases added at most, and of them for one statement.
const ADDED: usize = 24;
const EACH: usize = 6;

/// Whether Explore tries all values of the type anyway, or builds objects of
/// it (`builds`).
pub(super) fn finite(ty: Option<&str>, builds: impl Fn() -> bool) -> bool {
    ty.is_some_and(|t| {
        let t = t.strip_prefix("optional:").unwrap_or(t);
        let is = |kinds: [&str; 2]| kinds.iter().any(|k| t.starts_with(k));
        t == "bool" || is(["enum:", "literal:"]) || is(["object:", "record:"]) && builds()
    })
}

/// The work left for the cases of this module when the function used up its
/// share before (see [`super::set_share`]).
const FOR_THE_CHANGE: u64 = 100_000;

/// Statements Explore looks for a way to in one turn, and the work a turn may
/// take.
const WAYS: usize = 6;
const FOR_A_WAY: u64 = 50_000;

/// Cases of a round that is there for the few of them that come to a line
/// no other did.
const LOOKING: usize = 16;

/// Exceptions of outside calls tried for the changed `except` clauses, and
/// cases added for one of them and one statement.
const RAISED: usize = 4;
const EACH_RAISED: usize = 2;

/// Whether `question` is whether an outside call raises an exception.
pub(super) fn makes_raise(question: &str) -> bool {
    raised_by(question).is_some()
}

/// Whether `question` is one only a stub answers: a run does not ask it.
pub(super) fn is_given(question: &str) -> bool {
    makes_raise(question) || is_interrupt(question) || question.ends_with(SECOND_ITEM)
}

/// Rounds that set more variables of the environment, and variables set one
/// by one.
pub(super) const VARIABLES: usize = 3;
const ALONE: usize = 4;

/// The questions whether the variables of the environment are set that the
/// cases read and did not find, but for those in `given`.
pub(super) fn not_set(cases: &[ExploreCase], given: &BTreeMap<String, Value>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in cases.iter().flat_map(|c| &c.not_set) {
        let q = environ::question(name);
        if !given.contains_key(&q) && !out.contains(&q) {
            out.push(q);
        }
    }
    out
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

/// Every case of `best` ended with an exception, the same in both versions:
/// what the function does was not seen. The values made up for it may lack
/// what the code reads (`rows[0]["id"]` of a list of texts), or the object
/// is as its constructor leaves it (`self.rows = []`, filled by other
/// methods): runs it on inputs that stand for any value, then with what
/// other code sets, and keeps the round in which some case comes to an end.
pub(super) fn past_failures(
    before: &dyn SimEnv,
    after: &dyn SimEnv,
    best: &mut Exploration,
    options: &ExploreOptions<'_>,
) -> Result<()> {
    let failing = best.counts.same_error as usize;
    if best.skipped.is_some()
        || best.same_code
        || failing * 2 < best.cases.len().max(1)
        || !fails_everywhere(best)
        || super::is_placeholder(after.function(&best.entry).map(|(def, ..)| def))
    {
        return Ok(());
    }
    let entry = best.entry.clone();
    let places = places::state(&entry, &[after, before], false);
    // Objects of the analyzed classes are built at first: what their
    // constructors refuse (`if not isinstance(name, str): raise`) can keep
    // every case from the end.
    for (state, stand_ins) in [(false, false), (true, false), (false, true)] {
        if past_deadline() {
            break;
        }
        if state && places.is_empty() {
            continue;
        }
        SPENT.with(|s| s.set(0));
        let any = ExploreOptions {
            any_inputs: true,
            stand_ins,
            untyped_as_objects: true,
            unfinished: state,
            preferred: &[],
            places: state.then_some(&places).or(options.places),
            ..*options
        };
        let next = beside_share(FOR_A_WAY, || explore_rounds(before, after, &entry, &any))?;
        let tells = |c: &ExploreCase| is_known(c) && !c.same_error;
        if next.skipped.is_some() || !next.cases.iter().any(tells) {
            continue;
        }
        let given: BTreeSet<&str> = (next.cases.iter().flat_map(|c| c.stubs.keys()))
            .filter_map(|k| k.strip_suffix(SET_BEFORE))
            .collect();
        let given = match Vec::from_iter(given).join(", ") {
            given if given.is_empty() => given,
            given => format!(" and with what other code sets in {given}"),
        };
        let why = format!(
            "all {failing} case(s) with made-up inputs ended with the same exception in both versions; run here on inputs that stand for any value{given}"
        );
        let earlier = std::mem::replace(best, next);
        best.notes.push(why);
        carry_changed(best, earlier.cases);
        break;
    }
    Ok(())
}

/// Changed statements no case of `best` with a known outcome came to: runs
/// the entry on inputs that stand for any value, and adds the cases that did.
pub(super) fn the_change(
    before: &dyn SimEnv,
    after: &dyn SimEnv,
    best: &mut Exploration,
    options: &ExploreOptions<'_>,
) -> Result<()> {
    if best.skipped.is_some() || best.cases.is_empty() || past_deadline() {
        return Ok(());
    }
    let entry = best.entry.clone();
    let Some(statements) = Statements::of(&entry, before, after, options.changed) else {
        return Ok(());
    };
    let left = statements.left_by(&best.cases);
    let failing = statements.failing_in(&best.cases);
    if left.iter().chain(&failing).all(BTreeSet::is_empty) {
        return Ok(());
    }
    // What the changed lines do is what the report is for.
    extend_share(FOR_THE_CHANGE);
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
    with_variables(before, after, best, options, &statements, left)?;
    let left = statements.left_by(&best.cases);
    if left.iter().chain(&failing).all(BTreeSet::is_empty) {
        return Ok(());
    }
    // Whether calls of the same outside code had the same answers in the
    // cases with these inputs.
    let mut followed = false;
    // What the code loops over that has one item in them.
    let mut looped = [loops(&best.cases), BTreeSet::new()];
    // With a constructor that goes on after what fails in it, for a method.
    let method = before.is_method(&entry) || after.is_method(&entry);
    for unfinished in [false, true] {
        if unfinished && (!method || past_deadline() || share_used_up()) {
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
        looped[1].extend(loops(&next.cases));
        followed |= next.cases.iter().any(|c| c.followed);
        // Those that do more there than fail come first.
        let (failed, ended): (Vec<_>, Vec<_>) = next.cases.into_iter().partition(fails_alike);
        let mut wanted = left.clone();
        for (wanted, failing) in wanted.iter_mut().zip(&failing) {
            wanted.extend(failing);
        }
        let mut came = these(ended, &wanted, EACH);
        came.extend(these(failed, &still_left(&left, &came), EACH));
        if came.is_empty() {
            continue;
        }
        let new = |c: &&ExploreCase| {
            let mut sides = c.changed_ran.iter().zip(&left);
            sides.any(|(ran, left)| !ran.is_disjoint(left))
        };
        let to_left = came.iter().filter(new).count();
        if to_left > 0 {
            best.notes.push(format!(
                "no made-up input came to {}; {to_left} case(s) with inputs that stand for any value did",
                if left.iter().map(BTreeSet::len).sum::<usize>() == statements.len() {
                    "a changed line"
                } else {
                    "some of the changed lines"
                }
            ));
        }
        if came.len() > to_left {
            best.notes.push(format!(
                "every made-up input that came to a changed line failed there; {} case(s) with inputs that stand for any value did not",
                came.len() - to_left
            ));
        }
        best.cases.extend(came);
        best.counts = counts_of(&best.cases);
        break;
    }
    with_a_way(before, after, best, options, &statements)?;
    with_heirs(before, after, best, options, &statements)?;
    with_state(before, after, best, options, &statements)?;
    with_two_items(before, after, best, options, &statements, looped)?;
    raised(before, after, best, options, &statements, raises)?;
    told_apart(before, after, best, options, &statements, followed)
}

/// The statements in `left` that no case of `came` ran.
fn still_left(left: &[BTreeSet<u32>; 2], came: &[ExploreCase]) -> [BTreeSet<u32>; 2] {
    let mut left = left.clone();
    for case in came {
        for (left, ran) in left.iter_mut().zip(&case.changed_ran) {
            left.retain(|n| !ran.contains(n));
        }
    }
    left
}

/// Looks for answers to the questions about values from outside that lead
/// to the statements no case came to, one statement after the other (see
/// [`Towards`]), and adds the cases that came there.
fn with_a_way(
    before: &dyn SimEnv,
    after: &dyn SimEnv,
    best: &mut Exploration,
    options: &ExploreOptions<'_>,
    statements: &Statements<'_>,
) -> Result<()> {
    let entry = best.entry.clone();
    let method = before.is_method(&entry) || after.is_method(&entry);
    let mut known = Answers::new();
    let (mut added, mut set) = (0, BTreeSet::new());
    // What a constructor and the modules leave, what other code has set for
    // the function itself, and for what it calls.
    let state = |own| places::state(&entry, &[after, before], own);
    let mut last = BTreeSet::from([String::new()]);
    // Then once more with inputs of the classes of the analyzed code that
    // stand for any value too.
    let mut classes = false;
    for (own, build) in [
        (None, true),
        (None, false),
        (Some(true), true),
        (Some(false), true),
        (Some(false), false),
    ] {
        let places = own.map(state).unwrap_or_default();
        if own.is_some() && places.is_empty() || build && places == last || !build && !classes {
            continue;
        }
        let mut tried: BTreeSet<(usize, u32)> = BTreeSet::new();
        // Statements no run came to the end of the way over.
        let mut stuck: BTreeSet<usize> = BTreeSet::new();
        beside_share(FOR_A_WAY, || {
            while tried.len() < WAYS && !past_deadline() && !share_used_up() {
                let left = statements.left_by(&best.cases);
                let next = [(1, after), (0, before)].into_iter().find_map(|(v, env)| {
                    let (def, ..) = env.function(&entry)?;
                    left[v].iter().find_map(|&n| {
                        let way = (!tried.contains(&(v, n)))
                            .then(|| Way::to(def, &|node| statements.is_at(v, n, node)))??;
                        (!stuck.iter().any(|&s| way.passes(s))).then_some((v, n, way))
                    })
                });
                let Some((version, n, way)) = next else {
                    break;
                };
                tried.insert((version, n));
                let way = Rc::new(way);
                for unfinished in [false, true] {
                    if unfinished && !method {
                        break;
                    }
                    SPENT.with(|s| s.set(0));
                    let towards = Towards::new(way.clone(), version, known.clone(), build);
                    let there = ExploreOptions {
                        any_inputs: true,
                        untyped_as_objects: true,
                        unfinished,
                        preferred: &[],
                        towards: Some(&towards),
                        places: own.map(|_| &places).or(options.places),
                        ..*options
                    };
                    let next = {
                        let _following = Following::new(way.clone());
                        let (mut found, mut held) = (Vec::new(), Vec::new());
                        let none = BTreeSet::new();
                        explore_round(
                            before,
                            after,
                            &entry,
                            &there,
                            &none,
                            &[],
                            &mut found,
                            &mut held,
                        )?
                    };
                    classes |= towards.has_objects();
                    let (failed, ended): (Vec<_>, Vec<_>) =
                        next.cases.into_iter().partition(fails_alike);
                    let mut came = these(ended, &left, EACH);
                    came.extend(these(failed, &still_left(&left, &came), EACH));
                    if !came.is_empty() {
                        known = towards.found();
                        added += came.len();
                        let given = came.iter().flat_map(|c| c.stubs.keys());
                        set.extend(
                            given.filter_map(|k| Some(k.strip_suffix(SET_BEFORE)?.to_owned())),
                        );
                        best.cases.extend(came);
                        break;
                    }
                    // The constructor of `self` failed, or not.
                    if towards.furthest() > 0 {
                        stuck.extend(towards.stuck_at());
                        break;
                    }
                }
            }
            Ok::<_, anyhow::Error>(())
        })?;
        last = places;
    }
    if added > 0 {
        let set = Vec::from_iter(set).join(", ");
        best.notes.push(format!(
            "a changed line lies behind conditions on values from outside the analyzed code{}; {added} case(s) with the answers that lead there were added",
            if set.is_empty() { set } else { format!(" and on what other code has set ({set})") }
        ));
        best.counts = counts_of(&best.cases);
    }
    Ok(())
}

/// The outside values the code loops over, and `cases` gave an item.
fn loops(cases: &[ExploreCase]) -> BTreeSet<String> {
    let keys = cases.iter().flat_map(|c| c.stubs.keys());
    keys.filter_map(|k| k.strip_prefix('?')?.strip_suffix(HAS_ITEMS))
        .map(str::to_owned)
        .collect()
}

/// Runs a method on objects of the classes derived from its class that make
/// a difference to it, and adds the cases that came to statements no other
/// did.
fn with_heirs(
    before: &dyn SimEnv,
    after: &dyn SimEnv,
    best: &mut Exploration,
    options: &ExploreOptions<'_>,
    statements: &Statements<'_>,
) -> Result<()> {
    let entry = best.entry.clone();
    let Some(MethodKind::Instance(class)) = method_kind(after, &entry) else {
        return Ok(());
    };
    if options.receiver.is_some() {
        return Ok(());
    }
    let left = statements.left_by(&best.cases);
    if left.iter().all(BTreeSet::is_empty) {
        return Ok(());
    }
    for heir in objects::heirs(&class, &entry, &[after, before]) {
        let left = statements.left_by(&best.cases);
        if left.iter().all(BTreeSet::is_empty) || past_deadline() || share_used_up() {
            break;
        }
        SPENT.with(|s| s.set(0));
        let on_heir = ExploreOptions {
            receiver: Some(&heir),
            any_inputs: true,
            untyped_as_objects: true,
            preferred: &[],
            ..*options
        };
        let next = explore_rounds(before, after, &entry, &on_heir)?;
        let came = these(next.cases, &left, EACH);
        if !came.is_empty() {
            best.notes.push(format!(
                "a changed line was not reached with objects of {class}; {} case(s) with objects of {heir} were added",
                came.len()
            ));
            best.cases.extend(came);
            best.counts = counts_of(&best.cases);
        }
    }
    Ok(())
}

/// Loops over a value from outside run once, for an item that stands for
/// any. Where what an iteration does depends on an earlier one (`if
/// active: …`), gives the values in `looped` (with made-up inputs, and with
/// inputs that stand for any value) a second item.
fn with_two_items(
    before: &dyn SimEnv,
    after: &dyn SimEnv,
    best: &mut Exploration,
    options: &ExploreOptions<'_>,
    statements: &Statements<'_>,
    looped: [BTreeSet<String>; 2],
) -> Result<()> {
    let entry = best.entry.clone();
    for (any, labels) in [false, true].into_iter().zip(looped).rev() {
        let left = statements.left_by(&best.cases);
        if left.iter().all(BTreeSet::is_empty) || past_deadline() || share_used_up() {
            break;
        }
        if labels.is_empty() {
            continue;
        }
        SPENT.with(|s| s.set(0));
        let mut stubs = options.fixed_stubs.clone();
        stubs.extend((labels.iter()).map(|l| (second_item(l), Value::Bool(true))));
        let two = ExploreOptions {
            fixed_stubs: &stubs,
            any_inputs: any,
            untyped_as_objects: any || options.untyped_as_objects,
            preferred: &[],
            ..*options
        };
        let next = explore_rounds(before, after, &entry, &two)?;
        let came = these(next.cases, &left, EACH);
        if !came.is_empty() {
            best.notes.push(format!(
                "a changed line was not reached with one item of what the code loops over; {} case(s) with two were added",
                came.len()
            ));
            best.cases.extend(came);
            best.counts = counts_of(&best.cases);
        }
    }
    Ok(())
}

/// Runs the entry with other values for the attributes and names of modules
/// it reads that other code may have set since the constructor or the module
/// did (see [`places::state`]), and adds the cases that came to statements
/// no other did.
fn with_state(
    before: &dyn SimEnv,
    after: &dyn SimEnv,
    best: &mut Exploration,
    options: &ExploreOptions<'_>,
    statements: &Statements<'_>,
) -> Result<()> {
    let entry = best.entry.clone();
    let mut tried = BTreeSet::new();
    for own in [true, false] {
        let left = statements.left_by(&best.cases);
        if left.iter().all(BTreeSet::is_empty) || past_deadline() || share_used_up() {
            break;
        }
        let places = places::state(&entry, &[after, before], own);
        if places.is_empty() || places == tried {
            continue;
        }
        SPENT.with(|s| s.set(0));
        let set = ExploreOptions {
            places: Some(&places),
            any_inputs: true,
            untyped_as_objects: true,
            unfinished: !own,
            preferred: &[],
            ..*options
        };
        let next = explore_rounds(before, after, &entry, &set)?;
        let came = these(next.cases, &left, EACH);
        if !came.is_empty() {
            let given: BTreeSet<&str> = (came.iter().flat_map(|c| c.stubs.keys()))
                .filter_map(|k| k.strip_suffix(SET_BEFORE))
                .collect();
            best.notes.push(format!(
                "a changed line was not reached with what a constructor or a module leaves in {}; {} case(s) in which other code has set it were added",
                Vec::from_iter(given).join(", "),
                came.len()
            ));
            best.cases.extend(came);
            best.counts = counts_of(&best.cases);
        }
        tried = places;
    }
    Ok(())
}

/// Changed `except` clauses no case came to: adds cases in which one of the
/// outside calls `raises` names (with how the cases that say so were made)
/// raises what the clause catches.
fn raised(
    before: &dyn SimEnv,
    after: &dyn SimEnv,
    best: &mut Exploration,
    options: &ExploreOptions<'_>,
    statements: &Statements<'_>,
    mut raises: Vec<(String, bool, bool)>,
) -> Result<()> {
    let entry = best.entry.clone();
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
    let (mut added, mut body) = (0, false);
    for (_, question, any, unfinished) in in_turn.into_iter().take(RAISED) {
        if past_deadline() || share_used_up() {
            break;
        }
        SPENT.with(|s| s.set(0));
        let mut stubs = options.fixed_stubs.clone();
        let of_body = question.starts_with("?with ");
        stubs.insert(question, Value::Bool(true));
        let raising = ExploreOptions {
            fixed_stubs: &stubs,
            max_cases: options.max_cases.min(LOOKING),
            any_inputs: any,
            untyped_as_objects: any || options.untyped_as_objects,
            unfinished,
            preferred: &[],
            ..*options
        };
        let next = explore_rounds(before, after, &entry, &raising)?;
        let came = these(next.cases, &left, EACH_RAISED);
        body |= of_body && !came.is_empty();
        added += came.len();
        best.cases.extend(came);
    }
    if added > 0 {
        best.notes.push(format!(
            "a changed `except` clause was not reached until {} raises what it catches; {added} case(s) where it does were added",
            if body { "the body of the `with`" } else { "a call outside the analyzed code" }
        ));
        best.counts = counts_of(&best.cases);
    }
    Ok(())
}

/// `if get(a).ok: ... elif get(b).ok:`, where the calls of the same outside
/// code all had the same answers: adds cases in which they differ.
/// `followed`: there are such calls in cases with inputs that stand for any
/// value.
fn told_apart(
    before: &dyn SimEnv,
    after: &dyn SimEnv,
    best: &mut Exploration,
    options: &ExploreOptions<'_>,
    statements: &Statements<'_>,
    followed: bool,
) -> Result<()> {
    let entry = best.entry.clone();
    let own = best.cases.iter().any(|c| c.followed);
    for (any, asked) in [(false, own), (true, followed)] {
        let left = statements.left_by(&best.cases);
        if left.iter().all(BTreeSet::is_empty) || past_deadline() || share_used_up() {
            return Ok(());
        }
        if !asked {
            continue;
        }
        SPENT.with(|s| s.set(0));
        let apart = ExploreOptions {
            apart: true,
            any_inputs: any || options.any_inputs,
            untyped_as_objects: any || options.untyped_as_objects,
            preferred: &[],
            ..*options
        };
        let next = explore_rounds(before, after, &entry, &apart)?;
        let came = these(next.cases, &left, EACH);
        if came.is_empty() {
            continue;
        }
        best.notes.push(format!(
            "a changed line was not reached while calls of the same outside code all had the same answers; {} case(s) in which they differ were added",
            came.len()
        ));
        best.cases.extend(came);
        best.counts = counts_of(&best.cases);
    }
    Ok(())
}

/// Runs the entry with the variables of the environment set that its cases
/// did not find: all of them, more if the code then asks for others, and
/// each one alone. Adds the cases that came to statements `left`, and gives
/// those still left.
fn with_variables(
    before: &dyn SimEnv,
    after: &dyn SimEnv,
    best: &mut Exploration,
    options: &ExploreOptions<'_>,
    statements: &Statements<'_>,
    mut left: [BTreeSet<u32>; 2],
) -> Result<[BTreeSet<u32>; 2]> {
    let given = options.fixed_stubs;
    let first = not_set(&best.cases, given);
    let mut turns: Vec<Vec<String>> = Vec::new();
    if first.len() > 1 {
        turns.extend(first.iter().take(ALONE).map(|q| vec![q.clone()]));
    }
    let mut next_turn = Some(first);
    let mut rounds = 0;
    let mut added = 0;
    let mut set = BTreeSet::new();
    while let Some(questions) = next_turn.take().or_else(|| turns.pop()) {
        if questions.is_empty()
            || left.iter().all(BTreeSet::is_empty)
            || past_deadline()
            || share_used_up()
        {
            break;
        }
        rounds += 1;
        SPENT.with(|s| s.set(0));
        let mut stubs = given.clone();
        stubs.extend(questions.iter().map(|q| (q.clone(), Value::Bool(true))));
        let with_them = ExploreOptions {
            fixed_stubs: &stubs,
            max_cases: options.max_cases.min(LOOKING),
            preferred: &[],
            ..*options
        };
        let next = explore_rounds(before, after, &best.entry, &with_them)?;
        if rounds < VARIABLES {
            let more = not_set(&next.cases, &stubs);
            if !more.is_empty() {
                next_turn = Some(questions.iter().cloned().chain(more).collect());
            }
        }
        let came = these(next.cases, &left, EACH);
        if !came.is_empty() {
            added += came.len();
            set.extend(
                (questions.iter())
                    .filter_map(|q| environ::asked_in(q))
                    .map(str::to_owned),
            );
            best.cases.extend(came);
            left = statements.left_by(&best.cases);
        }
    }
    if added > 0 {
        best.notes.push(format!(
            "a changed line was not reached without variables of the environment; {added} case(s) with {} set were added",
            set.into_iter().collect::<Vec<_>>().join(", ")
        ));
        best.counts = counts_of(&best.cases);
    }
    Ok(left)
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
