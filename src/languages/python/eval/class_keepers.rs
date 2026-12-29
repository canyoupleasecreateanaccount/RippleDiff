//! Class decorators that can be written with and without a name:
//!
//! ```python
//! class Factory:
//!     @classmethod
//!     def register(cls, name=None):
//!         def of_class(k):
//!             cls.made[k.__name__] = k
//!             return k
//!         if name is None:
//!             return of_class          # @Factory.register()
//!         if callable(name):
//!             return of_class(name)    # @Factory.register
//!         ...
//! ```
//!
//! The run applies such a decorator to the class. Where it cannot (what the
//! registry holds at that moment is not known), what is written here tells
//! that the class it gives back is the one it was given.

use std::collections::HashMap;

use ruff_python_ast::{self as ast, Expr, Stmt};

use super::{is_generator, is_method_kind_decorator, keeps_class, returns_class_keeper};

/// What the function gives back in one of its `return`s.
#[derive(Clone, Copy, PartialEq)]
enum Given {
    /// The class it is given.
    Class,
    /// A function that gives back the class it is given.
    Keeper,
}

/// Whether the decorator `def` (a method, by `method`) gives back the class
/// it stands on and does nothing to it, by each of its `return`s: `called`
/// for `@register("name")`, else `@register`.
pub(crate) fn gives_class_back(def: &ast::StmtFunctionDef, method: bool, called: bool) -> bool {
    let kinds: Vec<&Expr> = def.decorator_list.iter().map(|d| &d.expression).collect();
    if def.is_async || is_generator(&def.body) || !kinds.iter().all(|d| is_method_kind_decorator(d))
    {
        return false;
    }
    let is_static = (kinds.iter()).any(|d| matches!(d, Expr::Name(n) if n.id == "staticmethod"));
    let p = &def.parameters;
    let first = usize::from(method && !is_static);
    let Some(param) = p.posonlyargs.iter().chain(p.args.iter()).nth(first) else {
        return false;
    };
    let name = param.parameter.name.id.as_str();
    let mut own = Own::default();
    own.read(&def.body);
    let follows = |d: &&ast::StmtFunctionDef| keeps_class(d) || returns_class_keeper(d);
    if own.other || own.defs.contains_key(name) || !own.defs.values().flatten().all(follows) {
        return false;
    }
    let is_param = |e: &Expr| matches!(e, Expr::Name(n) if n.id.as_str() == name);
    let every = |n: &str, asked: &dyn Fn(&ast::StmtFunctionDef) -> bool| {
        own.defs
            .get(n)
            .is_some_and(|defs| defs.iter().all(|d| asked(d)))
    };
    let given = |e: &Expr| match e {
        e if is_param(e) => Some(Given::Class),
        Expr::Name(n) if every(&n.id, &keeps_class) => Some(Given::Keeper),
        Expr::Call(c) => {
            let Expr::Name(f) = c.func.as_ref() else {
                return None;
            };
            let on_param =
                c.arguments.keywords.is_empty() && matches!(&*c.arguments.args, [x] if is_param(x));
            if on_param && every(&f.id, &keeps_class) {
                Some(Given::Class)
            } else {
                every(&f.id, &returns_class_keeper).then_some(Given::Keeper)
            }
        }
        _ => None,
    };
    let Some(all) = (own.returns.iter())
        .map(|r| given(r.as_deref()?))
        .collect::<Option<Vec<Given>>>()
    else {
        return false;
    };
    // Which `return` runs depends on what it is given: a class for one way
    // to write it, a name for the other.
    let wanted = if called { Given::Keeper } else { Given::Class };
    all.contains(&wanted) && (called || only_asked(&def.body, name, &own.defs))
}

/// The nested functions of a body, its `return`s, and whether anything else
/// binds names there.
#[derive(Default)]
struct Own<'a> {
    defs: HashMap<&'a str, Vec<&'a ast::StmtFunctionDef>>,
    returns: Vec<Option<&'a Expr>>,
    other: bool,
}

