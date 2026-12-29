//! Names a module binds in ways its statements do not show: through
//! `globals()`, `exec`, `setattr` on a module or on `builtins`.

use ruff_python_ast::statement_visitor::{self, StatementVisitor};
use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{self as ast, Expr, Stmt};

use super::HashSet;
use crate::languages::python::ParsedModule;

/// What such code of a module binds.
#[derive(Default)]
pub(super) struct Dynamic {
    /// Names written out (`globals()["name"] = value`).
    pub names: HashSet<String>,
    /// It may bind any name.
    pub any: bool,
    /// How many functions and classes the code looked at is in: `locals()`
    /// and `vars()` are the module's names only outside them.
    depth: usize,
    /// The variables of the function looked at that hold `globals()`, see
    /// [`super::global_names::held`].
    held: HashSet<String>,
    /// The names of the module that hold a module of `sys.modules`
    /// (`this = sys.modules[__name__]`).
    modules: HashSet<String>,
}

/// See [`Dynamic`].
pub(super) fn dynamic(module: &ParsedModule) -> Dynamic {
    let mut d = Dynamic::default();
    let words = [
        "globals",
        "exec",
        "builtin",
        "sys.modules",
        "vars",
        "locals",
    ];
    if words.iter().any(|w| module.text.contains(w)) {
        let mut found = Modules(HashSet::default());
        found.visit_body(&module.ast.body);
        d.modules = found.0;
        d.visit_body(&module.ast.body);
    }
    d
}

struct Modules(HashSet<String>);

impl<'a> StatementVisitor<'a> for Modules {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        if let Stmt::Assign(a) = stmt
            && is_modules_item(&a.value)
        {
            let names = a.targets.iter().filter_map(Expr::as_name_expr);
            self.0.extend(names.map(|n| n.id.to_string()));
        }
        statement_visitor::walk_stmt(self, stmt);
    }
}

/// Functions that only read the names they are given.
const READERS: &[&str] = &[
    "dict",
    "eval",
    "frozenset",
    "len",
    "list",
    "print",
    "repr",
    "set",
    "sorted",
    "str",
    "tuple",
];

fn is_name(e: &Expr, names: &[&str]) -> bool {
    matches!(e, Expr::Name(n) if names.contains(&n.id.as_str()))
}

const BUILTINS: &[&str] = &["builtins", "__builtin__", "__builtins__"];

impl Dynamic {
    /// `globals()`, or `vars()` and `locals()` of the module.
    fn is_namespace(&self, e: &Expr) -> bool {
        let c = match e {
            Expr::Call(c) => c,
            Expr::Name(n) => return self.held.contains(n.id.as_str()),
            _ => return false,
        };
        c.arguments.is_empty()
            && (is_name(&c.func, &["globals"])
                || self.depth == 0 && is_name(&c.func, &["vars", "locals"]))
    }

    /// `builtins`, or a module of `sys.modules`.
    fn is_module(&self, e: &Expr) -> bool {
        is_name(e, BUILTINS)
            || is_modules_item(e)
            || matches!(e, Expr::Name(n) if self.modules.contains(n.id.as_str()))
    }

    fn bind(&mut self, name: &Expr) {
        match name {
            Expr::StringLiteral(s) => {
                self.names.insert(s.value.to_str().to_owned());
            }
            other => {
                self.any = true;
                self.visit_expr(other);
            }
        }
    }

    /// `for name in globals()` of a comprehension reads the names.
    fn comprehended(&mut self, generators: &[ast::Comprehension]) {
        for g in generators {
            self.read(&g.iter);
            for e in &g.ifs {
                self.visit_expr(e);
            }
        }
    }

    /// `e`, where what it is used for only reads the names it holds.
    fn read(&mut self, e: &Expr) {
        if !self.is_namespace(e) {
            self.visit_expr(e);
        }
    }
}

