//! The local names of a function in the order CPython 3.13 keeps them:
//! `co_varnames` (the parameters, then the others as the compiler meets
//! them), then the variables shared with functions inside it. `locals()`
//! gives them in this order.

use std::collections::BTreeSet;

use ruff_python_ast::visitor::{Visitor, walk_except_handler, walk_expr, walk_pattern, walk_stmt};
use ruff_python_ast::{self as ast, Expr, Pattern, Stmt};

use crate::languages::python::ParsedModule;

type Names<'a> = BTreeSet<&'a str>;

/// The names of a function.
pub(super) struct FunctionNames {
    /// `co_varnames`.
    pub variables: Vec<String>,
    /// `co_cellvars`: the variables functions inside it use.
    pub cells: Vec<String>,
}

/// The names of `def`; `future`: its module does not evaluate annotations.
/// `None`: the function has something this does not follow.
pub(super) fn names_of(def: &ast::StmtFunctionDef, future: bool) -> Option<FunctionNames> {
    let mut scope = Scope {
        future,
        ..Scope::default()
    };
    let params = parameters(&def.parameters);
    scope.bound.extend(&params);
    scope.visit_body(&def.body);
    // Names a class makes its own (`__x` is `_C__x`).
    let mangled = |n: &&str| n.starts_with("__") && !n.ends_with("__");
    if def.type_params.is_some() || scope.other || scope.bound.iter().any(mangled) {
        return None;
    }
    let local = scope.own();
    let mut cells: Names = &local & &scope.inner;
    let mut order = Order {
        local: &local - &cells,
        names: params.clone(),
        around: Vec::new(),
        hidden: Vec::new(),
        future,
    };
    order.body(&def.body);
    cells.append(&mut scope.shared);
    let (given, others): (Names, Names) = cells.iter().partition(|c| params.contains(*c));
    let own = |names: Vec<&str>| names.into_iter().map(str::to_owned).collect();
    let mut kept: Vec<&str> = params
        .iter()
        .copied()
        .filter(|p| given.contains(p))
        .collect();
    kept.extend(others);
    Some(FunctionNames {
        variables: own(order.names),
        cells: own(kept),
    })
}

/// Whether the module of a function does not evaluate its annotations.
pub(super) fn no_annotations(module: &ParsedModule) -> bool {
    module.ast.body.iter().any(|s| {
        matches!(s, Stmt::ImportFrom(i)
            if i.module.as_ref().is_some_and(|m| m.as_str() == "__future__")
                && i.names.iter().any(|a| a.name.as_str() == "annotations"))
    })
}

/// The parameters in the order of `co_varnames`.
pub(super) fn parameters(p: &ast::Parameters) -> Vec<&str> {
    let given = p.posonlyargs.iter().chain(&p.args).chain(&p.kwonlyargs);
    let rest = [&p.vararg, &p.kwarg].into_iter().flatten();
    given
        .map(|p| p.parameter.name.as_str())
        .chain(rest.map(|p| p.name.as_str()))
        .collect()
}

/// The name `import a.b` or `import a as b` binds.
fn imported(a: &ast::Alias) -> &str {
    match &a.asname {
        Some(n) => n.as_str(),
        None => a.name.as_str().split('.').next().unwrap_or_default(),
    }
}

/// The expressions of a function or lambda that the code around it runs, in
/// the order it does.
fn defaults(p: &ast::Parameters) -> impl Iterator<Item = &Expr> {
    let given = p.posonlyargs.iter().chain(&p.args).chain(&p.kwonlyargs);
    given.filter_map(|p| p.default.as_deref())
}

