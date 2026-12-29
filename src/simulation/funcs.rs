//! Results that hold functions (a decorator's wrapper, a closure, a bound
//! method): Python compares functions by identity, so the two versions'
//! are never equal. They behave the same when called, though, if the code
//! they can run is unchanged and what they captured is equal. This module
//! decides that conservatively: `Some(true)` only when it holds, `None`
//! when it cannot tell.

use crate::fast::{HashMap, HashSet};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{Expr, Stmt};
use ruff_text_size::Ranged;

use super::outside;
use crate::languages::python::eval::orders::Order;
use facts::{Facts, Target};

mod code;
mod facts;
mod import_runs;

use crate::languages::python::enums;
use crate::languages::python::eval::{self, CELL_KEY, READ_KEY, SimEnv, bound_as};
use crate::languages::python::privates::symbol_in;
use crate::languages::python::value::{self, FuncVal, Value};
pub(crate) use code::{
    ChangedMembers, Code, SameCode, definition_code, reads_descriptions, same_code,
};

/// What a run left in the module-level names and class attributes it read
/// or set, by full symbol (`None`: not known), and in the variables its
/// closures share ([`CELL_KEY`] and their number).
pub type State = HashMap<String, Option<Value>>;

/// Whether `x` (a before result) and `y` (an after result) behave the same:
/// `Ok(false)` only when plain data in them differs, `Err` when that is
/// not known, with the change that leaves it open when one was found.
pub fn same_behavior(
    x: &Value,
    y: &Value,
    before: &dyn SimEnv,
    after: &dyn SimEnv,
    states: (&State, &State),
) -> Result<bool, Unproven> {
    let mut cx = Cx::new(before, after, states);
    cx.returned = true;
    cx.same(x, y, 0).ok_or_else(|| Unproven {
        outside: cx.outside.or_else(|| match &cx.cause {
            Some(Cause::Changed(code)) => Some(outside::returned(code)),
            Some(Cause::Values(what)) => Some(format!(
                "returns code that uses other values: {what} differs"
            )),
            _ => None,
        }),
        cause: cx.cause.map(|c| c.to_string()),
    })
}

/// Why two results cannot be shown to be the same.
#[derive(Debug, Clone, Default)]
pub struct Unproven {
    /// The change, or the values, that leave it open.
    pub cause: Option<String>,
    /// How the versions surely use code outside the repository differently,
    /// where that is what leaves it open: another call, other arguments,
    /// another value read.
    pub outside: Option<String>,
}

/// Whether two runs got the values from outside the analyzed code that
/// their results `x` (before) and `y` (after) hold after the same outside
/// calls, in the same order (`None` log: a run got more than it keeps).
///
/// Only what a run did outside up to the last access that concerns a
/// held value counts: the call that gave it, those that gave what it was
/// read from, and calls made on it later (`data.pop(k)` changes it). An
/// outside call made after that cannot change what the run already got
/// (`requests.get(url).json()`, then a new `requests.post(...)` that logs
/// the result). Calls that only read (see [`changes_outside`]) are left
/// out of the comparison. The error names the first calls that differ.
pub fn same_outside_accesses(
    b: Option<&[Value]>,
    a: Option<&[Value]>,
    x: &Value,
    y: &Value,
    before: &dyn SimEnv,
    after: &dyn SimEnv,
    states: (&State, &State),
) -> Result<(), Unproven> {
    let (Some(b), Some(a)) = (b, a) else {
        return Err(Unproven::default());
    };
    let mut cx = Cx::new(before, after, states);
    let (b, a) = (&b[..relevant_prefix(b, x)], &a[..relevant_prefix(a, y)]);
    let (b, a): (Vec<&Value>, Vec<&Value>) = (
        b.iter().filter(|v| changes_outside(v)).collect(),
        a.iter().filter(|v| changes_outside(v)).collect(),
    );
    for (x, y) in b.iter().zip(&a) {
        cx.cause = None;
        if cx.same(x, y, 0) != Some(true) {
            let cause = match cx.cause {
                Some(cause) => cause.to_string(),
                None => format!("{x} in one version, {y} in the other"),
            };
            return Err(Unproven {
                cause: Some(cause),
                outside: cx.outside,
            });
        }
    }
    let more = |side: &str, v: &Value| {
        let label = match v {
            Value::Object(o) => value::placeholder_label(&o.class).to_owned(),
            other => other.to_string(),
        };
        Err(Unproven {
            cause: Some(format!("{v} {side}")),
            outside: Some(format!("uses {} {side}", outside::fit(&label))),
        })
    };
    match (b.get(a.len()), a.get(b.len())) {
        (None, None) => Ok(()),
        (Some(v), _) => more("only before the change", v),
        (_, Some(v)) => more("only after the change", v),
    }
}

/// A call a stub answered.
#[derive(Clone)]
pub struct Stubbed {
    /// The function.
    pub callee: String,
    /// The call as shown.
    pub shown: String,
    pub args: Vec<Option<Value>>,
}

/// Whether two results hold other values from outside, by the names these
/// have, and nothing else that is not known: no code, no attribute without
/// a known value, no value made from one that is not known.
pub fn other_outside_values(x: &Value, y: &Value) -> bool {
    let names = |v: &Value| -> Vec<String> {
        let held = value::held_externals(v);
        let label = |v: &Value| match v {
            Value::Object(o) => value::placeholder_label(&o.class).to_owned(),
            other => other.to_string(),
        };
        held.iter().map(label).collect()
    };
    let (b, a) = (names(x), names(y));
    let unknown = |n: &String| n.contains(value::UNKNOWN_ARGUMENT);
    let open = |v: &Value| holds_code(v) || value::holds_unknown_attr(v);
    b != a && !b.iter().chain(&a).any(unknown) && !open(x) && !open(y)
}

/// The questions a run got an answer to, each with the values it is about,
/// and the values it got from outside the analyzed code.
type Asked<'a> = (&'a [(String, Vec<String>)], Option<&'a [Value]>);

/// A question both runs took the same answer to, about a value that a class
/// outside the analyzed code gives for an object of the analyzed code
/// (`panel["title"]`, `photo == x` where `Photo` has a base outside), when
/// that object holds other values in each version: what it gives for one
/// says nothing about the other. `None` when there is none, or it is not
/// known.
pub fn asked_of_others(
    (questions_b, log_b): Asked<'_>,
    (questions_a, log_a): Asked<'_>,
    before: &dyn SimEnv,
    after: &dyn SimEnv,
    states: (&State, &State),
) -> Option<String> {
    let (log_b, log_a) = log_b.zip(log_a)?;
    let own = |v: &Value| matches!(v, Value::Object(o) if !value::is_placeholder(&o.class));
    // Those values, by their names in questions, with the objects.
    let held = |log: &[Value]| -> Vec<(String, Vec<Value>)> {
        log.iter()
            .filter_map(|v| {
                let Value::Object(o) = v else { return None };
                match value::opaque_args(o)? {
                    Value::Tuple(args) if args.iter().any(own) => {
                        Some((value::question_label(o), args.to_vec()))
                    }
                    _ => None,
                }
            })
            .collect()
    };
    let (held_b, held_a) = (held(log_b), held(log_a));
    if held_b.is_empty() || held_a.is_empty() {
        return None;
    }
    let differ = |b: &[Value], a: &[Value]| {
        b.len() == a.len()
            && (b.iter().zip(a)).any(|(x, y)| {
                own(x) && matches!(same_behavior(x, y, before, after, states), Ok(false))
            })
    };
    let both = (questions_b.iter()).filter(|q| questions_a.contains(q));
    both.take(MAX_ASKED).find_map(|(key, _)| {
        let asked = key.strip_prefix('?').unwrap_or(key);
        let of = |held: &'_ [(String, Vec<Value>)], label: &str| -> Vec<Vec<Value>> {
            let named = held.iter().filter(|(l, _)| l == label);
            named.map(|(_, args)| args.clone()).collect()
        };
        let labels: BTreeSet<&String> = (held_b.iter())
            .map(|(label, _)| label)
            .filter(|label| names(asked, label))
            .collect();
        labels.into_iter().find_map(|label| {
            let (b, a) = (of(&held_b, label), of(&held_a, label));
            // One of an object like none of the other version.
            let x = b.iter().find(|x| a.iter().all(|y| differ(x, y)));
            let y = a.iter().find(|y| b.iter().all(|x| differ(x, y)));
            if a.is_empty() || x.or(y).is_none() {
                return None;
            }
            let (x, y) = (x.unwrap_or(&b[0]), y.unwrap_or(&a[0]));
            outside::asked_of_other(asked, x, y)
        })
    })
}

/// Whether the question `asked` names the value `label` (and not just
/// one whose name starts or ends the same).
fn names(asked: &str, label: &str) -> bool {
    let part = |c: char| c.is_alphanumeric() || c == '_';
    asked.match_indices(label).any(|(at, _)| {
        !asked[..at].ends_with(|c: char| part(c) || c == '.')
            && !asked[at + label.len()..].starts_with(|c: char| part(c) || c == '#')
    })
}

/// The questions of a run that [`asked_of_others`] looks at.
const MAX_ASKED: usize = 64;

/// What one of the runs that gave the same did outside the analyzed code
/// and the other did not: a call whose result nothing used (`requests.post`
/// with another body), or one a stub gave the result of. `None`: nothing,
/// or it is not known. `log` as in [`same_outside_accesses`]; `stubbed`
/// are the calls stubs answered. Also the same calls, where they were
/// given a function or a class whose code changed, or objects with other
/// values, and what the functions that `stopped` before their end got.
pub fn other_deeds(
    (log_b, stubbed_b, stopped_b): Deeds<'_>,
    (log_a, stubbed_a, stopped_a): Deeds<'_>,
    (before, after): (&dyn SimEnv, &dyn SimEnv),
    states: (&State, &State),
) -> Option<String> {
    let deeds = |log: &[Value]| -> Vec<(String, Value)> {
        log.iter()
            .filter(|v| outside_name(v).is_some() && changes_outside(v))
            .filter_map(|v| match v {
                Value::Object(o) => {
                    Some((value::placeholder_label(&o.class).to_owned(), v.clone()))
                }
                _ => None,
            })
            // Attributes and items read are no deeds.
            .filter(|(n, _)| outside::ends_in_call(n))
            .filter(|(n, _)| !LOGGERS.iter().any(|l| n.starts_with(l)))
            .collect()
    };
    let names = |d: &[(String, Value)]| d.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>();
    let logs = log_b.zip(log_a).map(|(b, a)| (deeds(b), deeds(a)));
    if let Some((b, a)) = &logs
        && let Some(text) = outside::calls_differ(&names(b), &names(a))
    {
        return Some(text);
    }
    let own = |f: &str| before.function(f).is_some() || after.function(f).is_some();
    let made = |stubbed: &'_ [Stubbed], own_ones: bool| -> Vec<Stubbed> {
        stubbed
            .iter()
            .filter(|c| {
                own(&c.callee) == own_ones && !c.shown.is_empty() && call_changes_outside(&c.callee)
            })
            .cloned()
            .collect()
    };
    let of = |stubbed: &[Stubbed], own_ones: bool| -> Vec<String> {
        let shown = |c: Stubbed| c.shown;
        made(stubbed, own_ones).into_iter().map(shown).collect()
    };
    let (b, a) = (of(stubbed_b, false), of(stubbed_a, false));
    if let Some(text) = outside::calls_differ(&b, &a) {
        return Some(text);
    }
    // A function of the analyzed code whose run stopped: only one that
    // both runs call as often tells something by its arguments.
    let (b, a) = (of(stubbed_b, true), of(stubbed_a, true));
    let head = |n: &str| n.split('(').next().unwrap_or(n).to_owned();
    let names: BTreeSet<String> = b.iter().map(|n| head(n)).collect();
    names
        .iter()
        .find_map(|f| {
            let of = |v: &[String]| -> Vec<String> {
                v.iter().filter(|n| head(n) == *f).cloned().collect()
            };
            let (b, a) = (of(&b), of(&a));
            (b.len() == a.len())
                .then(|| outside::calls_differ(&b, &a))
                .flatten()
        })
        .or_else(|| {
            let mut cx = Cx::new(before, after, states);
            let (b, a) = logs.unwrap_or_default();
            let logged = b.iter().zip(&a).filter(|(b, a)| b.0 == a.0);
            for ((_, x), (_, y)) in logged {
                if let (Value::Object(o), Value::Object(p)) = (x, y)
                    && let (Some(b), Some(a)) = (value::opaque_args(o), value::opaque_args(p))
                {
                    let call = value::placeholder_label(&o.class);
                    if CLASS_MAKERS.iter().any(|m| call.starts_with(m)) {
                        continue;
                    }
                    if let Some(code) = cx.changed_code(&b, &a) {
                        return Some(outside::given_to(call, &code));
                    }
                    if cx.other_values(&b, &a) {
                        return Some(outside::given_other(call, &[b], &[a]));
                    }
                }
            }
            let (b, a) = (made(stubbed_b, false), made(stubbed_a, false));
            for (x, y) in b.iter().zip(&a).filter(|(x, y)| x.shown == y.shown) {
                for (b, a) in x.args.iter().zip(&y.args) {
                    let (Some(b), Some(a)) = (b, a) else { continue };
                    if let Some(code) = cx.changed_code(b, a) {
                        return Some(outside::given_to(&x.shown, &code));
                    }
                    if cx.other_values(b, a) {
                        let (b, a) = (std::slice::from_ref(b), std::slice::from_ref(a));
                        return Some(outside::given_other(&x.shown, b, a));
                    }
                }
            }
            // Functions that are the same in both versions.
            let kept = |c: &'_ eval::StoppedCall| -> Option<Vec<Value>> {
                let given = c.given.as_ref()?;
                let whole =
                    matches!(given.first(), Some(Value::Str(s)) if s.starts_with(value::RESULT_OF));
                (whole && !c.symbol.is_empty()).then(|| given.clone())
            };
            for (x, y) in stopped_b.iter().zip(stopped_a) {
                if x.symbol != y.symbol {
                    break;
                }
                if let (Some(b), Some(a)) = (kept(x), kept(y))
                    && b.len() == a.len()
                    && b.iter().zip(&a).any(|(b, a)| cx.other_values(b, a))
                {
                    return Some(outside::given_other(&x.symbol, &b, &a));
                }
            }
            None
        })
}

/// How only one of two runs with the same result put the items of outside
/// values in an order (`sorted(rows)`), or each in another one: with one
/// item that stands for all of them, the results do not show it.
pub fn orders_differ(
    b: &[Order],
    a: &[Order],
    before: &dyn SimEnv,
    after: &dyn SimEnv,
    states: (&State, &State),
) -> Option<String> {
    if b.is_empty() && a.is_empty() {
        return None;
    }
    // Not known to be the same: other names tell other values.
    let alike = |x: &Value, y: &Value| match Cx::new(before, after, states).same(x, y, 0) {
        Some(same) => same,
        None => x.to_string() == y.to_string(),
    };
    let may_be_same = |x: &Order, y: &Order| {
        x.how == y.how
            && x.reverse == y.reverse
            && alike(&x.item, &y.item)
            && match (&x.key, &y.key) {
                (None, None) => true,
                (Some(k), Some(l)) => alike(k, l),
                _ => false,
            }
    };
    let only_b = b.iter().find(|x| !a.iter().any(|y| may_be_same(x, y)));
    let only_a = a.iter().find(|y| !b.iter().any(|x| may_be_same(x, y)));
    let index = |o: &Order| o.how.starts_with('[');
    let shown = |o: &Order| {
        let items = outside::fit(&o.item.to_string())
            .replace("[*]", "")
            .replace("[*2]", "");
        if index(o) {
            return format!("{items}{}", o.how);
        }
        let key = o.key.as_ref().map(|k| {
            let k = outside::fit(&k.to_string());
            format!(", key: {k}")
        });
        let reverse = if o.reverse { ", reverse=True" } else { "" };
        format!("{}({items}{}{reverse})", o.how, key.unwrap_or_default())
    };
    match (only_b, only_a) {
        (Some(x), Some(y)) if index(x) == index(y) => {
            Some(outside::sides("orders items by", &shown(x), &shown(y)))
        }
        (Some(x), _) if !index(x) => Some(format!(
            "orders items by {} only before the change",
            shown(x)
        )),
        (_, Some(y)) if !index(y) => Some(format!(
            "orders items by {} only after the change",
            shown(y)
        )),
        _ => None,
    }
}