impl<'a> Visitor<'a> for Dynamic {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        let (body, inner) = match stmt {
            Stmt::FunctionDef(f) => {
                for d in &f.decorator_list {
                    self.visit_expr(&d.expression);
                }
                self.visit_parameters(&f.parameters);
                // A variable of a function has the name in it alone, and
                // no function inside uses it.
                let around = std::mem::replace(&mut self.held, super::global_names::held(&f.body));
                self.depth += 1;
                self.visit_body(&f.body);
                self.depth -= 1;
                self.held = around;
                return;
            }
            Stmt::Assign(a)
                if self.is_namespace(&a.value)
                    && matches!(&a.targets[..], [t @ Expr::Name(_)] if self.is_namespace(t)) =>
            {
                return;
            }
            Stmt::ClassDef(c) => {
                for d in &c.decorator_list {
                    self.visit_expr(&d.expression);
                }
                if let Some(a) = &c.arguments {
                    self.visit_arguments(a);
                }
                (&c.body, true)
            }
            // `for name in globals():` reads the names.
            Stmt::For(f) => {
                self.read(&f.iter);
                self.visit_body(&f.body);
                return self.visit_body(&f.orelse);
            }
            _ => return walk_stmt(self, stmt),
        };
        self.depth += usize::from(inner);
        self.visit_body(body);
        self.depth -= usize::from(inner);
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        match expr {
            Expr::Lambda(l) => {
                if let Some(p) = &l.parameters {
                    self.visit_parameters(p);
                }
                self.depth += 1;
                self.visit_expr(&l.body);
                self.depth -= 1;
            }
            _ if self.is_namespace(expr) => self.any = true,
            Expr::Subscript(s) if self.is_namespace(&s.value) => match s.ctx {
                ast::ExprContext::Load => self.visit_expr(&s.slice),
                _ => self.bind(&s.slice),
            },
            Expr::Subscript(s)
                if !s.ctx.is_load()
                    && matches!(s.value.as_ref(), Expr::Attribute(a) if a.attr.as_str() == "__dict__"
                        && is_name(&a.value, BUILTINS)) =>
            {
                self.bind(&s.slice)
            }
            Expr::Attribute(a)
                if self.is_namespace(&a.value)
                    && matches!(
                        a.attr.as_str(),
                        "get" | "keys" | "values" | "items" | "copy" | "__contains__"
                    ) => {}
            Expr::Attribute(a) if !a.ctx.is_load() && self.is_module(&a.value) => {
                self.names.insert(a.attr.to_string());
            }
            Expr::Compare(c) => {
                for e in &c.operands {
                    self.read(e);
                }
            }
            Expr::Dict(d) => {
                for item in &d.items {
                    match &item.key {
                        Some(k) => {
                            self.visit_expr(k);
                            self.visit_expr(&item.value);
                        }
                        // `{**globals()}`: a copy.
                        None => self.read(&item.value),
                    }
                }
            }
            Expr::Call(c) => {
                let args = &c.arguments.args;
                if is_name(&c.func, &["exec"]) {
                    // With names of its own, those are what it binds; in a
                    // function, those of the call.
                    match args.get(1) {
                        Some(e) if !self.is_namespace(e) => {}
                        None if self.depth > 0 => {}
                        _ => self.any = true,
                    }
                    return;
                }
                if is_name(&c.func, &["setattr"])
                    && let [of, name, value] = &args[..]
                    && self.is_module(of)
                {
                    self.bind(name);
                    self.visit_expr(value);
                    return;
                }
                self.visit_expr(&c.func);
                let reads = is_name(&c.func, READERS);
                for e in args {
                    match reads {
                        true => self.read(e),
                        false => self.visit_expr(e),
                    }
                }
                for k in &c.arguments.keywords {
                    match k.arg {
                        None => self.read(&k.value),
                        Some(_) => self.visit_expr(&k.value),
                    }
                }
            }
            Expr::ListComp(ast::ExprListComp {
                elt, generators, ..
            })
            | Expr::SetComp(ast::ExprSetComp {
                elt, generators, ..
            })
            | Expr::Generator(ast::ExprGenerator {
                elt, generators, ..
            }) => {
                self.visit_expr(elt);
                self.comprehended(generators);
            }
            Expr::DictComp(c) => {
                for e in c.key.iter().chain([&c.value]) {
                    self.visit_expr(e);
                }
                self.comprehended(&c.generators);
            }
            _ => walk_expr(self, expr),
        }
    }
}

/// `sys.modules[...]`.
fn is_modules_item(e: &Expr) -> bool {
    let Expr::Subscript(s) = e else { return false };
    matches!(s.value.as_ref(), Expr::Attribute(a)
        if a.attr.as_str() == "modules" && is_name(&a.value, &["sys"]))
}
