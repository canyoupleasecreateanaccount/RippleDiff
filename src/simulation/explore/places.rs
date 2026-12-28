//! Attributes and names of modules that code the entry does not run sets
//! before it is called: `self.model = None` in a constructor and
//! `self.model = build()` in `fit()`, `instance = None` and a function that
//! binds it with `global instance`. A function that needs them fails on
//! every input made up for it (`'NoneType' object has no attribute ...`);
//! what the code stores there is tried instead.

use std::cell::RefCell;
use std::collections::BTreeSet;

use ruff_python_ast::visitor::{Visitor, walk_stmt};
use ruff_python_ast::{Expr, ExprContext, Stmt, StmtFunctionDef};

use super::{
    Literals, annotation_type, exception_of, held_candidates, objects, outside_stub, push,
    receiver, telling,
};
use crate::languages::python::enums::dotted;
use crate::languages::python::eval::{OUTSIDE_BASE_MISUSE, SimEnv, literal_default};
use crate::languages::python::value::{NewVal, Value};
use crate::model::{CaseResult, Exploration, ExploreCase, RunStatus, SideRun};

/// Rounds that give values to more places.
pub(super) const ROUNDS: usize = 4;
/// Most places given a value.
const MOST: usize = 12;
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
    places.retain(|p| !given.contains(p));
    // `init(request)` sets this one and others: without them the function
    // only gets to the next that is missing.
    let mut together = BTreeSet::new();
    READS.with(|reads| {
        let reads = reads.borrow();
        for (env, place) in envs.iter().flat_map(|e| places.iter().map(move |p| (e, p))) {
            together.extend(set_with(*env, place, &reads));
        }
    });
    let new = |p: &String| !given.contains(p) && !places.contains(p);
    let together: Vec<String> = together.into_iter().filter(new).collect();
    let room = MOST.saturating_sub(given.len());
    places.into_iter().chain(together).take(room).collect()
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
        classes.extend(index.derived_from(owner));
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
        let body = env.parsed_module(&rec.module).and_then(|parsed| {
            let within = class.strip_prefix(rec.module.as_str())?.strip_prefix('.')?;
            let mut body = &parsed.ast.body[..];
            for part in within.split('.') {
                body = body.iter().find_map(|s| match s {
                    Stmt::ClassDef(c) if c.name.id.as_str() == part => Some(&c.body[..]),
                    _ => None,
                })?;
            }
            in_body(body, &rec.module)
        });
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
    let (owner, name) = place.rsplit_once('.').unwrap_or(("", place));
    let label = format!("{}.{name}", owner.rsplit('.').next().unwrap_or(owner));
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
    let none_only = |env: &&dyn SimEnv| !all_stores(*env, place).is_empty();
    if !outside && out.is_empty() && plain.is_empty() && envs.iter().any(none_only) {
        return vec![Value::None];
    }
    // What nothing tells the type of, and what is known to be one of
    // several literals.
    if outside || out.is_empty() && plain.is_empty() {
        let at = out.len().min(1);
        out.insert(at, outside_stub(&label));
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