/// What a run did outside the analyzed code: see [`other_deeds`].
type Deeds<'a> = (Option<&'a [Value]>, &'a [Stubbed], &'a [eval::StoppedCall]);

/// The runs of functions that stopped before their end, and the values
/// given to outside calls that are not known.
type Unfollowed<'a> = (
    Option<&'a [Value]>,
    &'a [eval::StoppedCall],
    &'a BTreeMap<String, String>,
);

/// Why two runs that gave the same may still differ in what they do outside
/// the analyzed code, or in the exception they raise: a function they call
/// stopped before its end, and its code or what it was given is not shown
/// to be the same in both versions, or an outside call was given a value
/// that is not known.
pub fn open_deeds(
    (log_b, stopped_b, unknown_b): Unfollowed<'_>,
    (log_a, stopped_a, unknown_a): Unfollowed<'_>,
    (before, after): (&dyn SimEnv, &dyn SimEnv),
    states: (&State, &State),
) -> Option<String> {
    let mut cx = Cx::new(before, after, states);
    let told = |c: &eval::StoppedCall, more: &str| {
        let why = root_reason(&c.why);
        match c.symbol.as_str() {
            "" => format!("many functions stopped before finishing ({why})"),
            f => format!(
                "{f} stopped before finishing ({why}), so what it does after that is not known{more}"
            ),
        }
    };
    let library = |f: &str| crate::languages::python::library::module_of(f).is_some();
    for i in 0..stopped_b.len().max(stopped_a.len()) {
        let (b, a) = match (stopped_b.get(i), stopped_a.get(i)) {
            (Some(b), Some(a)) if b.symbol == a.symbol => (b, a),
            (Some(c), _) => return Some(told(c, "")),
            (None, c) => return Some(told(c?, "")),
        };
        if b.symbol.is_empty() {
            return Some(told(a, ""));
        }
        // What the run changed that it reads is among what it is given.
        let whole = [b, a].iter().all(|c| {
            let first = c.given.as_ref().and_then(|g| g.first());
            matches!(first, Some(Value::Str(s)) if s.starts_with(value::RESULT_OF))
        });
        cx.within = cx.names_for(&b.symbol);
        let same_code =
            library(&b.symbol) || cx.within.is_some() && whole || cx.code_unchanged(&b.symbol);
        if !same_code {
            return Some(told(a, ""));
        }
        let same = b
            .given
            .as_ref()
            .zip(a.given.as_ref())
            .is_some_and(|(b, a)| {
                b.len() == a.len() && b.iter().zip(a).all(|(x, y)| cx.same(x, y, 0) == Some(true))
            });
        if !same {
            return Some(told(a, " for the values it is given"));
        }
    }
    for (log, whys) in [(log_b, unknown_b), (log_a, unknown_a)] {
        for v in log
            .unwrap_or_default()
            .iter()
            .filter(|v| changes_outside(v))
        {
            let Value::Object(o) = v else { continue };
            let label = value::placeholder_label(&o.class);
            if let Some(why) = whys.get(label)
                && outside::ends_in_call(label)
                && !LOGGERS.iter().any(|l| label.starts_with(l))
            {
                let why = root_reason(why);
                return Some(format!(
                    "{} is given a value that is not known ({why})",
                    outside::fit(label)
                ));
            }
        }
    }
    None
}

/// The first cause a reason names, without the functions it stopped on the
/// way.
fn root_reason(why: &str) -> &str {
    let why = why
        .rsplit_once("first unknown value: ")
        .map_or(why, |(_, w)| w.strip_suffix(')').unwrap_or(w));
    if why.is_empty() { "unknown" } else { why }
}

/// Calls that add methods to the class they get and run none of it: that
/// its other methods changed is nothing they can tell.
const CLASS_MAKERS: [&str; 4] = [
    "dataclasses.dataclass(",
    "functools.total_ordering(",
    "typing.final(",
    "typing.runtime_checkable(",
];

/// Loggers from outside the standard library: what the versions log is not
/// compared, as with `logging`.
const LOGGERS: &[&str] = &["loguru.", "structlog.", "logbook."];

/// How much of a run's outside log concerns the outside values `result`
/// holds: up to the last entry that gave one of them, one they were read
/// from, or a call or read made on one. The whole log when a held value
/// is not in it (it came from elsewhere, so its history is not known).
fn relevant_prefix(log: &[Value], result: &Value) -> usize {
    let held = value::held_externals(result);
    if held.is_empty() {
        return log.len();
    }
    let names: Vec<String> = held.iter().filter_map(outside_name).collect();
    if names.len() < held.len() {
        return log.len();
    }
    let related = |entry: &str, name: &str| {
        let below = |long: &str, short: &str| {
            long.strip_prefix(short)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(['.', '[']))
        };
        below(entry, name) || below(name, entry)
    };
    let mut found = vec![false; held.len()];
    let mut end = 0;
    for (i, entry) in log.iter().enumerate() {
        let entry_name = outside_name(entry);
        for (k, (v, name)) in held.iter().zip(&names).enumerate() {
            let same = value::same_object(entry, v);
            if same || entry_name.as_deref().is_some_and(|e| related(e, name)) {
                end = i + 1;
                found[k] |= same || entry_name.as_deref() == Some(name.as_str());
            }
        }
    }
    if found.iter().all(|f| *f) {
        end
    } else {
        log.len()
    }
}

/// Whether a run that returned (`returning`, its log of outside values)
/// called no outside code that the run of the other version, which raised,
/// had not called before in the same way: an exception that such a call may
/// raise would end both runs. Attributes read are not calls. The error
/// names the first call that differs, where that is known.
pub fn calls_shared(
    returning: Option<Vec<Value>>,
    raising: Option<Vec<Value>>,
    before: &dyn SimEnv,
    after: &dyn SimEnv,
    states: (&State, &State),
    returning_first: bool,
) -> Result<(), Option<String>> {
    let (Some(r), Some(e)) = (returning, raising) else {
        return Err(None);
    };
    let read = |v: &&Value| {
        outside_name(v).is_some_and(|n| {
            n.rsplit_once('.').is_some_and(|(_, last)| {
                !last.is_empty() && last.chars().all(|c| c.is_alphanumeric() || c == '_')
            })
        })
    };
    let calls = |log: Vec<Value>| -> Vec<Value> { log.into_iter().filter(|v| !read(&v)).collect() };
    let (r, e) = (calls(r), calls(e));
    for (x, y) in r.iter().zip(&e) {
        let (x, y) = if returning_first { (x, y) } else { (y, x) };
        let mut cx = Cx::new(before, after, states);
        if cx.same(x, y, 0) != Some(true) {
            return Err(cx.outside);
        }
    }
    let Some(v) = r.get(e.len()) else {
        return Ok(());
    };
    let side = if returning_first { "before" } else { "after" };
    Err(match v {
        Value::Object(o) => {
            let label = value::placeholder_label(&o.class);
            Some(format!(
                "uses {} only {side} the change",
                outside::fit(label)
            ))
        }
        _ => None,
    })
}

/// The name a value from outside the analyzed code is known by
/// (`requests.get()#1.json()#1`).
fn outside_name(v: &Value) -> Option<String> {
    let Value::Object(o) = v else {
        return None;
    };
    value::assigned_attrs(o)
        .into_iter()
        .find(|(k, _)| k == "(name)")
        .and_then(|(_, v)| match v {
            Value::Str(s) => Some(s.to_string()),
            _ => None,
        })
}

/// Module functions of the standard library that compute from their
/// arguments or only ask about the system (the time, the environment, the
/// disk): calling them does not change what later outside calls give.
/// A name ending in `.` stands for every function of that module.
const PURE: &[&str] = &[
    "hashlib.",
    "base64.",
    "binascii.",
    "zlib.",
    "pathlib.Path",
    "pathlib.PurePath",
    "pathlib.PurePosixPath",
    "uuid.UUID",
    "json.dumps",
    "json.loads",
    "re.compile",
    "re.escape",
    "urllib.parse.",
    "shlex.quote",
    "shlex.split",
    "html.escape",
    "html.unescape",
    "os.path.",
    "posixpath.",
    "os.getcwd",
    "os.getenv",
    "os.environ.get",
    "os.getpid",
    "os.cpu_count",
    "os.listdir",
    "os.stat",
    "time.time",
    "time.time_ns",
    "time.monotonic",
    "time.perf_counter",
    "time.strftime",
    "time.localtime",
    "time.gmtime",
    "datetime.datetime.now",
    "datetime.datetime.utcnow",
    "datetime.datetime.today",
    "datetime.datetime.fromtimestamp",
    "datetime.datetime.fromisoformat",
    "datetime.datetime.strptime",
    "datetime.date.today",
    "datetime.date.fromisoformat",
    "platform.",
    "shutil.which",
    "socket.gethostname",
    "getpass.getuser",
    "inspect.",
    "typing.get_args",
    "typing.get_origin",
    "typing.get_type_hints",
    "inspect.",
    "copy.copy",
    "copy.deepcopy",
    "dataclasses.asdict",
    "dataclasses.astuple",
    "dataclasses.fields",
    "dataclasses.is_dataclass",
    "math.",
    "hmac.new",
    "hmac.compare_digest",
    "unicodedata.",
    "textwrap.",
    "fnmatch.",
    "glob.glob",
    "mimetypes.guess_type",
    "zlib.crc32",
    "struct.pack",
    "struct.unpack",
    "ipaddress.",
    "email.utils.",
    "calendar.",
    "importlib.util.find_spec",
    "importlib.metadata.version",
    "sys.getsizeof",
];

/// Methods that only read the object they are called on, whatever it is
/// (`r.raise_for_status()`, `h.hexdigest()`, `p.exists()`).
const READING: &[&str] = &[
    "raise_for_status",
    "hexdigest",
    "digest",
    "isoformat",
    "strftime",
    "timestamp",
    "total_seconds",
    "lower",
    "upper",
    "strip",
    "lstrip",
    "rstrip",
    "split",
    "rsplit",
    "splitlines",
    "startswith",
    "endswith",
    "casefold",
    "encode",
    "decode",
    "exists",
    "is_file",
    "is_dir",
    "is_absolute",
    "as_posix",
    "resolve",
    "absolute",
    "with_suffix",
    "with_name",
    "relative_to",
    "joinpath",
    "read_text",
    "read_bytes",
    "stat",
    "json",
    "model_dump",
    "model_dump_json",
    "to_dict",
    "dict",
    "groupdict",
];

/// Methods of plain data (dicts and lists) that only read it.
const DATA_READING: &[&str] = &[
    "get",
    "keys",
    "items",
    "values",
    "copy",
    "count",
    "index",
    "__contains__",
    "__getitem__",
    "__len__",
];

/// Whether an outside value is plain data: what `json()`, `json.loads()`
/// or a model's `dict()` gave, or an item or `get()` of it.
fn plain_data(name: &str) -> bool {
    let mut name = name;
    loop {
        if let Some(rest) = name.strip_suffix(']')
            && let Some(open) = rest.rfind('[')
        {
            name = &rest[..open];
            continue;
        }
        if let Some((head, n)) = name.rsplit_once('#')
            && n.bytes().all(|b| b.is_ascii_digit())
            && let Some(head) = head.strip_suffix(".get()")
        {
            name = head;
            continue;
        }
        break;
    }
    let Some((head, n)) = name.rsplit_once('#') else {
        return false;
    };
    n.bytes().all(|b| b.is_ascii_digit())
        && [
            ".json()",
            ".model_dump()",
            ".dict()",
            ".to_dict()",
            ".groupdict()",
        ]
        .iter()
        .any(|s| head.ends_with(s))
        || [
            "json.loads()",
            "yaml.safe_load()",
            "tomllib.loads()",
            "tomli.loads()",
        ]
        .contains(&head)
}

/// Whether getting this value from outside may have changed what later
/// outside values are: a call or an `await`. Attribute and item reads do
/// not, nor do calls of standard-library functions that only compute or
/// ask (`hashlib.sha256(data)`, `pathlib.Path(p)`, `time.time()`), nor
/// methods that only read (`r.raise_for_status()`, `data.get(k)` of
/// what `r.json()` gave); what they give is compared where it is used.
fn changes_outside(v: &Value) -> bool {
    let Some(name) = outside_name(v) else {
        return true;
    };
    if name.starts_with("(await ") {
        return true;
    }
    // The constructor of a base class outside may do anything
    // (`Thread.__init__`), but one of an exception or of a model of data
    // only keeps what it is given.
    if let Some(class) = name.strip_suffix(".__init__()") {
        let kept = ["Error", "Exception", "Warning"];
        return !(kept.iter().any(|e| class.ends_with(e))
            || class.starts_with("pydantic.")
            || class.starts_with("msgspec."));
    }
    let Some(head) = name
        .rsplit_once('#')
        .filter(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|(h, _)| h.strip_suffix("()"))
    else {
        // Not a call: an attribute or an item read from an outside value.
        return false;
    };
    let module_function = !head.contains(['(', ')', '[', '#']);
    if module_function {
        return call_changes_outside(head);
    }
    let Some((receiver, method)) = head.rsplit_once('.') else {
        return true;
    };
    !(READING.contains(&method) || (DATA_READING.contains(&method) && plain_data(receiver)))
}

/// The same for a function of a module, given its name.
fn call_changes_outside(function: &str) -> bool {
    !PURE.iter().any(|p| {
        function
            .strip_prefix(p)
            .is_some_and(|rest| (p.ends_with('.') && !rest.contains('.')) || rest.is_empty())
    })
}

/// `name_of_module` before and after the change.
fn names_of_module(cx: &Cx<'_>, module: &str, name: &str) -> [Option<String>; 2] {
    [cx.before, cx.after].map(|e| name_of_module(e, module, name))
}

/// The full name `name` has as one of the names of `module`. `None`: the
/// module has none (a builtin).
fn name_of_module(env: &dyn SimEnv, module: &str, name: &str) -> Option<String> {
    env.enums().resolve(module, &[name]).or_else(|| {
        // Bound in a way the index does not follow, as in a branch.
        bound_as(env, module, name)
    })
}

impl<'a> Cx<'a> {
    fn new(before: &'a dyn SimEnv, after: &'a dyn SimEnv, states: (&'a State, &'a State)) -> Self {
        Cx {
            states,
            before,
            after,
            checked: BTreeSet::new(),
            classes: BTreeSet::new(),
            classes_failed: BTreeMap::new(),
            failed: BTreeMap::new(),
            pairs: HashSet::default(),
            receivers: HashSet::default(),
            returned: false,
            within: None,
            names: HashMap::default(),
            passed: false,
            named: None,
            cause: None,
            outside: None,
            described: false,
            introspects: false,
            dynamic: false,
            members: BTreeSet::new(),
            facts: Facts::of(before, after),
            quick: false,
            sure: false,
            asked: BTreeSet::new(),
            cells: BTreeMap::new(),
            around: BTreeSet::new(),
        }
    }
}

/// What the function can read, when it is the same in both versions, with
/// all it calls and reads as the import leaves that (see
/// [`eval::Unchanged`]).
pub fn unchanged(
    before: &dyn SimEnv,
    after: &dyn SimEnv,
    symbol: &str,
) -> Option<Rc<eval::ReadNames>> {
    whole(before, after, symbol).unchanged.clone()
}

/// What is known of a function and all it calls and reads, before any run.
struct Whole {
    /// See [`unchanged`].
    unchanged: Option<Rc<eval::ReadNames>>,
    /// The changed function or class among them, whatever a run leaves in
    /// the names of the modules.
    changed: Option<Cause>,
    /// All of it is the same, when the runs left the same in what `asked`
    /// holds.
    same: Option<Same>,
}

/// What finding code the same came to.
struct Same {
    /// The names of modules whose value counted.
    asked: BTreeSet<String>,
    checked: BTreeSet<String>,
    members: BTreeSet<code::Member>,
    described: bool,
    introspects: bool,
    dynamic: bool,
}

fn whole(before: &dyn SimEnv, after: &dyn SimEnv, symbol: &str) -> Rc<Whole> {
    let none = State::default();
    let facts = Facts::of(before, after);
    facts.code.get(symbol.to_owned(), |f| {
        let mut cx = Cx::new(before, after, (&none, &none));
        if !cx.code_unchanged(f) {
            let changed = cx.cause.filter(|_| cx.sure);
            return Rc::new(Whole {
                unchanged: None,
                changed,
                same: None,
            });
        }
        let mut out = eval::ReadNames::default();
        for f in &cx.checked {
            for side in cx.sides(f, &cx.function_facts(f)).iter().flatten() {
                out.names.extend(side.names.iter().cloned());
                out.open |= side.open;
            }
        }
        Rc::new(Whole {
            unchanged: (!cx.dynamic).then(|| Rc::new(out)),
            changed: None,
            same: Some(Same {
                asked: cx.asked,
                checked: cx.checked,
                members: cx.members,
                described: cx.described,
                introspects: cx.introspects,
                dynamic: cx.dynamic,
            }),
        })
    })
}

