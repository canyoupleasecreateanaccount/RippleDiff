//! Module-level names of functions that the import binds more than once:
//! `show = traced(show)`, a second `def show`, `show = lambda x: x`. Also
//! other names given what a call makes of them (`load = cached(load)` with
//! an imported `load`).

use std::collections::{BTreeMap, BTreeSet};

use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{AnyNodeRef, Expr, Stmt};
use ruff_text_size::{Ranged, TextRange};

use super::{ParsedModule, Scope, effective_body, scope_root};

/// What one statement binds the name to.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum To {
    /// The function of this symbol.
    Def(String),
    /// `show = traced(show)`: what a call makes of the value before it, as
    /// a decorator would. The place of the call.
    Wrapped([u32; 2]),
    /// The value of the expression at this place.
    Value([u32; 2]),
    /// What the statement at this place leaves, which has blocks (`try:`,
    /// `if`) or binds it in another way (an import, a class).
    Block([u32; 2]),
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Binding {
    /// Where its statement starts.
    pub at: u32,
    pub to: To,
}

/// The names of the analyzed code bound again, by full name.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Rebound {
    names: BTreeMap<String, Vec<Binding>>,
    /// Names bound to an earlier value of one of `names` (`old = show`
    /// before `show` is bound again), with its place in the list.
    copies: BTreeMap<String, (String, usize)>,
    /// The calls [`To::Wrapped`] applies to a function, by symbol.
    wraps: BTreeMap<String, Vec<[u32; 2]>>,
}

fn place(r: TextRange) -> [u32; 2] {
    [r.start().to_u32(), r.end().to_u32()]
}

/// The names a module-level statement may bind, in itself or in the blocks
/// it runs.
fn bound<'a>(st: &'a Stmt, out: &mut BTreeSet<&'a str>) {
    fn target<'a>(e: &'a Expr, out: &mut BTreeSet<&'a str>) {
        match e {
            Expr::Name(n) => {
                out.insert(n.id.as_str());
            }
            Expr::Tuple(t) => t.elts.iter().for_each(|e| target(e, out)),
            Expr::List(t) => t.elts.iter().for_each(|e| target(e, out)),
            Expr::Starred(s) => target(&s.value, out),
            _ => {}
        }
    }
    let all = |b: &'a [Stmt], out: &mut BTreeSet<&'a str>| b.iter().for_each(|s| bound(s, out));
    match st {
        Stmt::FunctionDef(d) => {
            out.insert(d.name.id.as_str());
        }
        Stmt::ClassDef(c) => {
            out.insert(c.name.id.as_str());
        }
        Stmt::Import(i) => out.extend(i.names.iter().map(|a| match &a.asname {
            Some(x) => x.id.as_str(),
            None => a.name.id.as_str().split('.').next().unwrap_or_default(),
        })),
        Stmt::ImportFrom(i) => out.extend(
            i.names
                .iter()
                .map(|a| a.asname.as_ref().unwrap_or(&a.name).id.as_str()),
        ),
        Stmt::Assign(a) => a.targets.iter().for_each(|t| target(t, out)),
        Stmt::AnnAssign(a) if a.value.is_some() => target(&a.target, out),
        Stmt::AugAssign(a) => target(&a.target, out),
        Stmt::Delete(d) => d.targets.iter().for_each(|t| target(t, out)),
        Stmt::If(s) => {
            all(&s.body, out);
            s.elif_else_clauses.iter().for_each(|c| all(&c.body, out));
        }
        Stmt::Try(t) => {
            all(&t.body, out);
            all(&t.orelse, out);
            all(&t.finalbody, out);
            for h in &t.handlers {
                let ruff_python_ast::ExceptHandler::ExceptHandler(h) = h;
                all(&h.body, out);
            }
        }
        Stmt::For(s) => {
            target(&s.target, out);
            all(&s.body, out);
            all(&s.orelse, out);
        }
        Stmt::While(s) => {
            all(&s.body, out);
            all(&s.orelse, out);
        }
        Stmt::With(s) => {
            for i in &s.items {
                if let Some(t) = &i.optional_vars {
                    target(t, out);
                }
            }
            all(&s.body, out);
        }
        Stmt::Match(m) => m.cases.iter().for_each(|c| all(&c.body, out)),
        _ => {}
    }
}

/// The names of functions a module-level statement may define.
fn defined<'a>(st: &'a Stmt, out: &mut BTreeSet<&'a str>) {
    struct Defs<'b, 'a>(&'b mut BTreeSet<&'a str>);
    impl<'a> Visitor<'a> for Defs<'_, 'a> {
        fn visit_stmt(&mut self, s: &'a Stmt) {
            match s {
                Stmt::FunctionDef(d) => {
                    self.0.insert(d.name.id.as_str());
                }
                Stmt::ClassDef(_) => {}
                s => walk_stmt(self, s),
            }
        }
        fn visit_expr(&mut self, _: &'a Expr) {}
    }
    Defs(out).visit_stmt(st);
}

