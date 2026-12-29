//! Attributes and names of modules that code the entry does not run sets
//! before it is called: `self.model = None` in a constructor and
//! `self.model = build()` in `fit()`, `instance = None` and a function that
//! binds it with `global instance`. A function that needs them fails on
//! every input made up for it (`'NoneType' object has no attribute ...`);
//! what the code stores there is tried instead.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{Expr, ExprContext, Stmt, StmtFunctionDef};

use super::{
    Literals, MethodKind, annotation_type, exception_of, held_candidates, method_kind, objects,
    outside_stub, push, receiver, telling,
};
use crate::languages::python::enums::dotted;
use crate::languages::python::eval::{OUTSIDE_BASE_MISUSE, SET_BEFORE, SimEnv, literal_default};
use crate::languages::python::value::{NewVal, Value, is_synthesized};
use crate::model::{CaseResult, Exploration, ExploreCase, NodeKind, RunStatus, SideRun};

/// Rounds that give values to more places.
pub(super) const ROUNDS: usize = 4;
/// Most places given a value.
const MOST: usize = 12;
/// Places a round can always add.
const AT_LEAST: usize = 3;
/// Most values tried for one.
const VALUES: usize = 2;

thread_local! {
    /// The places the runs failed on since [`begin`].
    static SEEN: RefCell<BTreeSet<String>> = const { RefCell::new(BTreeSet::new()) };
    /// The attribute names the explored code reads.
    static READS: RefCell<BTreeSet<String>> = const { RefCell::new(BTreeSet::new()) };
}

pub(super) fn begin() {
    SEEN.with(|s| s.borrow_mut().clear());
}

/// Takes the attribute names the explored code reads.
pub(super) fn reads(names: &BTreeSet<String>) {
    READS.with(|r| r.borrow_mut().clone_from(names));
}

/// Takes the places the runs of a case failed on.
pub(super) fn note(runs: [&SideRun; 2]) {
    for run in runs {
        if let Some(place) = &run.none_place {
            SEEN.with(|s| s.borrow_mut().insert(place.clone()));
        }
    }
}

/// The class and attribute of `'Trainer' object has no attribute 'model'`:
/// the error a run ended with, or what it stopped at because a base class
/// from outside may have the attribute.
fn missing(error: &str) -> Option<(&str, &str)> {
    let rest = match error.strip_prefix("AttributeError: '") {
        Some(rest) => rest,
        None => error
            .rsplit_once(OUTSIDE_BASE_MISUSE)?
            .1
            .strip_prefix("'")?,
    };
    let (class, rest) = rest.split_once("' object has no attribute '")?;
    Some((class, rest.split_once('\'')?.0))
}

fn error(r: &CaseResult) -> Option<&str> {
    let stopped = |why: &&str| r.status == RunStatus::Unknown && missing(why).is_some();
    exception_of(r.status, r.reason.as_deref(), r.result.as_ref())
        .or_else(|| r.reason.as_deref().filter(stopped))
}

/// Whether most cases of `e` fail for want of a value some place has to
/// hold.
pub(super) fn fails_for_want(e: &Exploration) -> bool {
    let wants = |r: &CaseResult| {
        error(r).is_some_and(|why| {
            why.contains("NoneType") || missing(why).is_some_and(|(class, _)| class != "NoneType")
        })
    };
    let failing = |c: &&ExploreCase| wants(&c.before) && wants(&c.after);
    e.cases.iter().filter(failing).count() * 2 > e.cases.len()
}

/// The share of the cases of `e` in which a version came to an end.
pub(super) fn ran_through(e: &Exploration) -> f64 {
    let done = |r: &CaseResult| r.status == RunStatus::Value && error(r).is_none();
    let any = |c: &&ExploreCase| done(&c.before) || done(&c.after);
    e.cases.iter().filter(any).count() as f64 / e.cases.len().max(1) as f64
}

