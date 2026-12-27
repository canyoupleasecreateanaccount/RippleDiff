//! AST field paths for stable node IDs (ADR 0003).
//!
//! A path names the fields from a root node (function, class or module) to
//! a node: `body[1].test`, `body[0].value.args[0]`. Common node types use
//! Ruff field names; anything else falls back to `child[i]` in source order,
//! which is still deterministic and free of line numbers.

use ruff_python_ast::visitor::source_order::{SourceOrderVisitor, TraversalSignal};
use ruff_python_ast::{AnyNodeRef, Expr, Stmt};
use ruff_text_size::{Ranged, TextRange};
use std::fmt::Write;

/// The field a child is in, and its place there when the field is a list.
type Step = (&'static str, Option<usize>);
type Children<'a, 'f> = &'f mut dyn FnMut(Step, AnyNodeRef<'a>);

fn list<'a, T>(name: &'static str, items: &'a [T], found: Children<'a, '_>)
where
    &'a T: Into<AnyNodeRef<'a>>,
{
    for (i, item) in items.iter().enumerate() {
        found((name, Some(i)), item.into());
    }
}

fn one<'a>(name: &'static str, node: &'a Expr, found: Children<'a, '_>) {
    found((name, None), node.into());
}

fn opt<'a>(name: &'static str, node: Option<&'a Expr>, found: Children<'a, '_>) {
    if let Some(n) = node {
        one(name, n, found);
    }
}

struct Kids<'a>(Vec<AnyNodeRef<'a>>);

impl<'a> SourceOrderVisitor<'a> for Kids<'a> {
    fn enter_node(&mut self, node: AnyNodeRef<'a>) -> TraversalSignal {
        self.0.push(node);
        TraversalSignal::Skip
    }
}

/// Gives `found` the direct children of `node`, each with its path segment.
fn children<'a>(node: AnyNodeRef<'a>, found: Children<'a, '_>) {
    match node {
        AnyNodeRef::ModModule(m) => list("body", &m.body, found),
        AnyNodeRef::StmtFunctionDef(f) => {
            for (i, d) in f.decorator_list.iter().enumerate() {
                found(("decorator_list", Some(i)), (&d.expression).into());
            }
            found(("parameters", None), f.parameters.as_ref().into());
            opt("returns", f.returns.as_deref(), found);
            list("body", &f.body, found);
        }
        AnyNodeRef::StmtClassDef(c) => {
            for (i, d) in c.decorator_list.iter().enumerate() {
                found(("decorator_list", Some(i)), (&d.expression).into());
            }
            if let Some(args) = &c.arguments {
                list("bases", &args.args, found);
                for (i, k) in args.keywords.iter().enumerate() {
                    found(("keywords", Some(i)), (&k.value).into());
                }
            }
            list("body", &c.body, found);
        }
        AnyNodeRef::StmtReturn(s) => opt("value", s.value.as_deref(), found),
        AnyNodeRef::StmtExpr(s) => one("value", &s.value, found),
        AnyNodeRef::StmtAssign(s) => {
            list("targets", &s.targets, found);
            one("value", &s.value, found);
        }
        AnyNodeRef::StmtAugAssign(s) => {
            one("target", &s.target, found);
            one("value", &s.value, found);
        }
        AnyNodeRef::StmtAnnAssign(s) => {
            one("target", &s.target, found);
            one("annotation", &s.annotation, found);
            opt("value", s.value.as_deref(), found);
        }
        AnyNodeRef::StmtIf(s) => {
            one("test", &s.test, found);
            list("body", &s.body, found);
            list("elif_else_clauses", &s.elif_else_clauses, found);
        }
        AnyNodeRef::ElifElseClause(c) => {
            opt("test", c.test.as_ref(), found);
            list("body", &c.body, found);
        }
        AnyNodeRef::StmtFor(s) => {
            one("target", &s.target, found);
            one("iter", &s.iter, found);
            list("body", &s.body, found);
            list("orelse", &s.orelse, found);
        }
        AnyNodeRef::StmtWhile(s) => {
            one("test", &s.test, found);
            list("body", &s.body, found);
            list("orelse", &s.orelse, found);
        }
        AnyNodeRef::StmtWith(s) => {
            list("items", &s.items, found);
            list("body", &s.body, found);
        }
        AnyNodeRef::WithItem(w) => {
            one("context_expr", &w.context_expr, found);
            opt("optional_vars", w.optional_vars.as_deref(), found);
        }
        AnyNodeRef::StmtTry(s) => {
            list("body", &s.body, found);
            list("handlers", &s.handlers, found);
            list("orelse", &s.orelse, found);
            list("finalbody", &s.finalbody, found);
        }
        AnyNodeRef::ExceptHandlerExceptHandler(h) => {
            opt("type", h.type_.as_deref(), found);
            list("body", &h.body, found);
        }
        AnyNodeRef::StmtRaise(s) => {
            opt("exc", s.exc.as_deref(), found);
            opt("cause", s.cause.as_deref(), found);
        }
        AnyNodeRef::StmtAssert(s) => {
            one("test", &s.test, found);
            opt("msg", s.msg.as_deref(), found);
        }
        AnyNodeRef::ExprCall(c) => {
            one("func", &c.func, found);
            list("args", &c.arguments.args, found);
            for (i, k) in c.arguments.keywords.iter().enumerate() {
                found(("keywords", Some(i)), (&k.value).into());
            }
        }
        AnyNodeRef::ExprBinOp(b) => {
            one("left", &b.left, found);
            one("right", &b.right, found);
        }
        AnyNodeRef::ExprUnaryOp(u) => one("operand", &u.operand, found),
        AnyNodeRef::ExprBoolOp(b) => list("values", &b.values, found),
        AnyNodeRef::ExprCompare(c) => list("operands", &c.operands, found),
        AnyNodeRef::ExprAttribute(a) => one("value", &a.value, found),
        AnyNodeRef::ExprSubscript(s) => {
            one("value", &s.value, found);
            one("slice", &s.slice, found);
        }
        AnyNodeRef::ExprIf(i) => {
            one("test", &i.test, found);
            one("body", &i.body, found);
            one("orelse", &i.orelse, found);
        }
        AnyNodeRef::ExprNamed(n) => {
            one("target", &n.target, found);
            one("value", &n.value, found);
        }
        AnyNodeRef::ExprAwait(a) => one("value", &a.value, found),
        AnyNodeRef::ExprStarred(s) => one("value", &s.value, found),
        AnyNodeRef::ExprTuple(t) => list("elts", &t.elts, found),
        AnyNodeRef::ExprList(l) => list("elts", &l.elts, found),
        AnyNodeRef::ExprSet(s) => list("elts", &s.elts, found),
        other => {
            let mut kids = Kids(Vec::new());
            other.visit_source_order(&mut kids);
            for (i, k) in kids.0.into_iter().enumerate() {
                found(("child", Some(i)), k);
            }
        }
    }
}