/// The names a statement gives what a call makes of their value so far:
/// `load = cached(load)` after `from store import load`.
fn made_of_itself<'a>(body: &[&'a Stmt], out: &mut BTreeSet<&'a str>) {
    let mut so_far = BTreeSet::new();
    for s in body {
        if let Stmt::Assign(a) = s
            && let [Expr::Name(n)] = a.targets.as_slice()
            && a.value.is_call_expr()
            && so_far.contains(n.id.as_str())
            && used_names(&a.value).contains(n.id.as_str())
        {
            out.insert(n.id.as_str());
        }
        bound(s, &mut so_far);
    }
}

/// `traced` of `show = traced(show)`, `traced("x")(show)`.
fn wrapper<'a>(name: &str, value: &'a Expr) -> Option<&'a Expr> {
    let Expr::Call(c) = value else { return None };
    let alone = c.arguments.keywords.is_empty()
        && matches!(&*c.arguments.args, [Expr::Name(n)] if n.id.as_str() == name);
    (alone && !used_names(&c.func).contains(name)).then_some(&*c.func)
}

/// Gives `to` the expression or the statement at `range` of a module.
pub fn visit_at<'a, V: Visitor<'a>>(body: &'a [Stmt], range: TextRange, to: &mut V) {
    struct Find<'v, V>(TextRange, &'v mut V);
    impl<'a, V: Visitor<'a>> Visitor<'a> for Find<'_, V> {
        fn visit_stmt(&mut self, s: &'a Stmt) {
            if s.range() == self.0 {
                self.1.visit_stmt(s);
            } else if s.range().contains_range(self.0) {
                walk_stmt(self, s);
            }
        }
        fn visit_expr(&mut self, e: &'a Expr) {
            if e.range() == self.0 {
                self.1.visit_expr(e);
            } else if e.range().contains_range(self.0) {
                walk_expr(self, e);
            }
        }
    }
    let mut find = Find(range, to);
    for s in body {
        find.visit_stmt(s);
    }
}

/// The names evaluating `e` reads at once (not the bodies of lambdas).
pub fn used_names(e: &Expr) -> BTreeSet<&str> {
    struct Used<'a>(BTreeSet<&'a str>);
    impl<'a> Visitor<'a> for Used<'a> {
        fn visit_expr(&mut self, e: &'a Expr) {
            match e {
                Expr::Name(n) => {
                    self.0.insert(n.id.as_str());
                }
                Expr::Lambda(_) => {}
                e => walk_expr(self, e),
            }
        }
    }
    let mut used = Used(BTreeSet::new());
    used.visit_expr(e);
    used.0
}