/// The places the cases of `e` need a value for that other code sets,
/// besides those `given` already.
pub(super) fn wanted(
    e: &Exploration,
    given: &BTreeSet<String>,
    envs: &[&dyn SimEnv],
) -> BTreeSet<String> {
    let mut places = SEEN.with(|s| s.borrow().clone());
    // Those the object does not have at all: `None` is a value for them.
    let mut lacking = BTreeSet::new();
    for c in &e.cases {
        for why in [&c.before, &c.after].into_iter().filter_map(error) {
            let Some((class, name)) = missing(why) else {
                continue;
            };
            for env in envs {
                let named = env.enums().named_classes(class);
                lacking.extend(named.map(|class| format!("{class}.{name}")));
            }
        }
    }
    let set = |env: &&dyn SimEnv, p: &str| {
        !stores(*env, p).is_empty() || annotated(*env, p).is_some_and(|ty| ty.contains(':'))
    };
    places.retain(|p| envs.iter().any(|env| set(env, p)));
    lacking.retain(|p| {
        (envs.iter()).any(|env| set(env, p) || !all_stores(*env, p).is_empty())
            || of_another_base(envs, p)
    });
    places.append(&mut lacking);
    let is_given = |p: &str| given.contains(p) || given.contains(&format!("{p}{SET_BEFORE}"));
    places.retain(|p| !is_given(p));
    // `init(request)` sets this one and others: without them the function
    // only gets to the next that is missing.
    let mut together = BTreeSet::new();
    READS.with(|reads| {
        let reads = reads.borrow();
        for (env, place) in envs.iter().flat_map(|e| places.iter().map(move |p| (e, p))) {
            together.extend(set_with(*env, place, &reads));
        }
    });
    let new = |p: &String| !is_given(p) && !places.contains(p);
    let together: Vec<String> = together.into_iter().filter(new).collect();
    // What an object lacks is needed, whatever was given before.
    let room = MOST.saturating_sub(given.len()).max(AT_LEAST);
    places.into_iter().chain(together).take(room).collect()
}

/// The attributes and names of modules `entry` reads (or, unless `own`, any
/// of the code it runs reads from the same object) that need not hold what
/// a constructor or the module leaves there: another function sets them, or
/// they start empty and others fill them (`self.items = []`).
pub(super) fn state(entry: &str, envs: &[&dyn SimEnv], own: bool) -> BTreeSet<String> {
    // What the entry itself reads first: there is room for a few.
    let mut out: Vec<String> = Vec::new();
    for env in envs {
        let Some((def, ..)) = env.function(entry) else {
            continue;
        };
        if let Some(MethodKind::Instance(class)) = method_kind(*env, entry) {
            if own {
                let read = receiver::field_accesses(def, ExprContext::Load);
                let read = read.unwrap_or_default().into_keys();
                let places = read.map(|name| format!("{class}.{name}"));
                out.extend(places.filter(|place| changes(*env, place)));
            } else {
                out.extend(read_of(*env, &class, &reached(*env, entry)));
            }
        }
        // `def report(db: Database)`, connected by `db.initialize()`.
        if !own && let Some(module) = env.module_of(entry) {
            for class in classes_given(*env, module, def) {
                out.extend(read_of(*env, &class, &reached(*env, entry)));
            }
        }
        let functions = match own {
            true => vec![entry.to_owned()],
            false => reached(*env, entry),
        };
        for function in functions {
            let (Some((def, ..)), Some(module)) =
                (env.function(&function), env.module_of(&function))
            else {
                continue;
            };
            let mut names = Names::default();
            names.visit_body(&def.body);
            for name in names.read.difference(&names.bound) {
                let full = env.enums().resolve(module, &[name]);
                let full = full.unwrap_or_else(|| format!("{module}.{name}"));
                if changes_in_module(*env, &full) {
                    out.push(full);
                } else if let Some(object) = env.enums().module_objects.get(&full) {
                    // `registry = Registry()`, filled by `register`.
                    out.extend(filled_by_others(*env, &object.class));
                }
            }
        }
    }
    let mut places = BTreeSet::new();
    for place in out {
        if places.len() < MOST {
            places.insert(format!("{place}{SET_BEFORE}"));
        }
    }
    places
}

/// The attributes that `functions` read of an object of `class`, or of one
/// its constructor makes for it (`self.session = Session()`), and that need
/// not hold what the constructors leave there.
fn read_of(env: &dyn SimEnv, class: &str, functions: &[String]) -> Vec<String> {
    let index = env.enums();
    let of = |function: &String| match method_kind(env, function) {
        Some(MethodKind::Instance(owner)) => Some(owner),
        _ => None,
    };
    let is = |class: &str, owner: &str| {
        class == owner || (index.line_of(class)).is_some_and(|line| line.contains(&owner))
    };
    // The class of the object an attribute of `class` holds.
    let mut held: BTreeMap<String, Option<String>> = BTreeMap::new();
    let mut out: Vec<String> = Vec::new();
    let mut later: Vec<(String, String)> = Vec::new();
    for function in functions {
        let Some((owner, (def, ..))) = of(function).zip(env.function(function)) else {
            continue;
        };
        if !is(class, &owner) {
            later.push((owner, function.clone()));
            continue;
        }
        for chain in Chains::of(def) {
            let place = format!("{class}.{}", chain[0]);
            if changes(env, &place) {
                out.push(place);
                continue;
            }
            let of_held = (held.entry(chain[0].clone())).or_insert_with(|| made_for(env, &place));
            let (Some(of_held), Some(name)) = (of_held, chain.get(1)) else {
                continue;
            };
            match index.find_method(of_held, name) {
                // A property, or a method the call graph has.
                Some((method, _)) => later.push((of_held.clone(), method)),
                None => out.extend(set_by_others(env, function, of_held, name)),
            }
        }
    }
    for (owner, function) in later {
        let holds = held.values().flatten().find(|held| is(held, &owner));
        if let (Some(held), Some((def, ..))) = (holds, env.function(&function)) {
            for chain in Chains::of(def) {
                out.extend(set_by_others(env, &function, held, &chain[0]));
            }
        }
    }
    let mut seen = BTreeSet::new();
    out.retain(|place| seen.insert(place.clone()));
    out
}

