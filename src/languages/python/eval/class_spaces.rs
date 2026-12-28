//! Class attributes that are not one expression of the class body: chained
//! targets, loops, conditions, `+=`, methods defined in branches. The body
//! runs once, as the import runs it, and gives them.

use std::collections::{BTreeMap, BTreeSet};

use ruff_python_ast::visitor::{Visitor, walk_comprehension, walk_expr, walk_stmt};
use ruff_python_ast::{self as ast, Expr, Stmt};
use ruff_text_size::TextRange;

use super::value::Value;
use super::{Abort, Ctl, Frame, Interp, R, Val, rebinding};
use crate::fast::HashSet;
use crate::languages::python::enums::{
    ANY_NAME, FieldDefault, REBOUND, RecordDef, expr_names, names_bound_in, reads_rebound,
};
use crate::languages::python::flow::target_names;

/// Builtins that change or read the names of the body unseen.
const OPEN_CALLS: &[&str] = &["exec", "eval", "locals", "vars", "globals", "dir"];

impl<'s> Interp<'s> {
    /// The value the body of `class`, or of the base that binds `name`,
    /// gives it when the index does not know it as one expression. `None`:
    /// no body binds it so, or not all of what it does is modeled.
    pub(super) fn class_body_value(
        &mut self,
        class: &str,
        name: &str,
        depth: usize,
    ) -> R<Option<Val>> {
        let Some(owner) = self.snap.enums().bound_by_statements(class, name) else {
            return Ok(None);
        };
        let key = format!("{owner}.{name}");
        if !self.module_state.contains_key(&key) {
            self.run_class_body(&owner, depth)?;
        }
        let Some(v) = self.module_state.get(&key).cloned() else {
            return Ok(None);
        };
        if v.is_none()
            && let Some(why) = self.module_reasons.get(&key).cloned()
        {
            self.set_reason(why);
        }
        Ok(Some(v))
    }

    /// Whether a decorator of `def`, a method of `class`, may change what the
    /// class body holds (`@register(_handlers, "a")`): the body runs once for
    /// all of them.
    pub(super) fn decorated_in_body(&self, class: &str, def: &ast::StmtFunctionDef) -> bool {
        let Some(rec) = self.snap.enums().record_def(class) else {
            return false;
        };
        def.decorator_list
            .iter()
            .filter(|d| !super::is_method_kind_decorator(&d.expression))
            .flat_map(|d| expr_names(&d.expression))
            .any(|n| rec.body_names.contains(&n) && !rec.class_attrs.contains_key(&n))
    }

    /// Runs the body of class `owner` and keeps what it binds.
    pub(super) fn run_class_body(&mut self, owner: &str, depth: usize) -> R<()> {
        if depth >= self.limits.max_depth || !self.class_bodies.insert(owner.to_owned()) {
            return Ok(());
        }
        let snap = self.snap;
        let Some((_, body)) = self.class_body(owner) else {
            return Ok(());
        };
        let Some(rec) = snap.enums().record_def(owner) else {
            return Ok(());
        };
        let Some(module) = snap.parsed_module(&rec.module) else {
            return Ok(());
        };
        let mut used = Loads::default();
        body.iter().for_each(|s| used.visit_stmt(s));
        if OPEN_CALLS.iter().any(|n| used.all.contains(n))
            || body.iter().any(|s| names_bound_in(s).contains(ANY_NAME))
        {
            return Ok(());
        }
        let asked = self.asked();
        let mut frame = self.module_frame(&rec.module, module);
        frame.class_body = Some(owner.into());
        let mut unknown: BTreeMap<String, String> = BTreeMap::new();
        let mut order = Bound::default();
        body.iter().for_each(|s| order.visit_stmt(s));
        let order = order.0;
        // Of one expression, but of names the body binds again.
        let rebound: BTreeSet<String> = (rec.class_exprs.iter())
            .filter(|(_, [start, end])| {
                let at = TextRange::new((*start).into(), (*end).into());
                super::assigned_value(&module.ast.body, at)
                    .is_some_and(|e| reads_rebound(rec, &module.ast.body, e))
            })
            .map(|(n, _)| n.clone())
            .collect();
        for (i, s) in body.iter().enumerate() {
            let done =
                self.body_statement(&mut frame, owner, rec, s, &rebound, &used.all, depth)?;
            let bound = names_bound_in(s);
            // Those the statement leaves without a known value.
            let mut touched = bound.clone();
            let why = match done {
                Ok(()) => {
                    touched.retain(|n| matches!(frame.env.get(n), Some(None)));
                    "its value is unknown".to_owned()
                }
                // What it would bind, and the containers it may have
                // changed.
                Err(why) => {
                    let mut loads = Loads::default();
                    loads.visit_stmt(s);
                    let held = frame.env.iter();
                    let held = held.filter(|(k, v)| {
                        loads.all.contains(k.as_str())
                            && v.as_ref().is_some_and(super::is_mutable_arg)
                    });
                    touched.extend(held.map(|(k, _)| k.clone()));
                    why
                }
            };
            for n in touched {
                // What it stands for to those who read it later too.
                let last = || !body[i + 1..].iter().any(|s| names_bound_in(s).contains(&n));
                let v = match bound.contains(&n) && last() {
                    true => self.settled_value(&format!("{owner}.{n}"), None),
                    false => None,
                };
                if v.is_none() {
                    unknown.insert(n.clone(), why.clone());
                }
                frame.env.insert(n, v);
            }
        }
        for name in &order {
            let Some(v) = frame.env.remove(name) else {
                continue;
            };
            let key = format!("{owner}.{name}");
            let by_body = snap.enums().bound_by_statements(owner, name).as_deref() == Some(owner)
                || rebound.contains(name);
            if !by_body || self.module_state.contains_key(&key) || self.class_gone.contains(&key) {
                continue;
            }
            let v = match v {
                Some(held @ Value::Object(_)) => {
                    let set = self.set_name(&held, owner, name, depth)?;
                    set.then_some(held)
                }
                v => v,
            };
            let v = self.settled_value(&key, v);
            if v.is_none() {
                let why = unknown.get(name).cloned();
                let why = why.unwrap_or_else(|| "its value is unknown".into());
                self.module_reasons
                    .insert(key.clone(), format!("class attribute {name}: {why}"));
            }
            self.module_state.insert(key, v);
        }
        self.forget_asked(asked);
        Ok(())
    }