struct Cx<'a> {
    before: &'a dyn SimEnv,
    after: &'a dyn SimEnv,
    states: (&'a State, &'a State),
    /// Function symbols whose code was found unchanged.
    checked: BTreeSet<String>,
    /// Classes being checked (their methods may name them again).
    classes: BTreeSet<String>,
    /// Classes found changed (without a receiver).
    classes_failed: BTreeMap<String, Option<Cause>>,
    /// Whether only a yes or no is asked for and not why: what was found
    /// changed is kept for the next question, about another function.
    quick: bool,
    /// Whether the last failure is the text of a function or a class, which
    /// no value a run leaves can make up for.
    sure: bool,
    /// The names of modules whose value counted for the code.
    asked: BTreeSet<String>,
    /// Functions found changed (without a receiver): a class's methods and
    /// the functions they call are asked about again and again.
    failed: BTreeMap<String, Option<Cause>>,
    /// Values found the same (or being compared), by their addresses:
    /// outside values keep what they were made from, so one value is reached
    /// in many ways.
    pairs: HashSet<(usize, usize, u8, usize)>,
    /// The objects of methods passed on, compared so far: a method may be
    /// held by its own object (`self.load = self._load`).
    receivers: HashSet<(usize, usize)>,
    /// The values compared are what the function gives back, or data and
    /// objects in it: of an object, its attributes count. A change of its
    /// class shows in the methods, which are explored themselves; it counts
    /// where other code gets the object.
    returned: bool,
    /// The values compared were given to a function that is the same in both
    /// versions: what it, and all it calls, can read. Of the classes of
    /// objects only that counts.
    within: Option<Rc<eval::ReadNames>>,
    /// See [`Cx::names_for`].
    names: HashMap<String, Option<Rc<eval::ReadNames>>>,
    /// The values compared were given to code outside, which may use all of
    /// an object.
    passed: bool,
    /// The name of the outside value whose origin is being compared.
    named: Option<String>,
    /// The last change that made values not comparable.
    cause: Option<Cause>,
    /// The first outside values found surely made in different ways (see
    /// [`Unproven::outside`]).
    outside: Option<String>,
    /// Code found the same but for a docstring or an annotation, and code
    /// that may read one: both at once are not the same.
    described: bool,
    introspects: bool,
    /// Code that may reach any name of its module (`globals()`).
    dynamic: bool,
    /// Attributes the code reads of objects, with the class of the object
    /// where it is the receiver of a method.
    members: BTreeSet<code::Member>,
    /// What the comparison takes from the source of the versions.
    facts: Rc<Facts>,
    /// Variables shared by closures (their numbers before and after) found
    /// the same, or being compared: a function may hold itself.
    cells: BTreeMap<i64, i64>,
    /// Variables of the function around a nested entry that are compared
    /// already, by their full names.
    around: BTreeSet<String>,
}

/// Whether `v` is a value from outside the analyzed code.
fn from_outside(v: &Value) -> bool {
    matches!(v, Value::Object(o) if value::is_external(&o.class))
}

/// Why the outside value `x` may differ: what its arguments hold that does,
/// named by the innermost cause.
fn made_from(x: &Value, inner: Option<&Cause>) -> Cause {
    let (made, root) = (format!("{x} was made from other values"), inner.map(root));
    match root {
        Some(root) => Cause::Made(made, Box::new(root.clone())),
        None => Cause::Other(made),
    }
}

/// What leaves it open whether two values are the same.
#[derive(Debug, Clone)]
enum Cause {
    /// Code whose text differs: a function, or `the class C`.
    Changed(String),
    /// What code is given, which surely differs: `the variable x`.
    Values(String),
    /// A value from outside, and why what it was made from may differ.
    Made(String, Box<Cause>),
    Other(String),
}

/// The innermost cause.
fn root(cause: &Cause) -> &Cause {
    match cause {
        Cause::Made(_, inner) => root(inner),
        other => other,
    }
}

impl std::fmt::Display for Cause {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Cause::Changed(code) => write!(f, "{code} changed"),
            Cause::Values(what) => write!(f, "{what} has another value"),
            Cause::Made(value, inner) => write!(f, "{value}: {inner}"),
            Cause::Other(text) => f.write_str(text),
        }
    }
}

/// Data, objects and classes of the analyzed code: what holds them does not
/// run their code.
fn plainly_held(v: &Value) -> bool {
    match v {
        Value::Object(o) => !value::is_external(&o.class) && !value::is_synthesized(&o.class),
        Value::Class(_) | Value::Enum(_) => true,
        Value::List(_) | Value::Dict(_) | Value::Tuple(_) | Value::Slice(_) => true,
        _ => false,
    }
}

/// The address of a shared value that holds others.
fn address(v: &Value) -> Option<usize> {
    Some(match v {
        Value::Object(o) => Rc::as_ptr(o) as usize,
        Value::List(l) => Rc::as_ptr(l) as usize,
        Value::Dict(d) => Rc::as_ptr(d) as usize,
        Value::Tuple(t) => Rc::as_ptr(t) as *const u8 as usize,
        _ => return None,
    })
}

const MAX_DEPTH: usize = 200;

/// How many items of two sets are compared each with each.
const MAX_PAIRED: usize = 8;

/// How much of a value's text a cause names.
const MAX_NAMED: usize = 120;