impl Rebound {
    pub(super) fn of(modules: &BTreeMap<String, ParsedModule>, scopes: &[Scope]) -> Rebound {
        let mut out = Rebound::default();
        // The bindings of each function name.
        let mut found: BTreeMap<&str, BTreeMap<&str, Vec<Binding>>> = BTreeMap::new();
        for (module, m) in modules {
            let body = effective_body(&m.ast.body);
            let mut defs: BTreeSet<&str> = BTreeSet::new();
            for s in &body {
                defined(s, &mut defs);
            }
            made_of_itself(&body, &mut defs);
            if defs.is_empty() {
                continue;
            }
            let mut names: BTreeMap<&str, Vec<Binding>> = BTreeMap::new();
            for s in &body {
                let at = s.range().start().to_u32();
                let value = match s {
                    Stmt::FunctionDef(d) => {
                        let to = To::Def(String::new());
                        let of = names.entry(d.name.id.as_str()).or_default();
                        of.push(Binding { at, to });
                        continue;
                    }
                    Stmt::Assign(a) => match a.targets.as_slice() {
                        [Expr::Name(n)] => Some((n, &*a.value)),
                        _ => None,
                    },
                    Stmt::AnnAssign(a) => a.target.as_name_expr().zip(a.value.as_deref()),
                    Stmt::Expr(_) | Stmt::Pass(_) | Stmt::Global(_) => continue,
                    _ => None,
                };
                if let Some((n, value)) = value {
                    let name = n.id.as_str();
                    if defs.contains(name) {
                        let to = match wrapper(name, value) {
                            Some(_) => To::Wrapped(place(value.range())),
                            None => To::Value(place(value.range())),
                        };
                        let of = names.entry(name).or_default();
                        of.push(Binding { at, to });
                    }
                    continue;
                }
                let mut all = BTreeSet::new();
                bound(s, &mut all);
                for name in all.intersection(&defs) {
                    let to = To::Block(place(s.range()));
                    names.entry(name).or_default().push(Binding { at, to });
                }
            }
            // One inside a statement (`try: import json; def f...`) too.
            let top = |at: u32| m.ast.body.iter().any(|s| s.range().start().to_u32() == at);
            names.retain(|_, all| {
                all.len() > 1 || matches!(all[0].to, To::Block(_)) || !top(all[0].at)
            });
            if !names.is_empty() {
                found.insert(module, names);
            }
        }
        if found.is_empty() {
            return out;
        }
        let mut symbols: BTreeMap<(&str, u32), &str> = BTreeMap::new();
        for s in scopes {
            let Some(m) = modules.get(&s.module) else {
                continue;
            };
            if found.contains_key(s.module.as_str())
                && let Some(AnyNodeRef::StmtFunctionDef(d)) = scope_root(&m.ast, s)
            {
                let at = d.range().start().to_u32();
                symbols.insert((s.module.as_str(), at), &s.symbol);
            }
        }
        for (module, names) in found {
            for (name, mut list) in names {
                // A declaration (`@overload`) has no symbol.
                list.retain_mut(|b| match &mut b.to {
                    To::Def(symbol) => match symbols.get(&(module, b.at)) {
                        Some(s) => {
                            (*s).clone_into(symbol);
                            true
                        }
                        None => false,
                    },
                    _ => true,
                });
                let first = list.iter().position(|b| !matches!(b.to, To::Wrapped(_)));
                let list = list.split_off(first.unwrap_or(list.len()));
                if list.is_empty() {
                    continue;
                }
                let mut symbol = None;
                for b in &list {
                    match &b.to {
                        To::Def(s) => symbol = Some(s),
                        To::Value(_) | To::Block(_) => symbol = None,
                        To::Wrapped(at) => {
                            if let Some(s) = symbol {
                                out.wraps.entry(s.clone()).or_default().push(*at);
                            }
                        }
                    }
                }
                out.names.insert(format!("{module}.{name}"), list);
            }
            out.copies_in(module, &modules[module]);
        }
        out
    }

    /// `old = show` between two bindings of `show`.
    fn copies_in(&mut self, module: &str, m: &ParsedModule) {
        let body = effective_body(&m.ast.body);
        for s in &body {
            let Stmt::Assign(a) = s else { continue };
            let ([Expr::Name(to)], Expr::Name(of)) = (a.targets.as_slice(), &*a.value) else {
                continue;
            };
            let full = format!("{module}.{}", of.id);
            let Some(i) = self.before(&full, s.range().start().to_u32()) else {
                continue;
            };
            let mut binding = body.iter().filter(|s| {
                let mut all = BTreeSet::new();
                bound(s, &mut all);
                all.contains(to.id.as_str())
            });
            if i + 1 < self.names[&full].len()
                && binding.next().is_some()
                && binding.next().is_none()
            {
                self.copies.insert(format!("{module}.{}", to.id), (full, i));
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    /// What `full` is bound to, in the order of the import; empty for a
    /// name bound once.
    pub fn bindings(&self, full: &str) -> &[Binding] {
        self.names.get(full).map_or(&[], Vec::as_slice)
    }

    /// Whether a statement with blocks binds `full`.
    pub fn has_blocks(&self, full: &str) -> bool {
        let all = self.bindings(full);
        all.iter().any(|b| matches!(b.to, To::Block(_)))
    }

    /// The binding of `full` in effect at `at` of its module, when a later
    /// one replaces it.
    pub fn before(&self, full: &str, at: u32) -> Option<usize> {
        let all = self.names.get(full)?;
        all.iter().rposition(|b| b.at < at)
    }

    /// The name and the binding of it that `full` is another name of.
    pub fn copy(&self, full: &str) -> Option<&(String, usize)> {
        self.copies.get(full)
    }

    /// The calls applied to the function `symbol` after its `def`.
    pub fn wraps(&self, symbol: &str) -> &[[u32; 2]] {
        self.wraps.get(symbol).map_or(&[], Vec::as_slice)
    }

    /// The names of `module` bound again.
    pub fn in_module<'a>(&'a self, module: &str) -> impl Iterator<Item = (&'a str, &'a [Binding])> {
        let from = format!("{module}.");
        self.names
            .range(from.clone()..)
            .take_while(move |(k, _)| k.starts_with(&from))
            .map(|(k, v)| (k.as_str(), v.as_slice()))
    }
}
