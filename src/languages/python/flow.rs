//! Intraprocedural value and control flow for one function (SDD §7.3).
//!
//! Structured reaching definitions over the Ruff AST, without a separate
//! CFG: branch states are joined after `if/elif/else`, an early `return` or
//! `raise` guards the rest of its block, loops iterate to a fixpoint with
//! `break`/`continue` states, `try` is approximated. Nodes get line-free ids
//! (ADR 0003); edges are DEF_USE (value) and CONTROL_DEP (innermost guard).
//!
//! A write into the object a name of the function holds (`d[k] = v`,
//! `d.attr = v`, `d.append(v)`) is a weak update: the later uses of the
//! name see the written values as well as the earlier ones. When the name
//! holds a container made in the function (`d = {}`) and nothing may have
//! kept a reference to it, the write is followed completely.
//!
//! Anything the model does not cover (other attribute or subscript writes
//! and writes to `global` or `nonlocal` names, comprehensions, lambdas,
//! ...) is recorded in `incomplete`, so callers can say UNKNOWN instead of
//! "no flow".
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
use super::implicit::{self, Part};
use super::paths::find_path;
use crate::analysis::value::{HeldWrite, WriteGap};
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

/// The start of the slots of `FunctionFlow::operands`.
pub const OPERAND: &str = "operand[";

#[derive(Debug, Default)]
pub struct FunctionFlow {
    pub nodes: BTreeMap<String, FlowNode>,
    pub edges: BTreeSet<FlowEdge>,
    /// Parameters in binding order: positional-only, positional, *args,
    /// keyword-only, **kwargs. (name, node id, kind)
    pub params: Vec<Param>,
    pub incomplete: BTreeSet<String>,
    pub approximations: BTreeSet<String>,
    /// Value nodes written to an attribute or item: a value that reaches
    /// one goes on in state the flow does not follow.
    pub escapes: BTreeSet<String>,
    /// Why, for those of `escapes` that are not into another object
    /// (`WriteGap::OtherObject`).
    pub escape_kinds: BTreeMap<String, WriteGap>,
    /// Writes into attributes of the first parameter (`self.total = v`) or
    /// into the objects they hold (`self.items[k] = v`,
    /// `self.items.append(v)`), for linking them to the reads of the
    /// attribute in the methods of the class.
    pub self_writes: Vec<SelfWrite>,
    /// Reads of attributes (`x.attr`, the target of `x.attr += v`).
    pub attr_reads: BTreeSet<AttrRead>,
    /// Call nodes the first parameter itself is passed to as an argument
    /// (not counting builtins that only read it).
    pub self_passed: BTreeSet<String>,
    /// Writes into an object the function was given (`d[k] = v`,
    /// `d.append(v)` on a parameter `d`): (write node, parameter node).
    /// They are followed back to the arguments of the callers (see
    /// `param_write_back` in the adapter).
    pub param_writes: Vec<(String, String)>,
    /// Those of `param_writes` made by a method that adds items
    /// (`d.append(v)`): one that cannot be followed back is no escape, as
    /// such a call on any other object is not.
    pub added_writes: BTreeSet<String>,
    /// Values a method adds to an object the builder does not follow
    /// (`rows[0].append(v)`): see `FlowGraph::added_escapes`.
    pub added_escapes: BTreeSet<String>,
    /// The parameters of lambdas, by what reads the lambda (a call node with
    /// the argument slot, or a value node) and its offset.
    pub lambdas: BTreeMap<(String, Option<String>, u32), Vec<Param>>,
    /// See `FlowGraph::raised`.
    pub raised: BTreeSet<String>,
    /// Arguments (call node, slot) that are the name of an object no other
    /// code holds a reference to before the call: a container the function
    /// made, or the object a parameter gives (with the parameter node); or
    /// a new container made in the argument itself (`f({"k": v})`).
    pub owned_args: BTreeMap<(String, String), Option<String>>,
    /// Arguments (call node, slot) that give the object an attribute or a
    /// module-level name holds, or an object in it (`fill(self.store, n)`,
    /// `fill(CACHE[k], n)`): a write the callee makes into its parameter's
    /// object is a write into that attribute or name (see
    /// `held_param_writes` in the adapter).
    pub attr_args: BTreeMap<(String, String), ArgObject>,
    /// What the function returns is `None` or a dict, list or set no other
    /// code holds a reference to, given that each call listed returns one
    /// too: `Some(calls)`. `None` when it may return anything else.
    pub fresh_return: Option<BTreeSet<String>>,
    /// Item stores into what a call returned (`d = f(x)`, `d[k] = v`):
    /// followed when each call returns a container no other code holds
    /// (see `fresh_return`); otherwise the flow stops at them, as at
    /// `escapes`.
    pub held_writes: Vec<HeldWrite>,
    /// Escapes written into a container a reference to which was given only
    /// to calls (`f(d); d[k] = v`), with the write and those calls (`call
    /// id\tslot\tawaited`): followed when no callee keeps one (see
    /// `param_keeps`).
    pub kept_escapes: Vec<(String, String, BTreeSet<String>)>,
    /// Parameter nodes, each with the calls (as in `kept_escapes`) it is
    /// given to when only they may keep a reference to its object after
    /// the function returns, or `None` when other code may.
    pub param_keeps: Vec<(String, Option<BTreeSet<String>>)>,
    /// What the implicit calls in the function (`a + b`, `rate.value`) are
    /// given: by the source of each and the node that reads what it gives,
    /// the slots of the links to that node from the values of its parts.
    pub operands: BTreeMap<(u32, u32, String), Vec<(Part, String)>>,
    /// Reads of names that are not local to the function (module-level
    /// names, or names of an enclosing function in a nested one).
    pub global_reads: Vec<GlobalRead>,
    /// Writes into module-level names: `CACHE[k] = v` or, with
    /// `global X`, `X = v`. Linked to the reads of the name in the whole
    /// code when they are all known (see `global_links` in the adapter);
    /// an escape otherwise.
    pub global_writes: Vec<GlobalWrite>,
    /// Offsets of the reads of local names (for telling, with
    /// `global_reads`, that every read of a module-level name is known).
    pub local_loads: Vec<u32>,
    /// Names local to the function: parameters and every name it binds.
    pub locals: BTreeSet<String>,
    /// Writes into names the function declares `nonlocal`: (name, value
    /// node). Linked to the reads of the name in the function that binds
    /// it and in the functions nested there, when all are known (see
    /// `nonlocal_links` in the adapter); an escape otherwise.
    pub nonlocal_writes: Vec<(String, String)>,
    /// Names of the function that code nested in it uses, with every node
    /// that gives one its value: they flow to the reads there (see
    /// `closure_links` in the adapter).
    pub captured_defs: BTreeMap<String, BTreeSet<String>>,
    /// Arguments that are a name or an attribute (`pool.submit(work, n)`),
    /// as written, by (call node, slot): some name functions the call hands
    /// the other arguments to (see `handed_links` in the adapter).
    pub named_args: BTreeMap<(String, String), String>,
    /// Arguments that may be a method of an object, or an object that is
    /// called (`pool.submit(client.fetch, url)`), by (call node, slot): the
    /// name of the attribute, if the argument is one, and whether the call
    /// calls what it gets there.
    pub held_args: BTreeMap<(String, String), (Option<String>, bool)>,
    /// Arguments that are a display (`args=(a, b)`): (call node, slot).
    pub packed_args: BTreeSet<(String, String)>,
    /// Edges into parameters of functions nested in this one, from what
    /// their defaults read.
    pub nested_defaults: Vec<(String, String)>,
    /// Reads of the names functions nested in this one declare `nonlocal`,
    /// and of the names this one declares `nonlocal`.
    pub closure_reads: Vec<GlobalRead>,
    /// Names functions nested in this one declare `nonlocal`, with the
    /// offsets of every read of each in the whole body, nested functions
    /// included.
    pub nonlocal_names: BTreeMap<String, Vec<u32>>,
    /// Only in a recorded flow (see `build_recorded`): every read of a name
    /// whose value a node uses (offset, that node, argument slot).
    pub name_uses: Vec<(u32, String, Option<String>)>,
    /// Only in a recorded flow: calls by their offset.
    pub calls_at: Vec<(u32, String, Option<String>)>,
    /// Only in a recorded flow: what each node is written to (node, source
    /// range of the assignment target), and each value node's own range.
    pub written: Vec<(String, TextRange)>,
}

/// A read of a name that is not local to the function.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct GlobalRead {
    pub name: String,
    pub offset: u32,
    /// The node that uses the value read, with the argument slot.
    pub consumer: Option<String>,
    pub slot: Option<String>,
    /// The function declares the name `global`.
    pub declared: bool,
}

/// A write into a module-level name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlobalWrite {
    pub name: String,
    /// The written value (`X = v`) or the write node (`CACHE[k] = v`).
    pub node: String,
    /// `global X; X = v` (otherwise an item of the object it holds).
    pub rebind: bool,
    /// A rebinding to a dict, list or set made there.
    pub fresh: bool,
    /// An assignment (not a method that adds items, `CACHE.append(v)`,
    /// which was never an escape).
    pub assigned: bool,
    /// How deep in the name's object the written object is: 0 for the
    /// object itself (`CACHE[k] = v`), 1 for an item of it
    /// (`CACHE[k][j] = v`), and so on.
    pub depth: usize,
}

/// The object an argument gives (see `FunctionFlow::attr_args`), and how
/// deep in the attribute's or name's object it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArgObject {
    /// Through an attribute (`self.store`, `cfg.items[k]`), with whether
    /// through the first parameter.
    Attr {
        attr: String,
        via_self: bool,
        depth: usize,
    },
    /// Through a module-level name (`CACHE`, `CACHE[k]`).
    Global { name: String, depth: usize },
}

/// What a write through the first parameter writes into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteInto {
    /// The attribute itself: `self.total = v`.
    Attribute,
    /// The object the attribute holds: `self.items[k] = v`,
    /// `self.items.append(v)`, `self.config.rate = v`.
    Object,
    /// Something deeper in it: `self.items[k][j] = v`.
    Nested,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelfWrite {
    pub attr: String,
    /// The written value node.
    pub node: String,
    pub into: WriteInto,
    /// An assignment (`self.total = v`), which leaves the function as
    /// an escape unless the attribute's reads are all followed; a method
    /// call (`self.items.append(v)`) never counted as one.
    pub assigned: bool,
    /// Written through the first parameter. Otherwise through another
    /// object (`state.total = v`, `cfg.items[k] = v`), whose class is not
    /// known: only reads of the attribute by name can be its readers.
    pub via_self: bool,
    /// Written into an attribute of the object a parameter gives
    /// (`row.status = v`): the parameter node.
    pub param: Option<String>,
    /// How deep in the attribute's object the written object is: 0 for
    /// the object itself (`self.items[k] = v`), 1 for an item or attribute
    /// of it (`self.items[k][j] = v`), and so on.
    pub depth: usize,
    /// Written through another object whose class is known (`x.total = v`
    /// after `x = Totals()`, or with `x: Totals`): that class, as written.
    pub receiver: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct AttrRead {
    pub attr: String,
    /// Read through the first parameter (`self.attr`).
    pub via_self: bool,
    /// Source offset of the attribute expression.
    pub offset: u32,
    /// The node that uses the value read, with the argument slot.
    pub consumer: Option<String>,
    pub slot: Option<String>,
    /// The class the object read from is an instance of, as written where
    /// the name was bound (see `annotated_class`, `constructed_class`).
    pub receiver: Option<String>,
    /// That object is the one a parameter gives.
    pub given: bool,
    /// By computed name: what is known of it.
    pub like: Option<super::names::Like>,
}

/// The attribute of a read by computed name (`vars(x)`, `getattr(x, name)`):
/// any attribute.
pub const ANY_ATTRIBUTE: &str = "*";

/// The attribute of a read of every field of an object (see
/// `whole_object`).
pub const WHOLE_OBJECT: &str = "**";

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

/// A parameter: name, node id, kind.
pub type Param = (String, String, ParamKind);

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

pub(super) fn child_exprs(expr: &Expr) -> Vec<&Expr> {
    let mut c = ChildExprs(Vec::new());
    walk_expr(&mut c, expr);
    c.0
}

/// The generators of a comprehension.
fn generators_of(expr: &Expr) -> &[ruff_python_ast::Comprehension] {
    match expr {
        Expr::ListComp(c) => &c.generators,
        Expr::SetComp(c) => &c.generators,
        Expr::DictComp(c) => &c.generators,
        Expr::Generator(c) => &c.generators,
        _ => &[],
    }
}

/// The names a target binds.
pub(crate) fn target_names<'m>(t: &'m Expr, out: &mut Vec<&'m str>) {
    match t {
        Expr::Name(n) => out.push(n.id.as_str()),
        Expr::Tuple(t) => t.elts.iter().for_each(|e| target_names(e, out)),
        Expr::List(l) => l.elts.iter().for_each(|e| target_names(e, out)),
        Expr::Starred(s) => target_names(&s.value, out),
        _ => {}
    }
}

/// The names read in the calls of an expression.
#[derive(Default)]
struct GivenNames<'a> {
    names: BTreeSet<&'a str>,
    calls: usize,
}

impl<'a> Visitor<'a> for GivenNames<'a> {
    fn visit_expr(&mut self, expr: &'a Expr) {
        match expr {
            Expr::Name(n) if self.calls > 0 => {
                self.names.insert(n.id.as_str());
            }
            Expr::Call(_) => {
                self.calls += 1;
                walk_expr(self, expr);
                self.calls -= 1;
            }
            _ => walk_expr(self, expr),
        }
    }
}

/// Assignment expressions in evaluation order (inner ones first), with the
/// comprehensions each is in, but not those in the body of a lambda, which
/// bind in the lambda's own scope.
#[derive(Default)]
struct NamedExprs<'a> {
    found: Vec<(&'a ruff_python_ast::ExprNamed, Vec<&'a Expr>)>,
    within: Vec<&'a Expr>,
}

impl<'a> Visitor<'a> for NamedExprs<'a> {
    fn visit_expr(&mut self, expr: &'a Expr) {
        match expr {
            Expr::Lambda(l) => {
                let all = l
                    .parameters
                    .iter()
                    .flat_map(|p| p.iter_non_variadic_params());
                all.filter_map(|p| p.default.as_deref())
                    .for_each(|d| self.visit_expr(d));
            }
            Expr::ListComp(_) | Expr::SetComp(_) | Expr::DictComp(_) | Expr::Generator(_) => {
                self.within.push(expr);
                walk_expr(self, expr);
                self.within.pop();
            }
            _ => walk_expr(self, expr),
        }
        if let Expr::Named(n) = expr {
            self.found.push((n, self.within.clone()));
        }
    }
}

/// What the body of a class assigns that is no literal.
fn class_values(body: &[Stmt]) -> Vec<&Expr> {
    let values = body.iter().filter_map(|s| match s {
        Stmt::Assign(a) => Some(&*a.value),
        Stmt::AnnAssign(a) => a.value.as_deref(),
        _ => None,
    });
    values.filter(|v| !v.is_literal_expr()).collect()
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

/// What kind of new object an expression makes, for following writes into
/// it (see `Builder::own_container`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Fresh {
    /// A dict, list, set or one of their `collections` relatives: reading
    /// an item gives no reference to the container itself.
    Builtin,
    /// An array, a copy or anything else whose items may be views of it:
    /// only a few uses are known to keep no reference to it.
    Array,
}

/// The class an annotation names, as written (`Foo`, `models.Foo`, also
/// `Optional[Foo]`, `Foo | None` and `"Foo"`): a name so annotated holds an
/// instance of it. Whether the text names a class of the analyzed code is
/// decided with the whole code (see `self_attributes` in the adapter).
pub(super) fn annotated_class(e: &Expr) -> Option<String> {
    use ruff_python_ast::Operator;
    let none = |e: &Expr| matches!(e, Expr::NoneLiteral(_));
    match e {
        Expr::Name(_) | Expr::Attribute(_) => Some(super::enums::dotted(e)?.join(".")),
        Expr::StringLiteral(s) => {
            let text = s.value.to_str();
            let part = |p: &str| {
                p.chars()
                    .next()
                    .is_some_and(|c| c.is_alphabetic() || c == '_')
                    && p.chars().all(|c| c.is_alphanumeric() || c == '_')
            };
            text.split('.').all(part).then(|| text.to_owned())
        }
        Expr::Subscript(s) if super::enums::dotted(&s.value)?.last() == Some(&"Optional") => {
            annotated_class(&s.slice)
        }
        Expr::BinOp(b) if b.op == Operator::BitOr => match (none(&b.left), none(&b.right)) {
            (true, false) => annotated_class(&b.right),
            (false, true) => annotated_class(&b.left),
            _ => None,
        },
        _ => None,
    }
}

/// The container a `for` loop goes over the items of, and the name of
/// its target that holds an item: `for row in rows` (also `sorted(rows)`,
/// `reversed(rows)`, `list(rows)`, `rows.values()`), `for i, row in
/// enumerate(rows)`, `for k, row in rows.items()`.
fn loop_item_target<'e>(target: &'e Expr, iter: &'e Expr) -> Option<(&'e str, &'e str)> {
    let name = |e: &'e Expr| match e {
        Expr::Name(n) => Some(n.id.as_str()),
        _ => None,
    };
    // The item is the whole target, or the second of two names.
    let (source, pair) = match iter {
        Expr::Name(n) => (n.id.as_str(), false),
        Expr::Call(c) if c.arguments.keywords.is_empty() => {
            match (c.func.as_ref(), c.arguments.args.as_ref()) {
                (Expr::Name(f), [arg]) => match f.id.as_str() {
                    "sorted" | "reversed" | "list" => (name(arg)?, false),
                    "enumerate" => (name(arg)?, true),
                    _ => return None,
                },
                (Expr::Attribute(a), []) => match a.attr.as_str() {
                    "values" => (name(&a.value)?, false),
                    "items" => (name(&a.value)?, true),
                    _ => return None,
                },
                _ => return None,
            }
        }
        _ => return None,
    };
    let row = match (target, pair) {
        (Expr::Name(n), false) => n.id.as_str(),
        (Expr::Tuple(t), true) => match t.elts.as_slice() {
            [_, e] => name(e)?,
            _ => return None,
        },
        _ => return None,
    };
    Some((source, row))
}

/// What a call names (`Foo(...)`, `models.Foo(...)`), as written: the class
/// of the object it makes when it names a class.
fn constructed_class(e: &Expr) -> Option<String> {
    let Expr::Call(c) = e else { return None };
    Some(super::enums::dotted(&c.func)?.join("."))
}