fn around_def(d: &ast::StmtFunctionDef, future: bool) -> Vec<&Expr> {
    let p = &d.parameters;
    let mut out: Vec<&Expr> = d.decorator_list.iter().map(|d| &d.expression).collect();
    out.extend(defaults(p));
    if !future {
        for p in p.args.iter().chain(&p.posonlyargs) {
            out.extend(p.parameter.annotation.as_deref());
        }
        out.extend(p.vararg.iter().filter_map(|p| p.annotation.as_deref()));
        for p in &p.kwonlyargs {
            out.extend(p.parameter.annotation.as_deref());
        }
        out.extend(p.kwarg.iter().filter_map(|p| p.annotation.as_deref()));
        out.extend(d.returns.as_deref());
    }
    out
}

fn around_class(c: &ast::StmtClassDef) -> Vec<&Expr> {
    let mut out: Vec<&Expr> = c.decorator_list.iter().map(|d| &d.expression).collect();
    if let Some(a) = &c.arguments {
        out.extend(&a.args);
        out.extend(a.keywords.iter().map(|k| &k.value));
    }
    out
}

/// The names the targets of a comprehension bind, in order.
fn targets(generators: &[ast::Comprehension]) -> Vec<&str> {
    struct V<'a>(Vec<&'a str>);
    impl<'a> Visitor<'a> for V<'a> {
        fn visit_expr(&mut self, e: &'a Expr) {
            match e {
                Expr::Name(n) if !n.ctx.is_load() && !self.0.contains(&n.id.as_str()) => {
                    self.0.push(n.id.as_str());
                }
                _ => walk_expr(self, e),
            }
        }
    }
    let mut v = V(Vec::new());
    generators.iter().for_each(|g| v.visit_expr(&g.target));
    v.0
}

/// The generators and the results of a comprehension that runs in the
/// function itself (Python 3.12 and later).
fn inlined(e: &Expr) -> Option<(&[ast::Comprehension], Vec<&Expr>)> {
    match e {
        Expr::ListComp(c) => Some((&c.generators, vec![&c.elt])),
        Expr::SetComp(c) => Some((&c.generators, vec![&c.elt])),
        Expr::DictComp(c) => {
            let key = c.key.iter().map(|k| &**k);
            Some((&c.generators, key.chain([&*c.value]).collect()))
        }
        _ => None,
    }
}

/// What a function, class or generator expression does with names.
#[derive(Default)]
struct Scope<'a> {
    bound: Names<'a>,
    used: Names<'a>,
    globals: Names<'a>,
    nonlocals: Names<'a>,
    /// What the scopes inside it use and do not bind.
    inner: Names<'a>,
    /// The variables of its comprehensions that functions in them use.
    shared: Names<'a>,
    /// Something this does not follow.
    other: bool,
    future: bool,
}

impl<'a> Scope<'a> {
    fn within(&self) -> Scope<'a> {
        Scope {
            future: self.future,
            ..Scope::default()
        }
    }

    fn own(&self) -> Names<'a> {
        let bound = &self.bound - &self.globals;
        &bound - &self.nonlocals
    }

    /// What the scope uses of the scopes around it.
    fn free(&self, class: bool) -> Names<'a> {
        let own = self.own();
        let mut out = if class {
            // Functions of a class do not see its names.
            &(&self.used - &own) | &self.inner
        } else {
            &(&self.used | &self.inner) - &own
        };
        out.extend(&self.nonlocals);
        &out - &self.globals
    }

    /// A scope inside this one.
    fn take(&mut self, scope: Scope<'a>, class: bool) {
        self.other |= scope.other;
        self.inner.append(&mut scope.free(class));
    }
}