/// The attribute `name` of an object of `class`, when code sets it after
/// the constructor: a method of the class, or the module `function` or the
/// class is in.
fn set_by_others(env: &dyn SimEnv, function: &str, class: &str, name: &str) -> Option<String> {
    let place = format!("{class}.{name}");
    let index = env.enums();
    if name.starts_with("__") || index.find_method(class, name).is_some() {
        return None;
    }
    let of_class = index.record_def(class).map(|r| r.module.as_str());
    let is_set = |module: Option<&str>| {
        module.and_then(|m| env.parsed_module(m)).is_some_and(|m| {
            let set = m.names.attributes_set.get_or_init(|| {
                let mut found = AttributesSet::default();
                found.visit_body(&m.ast.body);
                found.0
            });
            set.contains(name)
        })
    };
    (changes(env, &place) || is_set(of_class) || is_set(env.module_of(function))).then_some(place)
}

/// The class of the object that a constructor makes for the attribute
/// `place`, takes from a module or is given: `self.session = Session()`,
/// `= Session.load()`, `= the_session`, `= session` for a parameter
/// `session: Session`.
fn made_for(env: &dyn SimEnv, place: &str) -> Option<String> {
    let index = env.enums();
    let mut classes = stores(env, place).into_iter().map(|s| {
        let value = s.value?;
        if value.is_name_expr()
            && let Some(ty) = made_type(env, &s)
        {
            return class_of_type(&ty);
        }
        let Expr::Call(call) = value else {
            let name = dotted(value)?;
            let full = index.resolve(&s.module, &name);
            let full = full.unwrap_or_else(|| format!("{}.{}", s.module, name.join(".")));
            return Some(index.module_objects.get(&full)?.class.to_string());
        };
        let full = index.resolve(&s.module, &dotted(&call.func)?)?;
        if index.record_def(&full).is_some() {
            return Some(full);
        }
        let (class, name) = full.rsplit_once('.')?;
        (index.record_def(class).is_some() && index.find_method(class, name).is_some())
            .then(|| class.to_owned())
    });
    let first = classes.next()??;
    classes.all(|c| c.as_ref() == Some(&first)).then_some(first)
}

/// `pkg.db.Database` of `object:pkg.db.Database`.
fn class_of_type(ty: &str) -> Option<String> {
    let ty = ty.strip_prefix("optional:").unwrap_or(ty);
    ty.strip_prefix("object:").map(str::to_owned)
}

/// The classes of the analyzed code the parameters of `def` are written to
/// take.
fn classes_given(env: &dyn SimEnv, module: &str, def: &StmtFunctionDef) -> BTreeSet<String> {
    let p = &def.parameters;
    (p.posonlyargs.iter().chain(&p.args).chain(&p.kwonlyargs))
        .filter_map(|p| {
            let annotation = p.parameter.annotation.as_deref()?;
            class_of_type(&annotation_type(env, module, Some(annotation))?)
        })
        .collect()
}

/// The attributes statements set on objects, but for `self.x = ...`.
#[derive(Default)]
struct AttributesSet(crate::fast::HashSet<String>);

impl<'e> Visitor<'e> for AttributesSet {
    fn visit_expr(&mut self, expr: &'e Expr) {
        if let Expr::Attribute(a) = expr
            && a.ctx == ExprContext::Store
            && !matches!(&*a.value, Expr::Name(n) if n.id.as_str() == "self")
        {
            self.0.insert(a.attr.id.to_string());
        }
        walk_expr(self, expr);
    }
}

/// What a method reads of its object: `["session", "user"]` for
/// `self.session.user.name`, in order.
struct Chains<'e> {
    receiver: &'e str,
    found: Vec<Vec<String>>,
}