impl Cx<'_> {
    /// What of the objects `function` was given counts for what it gives,
    /// when it is the same in both versions: what it can read of them, and
    /// what the run read of a value from outside, as it may give them back.
    fn names_for(&mut self, function: &str) -> Option<Rc<eval::ReadNames>> {
        if let Some(names) = self.names.get(function) {
            return names.clone();
        }
        let names = unchanged(self.before, self.after, function).map(|own| {
            let read = |s: &State| -> Vec<String> {
                s.keys()
                    .filter_map(|n| Some(n.strip_prefix(READ_KEY)?.to_owned()))
                    .collect()
            };
            let mut names = own.names.clone();
            names.extend(read(self.states.0));
            names.extend(read(self.states.1));
            Rc::new(eval::ReadNames {
                names,
                open: own.open,
            })
        });
        self.names.insert(function.to_owned(), names.clone());
        names
    }

    fn same(&mut self, x: &Value, y: &Value, depth: usize) -> Option<bool> {
        // Objects that hold each other (`self.page = self.get_page()`, a
        // value made from `self`): a pair met again while it is compared is
        // the same unless something else in it differs.
        let returned = self.returned;
        self.returned &= plainly_held(x) && plainly_held(y);
        let pair = address(x).zip(address(y)).map(|(b, a)| {
            let within = self.within.as_ref().map_or(0, |w| Rc::as_ptr(w) as usize);
            let mode = u8::from(self.returned) | u8::from(self.passed) << 1;
            (b, a, mode, within)
        });
        let same = match pair.is_some_and(|p| !self.pairs.insert(p)) {
            true => Some(true),
            false => self.compare(x, y, depth),
        };
        self.returned = returned;
        if same == Some(true) {
            return same;
        }
        if let Some(pair) = pair {
            self.pairs.remove(&pair);
        }
        if same.is_none() && self.cause.is_none() {
            let short = |v: &Value| {
                let text = v.to_string();
                match text.char_indices().nth(MAX_NAMED) {
                    Some((at, _)) => format!("{}...", &text[..at]),
                    None => text,
                }
            };
            self.cause = Some(Cause::Other(match (short(x), short(y)) {
                (a, b) if a == b => format!("{a} cannot be compared"),
                (a, b) => format!("{a} in one version, {b} in the other"),
            }));
        }
        same
    }

    fn compare(&mut self, x: &Value, y: &Value, depth: usize) -> Option<bool> {
        if depth > MAX_DEPTH || !crate::languages::python::value::visit(1) {
            return None;
        }
        match (x, y) {
            (Value::Str(b), Value::Str(a))
                if b != a
                    && b.starts_with(value::IMPORT_DIGEST)
                    && a.starts_with(value::IMPORT_DIGEST) =>
            {
                self.same_import_of_named()
            }
            // What a function that could not be followed to its end gives.
            (Value::Str(b), Value::Str(a)) if b == a && b.starts_with(value::RESULT_OF) => {
                unchanged(self.before, self.after, &b[value::RESULT_OF.len()..]).map(|_| true)
            }
            (Value::Func(f), Value::Func(g)) => self.same_func(f, g, depth).then_some(true),
            // A module of the code given as a value.
            (Value::Module(m), Value::Module(n)) if m == n => self.module_same(m).then_some(true),
            // A coroutine object not yet awaited (`asyncio.gather(fetch(a))`):
            // the same unchanged function called with the same arguments.
            (Value::Coro(c), Value::Coro(d)) => {
                // One of a nested function: the closure decides.
                if c.captured.is_some() || d.captured.is_some() {
                    let call = |c: &value::CoroVal| FuncVal {
                        symbol: c.symbol.clone(),
                        captured: c.captured.clone().unwrap_or_default(),
                        bound: None,
                        raw: c.raw,
                        lambda: None,
                        partial: c.args.clone(),
                        partial_kwargs: c.kwargs.clone(),
                        attrs: Default::default(),
                    };
                    return (c.awaited.get() == d.awaited.get()
                        && self.same_func(&call(c), &call(d), depth))
                    .then_some(true);
                }
                if c.symbol != d.symbol {
                    self.cause = self.other_definition(&c.symbol, &d.symbol);
                    return None;
                }
                if c.awaited.get() != d.awaited.get()
                    || c.args.len() != d.args.len()
                    || c.kwargs.len() != d.kwargs.len()
                    || !self.code_unchanged(&c.symbol)
                {
                    return None;
                }
                let kwargs = c.kwargs.iter().zip(&d.kwargs);
                if kwargs.clone().any(|((n, _), (m, _))| n != m) {
                    return None;
                }
                let pairs = c
                    .args
                    .iter()
                    .zip(&d.args)
                    .chain(kwargs.map(|((_, a), (_, b))| (a, b)));
                for (a, b) in pairs {
                    let (Some(a), Some(b)) = (a, b) else {
                        return None;
                    };
                    let same = self.same(a, b, depth + 1);
                    if same == Some(false) {
                        self.cause =
                            Some(Cause::Values(format!("an argument given to {}", c.symbol)));
                    }
                    if same != Some(true) {
                        return None;
                    }
                }
                Some(true)
            }
            // Iterators: the items they still give and how they end.
            (Value::Gen(g), Value::Gen(h)) => {
                let (Ok(g), Ok(h)) = (g.try_borrow(), h.try_borrow()) else {
                    return None;
                };
                let followed = |g: &value::GenState| {
                    g.owner.is_none() && !matches!(g.end, value::GenEnd::Unknown(_))
                };
                match (&g.lazy, &h.lazy) {
                    (None, None) if followed(&g) && followed(&h) && g.kind == h.kind => {
                        let rest =
                            |g: &value::GenState| g.items[g.pos.min(g.items.len())..].to_vec();
                        let ends = g.end.is_like(&h.end);
                        match self.all(&rest(&g), &rest(&h), depth)? {
                            true if ends => {}
                            _ => return Some(false),
                        }
                        // What `yield from` gives, and a decorator that
                        // drives the generator.
                        self.same(g.returned.as_ref()?, h.returned.as_ref()?, depth + 1)
                    }
                    (
                        Some(value::Lazy::Count { next: a, step: b }),
                        Some(value::Lazy::Count { next: c, step: d }),
                    ) => Some(self.same(a, c, depth + 1)? && self.same(b, d, depth + 1)?),
                    (Some(value::Lazy::Repeat(a)), Some(value::Lazy::Repeat(b))) => {
                        self.same(a, b, depth + 1)
                    }
                    _ => None,
                }
            }
            // A member of an Enum class: its value may have changed.
            (Value::Enum(m), Value::Enum(n)) if m.class == n.class && m.name == n.name => {
                match (&m.value, &n.value) {
                    (Some(x), Some(y)) => self.same(x, y, depth + 1),
                    _ if self.member_unchanged(&m.class, &m.name) => Some(true),
                    _ => {
                        self.cause = Some(Cause::Other(format!(
                            "the value of {} may differ",
                            m.symbol()
                        )));
                        None
                    }
                }
            }
            (Value::Class(c), Value::Class(d))
                if c == d
                    && [self.before, self.after]
                        .iter()
                        .any(|e| e.enums().classes.contains_key(&**c)) =>
            {
                self.enum_unchanged(c).then_some(true)
            }
            (Value::Class(c), Value::Class(d)) if c == d && self.returned => Some(true),
            // A class: what it defines may have changed.
            (Value::Class(c), Value::Class(d)) if c == d => {
                (self.before.enums().record_def(c).is_none()
                    && self.after.enums().record_def(c).is_none()
                    || self.class_unchanged(c))
                .then_some(true)
            }
            (Value::List(l), Value::List(m)) => {
                let (l, m) = (l.borrow().clone(), m.borrow().clone());
                self.all(&l, &m, depth)
            }
            (Value::Tuple(l), Value::Tuple(m)) => self.all(l, m, depth),
            (Value::Slice(l), Value::Slice(m)) => self.all(&l[..], &m[..], depth),
            (Value::Dict(d), Value::Dict(e)) => {
                let (d, e) = (d.borrow().clone(), e.borrow().clone());
                if d.len() != e.len() {
                    return Some(false);
                }
                let mut out = Some(true);
                for ((k1, v1), (k2, v2)) in d.iter().zip(e.iter()) {
                    if holds_code(k1) || holds_code(k2) || from_outside(k1) && from_outside(k2) {
                        if self.same(k1, k2, depth + 1) != Some(true) {
                            return None;
                        }
                    } else if !k1.same(k2) {
                        return plain(x, y);
                    }
                    match self.same(v1, v2, depth + 1) {
                        Some(true) => {}
                        Some(false) => return Some(false),
                        None => out = None,
                    }
                }
                out
            }
            // One item of a set another value from outside.
            (Value::Set(s, _), Value::Set(t, _)) => {
                let (s, t) = (s.borrow().clone(), t.borrow().clone());
                let lacks = |of: &[Value], v: &Value| !of.iter().any(|x| x.same(v));
                let only: Vec<&Value> = s.iter().filter(|v| lacks(&t, v)).collect();
                let added: Vec<&Value> = t.iter().filter(|v| lacks(&s, v)).collect();
                // Values from outside made the same way.
                if !only.is_empty()
                    && only.len() == added.len()
                    && only.len() <= MAX_PAIRED
                    && only.iter().chain(&added).all(|v| from_outside(v))
                {
                    let mut left = added.clone();
                    let paired = only.iter().all(|b| {
                        let at =
                            (left.iter()).position(|a| self.same(b, a, depth + 1) == Some(true));
                        at.map(|i| left.swap_remove(i)).is_some()
                    });
                    if paired {
                        return Some(true);
                    }
                }
                if let ([b], [a]) = (only.as_slice(), added.as_slice())
                    && from_outside(b)
                    && from_outside(a)
                    && self.same(b, a, depth + 1) != Some(true)
                {
                    return None;
                }
                plain(x, y)
            }
            // External values: the same origin (which names the plain
            // arguments), and kept arguments that behave the same. Other
            // arguments may or may not give another value.
            (Value::Object(o), Value::Object(p))
                if value::is_external(&o.class) || value::is_external(&p.class) =>
            {
                if o.class != p.class
                    || o.class.contains(value::UNKNOWN_ARGUMENT)
                    || o.has_unknown()
                    || p.has_unknown()
                {
                    if o.class == p.class {
                        self.cause = Some(Cause::Other(format!(
                            "{x} was made from a value that is not known"
                        )));
                    } else if value::is_placeholder(&o.class) && value::is_placeholder(&p.class) {
                        let b = value::placeholder_label(&o.class);
                        let a = value::placeholder_label(&p.class);
                        if self.outside.is_none() && outside::differ(b, a) {
                            self.outside = Some(outside::difference(b, a));
                        }
                        if !o.has_unknown() && !p.has_unknown() && outside::surely_other(b, a) {
                            return Some(false);
                        }
                    }
                    return None;
                }
                let (a, b) = (value::assigned_attrs(o), value::assigned_attrs(p));
                if a.len() != b.len() {
                    self.cause = Some(Cause::Other(format!(
                        "the versions wrote other things into {x}"
                    )));
                    let only = |of: &[(String, Value)], other: &[(String, Value)]| {
                        of.iter()
                            .find(|(k, _)| {
                                !value::is_hidden(k) && !other.iter().any(|(n, _)| n == k)
                            })
                            .map(|(k, _)| outside::place(o, k))
                    };
                    let written = match (only(&a, &b), only(&b, &a)) {
                        (Some(k), _) => Some(format!("sets {k} only before the change")),
                        (_, Some(k)) => Some(format!("sets {k} only after the change")),
                        _ => None,
                    };
                    self.outside = self.outside.take().or(written);
                    return None;
                }
                for (name, v1) in &a {
                    let (_, v2) = b.iter().find(|(k, _)| k == name)?;
                    let earlier = self.cause.take();
                    let label = value::placeholder_label(&o.class).to_owned();
                    let named = self.named.replace(label.clone());
                    // What an operator is given it does not pass on.
                    let given = value::result_of(v1);
                    let passed = self.passed;
                    self.passed |= given.is_none() && !label.starts_with('(');
                    let names = match given {
                        Some(f) if !self.passed => self.names_for(f),
                        _ => None,
                    };
                    let within = std::mem::replace(&mut self.within, names);
                    let same = self.same(v1, v2, depth + 1);
                    self.within = within;
                    self.passed = passed;
                    self.named = named;
                    if same != Some(true) {
                        let inner = self.cause.take();
                        if self.outside.is_none() {
                            self.outside = match &inner {
                                Some(Cause::Changed(code)) => Some(outside::given(o, name, code)),
                                Some(Cause::Values(what)) => {
                                    let to = outside::fit(value::placeholder_label(&o.class));
                                    Some(format!("uses {to} with other values: {what} differs"))
                                }
                                _ => None,
                            };
                        }
                        self.cause = Some(match value::computed_at_import(v1) {
                            true => Cause::Other(format!(
                                "{x} is computed by other code at import time"
                            )),
                            false => made_from(x, inner.as_ref()),
                        });
                    }
                    self.cause = earlier.or(self.cause.take());
                    if same == Some(false) && self.outside.is_none() {
                        self.outside = Some(outside::written(o, name, v1, v2));
                    }
                    if same != Some(true) {
                        return None;
                    }
                }
                Some(true)
            }
            // An input the run made up (`<input>.Session`): the same input
            // in both runs while they gave it the same attributes. One that
            // stands for a module-level object the run could not build is
            // the same when its source is.
            (Value::Object(o), Value::Object(p))
                if value::is_synthesized(&o.class) || value::is_synthesized(&p.class) =>
            {
                if o.class != p.class || o.has_unknown() || p.has_unknown() {
                    return None;
                }
                if let Some(full) = value::placeholder_label(&o.class).strip_prefix("module-level ")
                    && !self.module_source_unchanged(full)
                {
                    return None;
                }
                let (a, b) = (o.attrs.borrow().clone(), p.attrs.borrow().clone());
                if a.len() != b.len() {
                    return None;
                }
                for (name, v1) in &a {
                    let (_, v2) = b.iter().find(|(k, _)| k == name)?;
                    if !self.same(v1, v2, depth + 1)? {
                        return None;
                    }
                }
                Some(true)
            }
            (Value::Object(o), Value::Object(p)) => {
                if o.class != p.class {
                    let known = |c: &str| {
                        [self.before, self.after]
                            .iter()
                            .any(|e| e.enums().records.contains_key(c))
                    };
                    return (self.returned && known(&o.class) && known(&p.class)).then_some(false);
                }
                if let Some((attr, _)) = [o, p].iter().find_map(|o| o.unknown_list().pop()) {
                    self.cause = Some(Cause::Other(format!(
                        "the attribute {attr} of {x} is not known"
                    )));
                    return None;
                }
                let same_code = self.returned
                    || match self.within.clone() {
                        Some(names) => self.parts_unchanged(&o.class, &names),
                        None => self.class_unchanged_on(&o.class, Some((o, p))),
                    };
                if !same_code {
                    return None;
                }
                let (a, b) = (o.attrs.borrow().clone(), p.attrs.borrow().clone());
                let names = |a: &[(String, Value)]| -> Vec<String> {
                    a.iter().map(|(n, _)| n.clone()).collect()
                };
                if !self.returned && names(&a) != names(&b) {
                    return None;
                }
                let mut out = Some(true);
                for (name, v1) in &a {
                    // What only the new version sets does not count: the
                    // code that uses the old one cannot read it.
                    let Some((_, v2)) = b.iter().find(|(n, _)| n == name) else {
                        return Some(false);
                    };
                    match self.same(v1, v2, depth + 1) {
                        Some(true) => {}
                        Some(false) => return Some(false),
                        None => out = None,
                    }
                }
                out
            }
            // A function, a class, a module or a generator is never equal
            // to plain data or to an object of the analyzed code, unless
            // its class defines `__call__` (a closure made a callable
            // class behaves the same when called).
            _ if ((is_code(x) && is_data(y)) || (is_code(y) && is_data(x)))
                && !self.callable_object(x)
                && !self.callable_object(y) =>
            {
                Some(false)
            }
            // Text the run made (`str(x)`, `sep.join(parts)`) is a str:
            // never equal to data of another kind.
            _ if (value::is_external_text(x) && is_data(y) && !matches!(y, Value::Str(_)))
                || (value::is_external_text(y) && is_data(x) && !matches!(x, Value::Str(_))) =>
            {
                Some(false)
            }
            // Neither is a value ever equal to what holds it.
            _ if self.holds(x, y) || self.holds(y, x) => Some(false),
            _ if holds_code(x) || holds_code(y) => None,
            _ => plain(x, y),
        }
    }

    /// Whether `x` is a container or an object of the analyzed code that
    /// holds the value from outside `y`.
    fn holds(&mut self, x: &Value, y: &Value) -> bool {
        let outside = |v: &Value| matches!(v, Value::Object(o) if value::is_placeholder(&o.class));
        let holder = match x {
            Value::List(_) | Value::Tuple(_) | Value::Dict(_) => true,
            Value::Object(_) => !outside(x),
            _ => false,
        };
        if !holder || !outside(y) {
            return false;
        }
        let (cause, named) = (self.cause.take(), self.outside.take());
        let held = value::held_externals(x);
        let found = held.iter().any(|v| self.same(v, y, 1) == Some(true));
        (self.cause, self.outside) = (cause, named);
        found
    }

    /// The code that surely changed in what the functions and classes of
    /// two equal lists of arguments run. An object given (`Button(self)`)
    /// is not asked: any change of its class would count.
    fn changed_code(&mut self, x: &Value, y: &Value) -> Option<String> {
        let (mut b, mut a) = (Vec::new(), Vec::new());
        callables(x, 0, &mut b);
        callables(y, 0, &mut a);
        if b.len() != a.len() {
            return None;
        }
        b.iter().zip(&a).find_map(|(x, y)| {
            (self.cause, self.outside) = (None, None);
            if self.same(x, y, 0) == Some(true) {
                return None;
            }
            match root(self.cause.as_ref()?) {
                Cause::Changed(code) => Some(code.clone()),
                _ => None,
            }
        })
    }

    /// Whether two equal lists of arguments hold other data or objects with
    /// other attributes. What only the code of a class tells is not asked:
    /// see [`Cx::changed_code`].
    fn other_values(&mut self, x: &Value, y: &Value) -> bool {
        (self.cause, self.outside) = (None, None);
        self.returned = true;
        let same = self.same(x, y, 0);
        self.returned = false;
        same == Some(false)
    }

    /// An object whose class or a base of it defines `__call__`.
    fn callable_object(&self, v: &Value) -> bool {
        let Value::Object(o) = v else {
            return false;
        };
        [self.before, self.after].iter().any(|e| {
            let enums = e.enums();
            enums.record_def(&o.class).is_some_and(|r| {
                std::iter::once(o.class.as_str())
                    .chain(r.bases.iter().map(String::as_str))
                    .any(|c| {
                        enums
                            .record_def(c)
                            .is_some_and(|d| d.methods.contains_key("__call__"))
                    })
            })
        })
    }

    fn all(&mut self, l: &[Value], m: &[Value], depth: usize) -> Option<bool> {
        // Sequences of different lengths differ, whatever their items.
        if l.len() != m.len() {
            return Some(false);
        }
        let mut out = Some(true);
        for (a, b) in l.iter().zip(m) {
            match self.same(a, b, depth + 1) {
                Some(true) => {}
                // One item that differs is enough.
                Some(false) => return Some(false),
                None => out = None,
            }
        }
        out
    }

    /// The two functions run the same code on equal captured values.
    fn same_func(&mut self, f: &FuncVal, g: &FuncVal, depth: usize) -> bool {
        let cells = (self.cells.clone(), self.around.clone());
        // Of a list of functions the first change found names the cause.
        let earlier = self.cause.take();
        let same = self.same_closures(f, g, depth);
        if same || matches!(earlier, Some(Cause::Changed(_) | Cause::Values(_))) {
            self.cause = earlier;
        }
        if !same {
            // What was only taken as the same on the way.
            (self.cells, self.around) = cells;
        }
        same
    }

    /// The versions use other definitions of one function (`def f` in both
    /// branches of a condition) whose code differs.
    fn other_definition(&self, b: &str, a: &str) -> Option<Cause> {
        let name = |s: &str| s.split_once('#').map_or(s, |(name, _)| name).to_owned();
        let (Some((x, _, bm)), Some((y, _, am))) =
            (self.before.function(b), self.after.function(a))
        else {
            return None;
        };
        (b != a && name(b) == name(a) && bm.text[x.range()] != am.text[y.range()])
            .then(|| Cause::Changed(name(b)))
    }

    /// The variables of enclosing functions that `f` and `g` read, where
    /// the runs left a known value in all of them: their names, and the
    /// values not compared yet. The same number before the change stands
    /// for the same one after it, or the closures share them differently.
    ///
    /// A variable the runs did not come to yet (`lambda: click()` with
    /// `def click` further down, where the run was only to make a function
    /// before it) will hold the function defined there: the same one when
    /// its code is, and so are the variables that one reads.
    #[allow(clippy::type_complexity)]
    fn cells_left(
        &mut self,
        f: &FuncVal,
        g: &FuncVal,
        container: Option<&str>,
        read: impl Fn(&str) -> bool,
    ) -> Option<(BTreeSet<String>, Vec<(String, Value, Value)>)> {
        let of = |f: &FuncVal| -> BTreeMap<String, i64> {
            f.captured
                .iter()
                .filter_map(|(n, v)| match (n.strip_prefix(CELL_KEY), v) {
                    (Some(var), Some(Value::Int(id))) => Some((var.to_owned(), *id)),
                    _ => None,
                })
                .collect()
        };
        let (all_b, all_a) = (of(f), of(g));
        let read_of = |all: &BTreeMap<String, i64>| -> BTreeMap<String, i64> {
            all.iter()
                .filter(|(n, _)| read(n))
                .map(|(n, i)| (n.clone(), *i))
                .collect()
        };
        let (mut b, mut a) = (read_of(&all_b), read_of(&all_a));
        if !b.keys().eq(a.keys()) {
            return None;
        }
        let left = |s: &State, id: i64| s.get(&format!("{CELL_KEY}{id}")).cloned().flatten();
        let absent = |s: &State, id: i64| !s.contains_key(&format!("{CELL_KEY}{id}"));
        // The functions defined later, and what they read in turn.
        let mut later: BTreeSet<String> = BTreeSet::new();
        let mut todo: Vec<String> = b.keys().cloned().collect();
        let mut values = Vec::new();
        while let Some(var) = todo.pop() {
            match (all_b.get(&var), all_a.get(&var)) {
                (Some(&i), Some(&j)) => {
                    if !absent(self.states.0, i) || !absent(self.states.1, j) {
                        b.insert(var.clone(), i);
                        a.insert(var, j);
                        continue;
                    }
                }
                // One that function reads and this one does not.
                (None, None) => {
                    let key = format!("{CELL_KEY}{}.{var}", container?);
                    match (self.states.0.get(&key), self.states.1.get(&key)) {
                        (Some(x), Some(y)) => {
                            let (x, y) = (x.clone()?, y.clone()?);
                            if self.around.insert(key) {
                                values.push((var, x, y));
                            }
                            continue;
                        }
                        (None, None) => {}
                        _ => return None,
                    }
                }
                _ => return None,
            }
            if !later.insert(var.clone()) {
                continue;
            }
            let container = container?;
            let reads = match self.later_import(container, &var) {
                Some(same) => same.then(Vec::new)?,
                None => match self.later_def(container, &var) {
                    Some(reads) => reads,
                    // The rest of the function makes the same of it.
                    None => {
                        let cause = self.cause.take();
                        if !self.code_unchanged(container) {
                            self.cause = cause;
                            return None;
                        }
                        Vec::new()
                    }
                },
            };
            for name in reads {
                if !later.contains(&name) && !b.contains_key(&name) {
                    todo.push(name);
                }
            }
        }
        for var in &later {
            b.remove(var);
            a.remove(var);
        }
        for ((name, i), j) in b.iter().zip(a.values()) {
            let known = self.cells.get(i);
            if known.is_some_and(|k| k != j)
                || known.is_none() && self.cells.values().any(|k| k == j)
            {
                return None;
            }
            if known.is_none() {
                let (x, y) = (left(self.states.0, *i)?, left(self.states.1, *j)?);
                values.push((name.clone(), x, y));
            }
        }
        self.cells
            .extend(b.values().copied().zip(a.values().copied()));
        Some((b.into_keys().chain(later).collect(), values))
    }

    /// Whether `var`, which `container` binds by one import and in no other
    /// way, stands for the same in both versions; `None` for another one.
    fn later_import(&mut self, container: &str, var: &str) -> Option<bool> {
        let path = |env: &dyn SimEnv, (container, var): &(String, String)| {
            let (outer, _, m) = env.function(container)?;
            let module = env.module_of(container)?;
            // One import counts as two bindings.
            (bindings(&outer.body, var) == (2, false) && !outer.parameters.includes(var))
                .then(|| local_import(&outer.body, module, m, var))
                .flatten()
        };
        let key = (container.to_owned(), var.to_owned());
        let (b, a) = (self.facts.imports)
            .get(key, |k| Some((path(self.before, k)?, path(self.after, k)?)))?;
        if b != a {
            return Some(false);
        }
        if self.before.function(&b).is_some() || self.after.function(&b).is_some() {
            return Some(self.code_unchanged(&b));
        }
        let known = |env: &dyn SimEnv| {
            let root = b.split('.').next().unwrap_or(&b);
            let all = &env.enums().modules;
            all.contains(root) || all.iter().any(|m| m.split('.').next() == Some(root))
        };
        let value = if self.before.enums().modules.contains(&b) {
            Value::Module(b.as_str().into())
        } else if self.before.enums().record_def(&b).is_some() {
            Value::Class(b.as_str().into())
        } else {
            return Some(!known(self.before) && !known(self.after));
        };
        Some(self.same(&value, &value, 0) == Some(true))
    }

    /// The variables of `container` that the function its one `def var`
    /// makes reads, when both versions have it with the same code and bind
    /// `var` in no other way.
    fn later_def(&mut self, container: &str, var: &str) -> Option<Vec<String>> {
        let key = (container.to_owned(), var.to_owned());
        let reads = (self.facts.later).get(key, |(container, var)| {
            self.read_by_def(container, var).map(Rc::new)
        })?;
        self.code_unchanged(&format!("{container}.{var}"))
            .then(|| reads.iter().cloned().collect())
    }

    /// The variables of `container` that the function its one `def var`
    /// makes reads (see [`Self::later_def`]).
    fn read_by_def(&self, container: &str, var: &str) -> Option<BTreeSet<String>> {
        let symbol = format!("{container}.{var}");
        let mut reads = BTreeSet::new();
        for env in [self.before, self.after] {
            let (outer, _, _) = env.function(container)?;
            let (def, _, _) = env.function(&symbol)?;
            if !binds_once(outer, var)
                || !def.decorator_list.is_empty()
                || !(outer.body.iter())
                    .any(|s| matches!(s, Stmt::FunctionDef(d) if std::ptr::eq(d, def)))
            {
                return None;
            }
            let own = FuncVal {
                symbol: symbol.clone(),
                captured: Vec::new(),
                bound: None,
                raw: false,
                lambda: None,
                partial: Vec::new(),
                partial_kwargs: Vec::new(),
                attrs: Default::default(),
            };
            let locals = crate::languages::python::flow::local_names(outer);
            reads.extend(
                function_reads(env, &own)?
                    .into_iter()
                    .filter(|n| locals.contains(n) || outer.parameters.includes(n)),
            );
        }
        Some(reads)
    }

    fn same_closures(&mut self, f: &FuncVal, g: &FuncVal, depth: usize) -> bool {
        if f.symbol != g.symbol || f.raw != g.raw {
            self.cause = self.other_definition(&f.symbol, &g.symbol);
            return false;
        }
        let code = if f.symbol.starts_with("<builtin>.") {
            f.lambda.is_none() && g.lambda.is_none()
        } else {
            match (&f.lambda, &g.lambda) {
                (None, None) => match (&f.bound, &g.bound) {
                    (Some(Value::Object(o)), Some(Value::Object(p))) => {
                        self.code_unchanged_on(&f.symbol, Some((o, p)))
                    }
                    _ => self.code_unchanged_once(&f.symbol),
                },
                (Some((c1, s1, e1)), Some((c2, s2, e2))) => {
                    let text = lambda_text(self.before, c1, *s1, *e1);
                    let other = lambda_text(self.after, c2, *s2, *e2);
                    if c1 == c2 && text != other && text.is_some() && other.is_some() {
                        self.cause = Some(Cause::Changed(format!("a lambda in {c1}")));
                    }
                    c1 == c2
                        && text.is_some()
                        && text == other
                        && self.lambda_unchanged(c1, text.as_deref().unwrap_or_default())
                }
                _ => false,
            }
        };
        if !code {
            return false;
        }
        // Captured names in a stable order (closures keep them unordered).
        let sorted = |a: &[(String, Option<Value>)]| {
            let mut v = a.to_vec();
            v.sort_by(|x, y| x.0.cmp(&y.0));
            v
        };
        // A closure cell holds an id, not a value. When the enclosing
        // function binds the name once, or only before it makes this
        // function, and nothing declares it `nonlocal`, the cell holds the
        // captured value, compared below.
        let container = match &f.lambda {
            Some((c, _, _)) => Some(c.as_str()),
            None => f.symbol.rsplit_once('.').map(|(c, _)| c),
        };
        // The function's own name in its container (a lambda has none).
        let inner = match &f.lambda {
            Some(_) => None,
            None => f.symbol.rsplit_once('.').map(|(_, n)| n),
        };
        // Only the names the function reads matter: a closure captures more.
        let key = match &f.lambda {
            Some((c, s, e)) => format!("{c}:{s}:{e}"),
            None => f.symbol.clone(),
        };
        let reads = (self.facts.reads).get(key, |_| function_reads(self.before, f).map(Rc::new));
        let read = |n: &str| reads.as_ref().is_none_or(|r| r.contains(n));
        self.cause = None;
        let left = self.cells_left(f, g, container, read);
        // What a variable will hold when the function runs surely differs.
        if left.is_none() && matches!(self.cause, Some(Cause::Changed(_) | Cause::Values(_))) {
            return false;
        }
        // A variable another function may have changed since.
        let mut open: Option<String> = None;
        let no_cells = |a: &[(String, Option<Value>)], open: &mut Option<String>| {
            a.iter()
                .filter(|(n, _)| {
                    if let Some((names, _)) = &left {
                        return !n.starts_with(CELL_KEY) && read(n) && !names.contains(n);
                    }
                    let Some(var) = n.strip_prefix(CELL_KEY) else {
                        return read(n);
                    };
                    if !read(var) {
                        return false;
                    }
                    let bound_once = container.is_some_and(|c| {
                        let key = (c.to_owned(), var.to_owned(), inner.map(str::to_owned));
                        (self.facts.bound_once).get(key, |_| {
                            [self.before, self.after].iter().all(|e| {
                                e.function(c).is_some_and(|(d, _, _)| {
                                    binds_once(d, var)
                                        || inner.is_some_and(|i| binds_before(d, var, i))
                                })
                            })
                        })
                    });
                    if !bound_once || !a.iter().any(|(m, _)| m == var) {
                        *open = Some(var.to_owned());
                    }
                    false
                })
                .cloned()
                .collect::<Vec<_>>()
        };
        let (fcap, gcap) = (
            no_cells(&f.captured, &mut open),
            no_cells(&g.captured, &mut open),
        );
        let who = match &f.lambda {
            Some((c, _, _)) => format!("a lambda in {c}"),
            None => f.symbol.clone(),
        };
        if let Some(var) = open {
            self.cause = Some(Cause::Other(format!(
                "what the variable {var} holds when {who} reads it is not known"
            )));
            return false;
        }
        let (fc, gc) = (sorted(&fcap), sorted(&gcap));
        let (fk, gk) = (sorted(&f.partial_kwargs), sorted(&g.partial_kwargs));
        let names = |a: &[(String, Option<Value>)], b: &[(String, Option<Value>)]| {
            a.len() == b.len() && a.iter().zip(b).all(|((n, _), (m, _))| n == m)
        };
        if !names(&fc, &gc) || !names(&fk, &gk) {
            return false;
        }
        if let Some((n, _)) = fc.iter().chain(&gc).find(|(_, v)| v.is_none()) {
            self.cause = Some(Cause::Other(format!(
                "the variable {n}, which {who} reads, is not known"
            )));
            return false;
        }
        let captured = fc
            .iter()
            .zip(&gc)
            .filter_map(|((n, a), (_, b))| Some((n.clone(), a.clone()?, b.clone()?)));
        let left = left.map(|(_, values)| values).unwrap_or_default();
        for (n, a, b) in captured.chain(left) {
            let same = self.same(&a, &b, depth + 1);
            if same == Some(false) {
                self.cause = Some(Cause::Values(format!(
                    "the variable {n}, which {who} reads,"
                )));
            }
            if same != Some(true) {
                return false;
            }
        }
        let values = fk
            .iter()
            .zip(&gk)
            .map(|((_, a), (_, b))| (a.clone(), b.clone()))
            .chain(if f.partial.len() == g.partial.len() {
                f.partial
                    .iter()
                    .cloned()
                    .zip(g.partial.iter().cloned())
                    .collect::<Vec<_>>()
            } else {
                vec![(None, None)]
            })
            .chain(match (&f.bound, &g.bound) {
                (None, None) => Vec::new(),
                // The object of a method passed on: what the method reads
                // of it. Its other methods are not what is passed; the ones
                // this method calls are in its code checked above.
                (Some(Value::Object(o)), Some(Value::Object(p)))
                    if !value::is_external(&o.class) && !value::is_external(&p.class) =>
                {
                    let pair = (Rc::as_ptr(o) as usize, Rc::as_ptr(p) as usize);
                    if self.receivers.insert(pair) && !self.receiver_same(o, p, depth) {
                        self.receivers.remove(&pair);
                        return false;
                    }
                    Vec::new()
                }
                (a, b) => vec![(a.clone(), b.clone())],
            })
            .collect::<Vec<_>>();
        for (a, b) in values {
            let same = match (a, b) {
                (Some(a), Some(b)) => self.same(&a, &b, depth + 1),
                _ => None,
            };
            if same == Some(false) {
                self.cause = Some(Cause::Values(format!("an argument given to {who}")));
            }
            if same != Some(true) {
                return false;
            }
        }
        let (a, b) = (f.attrs.borrow().clone(), g.attrs.borrow().clone());
        a.len() == b.len()
            && a.iter()
                .zip(b.iter())
                .all(|((n1, v1), (n2, v2))| n1 == n2 && self.same(v1, v2, depth + 1) == Some(true))
    }

    /// The receivers of a method passed on: the same class with the same
    /// definition (class attributes, fields, bases) and equal attributes.
    fn receiver_same(&mut self, o: &value::Object, p: &value::Object, depth: usize) -> bool {
        let b = self.before.enums();
        let known = |env: &dyn SimEnv, class: &str| env.enums().record_def(class).is_some();
        let defined_same = |class: &str| self.same_definition(class);
        // A base outside the analyzed code is the same in both versions.
        let base_same = |class: &String| {
            defined_same(class) || !known(self.before, class) && !known(self.after, class)
        };
        if o.class == p.class
            && let Some((a, why)) = o.unknown_list().into_iter().chain(p.unknown_list()).next()
        {
            self.cause = Some(Cause::Other(format!("{}.{a} is not known: {why}", o.class)));
            return false;
        }
        if o.class != p.class
            || !defined_same(&o.class)
            || !b
                .record_def(&o.class)
                .is_some_and(|r| r.bases.iter().all(base_same))
        {
            self.cause = Some(Cause::Changed(format!("the class {}", o.class)));
            return false;
        }
        let sorted = |o: &value::Object| {
            let mut v = value::assigned_attrs(o);
            v.sort_by(|a, b| a.0.cmp(&b.0));
            v
        };
        let (x, y) = (sorted(o), sorted(p));
        x.len() == y.len()
            && x.iter()
                .zip(&y)
                .all(|((n1, v1), (n2, v2))| n1 == n2 && self.same(v1, v2, depth + 1) == Some(true))
    }

    /// A lambda with the same source in `container` (both versions): the
    /// module names its body reads are unchanged. Names the container binds
    /// are captured values, compared as values.
    fn lambda_unchanged(&mut self, container: &str, text: &str) -> bool {
        let key = (container.to_owned(), text.to_owned());
        let names = (self.facts.lambdas).get(key, |(container, text)| {
            self.lambda_reads(container, text).map(Rc::new)
        });
        names.is_some_and(|names| names.iter().all(|(m, n)| self.name_unchanged(m, n)))
    }

    /// The names of modules, with the module, that a lambda of `container`
    /// reads in one version or the other. `None`: not known.
    fn lambda_reads(&self, container: &str, text: &str) -> Option<Vec<(String, String)>> {
        let mut read = Vec::new();
        let parsed = crate::languages::python::nesting::parse_expression(text)?;
        let mut names = Names::default();
        names.visit_expr(parsed.expr());
        if let Expr::Lambda(l) = parsed.expr()
            && let Some(p) = &l.parameters
        {
            for p in p.iter() {
                names.1.insert(p.name().to_string());
            }
        }
        for env in [self.before, self.after] {
            let mut local = Names::default();
            let module = module_around(env, container)?.to_owned();
            if let Some((def, _, _)) = env.function(container) {
                for p in def.parameters.iter() {
                    local.1.insert(p.name().to_string());
                }
                local.visit_body(&def.body);
            } else if container != module {
                // In the body of a class, which may be a local one.
                let mut around = container;
                while let Some((up, _)) = around.rsplit_once('.')
                    && up.len() > module.len()
                {
                    if env.function(up).is_some() {
                        return None;
                    }
                    around = up;
                }
            }
            for n in &names.0 {
                if names.1.contains(n) || local.1.contains(n) {
                    continue;
                }
                read.push((module.clone(), n.clone()));
            }
        }
        Some(read)
    }

    /// The function, everything it can call or refers to by name, and the
    /// module names those read have the same source in both versions, and
    /// none of those names is module state a run can change.
    fn code_unchanged(&mut self, symbol: &str) -> bool {
        if let Some(why) = self.failed.get(symbol) {
            self.cause.clone_from(why);
            return false;
        }
        let same = self.code_unchanged_on(symbol, None);
        if !same {
            self.failed.insert(symbol.to_owned(), self.cause.clone());
        }
        same
    }

    /// `code_unchanged`, found once for all cases when what the runs left
    /// does not count.
    fn code_unchanged_once(&mut self, symbol: &str) -> bool {
        let whole = whole(self.before, self.after, symbol);
        if whole.changed.is_some() {
            self.cause.clone_from(&whole.changed);
            return false;
        }
        if let Some(same) = &whole.same
            && !((self.described || same.described) && (self.introspects || same.introspects))
        {
            // What the runs left in the others is the same.
            let cause = self.cause.clone();
            let states = self.states;
            let left =
                |name: &&String| states.0.contains_key(*name) || states.1.contains_key(*name);
            if same.asked.iter().filter(left).all(|n| self.same_state(n)) {
                self.checked.extend(same.checked.iter().cloned());
                self.members.extend(same.members.iter().cloned());
                self.described |= same.described;
                self.introspects |= same.introspects;
                self.dynamic |= same.dynamic;
                return true;
            }
            self.cause = cause;
        }
        self.code_unchanged(symbol)
    }

    /// `code_unchanged` for a method bound to `receivers` (the before and
    /// the after object): a call of a method of an attribute of its
    /// receiver that holds a value from outside the analyzed code
    /// (`self._cache.set(...)` with `_cache` a `diskcache.Cache(...)`) goes
    /// outside, whatever the call graph guessed for `.set`.
    fn code_unchanged_on(
        &mut self,
        symbol: &str,
        receivers: Option<(&value::Object, &value::Object)>,
    ) -> bool {
        // Through which function the walk came to each one.
        let mut from: HashMap<String, String> = HashMap::default();
        let mut now = symbol.to_owned();
        let same = self.walk_code(symbol, receivers, &mut now, &mut from);
        // All on the way to the changed one lead to it.
        if !same && self.quick && !(self.described && self.introspects) {
            let mut changed = self.facts.changed.borrow_mut();
            let mut next = Some(now);
            while let Some(s) = next {
                next = from.remove(&s);
                changed.insert(s);
            }
        }
        same
    }

    /// See [`Cx::code_unchanged_on`]: `now` is the function being looked at
    /// and `from`, for a quick question, the one that led to each.
    fn walk_code(
        &mut self,
        symbol: &str,
        receivers: Option<(&value::Object, &value::Object)>,
        now: &mut String,
        from: &mut HashMap<String, String>,
    ) -> bool {
        let mut todo = vec![symbol.to_owned()];
        let mut seen = BTreeSet::new();
        let mut by_receiver = false;
        let mut known = 0;
        loop {
            if self.quick {
                for s in todo.iter().skip(known) {
                    if s != now && s != symbol && !from.contains_key(s) {
                        from.insert(s.clone(), now.clone());
                    }
                }
            }
            let Some(s) = todo.pop() else { break };
            known = todo.len();
            if self.checked.contains(&s) || !seen.insert(s.clone()) {
                continue;
            }
            now.clone_from(&s);
            if self.quick && self.facts.changed.borrow().contains(&s) {
                return false;
            }
            // Found changed before (the receiver only matters for `symbol`).
            if (receivers.is_none() || s != symbol)
                && let Some(why) = self.failed.get(&s)
            {
                self.cause.clone_from(why);
                return false;
            }
            let facts = self.function_facts(&s);
            match facts.code {
                Code::Same => {}
                Code::Described => self.described = true,
                Code::Changed => {
                    self.cause = Some(Cause::Changed(s.clone()));
                    self.sure = true;
                    return false;
                }
            }
            if !self.same_import_changes(&s) {
                self.cause = Some(self.import_change(&s));
                return false;
            }
            if !self.same_bindings(&s, &mut todo) {
                return false;
            }
            for (i, side) in self.sides(&s, &facts).iter().enumerate() {
                let env = if i == 0 { self.before } else { self.after };
                let Some(side) = side else {
                    self.cause = Some(Cause::Other(format!("{s} is not in both versions")));
                    return false;
                };
                self.members.extend(side.members.iter().cloned());
                self.introspects |= side.introspects;
                self.dynamic |= side.dynamic;
                if self.described && self.introspects {
                    self.cause = Some(Cause::Other(format!(
                        "a docstring or an annotation {s} may read changed"
                    )));
                    return false;
                }
                let receiver = receivers
                    .filter(|_| s == symbol)
                    .map(|(b, a)| if i == 0 { b } else { a })
                    .zip(side.this.as_ref().filter(|(n, _)| n == "self"));
                // Methods and properties of the receiver's class it uses
                // through `self.x` (calls the call graph may have missed,
                // properties read, methods passed on): their code counts.
                if let Some((obj, (_, attrs))) = &receiver {
                    let methods = (attrs.iter())
                        .filter_map(|a| env.enums().find_method(&obj.class, a))
                        .map(|(m, _)| m);
                    todo.extend(methods);
                }
                // Call targets of its call sites (methods included).
                for call in &side.calls {
                    if let Some((obj, (this, _))) = &receiver
                        && outside_attribute_call(&call.label, this, obj)
                    {
                        by_receiver = true;
                        continue;
                    }
                    if call.unnamed {
                        self.cause = Some(Cause::Other(format!(
                            "which function {}() runs is not known",
                            call.label
                        )));
                        return false;
                    }
                    for t in &call.targets {
                        match t {
                            Target::Function(f) => todo.push(f.clone()),
                            Target::Class(class) if !self.class_unchanged(class) => return false,
                            Target::Class(_) => {}
                        }
                    }
                }
                // What functions and classes defined in it run.
                todo.extend(side.inside.iter().cloned());
                let checked = self
                    .check_names(&side.reads, &mut todo)
                    .and_then(|()| self.check_names(&side.decorators, &mut todo));
                if let Err(full) = checked {
                    if self.cause.is_none() && !self.quick {
                        self.cause = Some(self.read_cause(&s, &full));
                    }
                    return false;
                }
            }
        }
        if by_receiver {
            seen.remove(symbol);
        }
        self.checked.extend(seen);
        true
    }

    /// A module-level name made by the same source in both versions and
    /// changed by nothing at import time.
    fn module_source_unchanged(&self, full: &str) -> bool {
        let (b, a) = (self.before.enums(), self.after.enums());
        b.module_objects.get(full) == a.module_objects.get(full)
            && module_expr_text(self.before, full) == module_expr_text(self.after, full)
            && !changed_at_import(b, full)
            && !changed_at_import(a, full)
    }

    /// Whether what `name` stands for in the code of `module` is the same
    /// in both versions.
    fn name_unchanged(&mut self, module: &str, name: &str) -> bool {
        let [b, a] = names_of_module(self, module, name);
        if b != a {
            return self.moved_unchanged(&format!("{module}.{name}"), b, a);
        }
        let Some(full) = b else {
            return true;
        };
        match self.module_name(&full) {
            Name::Function => self.code_unchanged(&full),
            Name::Ok => true,
            Name::Unsafe => false,
        }
    }

    /// What a module-level name a function reads is, for `code_unchanged`.
    fn module_name(&mut self, full: &str) -> Name {
        let (b, a) = (self.before.enums(), self.after.enums());
        if self.before.function(full).is_some() || self.after.function(full).is_some() {
            return Name::Function;
        }
        if b.records.contains_key(full) || a.records.contains_key(full) {
            return if self.class_unchanged(full) {
                Name::Ok
            } else {
                Name::Unsafe
            };
        }
        if b.classes.contains_key(full) || a.classes.contains_key(full) {
            return if self.enum_unchanged(full) {
                Name::Ok
            } else {
                Name::Unsafe
            };
        }
        // What statements of the module put into it (`TABLE["a"] = f`).
        if b.module_updates.contains_key(full) || a.module_updates.contains_key(full) {
            let key = format!("updates {full}");
            let same = if self.classes.insert(key.clone()) {
                let mut called = Vec::new();
                let same = self.same_updates(full, &mut called)
                    && called.iter().all(|f| self.code_unchanged(f));
                if !same {
                    self.classes_failed.insert(key, self.cause.clone());
                }
                same
            } else {
                !self.classes_failed.contains_key(&key)
            };
            if !same {
                self.sure = false;
                self.asked.insert(full.to_owned());
                let left = |s: &State| matches!(s.get(full), Some(Some(_)));
                let both = left(self.states.0) && left(self.states.1);
                return if both && self.same_state(full) {
                    Name::Ok
                } else {
                    Name::Unsafe
                };
            }
        }
        // A type alias (`Handler = Callable[[Request], Response]`).
        if let (Some(x), Some(y)) = (b.type_aliases.get(full), a.type_aliases.get(full))
            && x == y
        {
            return Name::Ok;
        }
        // A sentinel (`MISSING = object()`): never changed.
        if let (Some(x), Some(y)) = (b.module_objects.get(full), a.module_objects.get(full))
            && x == y
            && x.class == "object"
            && x.args.is_empty()
            && x.kwargs.is_empty()
        {
            return Name::Ok;
        }
        // A logger (`log = logging.getLogger(__name__)`): its methods do
        // nothing a result can see. A compiled pattern never changes.
        if let (Some(x), Some(y)) = (b.module_objects.get(full), a.module_objects.get(full))
            && x == y
            && matches!(
                x.class.as_str(),
                "logging.getLogger" | "collections.namedtuple" | "namedtuple" | "re.compile"
            )
        {
            return Name::Ok;
        }
        // An alias of a builtin (`_map, _filter = map, filter`).
        if (self.facts.aliases).get(full.to_owned(), |full| {
            let alias = builtin_alias(self.before, full);
            alias.is_some() && builtin_alias(self.after, full) == alias
        }) {
            return Name::Ok;
        }
        // A name the module has through `from m import *` only.
        if let Some((module, name)) = full.rsplit_once('.')
            && let [Some(from), Some(other)] =
                [self.before, self.after].map(|e| eval::starred(e, module, name))
            && from == other
        {
            let known = |e: &dyn SimEnv| {
                (from.rsplit_once('.')).is_some_and(|(m, _)| e.parsed_module(m).is_some())
            };
            return match known(self.before) || known(self.after) {
                true => self.module_name(&from),
                false => Name::Ok,
            };
        }
        // A sentinel instance (`EMPTY = EmptyType()`) of an unchanged class
        // with no `__init__` and only special methods that read it.
        if let (Some(x), Some(y)) = (b.module_objects.get(full), a.module_objects.get(full))
            && x == y
            && x.args.is_empty()
            && x.kwargs.is_empty()
            && let Some(r) = b.record_def(&x.class)
            && r.opaque.is_none()
            && r.methods.keys().all(|m| {
                matches!(
                    m.as_str(),
                    "__repr__"
                        | "__str__"
                        | "__bool__"
                        | "__len__"
                        | "__hash__"
                        | "__eq__"
                        | "__ne__"
                )
            })
            && r.class_exprs.is_empty()
            && !changed_at_import(b, full)
            && !changed_at_import(a, full)
            && self.class_unchanged(&x.class.clone())
        {
            return Name::Ok;
        }
        self.sure = false;
        // An immutable value computed at import time from the same source
        // (`_re_type = type(re.compile(""))`, `WORD = re.compile(...)`).
        if let (Some(tb), Some(ta)) = (
            module_expr_text(self.before, full),
            module_expr_text(self.after, full),
        ) && tb == ta
            && immutable_expr(&tb)
            && !changed_at_import(b, full)
            && !changed_at_import(a, full)
        {
            return Name::Ok;
        }
        // A value computed once at import time from the same source, never
        // changed in place, from names that are themselves unchanged.
        let key = format!("expr {full}");
        if let (Some(tb), Some(ta)) = (
            module_expr_text(self.before, full),
            module_expr_text(self.after, full),
        ) && tb == ta
            && !changed_at_import(b, full)
            && !changed_at_import(a, full)
        {
            // Seen before (from the other version's code, or in a cycle):
            // what it was found then.
            if !self.classes.insert(key.clone()) {
                return if let Some(why) = self.classes_failed.get(&key) {
                    self.cause.clone_from(why);
                    Name::Unsafe
                } else {
                    Name::Ok
                };
            }
        }
        if let (Some(tb), Some(ta)) = (
            module_expr_text(self.before, full),
            module_expr_text(self.after, full),
        ) && tb == ta
            && !changed_at_import(b, full)
            && !changed_at_import(a, full)
            && let Some(parsed) = crate::languages::python::nesting::parse_expression(&tb)
            && let Some((module, _)) = full.rsplit_once('.')
        {
            let mut names = Names::default();
            names.visit_expr(parsed.expr());
            let ok = names
                .0
                .iter()
                .filter(|n| !names.1.contains(*n))
                .all(|n| self.name_unchanged(module, n));
            if !ok {
                self.classes_failed.insert(key, self.cause.clone());
            }
            return if ok { Name::Ok } else { Name::Unsafe };
        }
        // A plain class of the code: the same source, unchanged methods and
        // module names it reads.
        if let Some(ok) = self.plain_class_unchanged(full) {
            return if ok { Name::Ok } else { Name::Unsafe };
        }
        if self.same_state(full) {
            return Name::Ok;
        }
        // State a run can change, or an expression computed at import time.
        if b.module_exprs.contains_key(full)
            || a.module_exprs.contains_key(full)
            || b.module_objects.contains_key(full)
            || a.module_objects.contains_key(full)
            || b.global_initials.contains_key(full)
            || a.global_initials.contains_key(full)
            || b.module_changed.contains(full)
            || a.module_changed.contains(full)
        {
            // Neither run used it: what the import gave it.
            self.asked.insert(full.to_owned());
            let untouched = !self.states.0.contains_key(full) && !self.states.1.contains_key(full);
            let same = untouched && self.bound_alike(full);
            self.sure = false;
            return match same {
                true => Name::Ok,
                false => Name::Unsafe,
            };
        }
        if self.bound_alike(full) {
            return Name::Ok;
        }
        self.sure = false;
        match (b.constant(full), a.constant(full)) {
            (Some(x), Some(y)) if x.same(&y) && !holds_code(&x) => Name::Ok,
            (None, None) => {
                // A module of the code, or a name outside it (an import of
                // the standard library or a package): the same in both.
                if b.modules.contains(full) || a.modules.contains(full) {
                    Name::Ok
                } else if full.contains('.')
                    && full.split('.').next().is_some_and(|top| b.has_package(top))
                {
                    // A name of the analyzed code the index does not know.
                    match self.missing(full) || self.given_by_module(full) {
                        true => Name::Ok,
                        false => Name::Unsafe,
                    }
                } else {
                    Name::Ok
                }
            }
            _ => Name::Unsafe,
        }
    }

    /// Whether the module of the name `full` has no such name in either
    /// version: an import of it fails, or finds what no Python file gives.
    fn missing(&self, full: &str) -> bool {
        let Some((module, name)) = full.rsplit_once('.') else {
            return false;
        };
        ["__name__", "__file__", "__package__"].contains(&name)
            || [self.before, self.after].into_iter().all(|env| {
                env.parsed_module(module).is_some()
                    && !env.enums().unread.contains(full)
                    && eval::bound_as(env, module, name).is_none()
                    && eval::bound_as(env, module, "__getattr__").is_none()
            })
    }

    /// Whether the `__getattr__` of its module gives the name `full` in both
    /// versions, by unchanged code.
    fn given_by_module(&mut self, full: &str) -> bool {
        let Some((module, name)) = full.rsplit_once('.') else {
            return false;
        };
        self.asked.insert(full.to_owned());
        let by = format!("{module}.__getattr__");
        [self.before, self.after].into_iter().all(|env| {
            eval::bound_as(env, module, name).is_none()
                && !env.enums().unread.contains(full)
                && env.function(&by).is_some()
        }) && !self.states.0.contains_key(full)
            && !self.states.1.contains_key(full)
            && self.code_unchanged(&by)
    }

    /// Whether the same statements bind the name `full` of a module in both
    /// versions, in a branch or a block (`try: import gevent`), from what
    /// is itself unchanged, and nothing else changes it.
    fn bound_alike(&mut self, full: &str) -> bool {
        let Some(targets) =
            (self.facts.bindings).get(full.to_owned(), |f| self.bound_from(f).map(Rc::new))
        else {
            return false;
        };
        // What a run did with a value that can change.
        self.asked.insert(full.to_owned());
        let (b, a) = self.states;
        let plain = |v: &Option<Value>| match v {
            None | Some(Value::List(_) | Value::Dict(_) | Value::Set(..) | Value::Gen(_)) => false,
            Some(Value::Object(o)) => value::is_external(&o.class) && o.attrs.borrow().is_empty(),
            Some(_) => true,
        };
        let known = match (b.get(full), a.get(full)) {
            (Some(Some(x)), Some(Some(y))) => {
                let (x, y) = (x.clone(), y.clone());
                plain(&Some(x.clone())) && plain(&Some(y.clone()))
                    || self.same(&x, &y, 0) == Some(true)
            }
            (x, y) => x.is_none_or(plain) && y.is_none_or(plain),
        };
        if !known {
            return false;
        }
        let key = format!("bound {full}");
        if !self.classes.insert(key.clone()) {
            return !self.classes_failed.contains_key(&key);
        }
        let [b, a] = &*targets;
        let same = b.len() == a.len()
            && b.iter().zip(a).all(|(b, a)| {
                if b != a {
                    return self.moved_unchanged(full, b.clone(), a.clone());
                }
                let Some(t) = b else { return true };
                if self.before.enums().modules.contains(t) {
                    return self.before.parsed_module(t).map(|m| &m.text)
                        == self.after.parsed_module(t).map(|m| &m.text);
                }
                match self.module_name(t) {
                    Name::Function => self.code_unchanged(t),
                    Name::Ok => true,
                    Name::Unsafe => false,
                }
            });
        if !same {
            self.classes_failed.insert(key, self.cause.clone());
        }
        same
    }

    /// The names that the statements binding `full` read or import, in each
    /// version, by what they stand for; `None` when the statements differ
    /// (see [`Self::bound_alike`]).
    fn bound_from(&self, full: &str) -> Option<[Vec<Option<String>>; 2]> {
        let (module, name) = full.rsplit_once('.')?;
        let sides = [self.before, self.after];
        let mut texts = Vec::new();
        for env in sides {
            if changed_at_import(env.enums(), full)
                || env.enums().module_replayed.contains_key(full)
            {
                return None;
            }
            texts.push(eval::binding_texts(env, module, name)?);
        }
        if texts[0] != texts[1] {
            return None;
        }
        Some(sides.map(|env| {
            let package = env
                .parsed_module(module)
                .is_some_and(|m| m.path.ends_with("__init__.py"));
            let mut names = Names::default();
            let mut targets = Vec::new();
            for stmt in eval::binding_statements(env, module, name) {
                names.visit_stmt(stmt);
                eval::imports_in(stmt, &mut |s| {
                    for (k, target) in enums::import_aliases(module, package, s) {
                        names.1.insert(k);
                        targets.push(Some(env.enums().resolve_dotted(target)));
                    }
                });
            }
            let read = names.0.iter().filter(|n| !names.1.contains(*n));
            targets.extend(read.map(|n| name_of_module(env, module, n)));
            targets
        }))
    }

    /// Whether the module-level name `full` holds the same after both runs:
    /// they left equal values in it, or neither used it and the same code
    /// gives it its value at import.
    fn same_state(&mut self, full: &str) -> bool {
        self.asked.insert(full.to_owned());
        let (b, a) = self.states;
        match (b.get(full), a.get(full)) {
            (Some(Some(x)), Some(Some(y))) => {
                let key = format!("state {full}");
                // In a cycle (the value refers to code that reads it): what
                // the rest of the comparison finds.
                if !self.classes.insert(key.clone()) {
                    return match self.classes_failed.get(&key) {
                        Some(why) => {
                            self.cause.clone_from(why);
                            false
                        }
                        None => true,
                    };
                }
                let same = self.same(x, y, 0) == Some(true);
                if !same {
                    self.classes_failed.insert(key, self.cause.clone());
                }
                same
            }
            (None, None) => {
                let (b, a) = (self.before.enums(), self.after.enums());
                match (b.import_digest(full), a.import_digest(full)) {
                    (Some(x), Some(y)) => x == y || self.same_import_runs(full),
                    (None, None) => {
                        !changed_at_import(b, full)
                            && !changed_at_import(a, full)
                            && b.global_initials
                                .get(full)
                                .is_some_and(|x| a.global_initials.get(full) == Some(x))
                    }
                    _ => false,
                }
            }
            _ => false,
        }
    }

    /// The name bound at import that an outside value is, or is read from:
    /// `app.conf` for `app.conf.limits[0]`.
    fn import_name<'n>(&self, label: &'n str) -> Option<&'n str> {
        let word = |c: char| c.is_alphanumeric() || c == '_' || c == '.';
        let mut name = &label[..label.find(|c| !word(c)).unwrap_or(label.len())];
        let known = |e: &enums::EnumIndex, name: &str| {
            e.import_digest(name).is_some() || e.module_external.contains_key(name)
        };
        loop {
            if [self.before, self.after]
                .iter()
                .all(|e| known(e.enums(), name))
            {
                return Some(name);
            }
            name = name.rsplit_once('.')?.0;
        }
    }

    /// The digests of the code that gives the outside value being compared
    /// its value at import differ: whether that code is still the same.
    fn same_import_of_named(&mut self) -> Option<bool> {
        let label = self.named.clone()?;
        let full = self.import_name(&label)?;
        if self.same_import_runs(full) {
            return Some(true);
        }
        if let Some(code) = import_runs::changed(self.before, self.after, full)
            && self.outside.is_none()
        {
            self.outside = Some(outside::computed(&label, full, &code));
        }
        self.cause = Some(Cause::Other(format!(
            "{full} is computed by other code at import time"
        )));
        None
    }

    /// Whether a module is the same in both versions with all it can run
    /// and read: its text and that of every module of the code it imports,
    /// also in functions, and what the import leaves in their names. Not
    /// known where one of them imports by a computed name.
    fn module_same(&mut self, name: &str) -> bool {
        match self.module_change(name) {
            Ok(()) => true,
            Err(cause) => {
                self.cause = cause.or(self.cause.take());
                false
            }
        }
    }

    /// The first change found in the module `name` or in what it imports;
    /// `None`: what is there is not known.
    fn module_change(&self, name: &str) -> Result<(), Option<Cause>> {
        let sides = [self.before, self.after];
        let mut todo = vec![name.to_owned()];
        let mut seen = BTreeSet::new();
        while let Some(m) = todo.pop() {
            if !seen.insert(m.clone()) {
                continue;
            }
            let (b, a) = match sides.map(|e| e.parsed_module(&m)) {
                [Some(b), Some(a)] => (b, a),
                // Outside the repository.
                [None, None] => continue,
                _ => {
                    return Err(Some(Cause::Changed(format!("the module {m}"))));
                }
            };
            if b.text != a.text {
                return Err(Some(Cause::Changed(format!("the module {m}"))));
            }
            if ["importlib", "__import__", "exec(", "runpy"]
                .iter()
                .any(|by_name| b.text.contains(by_name))
            {
                return Err(None);
            }
            for env in sides {
                todo.extend(env.enums().modules_imported(b, &m));
            }
        }
        // Names of these modules that other code of the import sets.
        let inside = |full: &str| {
            full.match_indices('.')
                .any(|(at, _)| seen.contains(&full[..at]))
        };
        let mut set: BTreeSet<&String> = BTreeSet::new();
        for env in sides {
            let e = env.enums();
            set.extend(
                (e.module_changed.iter())
                    .chain(e.module_stored.keys())
                    .chain(e.class_changed.keys())
                    .filter(|full| inside(full)),
            );
        }
        match set.into_iter().all(|full| self.same_import_runs(full)) {
            true => Ok(()),
            false => Err(None),
        }
    }

    /// Whether the import runs the same code for the value of `full`, a
    /// module-level name or a class attribute, in both versions.
    fn same_import_runs(&self, full: &str) -> bool {
        let of = |env| import_runs::digest(env, full);
        of(self.before).is_some_and(|b| of(self.after) == Some(b))
    }

    /// For a class statement of the code (not a record): whether its source
    /// is the same and everything its body reads is unchanged. `None` when
    /// `full` is not a class statement in both versions.
    fn plain_class_unchanged(&mut self, full: &str) -> Option<bool> {
        let (_, module) = class_source(self.before, full)?;
        let code = code::class_code(self.before, self.after, full)?;
        if let Some(why) = self.classes_failed.get(full) {
            self.cause.clone_from(why);
            return Some(false);
        }
        if !self.classes.insert(full.to_owned()) {
            return Some(true);
        }
        self.described |= code == Code::Described;
        let same = if code == Code::Changed {
            self.cause = Some(Cause::Changed(format!("the class {full}")));
            self.sure = true;
            Some(false)
        } else if !self.same_import_changes(full) {
            self.cause = Some(self.import_change(full));
            Some(false)
        } else {
            self.class_body_unchanged(full, &module)
        };
        if same != Some(true) {
            self.classes.remove(full);
            self.classes_failed
                .insert(full.to_owned(), self.cause.clone());
        }
        same
    }

    /// Whether an Enum class, its methods and the classes of the analyzed
    /// code it derives from are the same in both versions.
    fn enum_unchanged(&mut self, class: &str) -> bool {
        let (b, a) = (self.before.enums(), self.after.enums());
        let line = b.enum_line(class);
        if line != a.enum_line(class) {
            self.cause = Some(Cause::Changed(format!("the class {class}")));
            return false;
        }
        line.into_iter().all(|c| {
            self.plain_class_unchanged(c)
                .unwrap_or_else(|| b.body_of(c).is_none() && a.body_of(c).is_none())
        })
    }

    /// Whether the class body writes the value of a member in the same way
    /// in both versions, and what makes the value of it is the same code.
    fn member_unchanged(&mut self, class: &str, name: &str) -> bool {
        let written = |env: &dyn SimEnv| {
            let def = env.enums().classes.get(class)?;
            let member = def.members.iter().find(|m| m.name == name)?;
            let (start, end) = member.expr?;
            let module = env.parsed_module(&def.module)?;
            module
                .text
                .get(start as usize..end as usize)
                .map(str::to_owned)
        };
        let text = written(self.before);
        if text.is_none() || text != written(self.after) {
            return false;
        }
        ["__new__", "__init__"].iter().all(|m| {
            let of = |env: &dyn SimEnv| env.enums().find_method(class, m).map(|(s, _)| s);
            match (of(self.before), of(self.after)) {
                (None, None) => true,
                (Some(b), Some(a)) => b == a && self.code_unchanged(&b),
                _ => false,
            }
        })
    }

    /// `plain_class_unchanged` for a class with the same source.
    fn class_body_unchanged(&mut self, full: &str, module: &str) -> Option<bool> {
        let Some(m) = self.before.parsed_module(module) else {
            return Some(false);
        };
        let Some(class) = find_class(&m.ast.body, &full[module.len() + 1..]) else {
            return Some(false);
        };
        let mut names = Names::default();
        let mut methods = Vec::new();
        for stmt in &class.body {
            if let Stmt::FunctionDef(f) = stmt {
                methods.push(symbol_in(full, &f.name));
                for d in &f.decorator_list {
                    names.visit_expr(&d.expression);
                }
            } else {
                names.visit_stmt(stmt);
            }
        }
        for d in &class.decorator_list {
            names.visit_expr(&d.expression);
        }
        if let Some(args) = &class.arguments {
            for a in args.args.iter() {
                names.visit_expr(a);
            }
            for k in args.keywords.iter() {
                names.visit_expr(&k.value);
            }
        }
        for n in names.0 {
            if names.1.contains(&n) {
                continue;
            }
            if !self.name_unchanged(module, &n) {
                return Some(false);
            }
        }
        Some(methods.iter().all(|f| {
            self.before.function(f).is_none() && self.after.function(f).is_none()
                || self.code_unchanged(f)
        }))
    }

    /// A class of the code with the same definition and unchanged methods.
    fn class_unchanged(&mut self, class: &str) -> bool {
        self.class_unchanged_on(class, None)
    }

    /// `class_unchanged` for the class of `receivers` (the before and the
    /// after object), whose methods' calls on its outside attributes go
    /// outside (see `code_unchanged_on`).
    fn class_unchanged_on(
        &mut self,
        class: &str,
        receivers: Option<(&value::Object, &value::Object)>,
    ) -> bool {
        if let Some(why) = self.classes_failed.get(class) {
            if receivers.is_none() {
                self.cause.clone_from(why);
                return false;
            }
            self.classes.remove(class);
        }
        if !self.classes.insert(class.to_owned()) {
            return true;
        }
        let same = self.class_methods_unchanged(class, receivers);
        if !same && self.cause.is_none() {
            self.cause = Some(Cause::Other(format!(
                "what the class {class} runs cannot be followed"
            )));
        }
        // What holds for this receiver need not hold for another object.
        if receivers.is_some() {
            self.classes.remove(class);
        }
        if !same && receivers.is_none() {
            self.classes_failed
                .insert(class.to_owned(), self.cause.clone());
        }
        same
    }

    /// Whether `class` is one of the standard library, not of the analyzed
    /// code.
    fn modelled(&self, class: &str) -> bool {
        let top = class.split('.').next().unwrap_or(class);
        class.contains('.')
            && [self.before, self.after].iter().all(|env| {
                let e = env.enums();
                !e.classes.contains_key(class) && !e.has_package(top)
            })
    }

    /// See [`same_definition`].
    fn same_definition(&self, class: &str) -> bool {
        (self.facts.defined).get(class.to_owned(), |c| {
            same_definition(self.before, self.after, c)
        })
    }

    fn class_methods_unchanged(
        &mut self,
        class: &str,
        receivers: Option<(&value::Object, &value::Object)>,
    ) -> bool {
        let b = self.before.enums();
        // An object of the standard library the evaluator models: what it
        // holds is compared.
        if self.modelled(class) {
            return true;
        }
        let Some(rb) = b.record_def(class) else {
            self.cause = Some(Cause::Other(format!(
                "the class {class} is not one the run follows"
            )));
            return false;
        };
        if !self.same_definition(class) {
            self.cause = Some(Cause::Changed(format!("the class {class}")));
            self.sure = true;
            return false;
        }
        let differs = std::iter::once(class)
            .chain(rb.bases.iter().map(String::as_str))
            .find(|c| !self.same_import_changes(c));
        if let Some(c) = differs {
            self.cause = Some(self.import_change(c));
            return false;
        }
        let mut called = Vec::new();
        if !std::iter::once(class)
            .chain(rb.bases.iter().map(String::as_str))
            .all(|c| self.same_class_body(c, &mut called))
            || !called.iter().all(|f| self.code_unchanged(f))
        {
            return false;
        }
        let methods: Vec<String> = std::iter::once(class.to_owned())
            .chain(rb.bases.iter().cloned())
            .flat_map(|c| {
                b.record_def(&c)
                    .map(|r| {
                        r.methods
                            .keys()
                            .map(|m| r.symbol_of(&c, m))
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default()
            })
            .collect();
        methods.iter().all(|m| {
            self.before.function(m).is_none() && self.after.function(m).is_none()
                || match receivers {
                    None => self.code_unchanged(m),
                    Some(_) => self.code_unchanged_on(m, receivers),
                }
        })
    }
}

/// The cause for a class or function with the same source.
fn altered(symbol: &str) -> String {
    format!("the code that changes the attributes of {symbol} at import time may have changed")
}

enum Name {
    Function,
    Ok,
    Unsafe,
}

/// Whether a class has the same definition in both versions. The index
/// keeps the places of the expressions in a class body, which move with
/// every line added above it: their text is compared instead.
fn same_definition(before: &dyn SimEnv, after: &dyn SimEnv, class: &str) -> bool {
    use crate::languages::python::enums::{FieldDefault, RecordDef};
    fn without_places(env: &dyn SimEnv, class: &str) -> Option<(RecordDef, Vec<String>)> {
        let mut def = env.enums().record_def(class)?.clone();
        def.at = 0;
        let text = |module: &str, start: u32, end: u32| {
            env.parsed_module(module)?
                .text
                .get(start as usize..end as usize)
                .map(str::to_owned)
        };
        let mut texts = Vec::new();
        for place in def.class_exprs.values_mut() {
            texts.push(text(&def.module, place[0], place[1])?);
            *place = [0, 0];
        }
        for f in &mut def.fields {
            if let FieldDefault::Lambda { module, start, end }
            | FieldDefault::Expr { module, start, end } = &mut f.default
            {
                texts.push(text(module, *start, *end)?);
                (*start, *end) = (0, 0);
            }
            for w in f.hooks.iter_mut().flat_map(|h| h.written()) {
                texts.push(text(&w.module, w.start, w.end)?);
                (w.start, w.end) = (0, 0);
            }
        }
        Some((def, texts))
    }
    match (
        before.enums().record_def(class),
        after.enums().record_def(class),
    ) {
        (Some(_), Some(_)) => {
            let (x, y) = (without_places(before, class), without_places(after, class));
            x.is_some() && x == y
        }
        _ => false,
    }
}

/// Plain values: equal or not (`None` when they hold code or are not
/// fully known).
fn plain(x: &Value, y: &Value) -> Option<bool> {
    if holds_code(x)
        || holds_code(y)
        || crate::languages::python::value::holds_unknown_attr(x)
        || crate::languages::python::value::holds_unknown_attr(y)
    {
        return None;
    }
    // Values from outside that may differ in a set.
    let outside = value::holds_external(x) || value::holds_external(y);
    (x.same(y) || !outside).then(|| x.same(y))
}

fn holds_code(v: &Value) -> bool {
    super::holds_function(v)
}

/// The functions, coroutines and classes a value is or holds in containers.
fn callables(v: &Value, depth: usize, out: &mut Vec<Value>) {
    match v {
        _ if depth > 5 => {}
        Value::Func(_) | Value::Coro(_) | Value::Class(_) => out.push(v.clone()),
        Value::List(l) => l.borrow().iter().for_each(|v| callables(v, depth + 1, out)),
        Value::Tuple(t) => t.iter().for_each(|v| callables(v, depth + 1, out)),
        Value::Dict(d) => d.borrow().iter().for_each(|(k, v)| {
            callables(k, depth + 1, out);
            callables(v, depth + 1, out);
        }),
        _ => {}
    }
}

/// A value whose behavior is code: a function, a class, a module or a
/// generator.
fn is_code(v: &Value) -> bool {
    matches!(
        v,
        Value::Func(_) | Value::Coro(_) | Value::Module(_) | Value::Gen(_) | Value::Class(_)
    )
}

/// Plain data or an object of the analyzed code: never equal to code.
fn is_data(v: &Value) -> bool {
    match v {
        Value::None
        | Value::Bool(_)
        | Value::Int(_)
        | Value::BigInt(_)
        | Value::Float(_)
        | Value::Str(_)
        | Value::Bytes(_)
        | Value::Decimal(_)
        | Value::List(_)
        | Value::Tuple(_)
        | Value::Dict(_)
        | Value::Set(..) => true,
        Value::Object(o) => !value::is_placeholder(&o.class),
        _ => false,
    }
}

/// Whether the call `label` (`self._cache.set`) calls a method of an
/// attribute of the receiver `this` that holds a value from outside the
/// analyzed code in `obj`.
fn outside_attribute_call(label: &str, this: &str, obj: &value::Object) -> bool {
    let mut parts = label.split('.');
    if parts.next() != Some(this) {
        return false;
    }
    let (Some(attr), Some(_)) = (parts.next(), parts.next()) else {
        return false;
    };
    is_identifier(attr)
        && obj.attrs.borrow().iter().any(|(k, v)| {
            k == attr && matches!(v, Value::Object(o) if value::is_external(&o.class))
        })
}

/// The source of the class statement `full` and its module.
fn class_source(env: &dyn SimEnv, full: &str) -> Option<(String, String)> {
    let mut end = full.len();
    while let Some(i) = full[..end].rfind('.') {
        let module = &full[..i];
        if let Some(m) = env.parsed_module(module) {
            let class = find_class(&m.ast.body, &full[i + 1..])?;
            let start = class
                .decorator_list
                .first()
                .map_or(class.range().start(), |d| d.range().start());
            return m
                .text
                .get(start.to_usize()..class.range().end().to_usize())
                .map(|t| (t.to_owned(), module.to_owned()));
        }
        end = i;
    }
    None
}

/// Whether the class `full`, or a base class of it, binds `name` in its
/// body: a method, a property or a class attribute with a value. An
/// annotation alone binds nothing. Bases are those of the class record
/// (in any module, ParallelSSH's `hosts` became a property of a base class
/// in another module), else bases named in the same module.
pub(crate) fn class_binds(env: &dyn SimEnv, full: &str, name: &str) -> bool {
    fn own(class: &ruff_python_ast::StmtClassDef, name: &str) -> bool {
        class.body.iter().any(|s| match s {
            Stmt::FunctionDef(f) => f.name.as_str() == name,
            Stmt::Assign(a) => a
                .targets
                .iter()
                .any(|t| matches!(t, Expr::Name(n) if n.id.as_str() == name)),
            Stmt::AnnAssign(a) => {
                a.value.is_some() && matches!(&*a.target, Expr::Name(n) if n.id.as_str() == name)
            }
            _ => false,
        })
    }
    fn same_module(
        body: &[Stmt],
        class: &ruff_python_ast::StmtClassDef,
        name: &str,
        depth: usize,
    ) -> bool {
        own(class, name)
            || (depth < 4
                && class.bases().iter().any(|b| match b {
                    Expr::Name(n) => find_class(body, n.id.as_str()).is_some_and(|c| {
                        !std::ptr::eq(c, class) && same_module(body, c, name, depth + 1)
                    }),
                    _ => false,
                }))
    }
    fn located<'a>(
        env: &'a dyn SimEnv,
        full: &str,
    ) -> Option<(&'a [Stmt], &'a ruff_python_ast::StmtClassDef)> {
        let mut end = full.len();
        while let Some(i) = full[..end].rfind('.') {
            if let Some(m) = env.parsed_module(&full[..i]) {
                return find_class(&m.ast.body, &full[i + 1..]).map(|c| (&m.ast.body[..], c));
            }
            end = i;
        }
        None
    }
    if let Some(rec) = env.enums().record_def(full)
        && std::iter::once(full)
            .chain(rec.bases.iter().map(String::as_str))
            .any(|c| located(env, c).is_some_and(|(_, class)| own(class, name)))
    {
        return true;
    }
    located(env, full).is_some_and(|(body, class)| same_module(body, class, name, 0))
}