/// The object, the name and the value of a call that sets an attribute:
/// `setattr(x, "rate", v)`, `object.__setattr__(x, "rate", v)`,
/// `super().__setattr__("rate", v)`.
pub(super) fn set_call(c: &ruff_python_ast::ExprCall) -> Option<[&Expr; 3]> {
    let args = &*c.arguments.args;
    if !c.arguments.keywords.is_empty() || args.iter().any(Expr::is_starred_expr) {
        return None;
    }
    match (c.func.as_ref(), args) {
        (Expr::Name(f), [x, name, v]) if f.id.as_str() == "setattr" => Some([x, name, v]),
        (Expr::Attribute(a), [x, name, v]) if a.attr.as_str() == "__setattr__" => {
            Some([x, name, v])
        }
        (Expr::Attribute(a), [name, v]) if a.attr.as_str() == "__setattr__" => {
            Some([&a.value, name, v])
        }
        _ => None,
    }
}

/// The object whose attributes `e` gives as a dict: `x.__dict__`, `vars(x)`.
pub(super) fn attributes_of(e: &Expr) -> Option<&Expr> {
    match e {
        Expr::Attribute(a) if a.attr.as_str() == "__dict__" => Some(&a.value),
        Expr::Call(c) => match (c.func.as_ref(), &*c.arguments.args) {
            (Expr::Name(f), [x]) if f.id.as_str() == "vars" => Some(x),
            _ => None,
        },
        _ => None,
    }
}

/// The object a call gives every field of: `asdict(x)`, `x.model_dump()`;
/// and whether the call says so only of an object of a known class.
pub(super) fn whole_object(c: &ruff_python_ast::ExprCall) -> Option<(&Expr, bool)> {
    let name = match c.func.as_ref() {
        Expr::Name(f) => f.id.as_str(),
        Expr::Attribute(m) => m.attr.as_str(),
        _ => return None,
    };
    match (name, c.func.as_ref(), &*c.arguments.args) {
        ("asdict" | "astuple", _, [x, ..]) => Some((x, false)),
        ("model_dump" | "model_dump_json", Expr::Attribute(m), []) => Some((&m.value, false)),
        ("dict" | "json", Expr::Attribute(m), []) => Some((&m.value, true)),
        _ => None,
    }
}

/// The object, the name and the default of a read of an attribute by name:
/// `getattr(x, "rate", 0)`, `x.__getattribute__("rate")`,
/// `object.__getattribute__(x, "rate")`.
pub(super) fn get_call(c: &ruff_python_ast::ExprCall) -> Option<(&Expr, &Expr, Option<&Expr>)> {
    match (c.func.as_ref(), &*c.arguments.args) {
        (Expr::Name(f), [object, name, default @ ..]) if f.id.as_str() == "getattr" => {
            Some((object, name, default.first()))
        }
        (Expr::Attribute(m), args) if m.attr.as_str() == "__getattribute__" => match args {
            [name] => Some((&m.value, name, None)),
            [object, name] => Some((object, name, None)),
            _ => None,
        },
        _ => None,
    }
}

/// An attribute the code sets on an object without naming it as one:
/// `setattr(x, "rate", v)`, `vars(x)["rate"] = v`.
pub(super) struct SetAttribute<'a> {
    pub object: &'a Expr,
    /// Absent: any.
    pub name: Option<&'a str>,
    pub value: Option<&'a Expr>,
}

/// Which uses of an object's attributes as a dict may set some: every
/// expression is told to it before those in it (what a loop goes over by
/// `reads`).
#[derive(Default)]
pub(super) struct DictUses {
    /// Expressions whose use changes nothing in what they give.
    only_read: crate::fast::HashSet<TextRange>,
}

impl DictUses {
    /// The use of `e` changes nothing in what it gives.
    pub fn reads(&mut self, e: &Expr) {
        if attributes_of(e).is_some() {
            self.only_read.insert(e.range());
        }
    }

    /// What the expression sets, not those in it. `outside`: whether a
    /// function is from outside the analyzed code.
    pub fn expr<'a>(
        &mut self,
        e: &'a Expr,
        outside: impl FnOnce(&Expr) -> bool,
    ) -> Vec<SetAttribute<'a>> {
        let mut out = Vec::new();
        match e {
            Expr::Call(c) => {
                out = sets(c);
                self.given(c, outside);
            }
            Expr::Subscript(s) => {
                self.reads(&s.value);
                if s.ctx == ruff_python_ast::ExprContext::Store
                    && let Some(object) = attributes_of(&s.value)
                {
                    let name = text(&s.slice);
                    out.push(SetAttribute {
                        object,
                        name,
                        value: None,
                    });
                }
            }
            Expr::Compare(c) => c.operands.iter().for_each(|e| self.reads(e)),
            // `{**vars(x)}`
            Expr::Dict(d) => {
                let spread = d.items.iter().filter(|i| i.key.is_none());
                spread.for_each(|i| self.reads(&i.value));
            }
            Expr::FString(f) => {
                for i in f.value.elements().filter_map(|e| e.as_interpolation()) {
                    self.reads(&i.expression);
                }
            }
            _ => {}
        }
        // `d = x.__dict__`, `fill(vars(x))`: other code may set any.
        if let Some(object) = attributes_of(e)
            && !self.only_read.contains(&e.range())
        {
            out.push(SetAttribute {
                object,
                name: None,
                value: None,
            });
        }
        out
    }

    /// What a call is called on and given.
    fn given(&mut self, c: &ruff_python_ast::ExprCall, outside: impl FnOnce(&Expr) -> bool) {
        let args = &c.arguments;
        for k in args.keywords.iter().filter(|k| k.arg.is_none()) {
            self.reads(&k.value);
        }
        let name = match c.func.as_ref() {
            Expr::Name(n) => n.id.as_str(),
            Expr::Attribute(m) => {
                // What the method sets is in `sets`.
                self.reads(&m.value);
                m.attr.as_str()
            }
            _ => return,
        };
        let values = || {
            args.args
                .iter()
                .chain(args.keywords.iter().map(|k| &k.value))
        };
        if values().any(|e| attributes_of(e).is_some())
            && (super::sharing::keeps_nothing(name) || outside(&c.func))
        {
            values().for_each(|e| self.reads(e));
        }
    }
}

fn text(e: &Expr) -> Option<&str> {
    match e {
        Expr::StringLiteral(s) => Some(s.value.to_str()),
        _ => None,
    }
}

/// The attributes a call sets: `setattr(x, "rate", v)`,
/// `x.__dict__.update(rate=v)`, `vars(x).setdefault("rate", v)`.
pub(super) fn sets(c: &ruff_python_ast::ExprCall) -> Vec<SetAttribute<'_>> {
    let args = &c.arguments;
    if let Some([object, name, v]) = set_call(c) {
        let (name, value) = (text(name), Some(v));
        return vec![SetAttribute {
            object,
            name,
            value,
        }];
    }
    let Expr::Attribute(m) = c.func.as_ref() else {
        return Vec::new();
    };
    let Some(object) = attributes_of(&m.value) else {
        return Vec::new();
    };
    let one = |name, value| SetAttribute {
        object,
        name,
        value,
    };
    match (adder(m.attr.as_str()), &*args.args) {
        (Some("setdefault" | "__setitem__"), [name, v]) => vec![one(text(name), Some(v))],
        (Some("update" | "__ior__"), given) => {
            let mut out: Vec<SetAttribute> = args
                .keywords
                .iter()
                .map(|k| one(k.arg.as_ref().map(|n| n.as_str()), Some(&k.value)))
                .collect();
            for a in given {
                match a {
                    Expr::Dict(d) => out.extend(d.items.iter().map(|i| {
                        let name = i.key.as_ref().and_then(text);
                        one(name, Some(&i.value))
                    })),
                    _ => out.push(one(None, None)),
                }
            }
            out
        }
        (Some(_), _) => vec![one(None, None)],
        (None, _) => Vec::new(),
    }
}

/// `super()`.
pub(super) fn is_super(e: &Expr) -> bool {
    matches!(e, Expr::Call(c) if matches!(c.func.as_ref(), Expr::Name(n) if n.id.as_str() == "super"))
}

pub(super) fn fresh_kind(e: &Expr) -> Option<Fresh> {
    use ruff_python_ast::Operator;
    match e {
        Expr::Dict(_)
        | Expr::List(_)
        | Expr::Set(_)
        | Expr::ListComp(_)
        | Expr::DictComp(_)
        | Expr::SetComp(_) => Some(Fresh::Builtin),
        Expr::BinOp(b)
            if b.op == Operator::Mult
                && (matches!(b.left.as_ref(), Expr::List(_))
                    || matches!(b.right.as_ref(), Expr::List(_))) =>
        {
            Some(Fresh::Builtin)
        }
        // `{...} if c else {}`: new in either case.
        Expr::If(i) => match (fresh_kind(&i.body)?, fresh_kind(&i.orelse)?) {
            (Fresh::Builtin, Fresh::Builtin) => Some(Fresh::Builtin),
            _ => Some(Fresh::Array),
        },
        Expr::Call(c) => match c.func.as_ref() {
            Expr::Name(n) => match n.id.as_str() {
                "dict" | "list" | "set" | "defaultdict" | "OrderedDict" | "Counter" | "deque"
                | "bytearray" | "sorted" | "asdict" => Some(Fresh::Builtin),
                "deepcopy" => Some(Fresh::Array),
                _ => None,
            },
            Expr::Attribute(a) => {
                let method = a.attr.as_str();
                let module = match a.value.as_ref() {
                    Expr::Name(n) => n.id.as_str(),
                    _ => "",
                };
                match (module, method) {
                    ("collections", "defaultdict" | "OrderedDict" | "Counter" | "deque")
                    | ("json", "loads" | "load")
                    | ("yaml", "safe_load" | "full_load")
                    | ("tomllib" | "tomli" | "toml", "loads" | "load")
                    | ("dataclasses", "asdict") => Some(Fresh::Builtin),
                    (
                        "pd" | "pandas",
                        "DataFrame" | "Series" | "concat" | "read_csv" | "read_json"
                        | "read_parquet" | "read_excel" | "read_pickle",
                    ) => Some(Fresh::Array),
                    ("copy", "copy" | "deepcopy")
                    | ("pickle", "loads" | "load")
                    | (
                        "np" | "numpy" | "torch",
                        "zeros" | "ones" | "empty" | "full" | "zeros_like" | "ones_like"
                        | "empty_like" | "full_like" | "array" | "tensor" | "arange" | "linspace"
                        | "eye" | "identity" | "stack" | "concatenate" | "cat" | "vstack"
                        | "hstack" | "copy" | "clone" | "rand" | "randn" | "randint",
                    ) => Some(Fresh::Array),
                    (_, "copy" | "clone") if c.arguments.is_empty() => Some(Fresh::Array),
                    // A new tensor of another shape on the same device.
                    (_, "new_zeros" | "new_ones" | "new_empty" | "new_full" | "new_tensor") => {
                        Some(Fresh::Array)
                    }
                    // A copy unless `copy=False` is given.
                    (_, "astype") if c.arguments.keywords.is_empty() => Some(Fresh::Array),
                    (_, "tolist") if c.arguments.is_empty() => Some(Fresh::Builtin),
                    _ => None,
                }
            }
            _ => None,
        },
        _ => None,
    }
}

/// How an expression uses a name, for telling whether a reference to the
/// object the name holds may be kept somewhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ctx {
    /// The value may be kept (assigned, passed on, put into a container).
    Value,
    /// Only the truth of the value is used.
    Test,
    /// The value is used up right away (iterated, compared, converted by a
    /// builtin, formatted): a live view of a container is no reference
    /// kept.
    Consumed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Use<'e> {
    /// A reference to the object may be kept.
    Keep,
    /// An item is read (`d[k]`).
    Item,
    /// A method is called (`d.get(k)`); whether the result is used up, and
    /// the call (the object is its receiver).
    Method(&'e str, bool, CallArg<'e>),
    /// An attribute is read without a call.
    Attr(&'e str),
    /// The object is given to a call as an argument: the callee may keep a
    /// reference to it.
    Arg(CallArg<'e>),
}

/// An argument of a call: the call expression's range, the argument
/// (`args[0]`, `kw:x`, `receiver`), and whether the call is awaited right
/// away (a coroutine not awaited holds its arguments).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CallArg<'e> {
    call: TextRange,
    slot: Slot<'e>,
    awaited: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slot<'e> {
    Pos(usize),
    Kw(&'e str),
    Receiver,
}

impl Slot<'_> {
    /// As in the slots of call nodes (see `FlowNode::args`).
    fn name(&self) -> String {
        match self {
            Slot::Pos(i) => format!("args[{i}]"),
            Slot::Kw(k) => format!("kw:{k}"),
            Slot::Receiver => "receiver".into(),
        }
    }
}

/// A cause of a kept mark (see `kept_key`) other than a call of the
/// analyzed code (`call id\tslot\tawaited`).
const KEPT_ELSEWHERE: &str = "*";

/// Methods that store their arguments in their receiver (`out.append(d)`):
/// a reference to them is kept, whatever the receiver is.
const STORING_METHODS: &[&str] = &[
    "append",
    "appendleft",
    "add",
    "insert",
    "extend",
    "extendleft",
    "update",
    "setdefault",
    "put",
    "put_nowait",
    "push",
    "__setitem__",
];

/// Logging methods: they format their arguments and keep no reference to
/// them.
const LOG_METHODS: &[&str] = &[
    "debug",
    "info",
    "warning",
    "warn",
    "error",
    "exception",
    "critical",
    "log",
];

/// Builtins that read their arguments without keeping them.
const PURE_BUILTINS: &[&str] = &[
    "len",
    "bool",
    "str",
    "repr",
    "int",
    "float",
    "complex",
    "sorted",
    "list",
    "tuple",
    "set",
    "frozenset",
    "dict",
    "sum",
    "min",
    "max",
    "any",
    "all",
    "isinstance",
    "issubclass",
    "print",
    "hash",
    "id",
    "type",
    "abs",
    "round",
    "format",
    "ascii",
    "callable",
    "bytes",
];

/// Builtins that give an iterator over their arguments: used up where it
/// is made (a loop, `list(...)`), they keep no reference to them.
const LAZY_WRAPPERS: &[&str] = &["enumerate", "zip", "reversed", "iter", "map", "filter"];

/// Methods of dicts, lists, sets and their `collections` relatives that
/// keep no reference to the container (views excepted, see `VIEWS`).
const BUILTIN_SAFE: &[&str] = &[
    "get",
    "copy",
    "count",
    "index",
    "pop",
    "popitem",
    "popleft",
    "setdefault",
    "append",
    "appendleft",
    "extend",
    "extendleft",
    "insert",
    "add",
    "update",
    "remove",
    "discard",
    "clear",
    "sort",
    "reverse",
    "rotate",
    "most_common",
    "subtract",
    "union",
    "intersection",
    "difference",
    "symmetric_difference",
    "issubset",
    "issuperset",
    "isdisjoint",
];

/// Live views: no reference kept only when used up right away.
const VIEWS: &[&str] = &["items", "keys", "values"];

/// Array methods that return a new object or a plain value.
const ARRAY_SAFE: &[&str] = &[
    "copy", "tolist", "sum", "mean", "max", "min", "std", "var", "any", "all", "argmax", "argmin",
    "astype", "item", "fill", "sort", "prod", "cumsum", "cumprod", "nonzero", "round", "clip",
];

/// Methods that add values to the object they are called on.
const ADDS_ITEMS: &[&str] = &[
    "__setitem__",
    "__iadd__",
    "__ior__",
    "append",
    "appendleft",
    "extend",
    "extendleft",
    "insert",
    "add",
    "update",
    "symmetric_difference_update",
    "subtract",
    "setdefault",
    "push",
    "put",
    "put_nowait",
    "set",
    "write",
    "writelines",
    "writerow",
    "writerows",
];

/// Methods that change what the object they are called on holds, and put
/// nothing into it.
const REMOVES_ITEMS: &[&str] = &[
    "clear",
    "difference_update",
    "discard",
    "intersection_update",
    "move_to_end",
    "pop",
    "popitem",
    "popleft",
    "remove",
    "reverse",
    "rotate",
    "sort",
];

/// The name of a method that adds values to its object.
pub(super) fn adder(name: &str) -> Option<&'static str> {
    ADDS_ITEMS.iter().find(|n| **n == name).copied()
}

/// The name of a method that changes what its object holds.
pub(super) fn changer(name: &str) -> Option<&'static str> {
    let removes = REMOVES_ITEMS.iter().find(|n| **n == name);
    adder(name).or(removes.copied())
}

/// Methods that give what the object they are called on holds.
const GIVES_ITEMS: &[&str] = &[
    "__getitem__",
    "__iter__",
    "__next__",
    "copy",
    "get",
    "get_nowait",
    "items",
    "pop",
    "popitem",
    "popleft",
    "setdefault",
    "values",
];

/// The name of a method that gives what its object holds.
pub(super) fn giver(name: &str) -> Option<&'static str> {
    GIVES_ITEMS.iter().find(|n| **n == name).copied()
}

/// Functions that change the object of their first argument with the others.
const ADDS_TO_FIRST: &[&str] = &[
    "heappush",
    "heappushpop",
    "heapreplace",
    "insort",
    "insort_left",
    "insort_right",
    "iadd",
    "iconcat",
    "ior",
    "setitem",
];

/// The object a call changes, and the values it is given: `rows.append(v)`,
/// `list.append(rows, v)`, `heappush(rows, v)`, `json.dump(v, f)`,
/// `print(v, file=f)`, `rows.remove(v)`.
pub(super) fn added(c: &ruff_python_ast::ExprCall) -> Option<(&Expr, Vec<&Expr>)> {
    fn values<'e>(args: &'e [Expr], c: &'e ruff_python_ast::ExprCall) -> Vec<&'e Expr> {
        let args = args.iter().map(|a| match a {
            Expr::Starred(s) => s.value.as_ref(),
            a => a,
        });
        let keywords = c.arguments.keywords.iter().map(|k| &k.value);
        args.chain(keywords).collect()
    }
    let args = &*c.arguments.args;
    let callee = match c.func.as_ref() {
        Expr::Name(n) => n.id.as_str(),
        Expr::Attribute(a) => {
            let name = a.attr.as_str();
            let class = matches!(a.value.as_ref(), Expr::Name(n)
                if matches!(n.id.as_str(), "list" | "dict" | "set" | "deque" | "OrderedDict"));
            let adds = changer(name).is_some();
            if let (true, true, [object, rest @ ..]) = (class, adds, args) {
                return Some((object, values(rest, c)));
            }
            if adds {
                return Some((&a.value, values(args, c)));
            }
            name
        }
        _ => return None,
    };
    match args {
        [object, rest @ ..] if ADDS_TO_FIRST.contains(&callee) && !rest.is_empty() => {
            Some((object, values(rest, c)))
        }
        [v, file, ..] if callee == "dump" => Some((file, vec![v])),
        [_, ..] if callee == "print" => {
            let file = |k: &&ruff_python_ast::Keyword| {
                k.arg.as_ref().is_some_and(|n| n.id.as_str() == "file")
            };
            let file = c.arguments.keywords.iter().find(file)?;
            Some((&file.value, args.iter().collect()))
        }
        _ => None,
    }
}