impl<'e> Chains<'e> {
    fn of(def: &'e StmtFunctionDef) -> Vec<Vec<String>> {
        let p = &def.parameters;
        let Some(me) = p.posonlyargs.iter().chain(&p.args).next() else {
            return Vec::new();
        };
        let mut chains = Chains {
            receiver: me.parameter.name.id.as_str(),
            found: Vec::new(),
        };
        chains.visit_body(&def.body);
        chains.found
    }
}

impl<'e> Visitor<'e> for Chains<'e> {
    fn visit_expr(&mut self, expr: &'e Expr) {
        if let Some(parts) = dotted(expr)
            && let [me, names @ ..] = parts.as_slice()
            && *me == self.receiver
            && !names.is_empty()
        {
            let names = names.iter().take(2).map(|n| (*n).to_owned()).collect();
            if !self.found.contains(&names) {
                self.found.push(names);
            }
            return;
        }
        walk_expr(self, expr);
    }
}

/// `entry` and the functions it calls, nearest first.
fn reached(env: &dyn SimEnv, entry: &str) -> Vec<String> {
    const LOOKED_AT: usize = 40;
    reached_of(env, entry, LOOKED_AT).0
}

/// About `most` of [`reached`], and whether these are all.
pub(super) fn reached_of(env: &dyn SimEnv, entry: &str, most: usize) -> (Vec<String>, bool) {
    let mut all = vec![entry.to_owned()];
    let mut at = 0;
    while at < all.len() && all.len() < most {
        let calls = env.flow().nodes_of(&all[at]);
        let calls: Vec<&String> = calls
            .filter(|(_, n)| n.kind == NodeKind::Callsite)
            .flat_map(|(id, _)| env.call_targets(id).into_iter().flatten())
            .collect();
        for target in calls {
            if env.function(target).is_some() && !all.contains(target) {
                all.push(target.clone());
            }
        }
        at += 1;
    }
    let complete = at == all.len();
    (all, complete)
}

/// The attributes the constructor of `class` leaves to other code to fill.
fn filled_by_others(env: &dyn SimEnv, class: &str) -> Vec<String> {
    // Those of the objects it makes or takes from a module too.
    const DEEP: usize = 3;
    let mut out = Vec::new();
    let mut classes = vec![class.to_owned()];
    let mut at = 0;
    while let Some(class) = classes.get(at).filter(|_| at < DEEP).cloned() {
        at += 1;
        let init = env.enums().find_method(&class, "__init__");
        let def = init.and_then(|(symbol, _)| env.function(&symbol));
        let set = def.and_then(|(def, ..)| receiver::field_accesses(def, ExprContext::Store));
        for name in set.unwrap_or_default().into_keys() {
            let place = format!("{class}.{name}");
            if changes(env, &place) {
                out.push(place);
            } else if let Some(held) = made_for(env, &place).filter(|c| !classes.contains(c)) {
                classes.push(held);
            }
        }
    }
    out
}

/// Whether the attribute `place` may hold something else by the time
/// `entry` is called than what the constructor gave it, or is there only
/// when code outside sets it.
fn changes(env: &dyn SimEnv, place: &str) -> bool {
    let Some((class, name)) = place.rsplit_once('.') else {
        return false;
    };
    if name.starts_with("__") || env.enums().find_method(class, name).is_some() {
        return false;
    }
    let all = all_stores(env, place);
    if all.is_empty() {
        return !objects::has_attribute(env, class, name)
            || set_by_name(env, class, name).is_some();
    }
    all.iter().any(|s| {
        let constructs = s.function.is_some_and(|f| {
            matches!(f.name.id.as_str(), "__init__" | "__new__" | "__post_init__")
        });
        match constructs {
            true => s.value.is_some_and(is_empty),
            // The entry too: it may have been called before.
            false => true,
        }
    }) || all
        .iter()
        .all(|s| s.value.is_some_and(Expr::is_none_literal_expr))
}

/// The same of the name `full` of a module.
fn changes_in_module(env: &dyn SimEnv, full: &str) -> bool {
    let Some((owner, name)) = full.rsplit_once('.') else {
        return false;
    };
    let Some(parsed) = env.parsed_module(owner) else {
        return false;
    };
    let mut starts = Vec::new();
    let is_place = |target: &Expr| matches!(target, Expr::Name(n) if n.id.as_str() == name);
    Stores::find(&parsed.ast.body, owner, None, &is_place, &mut starts);
    !starts.is_empty()
        && (starts.iter().any(|s| s.value.is_some_and(is_empty))
            || all_stores(env, full).iter().any(|s| s.function.is_some()))
}