impl<'a> Own<'a> {
    fn read(&mut self, body: &'a [Stmt]) {
        for s in body {
            match s {
                Stmt::FunctionDef(f) if f.decorator_list.is_empty() => {
                    self.defs.entry(f.name.id.as_str()).or_default().push(f);
                }
                Stmt::Return(r) => self.returns.push(r.value.as_deref()),
                Stmt::If(i) => {
                    self.read(&i.body);
                    for c in &i.elif_else_clauses {
                        self.read(&c.body);
                    }
                }
                Stmt::Raise(_) | Stmt::Expr(_) | Stmt::Pass(_) | Stmt::Assert(_) => {}
                _ => self.other = true,
            }
        }
    }
}

/// Whether the body only asks what `name` is (`callable(name)`, `name is
/// None`, `isinstance(name, str)`), gives it to one of its nested functions
/// `defs` or gives it back, and these only read it.
fn only_asked(body: &[Stmt], name: &str, defs: &HashMap<&str, Vec<&ast::StmtFunctionDef>>) -> bool {
    use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
    struct V<'n, 'd> {
        name: &'n str,
        defs: &'d HashMap<&'d str, Vec<&'d ast::StmtFunctionDef>>,
        /// Inside a nested function, where `name` is what a closure holds.
        nested: bool,
        all: usize,
        asked: usize,
        /// Something may be done to it.
        used: bool,
    }
    impl<'a> Visitor<'a> for V<'_, '_> {
        fn visit_stmt(&mut self, s: &'a Stmt) {
            match s {
                Stmt::Return(r) if r.value.as_deref().is_some_and(|e| self.is(e)) => {
                    self.asked += 1;
                }
                Stmt::FunctionDef(f) => {
                    let mut given = f.parameters.iter().map(|p| p.name().id.as_str());
                    if !given.any(|p| p == self.name) {
                        let outer = std::mem::replace(&mut self.nested, true);
                        walk_stmt(self, s);
                        self.nested = outer;
                    }
                    return;
                }
                _ => {}
            }
            walk_stmt(self, s);
        }
        fn visit_expr(&mut self, e: &'a Expr) {
            match e {
                e if self.is(e) => self.all += usize::from(!self.nested),
                Expr::Compare(c)
                    if !self.nested
                        && matches!(&*c.operands, [x, Expr::NoneLiteral(_)] if self.is(x))
                        && matches!(&*c.ops, [ast::CmpOp::Is | ast::CmpOp::IsNot]) =>
                {
                    self.asked += 1;
                }
                Expr::Attribute(a) if self.is(&a.value) && !a.ctx.is_load() => self.used = true,
                Expr::Call(c) => {
                    let func = super::dotted(&c.func);
                    let asks = match func.as_deref() {
                        Some(["callable" | "isinstance" | "issubclass" | "str" | "repr"]) => true,
                        Some(["inspect", "isclass"]) => true,
                        Some([f]) => self.defs.contains_key(f),
                        _ => false,
                    };
                    let args = c.arguments.args.iter();
                    let args = args.chain(c.arguments.keywords.iter().map(|k| &k.value));
                    let given = args.filter(|a| self.is(a)).count();
                    self.used |= given > 0 && !asks
                        || func.is_some_and(|f| f.len() > 1 && f[0] == self.name);
                    if !self.nested {
                        self.asked += given;
                    }
                }
                _ => {}
            }
            walk_expr(self, e);
        }
    }
    impl V<'_, '_> {
        fn is(&self, e: &Expr) -> bool {
            matches!(e, Expr::Name(n) if n.id.as_str() == self.name)
        }
    }
    let mut v = V {
        name,
        defs,
        nested: false,
        all: 0,
        asked: 0,
        used: false,
    };
    for s in body {
        v.visit_stmt(s);
    }
    v.all == v.asked && !v.used
}