    /// Runs one statement of a class body. `Err`: why what it does is not
    /// known. `used`: the names statements of the body read; `rebound`: the
    /// names of the body to compute from what others hold when it runs.
    #[allow(clippy::too_many_arguments)]
    fn body_statement(
        &mut self,
        f: &mut Frame<'s>,
        owner: &str,
        rec: &RecordDef,
        s: &'s Stmt,
        rebound: &BTreeSet<String>,
        used: &HashSet<&str>,
        depth: usize,
    ) -> R<Result<(), String>> {
        let one = |t: &Expr| t.as_name_expr().map(|n| n.id.to_string());
        let single = match s {
            Stmt::Assign(a) if let [t] = a.targets.as_slice() => one(t),
            Stmt::AnnAssign(a) if a.value.is_none() => return Ok(Ok(())),
            Stmt::AnnAssign(a) => one(&a.target),
            Stmt::FunctionDef(d) => {
                let name = d.name.id.as_str();
                let once = rec.methods.get(name).is_some_and(|k| k != REBOUND);
                let registers = names_changed_by(s).iter().any(|n| f.env.contains_key(n));
                // A method nothing in the body reads.
                if once && !registers && !used.contains(name) {
                    return Ok(Ok(()));
                }
                None
            }
            Stmt::ClassDef(c) => return Ok(self.class_in_class(f, c)),
            Stmt::Expr(e) => {
                // Only what works on the names of the body matters here.
                let mut loads = Loads::default();
                loads.visit_expr(&e.value);
                if !loads.all.iter().any(|n| f.env.contains_key(*n)) {
                    return Ok(Ok(()));
                }
                None
            }
            _ => None,
        };
        if let Some(name) = single
            && !rebound.contains(&name)
            && let Some(v) = self.known_in_body(owner, rec, &name, depth)?
        {
            f.env.insert(name, v);
            return Ok(Ok(()));
        }
        let mut inner = Loads::default();
        inner.visit_stmt(s);
        if let Some(n) = inner.inside.iter().find(|n| f.env.contains_key(**n)) {
            return Ok(Err(format!(
                "a comprehension in the class body reads {n}, which it does not see there"
            )));
        }
        self.reason = None;
        let done = self.block(f, std::slice::from_ref(s), depth + 1);
        let blocked = f.blocked.take();
        Ok(match done {
            Ok(Ctl::Blocked(why)) => Err(why),
            Ok(_) if let Some(why) = blocked => Err(why),
            Ok(_) => {
                let missing = names_bound_in(s)
                    .into_iter()
                    .any(|n| matches!(f.env.get(&n), Some(None)));
                match self.reason.take() {
                    Some(why) if missing => Err(why),
                    _ => Ok(()),
                }
            }
            Err(Abort::Raise { exc, .. }) => {
                Err(format!("computing it raised {exc} at import time"))
            }
            Err(e) => return Err(e),
        })
    }