/// `[]`, `{}`, `dict()`, `defaultdict(list)`: a container others fill.
fn is_empty(value: &Expr) -> bool {
    match value {
        Expr::List(l) => l.elts.is_empty(),
        Expr::Dict(d) => d.items.is_empty(),
        Expr::Call(c) => {
            let name = dotted(&c.func).and_then(|parts| parts.last().copied());
            match name {
                Some("list" | "dict" | "set" | "deque" | "OrderedDict" | "Counter") => {
                    c.arguments.args.is_empty()
                }
                Some("defaultdict") => c.arguments.args.len() <= 1,
                _ => false,
            }
        }
        _ => false,
    }
}

/// The names a function reads, and those it binds itself.
#[derive(Default)]
struct Names {
    read: BTreeSet<String>,
    bound: BTreeSet<String>,
}

impl<'e> Visitor<'e> for Names {
    fn visit_expr(&mut self, expr: &'e Expr) {
        if let Expr::Name(n) = expr {
            let names = match n.ctx {
                ExprContext::Load => &mut self.read,
                _ => &mut self.bound,
            };
            names.insert(n.id.to_string());
        }
        walk_expr(self, expr);
    }
}

/// The values to try for a place of [`state`].
pub(super) fn state_values(place: &str, lits: &Literals, envs: &[&dyn SimEnv]) -> Vec<Value> {
    let mut out = values(place, lits, envs);
    out.retain(|v| !matches!(v, Value::None));
    let finite = |v: &Value| matches!(v, Value::Bool(_) | Value::Enum(_));
    if (out.is_empty() || !out.iter().all(finite)) && !out.iter().any(is_outside_stub) {
        out.insert(0, outside_stub(&label(place)));
    }
    out
}

fn is_outside_stub(v: &Value) -> bool {
    matches!(v, Value::Object(o) if is_synthesized(&o.class))
}

/// `Queue.items` of `pkg.models.Queue.items`.
fn label(place: &str) -> String {
    let (owner, name) = place.rsplit_once('.').unwrap_or(("", place));
    format!("{}.{name}", owner.rsplit('.').next().unwrap_or(owner))
}

/// The attributes in `reads` that the methods which set `place` set too, and
/// that no constructor sets.
fn set_with(env: &dyn SimEnv, place: &str, reads: &BTreeSet<String>) -> Vec<String> {
    let Some((class, _)) = place.rsplit_once('.') else {
        return Vec::new();
    };
    let index = env.enums();
    if index.record_def(class).is_none() {
        return Vec::new();
    }
    let sets = |def: &StmtFunctionDef| {
        receiver::field_accesses(def, ExprContext::Store).unwrap_or_default()
    };
    let built: BTreeSet<String> = (index.find_method(class, "__init__"))
        .and_then(|(symbol, _)| env.function(&symbol))
        .map(|(def, ..)| sets(def).into_keys().collect())
        .unwrap_or_default();
    let mut out = Vec::new();
    for def in stores(env, place).iter().filter_map(|s| s.function) {
        for name in sets(def).into_keys() {
            let place = format!("{class}.{name}");
            if reads.contains(&name) && !built.contains(&name) {
                out.push(place);
            }
        }
    }
    out
}

/// Whether the attribute `place` of a class nothing in the analyzed code
/// gives it comes from what the class is combined with: it is a mixin by
/// its name, or a base of a class that has a base outside the code too
/// (`class Trek(PicturesMixin, models.Model)`).
fn of_another_base(envs: &[&dyn SimEnv], place: &str) -> bool {
    let Some((class, name)) = place.rsplit_once('.') else {
        return false;
    };
    let combined = |env: &&dyn SimEnv| {
        let index = env.enums();
        class.ends_with("Mixin")
            || (index.derived_from(class).iter())
                .filter_map(|c| index.module_record(c))
                .any(|r| r.opaque.is_some() || r.bases.iter().any(|b| index.body_of(b).is_none()))
    };
    let known: Vec<_> = (envs.iter())
        .filter(|e| e.enums().record_def(class).is_some())
        .collect();
    !known.is_empty()
        && known
            .iter()
            .all(|e| !objects::has_attribute(**e, class, name))
        && known.iter().any(|e| combined(e))
}

/// What code stores in a place: the expression, and the function it is in.
struct Store<'e> {
    module: String,
    function: Option<&'e StmtFunctionDef>,
    annotation: Option<&'e Expr>,
    /// `None` for a loop variable, a part of what is unpacked.
    value: Option<&'e Expr>,
}

/// The stores of anything but `None`.
fn stores<'e>(env: &'e dyn SimEnv, place: &str) -> Vec<Store<'e>> {
    let mut out = all_stores(env, place);
    out.retain(|s| !s.value.is_some_and(Expr::is_none_literal_expr));
    out
}

