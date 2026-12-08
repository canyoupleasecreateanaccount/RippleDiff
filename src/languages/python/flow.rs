//! Intraprocedural value and control flow for one function (SDD §7.3).
//!
//! Structured reaching definitions over the Ruff AST, without a separate
//! CFG: branch states are joined after `if/elif/else`, an early `return` or
//! `raise` guards the rest of its block, loops iterate to a fixpoint with
//! `break`/`continue` states, `try` is approximated. Nodes get line-free ids
//! (ADR 0003); edges are DEF_USE (value) and CONTROL_DEP (innermost guard).
//!
//! Anything the model does not cover (attribute or subscript writes and
//! writes to `global` or `nonlocal` names, comprehensions, lambdas, ...) is
//! recorded in `incomplete`, so callers can say UNKNOWN instead of "no flow".
//! A `match` is modeled like `if/elif`: each case pattern is a condition on
//! the subject, and the names it captures take the subject's value.

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};

use ruff_python_ast::comparable::{ComparableExpr, ComparablePattern, ComparableStmt};
use ruff_python_ast::visitor::{Visitor, walk_expr};
use ruff_python_ast::{AnyNodeRef, Expr, ExprContext, Pattern, Stmt, StmtFunctionDef};
use ruff_text_size::{Ranged, TextRange};

use super::ParsedModule;
use super::paths::find_path;
use crate::model::Span;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FlowKind {
    Parameter,
    Expression,
    Condition,
    Return,
    Callsite,
}

#[derive(Clone, Debug)]
pub struct FlowNode {
    pub id: String,
    pub kind: FlowKind,
    pub label: String,
    pub expression: String,
    pub span: Span,
    pub path: String,
    /// Hash of the node's syntax without positions, for alignment.
    pub key: u64,
    /// Call nodes only: the callee is reached through `receiver.method(...)`.
    pub receiver: bool,
    /// Call nodes only: source span of each argument slot, so values
    /// produced by implicit calls inside an argument bind to that slot.
    pub args: Vec<(String, Span)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FlowEdgeKind {
    DefUse,
    ControlDep,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FlowEdge {
    pub from: String,
    pub to: String,
    pub kind: FlowEdgeKind,
    /// For edges into a call node: which argument (`args[0]`, `kw:name`,
    /// `receiver`, `func`, `args[*]`, `kw:*`).
    pub slot: Option<String>,
}

#[derive(Debug, Default)]
pub struct FunctionFlow {
    pub nodes: BTreeMap<String, FlowNode>,
    pub edges: BTreeSet<FlowEdge>,
    /// Parameters in binding order: positional-only, positional, *args,
    /// keyword-only, **kwargs. (name, node id, kind)
    pub params: Vec<(String, String, ParamKind)>,
    pub incomplete: BTreeSet<String>,
    pub approximations: BTreeSet<String>,
    /// Value nodes written to an attribute or item: a value that reaches
    /// one goes on in state the flow does not follow.
    pub escapes: BTreeSet<String>,
}

/// Reason for a write into an attribute or item; where it matters is told
/// by `FunctionFlow::escapes`.
pub const ATTRIBUTE_WRITE: &str = "attribute or subscript write (possible effect, not tracked)";
/// Reason for a write to a name declared `global` or `nonlocal`: like an
/// attribute write, the written nodes are in `FunctionFlow::escapes`.
pub const GLOBAL_WRITE: &str = "write to a global or nonlocal name (possible effect, not tracked)";
/// Reason for `del obj.attr` or `del items[key]`: it removes a value, so it
/// does not hide where values go.
pub const DELETE: &str = "del of attribute or subscript (possible effect)";
/// Reason for a comprehension or lambda: its flow is approximated by
/// joining its parts, so it can only add flow, never hide it.
pub const APPROXIMATED: &str = "comprehension or lambda (own scope) approximated";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParamKind {
    Positional,
    VarArgs,
    KeywordOnly,
    VarKwargs,
}

type State = BTreeMap<String, BTreeSet<String>>;

fn join(a: &State, b: &State) -> State {
    let mut out = a.clone();
    for (k, v) in b {
        out.entry(k.clone()).or_default().extend(v.iter().cloned());
    }
    out
}

fn hash_of(h: impl Hash) -> u64 {
    let mut s = DefaultHasher::new();
    h.hash(&mut s);
    s.finish()
}

/// Direct child expressions of any expression (f-string interpolations included).
struct ChildExprs<'a>(Vec<&'a Expr>);

impl<'a> Visitor<'a> for ChildExprs<'a> {
    fn visit_expr(&mut self, expr: &'a Expr) {
        self.0.push(expr);
    }
}

fn child_exprs(expr: &Expr) -> Vec<&Expr> {
    let mut c = ChildExprs(Vec::new());
    walk_expr(&mut c, expr);
    c.0
}

/// Assignment expressions in evaluation order (inner ones first), not
/// those in a lambda, which bind in the lambda's own scope.
struct NamedExprs<'a>(Vec<&'a ruff_python_ast::ExprNamed>);