    /// The value of a name the index knows from one statement of the body.
    fn known_in_body(
        &mut self,
        owner: &str,
        rec: &RecordDef,
        name: &str,
        depth: usize,
    ) -> R<Option<Val>> {
        if let Some(v) = self.snap.enums().class_attr(owner, name) {
            return Ok(Some(Some(v)));
        }
        if rec.class_exprs.contains_key(name) {
            return self.class_expr_value_at_import(owner, name, depth + 1);
        }
        let field = rec.fields.iter().find(|f| f.name == name);
        Ok(match field.map(|f| &f.default) {
            Some(FieldDefault::Literal(l)) => Some(Some(Value::from_json_lit(l))),
            Some(FieldDefault::Expr { module, start, end }) => {
                Some(self.computed_default(owner, name, module, *start, *end, depth + 1)?)
            }
            _ => None,
        })
    }

    /// `class C:` in a class body that runs.
    pub(super) fn class_in_class(
        &mut self,
        f: &mut Frame<'s>,
        c: &ast::StmtClassDef,
    ) -> Result<(), String> {
        let owner = f.class_body.clone().unwrap_or_default();
        let class = super::super::privates::symbol_in(&owner, &c.name);
        if self.snap.enums().record_def(&class).is_none() {
            return Err(format!("class {} is not indexed", c.name.id));
        }
        let class = Value::Class(class.as_str().into());
        f.env.insert(c.name.id.to_string(), Some(class));
        Ok(())
    }

    /// `def` in a class body that runs: the function, or what its
    /// decorators make of it. It does not see the names of the body.
    pub(super) fn define_in_class(
        &mut self,
        f: &mut Frame<'s>,
        d: &'s ast::StmtFunctionDef,
        depth: usize,
    ) -> R<()> {
        let owner = f.class_body.clone().unwrap_or_default();
        let symbol = self.nested_symbol(&owner, d);
        let mut made = Some(rebinding::function(&symbol, !d.decorator_list.is_empty()));
        for dec in d.decorator_list.iter().rev() {
            let Some(v) = made else { break };
            made = self.decorate_in_frame(f, &dec.expression, v, depth)?;
        }
        if made.is_none() && self.reason.is_none() {
            self.unknown(format!(
                "a decorator of {symbol} is outside the simulation subset"
            ));
        }
        // Its decorators ran: a call of the method finds what they made.
        if let Some(v) = &made
            && !d.decorator_list.is_empty()
            && !d
                .decorator_list
                .iter()
                .any(|d| super::is_method_kind_decorator(&d.expression))
        {
            self.decorated_objects
                .entry(symbol)
                .or_insert_with(|| v.clone());
        }
        f.env.insert(d.name.id.to_string(), made);
        Ok(())
    }
}

/// The names of the class body whose values the statement `s` of it may
/// change without binding them.
pub(in crate::languages::python) fn names_changed_by(s: &Stmt) -> BTreeSet<String> {
    let mut loads = Loads::default();
    let mut changed = Changes::default();
    match s {
        Stmt::Assign(a) => {
            changed.visit_expr(&a.value);
            for t in &a.targets {
                let mut at = t;
                while let Expr::Subscript(ast::ExprSubscript { value, .. })
                | Expr::Attribute(ast::ExprAttribute { value, .. }) = at
                {
                    at = value;
                }
                if let Expr::Name(n) = at
                    && n.ctx == ast::ExprContext::Load
                {
                    changed.0.insert(n.id.as_str());
                }
            }
        }
        Stmt::AnnAssign(a) => a.value.iter().for_each(|e| changed.visit_expr(e)),
        Stmt::FunctionDef(d) => {
            for dec in &d.decorator_list {
                loads.visit_expr(&dec.expression);
            }
        }
        Stmt::ClassDef(_) => {}
        _ => loads.visit_stmt(s),
    }
    let names = loads.all.iter().chain(&changed.0);
    names.map(|n| (*n).to_owned()).collect()
}

/// The names whose containers calls of an expression change
/// (`first = codes.pop(0)`).
#[derive(Default)]
struct Changes<'a>(HashSet<&'a str>);