fn all_stores<'e>(env: &'e dyn SimEnv, place: &str) -> Vec<Store<'e>> {
    let Some((owner, name)) = place.rsplit_once('.') else {
        return Vec::new();
    };
    let index = env.enums();
    let mut out = Vec::new();
    if index.record_def(owner).is_some() {
        if index.find_method(owner, name).is_some() {
            return Vec::new();
        }
        let line = index.line_of(owner).unwrap_or_default();
        let mut classes: Vec<String> = line.into_iter().map(str::to_owned).collect();
        let derived = index.derived_from(owner);
        classes.extend(derived.iter().cloned());
        for class in classes {
            let Some(rec) = index.record_def(&class) else {
                continue;
            };
            for method in rec.methods.keys() {
                let symbol = rec.symbol_of(&class, method);
                let Some((def, ..)) = env.function(&symbol) else {
                    continue;
                };
                let p = &def.parameters;
                let Some(me) = p.posonlyargs.iter().chain(&p.args).next() else {
                    continue;
                };
                let me = me.parameter.name.id.as_str();
                let is_place = |target: &Expr| {
                    matches!(target, Expr::Attribute(a) if a.attr.id.as_str() == name
                        && matches!(&*a.value, Expr::Name(n) if n.id.as_str() == me))
                };
                let module = env.module_of(&symbol).unwrap_or(&rec.module);
                Stores::find(&def.body, module, Some(def), &is_place, &mut out);
            }
            // `strict = True` in a class derived from this one.
            if class != owner
                && derived.contains(&class)
                && let Some(body) = body_of(env, &class)
            {
                let is_place =
                    |target: &Expr| matches!(target, Expr::Name(n) if n.id.as_str() == name);
                Stores::find(body, &rec.module, None, &is_place, &mut out);
            }
        }
    } else if let Some(parsed) = env.parsed_module(owner) {
        let mut binders = Binders {
            name,
            found: Vec::new(),
        };
        binders.visit_body(&parsed.ast.body);
        let is_place = |target: &Expr| matches!(target, Expr::Name(n) if n.id.as_str() == name);
        for def in binders.found {
            Stores::find(&def.body, owner, Some(def), &is_place, &mut out);
        }
    }
    out
}

/// The functions that bind a name of the module (`global instance`).
struct Binders<'e, 'n> {
    name: &'n str,
    found: Vec<&'e StmtFunctionDef>,
}

impl<'e> Visitor<'e> for Binders<'e, '_> {
    fn visit_stmt(&mut self, stmt: &'e Stmt) {
        if let Stmt::FunctionDef(def) = stmt {
            let mut declares = Declares {
                name: self.name,
                found: false,
            };
            declares.visit_body(&def.body);
            if declares.found {
                self.found.push(def);
            }
        }
        walk_stmt(self, stmt);
    }
}

struct Declares<'n> {
    name: &'n str,
    found: bool,
}

impl<'e> Visitor<'e> for Declares<'_> {
    fn visit_stmt(&mut self, stmt: &'e Stmt) {
        match stmt {
            Stmt::Global(g) => self.found |= g.names.iter().any(|n| n.id.as_str() == self.name),
            Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {}
            _ => walk_stmt(self, stmt),
        }
    }
}

struct Stores<'e, 'o> {
    module: &'o str,
    function: Option<&'e StmtFunctionDef>,
    is_place: &'o dyn Fn(&Expr) -> bool,
    out: &'o mut Vec<Store<'e>>,
}

impl<'e, 'o> Stores<'e, 'o> {
    fn find(
        body: &'e [Stmt],
        module: &'o str,
        function: Option<&'e StmtFunctionDef>,
        is_place: &'o dyn Fn(&Expr) -> bool,
        out: &'o mut Vec<Store<'e>>,
    ) {
        let mut found = Stores {
            module,
            function,
            is_place,
            out,
        };
        found.visit_body(body);
    }

    fn add(&mut self, target: &Expr, annotation: Option<&'e Expr>, value: Option<&'e Expr>) {
        let parts = match target {
            Expr::Tuple(t) => &t.elts,
            Expr::List(l) => &l.elts,
            _ if (self.is_place)(target) => {
                self.out.push(Store {
                    module: self.module.to_owned(),
                    function: self.function,
                    annotation,
                    value,
                });
                return;
            }
            _ => return,
        };
        // `self.x, self.y = 0, None`
        let values = match value {
            Some(Expr::Tuple(v)) if v.elts.len() == parts.len() => Some(&v.elts),
            _ => None,
        };
        for (i, part) in parts.iter().enumerate() {
            self.add(part, None, values.map(|v| &v[i]));
        }
    }
}

