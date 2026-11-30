//! AST field paths for stable node IDs (ADR 0003).
//!
//! A path names the fields from a root node (function, class or module) to
//! a node: `body[1].test`, `body[0].value.args[0]`. Common node types use
//! Ruff field names; anything else falls back to `child[i]` in source order,
//! which is still deterministic and free of line numbers.

use ruff_python_ast::visitor::source_order::{SourceOrderVisitor, TraversalSignal};
use ruff_python_ast::{AnyNodeRef, Expr, Stmt};
use ruff_text_size::{Ranged, TextRange};

fn list<'a, T>(name: &str, items: &'a [T], out: &mut Vec<(String, AnyNodeRef<'a>)>)
where
    &'a T: Into<AnyNodeRef<'a>>,
{
    for (i, item) in items.iter().enumerate() {
        out.push((format!("{name}[{i}]"), item.into()));
    }
}

fn one<'a>(name: &str, node: &'a Expr, out: &mut Vec<(String, AnyNodeRef<'a>)>) {
    out.push((name.to_owned(), node.into()));
}

fn opt<'a>(name: &str, node: Option<&'a Expr>, out: &mut Vec<(String, AnyNodeRef<'a>)>) {
    if let Some(n) = node {
        one(name, n, out);
    }
}

struct Kids<'a>(Vec<AnyNodeRef<'a>>);

impl<'a> SourceOrderVisitor<'a> for Kids<'a> {
    fn enter_node(&mut self, node: AnyNodeRef<'a>) -> TraversalSignal {
        self.0.push(node);
        TraversalSignal::Skip
    }
}