/// The class statement at dotted `path` (`Outer.Inner`) in `body`.
fn find_class<'a>(body: &'a [Stmt], path: &str) -> Option<&'a ruff_python_ast::StmtClassDef> {
    let (head, rest) = path
        .split_once('.')
        .map_or((path, None), |(h, r)| (h, Some(r)));
    let class = body.iter().find_map(|s| match s {
        Stmt::ClassDef(c) if c.name.as_str() == head => Some(c),
        _ => None,
    })?;
    match rest {
        None => Some(class),
        Some(r) => find_class(&class.body, r),
    }
}

/// The statement of the class `full` and its module.
pub(crate) fn class_at<'e>(
    env: &'e dyn SimEnv,
    full: &str,
) -> Option<(
    &'e ruff_python_ast::StmtClassDef,
    &'e crate::languages::python::ParsedModule,
)> {
    let mut end = full.len();
    while let Some(i) = full[..end].rfind('.') {
        if let Some(m) = env.parsed_module(&full[..i]) {
            return Some((find_class(&m.ast.body, &full[i + 1..])?, m));
        }
        end = i;
    }
    None
}

/// The source of a lambda inside `container`.
fn lambda_text(env: &dyn SimEnv, container: &str, start: u32, end: u32) -> Option<String> {
    let m = env.parsed_module(module_around(env, container)?)?;
    m.text.get(start as usize..end as usize).map(str::to_owned)
}