impl<'a> Visitor<'a> for Changes<'a> {
    fn visit_expr(&mut self, e: &'a Expr) {
        if let Expr::Call(c) = e
            && let Expr::Attribute(a) = c.func.as_ref()
            && let Expr::Name(n) = a.value.as_ref()
            && MUTATORS.contains(&a.attr.as_str())
        {
            self.0.insert(n.id.as_str());
        }
        walk_expr(self, e);
    }
}

const MUTATORS: &[&str] = &[
    "add",
    "append",
    "appendleft",
    "clear",
    "discard",
    "extend",
    "insert",
    "pop",
    "popitem",
    "popleft",
    "remove",
    "reverse",
    "setdefault",
    "sort",
    "update",
];

/// The names statements bind, in the order they first do.
#[derive(Default)]
struct Bound(Vec<String>);

impl Bound {
    fn name(&mut self, name: &str) {
        if !self.0.iter().any(|n| n == name) {
            self.0.push(name.to_owned());
        }
    }
}

impl<'a> Visitor<'a> for Bound {
    fn visit_stmt(&mut self, s: &'a Stmt) {
        match s {
            Stmt::FunctionDef(d) => self.name(d.name.as_str()),
            Stmt::ClassDef(c) => self.name(c.name.as_str()),
            Stmt::Import(_) | Stmt::ImportFrom(_) => {
                names_bound_in(s).iter().for_each(|n| self.name(n));
            }
            _ => walk_stmt(self, s),
        }
    }

    fn visit_expr(&mut self, e: &'a Expr) {
        match e {
            Expr::Name(n) if n.ctx == ast::ExprContext::Store => self.name(n.id.as_str()),
            Expr::Lambda(_)
            | Expr::ListComp(_)
            | Expr::SetComp(_)
            | Expr::DictComp(_)
            | Expr::Generator(_) => {}
            _ => walk_expr(self, e),
        }
    }
}

/// The names statements of a class body read: `all`, but not what the
/// functions in them read, and those only comprehensions read `inside`,
/// where the names of a class body are not seen.
#[derive(Default)]
struct Loads<'a> {
    all: HashSet<&'a str>,
    inside: HashSet<&'a str>,
    /// The names the comprehensions around bind, for each of them.
    own: Vec<HashSet<&'a str>>,
}

impl<'a> Loads<'a> {
    fn scope(&mut self, generators: &'a [ast::Comprehension], parts: &[&'a Expr]) {
        let Some((first, rest)) = generators.split_first() else {
            return;
        };
        // The first iterable belongs to the scope around.
        self.visit_expr(&first.iter);
        let mut own = Vec::new();
        for g in generators {
            target_names(&g.target, &mut own);
        }
        self.own.push(own.into_iter().collect());
        first.ifs.iter().for_each(|e| self.visit_expr(e));
        rest.iter().for_each(|g| walk_comprehension(self, g));
        parts.iter().for_each(|e| self.visit_expr(e));
        self.own.pop();
    }
}

impl<'a> Visitor<'a> for Loads<'a> {
    fn visit_stmt(&mut self, s: &'a Stmt) {
        match s {
            Stmt::FunctionDef(d) => {
                for dec in &d.decorator_list {
                    self.visit_expr(&dec.expression);
                }
                for p in d.parameters.iter_non_variadic_params() {
                    p.default.iter().for_each(|e| self.visit_expr(e));
                }
            }
            Stmt::ClassDef(_) => {}
            Stmt::AnnAssign(a) => a.value.iter().for_each(|e| self.visit_expr(e)),
            _ => walk_stmt(self, s),
        }
    }

    fn visit_expr(&mut self, e: &'a Expr) {
        match e {
            Expr::Name(n) if n.ctx == ast::ExprContext::Load => {
                let name = n.id.as_str();
                if self.own.iter().any(|o| o.contains(name)) {
                    return;
                }
                self.all.insert(name);
                if !self.own.is_empty() {
                    self.inside.insert(name);
                }
            }
            Expr::Lambda(l) => {
                let params = l.parameters.iter();
                for p in params.flat_map(|p| p.iter_non_variadic_params()) {
                    p.default.iter().for_each(|e| self.visit_expr(e));
                }
            }
            Expr::ListComp(c) => self.scope(&c.generators, &[&c.elt]),
            Expr::SetComp(c) => self.scope(&c.generators, &[&c.elt]),
            Expr::Generator(c) => self.scope(&c.generators, &[&c.elt]),
            Expr::DictComp(c) => {
                let key = c.key.as_deref();
                let parts: Vec<&Expr> = key.into_iter().chain([&*c.value]).collect();
                self.scope(&c.generators, &parts);
            }
            _ => walk_expr(self, e),
        }
    }
}