impl<'a> Visitor<'a> for NamedExprs<'a> {
    fn visit_expr(&mut self, expr: &'a Expr) {
        if matches!(expr, Expr::Lambda(_)) {
            return;
        }
        walk_expr(self, expr);
        if let Expr::Named(n) = expr {
            self.0.push(n);
        }
    }
}

/// The expressions a statement evaluates before anything else, where an
/// assignment expression binds for the rest of the statement and after
/// (the tests of `elif` branches run later, only when reached).
fn own_exprs(stmt: &Stmt) -> Vec<&Expr> {
    match stmt {
        Stmt::Expr(e) => vec![&e.value],
        Stmt::Assign(a) => vec![&a.value],
        Stmt::AnnAssign(a) => a.value.iter().map(|v| v.as_ref()).collect(),
        Stmt::AugAssign(a) => vec![&a.value],
        Stmt::Return(r) => r.value.iter().map(|v| v.as_ref()).collect(),
        Stmt::If(i) => vec![&i.test],
        Stmt::While(w) => vec![&w.test],
        Stmt::For(f) => vec![&f.iter],
        Stmt::With(w) => w.items.iter().map(|i| &i.context_expr).collect(),
        Stmt::Match(m) => vec![&m.subject],
        Stmt::Assert(a) => std::iter::once(a.test.as_ref())
            .chain(a.msg.as_deref())
            .collect(),
        _ => Vec::new(),
    }
}

/// What a `case` pattern reads (value patterns, class names, mapping keys)
/// and the names it captures.
#[derive(Default)]
struct PatternParts<'a> {
    exprs: Vec<&'a Expr>,
    names: Vec<&'a str>,
}

impl<'a> PatternParts<'a> {
    fn visit(&mut self, pattern: &'a Pattern) {
        match pattern {
            Pattern::MatchValue(v) => self.exprs.push(&v.value),
            Pattern::MatchSingleton(_) => {}
            Pattern::MatchSequence(s) => s.patterns.iter().for_each(|p| self.visit(p)),
            Pattern::MatchMapping(m) => {
                self.exprs.extend(m.keys.iter());
                m.patterns.iter().for_each(|p| self.visit(p));
                if let Some(rest) = &m.rest {
                    self.names.push(rest.id.as_str());
                }
            }
            Pattern::MatchClass(c) => {
                self.exprs.push(&c.cls);
                c.arguments.patterns.iter().for_each(|p| self.visit(p));
                c.arguments
                    .keywords
                    .iter()
                    .for_each(|k| self.visit(&k.pattern));
            }
            Pattern::MatchStar(s) => {
                if let Some(n) = &s.name {
                    self.names.push(n.id.as_str());
                }
            }
            Pattern::MatchAs(a) => {
                if let Some(p) = &a.pattern {
                    self.visit(p);
                }
                if let Some(n) = &a.name {
                    self.names.push(n.id.as_str());
                }
            }
            Pattern::MatchOr(o) => o.patterns.iter().for_each(|p| self.visit(p)),
        }
    }
}

/// A pattern every subject matches (`case _`, `case x`).
fn irrefutable(pattern: &Pattern) -> bool {
    match pattern {
        Pattern::MatchAs(a) => a.pattern.as_deref().is_none_or(irrefutable),
        Pattern::MatchOr(o) => o.patterns.iter().any(irrefutable),
        _ => false,
    }
}

/// Names a function body declares `global` or `nonlocal` (not those of
/// nested functions or classes, which have their own scope).
fn outer_names(body: &[Stmt]) -> BTreeSet<String> {
    struct Declared(BTreeSet<String>);
    impl<'a> ruff_python_ast::statement_visitor::StatementVisitor<'a> for Declared {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            match stmt {
                Stmt::Global(g) => self.0.extend(g.names.iter().map(|n| n.id.to_string())),
                Stmt::Nonlocal(n) => self.0.extend(n.names.iter().map(|n| n.id.to_string())),
                Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {}
                _ => ruff_python_ast::statement_visitor::walk_stmt(self, stmt),
            }
        }
    }
    let mut d = Declared(BTreeSet::new());
    ruff_python_ast::statement_visitor::StatementVisitor::visit_body(&mut d, body);
    d.0
}

struct Builder<'a> {
    symbol: &'a str,
    prefix: &'a str,
    module: &'a ParsedModule,
    root: AnyNodeRef<'a>,
    flow: FunctionFlow,
    guards: Vec<String>,
    /// Assignment expressions (`(m := f(x))`) bound before their
    /// statement's own expressions are read, with their value nodes.
    walrus: std::collections::HashMap<TextRange, String>,
    /// Names the function declares `global` or `nonlocal`: a write to one
    /// leaves the function.
    outer: BTreeSet<String>,
}

/// Outcome of a block: the state at its normal end (`None` if every path
/// returns or raises), plus states leaving through `break` / `continue`.
#[derive(Default)]
struct Out {
    state: Option<State>,
    breaks: Vec<State>,
    continues: Vec<State>,
}

const SNIPPET: usize = 160;