/// The module of a function, a class or a module.
fn module_around<'c>(env: &'c dyn SimEnv, container: &'c str) -> Option<&'c str> {
    if let Some(m) = env.module_of(container) {
        return Some(m);
    }
    let mut name = container;
    while env.parsed_module(name).is_none() {
        name = name.rsplit_once('.')?.0;
    }
    Some(name)
}

/// Names a function body reads, and the names it binds.
#[derive(Default)]
struct Names(BTreeSet<String>, BTreeSet<String>);

/// Attributes read through the receiver name (`self.x`).
struct SelfAttrs(String, BTreeSet<String>);

impl<'a> Visitor<'a> for SelfAttrs {
    fn visit_expr(&mut self, e: &'a Expr) {
        if let Expr::Attribute(a) = e
            && matches!(a.value.as_ref(), Expr::Name(n) if n.id.as_str() == self.0)
        {
            self.1.insert(a.attr.to_string());
        }
        walk_expr(self, e);
    }
}

impl<'a> Visitor<'a> for Names {
    fn visit_expr(&mut self, e: &'a Expr) {
        if let Expr::Name(n) = e {
            if n.ctx.is_load() {
                self.0.insert(n.id.to_string());
            } else {
                self.1.insert(n.id.to_string());
            }
        }
        walk_expr(self, e);
    }