/// Collect the uses of names in `expr` (see `Use`), not looking into
/// lambdas, whose names are in `Builder::captured`.
fn name_uses<'e>(expr: &'e Expr, ctx: Ctx, out: &mut Vec<(&'e str, Use<'e>)>) {
    match expr {
        Expr::Name(n) => {
            if n.ctx == ExprContext::Load && ctx == Ctx::Value {
                out.push((n.id.as_str(), Use::Keep));
            }
        }
        Expr::Subscript(s) => {
            match s.value.as_ref() {
                Expr::Name(n) => out.push((n.id.as_str(), Use::Item)),
                v => name_uses(v, Ctx::Value, out),
            }
            name_uses(&s.slice, Ctx::Value, out);
        }
        Expr::Attribute(a) => match a.value.as_ref() {
            Expr::Name(n) => out.push((n.id.as_str(), Use::Attr(a.attr.as_str()))),
            v => name_uses(v, Ctx::Value, out),
        },
        Expr::Call(c) => call_uses(c, ctx, false, out),
        Expr::Await(a) => match a.value.as_ref() {
            Expr::Call(c) => call_uses(c, ctx, true, out),
            v => name_uses(v, ctx, out),
        },
        Expr::Compare(c) => {
            for e in &c.operands {
                name_uses(e, Ctx::Consumed, out);
            }
        }
        Expr::BinOp(b) => {
            name_uses(&b.left, Ctx::Consumed, out);
            name_uses(&b.right, Ctx::Consumed, out);
        }
        Expr::UnaryOp(u) => name_uses(&u.operand, Ctx::Consumed, out),
        // `d or {}` gives `d` itself, unless only its truth is used.
        Expr::BoolOp(b) => {
            for v in &b.values {
                name_uses(v, ctx, out);
            }
        }
        Expr::If(i) => {
            name_uses(&i.test, Ctx::Test, out);
            name_uses(&i.body, ctx, out);
            name_uses(&i.orelse, ctx, out);
        }
        Expr::FString(_) => {
            for c in child_exprs(expr) {
                name_uses(c, Ctx::Consumed, out);
            }
        }
        Expr::ListComp(_) | Expr::SetComp(_) | Expr::DictComp(_) | Expr::Generator(_) => {
            let (elts, generators): (Vec<&Expr>, &[ruff_python_ast::Comprehension]) = match expr {
                Expr::ListComp(c) => (vec![&*c.elt], &c.generators),
                Expr::SetComp(c) => (vec![&*c.elt], &c.generators),
                Expr::DictComp(c) => (
                    c.key.as_deref().into_iter().chain([&*c.value]).collect(),
                    &c.generators,
                ),
                Expr::Generator(c) => (vec![&*c.elt], &c.generators),
                _ => unreachable!(),
            };
            // A generator runs later, unless it is used up right away.
            let lazy = matches!(expr, Expr::Generator(_)) && ctx == Ctx::Value;
            for g in generators {
                name_uses(&g.iter, if lazy { Ctx::Value } else { Ctx::Consumed }, out);
                for i in &g.ifs {
                    name_uses(i, if lazy { Ctx::Value } else { Ctx::Test }, out);
                }
            }
            for e in elts {
                name_uses(e, Ctx::Value, out);
            }
        }
        Expr::Lambda(_) => {}
        _ => {
            for c in child_exprs(expr) {
                name_uses(c, Ctx::Value, out);
            }
        }
    }
}

/// The uses of names in a call (see `name_uses`), awaited right away or not.
fn call_uses<'e>(
    c: &'e ruff_python_ast::ExprCall,
    ctx: Ctx,
    awaited: bool,
    out: &mut Vec<(&'e str, Use<'e>)>,
) {
    let at = |slot| CallArg {
        call: c.range(),
        slot,
        awaited,
    };
    let consumed = match c.func.as_ref() {
        Expr::Attribute(a) => {
            match a.value.as_ref() {
                Expr::Name(n) => out.push((
                    n.id.as_str(),
                    Use::Method(a.attr.as_str(), ctx != Ctx::Value, at(Slot::Receiver)),
                )),
                v => name_uses(v, Ctx::Value, out),
            }
            // `", ".join(parts)` uses its argument up, and `log.info("%s",
            // d)` formats it.
            (a.attr.as_str() == "join" && matches!(a.value.as_ref(), Expr::StringLiteral(_)))
                || (LOG_METHODS.contains(&a.attr.as_str())
                    && super::enums::dotted(&a.value).is_some_and(|parts| {
                        parts.last().is_some_and(|r| {
                            let r = r.to_ascii_lowercase();
                            r == "logging" || r.ends_with("log") || r.ends_with("logger")
                        })
                    }))
        }
        Expr::Name(f) => {
            PURE_BUILTINS.contains(&f.id.as_str())
                // `for i, x in enumerate(items)`: an iterator over the
                // argument, used up here.
                || (ctx != Ctx::Value && LAZY_WRAPPERS.contains(&f.id.as_str()))
        }
        f => {
            name_uses(f, Ctx::Value, out);
            false
        }
    };
    let actx = if consumed { Ctx::Consumed } else { Ctx::Value };
    // `max(rows, [])` gives one of its arguments, and `dict(rows=rows)`
    // holds them.
    let (args, keywords) = (&c.arguments.args, &c.arguments.keywords);
    let (gives, holds) = match c.func.as_ref() {
        Expr::Name(f) => match f.id.as_str() {
            "max" | "min" => (args.len() > 1, true),
            "dict" => (false, true),
            _ => (false, false),
        },
        _ => (false, false),
    };
    let (actx, kctx) = (
        if gives { Ctx::Value } else { actx },
        if holds { Ctx::Value } else { actx },
    );
    let storing =
        matches!(c.func.as_ref(), Expr::Attribute(a) if STORING_METHODS.contains(&a.attr.as_str()));
    // `next(k for k, v in d.items() if v)`, `next(it)`: the iterator is
    // used here and not kept (a default is given back).
    let next = matches!(c.func.as_ref(), Expr::Name(f) if f.id.as_str() == "next");
    let mut starred = false;
    for (i, a) in args.iter().enumerate() {
        let ctx = if next && i == 0 { Ctx::Consumed } else { actx };
        starred |= matches!(a, Expr::Starred(_));
        match a {
            // After `*xs` the position of an argument is not known.
            Expr::Name(n) if ctx == Ctx::Value && !starred && n.ctx == ExprContext::Load => {
                let u = if storing {
                    Use::Keep
                } else {
                    Use::Arg(at(Slot::Pos(i)))
                };
                out.push((n.id.as_str(), u))
            }
            a => name_uses(a, ctx, out),
        }
    }
    for k in keywords {
        match (&k.arg, &k.value) {
            (Some(kw), Expr::Name(n)) if kctx == Ctx::Value && n.ctx == ExprContext::Load => {
                let u = if storing {
                    Use::Keep
                } else {
                    Use::Arg(at(Slot::Kw(kw.as_str())))
                };
                out.push((n.id.as_str(), u))
            }
            (_, v) => name_uses(v, kctx, out),
        }
    }
}

/// The uses of names in a statement's own expressions (see `name_uses`):
/// its value, test, iterable, context managers; the objects and keys an
/// assignment target reads.
fn statement_uses<'s>(stmt: &'s Stmt, uses: &mut Vec<(&'s str, Use<'s>)>) {
    match stmt {
        Stmt::If(i) => name_uses(&i.test, Ctx::Test, uses),
        Stmt::While(w) => name_uses(&w.test, Ctx::Test, uses),
        Stmt::Assert(a) => {
            name_uses(&a.test, Ctx::Test, uses);
            if let Some(m) = &a.msg {
                name_uses(m, Ctx::Value, uses);
            }
        }
        Stmt::For(f) => name_uses(&f.iter, Ctx::Consumed, uses),
        Stmt::Assign(a) => {
            name_uses(&a.value, Ctx::Value, uses);
            for t in &a.targets {
                target_uses(t, uses);
            }
        }
        Stmt::AnnAssign(a) => {
            if let Some(v) = &a.value {
                name_uses(v, Ctx::Value, uses);
            }
            target_uses(&a.target, uses);
        }
        Stmt::AugAssign(a) => {
            name_uses(&a.value, Ctx::Value, uses);
            target_uses(&a.target, uses);
        }
        Stmt::Delete(_) => {}
        Stmt::FunctionDef(f) => {
            for d in &f.decorator_list {
                name_uses(&d.expression, Ctx::Value, uses);
            }
            for p in f.parameters.iter_non_variadic_params() {
                if let Some(d) = &p.default {
                    name_uses(d, Ctx::Value, uses);
                }
            }
        }
        Stmt::ClassDef(c) => {
            for d in &c.decorator_list {
                name_uses(&d.expression, Ctx::Value, uses);
            }
            if let Some(a) = &c.arguments {
                for e in a.args.iter().chain(a.keywords.iter().map(|k| &k.value)) {
                    name_uses(e, Ctx::Value, uses);
                }
            }
            for e in class_values(&c.body) {
                name_uses(e, Ctx::Value, uses);
            }
        }
        Stmt::Raise(r) => {
            for e in r.exc.iter().chain(r.cause.iter()) {
                name_uses(e, Ctx::Value, uses);
            }
        }
        _ => {
            for e in own_exprs(stmt) {
                name_uses(e, Ctx::Value, uses);
            }
        }
    }
}

/// Uses of names in an assignment target: the object written into is not
/// kept, the keys and objects it is reached through are read.
fn target_uses<'e>(target: &'e Expr, out: &mut Vec<(&'e str, Use<'e>)>) {
    let object = |e: &'e Expr, out: &mut Vec<(&'e str, Use<'e>)>| {
        if !matches!(e, Expr::Name(_)) {
            name_uses(e, Ctx::Value, out);
        }
    };
    match target {
        Expr::Name(_) => {}
        Expr::Subscript(s) => {
            object(&s.value, out);
            name_uses(&s.slice, Ctx::Value, out);
        }
        Expr::Attribute(a) => object(&a.value, out),
        Expr::Tuple(t) => t.elts.iter().for_each(|e| target_uses(e, out)),
        Expr::List(l) => l.elts.iter().for_each(|e| target_uses(e, out)),
        Expr::Starred(s) => target_uses(&s.value, out),
        e => name_uses(e, Ctx::Value, out),
    }
}

/// The name an object written into is reached from (`d` in `d`, `d[k]`,
/// `d.attr`, `d.setdefault(k, [])`), and whether it is the name itself.
fn base_name(object: &Expr) -> Option<(&str, bool)> {
    let mut e = object;
    let mut direct = true;
    loop {
        match e {
            Expr::Name(n) => return Some((n.id.as_str(), direct)),
            Expr::Subscript(s) => e = &s.value,
            Expr::Attribute(a) => e = &a.value,
            Expr::Call(c) => match c.func.as_ref() {
                Expr::Attribute(a) if matches!(a.attr.as_str(), "setdefault" | "get") => {
                    e = &a.value
                }
                _ => return None,
            },
            _ => return None,
        }
        direct = false;
    }
}

/// The name an item chain starts from (`d[a][b]`, `d.setdefault(a, {})`)
/// and how many items deep `object` is in its object.
fn name_chain(object: &Expr) -> Option<(&str, usize)> {
    let mut e = object;
    let mut depth = 0;
    loop {
        match e {
            Expr::Name(n) => return Some((n.id.as_str(), depth)),
            Expr::Subscript(s) => e = &s.value,
            Expr::Call(c) => match c.func.as_ref() {
                Expr::Attribute(a) if matches!(a.attr.as_str(), "setdefault" | "get") => {
                    e = &a.value
                }
                _ => return None,
            },
            _ => return None,
        }
        depth += 1;
    }
}

/// A literal of an immutable value.
pub(super) fn is_literal(e: &Expr) -> bool {
    match e {
        Expr::NoneLiteral(_)
        | Expr::BooleanLiteral(_)
        | Expr::NumberLiteral(_)
        | Expr::StringLiteral(_)
        | Expr::BytesLiteral(_)
        | Expr::EllipsisLiteral(_) => true,
        Expr::Tuple(t) => t.elts.iter().all(is_literal),
        Expr::UnaryOp(u) => is_literal(&u.operand),
        _ => false,
    }
}

/// Functions outside the analyzed code that call a function they get.
pub(super) const CALLS_BACK: [&str; 32] = [
    "Process",
    "Thread",
    "Timer",
    "accumulate",
    "add_done_callback",
    "agg",
    "aggregate",
    "apply",
    "apply_async",
    "applymap",
    "call_later",
    "call_soon",
    "call_soon_threadsafe",
    "filter",
    "groupby",
    "imap",
    "imap_unordered",
    "map",
    "map_async",
    "max",
    "min",
    "partial",
    "pipe",
    "reduce",
    "run_in_executor",
    "sort",
    "sorted",
    "starmap",
    "submit",
    "sum",
    "to_thread",
    "transform",
];

/// The place of the function among the positional arguments of a call of one
/// of `CALLS_BACK`.
pub(super) fn called_argument(callee: &str) -> Option<usize> {
    match callee {
        "max" | "min" | "sort" | "sorted" | "sum" => None,
        "Process" | "Thread" | "Timer" | "accumulate" | "call_later" | "groupby"
        | "run_in_executor" => Some(1),
        _ => CALLS_BACK.contains(&callee).then_some(0),
    }
}

/// Whether a call calls what it gets for a parameter by a name.
pub(super) fn calls_named(callee: &str, name: &str) -> bool {
    match name {
        "callback" | "default_factory" | "fn" | "func" | "function" | "initializer"
        | "object_hook" => true,
        "default" => matches!(callee, "dump" | "dumps"),
        "key" => matches!(
            callee,
            "groupby" | "max" | "merge" | "min" | "nlargest" | "nsmallest" | "sort" | "sorted"
        ),
        "target" => matches!(callee, "Process" | "Thread" | "Timer"),
        _ => false,
    }
}

/// The method a function of the module `operator` calls of its first
/// argument.
pub(super) fn operator_method(func: &Expr) -> Option<&'static str> {
    let Expr::Attribute(a) = func else {
        return None;
    };
    if !matches!(a.value.as_ref(), Expr::Name(n) if matches!(n.id.as_str(), "operator" | "op")) {
        return None;
    }
    Some(match a.attr.as_str() {
        "add" | "concat" => "__add__",
        "and_" => "__and__",
        "contains" => "__contains__",
        "delitem" => "__delitem__",
        "eq" => "__eq__",
        "floordiv" => "__floordiv__",
        "ge" => "__ge__",
        "getitem" => "__getitem__",
        "gt" => "__gt__",
        "iadd" => "__iadd__",
        "invert" | "inv" => "__invert__",
        "le" => "__le__",
        "lshift" => "__lshift__",
        "lt" => "__lt__",
        "matmul" => "__matmul__",
        "mod" => "__mod__",
        "mul" => "__mul__",
        "ne" => "__ne__",
        "neg" => "__neg__",
        "or_" => "__or__",
        "pos" => "__pos__",
        "pow" => "__pow__",
        "rshift" => "__rshift__",
        "setitem" => "__setitem__",
        "sub" => "__sub__",
        "truediv" => "__truediv__",
        "xor" => "__xor__",
        _ => return None,
    })
}

/// An argument of a call that may be a method of an object, or an object that
/// is called.
pub(super) struct HandedArg<'e> {
    pub slot: String,
    pub value: &'e Expr,
    /// The method the call calls of the argument (`operator.getitem(x, k)`).
    pub method: Option<&'static str>,
    /// The call calls what the argument is, whatever it is.
    pub called: bool,
}

/// The arguments of a call that may be a method of an object, or an object
/// that is called.
pub(super) fn handed_args(call: &ruff_python_ast::ExprCall) -> impl Iterator<Item = HandedArg<'_>> {
    let method = operator_method(&call.func);
    let callee = match call.func.as_ref() {
        Expr::Name(n) => n.id.as_str(),
        Expr::Attribute(a) => a.attr.as_str(),
        _ => "",
    };
    let called = called_argument(callee);
    let positional = call.arguments.args.iter().enumerate();
    let named = call.arguments.keywords.iter();
    let named = named.filter_map(|k| Some((k.arg.as_ref()?.as_str(), &k.value)));
    positional
        .map(move |(i, value)| HandedArg {
            slot: format!("args[{i}]"),
            value,
            method: method.filter(|_| i == 0),
            called: called == Some(i),
        })
        .chain(named.map(move |(k, value)| HandedArg {
            slot: format!("kw:{k}"),
            value,
            method: None,
            called: calls_named(callee, k),
        }))
        .filter(move |a| match a.value {
            Expr::Attribute(_) => method.is_none() || a.method.is_some(),
            Expr::Name(_) | Expr::Call(_) | Expr::Subscript(_) | Expr::If(_) => {
                a.called || a.method.is_some()
            }
            _ => false,
        })
}

/// `x`, `x.y`, `x.y.z`.
fn dotted(e: &Expr) -> bool {
    match e {
        Expr::Name(_) => true,
        Expr::Attribute(a) => dotted(&a.value),
        _ => false,
    }
}

/// Names used in nested functions, classes and lambdas: a reference to the
/// object such a name holds may be kept by the closure.
fn captured_names(body: &[Stmt]) -> BTreeSet<String> {
    struct AllNames(BTreeSet<String>);
    impl<'a> Visitor<'a> for AllNames {
        fn visit_expr(&mut self, expr: &'a Expr) {
            if let Expr::Name(n) = expr {
                self.0.insert(n.id.to_string());
            }
            walk_expr(self, expr);
        }
    }
    struct Nested(BTreeSet<String>);
    impl<'a> Visitor<'a> for Nested {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            match stmt {
                Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {
                    let mut all = AllNames(BTreeSet::new());
                    ruff_python_ast::visitor::walk_stmt(&mut all, stmt);
                    self.0.extend(all.0);
                }
                _ => ruff_python_ast::visitor::walk_stmt(self, stmt),
            }
        }
        fn visit_expr(&mut self, expr: &'a Expr) {
            match expr {
                Expr::Lambda(_) => {
                    let mut all = AllNames(BTreeSet::new());
                    walk_expr(&mut all, expr);
                    self.0.extend(all.0);
                }
                // A `key=` function (`sorted(xs, key=lambda k: d[k])`) runs
                // during the call and is not kept.
                Expr::Call(c) => {
                    self.visit_expr(&c.func);
                    for a in &c.arguments.args {
                        self.visit_expr(a);
                    }
                    for k in &c.arguments.keywords {
                        match (&k.arg, &k.value) {
                            (Some(n), Expr::Lambda(l)) if n.as_str() == "key" => {
                                self.visit_expr(&l.body);
                            }
                            _ => self.visit_expr(&k.value),
                        }
                    }
                }
                _ => walk_expr(self, expr),
            }
        }
    }
    let mut n = Nested(BTreeSet::new());
    for s in body {
        n.visit_stmt(s);
    }
    n.0
}