impl<'a> Builder<'a> {
    fn path(&self, range: TextRange, want: &dyn Fn(AnyNodeRef<'_>) -> bool) -> String {
        find_path(self.root, range, want).unwrap_or_else(|| "?".into())
    }

    fn snippet(&self, range: TextRange) -> String {
        let text: String = self.module.text[range]
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if text.chars().count() > SNIPPET {
            format!("{}…", text.chars().take(SNIPPET).collect::<String>())
        } else {
            text
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn node(
        &mut self,
        kind: FlowKind,
        tag: &str,
        path: String,
        range: TextRange,
        label: String,
        key: u64,
        receiver: bool,
    ) -> String {
        let id = format!("{}:{tag}:{}@{path}", self.prefix, self.symbol);
        if !self.flow.nodes.contains_key(&id) {
            let node = FlowNode {
                id: id.clone(),
                kind,
                label,
                expression: self.snippet(range),
                span: self.module.span(range),
                path,
                key,
                receiver,
                args: Vec::new(),
            };
            self.flow.nodes.insert(id.clone(), node);
        }
        if let Some(g) = self.guards.last().cloned()
            && g != id
        {
            self.flow.edges.insert(FlowEdge {
                from: g,
                to: id.clone(),
                kind: FlowEdgeKind::ControlDep,
                slot: None,
            });
        }
        id
    }

    fn expr_node(&mut self, expr: &Expr, label: String) -> String {
        let path = self.path(expr.range(), &|_| true);
        self.node(
            FlowKind::Expression,
            "expr",
            path,
            expr.range(),
            label,
            hash_of(ComparableExpr::from(expr)),
            false,
        )
    }

    fn cond_node(&mut self, test: &Expr) -> String {
        let path = self.path(test.range(), &|_| true);
        self.node(
            FlowKind::Condition,
            "cond",
            path,
            test.range(),
            "if".into(),
            hash_of(ComparableExpr::from(test)),
            false,
        )
    }

    fn def_use(&mut self, from: &str, to: &str, slot: Option<String>) {
        self.flow.edges.insert(FlowEdge {
            from: from.to_owned(),
            to: to.to_owned(),
            kind: FlowEdgeKind::DefUse,
            slot,
        });
    }

    /// Connect every value `expr` reads to `consumer` (if any), creating
    /// call nodes for calls inside it.
    fn uses(&mut self, expr: &Expr, consumer: Option<&str>, slot: Option<String>, state: &State) {
        match expr {
            Expr::Name(n) => {
                if n.ctx == ExprContext::Load
                    && let (Some(c), Some(defs)) = (consumer, state.get(n.id.as_str()))
                {
                    for d in defs.clone() {
                        self.def_use(&d, c, slot.clone());
                    }
                }
            }
            Expr::Call(call) => {
                let path = self.path(expr.range(), &|n| matches!(n, AnyNodeRef::ExprCall(_)));
                let receiver = matches!(call.func.as_ref(), Expr::Attribute(_));
                let label = self.snippet(call.func.range());
                let id = self.node(
                    FlowKind::Callsite,
                    "call",
                    path,
                    expr.range(),
                    label,
                    hash_of(ComparableExpr::from(expr)),
                    receiver,
                );
                let mut arg_spans = Vec::new();
                match call.func.as_ref() {
                    Expr::Attribute(a) => {
                        arg_spans.push(("receiver".to_owned(), self.module.span(a.value.range())))
                    }
                    f => arg_spans.push(("func".to_owned(), self.module.span(f.range()))),
                }
                for (i, a) in call.arguments.args.iter().enumerate() {
                    let slot = if matches!(a, Expr::Starred(_)) {
                        "args[*]".to_owned()
                    } else {
                        format!("args[{i}]")
                    };
                    arg_spans.push((slot, self.module.span(a.range())));
                }
                for k in call.arguments.keywords.iter() {
                    let slot = k
                        .arg
                        .as_ref()
                        .map_or("kw:*".to_owned(), |n| format!("kw:{}", n.id));
                    arg_spans.push((slot, self.module.span(k.value.range())));
                }
                if let Some(n) = self.flow.nodes.get_mut(&id) {
                    n.args = arg_spans;
                }
                match call.func.as_ref() {
                    Expr::Attribute(a) => {
                        self.uses(&a.value, Some(&id), Some("receiver".into()), state)
                    }
                    f => self.uses(f, Some(&id), Some("func".into()), state),
                }
                for (i, a) in call.arguments.args.iter().enumerate() {
                    match a {
                        Expr::Starred(s) => {
                            self.uses(&s.value, Some(&id), Some("args[*]".into()), state)
                        }
                        _ => self.uses(a, Some(&id), Some(format!("args[{i}]")), state),
                    }
                }
                for k in call.arguments.keywords.iter() {
                    let slot = k
                        .arg
                        .as_ref()
                        .map_or("kw:*".to_owned(), |n| format!("kw:{}", n.id));
                    self.uses(&k.value, Some(&id), Some(slot), state);
                }
                if let Some(c) = consumer {
                    self.def_use(&id, c, slot);
                }
            }
            Expr::Lambda(_)
            | Expr::ListComp(_)
            | Expr::SetComp(_)
            | Expr::DictComp(_)
            | Expr::Generator(_) => {
                self.flow.incomplete.insert(APPROXIMATED.into());
                for c in child_exprs(expr) {
                    self.uses(c, consumer, slot.clone(), state);
                }
            }
            // Bound with its statement (see `bind_walrus`): its value
            // node is what the expression gives.
            Expr::Named(_) if self.walrus.contains_key(&expr.range()) => {
                if let Some(c) = consumer {
                    let id = self.walrus[&expr.range()].clone();
                    self.def_use(&id, c, slot);
                }
            }
            Expr::Named(_) => {
                self.flow
                    .incomplete
                    .insert("assignment expression (:=) not tracked".into());
                for c in child_exprs(expr) {
                    self.uses(c, consumer, slot.clone(), state);
                }
            }
            _ => {
                for c in child_exprs(expr) {
                    self.uses(c, consumer, slot.clone(), state);
                }
            }
        }
    }

    /// Bind the assignment expressions of a statement's own expressions
    /// (`if (m := pattern.match(s)):`), in evaluation order, before the
    /// statement reads them.
    fn bind_walrus(&mut self, stmt: &Stmt, state: &mut State) {
        let mut found = NamedExprs(Vec::new());
        for e in own_exprs(stmt) {
            found.visit_expr(e);
        }
        for n in found.0 {
            let id = self.expr_node(&n.value, self.snippet(n.target.range()));
            self.uses(&n.value, Some(&id), None, state);
            self.bind(&n.target, &id, state);
            self.walrus.insert(n.range(), id);
        }
    }

    /// Bind the assignment expressions in one expression that is evaluated
    /// later than its statement's own expressions (an `elif` test, a case
    /// guard).
    fn bind_walrus_in(&mut self, expr: &Expr, state: &mut State) {
        let mut found = NamedExprs(Vec::new());
        found.visit_expr(expr);
        for n in found.0 {
            let id = self.expr_node(&n.value, self.snippet(n.target.range()));
            self.uses(&n.value, Some(&id), None, state);
            self.bind(&n.target, &id, state);
            self.walrus.insert(n.range(), id);
        }
    }

    /// A `case` pattern: a condition on the match subject.
    fn case_node(&mut self, pattern: &Pattern) -> String {
        let path = self.path(pattern.range(), &|_| true);
        self.node(
            FlowKind::Condition,
            "cond",
            path,
            pattern.range(),
            "case".into(),
            hash_of(ComparablePattern::from(pattern)),
            false,
        )
    }

    /// Bind assignment targets to the node that produced the value.
    fn bind(&mut self, target: &Expr, node: &str, state: &mut State) {
        match target {
            Expr::Name(n) => {
                if self.outer.contains(n.id.as_str()) {
                    self.flow.incomplete.insert(GLOBAL_WRITE.into());
                    self.flow.escapes.insert(node.to_owned());
                }
                state.insert(n.id.to_string(), BTreeSet::from([node.to_owned()]));
            }
            Expr::Tuple(t) => t.elts.iter().for_each(|e| self.bind(e, node, state)),
            Expr::List(l) => l.elts.iter().for_each(|e| self.bind(e, node, state)),
            Expr::Starred(s) => self.bind(&s.value, node, state),
            Expr::Attribute(_) | Expr::Subscript(_) => {
                self.flow.incomplete.insert(ATTRIBUTE_WRITE.into());
                self.flow.escapes.insert(node.to_owned());
                // The written object is read to perform the write.
                self.uses(target, None, None, state);
            }
            _ => {
                self.flow
                    .incomplete
                    .insert("unsupported assignment target".into());
            }
        }
    }

    fn block(&mut self, body: &[Stmt], state: State) -> Out {
        let mut out = Out::default();
        let mut state = Some(state);
        let guards_at_entry = self.guards.len();
        for stmt in body {
            let Some(current) = state.clone() else { break };
            let mut s = current;
            self.bind_walrus(stmt, &mut s);
            match stmt {
                Stmt::Assign(a) => {
                    let label = a
                        .targets
                        .iter()
                        .map(|t| self.snippet(t.range()))
                        .collect::<Vec<_>>()
                        .join(" = ");
                    let id = self.expr_node(&a.value, label);
                    self.uses(&a.value, Some(&id), None, &s);
                    for t in &a.targets {
                        self.bind(t, &id, &mut s);
                    }
                }
                Stmt::AnnAssign(a) => {
                    if let Some(v) = &a.value {
                        let id = self.expr_node(v, self.snippet(a.target.range()));
                        self.uses(v, Some(&id), None, &s);
                        self.bind(&a.target, &id, &mut s);
                    }
                }
                Stmt::AugAssign(a) => {
                    let path =
                        self.path(stmt.range(), &|n| matches!(n, AnyNodeRef::StmtAugAssign(_)));
                    let label = self.snippet(a.target.range());
                    let id = self.node(
                        FlowKind::Expression,
                        "expr",
                        path,
                        stmt.range(),
                        label,
                        hash_of(ComparableStmt::from(stmt)),
                        false,
                    );
                    self.uses(&a.value, Some(&id), None, &s);
                    self.uses(&a.target, Some(&id), None, &s);
                    self.bind(&a.target, &id, &mut s);
                }
                Stmt::Expr(e) => self.uses(&e.value, None, None, &s),
                Stmt::Return(r) => {
                    let path = self.path(stmt.range(), &|n| matches!(n, AnyNodeRef::StmtReturn(_)));
                    let id = self.node(
                        FlowKind::Return,
                        "ret",
                        path,
                        stmt.range(),
                        "return".into(),
                        hash_of(ComparableStmt::from(stmt)),
                        false,
                    );
                    if let Some(v) = &r.value {
                        self.uses(v, Some(&id), None, &s);
                    }
                    state = None;
                    continue;
                }
                Stmt::Raise(r) => {
                    for e in r.exc.iter().chain(r.cause.iter()) {
                        self.uses(e, None, None, &s);
                    }
                    state = None;
                    continue;
                }
                Stmt::If(i) => {
                    let mut tests: Vec<(Option<&Expr>, &[Stmt])> =
                        vec![(Some(i.test.as_ref()), i.body.as_slice())];
                    tests.extend(
                        i.elif_else_clauses
                            .iter()
                            .map(|c| (c.test.as_ref(), c.body.as_slice())),
                    );
                    let has_else = tests.last().is_some_and(|t| t.0.is_none());
                    let mut ends: Vec<State> = Vec::new();
                    let mut guards_pushed = 0;
                    let mut any_terminated = false;
                    for (i, (test, body)) in tests.into_iter().enumerate() {
                        if let Some(t) = test {
                            // An `elif` test runs only when reached: its
                            // assignment expressions bind there.
                            if i > 0 {
                                self.bind_walrus_in(t, &mut s);
                            }
                            let c = self.cond_node(t);
                            self.uses(t, Some(&c), None, &s);
                            self.guards.push(c);
                            guards_pushed += 1;
                        }
                        let o = self.block(body, s.clone());
                        out.breaks.extend(o.breaks);
                        out.continues.extend(o.continues);
                        match o.state {
                            Some(st) => ends.push(st),
                            None => any_terminated = true,
                        }
                    }
                    // Later elif tests are guarded by earlier ones: keep the innermost
                    // test as guard for what follows only if a branch left early.
                    let innermost = self.guards.last().cloned();
                    for _ in 0..guards_pushed {
                        self.guards.pop();
                    }
                    if !has_else {
                        ends.push(s.clone());
                    }
                    if ends.is_empty() {
                        state = None;
                        continue;
                    }
                    s = ends
                        .iter()
                        .skip(1)
                        .fold(ends[0].clone(), |acc, e| join(&acc, e));
                    if any_terminated && let Some(g) = innermost {
                        self.guards.push(g);
                    }
                }
                Stmt::While(w) => {
                    let c = self.cond_node(&w.test);
                    self.uses(&w.test, Some(&c), None, &s);
                    self.guards.push(c.clone());
                    let (head, breaks) = self.fixpoint(&w.body, &s, |b, st| {
                        b.uses(&w.test, Some(&c), None, st);
                    });
                    self.guards.pop();
                    let o = self.block(&w.orelse, head);
                    s = breaks
                        .iter()
                        .fold(o.state.unwrap_or_default(), |acc, e| join(&acc, e));
                }
                Stmt::For(f) => {
                    let label = self.snippet(f.target.range());
                    let it = self.expr_node(&f.iter, label);
                    self.uses(&f.iter, Some(&it), None, &s);
                    self.bind(&f.target, &it, &mut s);
                    self.guards.push(it.clone());
                    let (head, breaks) = self.fixpoint(&f.body, &s, |_, _| {});
                    self.guards.pop();
                    let o = self.block(&f.orelse, head);
                    s = breaks
                        .iter()
                        .fold(o.state.unwrap_or_default(), |acc, e| join(&acc, e));
                }
                Stmt::With(w) => {
                    for item in &w.items {
                        match &item.optional_vars {
                            Some(v) => {
                                let id =
                                    self.expr_node(&item.context_expr, self.snippet(v.range()));
                                self.uses(&item.context_expr, Some(&id), None, &s);
                                self.bind(v, &id, &mut s);
                            }
                            None => self.uses(&item.context_expr, None, None, &s),
                        }
                    }
                    let o = self.block(&w.body, s.clone());
                    out.breaks.extend(o.breaks);
                    out.continues.extend(o.continues);
                    match o.state {
                        Some(st) => s = st,
                        None => {
                            state = None;
                            continue;
                        }
                    }
                }
                Stmt::Try(t) => {
                    self.flow
                        .approximations
                        .insert("try/except: handlers start from the joined state".into());
                    let o = self.block(&t.body, s.clone());
                    let after_body = o.state.clone();
                    let mut entry = s.clone();
                    if let Some(b) = &after_body {
                        entry = join(&entry, b);
                    }
                    let mut ends = Vec::new();
                    if let Some(b) = after_body {
                        let e = self.block(&t.orelse, b);
                        ends.extend(e.state);
                    }
                    for h in &t.handlers {
                        let ruff_python_ast::ExceptHandler::ExceptHandler(h) = h;
                        let mut hs = entry.clone();
                        if let Some(name) = &h.name {
                            hs.remove(name.id.as_str());
                        }
                        let e = self.block(&h.body, hs);
                        ends.extend(e.state);
                    }
                    let joined = ends.iter().fold(None::<State>, |acc, e| {
                        Some(acc.map_or(e.clone(), |a| join(&a, e)))
                    });
                    if t.finalbody.is_empty() {
                        match joined {
                            Some(j) => s = j,
                            None => {
                                state = None;
                                continue;
                            }
                        }
                    } else {
                        let f = self.block(
                            &t.finalbody,
                            joined.clone().unwrap_or_else(|| entry.clone()),
                        );
                        match (joined, f.state) {
                            (Some(_), Some(fs)) => s = fs,
                            _ => {
                                state = None;
                                continue;
                            }
                        }
                    }
                }
                Stmt::Break(_) => {
                    out.breaks.push(s);
                    state = None;
                    continue;
                }
                Stmt::Continue(_) => {
                    out.continues.push(s);
                    state = None;
                    continue;
                }
                Stmt::Assert(a) => {
                    let c = self.cond_node(&a.test);
                    self.uses(&a.test, Some(&c), None, &s);
                    if let Some(m) = &a.msg {
                        self.uses(m, None, None, &s);
                    }
                }
                Stmt::Delete(d) => {
                    for t in &d.targets {
                        if let Expr::Name(n) = t {
                            s.remove(n.id.as_str());
                        } else {
                            self.flow.incomplete.insert(DELETE.into());
                        }
                    }
                }
                Stmt::FunctionDef(f) => {
                    for d in &f.decorator_list {
                        self.uses(&d.expression, None, None, &s);
                    }
                    s.remove(f.name.id.as_str());
                }
                Stmt::ClassDef(c) => {
                    s.remove(c.name.id.as_str());
                }
                Stmt::Import(i) => {
                    for a in &i.names {
                        let bound = a.asname.as_ref().unwrap_or(&a.name);
                        s.remove(bound.id.split('.').next().unwrap_or(""));
                    }
                }
                Stmt::ImportFrom(i) => {
                    for a in &i.names {
                        s.remove(a.asname.as_ref().unwrap_or(&a.name).id.as_str());
                    }
                }
                Stmt::Pass(_) => {}
                // Declared for the whole function (see `outer`).
                Stmt::Global(_) | Stmt::Nonlocal(_) => {}
                Stmt::Match(m) => {
                    let label = self.snippet(m.subject.range());
                    let subject = self.expr_node(&m.subject, label);
                    self.uses(&m.subject, Some(&subject), None, &s);
                    let mut ends: Vec<State> = Vec::new();
                    let mut guards_pushed = 0;
                    let mut any_terminated = false;
                    let mut exhaustive = false;
                    for case in &m.cases {
                        let c = self.case_node(&case.pattern);
                        self.def_use(&subject, &c, None);
                        let mut cs = s.clone();
                        let mut found = PatternParts::default();
                        found.visit(&case.pattern);
                        for e in found.exprs {
                            self.uses(e, Some(&c), None, &cs);
                        }
                        for name in found.names {
                            if self.outer.contains(name) {
                                self.flow.incomplete.insert(GLOBAL_WRITE.into());
                                self.flow.escapes.insert(subject.clone());
                            }
                            cs.insert(name.to_owned(), BTreeSet::from([subject.clone()]));
                        }
                        if let Some(g) = &case.guard {
                            self.bind_walrus_in(g, &mut cs);
                            self.uses(g, Some(&c), None, &cs);
                        }
                        self.guards.push(c);
                        guards_pushed += 1;
                        let o = self.block(&case.body, cs);
                        out.breaks.extend(o.breaks);
                        out.continues.extend(o.continues);
                        match o.state {
                            Some(st) => ends.push(st),
                            None => any_terminated = true,
                        }
                        if case.guard.is_none() && irrefutable(&case.pattern) {
                            exhaustive = true;
                            break;
                        }
                    }
                    let innermost = self.guards.last().cloned();
                    for _ in 0..guards_pushed {
                        self.guards.pop();
                    }
                    if !exhaustive {
                        ends.push(s.clone());
                    }
                    if ends.is_empty() {
                        state = None;
                        continue;
                    }
                    s = ends
                        .iter()
                        .skip(1)
                        .fold(ends[0].clone(), |acc, e| join(&acc, e));
                    if any_terminated && let Some(g) = innermost {
                        self.guards.push(g);
                    }
                }
                _ => {
                    self.flow.incomplete.insert("unsupported statement".into());
                }
            }
            state = Some(s);
        }
        self.guards.truncate(guards_at_entry);
        out.state = state;
        out
    }

    /// Loop body to a fixpoint. Returns (state at the loop head on exit,
    /// states leaving through `break`).
    fn fixpoint(
        &mut self,
        body: &[Stmt],
        entry: &State,
        mut at_head: impl FnMut(&mut Self, &State),
    ) -> (State, Vec<State>) {
        let mut head = entry.clone();
        let mut breaks = Vec::new();
        for _ in 0..32 {
            at_head(self, &head);
            let o = self.block(body, head.clone());
            breaks = o.breaks;
            let mut next = entry.clone();
            if let Some(st) = &o.state {
                next = join(&next, st);
            }
            for c in &o.continues {
                next = join(&next, c);
            }
            if next == head {
                return (head, breaks);
            }
            head = next;
        }
        self.flow
            .incomplete
            .insert("loop did not reach a fixpoint within the budget".into());
        (head, breaks)
    }
}

/// Build the flow of `def`, whose AST root is `root` (for paths), with ids
/// prefixed by `prefix` ("b"/"h") and owned by `symbol`.
pub(super) fn build(
    symbol: &str,
    def: &StmtFunctionDef,
    root: AnyNodeRef<'_>,
    module: &ParsedModule,
    prefix: &str,
) -> FunctionFlow {
    let mut b = Builder {
        symbol,
        prefix,
        module,
        root,
        flow: FunctionFlow::default(),
        guards: Vec::new(),
        walrus: std::collections::HashMap::new(),
        outer: outer_names(&def.body),
    };
    let mut state = State::new();
    let p = &def.parameters;
    let add = |b: &mut Builder<'_>,
               param: &ruff_python_ast::Parameter,
               kind: ParamKind,
               state: &mut State| {
        let name = param.name.id.to_string();
        let id = format!("{prefix}:param:{symbol}@args.{name}");
        b.flow.nodes.insert(
            id.clone(),
            FlowNode {
                id: id.clone(),
                kind: FlowKind::Parameter,
                label: name.clone(),
                expression: name.clone(),
                span: module.span(param.range()),
                path: format!("args.{name}"),
                key: hash_of(&name),
                receiver: false,
                args: Vec::new(),
            },
        );
        b.flow.params.push((name.clone(), id.clone(), kind));
        state.insert(name, BTreeSet::from([id]));
    };
    for pd in p.posonlyargs.iter().chain(p.args.iter()) {
        add(&mut b, &pd.parameter, ParamKind::Positional, &mut state);
    }
    if let Some(v) = &p.vararg {
        add(&mut b, v, ParamKind::VarArgs, &mut state);
    }
    for pd in &p.kwonlyargs {
        add(&mut b, &pd.parameter, ParamKind::KeywordOnly, &mut state);
    }
    if let Some(k) = &p.kwarg {
        add(&mut b, k, ParamKind::VarKwargs, &mut state);
    }
    b.block(&def.body, state);
    b.flow
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruff_source_file::LineIndex;

    fn flow_of(src: &str) -> FunctionFlow {
        let ast = ruff_python_parser::parse_module(src)
            .expect("parse")
            .into_syntax();
        let module = ParsedModule {
            path: "m.py".into(),
            text: src.into(),
            index: LineIndex::from_source_text(src),
            ast: ast.clone(),
        };
        let Stmt::FunctionDef(f) = &module.ast.body[0] else {
            panic!("def")
        };
        build("m.f", f, AnyNodeRef::from(f), &module, "h")
    }

    fn has(flow: &FunctionFlow, from: &str, to: &str, kind: FlowEdgeKind) -> bool {
        flow.edges
            .iter()
            .any(|e| e.from.ends_with(from) && e.to.ends_with(to) && e.kind == kind)
    }

    #[test]
    fn checkout_create_order() {
        let f = flow_of(
            "def f(price, discount):\n    total = calculate_total(price, discount)\n    if total > 75:\n        shipping = 0\n    else:\n        shipping = 10\n    return total + shipping\n",
        );
        use FlowEdgeKind::*;
        assert!(has(&f, "@args.price", "call:m.f@body[0].value", DefUse));
        assert!(has(
            &f,
            "call:m.f@body[0].value",
            "expr:m.f@body[0].value",
            DefUse
        ));
        assert!(has(
            &f,
            "expr:m.f@body[0].value",
            "cond:m.f@body[1].test",
            DefUse
        ));
        assert!(has(
            &f,
            "cond:m.f@body[1].test",
            "expr:m.f@body[1].body[0].value",
            ControlDep
        ));
        assert!(has(
            &f,
            "cond:m.f@body[1].test",
            "expr:m.f@body[1].elif_else_clauses[0].body[0].value",
            ControlDep
        ));
        // Both shipping definitions reach the return (join after if/else).
        assert!(has(
            &f,
            "expr:m.f@body[1].body[0].value",
            "ret:m.f@body[2]",
            DefUse
        ));
        assert!(has(
            &f,
            "expr:m.f@body[1].elif_else_clauses[0].body[0].value",
            "ret:m.f@body[2]",
            DefUse
        ));
        assert!(has(&f, "expr:m.f@body[0].value", "ret:m.f@body[2]", DefUse));
        assert!(f.incomplete.is_empty());
    }

    #[test]
    fn early_return_guards_the_rest() {
        let f =
            flow_of("def f(x):\n    if x < 0:\n        return 0\n    y = x * 2\n    return y\n");
        assert!(has(
            &f,
            "cond:m.f@body[0].test",
            "expr:m.f@body[1].value",
            FlowEdgeKind::ControlDep
        ));
        assert!(has(
            &f,
            "cond:m.f@body[0].test",
            "ret:m.f@body[2]",
            FlowEdgeKind::ControlDep
        ));
    }

    #[test]
    fn redefinition_kills_earlier_definition() {
        let f = flow_of("def f(x):\n    y = 1\n    y = x\n    return y\n");
        assert!(has(
            &f,
            "expr:m.f@body[1].value",
            "ret:m.f@body[2]",
            FlowEdgeKind::DefUse
        ));
        assert!(!has(
            &f,
            "expr:m.f@body[0].value",
            "ret:m.f@body[2]",
            FlowEdgeKind::DefUse
        ));
    }

    #[test]
    fn loop_definitions_reach_after_the_loop() {
        let f = flow_of(
            "def f(n):\n    total = 0\n    while n > 0:\n        total = total + n\n        n = n - 1\n    return total\n",
        );
        assert!(has(
            &f,
            "expr:m.f@body[0].value",
            "ret:m.f@body[2]",
            FlowEdgeKind::DefUse
        ));
        assert!(has(
            &f,
            "expr:m.f@body[1].body[0].value",
            "ret:m.f@body[2]",
            FlowEdgeKind::DefUse
        ));
        // The loop-carried definition of n reaches the loop test.
        assert!(has(
            &f,
            "expr:m.f@body[1].body[1].value",
            "cond:m.f@body[1].test",
            FlowEdgeKind::DefUse
        ));
    }

    #[test]
    fn unsupported_writes_are_incomplete() {
        let f = flow_of("def f(self, x):\n    self.total = x\n    return x\n");
        assert!(
            f.incomplete
                .iter()
                .any(|r| r.contains("attribute or subscript write"))
        );
    }

    #[test]
    fn match_cases_are_conditions_on_the_subject_and_bind_captures() {
        let f = flow_of(
            "def f(x):\n    match g(x):\n        case 0:\n            return 1\n        case int(y) if y > 3:\n            return y\n        case _:\n            pass\n    return 2\n",
        );
        assert!(f.incomplete.is_empty(), "{:?}", f.incomplete);
        let subject = f
            .nodes
            .values()
            .find(|n| n.kind == FlowKind::Expression && n.expression == "g(x)")
            .expect("subject node")
            .id
            .clone();
        let cases: Vec<&FlowNode> = f
            .nodes
            .values()
            .filter(|n| n.kind == FlowKind::Condition && n.label == "case")
            .collect();
        assert_eq!(cases.len(), 3, "{:?}", f.nodes.keys().collect::<Vec<_>>());
        for c in &cases {
            assert!(
                f.edges
                    .iter()
                    .any(|e| e.from == subject && e.to == c.id && e.kind == FlowEdgeKind::DefUse)
            );
        }
        // `y` is the subject: it reaches the second return, under its case.
        let returns: Vec<&FlowNode> = f
            .nodes
            .values()
            .filter(|n| n.kind == FlowKind::Return)
            .collect();
        assert!(returns.iter().any(|r| {
            f.edges
                .iter()
                .any(|e| e.from == subject && e.to == r.id && e.kind == FlowEdgeKind::DefUse)
        }));
        assert!(returns.iter().all(|r| {
            r.expression == "return 2"
                || f.edges
                    .iter()
                    .any(|e| e.to == r.id && e.kind == FlowEdgeKind::ControlDep)
        }));
    }

    #[test]
    fn global_and_nonlocal_writes_escape_and_reads_are_not_gaps() {
        let f = flow_of("def f(x):\n    global TOTAL\n    TOTAL = x + 1\n    return TOTAL\n");
        assert_eq!(
            f.incomplete,
            BTreeSet::from([GLOBAL_WRITE.to_owned()]),
            "{:?}",
            f.incomplete
        );
        assert_eq!(f.escapes.len(), 1);
        let f = flow_of("def f(x):\n    global TOTAL\n    return TOTAL + x\n");
        assert!(f.incomplete.is_empty(), "{:?}", f.incomplete);
        // A nested function's declaration is its own.
        let f = flow_of(
            "def f(x):\n    total = 0\n    def add(v):\n        nonlocal total\n        total += v\n    total = x\n    return total\n",
        );
        assert!(f.incomplete.is_empty(), "{:?}", f.incomplete);
    }

    #[test]
    fn assignment_expressions_in_elif_tests_bind() {
        let f = flow_of(
            "def f(x):\n    if x > 9:\n        return 0\n    elif (y := g(x)) > 3:\n        return y\n    return 1\n",
        );
        assert!(f.incomplete.is_empty(), "{:?}", f.incomplete);
        let value = f
            .nodes
            .values()
            .find(|n| n.kind == FlowKind::Expression && n.label == "y")
            .expect("walrus value node");
        let ret = f
            .nodes
            .values()
            .find(|n| n.expression == "return y")
            .expect("return");
        assert!(
            f.edges
                .iter()
                .any(|e| e.from == value.id && e.to == ret.id && e.kind == FlowEdgeKind::DefUse)
        );
    }

    #[test]
    fn call_arguments_have_slots() {
        let f = flow_of("def f(a, b):\n    return g(a, key=b)\n");
        assert!(
            f.edges
                .iter()
                .any(|e| e.from.ends_with("@args.a") && e.slot.as_deref() == Some("args[0]"))
        );
        assert!(
            f.edges
                .iter()
                .any(|e| e.from.ends_with("@args.b") && e.slot.as_deref() == Some("kw:key"))
        );
    }
}