impl<'e> Visitor<'e> for Stores<'e, '_> {
    fn visit_stmt(&mut self, stmt: &'e Stmt) {
        match stmt {
            Stmt::FunctionDef(_) | Stmt::ClassDef(_) => return,
            Stmt::Assign(a) => {
                for t in &a.targets {
                    self.add(t, None, Some(&a.value));
                }
            }
            Stmt::AnnAssign(a) => {
                if let Some(v) = a.value.as_deref() {
                    self.add(&a.target, Some(&a.annotation), Some(v));
                }
            }
            Stmt::For(f) => self.add(&f.target, None, None),
            Stmt::With(w) => {
                for item in &w.items {
                    if let Some(v) = item.optional_vars.as_deref() {
                        self.add(v, None, None);
                    }
                }
            }
            _ => {}
        }
        walk_stmt(self, stmt);
    }
}

/// The statements of the body of `class`.
fn body_of<'e>(env: &'e dyn SimEnv, class: &str) -> Option<&'e [Stmt]> {
    let module = env.enums().record_def(class)?.module.as_str();
    let within = class.strip_prefix(module)?.strip_prefix('.')?;
    let mut body = &env.parsed_module(module)?.ast.body[..];
    for part in within.split('.') {
        body = body.iter().find_map(|s| match s {
            Stmt::ClassDef(c) if c.name.id.as_str() == part => Some(&c.body[..]),
            _ => None,
        })?;
    }
    Some(body)
}

/// The value the body of `class`, or of the nearest base that has one,
/// gives the attribute `name`, when a method sets attributes under names it
/// is given: `setattr(self, name.lower(), value)`, `self.__dict__.update(kw)`.
fn set_by_name<'e>(env: &'e dyn SimEnv, class: &str, name: &str) -> Option<&'e Expr> {
    let line = env.enums().line_of(class)?;
    let value = line.iter().find_map(|class| {
        let mut found = Vec::new();
        let is_place = |target: &Expr| matches!(target, Expr::Name(n) if n.id.as_str() == name);
        Stores::find(body_of(env, class)?, "", None, &is_place, &mut found);
        found.pop()?.value
    })?;
    let sets = line.iter().any(|class| {
        let Some(rec) = env.enums().record_def(class) else {
            return false;
        };
        rec.methods.keys().any(|method| {
            let symbol = rec.symbol_of(class, method);
            env.function(&symbol).is_some_and(|(def, ..)| {
                let mut sets = SetsByName(false);
                sets.visit_body(&def.body);
                sets.0
            })
        })
    });
    sets.then_some(value)
}

/// Whether statements set attributes of `self` under names that are not
/// written there.
struct SetsByName(bool);

impl<'e> Visitor<'e> for SetsByName {
    fn visit_expr(&mut self, expr: &'e Expr) {
        let is_self = |e: &Expr| matches!(e, Expr::Name(n) if n.id.as_str() == "self");
        if let Expr::Call(c) = expr {
            self.0 |= match (&*c.func, &*c.arguments.args) {
                (Expr::Name(f), [object, name, _]) if f.id.as_str() == "setattr" => {
                    is_self(object) && !name.is_string_literal_expr()
                }
                (Expr::Attribute(f), _) if f.attr.id.as_str() == "update" => match &*f.value {
                    Expr::Attribute(d) => d.attr.id.as_str() == "__dict__" && is_self(&d.value),
                    Expr::Call(v) => {
                        matches!(&*v.func, Expr::Name(f) if f.id.as_str() == "vars")
                            && v.arguments.args.first().is_some_and(is_self)
                    }
                    _ => false,
                },
                _ => false,
            };
        }
        walk_expr(self, expr);
    }
}

/// The type the code writes for a place: `self.model: Model | None = None`,
/// `model: Model | None = None` in the class or the module.
fn annotated(env: &dyn SimEnv, place: &str) -> Option<String> {
    let (owner, name) = place.rsplit_once('.')?;
    let index = env.enums();
    let in_body = |body: &[Stmt], module: &str| {
        body.iter().find_map(|s| match s {
            Stmt::AnnAssign(a) if matches!(&*a.target, Expr::Name(n) if n.id.as_str() == name) => {
                telling(annotation_type(env, module, Some(&a.annotation)))
            }
            _ => None,
        })
    };
    if index.record_def(owner).is_none() {
        return in_body(&env.parsed_module(owner)?.ast.body, owner);
    }
    for class in index.line_of(owner)? {
        let Some(rec) = index.record_def(class) else {
            continue;
        };
        let body = body_of(env, class).and_then(|body| in_body(body, &rec.module));
        if body.is_some() {
            return body;
        }
        // In the constructor, with `None` for the value.
        let symbol = format!("{class}.__init__");
        let Some((def, ..)) = env.function(&symbol) else {
            continue;
        };
        let written = def.body.iter().find_map(|s| match s {
            Stmt::AnnAssign(a) => match &*a.target {
                Expr::Attribute(t) if t.attr.id.as_str() == name && t.value.is_name_expr() => {
                    telling(annotation_type(env, &rec.module, Some(&a.annotation)))
                }
                _ => None,
            },
            _ => None,
        });
        if written.is_some() {
            return written;
        }
    }
    None
}