/// State key that marks a name whose object a reference may have been
/// kept to (not a valid Python name).
fn kept_key(name: &str) -> String {
    format!("@{name}")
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

/// Names functions nested in a body declare `nonlocal` (at any depth),
/// with the offsets of every read of each in the whole body, nested
/// scopes included.
fn nested_nonlocals(body: &[Stmt]) -> BTreeMap<String, Vec<u32>> {
    use ruff_python_ast::visitor::{walk_expr, walk_stmt};
    #[derive(Default)]
    struct Scan {
        depth: usize,
        declared: BTreeSet<String>,
        loads: Vec<(String, u32)>,
    }
    impl<'a> Visitor<'a> for Scan {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            match stmt {
                Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {
                    self.depth += 1;
                    walk_stmt(self, stmt);
                    self.depth -= 1;
                }
                Stmt::Nonlocal(n) if self.depth > 0 => {
                    self.declared
                        .extend(n.names.iter().map(|n| n.id.to_string()));
                }
                Stmt::AugAssign(a) => {
                    if let Expr::Name(n) = a.target.as_ref() {
                        self.loads
                            .push((n.id.to_string(), n.range.start().to_u32()));
                    }
                    walk_stmt(self, stmt);
                }
                _ => walk_stmt(self, stmt),
            }
        }
        fn visit_expr(&mut self, e: &'a Expr) {
            if let Expr::Name(n) = e
                && n.ctx == ExprContext::Load
            {
                self.loads
                    .push((n.id.to_string(), n.range.start().to_u32()));
            }
            walk_expr(self, e);
        }
    }
    let mut scan = Scan::default();
    scan.visit_body(body);
    let mut out: BTreeMap<String, Vec<u32>> = scan
        .declared
        .iter()
        .map(|n| (n.clone(), Vec::new()))
        .collect();
    for (name, offset) in scan.loads {
        if let Some(o) = out.get_mut(&name) {
            o.push(offset);
        }
    }
    out
}

/// Names a function body declares `global` (not those of nested
/// functions or classes).
fn global_names(body: &[Stmt]) -> BTreeSet<String> {
    struct Declared(BTreeSet<String>);
    impl<'a> ruff_python_ast::statement_visitor::StatementVisitor<'a> for Declared {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            match stmt {
                Stmt::Global(g) => self.0.extend(g.names.iter().map(|n| n.id.to_string())),
                Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {}
                _ => ruff_python_ast::statement_visitor::walk_stmt(self, stmt),
            }
        }
    }
    let mut d = Declared(BTreeSet::new());
    ruff_python_ast::statement_visitor::StatementVisitor::visit_body(&mut d, body);
    d.0
}