impl<'a> Visitor<'a> for Scope<'a> {
    fn visit_stmt(&mut self, s: &'a Stmt) {
        match s {
            Stmt::FunctionDef(d) => {
                self.other |= d.type_params.is_some();
                self.bound.insert(d.name.as_str());
                for e in around_def(d, self.future) {
                    self.visit_expr(e);
                }
                let mut scope = self.within();
                scope.bound.extend(parameters(&d.parameters));
                scope.visit_body(&d.body);
                self.take(scope, false);
            }
            Stmt::ClassDef(c) => {
                self.other |= c.type_params.is_some();
                self.bound.insert(c.name.as_str());
                for e in around_class(c) {
                    self.visit_expr(e);
                }
                let mut scope = self.within();
                scope.visit_body(&c.body);
                self.take(scope, true);
            }
            Stmt::Import(i) => self.bound.extend(i.names.iter().map(imported)),
            Stmt::ImportFrom(i) => self.bound.extend(i.names.iter().map(imported)),
            Stmt::Global(g) => self.globals.extend(g.names.iter().map(|n| n.as_str())),
            Stmt::Nonlocal(g) => self.nonlocals.extend(g.names.iter().map(|n| n.as_str())),
            Stmt::TypeAlias(_) => self.other = true,
            Stmt::Try(t) => {
                self.other |= t.is_star;
                walk_stmt(self, s);
            }
            _ => walk_stmt(self, s),
        }
    }

    fn visit_except_handler(&mut self, h: &'a ast::ExceptHandler) {
        let ast::ExceptHandler::ExceptHandler(of) = h;
        self.bound.extend(of.name.as_ref().map(|n| n.as_str()));
        walk_except_handler(self, h);
    }

    fn visit_pattern(&mut self, p: &'a Pattern) {
        let name = match p {
            Pattern::MatchAs(p) => &p.name,
            Pattern::MatchStar(p) => &p.name,
            Pattern::MatchMapping(p) => &p.rest,
            _ => &None,
        };
        self.bound.extend(name.as_ref().map(|n| n.as_str()));
        walk_pattern(self, p);
    }

    fn visit_annotation(&mut self, e: &'a Expr) {
        // Those of variables of a function are not evaluated, but count as
        // uses for the scopes around.
        self.visit_expr(e);
    }

    fn visit_expr(&mut self, e: &'a Expr) {
        if let Some((generators, results)) = inlined(e) {
            let mut scope = self.within();
            for (i, g) in generators.iter().enumerate() {
                match i {
                    0 => self.visit_expr(&g.iter),
                    _ => scope.visit_expr(&g.iter),
                }
                g.ifs.iter().for_each(|c| scope.visit_expr(c));
            }
            results.into_iter().for_each(|r| scope.visit_expr(r));
            let own: Names = targets(generators).into_iter().collect();
            self.other |= scope.other;
            // `:=` binds in the function.
            self.bound.extend(&scope.bound - &own);
            self.used.extend(&scope.used - &own);
            self.inner.extend(&scope.inner - &own);
            self.shared.extend(&scope.inner & &own);
            self.shared.append(&mut scope.shared);
            return;
        }
        match e {
            Expr::Name(n) if n.ctx.is_load() => {
                self.used.insert(n.id.as_str());
            }
            Expr::Name(n) => {
                self.bound.insert(n.id.as_str());
            }
            Expr::Lambda(l) => {
                let mut scope = self.within();
                if let Some(p) = &l.parameters {
                    defaults(p).for_each(|d| self.visit_expr(d));
                    scope.bound.extend(parameters(p));
                }
                scope.visit_expr(&l.body);
                self.take(scope, false);
            }
            Expr::Generator(g) => {
                let mut scope = self.within();
                for (i, g) in g.generators.iter().enumerate() {
                    match i {
                        0 => self.visit_expr(&g.iter),
                        _ => scope.visit_expr(&g.iter),
                    }
                    g.ifs.iter().for_each(|c| scope.visit_expr(c));
                }
                scope.visit_expr(&g.elt);
                let own: Names = targets(&g.generators).into_iter().collect();
                let walrus = &scope.bound - &own;
                self.bound.extend(&walrus);
                self.inner.extend(&walrus);
                scope.bound = own;
                self.take(scope, false);
            }
            _ => walk_expr(self, e),
        }
    }
}

/// The compiler's walk through a function.
struct Order<'a> {
    /// The local names that are not shared with functions inside.
    local: Names<'a>,
    names: Vec<&'a str>,
    /// The loops (`None`) and `finally` bodies around, innermost last.
    around: Vec<Option<&'a [Stmt]>>,
    /// The names of the comprehensions around.
    hidden: Vec<&'a str>,
    future: bool,
}