/// The values to try for a place.
pub(super) fn values(place: &str, lits: &Literals, envs: &[&dyn SimEnv]) -> Vec<Value> {
    let mut out = Vec::new();
    let mut plain = Vec::new();
    let mut of_type = |ty: &str| {
        for v in typed_values(ty, lits, envs) {
            push(&mut out, v);
        }
    };
    if let Some(ty) = envs.iter().find_map(|env| annotated(*env, place)) {
        of_type(&ty);
    }
    let mut outside = false;
    for env in envs {
        for s in stores(*env, place) {
            if let Some(v) = s.value.and_then(literal_default) {
                push(&mut plain, v);
                continue;
            }
            let ty = telling(annotation_type(*env, &s.module, s.annotation))
                .or_else(|| made_type(*env, &s));
            match ty {
                Some(ty) => of_type(&ty),
                None => outside = true,
            }
        }
    }
    if let Some((class, name)) = place.rsplit_once('.') {
        for value in envs.iter().filter_map(|e| set_by_name(*e, class, name)) {
            if let Some(Value::Bool(b)) = literal_default(value) {
                push(&mut plain, Value::Bool(!b));
            }
        }
    }
    let none_only = |env: &&dyn SimEnv| !all_stores(*env, place).is_empty();
    if !outside && out.is_empty() && plain.is_empty() && envs.iter().any(none_only) {
        return vec![Value::None];
    }
    // What nothing tells the type of, and what is known to be one of
    // several literals.
    if outside || out.is_empty() && plain.is_empty() {
        let at = out.len().min(1);
        out.insert(at, outside_stub(&label(place)));
    }
    for v in plain {
        push(&mut out, v);
    }
    out.retain(|v| !matches!(v, Value::None));
    out.truncate(VALUES);
    out
}

/// The type of what a store puts there.
fn made_type(env: &dyn SimEnv, store: &Store<'_>) -> Option<String> {
    let mut value = store.value?;
    while let Expr::Await(a) = value {
        value = &a.value;
    }
    match value {
        Expr::Call(c) => {
            let parts = dotted(&c.func)?;
            let index = env.enums();
            let Some(full) = index.resolve(&store.module, &parts) else {
                return match parts[..] {
                    ["len"] => Some("int".to_owned()),
                    ["str" | "int" | "float" | "bool" | "list" | "dict" | "set"] => {
                        Some(parts[0].to_owned())
                    }
                    _ => None,
                };
            };
            if index.record_def(&full).is_some() || index.classes.contains_key(&full) {
                // The name of a class says what a call of it makes.
                return telling(annotation_type(env, &store.module, Some(&c.func)));
            }
            let (def, ..) = env.function(&full)?;
            let module = env.module_of(&full)?;
            telling(annotation_type(env, module, def.returns.as_deref()))
        }
        Expr::Name(n) => {
            let p = &store.function?.parameters;
            let given = (p.posonlyargs.iter().chain(&p.args).chain(&p.kwonlyargs))
                .find(|p| p.parameter.name.id == n.id)?;
            let annotation = given.parameter.annotation.as_deref();
            telling(annotation_type(env, &store.module, annotation))
        }
        Expr::FString(_) => Some("str".to_owned()),
        Expr::Compare(_) => Some("bool".to_owned()),
        _ => None,
    }
}

/// Values of the type `ty`: also objects of the classes of the analyzed
/// code, as far as their constructors get.
fn typed_values(ty: &str, lits: &Literals, envs: &[&dyn SimEnv]) -> Vec<Value> {
    let ty = ty.strip_prefix("optional:").unwrap_or(ty);
    let built = ty
        .strip_prefix("object:")
        .and_then(|class| objects::built_objects(class, lits, 1, envs));
    let Some(built) = built else {
        return held_candidates(ty, lits, VALUES, envs).unwrap_or_default();
    };
    let built = built.into_iter().map(|v| match &v {
        Value::New(n) => Value::New(std::rc::Rc::new(NewVal {
            class: n.class.clone(),
            args: n.args.clone(),
            unfinished: true,
        })),
        _ => v,
    });
    built.collect()
}
