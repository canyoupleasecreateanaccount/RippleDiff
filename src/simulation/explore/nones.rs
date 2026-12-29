//! What the code asks `is None` of. A parameter without `=None` and without
//! `Optional` can be None all the same when the code foresees it.

use std::collections::BTreeSet;

use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{CmpOp, Expr, Pattern, Singleton, Stmt, StmtFunctionDef};

/// Names (`x is None`) and attributes of names (`self.x is None`) that
/// functions compare with None.
#[derive(Default)]
pub(super) struct Nones(BTreeSet<(String, Option<String>)>);

impl Nones {
    pub(super) fn of<'a>(defs: impl IntoIterator<Item = &'a StmtFunctionDef>) -> Self {
        let mut found = Self::default();
        for def in defs {
            found.visit_body(&def.body);
        }
        found
    }

    pub(super) fn name(&self, name: &str) -> bool {
        self.0.contains(&(name.to_owned(), None))
    }

    pub(super) fn attribute(&self, name: &str, attribute: &str) -> bool {
        self.0
            .contains(&(name.to_owned(), Some(attribute.to_owned())))
    }

    /// Whether the constructor `init` asks it of its parameter `param`, or
    /// one of `methods` of the attribute it keeps the parameter in.
    pub(super) fn of_argument(
        init: &StmtFunctionDef,
        param: &str,
        methods: &[&StmtFunctionDef],
    ) -> bool {
        if Self::of([init]).name(param) {
            return true;
        }
        let first = |d: &StmtFunctionDef| d.parameters.iter().next().map(|p| p.name().id.clone());
        let Some(me) = first(init) else { return false };
        let kept = init.body.iter().filter_map(|s| {
            let (target, value) = match s {
                Stmt::Assign(a) => (a.targets.first()?, a.value.as_ref()),
                Stmt::AnnAssign(a) => (a.target.as_ref(), a.value.as_deref()?),
                _ => return None,
            };
            let given = matches!(value, Expr::Name(n) if n.id.as_str() == param);
            let to = target.as_attribute_expr().filter(|_| given)?;
            let own = matches!(to.value.as_ref(), Expr::Name(n) if n.id == me);
            own.then_some(to.attr.as_str())
        });
        let kept: Vec<&str> = kept.collect();
        !kept.is_empty()
            && methods.iter().any(|d| {
                let asked = Self::of([*d]);
                first(d).is_some_and(|me| kept.iter().any(|a| asked.attribute(&me, a)))
            })
    }

    fn add(&mut self, e: &Expr) {
        match e {
            Expr::Name(n) => _ = self.0.insert((n.id.to_string(), None)),
            Expr::Attribute(a) => {
                if let Expr::Name(n) = a.value.as_ref() {
                    self.0.insert((n.id.to_string(), Some(a.attr.to_string())));
                }
            }
            _ => {}
        }
    }
}

impl<'a> Visitor<'a> for Nones {
    fn visit_stmt(&mut self, s: &'a Stmt) {
        if let Stmt::Match(m) = s
            && m.cases.iter().any(|c| matches_none(&c.pattern))
        {
            self.add(&m.subject);
        }
        walk_stmt(self, s);
    }

    fn visit_expr(&mut self, e: &'a Expr) {
        if let Expr::Compare(c) = e {
            for (i, op) in c.ops.iter().enumerate() {
                let (left, right) = (&c.operands[i], &c.operands[i + 1]);
                match op {
                    CmpOp::Is | CmpOp::IsNot | CmpOp::Eq | CmpOp::NotEq => {
                        if right.is_none_literal_expr() {
                            self.add(left);
                        } else if left.is_none_literal_expr() {
                            self.add(right);
                        }
                    }
                    CmpOp::In | CmpOp::NotIn => {
                        let items: &[Expr] = match right {
                            Expr::Tuple(t) => &t.elts,
                            Expr::List(l) => &l.elts,
                            Expr::Set(s) => &s.elts,
                            _ => &[],
                        };
                        if items.iter().any(Expr::is_none_literal_expr) {
                            self.add(left);
                        }
                    }
                    _ => {}
                }
            }
        }
        walk_expr(self, e);
    }
}

fn matches_none(p: &Pattern) -> bool {
    match p {
        Pattern::MatchSingleton(s) => s.value == Singleton::None,
        Pattern::MatchOr(o) => o.patterns.iter().any(matches_none),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_code_compares_with_none() {
        let text = "def f(self, a, b, c, d, e, g):\n    if a is None or self.x is not None:\n        return b in (None, 1)\n    match c:\n        case None | 2:\n            return None == d\n    return e is g\n";
        let parsed = ruff_python_parser::parse_module(text).unwrap();
        let Stmt::FunctionDef(def) = &parsed.syntax().body[0] else {
            unreachable!()
        };
        let nones = Nones::of([def]);
        let asked: Vec<&str> = ["a", "b", "c", "d", "e", "g"]
            .into_iter()
            .filter(|n| nones.name(n))
            .collect();
        assert_eq!(asked, ["a", "b", "c", "d"]);
        assert!(nones.attribute("self", "x") && !nones.attribute("self", "y"));
    }

    #[test]
    fn a_constructor_argument_is_asked_where_it_is_kept() {
        let text = "def __init__(self, a, b, c):\n    self._a = a\n    self.b = b\n    if c is None:\n        c = 1\ndef m(me):\n    return me._a is None\n";
        let parsed = ruff_python_parser::parse_module(text).unwrap();
        let defs: Vec<_> = (parsed.syntax().body.iter())
            .filter_map(|s| s.as_function_def_stmt())
            .collect();
        let asked = |p| Nones::of_argument(defs[0], p, &defs[1..]);
        assert!(asked("a") && !asked("b") && asked("c"));
    }
}
