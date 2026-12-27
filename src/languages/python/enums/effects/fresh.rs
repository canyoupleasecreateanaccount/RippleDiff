//! Names of a function that stand for no function the rest of the code has:
//! an attribute stored on what they name (`wrapper.calls = 0` on a function
//! defined there) is not on one of those.

use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{self as ast, Expr, ExprContext, Stmt};

use super::{Code, Program, dotted};

/// How many calls and names one function is followed through, at most.
const MAX_HOPS: usize = 6;

/// What a function binds a name to, in its own code.
#[derive(Default)]
struct Bound<'a> {
    name: &'a str,
    defs: Vec<&'a ast::StmtFunctionDef>,
    values: Vec<&'a Expr>,
    /// Another way: a loop, an import, a class.
    other: bool,
}

impl<'a> Visitor<'a> for Bound<'a> {
    fn visit_stmt(&mut self, s: &'a Stmt) {
        match s {
            Stmt::FunctionDef(f) => {
                if f.name.id.as_str() == self.name {
                    self.defs.push(f);
                }
            }
            Stmt::ClassDef(c) => self.other |= c.name.id.as_str() == self.name,
            Stmt::Assign(a) => {
                for t in &a.targets {
                    match t {
                        Expr::Name(n) if n.id.as_str() == self.name => self.values.push(&a.value),
                        t => self.visit_expr(t),
                    }
                }
                self.visit_expr(&a.value);
            }
            Stmt::Global(g) => self.other |= g.names.iter().any(|n| n.id.as_str() == self.name),
            Stmt::Nonlocal(g) => self.other |= g.names.iter().any(|n| n.id.as_str() == self.name),
            Stmt::Import(i) => self.other |= i.names.iter().any(|a| self.imports(a)),
            Stmt::ImportFrom(i) => self.other |= i.names.iter().any(|a| self.imports(a)),
            s => walk_stmt(self, s),
        }
    }

    fn visit_expr(&mut self, e: &'a Expr) {
        match e {
            Expr::Name(n) if !matches!(n.ctx, ExprContext::Load) => {
                self.other |= n.id.as_str() == self.name;
            }
            Expr::Lambda(_) => {}
            e => walk_expr(self, e),
        }
    }

    fn visit_except_handler(&mut self, h: &'a ast::ExceptHandler) {
        let ast::ExceptHandler::ExceptHandler(e) = h;
        self.other |= e.name.as_ref().is_some_and(|n| n.id.as_str() == self.name);
        ruff_python_ast::visitor::walk_except_handler(self, h);
    }

    fn visit_pattern(&mut self, _: &'a ast::Pattern) {
        self.other = true;
    }
}

impl Bound<'_> {
    fn imports(&self, a: &ast::Alias) -> bool {
        let first = a.name.id.split('.').next();
        a.asname.as_ref().map(|n| n.id.as_str()).or(first) == Some(self.name) || &*a.name.id == "*"
    }
}

/// The values a function returns, but for those of the functions in it.
#[derive(Default)]
struct Returned<'a> {
    values: Vec<Option<&'a Expr>>,
}

impl<'a> Visitor<'a> for Returned<'a> {
    fn visit_stmt(&mut self, s: &'a Stmt) {
        match s {
            Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {}
            Stmt::Return(r) => self.values.push(r.value.as_deref()),
            s => walk_stmt(self, s),
        }
    }
}

/// Whether the decorators of a function give the function itself back or
/// make another: `functools.wraps(f)` only copies names to it.
fn undecorated(def: &ast::StmtFunctionDef) -> bool {
    def.decorator_list.iter().all(|d| {
        let Expr::Call(c) = &d.expression else {
            return false;
        };
        dotted(&c.func).is_some_and(|p| matches!(p[..], ["wraps"] | ["functools", "wraps"]))
    })
}

impl<'a> Program<'a> {
    /// Whether the name `name` in the code `code` stands for a function
    /// that this run of the code (or of one it is in) has just made, or for
    /// something that is no function.
    pub(super) fn no_own_function(&self, code: usize, name: &str) -> bool {
        self.made_here(code, name, 0)
    }

    fn made_here(&self, code: usize, name: &str, hops: usize) -> bool {
        let Some((code, bound)) = self.bound_in(code, name).filter(|_| hops < MAX_HOPS) else {
            return false;
        };
        !bound.other
            && bound.defs.len() + bound.values.len() > 0
            && bound.defs.iter().all(|d| undecorated(d))
            && bound
                .values
                .iter()
                .all(|v| self.new_value(code, v, hops + 1))
    }

    /// What binds `name` where the code `code` reads it: the code that does,
    /// and how.
    fn bound_in<'n>(&self, code: usize, name: &'n str) -> Option<(usize, Bound<'n>)>
    where
        'a: 'n,
    {
        let mut at = Some(code);
        while let Some(i) = at {
            let c: &Code<'a> = &self.codes[i];
            let def = c.def?;
            if c.params.iter().any(|p| p == name) || c.this.as_deref() == Some(name) {
                return None;
            }
            if c.locals.contains_key(name) {
                let mut bound = Bound {
                    name,
                    ..Bound::default()
                };
                bound.visit_body(&def.body);
                return Some((i, bound));
            }
            at = c.parent;
        }
        None
    }

    fn new_value(&self, code: usize, e: &Expr, hops: usize) -> bool {
        match e {
            Expr::Lambda(_) => true,
            Expr::Dict(_) | Expr::List(_) | Expr::Set(_) | Expr::Tuple(_) => true,
            Expr::Subscript(s) => dotted(&s.value).as_deref() == Some(&["sys", "modules"]),
            Expr::Name(n) => self.made_here(code, n.id.as_str(), hops),
            Expr::If(i) => {
                self.new_value(code, &i.body, hops) && self.new_value(code, &i.orelse, hops)
            }
            Expr::Call(c) => {
                let args = &c.arguments.args;
                match dotted(&c.func).as_deref() {
                    Some(["importlib", "import_module"] | ["import_module"] | ["__import__"]) => {
                        true
                    }
                    Some(["cast"] | ["typing", "cast"]) if args.len() == 2 => {
                        self.new_value(code, &args[1], hops)
                    }
                    Some([name]) => self
                        .called(code, name)
                        .is_some_and(|callee| self.gives_new(callee, hops)),
                    _ => false,
                }
            }
            _ => false,
        }
    }

    /// The function a plain name stands for in the code `code`: one defined
    /// around it, or at the top level of its module.
    fn called(&self, code: usize, name: &str) -> Option<usize> {
        let mut at = Some(code);
        while let Some(i) = at {
            let c = &self.codes[i];
            if let Some(&f) = c.nested.get(name) {
                let (_, bound) = self.bound_in(i, name)?;
                let one = !bound.other && bound.values.is_empty() && bound.defs.len() == 1;
                return one.then_some(f);
            }
            if c.def.is_none() {
                break;
            }
            if c.locals.contains_key(name) || c.params.iter().any(|p| p == name) {
                return None;
            }
            at = c.parent;
        }
        let module = self.names[self.codes[code].module];
        self.functions.get(&format!("{module}.{name}")).copied()
    }

    fn gives_new(&self, code: usize, hops: usize) -> bool {
        let Some(def) = self.codes[code].def else {
            return false;
        };
        let mut returned = Returned::default();
        returned.visit_body(&def.body);
        def.decorator_list.is_empty()
            && !def.is_async
            && !returned.values.is_empty()
            && returned
                .values
                .iter()
                .all(|v| v.is_some_and(|v| self.new_value(code, v, hops + 1)))
    }
}
