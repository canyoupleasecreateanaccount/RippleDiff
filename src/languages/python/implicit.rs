//! Calls without a call expression: `a + b`, `rate.value`, `for x in rows`.
//!
//! The call graph has them with the source of the whole expression. What of
//! it goes to which parameter of the method, and what the method gives, is
//! decided here, for the flow of values (see `flow`) and for the search for
//! references to an object (see `alias`).

use crate::fast::HashSet;

use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{Expr, ExprContext, Operator, Stmt, UnaryOp};
use ruff_text_size::{Ranged, TextRange};

/// The start of the construct of such a call.
pub(super) const IMPLICIT: &str = "implicit:";

/// A part of the source of an implicit call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// `a` of `a + b`, `a.x`, `a[k]`, `-a`.
    Left,
    /// `b` of `a + b`, `k` of `a[k]`.
    Right,
    /// `v` of `a[k] = v`, `a.x = v`.
    Value,
    /// The value of the whole (`for x in a`, `if a`).
    Whole,
    /// An argument of a function outside the analyzed code that calls the
    /// method (`len(a)`).
    Argument(usize),
}

/// What an implicit call does.
#[derive(Clone, Copy, Debug)]
pub(super) struct Implicit<'c> {
    role: &'c str,
    name: &'c str,
    /// The object is on the left of the operator.
    left: bool,
    /// The name of the method.
    method: &'c str,
}

/// What an implicit call gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Gives {
    /// The value of its source.
    Value,
    /// The items a loop over its source goes through.
    Items,
    /// Each item a loop over its source goes through.
    Item,
    /// What `with a as b` binds.
    Entered,
    /// Nothing that holds an object of the analyzed code.
    Nothing,
}

impl<'c> Implicit<'c> {
    /// By the construct of a call and the symbol of the method.
    pub(super) fn of(construct: &'c str, symbol: &'c str) -> Option<Self> {
        let mut words = construct.strip_prefix(IMPLICIT)?.split(':');
        let role = words.next()?;
        let name = words.next().unwrap_or_default();
        let method = symbol.split('#').next().unwrap_or(symbol);
        Some(Self {
            role,
            name,
            left: words.next() == Some("t"),
            method: method.rsplit('.').next().unwrap_or(method),
        })
    }

    /// The positional parameters, of `count`, a part of the source goes to.
    pub(super) fn takes(&self, part: Part, count: usize) -> impl Iterator<Item = usize> + use<> {
        let second = (count > 1).then_some(1);
        let last = count.checked_sub(1).filter(|n| *n > 0);
        let store = self.name == "Store";
        let to = match (self.role, part) {
            // `a in b` calls a method of `b`.
            ("operator", Part::Left | Part::Right) => {
                let own = self.left != (self.name == "__contains__");
                [
                    if (part == Part::Left) == own {
                        Some(0)
                    } else {
                        second
                    },
                    None,
                ]
            }
            ("operator", Part::Argument(_)) => [Some(0), second],
            ("subscript", Part::Left) => [Some(0), None],
            ("subscript", Part::Right) => [second, None],
            ("subscript", Part::Value) => [last.filter(|n| *n > 1), None],
            // Both functions of a property that is read and set are targets
            // of each read and of each assignment.
            ("accessor" | "getattr" | "hook", Part::Left | Part::Argument(0))
                if match store {
                    true => count > 1,
                    false => count == 1 || self.method.starts_with("__"),
                } =>
            {
                [Some(0), None]
            }
            ("accessor" | "getattr" | "hook", Part::Value | Part::Argument(2)) if store => {
                [last, None]
            }
            ("convert" | "protocol" | "iterate", Part::Argument(_)) => [Some(0), None],
            ("operator" | "subscript" | "accessor" | "getattr" | "hook", _) => [None, None],
            (_, Part::Whole) => [Some(0), None],
            _ => [None, None],
        };
        to.into_iter().flatten().filter(move |n| *n < count)
    }

    /// Whether it is a call of a function the source gives to code outside
    /// the analyzed code (`sorted(rows, key=f)`, `list(map(f, rows))`).
    pub(super) fn is_handed(&self) -> bool {
        let steps = matches!(
            self.method,
            "__iter__" | "__next__" | "__aiter__" | "__anext__" | "__getitem__" | "__len__"
        );
        self.role == "key" || self.role == "iterate" && !steps
    }

    pub(super) fn gives(&self) -> Gives {
        match (self.role, self.method) {
            ("operator", "__contains__" | "__eq__" | "__ne__") => Gives::Nothing,
            ("operator", _) | ("subscript", "__getitem__") => Gives::Value,
            // Properties are followed by their names.
            ("getattr" | "hook", _) if self.name == "Load" => Gives::Value,
            ("iterate", "__next__" | "__anext__" | "__getitem__") => Gives::Item,
            ("iterate", _) => Gives::Items,
            ("enter", _) => Gives::Entered,
            _ => Gives::Nothing,
        }
    }
}