impl<'a> Order<'a> {
    fn name(&mut self, n: &'a str) {
        if self.local.contains(n) && !self.names.contains(&n) && !self.hidden.contains(&n) {
            self.names.push(n);
        }
    }

    fn body(&mut self, body: &'a [Stmt]) {
        for s in body {
            self.stmt(s);
        }
    }

    /// Leaving through the `finally` bodies around, up to a loop for
    /// `break` and `continue`: each is compiled there too.
    fn leave(&mut self, up_to_loop: bool) {
        let around = self.around.clone();
        while let Some(of) = self.around.pop() {
            match of {
                Some(body) => self.body(body),
                None if up_to_loop => break,
                None => {}
            }
        }
        self.around = around;
    }

    fn looped(&mut self, body: &'a [Stmt], orelse: &'a [Stmt]) {
        self.around.push(None);
        self.body(body);
        self.around.pop();
        self.body(orelse);
    }

    fn stmt(&mut self, s: &'a Stmt) {
        match s {
            Stmt::Expr(e) => {
                if !e.value.is_literal_expr() {
                    self.expr(&e.value);
                }
            }
            Stmt::Assign(a) => {
                self.expr(&a.value);
                a.targets.iter().for_each(|t| self.expr(t));
            }
            Stmt::AugAssign(a) => {
                self.expr(&a.target);
                self.expr(&a.value);
            }
            Stmt::AnnAssign(a) => {
                if let Some(v) = &a.value {
                    self.expr(v);
                    self.expr(&a.target);
                }
            }
            Stmt::For(f) => {
                self.expr(&f.iter);
                self.expr(&f.target);
                self.looped(&f.body, &f.orelse);
            }
            Stmt::While(w) => {
                self.expr(&w.test);
                self.looped(&w.body, &w.orelse);
            }
            Stmt::If(i) => {
                self.expr(&i.test);
                self.body(&i.body);
                for c in &i.elif_else_clauses {
                    if let Some(t) = &c.test {
                        self.expr(t);
                    }
                    self.body(&c.body);
                }
            }
            Stmt::With(w) => {
                for item in &w.items {
                    self.expr(&item.context_expr);
                    if let Some(v) = &item.optional_vars {
                        self.expr(v);
                    }
                }
                self.body(&w.body);
            }
            Stmt::Try(t) => {
                if !t.finalbody.is_empty() {
                    self.around.push(Some(&t.finalbody));
                }
                self.body(&t.body);
                self.body(&t.orelse);
                for ast::ExceptHandler::ExceptHandler(h) in &t.handlers {
                    if let Some(c) = &h.type_ {
                        self.expr(c);
                    }
                    if let Some(n) = &h.name {
                        self.name(n.as_str());
                    }
                    self.body(&h.body);
                }
                if !t.finalbody.is_empty() {
                    self.around.pop();
                }
                self.body(&t.finalbody);
            }
            Stmt::Match(m) => {
                self.expr(&m.subject);
                for c in &m.cases {
                    let mut stores = Vec::new();
                    self.pattern(&c.pattern, &mut stores);
                    stores.into_iter().for_each(|n| self.name(n));
                    if let Some(g) = &c.guard {
                        self.expr(g);
                    }
                    self.body(&c.body);
                }
            }
            Stmt::FunctionDef(d) => {
                for e in around_def(d, self.future) {
                    self.expr(e);
                }
                self.name(d.name.as_str());
            }
            Stmt::ClassDef(c) => {
                for e in around_class(c) {
                    self.expr(e);
                }
                self.name(c.name.as_str());
            }
            Stmt::Import(i) => i.names.iter().for_each(|a| self.name(imported(a))),
            Stmt::ImportFrom(i) => i.names.iter().for_each(|a| self.name(imported(a))),
            Stmt::Return(r) => {
                if let Some(v) = &r.value {
                    self.expr(v);
                }
                self.leave(false);
            }
            Stmt::Break(_) | Stmt::Continue(_) => self.leave(true),
            Stmt::Raise(r) => {
                for e in [&r.exc, &r.cause].into_iter().flatten() {
                    self.expr(e);
                }
            }
            Stmt::Assert(a) => {
                self.expr(&a.test);
                if let Some(m) = &a.msg {
                    self.expr(m);
                }
            }
            Stmt::Delete(d) => d.targets.iter().for_each(|t| self.expr(t)),
            _ => {}
        }
    }

