//! Attributes code sets on classes other than by a `def` in the class body
//! (`area = compute_area`, `Shape.area = compute_area`,
//! `setattr(cls, "area", compute_area)`), or by a `def` with a decorator of the
//! code: a plain function there is called with the object as its first
//! argument.

use crate::fast::HashSet;
use std::collections::BTreeMap;

use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{Expr, Stmt};

use super::privates::last_written;
use super::{ParsedModule, flow};

#[derive(Default)]
pub(super) struct OnClasses<'m> {
    /// Those set to a function of the code or to what is made of one
    /// (`m = partialmethod(f, 1)`).
    pub made: HashSet<&'m str>,
    /// The names of the attributes.
    names: HashSet<&'m str>,
    /// Some are set by computed name.
    any: bool,
    /// The names of what they are set to.
    pub values: HashSet<&'m str>,
}

impl<'m> OnClasses<'m> {
    pub fn of(modules: &'m BTreeMap<String, ParsedModule>) -> Self {
        let mut known = Known::default();
        for m in modules.values() {
            known.visit_body(&m.ast.body);
        }
        let mut scan = Scan {
            known,
            in_class: false,
            found: OnClasses::default(),
        };
        for m in modules.values() {
            scan.visit_body(&m.ast.body);
        }
        scan.found
    }

    pub fn has(&self, name: &str) -> bool {
        self.any || self.names.contains(name)
    }

    /// Some class may hold the function, or what the function around it
    /// gives.
    pub fn holds(&self, symbol: &str) -> bool {
        let names = symbol.rsplit('.').take(2);
        names.into_iter().any(|n| self.values.contains(n))
    }

    /// The names, and whether there may be any others.
    pub fn owned(&self) -> (HashSet<String>, bool) {
        (
            self.names.iter().map(|n| (*n).to_owned()).collect(),
            self.any,
        )
    }
}

/// The function `property(get, set)` gives the values an attribute is set to.
pub(super) fn setter_given(value: &Expr) -> Option<&str> {
    given_to_property(value, "fset", 1)
}

/// The function `del obj.x` runs, of `x = property(get_x, set_x, del_x)`.
pub(super) fn deleter_given(value: &Expr) -> Option<&str> {
    given_to_property(value, "fdel", 2)
}

fn given_to_property<'e>(value: &'e Expr, name: &str, position: usize) -> Option<&'e str> {
    let Expr::Call(c) = value else { return None };
    if last(&c.func) != Some("property") {
        return None;
    }
    let given = c.arguments.find_argument_value(name, position)?;
    given.as_name_expr().map(|n| n.id.as_str())
}

/// The function `property(get)` or `cached_property(get)` runs when the
/// attribute is read.
pub(super) fn getter_given(value: &Expr) -> Option<&str> {
    let Expr::Call(c) = value else { return None };
    let argument = match last(&c.func)? {
        "property" => "fget",
        "cached_property" => "func",
        _ => return None,
    };
    let given = c.arguments.find_argument_value(argument, 0)?;
    given.as_name_expr().map(|n| n.id.as_str())
}

/// The classes of the code and its functions that take `self` though no
/// class defines them, by name.
#[derive(Default)]
struct Known<'m> {
    classes: HashSet<&'m str>,
    methods: HashSet<&'m str>,
    functions: HashSet<&'m str>,
    in_class: bool,
}

impl<'m> Visitor<'m> for Known<'m> {
    fn visit_stmt(&mut self, s: &'m Stmt) {
        let around = self.in_class;
        match s {
            Stmt::ClassDef(c) => {
                self.classes.insert(c.name.id.as_str());
                self.in_class = true;
            }
            Stmt::FunctionDef(f) => {
                let ps = &f.parameters;
                let first = ps.posonlyargs.iter().chain(&ps.args).next();
                if !around {
                    self.functions.insert(f.name.id.as_str());
                    if first.is_some_and(|p| p.parameter.name.id.as_str() == "self") {
                        self.methods.insert(f.name.id.as_str());
                    }
                }
                self.in_class = false;
            }
            _ => {}
        }
        walk_stmt(self, s);
        self.in_class = around;
    }
    fn visit_expr(&mut self, _: &'m Expr) {}
}