/// Path from `root` to the first node (pre-order) whose range is `target`
/// and that satisfies `want`. `None` if no such node exists.
pub fn find_path(
    root: AnyNodeRef<'_>,
    target: TextRange,
    want: &dyn Fn(AnyNodeRef<'_>) -> bool,
) -> Option<String> {
    let mut steps = Vec::new();
    if !find(root, target, want, &mut steps) {
        return None;
    }
    let mut path = String::new();
    for (name, at) in steps {
        if !path.is_empty() {
            path.push('.');
        }
        path.push_str(name);
        if let Some(i) = at {
            let _ = write!(path, "[{i}]");
        }
    }
    Some(path)
}

fn find(
    node: AnyNodeRef<'_>,
    target: TextRange,
    want: &dyn Fn(AnyNodeRef<'_>) -> bool,
    steps: &mut Vec<Step>,
) -> bool {
    let mut done = false;
    children(node, &mut |step, child| {
        let range = child.range();
        if done || !range.contains_range(target) {
            return;
        }
        steps.push(step);
        done = range == target && want(child) || find(child, target, want, steps);
        if !done {
            steps.pop();
        }
    });
    done
}

/// Root node for statements: wraps a `Stmt` as `AnyNodeRef`.
pub fn stmt_ref(stmt: &Stmt) -> AnyNodeRef<'_> {
    stmt.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruff_python_ast::Stmt;

    fn path_of(src: &str, needle: &str, want_call: bool) -> Option<String> {
        let module = ruff_python_parser::parse_module(src)
            .expect("parse")
            .into_syntax();
        let Stmt::FunctionDef(f) = &module.body[0] else {
            panic!("expected def")
        };
        let start = src.find(needle).expect("needle") as u32;
        let range = TextRange::new(start.into(), (start + needle.len() as u32).into());
        find_path(AnyNodeRef::from(f), range, &|n| {
            !want_call || matches!(n, AnyNodeRef::ExprCall(_))
        })
    }

    #[test]
    fn paths_use_field_names() {
        let src = "def create_order(price, discount):\n    total = calculate_total(price, discount)\n    if total > 75:\n        shipping = 0\n    else:\n        shipping = 10\n    return total + shipping\n";
        assert_eq!(
            path_of(src, "calculate_total(price, discount)", true).as_deref(),
            Some("body[0].value")
        );
        assert_eq!(
            path_of(src, "total > 75", false).as_deref(),
            Some("body[1].test")
        );
        assert_eq!(
            path_of(src, "10", false).as_deref(),
            Some("body[1].elif_else_clauses[0].body[0].value")
        );
    }

    #[test]
    fn expression_statement_call_resolves_to_the_call() {
        let src = "def audit(p, d):\n    calculate_discount(p, d)\n    return 'logged'\n";
        assert_eq!(
            path_of(src, "calculate_discount(p, d)", true).as_deref(),
            Some("body[0].value")
        );
        assert_eq!(
            path_of(src, "calculate_discount(p, d)", false).as_deref(),
            Some("body[0]")
        );
    }
}