/// Direct children of `node`, each with its path segment.
pub fn children<'a>(node: AnyNodeRef<'a>) -> Vec<(String, AnyNodeRef<'a>)> {
    let mut out = Vec::new();
    match node {
        AnyNodeRef::ModModule(m) => list("body", &m.body, &mut out),
        AnyNodeRef::StmtFunctionDef(f) => {
            for (i, d) in f.decorator_list.iter().enumerate() {
                out.push((format!("decorator_list[{i}]"), (&d.expression).into()));
            }
            out.push(("parameters".to_owned(), f.parameters.as_ref().into()));
            opt("returns", f.returns.as_deref(), &mut out);
            list("body", &f.body, &mut out);
        }
        AnyNodeRef::StmtClassDef(c) => {
            for (i, d) in c.decorator_list.iter().enumerate() {
                out.push((format!("decorator_list[{i}]"), (&d.expression).into()));
            }
            if let Some(args) = &c.arguments {
                list("bases", &args.args, &mut out);
                for (i, k) in args.keywords.iter().enumerate() {
                    out.push((format!("keywords[{i}]"), (&k.value).into()));
                }
            }
            list("body", &c.body, &mut out);
        }
        AnyNodeRef::StmtReturn(s) => opt("value", s.value.as_deref(), &mut out),
        AnyNodeRef::StmtExpr(s) => one("value", &s.value, &mut out),
        AnyNodeRef::StmtAssign(s) => {
            list("targets", &s.targets, &mut out);
            one("value", &s.value, &mut out);
        }
        AnyNodeRef::StmtAugAssign(s) => {
            one("target", &s.target, &mut out);
            one("value", &s.value, &mut out);
        }
        AnyNodeRef::StmtAnnAssign(s) => {
            one("target", &s.target, &mut out);
            one("annotation", &s.annotation, &mut out);
            opt("value", s.value.as_deref(), &mut out);
        }
        AnyNodeRef::StmtIf(s) => {
            one("test", &s.test, &mut out);
            list("body", &s.body, &mut out);
            list("elif_else_clauses", &s.elif_else_clauses, &mut out);
        }
        AnyNodeRef::ElifElseClause(c) => {
            opt("test", c.test.as_ref(), &mut out);
            list("body", &c.body, &mut out);
        }
        AnyNodeRef::StmtFor(s) => {
            one("target", &s.target, &mut out);
            one("iter", &s.iter, &mut out);
            list("body", &s.body, &mut out);
            list("orelse", &s.orelse, &mut out);
        }
        AnyNodeRef::StmtWhile(s) => {
            one("test", &s.test, &mut out);
            list("body", &s.body, &mut out);
            list("orelse", &s.orelse, &mut out);
        }
        AnyNodeRef::StmtWith(s) => {
            list("items", &s.items, &mut out);
            list("body", &s.body, &mut out);
        }
        AnyNodeRef::WithItem(w) => {
            one("context_expr", &w.context_expr, &mut out);
            opt("optional_vars", w.optional_vars.as_deref(), &mut out);
        }
        AnyNodeRef::StmtTry(s) => {
            list("body", &s.body, &mut out);
            list("handlers", &s.handlers, &mut out);
            list("orelse", &s.orelse, &mut out);
            list("finalbody", &s.finalbody, &mut out);
        }
        AnyNodeRef::ExceptHandlerExceptHandler(h) => {
            opt("type", h.type_.as_deref(), &mut out);
            list("body", &h.body, &mut out);
        }
        AnyNodeRef::StmtRaise(s) => {
            opt("exc", s.exc.as_deref(), &mut out);
            opt("cause", s.cause.as_deref(), &mut out);
        }
        AnyNodeRef::StmtAssert(s) => {
            one("test", &s.test, &mut out);
            opt("msg", s.msg.as_deref(), &mut out);
        }
        AnyNodeRef::ExprCall(c) => {
            one("func", &c.func, &mut out);
            list("args", &c.arguments.args, &mut out);
            for (i, k) in c.arguments.keywords.iter().enumerate() {
                out.push((format!("keywords[{i}]"), (&k.value).into()));
            }
        }
        AnyNodeRef::ExprBinOp(b) => {
            one("left", &b.left, &mut out);
            one("right", &b.right, &mut out);
        }
        AnyNodeRef::ExprUnaryOp(u) => one("operand", &u.operand, &mut out),
        AnyNodeRef::ExprBoolOp(b) => list("values", &b.values, &mut out),
        AnyNodeRef::ExprCompare(c) => list("operands", &c.operands, &mut out),
        AnyNodeRef::ExprAttribute(a) => one("value", &a.value, &mut out),
        AnyNodeRef::ExprSubscript(s) => {
            one("value", &s.value, &mut out);
            one("slice", &s.slice, &mut out);
        }
        AnyNodeRef::ExprIf(i) => {
            one("test", &i.test, &mut out);
            one("body", &i.body, &mut out);
            one("orelse", &i.orelse, &mut out);
        }
        AnyNodeRef::ExprNamed(n) => {
            one("target", &n.target, &mut out);
            one("value", &n.value, &mut out);
        }
        AnyNodeRef::ExprAwait(a) => one("value", &a.value, &mut out),
        AnyNodeRef::ExprStarred(s) => one("value", &s.value, &mut out),
        AnyNodeRef::ExprTuple(t) => list("elts", &t.elts, &mut out),
        AnyNodeRef::ExprList(l) => list("elts", &l.elts, &mut out),
        AnyNodeRef::ExprSet(s) => list("elts", &s.elts, &mut out),
        other => {
            let mut kids = Kids(Vec::new());
            other.visit_source_order(&mut kids);
            for (i, k) in kids.0.into_iter().enumerate() {
                out.push((format!("child[{i}]"), k));
            }
        }
    }
    out
}

/// Path from `root` to the first node (pre-order) whose range is `target`
/// and that satisfies `want`. `None` if no such node exists.
pub fn find_path(
    root: AnyNodeRef<'_>,
    target: TextRange,
    want: &dyn Fn(AnyNodeRef<'_>) -> bool,
) -> Option<String> {
    for (name, child) in children(root) {
        let range = child.range();
        if range == target && want(child) {
            return Some(name);
        }
        if range.contains_range(target)
            && let Some(rest) = find_path(child, target, want)
        {
            return Some(format!("{name}.{rest}"));
        }
    }
    None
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