struct Scan<'m> {
    known: Known<'m>,
    in_class: bool,
    found: OnClasses<'m>,
}

/// The name of a name or of an attribute.
fn last(e: &Expr) -> Option<&str> {
    match e {
        Expr::Name(n) => Some(n.id.as_str()),
        Expr::Attribute(a) => Some(a.attr.as_str()),
        _ => None,
    }
}

impl<'m> Scan<'m> {
    /// The expression gives a class.
    fn class(&self, e: &Expr) -> bool {
        if let Expr::Call(c) = e {
            return last(&c.func) == Some("type") && c.arguments.args.len() == 1;
        }
        last(e).is_some_and(|n| {
            matches!(n, "cls" | "klass" | "kls" | "class_" | "__class__")
                || self.known.classes.contains(n)
                || n.trim_start_matches('_').starts_with(char::is_uppercase)
        })
    }

    /// The function of the code a decorator is.
    fn wraps(&self, e: &'m Expr) -> Option<&'m str> {
        let f = match e {
            Expr::Call(c) => &c.func,
            e => e,
        };
        last(f).filter(|n| self.known.functions.contains(n))
    }

    fn set(&mut self, name: Option<&'m str>, value: &'m Expr) {
        if value.is_literal_expr() {
            return;
        }
        match name {
            Some(name) => {
                self.found.names.insert(name);
                let given = match value {
                    Expr::Call(c) => &*c.arguments.args,
                    v => std::slice::from_ref(v),
                };
                if given
                    .iter()
                    .filter_map(last)
                    .any(|f| self.known.functions.contains(f))
                {
                    self.found.made.insert(name);
                }
            }
            None => self.found.any = true,
        }
        self.found.values.extend(last(value));
        if let Expr::Call(c) = value {
            // `partialmethod(run, 1)`, `staticmethod(run)`; `logged(run)`
            // gives a function in `logged`.
            self.found
                .values
                .extend(c.arguments.args.iter().filter_map(last));
            self.found.values.extend(last(&c.func));
        }
    }

    fn assign(&mut self, target: &'m Expr, value: &'m Expr) {
        match target {
            Expr::Name(_) if self.in_class => self.set(last_written(target), value),
            Expr::Attribute(a)
                if self.class(&a.value)
                    || last(value).is_some_and(|v| self.known.methods.contains(v)) =>
            {
                self.set(last_written(target), value);
            }
            Expr::Tuple(t) => {
                if let Expr::Tuple(v) = value
                    && v.elts.len() == t.elts.len()
                {
                    for (t, v) in t.elts.iter().zip(&v.elts) {
                        self.assign(t, v);
                    }
                }
            }
            _ => {}
        }
    }
}

impl<'m> Visitor<'m> for Scan<'m> {
    fn visit_stmt(&mut self, s: &'m Stmt) {
        let around = self.in_class;
        match s {
            Stmt::ClassDef(_) => self.in_class = true,
            Stmt::FunctionDef(f) => {
                // The class holds what a decorator of the code gives.
                for d in f.decorator_list.iter().filter(|_| around) {
                    if let Some(name) = self.wraps(&d.expression) {
                        self.found.names.insert(f.name.id.as_str());
                        self.found.values.insert(name);
                    }
                }
                self.in_class = false;
            }
            Stmt::Assign(a) => a.targets.iter().for_each(|t| self.assign(t, &a.value)),
            Stmt::AnnAssign(a) => {
                if let Some(v) = &a.value {
                    self.assign(&a.target, v);
                }
            }
            _ => {}
        }
        walk_stmt(self, s);
        self.in_class = around;
    }

    fn visit_expr(&mut self, e: &'m Expr) {
        if let Expr::Call(c) = e
            && let Some([object, name, value]) = flow::set_call(c)
            && (self.class(object) || last(value).is_some_and(|v| self.known.methods.contains(v)))
        {
            let name = match name {
                Expr::StringLiteral(s) => Some(s.value.to_str()),
                _ => None,
            };
            self.set(name, value);
        }
        walk_expr(self, e);
    }
}