/// Names local to a function: its parameters and every name its body
/// binds (assignment, loop and `with` targets, `except ... as`, imports,
/// nested functions and classes, match captures, `:=`), except those it
/// declares `global` or `nonlocal`. Names bound only in comprehensions
/// and lambdas are not counted (their own scopes).
pub(crate) fn local_names(def: &StmtFunctionDef) -> BTreeSet<String> {
    use ruff_python_ast::visitor::walk_stmt;
    struct Bound(BTreeSet<String>);
    impl<'a> Visitor<'a> for Bound {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            match stmt {
                Stmt::FunctionDef(f) => {
                    self.0.insert(f.name.id.to_string());
                    // Decorators and defaults run in this scope.
                    for d in &f.decorator_list {
                        self.visit_expr(&d.expression);
                    }
                }
                Stmt::ClassDef(c) => {
                    self.0.insert(c.name.id.to_string());
                }
                Stmt::Import(i) => {
                    for a in &i.names {
                        let bound = a.asname.as_ref().unwrap_or(&a.name);
                        self.0
                            .insert(bound.id.split('.').next().unwrap_or("").to_owned());
                    }
                }
                Stmt::ImportFrom(i) => {
                    for a in &i.names {
                        self.0
                            .insert(a.asname.as_ref().unwrap_or(&a.name).id.to_string());
                    }
                }
                Stmt::Try(t) => {
                    for h in &t.handlers {
                        let ruff_python_ast::ExceptHandler::ExceptHandler(h) = h;
                        if let Some(n) = &h.name {
                            self.0.insert(n.id.to_string());
                        }
                    }
                    walk_stmt(self, stmt);
                }
                Stmt::Match(m) => {
                    for case in &m.cases {
                        let mut found = PatternParts::default();
                        found.visit(&case.pattern);
                        self.0.extend(found.names.iter().map(|n| (*n).to_owned()));
                    }
                    walk_stmt(self, stmt);
                }
                _ => walk_stmt(self, stmt),
            }
        }
        fn visit_expr(&mut self, expr: &'a Expr) {
            match expr {
                Expr::Name(n) if n.ctx != ExprContext::Load => {
                    self.0.insert(n.id.to_string());
                }
                // Their own scopes (a `:=` in a comprehension binds here).
                Expr::Lambda(_) => {}
                Expr::ListComp(_) | Expr::SetComp(_) | Expr::DictComp(_) | Expr::Generator(_) => {
                    let mut walrus = Walrus(BTreeSet::new());
                    walk_expr(&mut walrus, expr);
                    self.0.extend(walrus.0);
                }
                _ => walk_expr(self, expr),
            }
        }
    }
    struct Walrus(BTreeSet<String>);
    impl<'a> Visitor<'a> for Walrus {
        fn visit_expr(&mut self, expr: &'a Expr) {
            match expr {
                Expr::Named(n) => {
                    if let Expr::Name(t) = n.target.as_ref() {
                        self.0.insert(t.id.to_string());
                    }
                    walk_expr(self, expr);
                }
                Expr::Lambda(_) => {}
                _ => walk_expr(self, expr),
            }
        }
    }
    let mut b = Bound(BTreeSet::new());
    let p = &def.parameters;
    for pd in p.posonlyargs.iter().chain(&p.args).chain(&p.kwonlyargs) {
        b.0.insert(pd.parameter.name.id.to_string());
    }
    for v in p.vararg.iter().chain(p.kwarg.iter()) {
        b.0.insert(v.name.id.to_string());
    }
    for s in &def.body {
        b.visit_stmt(s);
    }
    for n in outer_names(&def.body) {
        b.0.remove(&n);
    }
    b.0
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
    walrus: crate::fast::HashMap<TextRange, String>,
    /// Names the function declares `global` or `nonlocal`: a write to one
    /// leaves the function.
    outer: BTreeSet<String>,
    /// Names used in nested functions, classes and lambdas.
    captured: BTreeSet<String>,
    /// Value nodes that are a container made in this function (and the
    /// writes into one), with its kind.
    containers: crate::fast::HashMap<String, Fresh>,
    /// Parameter nodes and the writes into the objects they give, with the
    /// parameter node: the object came from the caller.
    param_of: crate::fast::HashMap<String, String>,
    /// Kept marks (see `kept_key`) the statement being built added.
    marked_now: BTreeSet<String>,
    /// Value nodes that hold what a call returned (`d = f(x)`), and the
    /// writes into it, with the call nodes.
    held: crate::fast::HashMap<String, BTreeSet<String>>,
    /// Call nodes by the range of their call expression.
    call_ids: crate::fast::HashMap<TextRange, String>,
    /// Calls whose result a `return` gives (see `FunctionFlow::fresh_return`).
    returned_calls: Vec<TextRange>,
    /// Definitions of names bound to what an attribute holds (`info =
    /// im.info`) or to an object in it (`state = self.states[m]`): the
    /// attribute, whether through the first parameter, and how deep.
    attr_alias: crate::fast::HashMap<String, (String, bool, usize)>,
    /// Which objects in the function's own containers other code may hold
    /// (for writes into an item of an item, `d[a][b] = v`).
    items: super::sharing::Sharing,
    /// Names the function declares `global` (not `nonlocal`).
    globals: BTreeSet<String>,
    /// Value nodes of a literal (`x = None`).
    literals: BTreeSet<String>,
    /// Names whose reads are `closure_reads`.
    closure_names: BTreeSet<String>,
    /// Definitions of names that hold an instance of a class, with the
    /// class as written (see `annotated_class`, `constructed_class`).
    types: crate::fast::HashMap<String, String>,
    /// Definitions of `for` targets that hold an item of a container named
    /// by the loop (`for row in rows`), with the name and how deep in it.
    item_alias: crate::fast::HashMap<String, (String, usize)>,
    /// Values that escape for another reason than a container given only
    /// to calls (see `FunctionFlow::kept_escapes`).
    other_escapes: crate::fast::HashSet<String>,
    /// The call a statement is (`rows.append(v)`), while it is read.
    adding: Option<TextRange>,
    /// The sources of the implicit calls of functions of the analyzed code
    /// in the function (see `FunctionFlow::operands`).
    sites: &'a crate::fast::HashSet<TextRange>,
    /// How many slots of `FunctionFlow::operands` each node has.
    operand_slots: crate::fast::HashMap<String, usize>,
    /// Links the values of a part of such a source.
    in_operand: bool,
    /// The function is a `__setattr__`: what it does with the value, and
    /// for the tests that only decide whether to keep it (by their nodes)
    /// the nodes that stand for what else they decide by.
    hook: Option<super::hooks::Setter>,
    keep_tests: crate::fast::HashMap<String, String>,
    /// Record the uses of names and the targets written to (see
    /// `build_recorded`).
    record: bool,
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
        let id = self.node(
            FlowKind::Expression,
            "expr",
            path,
            expr.range(),
            label,
            hash_of(ComparableExpr::from(expr)),
            false,
        );
        if self.record {
            self.flow.written.push((id.clone(), expr.range()));
        }
        id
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

    /// A read of the name `n` (a load, or the target of `n += v`).
    fn name_read(
        &mut self,
        n: &ruff_python_ast::ExprName,
        consumer: Option<&str>,
        slot: Option<String>,
        state: &State,
    ) {
        let name = n.id.as_str();
        let offset = n.range().start().to_u32();
        if self.record
            && let Some(c) = consumer
        {
            self.flow
                .name_uses
                .push((offset, c.to_owned(), slot.clone()));
        }
        if self.closure_names.contains(name) {
            self.flow.closure_reads.push(GlobalRead {
                name: name.to_owned(),
                offset,
                consumer: consumer.map(str::to_owned),
                slot: slot.clone(),
                declared: false,
            });
        }
        match state.get(name) {
            // A name declared `global` may be changed by any call too.
            Some(defs) if self.globals.contains(name) => {
                if let Some(c) = consumer {
                    for d in defs.clone() {
                        self.def_use(&d, c, slot.clone());
                    }
                }
                self.flow.global_reads.push(GlobalRead {
                    name: name.to_owned(),
                    offset,
                    consumer: consumer.map(str::to_owned),
                    slot,
                    declared: true,
                });
            }
            Some(defs) => {
                self.flow.local_loads.push(offset);
                if let Some(c) = consumer {
                    for d in defs.clone() {
                        self.def_use(&d, c, slot.clone());
                    }
                }
            }
            // Not bound yet on this path, or bound only in a comprehension
            // or lambda.
            None if self.flow.locals.contains(name)
                || (self.outer.contains(name) && !self.globals.contains(name)) =>
            {
                self.flow.local_loads.push(offset);
            }
            None => self.flow.global_reads.push(GlobalRead {
                name: name.to_owned(),
                offset,
                consumer: consumer.map(str::to_owned),
                slot,
                declared: self.globals.contains(name),
            }),
        }
    }

    /// Connect every value `expr` reads to `consumer` (if any), creating
    /// call nodes for calls inside it.
    fn uses(&mut self, expr: &Expr, consumer: Option<&str>, slot: Option<String>, state: &State) {
        self.uses_plain(expr, consumer, slot.clone(), state);
        if !self.sites.is_empty() && !self.in_operand {
            self.implicit_call(expr, consumer, slot, state);
        }
    }

    /// Links the parts of the source of an implicit call to the node that
    /// reads what it gives (see `FunctionFlow::operands`).
    fn implicit_call(
        &mut self,
        expr: &Expr,
        consumer: Option<&str>,
        slot: Option<String>,
        state: &State,
    ) {
        let mut parts = Vec::new();
        implicit::parts_of(expr, self.sites, &mut parts);
        if parts.is_empty() || consumer.is_none() && implicit::is_target(expr) {
            return;
        }
        let own;
        let to = match consumer {
            Some(to) => to,
            None => {
                own = self.expr_node(expr, self.snippet(expr.range()));
                &own
            }
        };
        if self.record {
            let at = expr.range().start().to_u32();
            self.flow.calls_at.push((at, to.to_owned(), slot));
        }
        for (at, part, e) in parts {
            // The links from the arguments of a call have their own slots.
            if !matches!(part, Part::Argument(_)) {
                self.operand(at, to, part, Some(e), state);
            }
        }
    }

    /// Links the values of a part of the implicit call at `at` to the node
    /// `to`; without its expression the value the node has.
    fn operand(&mut self, at: TextRange, to: &str, part: Part, expr: Option<&Expr>, state: &State) {
        let key = (at.start().to_u32(), at.end().to_u32(), to.to_owned());
        let slots = self.flow.operands.entry(key).or_default();
        let slot = match slots.iter().find(|(p, _)| *p == part) {
            Some((_, slot)) => slot.clone(),
            None => {
                let n = self.operand_slots.entry(to.to_owned()).or_default();
                let slot = format!("{OPERAND}{n}]");
                *n += 1;
                slots.push((part, slot.clone()));
                slot
            }
        };
        let Some(expr) = expr else {
            self.def_use(to, to, Some(slot));
            return;
        };
        let within = std::mem::replace(&mut self.in_operand, true);
        match expr {
            // `n += v` reads `n`.
            Expr::Name(n) => self.name_read(n, Some(to), Some(slot), state),
            Expr::Attribute(a) if a.ctx == ExprContext::Store => {
                self.flow.attr_reads.insert(AttrRead {
                    attr: a.attr.to_string(),
                    via_self: self.is_self(&a.value, state),
                    offset: a.range().start().to_u32(),
                    consumer: Some(to.to_owned()),
                    slot: Some(slot.clone()),
                    receiver: self.receiver_class(&a.value, state),
                    given: self.is_given(&a.value, state),
                    like: None,
                });
                self.uses(&a.value, Some(to), Some(slot), state);
            }
            _ => self.uses(expr, Some(to), Some(slot), state),
        }
        self.in_operand = within;
    }

    fn uses_plain(
        &mut self,
        expr: &Expr,
        consumer: Option<&str>,
        slot: Option<String>,
        state: &State,
    ) {
        match expr {
            Expr::Name(n) => {
                if n.ctx == ExprContext::Load {
                    self.name_read(n, consumer, slot, state);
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
                self.call_ids.insert(expr.range(), id.clone());
                if self.record {
                    let at = expr.range().start().to_u32();
                    self.flow.calls_at.push((at, id.clone(), None));
                }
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
                if !self.in_operand {
                    self.note_named_args(call, &id);
                    if self.adding != Some(expr.range()) {
                        self.added_elsewhere(call, expr, state);
                    }
                    self.set_by_call(call, expr, state);
                }
                if let Some(n) = self.flow.nodes.get_mut(&id) {
                    n.args = arg_spans;
                }
                // Names given as arguments whose objects the callee may
                // write into (see `FunctionFlow::owned_args`).
                let named_args =
                    call.arguments
                        .args
                        .iter()
                        .enumerate()
                        .map(|(i, a)| (format!("args[{i}]"), a))
                        .chain(call.arguments.keywords.iter().filter_map(|k| {
                            k.arg.as_ref().map(|n| (format!("kw:{}", n.id), &k.value))
                        }))
                        .chain(match call.func.as_ref() {
                            Expr::Attribute(a) => Some(("receiver".to_owned(), a.value.as_ref())),
                            _ => None,
                        });
                for (slot, a) in named_args {
                    if let Expr::Name(n) = a
                        && let Some(param) = self.owned_arg(n.id.as_str(), state)
                    {
                        self.flow.owned_args.insert((id.clone(), slot), param);
                    } else if slot != "receiver" && fresh_kind(a).is_some() {
                        // `send({"cmd": c, **params})`: a new container only
                        // the callee holds.
                        self.flow.owned_args.insert((id.clone(), slot), None);
                    } else if let Some(o) = self.held_arg(a, state) {
                        self.flow.attr_args.insert((id.clone(), slot), o);
                    }
                }
                match call.func.as_ref() {
                    Expr::Attribute(a) => {
                        // The attribute may hold the function called
                        // (`self._on_done(x)` after `self._on_done = cb`).
                        self.flow.attr_reads.insert(AttrRead {
                            attr: a.attr.to_string(),
                            via_self: self.is_self(&a.value, state),
                            offset: a.range().start().to_u32(),
                            consumer: Some(id.clone()),
                            slot: Some("func".into()),
                            receiver: self.receiver_class(&a.value, state),
                            given: self.is_given(&a.value, state),
                            like: None,
                        });
                        self.uses(&a.value, Some(&id), Some("receiver".into()), state)
                    }
                    f => self.uses(f, Some(&id), Some("func".into()), state),
                }
                // A read by computed name (`vars(x)`, `getattr(x, name)`)
                // may read any attribute (see `self_attributes` in the
                // adapter).
                let read = get_call(call);
                if let Some((object, Expr::StringLiteral(name), _)) = read {
                    // `getattr(x, "attr", default)` reads `x.attr`.
                    self.flow.attr_reads.insert(AttrRead {
                        attr: name.value.to_str().to_owned(),
                        via_self: self.is_self(object, state),
                        offset: expr.range().start().to_u32(),
                        consumer: Some(id.clone()),
                        slot: None,
                        receiver: self.receiver_class(object, state),
                        given: self.is_given(object, state),
                        like: None,
                    });
                }
                let computed = match (call.func.as_ref(), read) {
                    (_, Some((_, Expr::StringLiteral(_), _))) => None,
                    (_, Some((object, name, _))) => {
                        let like = super::names::like(&self.module.ast.body, name);
                        Some((object, like))
                    }
                    (Expr::Name(f), _) if f.id.as_str() == "vars" => {
                        call.arguments.args.first().map(|a| (a, None))
                    }
                    _ => None,
                };
                if let Some((object, like)) = computed {
                    self.flow.attr_reads.insert(AttrRead {
                        attr: ANY_ATTRIBUTE.into(),
                        via_self: self.is_self(object, state),
                        offset: expr.range().start().to_u32(),
                        consumer: Some(id.clone()),
                        slot: None,
                        receiver: self.receiver_class(object, state),
                        given: self.is_given(object, state),
                        like,
                    });
                }
                if let Some((object, known)) = whole_object(call) {
                    let via_self = self.is_self(object, state);
                    let receiver = self.receiver_class(object, state);
                    if !known || via_self || receiver.is_some() {
                        self.flow.attr_reads.insert(AttrRead {
                            attr: WHOLE_OBJECT.into(),
                            via_self,
                            offset: expr.range().start().to_u32(),
                            consumer: Some(id.clone()),
                            slot: None,
                            receiver,
                            given: self.is_given(object, state),
                            like: None,
                        });
                    }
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
                let reads_only = matches!(call.func.as_ref(), Expr::Name(f)
                    if PURE_BUILTINS.contains(&f.id.as_str()) || f.id.as_str() == "super");
                if !reads_only
                    && call
                        .arguments
                        .args
                        .iter()
                        .chain(call.arguments.keywords.iter().map(|k| &k.value))
                        .any(|a| self.holds_self(a, state))
                {
                    self.flow.self_passed.insert(id.clone());
                }
                if let Some(c) = consumer {
                    self.def_use(&id, c, slot);
                }
            }
            // What a generator yields is what its caller gets.
            Expr::Yield(_) | Expr::YieldFrom(_) => {
                let is_yield = |n: AnyNodeRef<'_>| {
                    matches!(n, AnyNodeRef::ExprYield(_) | AnyNodeRef::ExprYieldFrom(_))
                };
                let path = self.path(expr.range(), &is_yield);
                let key = hash_of(ComparableExpr::from(expr));
                let range = expr.range();
                let id = self.node(
                    FlowKind::Return,
                    "ret",
                    path,
                    range,
                    "yield".into(),
                    key,
                    false,
                );
                match expr {
                    Expr::Yield(y) => {
                        if let Some(v) = &y.value {
                            self.uses(v, Some(&id), None, state);
                        }
                    }
                    Expr::YieldFrom(y) => self.uses(&y.value, Some(&id), None, state),
                    _ => {}
                }
            }
            Expr::Attribute(a) if a.ctx == ExprContext::Load => {
                self.flow.attr_reads.insert(AttrRead {
                    attr: a.attr.to_string(),
                    via_self: self.is_self(&a.value, state),
                    offset: a.range().start().to_u32(),
                    consumer: consumer.map(str::to_owned),
                    slot: slot.clone(),
                    receiver: self.receiver_class(&a.value, state),
                    given: self.is_given(&a.value, state),
                    like: None,
                });
                self.uses(&a.value, consumer, slot, state);
            }
            Expr::Lambda(l) if l.parameters.is_some() => {
                self.flow.incomplete.insert(APPROXIMATED.into());
                self.lambda(l, consumer, slot, state);
            }
            Expr::Lambda(l) => {
                self.flow.incomplete.insert(APPROXIMATED.into());
                let mut within = state.clone();
                self.bind_walrus_in(&l.body, &mut within);
                self.uses(&l.body, consumer, slot, &within);
            }
            Expr::ListComp(_) | Expr::SetComp(_) | Expr::DictComp(_) | Expr::Generator(_) => {
                self.flow.incomplete.insert(APPROXIMATED.into());
                let within = self.comprehension(expr, state);
                let state = within.as_ref().unwrap_or(state);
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

    /// Binds the targets of a comprehension that are given to a call in it
    /// (`[show(row) for row in rows]`). What else it reads of them goes to
    /// what reads the comprehension anyway.
    fn comprehension(&mut self, expr: &Expr, state: &State) -> Option<State> {
        let generators = generators_of(expr);
        let mut given = GivenNames::default();
        given.visit_expr(expr);
        let binds = |g: &ruff_python_ast::Comprehension| {
            let mut bound = Vec::new();
            target_names(&g.target, &mut bound);
            bound.iter().any(|n| given.names.contains(n))
        };
        let bound = generators.iter().any(binds);
        bound.then(|| self.in_comprehension(expr, state))
    }

    /// `state` with the names a comprehension binds.
    fn in_comprehension(&mut self, expr: &Expr, state: &State) -> State {
        let mut within = state.clone();
        for g in generators_of(expr) {
            let id = self.expr_node(&g.iter, self.snippet(g.target.range()));
            self.uses(&g.iter, Some(&id), None, &within);
            let mut bound = Vec::new();
            target_names(&g.target, &mut bound);
            for n in bound {
                within.remove(&kept_key(n));
                within.insert(n.to_owned(), BTreeSet::from([id.clone()]));
            }
        }
        within
    }

    /// A lambda with parameters: what its body reads goes to what reads the
    /// lambda, and the parameters get what its calls give them (see
    /// `lambda_links` in the adapter).
    fn lambda(
        &mut self,
        l: &ruff_python_ast::ExprLambda,
        consumer: Option<&str>,
        slot: Option<String>,
        state: &State,
    ) {
        let mut within = state.clone();
        let mut params: Vec<Param> = Vec::new();
        let Some(p) = &l.parameters else { return };
        let plain = |p: &'_ ruff_python_ast::ParameterWithDefault, kind| {
            (p.parameter.clone(), p.default.clone(), kind)
        };
        let positional = p.posonlyargs.iter().chain(&p.args);
        let all: Vec<_> = positional
            .map(|p| plain(p, ParamKind::Positional))
            .chain(
                p.vararg
                    .iter()
                    .map(|v| ((**v).clone(), None, ParamKind::VarArgs)),
            )
            .chain(
                p.kwonlyargs
                    .iter()
                    .map(|p| plain(p, ParamKind::KeywordOnly)),
            )
            .chain(
                p.kwarg
                    .iter()
                    .map(|v| ((**v).clone(), None, ParamKind::VarKwargs)),
            )
            .collect();
        for (p, default, kind) in all {
            let name = p.name.id.to_string();
            let is_param = |n: AnyNodeRef<'_>| matches!(n, AnyNodeRef::Parameter(_));
            let path = self.path(p.range(), &is_param);
            let id = self.node(
                FlowKind::Expression,
                "expr",
                path,
                p.range(),
                format!("lambda {name}"),
                hash_of(&name),
                false,
            );
            if let Some(d) = default {
                self.uses(&d, Some(&id), None, state);
            }
            within.remove(&kept_key(&name));
            within.insert(name.clone(), BTreeSet::from([id.clone()]));
            params.push((name, id, kind));
        }
        if let Some(c) = consumer {
            let key = (c.to_owned(), slot.clone(), l.range().start().to_u32());
            self.flow.lambdas.insert(key, params);
        }
        self.bind_walrus_in(&l.body, &mut within);
        self.uses(&l.body, consumer, slot, &within);
    }

    /// Bind the assignment expressions of a statement's own expressions
    /// (`if (m := pattern.match(s)):`), in evaluation order, before the
    /// statement reads them.
    fn bind_walrus(&mut self, stmt: &Stmt, state: &mut State) {
        for e in own_exprs(stmt) {
            self.bind_walrus_in(e, state);
        }
    }

    /// Bind the assignment expressions in one expression that is evaluated
    /// later than its statement's own expressions (an `elif` test, a case
    /// guard).
    fn bind_walrus_in(&mut self, expr: &Expr, state: &mut State) {
        let mut named = NamedExprs::default();
        named.visit_expr(expr);
        for (n, comprehensions) in named.found {
            let id = self.expr_node(&n.value, self.snippet(n.target.range()));
            let within = comprehensions
                .iter()
                .fold(state.clone(), |s, c| self.in_comprehension(c, &s));
            self.uses(&n.value, Some(&id), None, &within);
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

    /// `x.append(v)` inside an expression, or on an object the builder does
    /// not follow.
    fn added_elsewhere(&mut self, c: &ruff_python_ast::ExprCall, at: &Expr, state: &State) {
        let Some((_, values)) = added(c) else {
            return;
        };
        self.changed_elsewhere(&values, at, state);
    }

    fn changed_elsewhere(&mut self, values: &[&Expr], at: &Expr, state: &State) {
        // Without values only a condition matters (`if v: rows.clear()`).
        if values.is_empty() && self.guards.is_empty() {
            return;
        }
        let w = self.expr_node(at, self.snippet(at.range()));
        for v in values {
            self.uses(v, Some(&w), None, state);
        }
        self.written_by(at, &w);
        self.flow.added_escapes.insert(w);
    }

    /// A statement that changes the object `object` with what `reads` reads:
    /// a call (`rows.append(v)`) or `del rows[k]`.
    fn changes(&mut self, object: &Expr, reads: &[&Expr], at: &Expr, s: &mut State) {
        if reads.is_empty() && self.guards.is_empty() {
            return;
        }
        if let Some((attr, into, depth)) = self.held_by_self(object, s) {
            let w = self.expr_node(at, self.snippet(at.range()));
            for r in reads {
                self.uses(r, Some(&w), None, s);
            }
            self.written_by(at, &w);
            self.flow.self_writes.push(SelfWrite {
                attr,
                node: w,
                into,
                assigned: false,
                via_self: true,
                param: None,
                depth,
                receiver: self.first_param_class(),
            });
        } else if self.container_write(at, object, &[], reads, s) {
            let w = self.expr_node(at, self.snippet(at.range()));
            self.written_by(at, &w);
        } else if let Expr::Name(n) = object
            && (self.globals.contains(n.id.as_str())
                || (!s.contains_key(n.id.as_str())
                    && !self.flow.locals.contains(n.id.as_str())
                    && !self.outer.contains(n.id.as_str())))
        {
            // `CACHE.append(v)` on a module-level name.
            let w = self.expr_node(at, self.snippet(at.range()));
            for r in reads {
                self.uses(r, Some(&w), None, s);
            }
            self.written_by(at, &w);
            self.flow.global_writes.push(GlobalWrite {
                name: n.id.to_string(),
                node: w,
                rebind: false,
                fresh: false,
                assigned: false,
                depth: 0,
            });
        } else {
            self.changed_elsewhere(reads, at, s);
        }
    }

    /// The parameter of the `__getattr__(name)` of a module.
    fn module_getattr(&self) -> Option<&'a str> {
        let AnyNodeRef::StmtFunctionDef(f) = self.root else {
            return None;
        };
        let mut params = f.parameters.iter_non_variadic_params();
        match (f.name.id.as_str(), params.next(), params.next()) {
            ("__getattr__", Some(p), None) => Some(p.name().id.as_str()),
            _ => None,
        }
    }

    /// `globals()[name] = value` in the `__getattr__(name)` of a module: the
    /// next reads of the name get what this one gives.
    fn keeps_own_answer(&self, target: &Expr) -> bool {
        let Expr::Subscript(s) = target else {
            return false;
        };
        matches!(s.value.as_ref(), Expr::Call(c) if c.arguments.is_empty()
            && matches!(c.func.as_ref(), Expr::Name(f) if f.id.as_str() == "globals"))
            && self.module_getattr().is_some()
            && self.module_getattr() == s.slice.as_name_expr().map(|n| n.id.as_str())
    }

    /// `setattr(x, "rate", v)`: as `x.rate = v`; by a computed name, a
    /// write to follow through the references to the object.
    fn set_by_call(&mut self, c: &ruff_python_ast::ExprCall, at: &Expr, state: &State) {
        let Some([object, name, value]) = set_call(c) else {
            return;
        };
        let w = if self.keeps_attribute(at.range()) {
            self.kept_node(at)
        } else {
            let w = self.expr_node(at, self.snippet(at.range()));
            self.uses(value, Some(&w), None, state);
            w
        };
        self.written_by(at, &w);
        if self.module_getattr().is_some()
            && self.module_getattr() == name.as_name_expr().map(|n| n.id.as_str())
            && matches!(object, Expr::Subscript(s) if matches!(s.value.as_ref(),
                Expr::Attribute(a) if a.attr.as_str() == "modules"))
        {
            return;
        }
        let Expr::StringLiteral(attr) = name else {
            self.uses(name, Some(&w), None, state);
            self.flow.incomplete.insert(ATTRIBUTE_WRITE.into());
            self.flow.escapes.insert(w.clone());
            self.other_escapes.insert(w);
            return;
        };
        let own = self.is_self(object, state) || is_super(object);
        self.flow.self_writes.push(SelfWrite {
            attr: attr.value.to_str().to_owned(),
            node: w,
            into: WriteInto::Attribute,
            assigned: true,
            via_self: own,
            param: match object {
                Expr::Name(n) if !own => self.param_object(n.id.as_str(), state),
                _ => None,
            },
            depth: 0,
            receiver: match own {
                true => self.first_param_class(),
                false => self.receiver_class(object, state),
            },
        });
    }

    /// `rows += [v]`, `d |= {k: v}`: a write into the object of the name.
    fn extended(&mut self, a: &ruff_python_ast::StmtAugAssign, node: &str, state: &State) {
        use ruff_python_ast::Operator;
        let Expr::Name(n) = a.target.as_ref() else {
            return;
        };
        let name = n.id.as_str();
        let container = match a.value.as_ref() {
            Expr::Name(v) => self.container_kind(v.id.as_str(), state).is_some(),
            v => fresh_kind(v).is_some(),
        };
        use Operator::{Add, BitAnd, BitOr, BitXor, Sub};
        if !container || !matches!(a.op, Add | BitOr | Sub | BitAnd | BitXor) {
            return;
        }
        if let Some(kind) = self.own_container(name, state) {
            self.containers.insert(node.to_owned(), kind);
        }
        if let Some(p) = self.param_object(name, state) {
            self.flow.param_writes.push((node.to_owned(), p.clone()));
            self.flow.added_writes.insert(node.to_owned());
            self.param_of.insert(node.to_owned(), p);
        } else if self.own_container(name, state).is_none() && self.flow.locals.contains(name) {
            self.flow.added_escapes.insert(node.to_owned());
        }
    }

    /// Notes the write a call makes into the object of its method.
    fn written_by(&mut self, call: &Expr, node: &str) {
        if self.record {
            self.flow.written.push((node.to_owned(), call.range()));
        }
    }

    /// Arguments that may name a function, and displays (see
    /// `FunctionFlow::named_args`).
    fn note_named_args(&mut self, call: &ruff_python_ast::ExprCall, id: &str) {
        let positional = call.arguments.args.iter().enumerate();
        let keywords = call.arguments.keywords.iter();
        let args = positional
            .map(|(i, a)| (format!("args[{i}]"), a))
            .chain(keywords.filter_map(|k| Some((format!("kw:{}", k.arg.as_ref()?.id), &k.value))));
        for (slot, a) in args {
            let key = (id.to_owned(), slot);
            match a {
                Expr::Name(_) | Expr::Attribute(_) if dotted(a) => {
                    let text = self.module.text[a.range()].to_owned();
                    self.flow.named_args.insert(key, text);
                }
                Expr::Tuple(_) | Expr::List(_) | Expr::Dict(_) => {
                    self.flow.packed_args.insert(key);
                }
                _ => {}
            }
        }
        for a in handed_args(call) {
            let method = match (a.method, a.value) {
                (Some(m), _) => Some(m.to_owned()),
                (_, Expr::Attribute(a)) => Some(super::privates::written(&a.attr).to_owned()),
                _ => None,
            };
            let key = (id.to_owned(), a.slot);
            self.flow.held_args.insert(key, (method, a.called));
        }
    }

    /// Notes what gives the names used by nested code their values.
    fn note_captured(&mut self, state: &State) {
        for name in &self.captured {
            let Some(defs) = state.get(name) else {
                continue;
            };
            let known = self.flow.captured_defs.entry(name.clone()).or_default();
            for d in defs {
                if !known.contains(d) {
                    known.insert(d.clone());
                }
            }
        }
    }

    /// The call or target in a `__setattr__` keeps the value under the name
    /// of the attribute.
    fn keeps_attribute(&self, at: TextRange) -> bool {
        self.hook.as_ref().is_some_and(|h| h.own.contains(&at))
    }

    /// The node of a write in a `__setattr__` that keeps the value: that is
    /// followed from where the attribute is set, and so are the tests of it.
    /// Here only what else decides whether and where it is kept.
    fn kept_node(&mut self, at: &Expr) -> String {
        let label = self.snippet(at.range());
        self.kept_guard(|b| b.expr_node(at, label))
    }

    /// Makes a node guarded by what a test decides by besides the value.
    fn kept_guard(&mut self, make: impl FnOnce(&mut Self) -> String) -> String {
        let other = self.guards.last().and_then(|g| self.keep_tests.get(g));
        let Some(other) = other.cloned() else {
            return make(self);
        };
        let guard = self.guards.pop();
        self.guards.push(other);
        let made = make(self);
        self.guards.pop();
        self.guards.extend(guard);
        made
    }

    /// Notes what a test in a `__setattr__` decides by besides the value.
    fn note_keep_test(&mut self, test: &Expr, cond: &str, state: &State) {
        let looks =
            |h: &super::hooks::Setter| h.looks.iter().any(|r| test.range().contains_range(*r));
        if !self.hook.as_ref().is_some_and(looks) {
            return;
        }
        let path = self.path(test.range(), &|_| true);
        let key = hash_of(ComparableExpr::from(test));
        let kind = FlowKind::Condition;
        let node =
            self.kept_guard(|b| b.node(kind, "keep", path, test.range(), "if".into(), key, false));
        for e in super::hooks::looked_at(test) {
            let looks = |h: &super::hooks::Setter| h.looks.contains(&e.range());
            if !self.hook.as_ref().is_some_and(looks) {
                self.uses(e, Some(&node), None, state);
            }
        }
        self.keep_tests.insert(cond.to_owned(), node);
    }

    /// Bind assignment targets to the node that produced the value.
    fn bind(&mut self, target: &Expr, node: &str, state: &mut State) {
        if self.keeps_attribute(target.range()) {
            // As in `set_by_call`.
            let w = self.kept_node(target);
            self.uses(target, Some(&w), None, state);
            self.flow.incomplete.insert(ATTRIBUTE_WRITE.into());
            self.flow.escapes.insert(w.clone());
            self.other_escapes.insert(w);
            return;
        }
        if self.record {
            self.flow.written.push((node.to_owned(), target.range()));
        }
        if !self.sites.is_empty() && self.sites.contains(&target.range()) {
            let at = target.range();
            let (object, key) = match target {
                Expr::Attribute(a) => (Some(a.value.as_ref()), None),
                Expr::Subscript(s) => (Some(s.value.as_ref()), Some(s.slice.as_ref())),
                _ => (None, None),
            };
            for (part, e) in [(Part::Left, object), (Part::Right, key)] {
                if e.is_some() {
                    self.operand(at, node, part, e, state);
                }
            }
            // `a, b = rows` goes through `rows`.
            let part = match object {
                Some(_) => Part::Value,
                None => Part::Whole,
            };
            self.operand(at, node, part, None, state);
        }
        match target {
            Expr::Name(n) => {
                if self.globals.contains(n.id.as_str()) {
                    // Followed to the reads of the name, or an escape (see
                    // `global_links` in the adapter).
                    self.flow.global_writes.push(GlobalWrite {
                        name: n.id.to_string(),
                        node: node.to_owned(),
                        rebind: true,
                        fresh: self.containers.get(node) == Some(&Fresh::Builtin)
                            || self.literals.contains(node),
                        assigned: true,
                        depth: 0,
                    });
                } else if self.outer.contains(n.id.as_str()) {
                    // Followed to the reads of the name in the function
                    // that binds it, or an escape (see `nonlocal_links` in
                    // the adapter).
                    self.flow
                        .nonlocal_writes
                        .push((n.id.to_string(), node.to_owned()));
                }
                state.insert(n.id.to_string(), BTreeSet::from([node.to_owned()]));
                state.remove(&kept_key(n.id.as_str()));
            }
            Expr::Tuple(t) => t.elts.iter().for_each(|e| self.bind(e, node, state)),
            Expr::List(l) => l.elts.iter().for_each(|e| self.bind(e, node, state)),
            Expr::Starred(s) => self.bind(&s.value, node, state),
            Expr::Attribute(_) | Expr::Subscript(_) => {
                // The written object is read to perform the write.
                self.uses(target, None, None, state);
                if let Some((attr, into, depth)) = self.self_target(target, state) {
                    // Whether it escapes is decided with the class (see
                    // `self_attributes` in the adapter).
                    self.flow.self_writes.push(SelfWrite {
                        attr,
                        node: node.to_owned(),
                        into,
                        assigned: true,
                        via_self: true,
                        param: None,
                        depth,
                        receiver: self.first_param_class(),
                    });
                    return;
                }
                let (object, key) = match target {
                    Expr::Subscript(s) => (s.value.as_ref(), Some(s.slice.as_ref())),
                    Expr::Attribute(a) => (a.value.as_ref(), None),
                    _ => unreachable!(),
                };
                let values = [node.to_owned()];
                let reads: Vec<&Expr> = key.into_iter().collect();
                // `d[a][b] = v` into a container the function made: followed
                // like a write into it when no other code may hold the object
                // in it (see `sharing`).
                let local_nested = matches!(target, Expr::Subscript(_))
                    && match (base_name(object), name_chain(object)) {
                        (Some((name, false)), Some((_, depth))) => {
                            self.own_container(name, state).is_some()
                                && self.params_of(name, state).is_empty()
                                && self.items.local_ok(name, depth)
                        }
                        _ => false,
                    };
                // `for row in rows: row[k] = v`: as `rows[i][k] = v`.
                let loop_item = matches!(target, Expr::Subscript(_))
                    .then(|| self.loop_item(object, state))
                    .flatten();
                if let Some((rows, alias)) = &loop_item {
                    let w = self.expr_node(target, self.snippet(target.range()));
                    self.def_use(node, &w, None);
                    for r in &reads {
                        self.uses(r, Some(&w), None, state);
                    }
                    if let Some(k) = self.own_container(rows, state) {
                        self.containers.insert(w.clone(), k);
                    }
                    self.item_alias.insert(w.clone(), alias.clone());
                    let row = base_name(object).map(|(n, _)| n.to_owned());
                    for n in std::iter::once(rows.as_str()).chain(row.as_deref()) {
                        if let Some(defs) = state.get_mut(n) {
                            defs.insert(w.clone());
                        }
                    }
                }
                if loop_item.is_none()
                    && !self.container_write(target, object, &values, &reads, state)
                    && !local_nested
                {
                    // An attribute of another object (`state.total = v`), or
                    // the object one holds (`cfg.items[k] = v`) or an object
                    // in it (`cfg.items[k][j] = v`): whether the reads of the
                    // attribute by name are all its readers is decided with
                    // the whole code (see `self_attributes` in the adapter).
                    let mut via_self = false;
                    let named = match target {
                        Expr::Attribute(a) => Some((a.attr.to_string(), WriteInto::Attribute, 0)),
                        Expr::Subscript(s) => match self.attr_chain(&s.value, state) {
                            Some((attr, through_self, depth, alias)) => {
                                via_self = through_self;
                                // `info = im.info; info[k] = v`: as
                                // `im.info[k] = v`, and later reads of the
                                // name see it too.
                                if let Some((name, alias_depth)) = alias {
                                    let w = self.expr_node(target, self.snippet(target.range()));
                                    self.def_use(node, &w, None);
                                    self.attr_alias.insert(
                                        w.clone(),
                                        (attr.clone(), through_self, alias_depth),
                                    );
                                    if let Some(defs) = state.get_mut(name) {
                                        defs.insert(w);
                                    }
                                }
                                let into = if depth == 0 {
                                    WriteInto::Object
                                } else {
                                    WriteInto::Nested
                                };
                                Some((attr, into, depth))
                            }
                            None => None,
                        },
                        _ => None,
                    };
                    // `row.status = v` on a parameter `row`.
                    let param = match target {
                        Expr::Attribute(a) => match a.value.as_ref() {
                            Expr::Name(n) => self.param_object(n.id.as_str(), state),
                            _ => None,
                        },
                        _ => None,
                    };
                    // `CACHE[k] = v` (or `CACHE[k][j] = v`) on a module-level
                    // name.
                    let global = match target {
                        Expr::Subscript(s) => match name_chain(&s.value) {
                            Some((n, depth))
                                if named.is_none()
                                    && (self.globals.contains(n)
                                        || (state.get(n).is_none()
                                            && !self.flow.locals.contains(n)
                                            && !self.outer.contains(n))) =>
                            {
                                Some((n.to_owned(), depth))
                            }
                            _ => None,
                        },
                        _ => None,
                    };
                    // `x.total = v` or `x.items[k] = v` on an instance of a
                    // known class.
                    let receiver = match target {
                        Expr::Attribute(a) => self.receiver_class(&a.value, state),
                        Expr::Subscript(s) if !via_self => match s.value.as_ref() {
                            Expr::Attribute(a) => self.receiver_class(&a.value, state),
                            _ => None,
                        },
                        _ => None,
                    };
                    match (named, global) {
                        (Some((attr, into, depth)), _) => self.flow.self_writes.push(SelfWrite {
                            attr,
                            node: node.to_owned(),
                            into,
                            assigned: true,
                            via_self,
                            param,
                            depth,
                            receiver,
                        }),
                        (None, Some((name, depth))) => {
                            let w = self.expr_node(target, self.snippet(target.range()));
                            self.def_use(node, &w, None);
                            if let Some(k) = key {
                                self.uses(k, Some(&w), None, state);
                            }
                            self.flow.global_writes.push(GlobalWrite {
                                name,
                                node: w,
                                rebind: false,
                                fresh: false,
                                assigned: true,
                                depth,
                            });
                        }
                        (None, None) if self.keeps_own_answer(target) => {}
                        (None, None) => {
                            self.flow.incomplete.insert(ATTRIBUTE_WRITE.into());
                            self.flow.escapes.insert(node.to_owned());
                            self.other_escapes.insert(node.to_owned());
                        }
                    }
                }
            }
            _ => {
                self.flow
                    .incomplete
                    .insert("unsupported assignment target".into());
            }
        }
    }

    /// `e` is the function's first parameter, not rebound.
    fn is_self(&self, e: &Expr, state: &State) -> bool {
        let Expr::Name(n) = e else { return false };
        let Some((first, id, kind)) = self.flow.params.first() else {
            return false;
        };
        *kind == ParamKind::Positional
            && n.id.as_str() == first
            && state
                .get(first)
                .is_some_and(|d| d.len() == 1 && d.contains(id))
    }

    /// The class (as written) of the instance `e` gives, when it is a name
    /// every definition of which here holds an instance of that class.
    fn receiver_class(&self, e: &Expr, state: &State) -> Option<String> {
        let Expr::Name(n) = e else { return None };
        if self.outer.contains(n.id.as_str()) {
            return None;
        }
        let mut found: Option<&String> = None;
        for d in state.get(n.id.as_str())? {
            let t = self.types.get(d)?;
            match found {
                Some(f) if f != t => return None,
                _ => found = Some(t),
            }
        }
        found.cloned()
    }

    /// A name that holds what parameters of the function give.
    fn is_given(&self, e: &Expr, state: &State) -> bool {
        let Expr::Name(n) = e else { return false };
        let defs = state.get(n.id.as_str());
        defs.is_some_and(|ds| {
            let node = |d| self.flow.nodes.get(d).map(|n| n.kind);
            ds.iter().all(|d| node(d) == Some(FlowKind::Parameter))
        })
    }

    /// `row` (or `row[k]`) where every definition of `row` is the target
    /// of a loop over a container the function made and no other code
    /// holds (`for row in rows`): the container's name and the alias.
    fn loop_item(&self, object: &Expr, state: &State) -> Option<(String, (String, usize))> {
        let (name, depth) = name_chain(object)?;
        if self.outer.contains(name) || self.captured.contains(name) {
            return None;
        }
        let mut found: Option<&(String, usize)> = None;
        for d in state.get(name)? {
            let a = self.item_alias.get(d)?;
            match found {
                Some(f) if f != a => return None,
                _ => found = Some(a),
            }
        }
        let (rows, d) = found?;
        (rows != name
            && self.own_container(rows, state).is_some()
            && self.params_of(rows, state).is_empty()
            && self.items.loop_item_ok(rows, d + depth))
        .then(|| (rows.clone(), (rows.clone(), *d)))
    }

    /// The class (as written) the first parameter is annotated with
    /// (`def update(m: Meter, n)`): for writes through it (see `is_self`).
    fn first_param_class(&self) -> Option<String> {
        let (_, id, _) = self.flow.params.first()?;
        self.types.get(id).cloned()
    }

    /// `e` is the first parameter, or a display or starred value with it.
    fn holds_self(&self, e: &Expr, state: &State) -> bool {
        match e {
            Expr::Starred(s) => self.holds_self(&s.value, state),
            Expr::Tuple(t) => t.elts.iter().any(|e| self.holds_self(e, state)),
            Expr::List(l) => l.elts.iter().any(|e| self.holds_self(e, state)),
            Expr::Set(l) => l.elts.iter().any(|e| self.holds_self(e, state)),
            Expr::Dict(d) => d.items.iter().any(|i| self.holds_self(&i.value, state)),
            e => self.is_self(e, state),
        }
    }

    /// The attribute of the first parameter a write target writes into
    /// (`self.total`) or through (`self.items[k]`), and how.
    fn self_target(&self, target: &Expr, state: &State) -> Option<(String, WriteInto, usize)> {
        match target {
            Expr::Attribute(a) if self.is_self(&a.value, state) => {
                Some((a.attr.to_string(), WriteInto::Attribute, 0))
            }
            Expr::Attribute(a) => self.held_by_self(&a.value, state),
            Expr::Subscript(s) => self.held_by_self(&s.value, state),
            _ => None,
        }
    }

    /// The same of a write into `object`.
    fn held_by_self(&self, mut object: &Expr, state: &State) -> Option<(String, WriteInto, usize)> {
        let mut into = WriteInto::Object;
        let mut depth = 0;
        loop {
            match object {
                Expr::Attribute(a) if self.is_self(&a.value, state) => {
                    return Some((a.attr.to_string(), into, depth));
                }
                Expr::Attribute(a) => object = &a.value,
                Expr::Subscript(s) => object = &s.value,
                Expr::Call(c) => match c.func.as_ref() {
                    Expr::Attribute(a) if matches!(a.attr.as_str(), "setdefault" | "get") => {
                        object = &a.value
                    }
                    _ => return None,
                },
                _ => return None,
            }
            into = WriteInto::Nested;
            depth += 1;
        }
    }

    /// The kind of container `name` holds here, if every definition of it
    /// that reaches is a container made in this function and no reference
    /// to it may have been kept elsewhere.
    fn own_container(&self, name: &str, state: &State) -> Option<Fresh> {
        if state.contains_key(&kept_key(name)) {
            return None;
        }
        self.container_kind(name, state)
    }

    /// The same, whether or not a reference may have been kept.
    fn container_kind(&self, name: &str, state: &State) -> Option<Fresh> {
        if self.outer.contains(name) || self.captured.contains(name) {
            return None;
        }
        let defs = state.get(name)?;
        let mut kind = None;
        for d in defs {
            match self.containers.get(d)? {
                Fresh::Array => kind = Some(Fresh::Array),
                Fresh::Builtin => {
                    kind.get_or_insert(Fresh::Builtin);
                }
            }
        }
        kind
    }

    /// The calls whose results `name` holds, when it holds only what calls
    /// returned (and nothing kept it since): the container is new if each
    /// call returns a new one (see `FunctionFlow::held_writes`).
    fn call_held(&self, name: &str, state: &State) -> Option<BTreeSet<String>> {
        if state.contains_key(&kept_key(name)) {
            return None;
        }
        self.calls_held(name, state)
    }

    /// The same, whether or not a reference may have been kept.
    fn calls_held(&self, name: &str, state: &State) -> Option<BTreeSet<String>> {
        if self.outer.contains(name) || self.captured.contains(name) {
            return None;
        }
        let mut calls = BTreeSet::new();
        for d in state.get(name)? {
            calls.extend(self.held.get(d)?.iter().cloned());
        }
        (!calls.is_empty()).then_some(calls)
    }

    /// `info = im.info`: the name holds what the attribute holds (see
    /// `attr_alias`).
    fn note_attr_alias(&mut self, value: &Expr, node: &str, state: &State) {
        // `state = self.states[m]`, `rows = cfg.rows.setdefault(k, [])`: an
        // object in what the attribute holds.
        let chain = matches!(value, Expr::Attribute(_) | Expr::Subscript(_))
            || matches!(value, Expr::Call(c) if matches!(c.func.as_ref(),
                Expr::Attribute(a) if matches!(a.attr.as_str(), "setdefault" | "get")));
        if !chain {
            return;
        }
        if let Some((attr, via_self, depth, _)) = self.attr_chain(value, state) {
            // A name bound to another name's alias is one itself (above);
            // only chains through an attribute here.
            if !matches!(value, Expr::Name(_)) {
                self.attr_alias
                    .insert(node.to_owned(), (attr, via_self, depth));
            }
        }
    }

    /// The attribute whose object `object` is or is in, whether through the
    /// first parameter, how deep in it, and the name the chain starts from
    /// when it is bound to an object in an attribute (see `attr_alias`),
    /// with that name's depth: `self.items[k]` gives `items`, 1;
    /// `state[k]` after `state = self.states[m]` gives `states`, 2.
    #[allow(clippy::type_complexity)]
    fn attr_chain<'e>(
        &self,
        object: &'e Expr,
        state: &State,
    ) -> Option<(String, bool, usize, Option<(&'e str, usize)>)> {
        let mut e = object;
        let mut depth = 0;
        loop {
            match e {
                Expr::Attribute(a) => {
                    return Some((
                        a.attr.to_string(),
                        self.is_self(&a.value, state),
                        depth,
                        None,
                    ));
                }
                Expr::Name(n) => {
                    let (attr, via_self, d) = self.alias_of(n.id.as_str(), state)?;
                    return Some((attr, via_self, d + depth, Some((n.id.as_str(), d))));
                }
                Expr::Subscript(s) => e = &s.value,
                Expr::Call(c) => match c.func.as_ref() {
                    Expr::Attribute(a) if matches!(a.attr.as_str(), "setdefault" | "get") => {
                        e = &a.value
                    }
                    _ => return None,
                },
                _ => return None,
            }
            depth += 1;
        }
    }

    /// The attribute every definition of `name` here holds the object of
    /// or an object in (see `attr_alias`), whether through the first
    /// parameter, and how deep.
    fn alias_of(&self, name: &str, state: &State) -> Option<(String, bool, usize)> {
        if self.outer.contains(name) || self.captured.contains(name) {
            return None;
        }
        let defs = state.get(name)?;
        let mut found: Option<(String, bool, usize)> = None;
        for d in defs {
            let a = self.attr_alias.get(d)?;
            match &found {
                None => found = Some(a.clone()),
                Some(f) if f == a => {}
                Some(_) => return None,
            }
        }
        found
    }

    /// `node` holds what the call `value` returns (`d = f(x)`,
    /// `d = await f(x)`).
    fn hold_call_result(&mut self, value: &Expr, node: &str) {
        if fresh_kind(value).is_some() {
            return;
        }
        let call = match value {
            Expr::Await(a) => a.value.as_ref(),
            v => v,
        };
        if let Expr::Call(_) = call
            && let Some(c) = self.call_ids.get(&call.range())
        {
            self.held
                .insert(node.to_owned(), BTreeSet::from([c.clone()]));
        }
    }

    /// Whether what a `return` gives is new (see
    /// `FunctionFlow::fresh_return`).
    fn note_return(&mut self, value: Option<&Expr>, state: &State) {
        if self.flow.fresh_return.is_none() {
            return;
        }
        let mut calls = BTreeSet::new();
        let mut ranges = Vec::new();
        if value.is_none_or(|v| self.fresh_value(v, state, &mut calls, &mut ranges)) {
            if let Some(c) = self.flow.fresh_return.as_mut() {
                c.extend(calls);
            }
            self.returned_calls.extend(ranges);
        } else {
            self.flow.fresh_return = None;
        }
    }

    /// `e` is `None` or a dict, list or set no other code holds, given
    /// that the calls added to `calls` (nodes) and `ranges` (made by the
    /// statement) return one too.
    fn fresh_value(
        &self,
        e: &Expr,
        state: &State,
        calls: &mut BTreeSet<String>,
        ranges: &mut Vec<TextRange>,
    ) -> bool {
        match e {
            Expr::NoneLiteral(_) => true,
            Expr::If(i) => {
                self.fresh_value(&i.body, state, calls, ranges)
                    && self.fresh_value(&i.orelse, state, calls, ranges)
            }
            Expr::Name(n) => {
                let name = n.id.as_str();
                if !self.params_of(name, state).is_empty() {
                    return false;
                }
                if self.own_container(name, state) == Some(Fresh::Builtin) {
                    return true;
                }
                match self.call_held(name, state) {
                    Some(c) => {
                        calls.extend(c);
                        true
                    }
                    None => false,
                }
            }
            e if fresh_kind(e).is_some() => fresh_kind(e) == Some(Fresh::Builtin),
            Expr::Call(_) => {
                ranges.push(e.range());
                true
            }
            Expr::Await(a) if matches!(a.value.as_ref(), Expr::Call(_)) => {
                ranges.push(a.value.range());
                true
            }
            _ => false,
        }
    }

    /// Why a use of a container of kind `kind` may keep a reference to it:
    /// `KEPT_ELSEWHERE`, or the call it is given to (see `call_cause`).
    fn kept_cause(&self, u: Use<'_>, kind: Fresh) -> Option<String> {
        let elsewhere = || Some(KEPT_ELSEWHERE.to_owned());
        match (u, kind) {
            (Use::Keep, _) => elsewhere(),
            (Use::Arg(a), _) => Some(self.call_cause(a)),
            (Use::Item, k) => (k == Fresh::Array).then(|| KEPT_ELSEWHERE.to_owned()),
            (Use::Method(m, consumed, a), Fresh::Builtin) => (!(BUILTIN_SAFE.contains(&m)
                || (consumed && VIEWS.contains(&m))))
            .then(|| self.call_cause(a)),
            (Use::Method(m, _, a), Fresh::Array) => {
                (!ARRAY_SAFE.contains(&m)).then(|| self.call_cause(a))
            }
            (Use::Attr(a), Fresh::Array) => (!matches!(a, "shape" | "dtype" | "size" | "ndim"))
                .then(|| KEPT_ELSEWHERE.to_owned()),
            (Use::Attr(_), Fresh::Builtin) => elsewhere(),
        }
    }

    /// `call id\tslot\tawaited` of a call argument: the call node of the
    /// call (see `Builder::node`).
    fn call_cause(&self, a: CallArg<'_>) -> String {
        let path = self.path(a.call, &|n| matches!(n, AnyNodeRef::ExprCall(_)));
        format!(
            "{}:call:{}@{path}\t{}\t{}",
            self.prefix,
            self.symbol,
            a.slot.name(),
            u8::from(a.awaited)
        )
    }

    /// Mark the names whose container a reference may now be kept to, with
    /// why (see `kept_cause`).
    fn mark_kept(&mut self, uses: Vec<(&str, Use<'_>)>, state: &mut State) {
        for (name, u) in uses {
            let Some(kind) = self
                .container_kind(name, state)
                .or_else(|| self.calls_held(name, state).map(|_| Fresh::Builtin))
            else {
                continue;
            };
            if let Some(cause) = self.kept_cause(u, kind) {
                let key = kept_key(name);
                if !state.contains_key(&key) {
                    self.marked_now.insert(key.clone());
                }
                state.entry(key).or_default().insert(cause);
            }
        }
    }

    /// For each parameter, the calls it is given to when only they may keep
    /// a reference to its object (see `FunctionFlow::param_keeps`): every
    /// other use reads it (items, attributes, methods that keep nothing,
    /// iteration, builtins). A generator holds its arguments.
    fn param_keeps(&self, def: &StmtFunctionDef) -> Vec<(String, Option<BTreeSet<String>>)> {
        use ruff_python_ast::statement_visitor::{StatementVisitor, walk_stmt};
        struct Uses<'s>(Vec<(&'s str, Use<'s>)>);
        impl<'s> StatementVisitor<'s> for Uses<'s> {
            fn visit_stmt(&mut self, stmt: &'s Stmt) {
                statement_uses(stmt, &mut self.0);
                match stmt {
                    // Their bodies run elsewhere: names they use are
                    // captured (see `Builder::captured`).
                    Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {}
                    Stmt::Match(m) => {
                        for case in &m.cases {
                            if let Some(g) = &case.guard {
                                name_uses(g, Ctx::Test, &mut self.0);
                            }
                            self.visit_body(&case.body);
                        }
                    }
                    _ => walk_stmt(self, stmt),
                }
            }
        }
        let generator = super::eval::is_generator(&def.body);
        let mut uses = Uses(Vec::new());
        uses.visit_body(&def.body);
        self.flow
            .params
            .iter()
            .map(|(name, id, kind)| {
                let mut calls = Some(BTreeSet::new());
                if generator
                    || matches!(kind, ParamKind::VarArgs | ParamKind::VarKwargs)
                    || self.captured.contains(name)
                    || self.outer.contains(name)
                {
                    calls = None;
                }
                for (_, u) in uses.0.iter().filter(|(n, _)| n == name) {
                    let Some(c) = calls.as_mut() else { break };
                    // An attribute read gives the attribute's object.
                    if matches!(u, Use::Attr(_)) {
                        continue;
                    }
                    match self.kept_cause(*u, Fresh::Builtin) {
                        Some(k) if k == KEPT_ELSEWHERE => calls = None,
                        Some(k) => {
                            c.insert(k);
                        }
                        None => {}
                    }
                }
                (id.clone(), calls)
            })
            .collect()
    }

    /// The calls (see `call_cause`) a reference to what `name` holds was
    /// given to, when it was kept only by them.
    fn kept_by_calls(&self, name: &str, state: &State) -> Option<BTreeSet<String>> {
        let causes = state.get(&kept_key(name))?;
        (!causes.is_empty() && !causes.contains(KEPT_ELSEWHERE)).then(|| causes.clone())
    }

    /// Mark what a statement's own expressions may keep references to,
    /// before it runs (see `own_container`).
    fn mark_statement(&mut self, stmt: &Stmt, state: &mut State) {
        self.marked_now.clear();
        let mut uses = Vec::new();
        statement_uses(stmt, &mut uses);
        self.mark_kept(uses, state);
    }

    /// A write into the object `object` (an item or attribute store at
    /// `at`, or a method call `at` that adds values). When the object is,
    /// or is reached through, a container made here that no reference to
    /// may have been kept (see `own_container`), the later uses of its name
    /// see `values` and what `reads` reads (a weak update). Returns whether
    /// the write is followed completely: into that container itself, not
    /// into an object in it, which may be held elsewhere. Any other object
    /// may be held elsewhere too: the write is left to the caller (an
    /// escape, or nothing for a method call).
    fn container_write(
        &mut self,
        at: &Expr,
        object: &Expr,
        values: &[String],
        reads: &[&Expr],
        state: &mut State,
    ) -> bool {
        let Some((name, direct)) = base_name(object) else {
            return false;
        };
        if self.outer.contains(name) || matches!(name, "self" | "cls") {
            return false;
        }
        // Not a call or `del rows[k]`.
        let assigned = match at {
            Expr::Subscript(s) => s.ctx != ExprContext::Del,
            at => !matches!(at, Expr::Call(_)),
        };
        // `f(d); d[k] = v`: a container a reference to which was given only
        // to calls is followed as one made here, and an escape unless no
        // callee keeps it (see `FunctionFlow::kept_escapes`).
        let kept_by = (direct && matches!(at, Expr::Subscript(_)) && !values.is_empty())
            .then(|| self.kept_by_calls(name, state))
            .flatten();
        let unkept = kept_by.is_some();
        // A container made here, or what a call returned: followed as one
        // made here, an escape unless the call returns a new container.
        let own = self
            .own_container(name, state)
            .or_else(|| unkept.then(|| self.container_kind(name, state)).flatten());
        let (kind, held) = match own {
            Some(k) => (k, None),
            // An attribute of it is followed by name (see `SelfWrite`).
            None => match self
                .call_held(name, state)
                .or_else(|| unkept.then(|| self.calls_held(name, state)).flatten())
            {
                Some(calls) if !matches!(at, Expr::Attribute(_)) => (Fresh::Builtin, Some(calls)),
                _ => return false,
            },
        };
        // The object of a parameter: an attribute written into it is
        // followed by its name (see `SelfWrite::param`), and an object one
        // of several parameters may give is not followed.
        let params = self.params_of(name, state);
        if !params.is_empty() && (params.len() > 1 || matches!(at, Expr::Attribute(_))) {
            return false;
        }
        let w = self.expr_node(at, self.snippet(at.range()));
        for v in values {
            self.def_use(v, &w, None);
        }
        for r in reads {
            self.uses(r, Some(&w), None, state);
        }
        match held {
            None => {
                self.containers.insert(w.clone(), kind);
            }
            Some(calls) => {
                if direct && !assigned {
                    self.flow.added_escapes.insert(w.clone());
                } else if direct {
                    self.flow.held_writes.push(HeldWrite {
                        write: w.clone(),
                        values: values.to_vec(),
                        calls: calls.clone(),
                    });
                }
                self.held.insert(w.clone(), calls);
            }
        }
        if let Some(p) = params.into_iter().next() {
            if direct {
                self.flow.param_writes.push((w.clone(), p.clone()));
                if !assigned {
                    self.flow.added_writes.insert(w.clone());
                }
            }
            self.param_of.insert(w.clone(), p);
        }
        if let Some(calls) = kept_by {
            self.flow.incomplete.insert(ATTRIBUTE_WRITE.into());
            for v in values {
                self.flow.escapes.insert(v.clone());
                self.flow
                    .kept_escapes
                    .push((v.clone(), w.clone(), calls.clone()));
            }
        }
        if let Some(defs) = state.get_mut(name) {
            defs.insert(w);
        }
        direct
    }

    /// The object of an attribute or a module-level name an argument gives
    /// (see `FunctionFlow::attr_args`).
    fn held_arg(&self, a: &Expr, state: &State) -> Option<ArgObject> {
        if !matches!(a, Expr::Attribute(_) | Expr::Subscript(_) | Expr::Name(_)) {
            return None;
        }
        if let Some((attr, via_self, depth, _)) = self.attr_chain(a, state) {
            return Some(ArgObject::Attr {
                attr,
                via_self,
                depth,
            });
        }
        let (n, depth) = name_chain(a)?;
        let global = self.globals.contains(n)
            || (state.get(n).is_none() && !self.flow.locals.contains(n) && !self.outer.contains(n));
        global.then(|| ArgObject::Global {
            name: n.to_owned(),
            depth,
        })
    }

    /// The parameters whose objects `name` may hold.
    fn params_of(&self, name: &str, state: &State) -> BTreeSet<String> {
        state
            .get(name)
            .into_iter()
            .flatten()
            .filter_map(|d| self.param_of.get(d).cloned())
            .collect()
    }

    /// The parameter whose object `name` holds, when that object is one
    /// no other code of the function holds a reference to.
    fn param_object(&self, name: &str, state: &State) -> Option<String> {
        if self.outer.contains(name) || self.captured.contains(name) {
            return None;
        }
        let defs = state.get(name)?;
        let params = self.params_of(name, state);
        (params.len() == 1
            && defs.iter().all(|d| self.param_of.contains_key(d))
            && !state.contains_key(&kept_key(name)))
        .then(|| params.into_iter().next())
        .flatten()
    }

    /// `name` as an argument: an object no other code holds a reference to
    /// before the statement (a container the function made, or the object
    /// a parameter gives, with the parameter), or `None`.
    fn owned_arg(&self, name: &str, state: &State) -> Option<Option<String>> {
        let key = kept_key(name);
        if self.outer.contains(name)
            || self.captured.contains(name)
            || (state.contains_key(&key) && !self.marked_now.contains(&key))
        {
            return None;
        }
        let defs = state.get(name)?;
        if defs.is_empty() || !defs.iter().all(|d| self.containers.contains_key(d)) {
            return None;
        }
        let params = self.params_of(name, state);
        match params.len() {
            0 => Some(None),
            1 => Some(params.into_iter().next()),
            _ => None,
        }
    }

    fn block(&mut self, body: &[Stmt], state: State) -> Out {
        let mut out = Out::default();
        let mut state = Some(state);
        let guards_at_entry = self.guards.len();
        for stmt in body {
            let Some(mut s) = state.take() else { break };
            self.note_captured(&s);
            self.bind_walrus(stmt, &mut s);
            // Before the `return` itself counts as keeping the value.
            if let Stmt::Return(r) = stmt {
                self.note_return(r.value.as_deref(), &s);
            }
            self.mark_statement(stmt, &mut s);
            match stmt {
                Stmt::Assign(a) => {
                    let label = a
                        .targets
                        .iter()
                        .map(|t| self.snippet(t.range()))
                        .collect::<Vec<_>>()
                        .join(" = ");
                    let id = self.expr_node(&a.value, label);
                    // One name only: `a = b = {}` makes two names of one container.
                    if let ([Expr::Name(_)], Some(k)) = (a.targets.as_slice(), fresh_kind(&a.value))
                    {
                        self.containers.insert(id.clone(), k);
                    }
                    // `a, b = {}, []`: one new container for each name.
                    if let ([Expr::Tuple(t)], Expr::Tuple(v)) =
                        (a.targets.as_slice(), a.value.as_ref())
                        && t.elts.len() == v.elts.len()
                        && t.elts.iter().all(|e| matches!(e, Expr::Name(_)))
                        && let Some(kinds) =
                            v.elts.iter().map(fresh_kind).collect::<Option<Vec<_>>>()
                    {
                        let k = if kinds.iter().all(|k| *k == Fresh::Builtin) {
                            Fresh::Builtin
                        } else {
                            Fresh::Array
                        };
                        self.containers.insert(id.clone(), k);
                    }
                    if is_literal(&a.value) {
                        self.literals.insert(id.clone());
                    }
                    self.uses(&a.value, Some(&id), None, &s);
                    if let [Expr::Name(_)] = a.targets.as_slice() {
                        self.hold_call_result(&a.value, &id);
                        self.note_attr_alias(&a.value, &id, &s);
                        if let Some(t) = constructed_class(&a.value) {
                            self.types.insert(id.clone(), t);
                        }
                    }
                    for t in &a.targets {
                        self.bind(t, &id, &mut s);
                    }
                }
                Stmt::AnnAssign(a) => {
                    if let Some(v) = &a.value {
                        let id = self.expr_node(v, self.snippet(a.target.range()));
                        if let (Expr::Name(_), Some(k)) = (a.target.as_ref(), fresh_kind(v)) {
                            self.containers.insert(id.clone(), k);
                        }
                        self.uses(v, Some(&id), None, &s);
                        if let Expr::Name(_) = a.target.as_ref() {
                            self.hold_call_result(v, &id);
                            self.note_attr_alias(v, &id, &s);
                            if let Some(t) =
                                annotated_class(&a.annotation).or_else(|| constructed_class(v))
                            {
                                self.types.insert(id.clone(), t);
                            }
                        }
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
                    // `items += more` extends a list in place.
                    if let Expr::Name(n) = a.target.as_ref() {
                        if let Some(k) = self.own_container(n.id.as_str(), &s) {
                            self.containers.insert(id.clone(), k);
                        } else if let Some(calls) = self.call_held(n.id.as_str(), &s) {
                            self.held.insert(id.clone(), calls);
                        }
                    }
                    self.uses(&a.value, Some(&id), None, &s);
                    self.uses(&a.target, Some(&id), None, &s);
                    // `n += v` reads `n` too.
                    if let Expr::Name(n) = a.target.as_ref() {
                        self.name_read(n, Some(&id), None, &s);
                    }
                    // `self.total += v` reads the attribute too.
                    if let Expr::Attribute(t) = a.target.as_ref() {
                        self.flow.attr_reads.insert(AttrRead {
                            attr: t.attr.to_string(),
                            via_self: self.is_self(&t.value, &s),
                            offset: t.range().start().to_u32(),
                            consumer: Some(id.clone()),
                            slot: None,
                            receiver: self.receiver_class(&t.value, &s),
                            given: self.is_given(&t.value, &s),
                            like: None,
                        });
                    }
                    if self.sites.contains(&stmt.range()) {
                        self.operand(stmt.range(), &id, Part::Left, Some(&a.target), &s);
                        self.operand(stmt.range(), &id, Part::Right, Some(&a.value), &s);
                    }
                    self.extended(a, &id, &s);
                    self.bind(&a.target, &id, &mut s);
                }
                Stmt::Expr(e) => {
                    self.adding = Some(e.value.range());
                    self.uses(&e.value, None, None, &s);
                    self.adding = None;
                    // `items.append(value)`: a write into `items`.
                    if let Expr::Call(c) = e.value.as_ref()
                        && let Some((object, reads)) = added(c)
                    {
                        self.changes(object, &reads, &e.value, &mut s);
                    }
                }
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
                    if let Some(e) = &r.exc {
                        let id = self.expr_node(e, self.snippet(stmt.range()));
                        self.uses(e, Some(&id), None, &s);
                        self.flow.raised.insert(id);
                    }
                    if let Some(e) = &r.cause {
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
                                let mut uses = Vec::new();
                                name_uses(t, Ctx::Test, &mut uses);
                                self.mark_kept(uses, &mut s);
                            }
                            let c = self.cond_node(t);
                            self.uses(t, Some(&c), None, &s);
                            self.note_keep_test(t, &c, &s);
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
                    if let Some((source, row)) = loop_item_target(&f.target, &f.iter) {
                        for d in s.get(row).into_iter().flatten() {
                            self.item_alias.insert(d.clone(), (source.to_owned(), 1));
                        }
                    }
                    self.guards.push(it.clone());
                    // Iterating a container sees what the body adds to it.
                    let live = match f.iter.as_ref() {
                        Expr::Name(_) => true,
                        Expr::Call(c) => {
                            c.arguments.is_empty()
                                && matches!(c.func.as_ref(), Expr::Attribute(a)
                                if VIEWS.contains(&a.attr.as_str())
                                    && matches!(a.value.as_ref(), Expr::Name(_)))
                        }
                        _ => false,
                    };
                    let (head, breaks) = self.fixpoint(&f.body, &s, |b, st| {
                        if live {
                            b.uses(&f.iter, Some(&it), None, st);
                        }
                    });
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
                            // `del self.cache[key]` reads `self.cache`.
                            match t {
                                Expr::Subscript(x) => {
                                    self.uses(&x.value, None, None, &s);
                                    self.uses(&x.slice, None, None, &s);
                                    self.changes(&x.value, &[&x.slice], t, &mut s);
                                }
                                Expr::Attribute(x) => {
                                    self.uses(&x.value, None, None, &s);
                                    self.flow.incomplete.insert(DELETE.into());
                                }
                                _ => {}
                            }
                        }
                    }
                }
                Stmt::FunctionDef(f) => {
                    for d in &f.decorator_list {
                        self.uses(&d.expression, None, None, &s);
                    }
                    for p in f.parameters.iter_non_variadic_params() {
                        if let Some(d) = p.default.as_deref().filter(|d| !d.is_literal_expr()) {
                            let id = self.expr_node(d, self.snippet(d.range()));
                            self.uses(d, Some(&id), None, &s);
                            let param = format!(
                                "{}:param:{}.{}@args.{}",
                                self.prefix, self.symbol, f.name.id, p.parameter.name.id
                            );
                            self.flow.nested_defaults.push((id, param));
                        }
                    }
                    s.remove(f.name.id.as_str());
                }
                Stmt::ClassDef(c) => {
                    // The class holds what its body assigns.
                    let mut held = BTreeSet::new();
                    for e in class_values(&c.body) {
                        let id = self.expr_node(e, self.snippet(e.range()));
                        self.uses(e, Some(&id), None, &s);
                        held.insert(id);
                    }
                    match held.is_empty() {
                        true => s.remove(c.name.id.as_str()),
                        false => s.insert(c.name.id.to_string(), held),
                    };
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
                                self.other_escapes.insert(subject.clone());
                                self.flow
                                    .escape_kinds
                                    .insert(subject.clone(), WriteGap::Enclosing);
                            }
                            cs.insert(name.to_owned(), BTreeSet::from([subject.clone()]));
                            cs.remove(&kept_key(name));
                        }
                        if let Some(g) = &case.guard {
                            self.bind_walrus_in(g, &mut cs);
                            let mut uses = Vec::new();
                            name_uses(g, Ctx::Test, &mut uses);
                            self.mark_kept(uses, &mut cs);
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
        if let Some(s) = &state {
            self.note_captured(s);
        }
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
    sites: &crate::fast::HashSet<TextRange>,
) -> FunctionFlow {
    build_with(symbol, def, root, module, (prefix, sites), false)
}

/// The same flow with what nodes read and write by source position (see
/// `FunctionFlow::name_uses`): built again for the few functions whose
/// reads of an object are asked for (see `alias`), as keeping it for every
/// function would take more memory than the flow itself.
pub(super) fn build_recorded(
    symbol: &str,
    def: &StmtFunctionDef,
    root: AnyNodeRef<'_>,
    module: &ParsedModule,
    prefix: &str,
    sites: &crate::fast::HashSet<TextRange>,
) -> FunctionFlow {
    build_with(symbol, def, root, module, (prefix, sites), true)
}

fn build_with(
    symbol: &str,
    def: &StmtFunctionDef,
    root: AnyNodeRef<'_>,
    module: &ParsedModule,
    (prefix, sites): (&str, &crate::fast::HashSet<TextRange>),
    record: bool,
) -> FunctionFlow {
    let mut b = Builder {
        symbol,
        prefix,
        module,
        root,
        flow: FunctionFlow::default(),
        guards: Vec::new(),
        walrus: crate::fast::HashMap::default(),
        outer: outer_names(&def.body),
        captured: captured_names(&def.body),
        containers: crate::fast::HashMap::default(),
        param_of: crate::fast::HashMap::default(),
        marked_now: BTreeSet::new(),
        held: crate::fast::HashMap::default(),
        call_ids: crate::fast::HashMap::default(),
        returned_calls: Vec::new(),
        attr_alias: crate::fast::HashMap::default(),
        items: super::sharing::Sharing::of_function(def),
        globals: global_names(&def.body),
        literals: BTreeSet::new(),
        closure_names: BTreeSet::new(),
        types: crate::fast::HashMap::default(),
        item_alias: crate::fast::HashMap::default(),
        other_escapes: crate::fast::HashSet::default(),
        adding: None,
        sites,
        operand_slots: crate::fast::HashMap::default(),
        in_operand: false,
        hook: super::hooks::Setter::of(def),
        keep_tests: crate::fast::HashMap::default(),
        record,
    };
    b.flow.locals = local_names(def);
    b.flow.nonlocal_names = nested_nonlocals(&def.body);
    b.flow
        .nonlocal_names
        .retain(|n, _| b.flow.locals.contains(n));
    b.closure_names = b
        .flow
        .nonlocal_names
        .keys()
        .cloned()
        .chain(b.outer.difference(&b.globals).cloned())
        .collect();
    b.flow.fresh_return = Some(BTreeSet::new());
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
        // The object a parameter gives is a container no code of the
        // function shares yet: writes into it are followed like those into
        // a container the function made, and back to the callers (`*args`
        // and `**kwargs` are new at each call).
        b.containers.insert(id.clone(), Fresh::Builtin);
        if matches!(kind, ParamKind::Positional | ParamKind::KeywordOnly) {
            b.param_of.insert(id.clone(), id.clone());
            if let Some(t) = param.annotation.as_deref().and_then(annotated_class) {
                b.types.insert(id.clone(), t);
            }
        }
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
    b.flow.param_keeps = b.param_keeps(def);
    let other = std::mem::take(&mut b.other_escapes);
    b.flow.kept_escapes.retain(|(v, _, _)| !other.contains(v));
    // A generator returns a new generator, whatever its `return` gives.
    if super::eval::is_generator(&def.body) {
        b.flow.fresh_return = None;
    }
    if let Some(calls) = b.flow.fresh_return.as_mut() {
        for r in &b.returned_calls {
            match b.call_ids.get(r) {
                Some(c) => {
                    calls.insert(c.clone());
                }
                None => {
                    b.flow.fresh_return = None;
                    break;
                }
            }
        }
    }
    b.flow
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flow_of(src: &str) -> FunctionFlow {
        let parsed = ruff_python_parser::parse_module(src).expect("parse");
        let module = ParsedModule::new("m.py".into(), src.into(), parsed);
        let Stmt::FunctionDef(f) = &module.ast.body[0] else {
            panic!("def")
        };
        build(
            "m.f",
            f,
            AnyNodeRef::from(f),
            &module,
            "h",
            &Default::default(),
        )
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
        // An item of a module-level name: left to the adapter, which
        // follows it to the reads of the name or makes it an escape.
        let f = flow_of("def f(x):\n    CONFIG[0] = x\n    CONFIG.append(x)\n    return x\n");
        assert!(f.incomplete.is_empty(), "{:?}", f.incomplete);
        assert!(f.escapes.is_empty(), "{:?}", f.escapes);
        let writes: Vec<(&str, bool, bool)> = f
            .global_writes
            .iter()
            .map(|w| (w.name.as_str(), w.rebind, w.assigned))
            .collect();
        assert_eq!(writes, [("CONFIG", false, true), ("CONFIG", false, false)]);
        let f = flow_of("def f(x):\n    x.items()[0] = x\n    return x\n");
        assert!(
            f.incomplete
                .iter()
                .any(|r| r.contains("attribute or subscript write"))
        );
        assert_eq!(f.escapes.len(), 1, "{:?}", f.escapes);
        // An attribute of another object, or the object one holds: left to
        // the adapter, which follows it by name or makes it an escape.
        let f = flow_of(
            "def f(x, n):\n    CONFIG.total = x\n    n.items[0] = x\n    n.a.b[0] = x\n    return x\n",
        );
        let writes: Vec<(&str, WriteInto, bool)> = f
            .self_writes
            .iter()
            .map(|w| (w.attr.as_str(), w.into, w.via_self))
            .collect();
        assert_eq!(
            writes,
            [
                ("total", WriteInto::Attribute, false),
                ("items", WriteInto::Object, false),
                ("b", WriteInto::Object, false),
            ]
        );
        assert!(f.escapes.is_empty(), "{:?}", f.escapes);
        // Writes through the first parameter are left to the adapter, which
        // knows the class.
        let f = flow_of(
            "def f(self, x):\n    self.total = x\n    self.items[0] = x\n    self.items.append(x)\n    self.log[0][1] = x\n    return self.total + len(self.items)\n",
        );
        assert!(f.escapes.is_empty(), "{:?}", f.escapes);
        let writes: Vec<(&str, WriteInto, bool)> = f
            .self_writes
            .iter()
            .map(|w| (w.attr.as_str(), w.into, w.assigned))
            .collect();
        assert_eq!(
            writes,
            [
                ("total", WriteInto::Attribute, true),
                ("items", WriteInto::Object, true),
                ("items", WriteInto::Object, false),
                ("log", WriteInto::Nested, true),
            ]
        );
        let reads: BTreeSet<(&str, bool)> = f
            .attr_reads
            .iter()
            .filter(|r| r.via_self)
            .map(|r| (r.attr.as_str(), r.consumer.is_some()))
            .collect();
        assert!(reads.contains(&("total", true)) && reads.contains(&("items", true)));
        let f = flow_of("def f(self, reg):\n    reg.add(self)\n    print(self)\n");
        assert_eq!(f.self_passed.len(), 1, "{:?}", f.self_passed);
    }

    /// `to` is reached from `from` over DEF_USE edges.
    fn reaches(flow: &FunctionFlow, from: &str, to: &str) -> bool {
        let mut todo: Vec<&str> = flow
            .nodes
            .keys()
            .filter(|id| id.ends_with(from))
            .map(String::as_str)
            .collect();
        let mut seen = BTreeSet::new();
        while let Some(n) = todo.pop() {
            if n.ends_with(to) {
                return true;
            }
            if seen.insert(n) {
                todo.extend(
                    flow.edges
                        .iter()
                        .filter(|e| e.from == n && e.kind == FlowEdgeKind::DefUse)
                        .map(|e| e.to.as_str()),
                );
            }
        }
        false
    }

    #[test]
    fn writes_into_new_containers_are_followed() {
        for src in [
            "def f(x):\n    d = {}\n    d['k'] = x + 1\n    return d\n",
            "def f(x):\n    out = []\n    for i in range(3):\n        row = {}\n        row['v'] = x * i\n        out.append(row)\n    return out\n",
            "def f(x, k):\n    d = dict()\n    if k not in d and len(d) < 3:\n        d[k] = x\n    for key, v in d.items():\n        print(f'{key}={v}')\n    return d\n",
            "def f(x):\n    a = np.zeros(3)\n    a[0] = x\n    return a\n",
            "def f(x):\n    d = {}\n    d.setdefault('k', []).append(x)\n    return d\n",
            "def f(x):\n    d = {}\n    d[x] = 1\n    return d\n",
            "def f(x, base):\n    cfg = base.copy()\n    cfg.rate = x\n    return cfg\n",
        ] {
            let f = flow_of(src);
            assert!(f.escapes.is_empty(), "{src}: {:?}", f.escapes);
            assert!(!f.incomplete.contains(ATTRIBUTE_WRITE), "{src}");
            let returned = f
                .nodes
                .keys()
                .any(|k| k.contains(":ret:") && reaches(&f, "@args.x", k));
            assert!(returned, "{src}");
        }
    }

    #[test]
    fn writes_into_containers_others_may_hold_escape() {
        for src in [
            // A second name for the container.
            "def f(x):\n    d = {}\n    e = d\n    d['k'] = x\n    return e\n",
            "def f(x):\n    a = b = {}\n    b['k'] = x\n    return a\n",
            // Passed on before the write, also in an earlier round of a loop.
            "def f(x, reg):\n    d = {}\n    reg.add(d)\n    d['k'] = x\n",
            "def f(xs, reg):\n    d = {}\n    for x in xs:\n        d['k'] = x\n        reg.append(d)\n",
            // Held by a closure, or a lazy generator.
            "def f(x):\n    d = {}\n    g = lambda: d\n    d['k'] = x\n    return g\n",
            "def f(x):\n    d = []\n    g = (v for v in d)\n    d.append(1)\n    d[0] = x\n    return g\n",
            // A slice of an array is a view of it.
            "def f(x):\n    a = np.zeros(3)\n    b = a[1:]\n    a[1] = x\n    return b\n",
            // Not made here, or written through an item.
            "def f(d, x, reg):\n    reg.add(d)\n    d['k'] = x\n    return d\n",
            "def f(x, e):\n    d = {'k': e}\n    d['k']['j'] = x\n    return d\n",
        ] {
            let f = flow_of(src);
            assert_eq!(f.escapes.len(), 1, "{src}: {:?}", f.escapes);
            assert!(f.incomplete.contains(ATTRIBUTE_WRITE), "{src}");
        }
        // An item made there too: no other code holds it.
        let f = flow_of("def f(x):\n    d = {'k': {}}\n    d['k']['j'] = x\n    return d\n");
        assert!(f.escapes.is_empty(), "{:?}", f.escapes);
        assert!(
            f.nodes
                .keys()
                .any(|k| k.contains(":ret:") && reaches(&f, "@args.x", k))
        );
        // What a call returned: decided with the callee (see
        // `held_writes` in the adapter), which may stop the flow there.
        let f = flow_of("def f(x):\n    d = load()\n    d['k'] = x\n    return d\n");
        assert!(f.escapes.is_empty() && f.held_writes.len() == 1);
        assert!(f.held_writes[0].values[0].contains("@body[1].value"));
        // A write into the object a parameter gives is one into a container
        // the caller holds: followed on, and back to the callers.
        for src in [
            "def f(d, x):\n    d['k'] = x\n    return d\n",
            "def f(d, x):\n    d.append(x)\n    return d\n",
            "def f(x, d=None):\n    if d is None:\n        d = {}\n    d['k'] = x\n    return d\n",
        ] {
            let f = flow_of(src);
            assert!(f.escapes.is_empty(), "{src}: {:?}", f.escapes);
            assert_eq!(f.param_writes.len(), 1, "{src}: {:?}", f.param_writes);
            assert!(f.param_writes[0].1.ends_with("@args.d"), "{src}");
            assert!(
                f.nodes
                    .keys()
                    .any(|k| k.contains(":ret:") && reaches(&f, "@args.x", k)),
                "{src}"
            );
        }
        // An attribute of it is followed by name; the object of one of two
        // parameters is not followed.
        let f = flow_of("def f(x, row):\n    row.status = x\n");
        assert!(f.param_writes.is_empty() && f.escapes.is_empty());
        assert!(
            f.self_writes[0]
                .param
                .as_deref()
                .is_some_and(|p| p.ends_with("@args.row"))
        );
        let f = flow_of("def f(a, b, x):\n    d = a if x else b\n    d['k'] = x\n");
        assert_eq!(f.escapes.len(), 1, "{:?}", f.escapes);
        // Iterating a container sees what the loop adds to it.
        let f = flow_of(
            "def f(x):\n    items = [1]\n    for v in items:\n        if v == 1:\n            items.append(x)\n        last = v\n    return last\n",
        );
        assert!(f.escapes.is_empty(), "{:?}", f.escapes);
        assert!(reaches(&f, "@args.x", "ret:m.f@body[2]"));
    }

    #[test]
    fn new_containers_returned_and_writes_into_call_results() {
        let fresh = |src: &str| flow_of(src).fresh_return;
        // New in every case, or `None`.
        for src in [
            "def f(x):\n    d = {}\n    d['k'] = x\n    return d\n",
            "def f(x):\n    if x:\n        return None\n    return [x] if x else {}\n",
            "def f(x):\n    return sorted(x)\n",
            "def f(x):\n    print(x)\n",
        ] {
            assert_eq!(fresh(src), Some(BTreeSet::new()), "{src}");
        }
        // Given what a call returns.
        let f = flow_of("def f(x):\n    d = g(x)\n    d['k'] = x\n    return d\n");
        let calls = f.fresh_return.clone().expect("fresh given g");
        assert_eq!(calls.len(), 1);
        assert_eq!(f.held_writes.len(), 1);
        assert_eq!(f.held_writes[0].calls, calls);
        assert!(f.escapes.is_empty(), "{:?}", f.escapes);
        assert_eq!(
            fresh("def f(x):\n    return g(x)\n").map(|c| c.len()),
            Some(1)
        );
        // A parameter, a container kept elsewhere, a name from outside, an
        // array, a generator: not new.
        for src in [
            "def f(d):\n    return d\n",
            "def f(x, out):\n    d = {}\n    out.append(d)\n    return d\n",
            "def f(x):\n    return CACHE\n",
            "def f(x):\n    return np.zeros(3)\n",
            "def f(x):\n    yield x\n    return []\n",
            "def f(x):\n    return x, []\n",
        ] {
            assert_eq!(fresh(src), None, "{src}");
        }
        // Kept before the write: an escape; a method that adds items is no
        // held write; an item of the result is not followed.
        let f = flow_of("def f(x, out):\n    d = g(x)\n    out.append(d)\n    d['k'] = x\n");
        assert!(f.held_writes.is_empty() && f.escapes.len() == 1);
        let f = flow_of("def f(x):\n    d = g(x)\n    d.append(x)\n    return d\n");
        assert!(f.held_writes.is_empty() && f.escapes.is_empty());
        assert!(reaches(&f, "@args.x", "ret:m.f@body[2]"));
        let f = flow_of("def f(x):\n    d = g(x)\n    d['a']['b'] = x\n");
        assert!(f.held_writes.is_empty() && f.escapes.len() == 1);
        // An attribute of it is followed by name.
        let f = flow_of("def f(x):\n    d = g(x)\n    d.k = x\n");
        assert!(f.held_writes.is_empty() && f.escapes.is_empty());
        assert_eq!(f.self_writes.len(), 1);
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
        // A `global` name: its writes and reads are left to the adapter.
        let f = flow_of("def f(x):\n    global TOTAL\n    TOTAL = x + 1\n    return TOTAL\n");
        assert!(f.incomplete.is_empty(), "{:?}", f.incomplete);
        assert!(f.escapes.is_empty(), "{:?}", f.escapes);
        assert_eq!(f.global_writes.len(), 1);
        assert!(f.global_writes[0].rebind);
        assert!(
            f.global_reads
                .iter()
                .any(|r| r.name == "TOTAL" && r.declared)
        );
        let f = flow_of("def f(x):\n    global TOTAL\n    return TOTAL + x\n");
        assert!(f.incomplete.is_empty(), "{:?}", f.incomplete);
        // A `nonlocal` name: its writes are left to the adapter, and the
        // reads of a name a nested function declares `nonlocal` are kept.
        let f =
            flow_of("def f(x):\n    def g():\n        nonlocal x\n        x = 1\n    return x\n");
        assert!(f.incomplete.is_empty(), "{:?}", f.incomplete);
        assert_eq!(f.nonlocal_names.get("x").map(Vec::len), Some(1));
        assert_eq!(f.closure_reads.len(), 1);
        let f = flow_of("def f(x):\n    nonlocal y\n    y = x\n    return y\n");
        assert!(f.incomplete.is_empty(), "{:?}", f.incomplete);
        assert!(f.escapes.is_empty(), "{:?}", f.escapes);
        assert_eq!(f.nonlocal_writes.len(), 1);
        assert_eq!(f.closure_reads.len(), 1);
        // Locals are not global reads; names read before they are bound
        // here are not either.
        let f =
            flow_of("def f(x):\n    y = LIMIT + x\n    if x:\n        z = 1\n    return z + y\n");
        let reads: Vec<&str> = f.global_reads.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(reads, ["LIMIT"]);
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