/// The parts of the sources at `sites` an expression is or directly has.
pub(super) fn parts_of<'e>(
    expr: &'e Expr,
    sites: &HashSet<TextRange>,
    found: &mut Vec<(TextRange, Part, &'e Expr)>,
) {
    match expr {
        // Each pair of `a < b < c`.
        Expr::Compare(c) => {
            for pair in c.operands.windows(2) {
                let at = TextRange::new(pair[0].range().start(), pair[1].range().end());
                if sites.contains(&at) {
                    found.push((at, Part::Left, &pair[0]));
                    found.push((at, Part::Right, &pair[1]));
                }
            }
        }
        Expr::FString(f) => {
            for part in f.value.elements().filter_map(|e| e.as_interpolation()) {
                if sites.contains(&part.range()) {
                    found.push((part.range(), Part::Whole, &part.expression));
                }
            }
        }
        _ => {}
    }
    let at = expr.range();
    if !sites.contains(&at) {
        return;
    }
    match expr {
        Expr::BinOp(b) => {
            found.push((at, Part::Left, &b.left));
            found.push((at, Part::Right, &b.right));
        }
        Expr::Attribute(a) => found.push((at, Part::Left, &a.value)),
        Expr::Subscript(s) => {
            found.push((at, Part::Left, &s.value));
            found.push((at, Part::Right, &s.slice));
        }
        Expr::UnaryOp(u) => found.push((at, Part::Left, &u.operand)),
        Expr::Call(c) => {
            let named = c.arguments.keywords.iter().map(|k| &k.value);
            for (i, a) in c.arguments.args.iter().chain(named).enumerate() {
                found.push((at, Part::Argument(i), a));
            }
        }
        _ => {}
    }
    // `"%s" % rate` makes a text of the right side.
    let whole = match expr {
        Expr::BinOp(b)
            if b.op == Operator::Mod
                && (b.left.is_string_literal_expr() || b.left.is_f_string_expr()) =>
        {
            &b.right
        }
        Expr::YieldFrom(y) => &y.value,
        Expr::UnaryOp(u) if u.op == UnaryOp::Not => &u.operand,
        _ => expr,
    };
    found.push((at, Part::Whole, whole));
}

/// Whether the expression is the target of an assignment.
pub(super) fn is_target(expr: &Expr) -> bool {
    match expr {
        Expr::Attribute(a) => a.ctx == ExprContext::Store,
        Expr::Subscript(s) => s.ctx == ExprContext::Store,
        _ => false,
    }
}

/// The parts of the sources at `sites` in some code, but for the code of the
/// functions and classes in it.
pub(super) fn parts_in<'e>(
    body: &'e [Stmt],
    sites: &HashSet<TextRange>,
) -> Vec<(TextRange, Part, &'e Expr)> {
    struct Found<'e, 's> {
        sites: &'s HashSet<TextRange>,
        parts: Vec<(TextRange, Part, &'e Expr)>,
    }
    impl<'e> Visitor<'e> for Found<'e, '_> {
        fn visit_stmt(&mut self, s: &'e Stmt) {
            match s {
                Stmt::FunctionDef(_) | Stmt::ClassDef(_) => return,
                Stmt::Assign(a) => {
                    for t in a.targets.iter().filter(|t| self.sites.contains(&t.range())) {
                        // `a, b = rows` goes through `rows`.
                        let part = match is_target(t) {
                            true => Part::Value,
                            false => Part::Whole,
                        };
                        self.parts.push((t.range(), part, &a.value));
                    }
                }
                Stmt::AugAssign(a) if self.sites.contains(&s.range()) => {
                    self.parts.push((s.range(), Part::Left, &a.target));
                    self.parts.push((s.range(), Part::Right, &a.value));
                }
                _ => {}
            }
            walk_stmt(self, s);
        }
        fn visit_expr(&mut self, e: &'e Expr) {
            parts_of(e, self.sites, &mut self.parts);
            walk_expr(self, e);
        }
    }
    let mut found = Found {
        sites,
        parts: Vec::new(),
    };
    found.visit_body(body);
    found.parts
}

/// Whether a decorator makes an attribute of a method, by the end of its
/// name: `functools.cached_property`, `hybrid_property`, `reify`.
pub(super) fn makes_attribute(name: &str) -> bool {
    let last = name.rsplit('.').next().unwrap_or(name);
    last.to_ascii_lowercase().ends_with("property")
        || matches!(
            last,
            "reify"
                | "cache_readonly"
                | "computed_field"
                | "lazy_attribute"
                | "DynamicClassAttribute"
        )
}
