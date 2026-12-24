//! Branches on something a run does not know, in code that runs when its
//! module is imported. The analyzed function runs, so the import succeeded:
//! a branch that raises was not taken (`if name in registry: raise
//! ValueError(name)`), and one that only writes a message changes nothing
//! (`if name in registry: logger.warning("overwriting %s", name)`).

use ruff_python_ast::visitor::{Visitor, walk_expr};
use ruff_python_ast::{Expr, Stmt};

use super::{Frame, Interp};
use crate::languages::python::mutation::{LOG_MESSAGES, is_logger_name};

/// A test and what runs when it holds; no test for `else`.
pub(super) type Clause<'s> = (Option<&'s Expr>, &'s [Stmt]);

/// What an import did at an `if` with an unknown test.
pub(super) enum Branch {
    /// Not this branch: the next test is looked at.
    Skip,
    Take,
    /// One of them, which changes nothing that is read later.
    Any,
}

impl<'s> Interp<'s> {
    /// Whether the code that runs now is part of an import that an exception
    /// here would end (no code around handles it).
    pub(super) fn must_go_on(&self) -> bool {
        self.importing > 0 && self.guards.last() == Some(&0)
    }

    /// What the import did at `clauses`, whose first test is unknown.
    pub(super) fn branch_at_import(
        &mut self,
        f: &mut Frame<'s>,
        clauses: &[Clause<'s>],
    ) -> Option<Branch> {
        if !self.must_go_on() {
            return None;
        }
        let raises = |body: &[Stmt]| matches!(body.last(), Some(Stmt::Raise(_)));
        let mut set = Vec::new();
        if clauses.iter().all(|(_, body)| idle(body, &mut set)) {
            if set.iter().any(|n| f.globals.contains(*n)) {
                return None;
            }
            for name in set {
                self.bind_local(f, name, None);
            }
            return Some(Branch::Any);
        }
        let [(_, first), rest @ ..] = clauses else {
            return None;
        };
        if raises(first) {
            return Some(Branch::Skip);
        }
        let otherwise = matches!(rest.last(), Some((None, _)));
        (otherwise && rest.iter().all(|(_, body)| raises(body))).then_some(Branch::Take)
    }
}

/// Whether `body` only writes messages, raises and sets the local names
/// `set` gets.
fn idle<'a>(body: &'a [Stmt], set: &mut Vec<&'a str>) -> bool {
    body.iter().all(|s| match s {
        Stmt::Pass(_) | Stmt::Raise(_) => true,
        Stmt::Expr(e) => match e.value.as_ref() {
            Expr::StringLiteral(_) => true,
            Expr::Call(c) => {
                let writes = match c.func.as_ref() {
                    Expr::Name(n) => n.id.as_str() == "print",
                    Expr::Attribute(a) => match a.value.as_ref() {
                        Expr::Name(n) => {
                            LOG_MESSAGES.contains(&a.attr.as_str())
                                && (is_logger_name(&n.id) || n.id.as_str() == "logging")
                                || n.id.as_str() == "warnings" && a.attr.as_str() == "warn"
                        }
                        _ => false,
                    },
                    _ => false,
                };
                writes
                    && c.arguments.args.iter().all(plain)
                    && c.arguments.keywords.iter().all(|k| plain(&k.value))
            }
            _ => false,
        },
        Stmt::Assign(a) => {
            let names = a.targets.iter().map(|t| match t {
                Expr::Name(n) => Some(n.id.as_str()),
                _ => None,
            });
            let Some(names) = names.collect::<Option<Vec<_>>>() else {
                return false;
            };
            set.extend(names);
            plain(&a.value)
        }
        Stmt::If(i) => {
            plain(&i.test)
                && idle(&i.body, set)
                && i.elif_else_clauses
                    .iter()
                    .all(|c| c.test.as_ref().is_none_or(plain) && idle(&c.body, set))
        }
        _ => false,
    })
}

/// Whether computing `e` changes nothing: it calls nothing but functions
/// that make text.
fn plain(e: &Expr) -> bool {
    struct V(bool);
    impl<'a> Visitor<'a> for V {
        fn visit_expr(&mut self, e: &'a Expr) {
            match e {
                Expr::Call(c) => {
                    self.0 &= match c.func.as_ref() {
                        Expr::Name(n) => {
                            matches!(n.id.as_str(), "str" | "repr" | "len" | "type" | "sorted")
                        }
                        Expr::Attribute(a) => matches!(a.attr.as_str(), "format" | "join"),
                        _ => false,
                    };
                }
                Expr::Named(_) | Expr::Await(_) | Expr::Yield(_) | Expr::YieldFrom(_) => {
                    self.0 = false;
                }
                _ => {}
            }
            walk_expr(self, e);
        }
    }
    let mut v = V(true);
    v.visit_expr(e);
    v.0
}