    /// The expressions of a pattern; what it binds is stored after it.
    fn pattern(&mut self, p: &'a Pattern, stores: &mut Vec<&'a str>) {
        let store = |stores: &mut Vec<&'a str>, n: &'a Option<ast::Identifier>| {
            stores.extend(n.as_ref().map(|n| n.as_str()));
        };
        match p {
            Pattern::MatchValue(p) => self.expr(&p.value),
            Pattern::MatchSingleton(_) => {}
            Pattern::MatchSequence(p) => {
                p.patterns.iter().for_each(|p| self.pattern(p, stores));
            }
            Pattern::MatchStar(p) => store(stores, &p.name),
            Pattern::MatchMapping(p) => {
                p.keys.iter().for_each(|k| self.expr(k));
                p.patterns.iter().for_each(|p| self.pattern(p, stores));
                store(stores, &p.rest);
            }
            Pattern::MatchClass(p) => {
                self.expr(&p.cls);
                p.arguments
                    .patterns
                    .iter()
                    .chain(p.arguments.keywords.iter().map(|k| &k.pattern))
                    .for_each(|p| self.pattern(p, stores));
            }
            Pattern::MatchAs(p) => {
                if let Some(of) = &p.pattern {
                    self.pattern(of, stores);
                }
                store(stores, &p.name);
            }
            // Each alternative binds the same names, in the order of the
            // first.
            Pattern::MatchOr(p) => {
                for (i, p) in p.patterns.iter().enumerate() {
                    let mut own = Vec::new();
                    self.pattern(p, &mut own);
                    if i == 0 {
                        stores.append(&mut own);
                    }
                }
            }
        }
    }

    fn expr(&mut self, e: &'a Expr) {
        self.visit_expr(e);
    }
}

impl<'a> Visitor<'a> for Order<'a> {
    fn visit_expr(&mut self, e: &'a Expr) {
        if let Some((generators, results)) = inlined(e) {
            if let Some(g) = generators.first() {
                self.visit_expr(&g.iter);
            }
            let own = targets(generators);
            for n in &own {
                if !self.names.contains(n) {
                    self.names.push(n);
                }
            }
            let before = self.hidden.len();
            self.hidden.extend(own);
            for (i, g) in generators.iter().enumerate() {
                if i > 0 {
                    self.visit_expr(&g.iter);
                }
                self.visit_expr(&g.target);
                g.ifs.iter().for_each(|c| self.visit_expr(c));
            }
            results.into_iter().for_each(|r| self.visit_expr(r));
            self.hidden.truncate(before);
            return;
        }
        match e {
            Expr::Name(n) => self.name(n.id.as_str()),
            Expr::Named(n) => {
                self.visit_expr(&n.value);
                // It binds in the function, not in a comprehension.
                if let Expr::Name(n) = &*n.target {
                    let hidden = std::mem::take(&mut self.hidden);
                    self.name(n.id.as_str());
                    self.hidden = hidden;
                }
            }
            Expr::Lambda(l) => {
                if let Some(p) = &l.parameters {
                    defaults(p).for_each(|d| self.visit_expr(d));
                }
            }
            Expr::Generator(g) => {
                if let Some(g) = g.generators.first() {
                    self.visit_expr(&g.iter);
                }
            }
            _ => walk_expr(self, e),
        }
    }
}