    fn visit_stmt(&mut self, s: &'a Stmt) {
        match s {
            Stmt::FunctionDef(f) => {
                self.1.insert(f.name.to_string());
            }
            Stmt::ClassDef(c) => {
                self.1.insert(c.name.to_string());
            }
            _ => walk_stmt(self, s),
        }
    }
}

/// The names a function's body reads (nested functions and lambdas
/// included) that are not its own, or `None` when its source is not found.
fn function_reads(env: &dyn SimEnv, f: &FuncVal) -> Option<BTreeSet<String>> {
    let mut names = Names::default();
    match &f.lambda {
        Some((c, s, e)) => {
            let text = lambda_text(env, c, *s, *e)?;
            let parsed = crate::languages::python::nesting::parse_expression(&text)?;
            names.visit_expr(parsed.expr());
        }
        None => {
            let (def, _, _) = env.function(&f.symbol)?;
            ReadsAll(&mut names.0).visit_body(&def.body);
            let own = crate::languages::python::flow::local_names(def);
            names.0.retain(|n| !own.contains(n));
            for d in &def.decorator_list {
                names.visit_expr(&d.expression);
            }
        }
    }
    // `locals()`, `vars()`, `eval` and `exec` can read any name.
    if ["locals", "vars", "eval", "exec"]
        .iter()
        .any(|n| names.0.contains(*n))
    {
        return None;
    }
    Some(names.0)
}

