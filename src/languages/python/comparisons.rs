//! Comparisons whose result the code uses as an object.
//!
//! `mask = scores > 0.5` of an array is no bool but an array: the code goes
//! on with `mask.sum()`, `mask[0]` or `(scores > 0.5).any()`. For a value
//! from outside the analyzed code only this use tells: asking whether the
//! comparison holds and going on with True would fail on `True.sum()`.

use std::collections::{BTreeMap, BTreeSet};

use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{Expr, Operator, Stmt, UnaryOp};

use crate::fast::HashSet;

/// Attributes a bool has: reading one says nothing.
const OF_BOOL: [&str; 9] = [
    "as_integer_ratio",
    "bit_count",
    "bit_length",
    "conjugate",
    "denominator",
    "imag",
    "numerator",
    "real",
    "to_bytes",
];

/// One function, or the statements of a module or class outside them.
#[derive(Default)]
struct Scope<'a> {
    found: HashSet<usize>,
    /// The comparisons a name is given.
    given: BTreeMap<&'a str, Vec<usize>>,
    /// Names used as an object.
    objects: BTreeSet<&'a str>,
}

/// The comparisons `e` is made of: itself, or those under `&`, `|`, `~`.
fn parts(e: &Expr, out: &mut Vec<usize>) {
    match e {
        Expr::Compare(_) => out.push(address(e)),
        Expr::UnaryOp(u) if matches!(u.op, UnaryOp::Invert) => parts(&u.operand, out),
        Expr::BinOp(b) if matches!(b.op, Operator::BitAnd | Operator::BitOr | Operator::BitXor) => {
            parts(&b.left, out);
            parts(&b.right, out);
        }
        _ => {}
    }
}

fn address(e: &Expr) -> usize {
    std::ptr::from_ref(e) as usize
}

impl<'a> Scope<'a> {
    fn object(&mut self, e: &'a Expr) {
        match e {
            Expr::Name(n) => {
                self.objects.insert(n.id.as_str());
            }
            e => {
                let mut at = Vec::new();
                parts(e, &mut at);
                self.found.extend(at);
            }
        }
    }

    fn close(mut self) -> HashSet<usize> {
        for name in &self.objects {
            self.found
                .extend(self.given.remove(name).unwrap_or_default());
        }
        self.found
    }
}

impl<'a> Visitor<'a> for Scope<'a> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        let given = match stmt {
            // Names of its own.
            Stmt::FunctionDef(d) => {
                let mut inner = Scope::default();
                inner.visit_body(&d.body);
                self.found.extend(inner.close());
                return;
            }
            Stmt::Assign(a) => match &a.targets[..] {
                [Expr::Name(n)] => Some((n, a.value.as_ref())),
                _ => None,
            },
            Stmt::AugAssign(a) => match a.target.as_ref() {
                Expr::Name(n) => Some((n, a.value.as_ref())),
                _ => None,
            },
            Stmt::AnnAssign(a) => match (a.target.as_ref(), &a.value) {
                (Expr::Name(n), Some(v)) => Some((n, v.as_ref())),
                _ => None,
            },
            _ => None,
        };
        if let Some((name, value)) = given {
            parts(value, self.given.entry(name.id.as_str()).or_default());
        }
        walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, e: &'a Expr) {
        match e {
            Expr::Attribute(a) if !OF_BOOL.contains(&a.attr.id.as_str()) => self.object(&a.value),
            Expr::Subscript(s) => self.object(&s.value),
            _ => {}
        }
        walk_expr(self, e);
    }
}

/// The comparisons in `body`, by their address, whose result the code uses
/// as an object.
pub(super) fn used_as_objects(body: &[Stmt]) -> HashSet<usize> {
    let mut module = Scope::default();
    module.visit_body(body);
    module.close()
}