/// Every name loaded anywhere in a body, nested functions included.
struct ReadsAll<'n>(&'n mut BTreeSet<String>);

impl<'a> Visitor<'a> for ReadsAll<'_> {
    fn visit_expr(&mut self, e: &'a Expr) {
        if let Expr::Name(n) = e
            && n.ctx.is_load()
        {
            self.0.insert(n.id.to_string());
        }
        walk_expr(self, e);
    }
    fn visit_stmt(&mut self, s: &'a Stmt) {
        if let Stmt::Nonlocal(n) = s {
            self.0.extend(n.names.iter().map(|x| x.to_string()));
        }
        walk_stmt(self, s);
    }
}

/// The builtin a module name is another name of, when it is bound once, at
/// the top level (`_map = map`, `_map, _filter = map, filter`).
fn builtin_alias<'e>(env: &'e dyn SimEnv, full: &str) -> Option<&'e str> {
    let (module, short) = full.rsplit_once('.')?;
    let m = env.parsed_module(module)?;
    fn builtin(e: &Expr) -> Option<&str> {
        let name = e.as_name_expr()?.id.as_str();
        matches!(
            name,
            "map"
                | "filter"
                | "zip"
                | "range"
                | "len"
                | "sorted"
                | "reversed"
                | "iter"
                | "next"
                | "isinstance"
                | "getattr"
                | "setattr"
                | "hasattr"
                | "callable"
                | "min"
                | "max"
                | "sum"
                | "any"
                | "all"
                | "abs"
                | "repr"
                | "str"
                | "int"
                | "float"
                | "bool"
                | "list"
                | "tuple"
                | "dict"
                | "set"
                | "frozenset"
                | "enumerate"
                | "type"
                | "id"
                | "hash"
                | "chr"
                | "ord"
        )
        .then_some(name)
    }
    let mut found = 0;
    let mut of = None;
    for stmt in &m.ast.body {
        let mut names = Names::default();
        names.visit_stmt(stmt);
        if !names.1.contains(short) {
            continue;
        }
        found += 1;
        if let Stmt::Assign(a) = stmt
            && a.targets.len() == 1
        {
            let named = |t: &Expr| matches!(t, Expr::Name(n) if n.id.as_str() == short);
            of = match (&a.targets[0], a.value.as_ref()) {
                (Expr::Tuple(t), Expr::Tuple(v)) if t.elts.len() == v.elts.len() => {
                    let mut pairs = t.elts.iter().zip(&v.elts);
                    pairs.find(|(t, _)| named(t)).and_then(|(_, v)| builtin(v))
                }
                (t, v) if named(t) => builtin(v),
                _ => None,
            };
        }
    }
    of.filter(|_| found == 1)
}

/// How many times `stmts` bind `var` (a binding in a loop counts twice),
/// and whether they declare it `nonlocal`.
fn bindings(stmts: &[Stmt], var: &str) -> (usize, bool) {
    struct B<'v> {
        var: &'v str,
        count: usize,
        loops: usize,
        nonlocal: bool,
        /// Functions and classes inside: what they bind is their own.
        inside: usize,
    }
    impl B<'_> {
        fn imported(&mut self, names: &[ruff_python_ast::Alias]) {
            let binds = names.iter().any(|a| match &a.asname {
                Some(x) => x.as_str() == self.var,
                None => {
                    let name = a.name.as_str();
                    name == "*" || name.split('.').next() == Some(self.var)
                }
            });
            if binds && self.inside == 0 {
                self.count += 2;
            }
        }
    }
    impl<'a> Visitor<'a> for B<'_> {
        fn visit_except_handler(&mut self, h: &'a ruff_python_ast::ExceptHandler) {
            // `except E as var:` binds it and takes it away again.
            let ruff_python_ast::ExceptHandler::ExceptHandler(x) = h;
            if self.inside == 0 && x.name.as_ref().is_some_and(|n| n.as_str() == self.var) {
                self.count += 2;
            }
            ruff_python_ast::visitor::walk_except_handler(self, h);
        }
        fn visit_pattern(&mut self, p: &'a ruff_python_ast::Pattern) {
            use ruff_python_ast::Pattern as P;
            let name = match p {
                P::MatchAs(x) => x.name.as_ref(),
                P::MatchStar(x) => x.name.as_ref(),
                P::MatchMapping(x) => x.rest.as_ref(),
                _ => None,
            };
            if self.inside == 0 && name.is_some_and(|n| n.as_str() == self.var) {
                self.count += 2;
            }
            ruff_python_ast::visitor::walk_pattern(self, p);
        }
        fn visit_expr(&mut self, e: &'a Expr) {
            if let Expr::Name(n) = e
                && !n.ctx.is_load()
                && self.inside == 0
                && n.id.as_str() == self.var
            {
                self.count += if self.loops > 0 { 2 } else { 1 };
            }
            walk_expr(self, e);
        }
        fn visit_stmt(&mut self, s: &'a Stmt) {
            match s {
                Stmt::Nonlocal(n) if n.names.iter().any(|x| x.as_str() == self.var) => {
                    self.nonlocal = true;
                }
                Stmt::FunctionDef(f) => {
                    if f.name.as_str() == self.var && self.inside == 0 {
                        self.count += if self.loops > 0 { 2 } else { 1 };
                    }
                    self.inside += 1;
                    walk_stmt(self, s);
                    self.inside -= 1;
                }
                Stmt::ClassDef(c) => {
                    if c.name.as_str() == self.var && self.inside == 0 {
                        self.count += 2;
                    }
                    self.inside += 1;
                    walk_stmt(self, s);
                    self.inside -= 1;
                }
                Stmt::Import(i) => self.imported(&i.names),
                Stmt::ImportFrom(i) => self.imported(&i.names),
                Stmt::Global(g) if g.names.iter().any(|x| x.as_str() == self.var) => {
                    self.count += 2;
                }
                Stmt::For(_) | Stmt::While(_) => {
                    self.loops += 1;
                    walk_stmt(self, s);
                    self.loops -= 1;
                }
                _ => walk_stmt(self, s),
            }
        }
    }
    let mut b = B {
        var,
        count: 0,
        loops: 0,
        nonlocal: false,
        inside: 0,
    };
    b.visit_body(stmts);
    (b.count, b.nonlocal)
}

/// What the import that binds `var` in a function's body, functions inside
/// left out, imports: a dotted path.
fn local_import(
    body: &[Stmt],
    module_name: &str,
    module: &crate::languages::python::ParsedModule,
    var: &str,
) -> Option<String> {
    use crate::languages::python::enums::{absolute, is_package};
    let mut found = None;
    for st in body {
        eval::imports_in(st, &mut |st| match st {
            Stmt::Import(i) => {
                for a in &i.names {
                    match &a.asname {
                        Some(x) if x.as_str() == var => found = Some(a.name.to_string()),
                        None if a.name.split('.').next() == Some(var) => {
                            found = Some(var.to_owned());
                        }
                        _ => {}
                    }
                }
            }
            Stmt::ImportFrom(i) => {
                let from = i.module.as_ref().map(|m| m.id.as_str());
                let from = absolute(module_name, is_package(module), i.level, from);
                let name =
                    (i.names.iter()).find(|a| a.asname.as_ref().unwrap_or(&a.name).as_str() == var);
                if let (Some(from), Some(a)) = (from, name) {
                    found = Some(format!("{from}.{}", a.name));
                }
            }
            _ => {}
        });
    }
    found
}

/// `var` is bound at most once in `def` (a parameter or one assignment
/// outside loops) and no nested function declares it `nonlocal`.
fn binds_once(def: &ruff_python_ast::StmtFunctionDef, var: &str) -> bool {
    let (mut count, nonlocal) = bindings(&def.body, var);
    if def.parameters.iter().any(|p| p.name().as_str() == var) {
        count += 1;
    }
    count <= 1 && !nonlocal
}

/// `def` binds `var` only before the one `def inner` among its top-level
/// statements, and nothing declares it `nonlocal`: when `inner` is made,
/// the variable already holds its last value (`index_size = ...` under an
/// `if`, then `def _decor(func): ...`).
fn binds_before(def: &ruff_python_ast::StmtFunctionDef, var: &str, inner: &str) -> bool {
    let mut at = def
        .body
        .iter()
        .enumerate()
        .filter(|(_, s)| matches!(s, Stmt::FunctionDef(f) if f.name.as_str() == inner));
    let (Some((i, _)), None) = (at.next(), at.next()) else {
        return false;
    };
    bindings(&def.body[i + 1..], var).0 == 0 && !bindings(&def.body, var).1
}

/// The source of a module name's expression.
fn module_expr_text(env: &dyn SimEnv, full: &str) -> Option<String> {
    let &[start, end] = env.enums().module_exprs.get(full)?;
    let (module, _) = full.rsplit_once('.')?;
    let m = env.parsed_module(module)?;
    m.text.get(start as usize..end as usize).map(str::to_owned)
}

/// An expression whose value nothing can change: a call of `type`,
/// `object`, `frozenset` or `re.compile`, or a tuple of literals.
fn immutable_expr(text: &str) -> bool {
    let Some(parsed) = crate::languages::python::nesting::parse_expression(text) else {
        return false;
    };
    fn literal(e: &Expr) -> bool {
        match e {
            Expr::StringLiteral(_)
            | Expr::BytesLiteral(_)
            | Expr::NumberLiteral(_)
            | Expr::BooleanLiteral(_)
            | Expr::NoneLiteral(_) => true,
            Expr::Tuple(t) => t.elts.iter().all(literal),
            _ => false,
        }
    }
    match parsed.expr() {
        // A logger (`log = logging.getLogger(__name__)`): its methods do
        // nothing a result can see.
        Expr::Call(c)
            if matches!(c.func.as_ref(),
                Expr::Attribute(a) if a.attr.as_str() == "getLogger"
                    && matches!(a.value.as_ref(), Expr::Name(n) if n.id.as_str() == "logging"))
                && c.arguments.keywords.is_empty()
                && c.arguments.args.iter().all(|a| {
                    literal(a) || matches!(a, Expr::Name(n) if n.id.as_str() == "__name__")
                }) =>
        {
            true
        }
        Expr::Call(c) => {
            let name = match c.func.as_ref() {
                Expr::Name(n) => n.id.to_string(),
                Expr::Attribute(a) => match a.value.as_ref() {
                    Expr::Name(n) => format!("{}.{}", n.id, a.attr),
                    _ => return false,
                },
                _ => return false,
            };
            matches!(
                name.as_str(),
                "type"
                    | "object"
                    | "frozenset"
                    | "re.compile"
                    | "namedtuple"
                    | "collections.namedtuple"
            ) && c.arguments.keywords.is_empty()
                && c.arguments.args.iter().all(|a| {
                    literal(a)
                        || matches!(a, Expr::Call(inner) if matches!(inner.func.as_ref(),
                            Expr::Attribute(x) if x.attr.as_str() == "compile"))
                        || matches!(a, Expr::Attribute(_) | Expr::BinOp(_))
                })
        }
        // An alias of a builtin function (`_map = map`).
        Expr::Name(n) => matches!(
            n.id.as_str(),
            "map"
                | "filter"
                | "zip"
                | "range"
                | "len"
                | "str"
                | "int"
                | "list"
                | "dict"
                | "tuple"
                | "set"
                | "frozenset"
                | "sorted"
                | "reversed"
                | "iter"
                | "next"
                | "callable"
        ),
        e => literal(e),
    }
}

fn is_identifier(s: &str) -> bool {
    !s.is_empty()
        && s.chars().all(|c| c.is_alphanumeric() || c == '_')
        && !s.starts_with(|c: char| c.is_ascii_digit())
}

/// Whether something at import time changes module-level name `full`
/// (also only attributes stored on it, which the two versions may store
/// differently).
fn changed_at_import(e: &crate::languages::python::enums::EnumIndex, full: &str) -> bool {
    e.module_changed.contains(full) || e.module_stored.contains_key(full)
}
