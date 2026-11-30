//! Bounded evaluator for the simulation subset (ADR 0002, SDD §9).
//!
//! Walks the snapshot's Ruff AST; never runs target code with a host
//! runtime. Supported: local assignments (`=`, `+=`, annotated), arithmetic,
//! chained comparisons, `not`, `and`/`or`, conditional expressions,
//! `if/elif/else`, `return`, `raise` of a named exception, calls to
//! functions in the snapshot (positional, keyword, literal defaults),
//! the builtins in [`SIMULATED_CALLS`], str values, Enum members and module
//! constants (resolved through imports, see `enums`), lists, tuples, dicts,
//! `for`/`while` loops and comprehensions, `is` and `in`, and stubs for any
//! callee symbol.
//!
//! Unknown values do not stop evaluation: independent values stay valid,
//! and a value that depends on an unknown is unknown. A control decision
//! on an unknown value (an `if` test, a short-circuit, a conditional
//! expression) or an unsupported statement stops the current function,
//! whose result becomes unknown; the function is marked blocked, so its
//! unvisited nodes are UNKNOWN rather than NOT_EXECUTED.
//!
//! Every observed value is recorded under the flow node id of ADR 0003.

use std::collections::{BTreeMap, HashMap};

use ruff_python_ast::{self as ast, AnyNodeRef, Expr, Number, Operator, Stmt, UnaryOp};
use ruff_text_size::{Ranged, TextRange};

use super::ParsedModule;
use super::enums::{EnumIndex, dotted};
use super::paths::find_path;
use super::value::{self, BinOp, CmpOp, Flow, Value, as_str};
use crate::analysis::value::FlowGraph;
use crate::model::NodeKind;

/// What the evaluator needs from a snapshot: a full analysis
/// (`PythonSnapshot`) or a slice bundle embedded in a report (`SimBundle`).
pub trait SimEnv {
    /// Id prefix of the snapshot (ADR 0003): `b` or `h`.
    fn prefix(&self) -> &'static str;
    fn function(
        &self,
        symbol: &str,
    ) -> Option<(&ast::StmtFunctionDef, AnyNodeRef<'_>, &ParsedModule)>;
    fn is_method(&self, symbol: &str) -> bool;
    fn call_targets(&self, callsite: &str) -> Option<&Vec<String>>;
    fn flow(&self) -> &FlowGraph;
    fn enums(&self) -> &EnumIndex;
    /// Module that defines a function symbol.
    fn module_of(&self, symbol: &str) -> Option<&str>;
}

/// Builtins and methods the evaluator computes itself (never stubbed by
/// exploration or suggested as stubs in the report).
pub const SIMULATED_CALLS: &[&str] = &[
    "<builtin>.min",
    "<builtin>.max",
    "<builtin>.abs",
    "<builtin>.len",
    "<builtin>.str",
    "<builtin>.int",
    "<builtin>.float",
    "<builtin>.bool",
    "<builtin>.round",
    "<builtin>.isinstance",
    "<builtin>.sum",
    "<builtin>.any",
    "<builtin>.all",
    "<builtin>.sorted",
    "<builtin>.list",
    "<builtin>.tuple",
    "<builtin>.dict",
    "<builtin>.range",
    "<builtin>.enumerate",
    "<builtin>.zip",
    "<builtin>.str.lower",
    "<builtin>.str.upper",
    "<builtin>.str.strip",
    "<builtin>.str.lstrip",
    "<builtin>.str.rstrip",
    "<builtin>.str.startswith",
    "<builtin>.str.endswith",
    "<builtin>.str.split",
    "<builtin>.str.replace",
    "<builtin>.str.join",
    "<builtin>.list.append",
    "<builtin>.list.extend",
    "<builtin>.list.insert",
    "<builtin>.list.pop",
    "<builtin>.list.index",
    "<builtin>.list.count",
    "<builtin>.list.copy",
    "<builtin>.dict.get",
    "<builtin>.dict.keys",
    "<builtin>.dict.values",
    "<builtin>.dict.items",
    "<builtin>.dict.pop",
    "<builtin>.dict.setdefault",
    "<builtin>.dict.update",
    "<builtin>.dict.copy",
];

/// `None` is an unknown value.
pub type Val = Option<Value>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provenance {
    Input,
    Default,
    Stub,
    Computed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CellStatus {
    Value,
    Unknown,
    Error,
}

#[derive(Clone, Debug)]
pub struct Cell {
    pub id: String,
    pub function: String,
    pub kind: NodeKind,
    pub label: String,
    pub status: CellStatus,
    pub value: Val,
    pub reason: Option<String>,
    pub provenance: Provenance,
    /// 1-based: the n-th time this node produced a value in the run.
    pub occurrence: u32,
}

#[derive(Clone, Debug)]
pub struct StubCall {
    pub callsite: String,
    pub callee: String,
    pub args: Vec<Val>,
}

pub enum Abort {
    Raise { exc: String, msg: String },
    Budget(String),
}

pub struct Limits {
    pub max_steps: u64,
    pub max_depth: usize,
}

pub struct RunResult {
    pub result: Result<Val, Abort>,
    pub result_reason: Option<String>,
    pub cells: Vec<Cell>,
    pub stub_calls: Vec<StubCall>,
    /// Function symbol -> blocked in at least one invocation.
    pub entered: BTreeMap<String, bool>,
    pub notes: std::collections::BTreeSet<String>,
}

type R<T> = Result<T, Abort>;

/// How a block ended.
enum Ctl {
    Normal,
    Return(Val),
    Blocked(String),
    Break,
    Continue,
}

/// What a comprehension produces.
enum CompKind<'e> {
    List(&'e Expr),
    Dict(&'e Expr, &'e Expr),
    /// `any(...)` (false) or `all(...)` (true) over a generator: lazy.
    AnyAll(&'e Expr, bool),
}

/// How a comprehension ended.
enum CompEnd {
    Done,
    /// any/all decided early.
    Decided(bool),
    Unknown(String),
}

struct Frame<'a> {
    symbol: String,
    root: AnyNodeRef<'a>,
    module: &'a ParsedModule,
    module_name: String,
    /// Names assigned anywhere in the function (Python makes them local).
    locals: std::collections::HashSet<String>,
    /// Names bound by `import` statements inside the function.
    imports: HashMap<String, String>,
    /// The exception an `except` block is handling (for a bare `raise`).
    handling: Option<(String, String)>,
    env: HashMap<String, Val>,
    blocked: Option<String>,
}

pub struct Interp<'s> {
    snap: &'s dyn SimEnv,
    stubs: &'s HashMap<String, Value>,
    limits: Limits,
    steps: u64,
    cells: Vec<Cell>,
    stub_calls: Vec<StubCall>,
    entered: BTreeMap<String, bool>,
    occurrences: HashMap<String, u32>,
    /// Why the most recent unknown value is unknown.
    reason: Option<String>,
    path_cache: HashMap<(String, u32, u32, u8), String>,
    /// Assumptions the run relied on (for example untranslated gettext).
    notes: std::collections::BTreeSet<String>,
}

fn literal(expr: &Expr) -> Option<Value> {
    match expr {
        Expr::NumberLiteral(n) => match &n.value {
            Number::Int(i) => i.as_i64().map(Value::Int),
            Number::Float(f) => Some(Value::Float(*f)),
            Number::Complex { .. } => None,
        },
        Expr::BooleanLiteral(b) => Some(Value::Bool(b.value)),
        Expr::NoneLiteral(_) => Some(Value::None),
        Expr::StringLiteral(s) => Some(Value::str(s.value.to_str())),
        Expr::UnaryOp(u) if u.op == UnaryOp::USub => match literal(&u.operand)? {
            Value::Int(i) => i.checked_neg().map(Value::Int),
            Value::Float(f) => Some(Value::Float(-f)),
            _ => None,
        },
        _ => None,
    }
}

/// A parameter default that can be reproduced without running module code.
pub fn literal_default(expr: &Expr) -> Option<Value> {
    literal(expr)
}

impl<'s> Interp<'s> {
    pub fn new(snap: &'s dyn SimEnv, stubs: &'s HashMap<String, Value>, limits: Limits) -> Self {
        Interp {
            snap,
            stubs,
            limits,
            steps: 0,
            cells: Vec::new(),
            stub_calls: Vec::new(),
            entered: BTreeMap::new(),
            occurrences: HashMap::new(),
            reason: None,
            path_cache: HashMap::new(),
            notes: std::collections::BTreeSet::new(),
        }
    }

    /// Run `entry` with already-bound parameter values (name -> value, provenance).
    pub fn run(
        mut self,
        entry: &str,
        params: Vec<(String, Val, Provenance, Option<String>)>,
    ) -> RunResult {
        let result = self.invoke(entry, Binding::Named(params), 0);
        let result_reason = match &result {
            Ok(None) => self.reason.clone(),
            _ => None,
        };
        RunResult {
            result,
            result_reason,
            cells: self.cells,
            stub_calls: self.stub_calls,
            entered: self.entered,
            notes: self.notes,
        }
    }

    fn unknown(&mut self, reason: impl Into<String>) -> Val {
        self.reason = Some(reason.into());
        None
    }

    fn step(&mut self) -> R<()> {
        self.steps += 1;
        if self.steps > self.limits.max_steps {
            return Err(Abort::Budget(format!(
                "step budget of {} exceeded",
                self.limits.max_steps
            )));
        }
        Ok(())
    }

    fn path(&mut self, f: &Frame<'_>, range: TextRange, tag: u8) -> String {
        let key = (
            f.symbol.clone(),
            u32::from(range.start()),
            u32::from(range.end()),
            tag,
        );
        if let Some(p) = self.path_cache.get(&key) {
            return p.clone();
        }
        let p = match tag {
            b'c' => find_path(f.root, range, &|n| matches!(n, AnyNodeRef::ExprCall(_))),
            b'r' => find_path(f.root, range, &|n| matches!(n, AnyNodeRef::StmtReturn(_))),
            b'a' => find_path(f.root, range, &|n| {
                matches!(n, AnyNodeRef::StmtAugAssign(_))
            }),
            _ => find_path(f.root, range, &|_| true),
        }
        .unwrap_or_else(|| "?".into());
        self.path_cache.insert(key, p.clone());
        p
    }

    fn id(&mut self, f: &Frame<'_>, tag: &str, range: TextRange, pred: u8) -> String {
        let path = self.path(f, range, pred);
        format!("{}:{tag}:{}@{path}", self.snap_prefix(), f.symbol)
    }

    fn snap_prefix(&self) -> &'static str {
        // Ids are scoped to the snapshot they were computed in (ADR 0003).
        self.snap.prefix()
    }

    #[allow(clippy::too_many_arguments)]
    fn record(
        &mut self,
        f: &Frame<'_>,
        id: String,
        kind: NodeKind,
        label: String,
        v: &R<Val>,
        provenance: Provenance,
    ) {
        let n = self.occurrences.entry(id.clone()).or_insert(0);
        *n += 1;
        let occurrence = *n;
        let (status, value, reason) = match v {
            Ok(Some(x)) => (CellStatus::Value, Some(x.deep_copy()), None),
            Ok(None) => (CellStatus::Unknown, None, self.reason.clone()),
            Err(Abort::Raise { exc, msg }) => {
                (CellStatus::Error, None, Some(format!("{exc}: {msg}")))
            }
            Err(Abort::Budget(r)) => (CellStatus::Unknown, None, Some(r.clone())),
        };
        self.cells.push(Cell {
            id,
            function: f.symbol.clone(),
            kind,
            label,
            status,
            value,
            reason,
            provenance,
            occurrence,
        });
    }

    fn invoke(&mut self, symbol: &str, binding: Binding, depth: usize) -> R<Val> {
        if depth >= self.limits.max_depth {
            return Err(Abort::Raise {
                exc: "RecursionError".into(),
                msg: "maximum recursion depth exceeded".into(),
            });
        }
        let Some((def, root, module)) = self.snap.function(symbol) else {
            return Ok(self.unknown(format!("no source for {symbol}")));
        };
        let mut frame = Frame {
            symbol: symbol.to_owned(),
            root,
            module,
            module_name: self.snap.module_of(symbol).unwrap_or_default().to_owned(),
            locals: local_names(def),
            imports: HashMap::new(),
            handling: None,
            env: HashMap::new(),
            blocked: None,
        };
        self.entered.entry(symbol.to_owned()).or_insert(false);
        let p = &def.parameters;
        if p.vararg.is_some() || p.kwarg.is_some() || !p.kwonlyargs.is_empty() {
            frame.blocked = Some(format!(
                "{symbol}: *args, **kwargs and keyword-only parameters are outside the subset"
            ));
            self.entered.insert(symbol.to_owned(), true);
            let reason = frame.blocked.clone().unwrap_or_default();
            return Ok(self.unknown(reason));
        }
        let all: Vec<&ast::ParameterWithDefault> =
            p.posonlyargs.iter().chain(p.args.iter()).collect();
        let mut bound: Vec<(String, Val, Provenance, Option<String>)> = Vec::new();
        match binding {
            Binding::Named(values) => bound = values,
            Binding::Call { args, kwargs } => {
                if args.len() > all.len() {
                    return Err(Abort::Raise {
                        exc: "TypeError".into(),
                        msg: format!(
                            "{symbol}() takes {} positional arguments but {} were given",
                            all.len(),
                            args.len()
                        ),
                    });
                }
                for (pd, v) in all.iter().zip(args) {
                    bound.push((
                        pd.parameter.name.id.to_string(),
                        v,
                        Provenance::Computed,
                        None,
                    ));
                }
                for (name, v) in kwargs {
                    if !all.iter().any(|pd| pd.parameter.name.id.as_str() == name) {
                        return Err(Abort::Raise {
                            exc: "TypeError".into(),
                            msg: format!("{symbol}() got an unexpected keyword argument '{name}'"),
                        });
                    }
                    if bound.iter().any(|b| b.0 == name) {
                        return Err(Abort::Raise {
                            exc: "TypeError".into(),
                            msg: format!("{symbol}() got multiple values for argument '{name}'"),
                        });
                    }
                    bound.push((name, v, Provenance::Computed, None));
                }
                for pd in &all {
                    let name = pd.parameter.name.id.to_string();
                    if bound.iter().any(|b| b.0 == name) {
                        continue;
                    }
                    match pd.default.as_deref().map(|d| (d, literal(d))) {
                        Some((_, Some(v))) => {
                            bound.push((name, Some(v), Provenance::Default, None))
                        }
                        Some((_, None)) => bound.push((
                            name.clone(),
                            None,
                            Provenance::Default,
                            Some(format!("non-literal default for '{name}' is not evaluated")),
                        )),
                        None => {
                            return Err(Abort::Raise {
                                exc: "TypeError".into(),
                                msg: format!("{symbol}() missing required argument: '{name}'"),
                            });
                        }
                    }
                }
            }
        }
        for (name, v, prov, reason) in bound {
            let id = format!("{}:param:{symbol}@args.{name}", self.snap_prefix());
            if let Some(r) = &reason {
                self.reason = Some(r.clone());
            } else if v.is_none() {
                self.reason = Some(format!("no value for parameter '{name}'"));
            }
            self.record(
                &frame,
                id,
                NodeKind::Parameter,
                name.clone(),
                &Ok(v.clone()),
                prov,
            );
            frame.env.insert(name, v);
        }
        let ctl = self.block(&mut frame, &def.body, depth);
        let out = match ctl {
            Err(e) => Err(e),
            Ok(Ctl::Return(v)) => Ok(v),
            Ok(Ctl::Normal | Ctl::Break | Ctl::Continue) => Ok(Some(Value::None)),
            Ok(Ctl::Blocked(reason)) => {
                frame.blocked = Some(reason.clone());
                Ok(self.unknown(reason))
            }
        };
        if frame.blocked.is_some() {
            self.entered.insert(symbol.to_owned(), true);
        }
        out
    }

    fn block(&mut self, f: &mut Frame<'_>, body: &[Stmt], depth: usize) -> R<Ctl> {
        for stmt in body {
            self.step()?;
            if let Some(reason) = f.blocked.clone() {
                return Ok(Ctl::Blocked(reason));
            }
            match stmt {
                Stmt::Pass(_) => {}
                Stmt::Expr(s) => {
                    self.eval(f, &s.value, depth)?;
                }
                Stmt::Assign(s) => {
                    let id = self.id(f, "expr", s.value.range(), b'e');
                    let v = self.eval(f, &s.value, depth);
                    let label = s
                        .targets
                        .iter()
                        .map(|t| f.module.text[t.range()].to_owned())
                        .collect::<Vec<_>>()
                        .join(" = ");
                    self.record(f, id, NodeKind::Expression, label, &v, Provenance::Computed);
                    let v = v?;
                    for target in &s.targets {
                        if let Some(ctl) = self.assign(f, target, v.clone(), depth)? {
                            return Ok(ctl);
                        }
                    }
                }
                Stmt::AnnAssign(s) => {
                    let (Some(value), Expr::Name(target)) = (&s.value, s.target.as_ref()) else {
                        return Ok(Ctl::Blocked(
                            "annotated assignment without a value or to a non-name".into(),
                        ));
                    };
                    let id = self.id(f, "expr", value.range(), b'e');
                    let v = self.eval(f, value, depth);
                    self.record(
                        f,
                        id,
                        NodeKind::Expression,
                        target.id.to_string(),
                        &v,
                        Provenance::Computed,
                    );
                    f.env.insert(target.id.to_string(), v?);
                }
                Stmt::AugAssign(s) if matches!(s.target.as_ref(), Expr::Subscript(_)) => {
                    let Expr::Subscript(sub) = s.target.as_ref() else {
                        unreachable!()
                    };
                    let id = self.id(f, "expr", stmt.range(), b'a');
                    let obj = self.eval(f, &sub.value, depth)?;
                    let key = self.eval(f, &sub.slice, depth)?;
                    let (Some(obj), Some(key)) = (obj, key) else {
                        return Ok(Ctl::Blocked(
                            "item update on an unknown container or key".into(),
                        ));
                    };
                    let old = self.flow(value::index(&obj, &key))?;
                    let rhs = self.eval(f, &s.value, depth);
                    let v = rhs.and_then(|r| self.binop(s.op, old, r));
                    let label = f.module.text[s.target.range()].to_owned();
                    self.record(f, id, NodeKind::Expression, label, &v, Provenance::Computed);
                    let Some(v) = v? else {
                        return Ok(Ctl::Blocked("item update with an unknown value".into()));
                    };
                    if let Some(ctl) = self.store_item(&obj, key, v)? {
                        return Ok(ctl);
                    }
                }
                Stmt::AugAssign(s) if matches!(s.target.as_ref(), Expr::Attribute(_)) => {
                    let Expr::Attribute(at) = s.target.as_ref() else {
                        unreachable!()
                    };
                    let id = self.id(f, "expr", stmt.range(), b'a');
                    let Some(Value::Object(o)) = self.eval(f, &at.value, depth)? else {
                        return Ok(Ctl::Blocked("augmented assignment to an attribute of an unknown or non-object value".into()));
                    };
                    let Some(old) = o.get(at.attr.id.as_str()) else {
                        return Err(Abort::Raise {
                            exc: "AttributeError".into(),
                            msg: format!(
                                "'{}' object has no attribute '{}'",
                                o.class_name(),
                                at.attr.id
                            ),
                        });
                    };
                    let rhs = self.eval(f, &s.value, depth);
                    let v = rhs.and_then(|r| self.binop(s.op, Some(old), r));
                    let label = f.module.text[s.target.range()].to_owned();
                    self.record(f, id, NodeKind::Expression, label, &v, Provenance::Computed);
                    let Some(v) = v? else {
                        return Ok(Ctl::Blocked(
                            "attribute update with an unknown value".into(),
                        ));
                    };
                    self.set_attr(&o, at.attr.id.as_str(), v)?;
                }
                Stmt::AugAssign(s) => {
                    let Expr::Name(target) = s.target.as_ref() else {
                        return Ok(Ctl::Blocked(
                            "augmented assignment to this target is outside the subset".into(),
                        ));
                    };
                    let id = self.id(f, "expr", stmt.range(), b'a');
                    let old = match f.env.get(target.id.as_str()) {
                        Some(v) => v.clone(),
                        None => {
                            return Ok(Ctl::Blocked(format!(
                                "name '{}' is not a local",
                                target.id
                            )));
                        }
                    };
                    let rhs = self.eval(f, &s.value, depth);
                    // `items += other` extends a list in place (aliases see it).
                    let v = match (&old, &rhs, s.op) {
                        (Some(Value::List(l)), Ok(Some(r)), Operator::Add) => {
                            match value::iterate(r) {
                                Ok(more) => {
                                    if l.borrow().len() + more.len() > value::MAX_ITEMS {
                                        Ok(self.unknown("list grew beyond the item limit"))
                                    } else {
                                        l.borrow_mut().extend(more);
                                        Ok(old.clone())
                                    }
                                }
                                Err(e) => self.flow(e),
                            }
                        }
                        _ => rhs.and_then(|r| self.binop(s.op, old, r)),
                    };
                    self.record(
                        f,
                        id,
                        NodeKind::Expression,
                        target.id.to_string(),
                        &v,
                        Provenance::Computed,
                    );
                    f.env.insert(target.id.to_string(), v?);
                }
                Stmt::For(s) => {
                    if s.is_async {
                        return Ok(Ctl::Blocked(
                            "async for is outside the simulation subset".into(),
                        ));
                    }
                    let iterable = self.eval(f, &s.iter, depth)?;
                    let Some(iterable) = iterable else {
                        return Ok(Ctl::Blocked(
                            "unknown iterable: the loop cannot be followed".into(),
                        ));
                    };
                    let items = match value::iterate(&iterable) {
                        Ok(items) => items,
                        Err(flow) => {
                            self.flow(flow)?;
                            return Ok(Ctl::Blocked(self.reason.clone().unwrap_or_default()));
                        }
                    };
                    let mut broke = false;
                    for item in items {
                        self.step()?;
                        if let Some(ctl) = self.assign(f, &s.target, Some(item), depth)? {
                            return Ok(ctl);
                        }
                        match self.block(f, &s.body, depth)? {
                            Ctl::Normal | Ctl::Continue => {}
                            Ctl::Break => {
                                broke = true;
                                break;
                            }
                            other => return Ok(other),
                        }
                    }
                    if !broke {
                        match self.block(f, &s.orelse, depth)? {
                            Ctl::Normal => {}
                            other => return Ok(other),
                        }
                    }
                }
                Stmt::While(s) => {
                    let mut broke = false;
                    loop {
                        self.step()?;
                        let id = self.id(f, "cond", s.test.range(), b'e');
                        let v = self.eval(f, &s.test, depth);
                        let rec = match &v {
                            Ok(x) => Ok(x.as_ref().map(|x| Value::Bool(x.truthy()))),
                            Err(Abort::Raise { exc, msg }) => Err(Abort::Raise {
                                exc: exc.clone(),
                                msg: msg.clone(),
                            }),
                            Err(Abort::Budget(r)) => Err(Abort::Budget(r.clone())),
                        };
                        self.record(
                            f,
                            id,
                            NodeKind::Condition,
                            "while".into(),
                            &rec,
                            Provenance::Computed,
                        );
                        match v? {
                            Some(x) if x.truthy() => {}
                            Some(_) => break,
                            None => {
                                return Ok(Ctl::Blocked(
                                    "unknown loop condition: the loop cannot be followed".into(),
                                ));
                            }
                        }
                        match self.block(f, &s.body, depth)? {
                            Ctl::Normal | Ctl::Continue => {}
                            Ctl::Break => {
                                broke = true;
                                break;
                            }
                            other => return Ok(other),
                        }
                    }
                    if !broke {
                        match self.block(f, &s.orelse, depth)? {
                            Ctl::Normal => {}
                            other => return Ok(other),
                        }
                    }
                }
                Stmt::Break(_) => return Ok(Ctl::Break),
                Stmt::Continue(_) => return Ok(Ctl::Continue),
                Stmt::Return(s) => {
                    let id = self.id(f, "ret", stmt.range(), b'r');
                    let v = match &s.value {
                        Some(e) => self.eval(f, e, depth),
                        None => Ok(Some(Value::None)),
                    };
                    self.record(
                        f,
                        id,
                        NodeKind::Return,
                        "return".into(),
                        &v,
                        Provenance::Computed,
                    );
                    return Ok(Ctl::Return(v?));
                }
                Stmt::If(s) => {
                    let mut clauses: Vec<(Option<&Expr>, &[Stmt])> =
                        vec![(Some(s.test.as_ref()), s.body.as_slice())];
                    clauses.extend(
                        s.elif_else_clauses
                            .iter()
                            .map(|c| (c.test.as_ref(), c.body.as_slice())),
                    );
                    for (test, body) in clauses {
                        let taken = match test {
                            Some(t) => {
                                let id = self.id(f, "cond", t.range(), b'e');
                                let v = self.eval(f, t, depth);
                                let truth = v
                                    .as_ref()
                                    .ok()
                                    .map(|x| x.as_ref().map(|x| Value::Bool(x.truthy())));
                                let rec = match &v {
                                    Ok(_) => Ok(truth.flatten()),
                                    Err(Abort::Raise { exc, msg }) => Err(Abort::Raise {
                                        exc: exc.clone(),
                                        msg: msg.clone(),
                                    }),
                                    Err(Abort::Budget(r)) => Err(Abort::Budget(r.clone())),
                                };
                                self.record(
                                    f,
                                    id,
                                    NodeKind::Condition,
                                    "if".into(),
                                    &rec,
                                    Provenance::Computed,
                                );
                                match v? {
                                    Some(x) => x.truthy(),
                                    None => {
                                        return Ok(Ctl::Blocked(
                                            "unknown predicate: branch cannot be chosen".into(),
                                        ));
                                    }
                                }
                            }
                            None => true,
                        };
                        if taken {
                            match self.block(f, body, depth)? {
                                Ctl::Normal => break,
                                other => return Ok(other),
                            }
                        }
                    }
                }
                Stmt::Import(_) | Stmt::ImportFrom(_) => {
                    let package = f.module.path.ends_with("__init__.py");
                    for (local, target) in
                        super::enums::import_aliases(&f.module_name, package, stmt)
                    {
                        f.imports.insert(local, target);
                    }
                }
                Stmt::Try(s) => {
                    if s.is_star {
                        return Ok(Ctl::Blocked(
                            "except* is outside the simulation subset".into(),
                        ));
                    }
                    let outcome: R<Ctl> = match self.block(f, &s.body, depth) {
                        Ok(Ctl::Normal) => self.block(f, &s.orelse, depth),
                        Ok(other) => Ok(other),
                        Err(Abort::Raise { exc, msg }) => {
                            let mut handled = None;
                            for h in &s.handlers {
                                let ast::ExceptHandler::ExceptHandler(h) = h;
                                let names: Vec<String> = match h.type_.as_deref() {
                                    None => Vec::new(),
                                    Some(Expr::Tuple(t)) => t
                                        .elts
                                        .iter()
                                        .map(|e| f.module.text[e.range()].to_owned())
                                        .collect(),
                                    Some(e) => vec![f.module.text[e.range()].to_owned()],
                                };
                                let matched = if h.type_.is_none() {
                                    Some(true)
                                } else {
                                    let mut m = Some(false);
                                    for n in &names {
                                        match exception_matches(&exc, n) {
                                            Some(true) => {
                                                m = Some(true);
                                                break;
                                            }
                                            Some(false) => {}
                                            None => m = None,
                                        }
                                    }
                                    m
                                };
                                match matched {
                                    Some(true) => {
                                        handled = Some(h);
                                        break;
                                    }
                                    Some(false) => {}
                                    None => {
                                        return Ok(Ctl::Blocked(format!(
                                            "cannot tell whether {exc} is caught by except {}",
                                            names.join(", ")
                                        )));
                                    }
                                }
                            }
                            match handled {
                                Some(h) => {
                                    if let Some(name) = &h.name {
                                        // Exception objects are not modeled.
                                        f.env.insert(name.id.to_string(), None);
                                    }
                                    let saved = f.handling.replace((exc, msg));
                                    let r = self.block(f, &h.body, depth);
                                    f.handling = saved;
                                    r
                                }
                                None => Err(Abort::Raise { exc, msg }),
                            }
                        }
                        Err(budget) => return Err(budget),
                    };
                    if s.finalbody.is_empty() {
                        match outcome? {
                            Ctl::Normal => {}
                            other => return Ok(other),
                        }
                    } else {
                        match self.block(f, &s.finalbody, depth)? {
                            Ctl::Normal => match outcome? {
                                Ctl::Normal => {}
                                other => return Ok(other),
                            },
                            // return/break in finally overrides the try outcome.
                            other => return Ok(other),
                        }
                    }
                }
                Stmt::Raise(r) if r.exc.is_none() && f.handling.is_some() => {
                    let (exc, msg) = f.handling.clone().unwrap_or_default();
                    return Err(Abort::Raise { exc, msg });
                }
                Stmt::Raise(r) => {
                    let (exc, msg) = match r.exc.as_deref() {
                        Some(Expr::Call(c)) => {
                            let name = f.module.text[c.func.range()].to_owned();
                            let msg = match c.arguments.args.first() {
                                Some(Expr::StringLiteral(s)) => s.value.to_str().to_owned(),
                                _ => String::new(),
                            };
                            (name, msg)
                        }
                        Some(e) => (f.module.text[e.range()].to_owned(), String::new()),
                        None => (
                            "RuntimeError".into(),
                            "re-raise outside an exception handler".into(),
                        ),
                    };
                    return Err(Abort::Raise { exc, msg });
                }
                other => {
                    let kind = format!("{other:?}");
                    let kind = kind.split(['(', ' ', '{']).next().unwrap_or("?").to_owned();
                    return Ok(Ctl::Blocked(format!(
                        "statement {kind} is outside the simulation subset"
                    )));
                }
            }
        }
        Ok(Ctl::Normal)
    }

    fn binop(&mut self, op: Operator, l: Val, r: Val) -> R<Val> {
        let (Some(l), Some(r)) = (l, r) else {
            return Ok(None);
        };
        let op = match op {
            Operator::Add => BinOp::Add,
            Operator::Sub => BinOp::Sub,
            Operator::Mult => BinOp::Mul,
            Operator::Div => BinOp::Div,
            Operator::FloorDiv => BinOp::FloorDiv,
            Operator::Mod => BinOp::Mod,
            other => {
                return Ok(self.unknown(format!(
                    "operator {other:?} is outside the simulation subset"
                )));
            }
        };
        self.flow(value::binop(op, &l, &r))
    }

    fn flow(&mut self, flow: Flow) -> R<Val> {
        match flow {
            Flow::Value(v) => Ok(Some(v)),
            Flow::Raise { exc, msg } => Err(Abort::Raise { exc, msg }),
            Flow::Unknown(reason) => Ok(self.unknown(reason)),
        }
    }

    fn eval(&mut self, f: &mut Frame<'_>, expr: &Expr, depth: usize) -> R<Val> {
        self.step()?;
        if let Some(v) = literal(expr) {
            return Ok(Some(v));
        }
        match expr {
            Expr::Name(n) => match f.env.get(n.id.as_str()) {
                Some(v) => {
                    if v.is_none() {
                        self.reason
                            .get_or_insert_with(|| format!("'{}' is unknown", n.id));
                    }
                    Ok(v.clone())
                }
                None if f.locals.contains(n.id.as_str()) && !f.imports.contains_key(n.id.as_str()) => Ok(self.unknown(format!(
                    "local '{}' is read before it is assigned on this path",
                    n.id
                ))),
                None => match self
                    .snap
                    .enums()
                    .resolve(&f.module_name, &[n.id.as_str()])
                    .and_then(|full| self.snap.enums().constant(&full).or_else(|| stdlib_constant(&full)))
                {
                    Some(v) => Ok(Some(v)),
                    None => Ok(self.unknown(format!(
                        "name '{}' is not a local of {} or a module constant",
                        n.id, f.symbol
                    ))),
                },
            },
            Expr::BinOp(b) => {
                let l = self.eval(f, &b.left, depth)?;
                let r = self.eval(f, &b.right, depth)?;
                self.binop(b.op, l, r)
            }
            Expr::UnaryOp(u) => {
                let v = self.eval(f, &u.operand, depth)?;
                let Some(v) = v else { return Ok(None) };
                match u.op {
                    UnaryOp::Not => Ok(Some(Value::Bool(!v.truthy()))),
                    UnaryOp::USub => self.flow(value::negate(&v)),
                    UnaryOp::UAdd => match v {
                        Value::Int(_) | Value::Bool(_) | Value::Float(_) => {
                            self.flow(value::binop(BinOp::Add, &Value::Int(0), &v))
                        }
                        other => self.flow(value::raise(
                            "TypeError",
                            &format!("bad operand type for unary +: '{}'", other.type_name()),
                        )),
                    },
                    UnaryOp::Invert => {
                        Ok(self.unknown("operator ~ is outside the simulation subset"))
                    }
                }
            }
            Expr::BoolOp(b) => {
                // Python returns the deciding operand and evaluates no further.
                let mut last = Some(Value::None);
                for (i, e) in b.values.iter().enumerate() {
                    last = self.eval(f, e, depth)?;
                    let Some(v) = last.clone() else {
                        if i + 1 < b.values.len() {
                            f.blocked =
                                Some("unknown operand: short-circuit cannot be decided".into());
                        }
                        return Ok(None);
                    };
                    let stop = match b.op {
                        ast::BoolOp::And => !v.truthy(),
                        ast::BoolOp::Or => v.truthy(),
                    };
                    if stop {
                        break;
                    }
                }
                Ok(last)
            }
            Expr::Compare(c) => {
                let mut left = self.eval(f, &c.operands[0], depth)?;
                let mut result = Some(Value::Bool(true));
                for (i, (op, right_expr)) in c.ops.iter().zip(c.operands[1..].iter()).enumerate() {
                    let last = i + 2 >= c.operands.len();
                    let membership = matches!(op, ast::CmpOp::In | ast::CmpOp::NotIn);
                    let elements = match right_expr {
                        Expr::Tuple(x) if membership => Some(&x.elts),
                        Expr::List(x) if membership => Some(&x.elts),
                        Expr::Set(x) if membership => Some(&x.elts),
                        _ => None,
                    };
                    let (right, outcome) = if let Some(elts) = elements {
                        let mut items = Vec::new();
                        for e in elts.iter() {
                            if matches!(e, Expr::Starred(_)) {
                                return Ok(
                                    self.unknown("starred items are outside the simulation subset")
                                );
                            }
                            items.push(self.eval(f, e, depth)?);
                        }
                        if !last {
                            return Ok(self.unknown("a container in a comparison chain is outside the simulation subset"));
                        }
                        let found = match &left {
                            Some(l) => member_of(l, &items),
                            None => Flow::Unknown(String::new()),
                        };
                        (None, found)
                    } else {
                        let right = self.eval(f, right_expr, depth)?;
                        let custom = match (&left, &right) {
                            (Some(l), Some(r)) => self.enum_order(op, l, r, depth)?,
                            _ => None,
                        };
                        let outcome = match (&left, &right) {
                            _ if custom.is_some() => match custom.clone().flatten() {
                                Some(v) => Flow::Value(v),
                                None => Flow::Unknown(self.reason.clone().unwrap_or_else(|| "custom comparison result is unknown".into())),
                            },
                            (Some(l), Some(r)) => match op {
                                ast::CmpOp::Lt => value::compare(CmpOp::Lt, l, r),
                                ast::CmpOp::LtE => value::compare(CmpOp::LtE, l, r),
                                ast::CmpOp::Gt => value::compare(CmpOp::Gt, l, r),
                                ast::CmpOp::GtE => value::compare(CmpOp::GtE, l, r),
                                ast::CmpOp::Eq => value::compare(CmpOp::Eq, l, r),
                                ast::CmpOp::NotEq => value::compare(CmpOp::NotEq, l, r),
                                ast::CmpOp::Is | ast::CmpOp::IsNot => value::identical(l, r),
                                ast::CmpOp::In | ast::CmpOp::NotIn => value::contains(l, r),
                            },
                            _ => Flow::Unknown(String::new()),
                        };
                        (right, outcome)
                    };
                    let negated = matches!(op, ast::CmpOp::IsNot | ast::CmpOp::NotIn);
                    result = match outcome {
                        Flow::Unknown(r) if r.is_empty() => None,
                        other => self
                            .flow(other)?
                            .map(|v| if negated { Value::Bool(!v.truthy()) } else { v }),
                    };
                    match &result {
                        Some(r) if !r.truthy() => break,
                        Some(_) => {}
                        None => {
                            if !last {
                                f.blocked =
                                    Some("unknown comparison in a chain cannot be decided".into());
                            }
                            return Ok(None);
                        }
                    }
                    left = right;
                }
                Ok(result)
            }
            Expr::Attribute(a) => {
                if let Some(parts) = dotted(expr)
                    && !shadowed(f, parts[0])
                    && let Some(full) = self.resolve_in(f, &parts)
                {
                    if let Some(v) = self.snap.enums().member_by_symbol(&full) {
                        return Ok(Some(v));
                    }
                    if let Some(v) = self.snap.enums().constant(&full).or_else(|| stdlib_constant(&full)) {
                        return Ok(Some(v));
                    }
                    if let Some((class, name)) = full.rsplit_once('.')
                        && self.snap.enums().records.contains_key(class)
                        && let Some(v) = self.snap.enums().class_attr(class, name)
                    {
                        return Ok(Some(v));
                    }
                    if let Some((class, name)) = full.rsplit_once('.')
                        && self.snap.enums().classes.contains_key(class)
                    {
                        let short = class.rsplit('.').next().unwrap_or(class);
                        return Err(Abort::Raise {
                            exc: "AttributeError".into(),
                            msg: format!("type object '{short}' has no attribute '{name}'"),
                        });
                    }
                }
                let obj = self.eval(f, &a.value, depth)?;
                let Some(obj) = obj else { return Ok(None) };
                if let Value::Object(o) = &obj
                    && a.attr.id.as_str() != "__class__"
                {
                    let attr = a.attr.id.as_str();
                    if let Some(v) = o.get(attr) {
                        return Ok(Some(v));
                    }
                    let found = self.snap.enums().find_method(&o.class, attr).map(|(s, k)| (s, k.to_owned()));
                    if let Some((symbol, kind)) = found {
                        if kind == "property" {
                            return self.invoke(
                                &symbol,
                                Binding::Call { args: vec![Some(obj.clone())], kwargs: Vec::new() },
                                depth + 1,
                            );
                        }
                        return Ok(self.unknown(format!(
                            "the bound method {attr} as a value is outside the simulation subset"
                        )));
                    }
                    if let Some(v) = self.snap.enums().class_attr(&o.class, attr) {
                        return Ok(Some(v));
                    }
                    return Err(Abort::Raise {
                        exc: "AttributeError".into(),
                        msg: format!("'{}' object has no attribute '{attr}'", o.class_name()),
                    });
                }
                let int = |v: i64| Ok(Some(Value::Int(v)));
                match (&obj, a.attr.id.as_str()) {
                    (Value::Enum(m), "__class__") => Ok(Some(Value::Class(m.class.as_str().into()))),
                    (Value::Object(o), "__class__") => Ok(Some(Value::Class(o.class.as_str().into()))),
                    (Value::Date(d), "year") => int(d.year as i64),
                    (Value::Date(d), "month") => int(d.month as i64),
                    (Value::Date(d), "day") => int(d.day as i64),
                    (Value::DateTime(d), "year") => int(d.date.year as i64),
                    (Value::DateTime(d), "month") => int(d.date.month as i64),
                    (Value::DateTime(d), "day") => int(d.date.day as i64),
                    (Value::DateTime(d), "hour") => int(d.hour as i64),
                    (Value::DateTime(d), "minute") => int(d.minute as i64),
                    (Value::DateTime(d), "second") => int(d.second as i64),
                    (Value::DateTime(d), "microsecond") => int(d.micro as i64),
                    (Value::TimeDelta(d), "days") => int(d.days),
                    (Value::TimeDelta(d), "seconds") => int(d.seconds),
                    (Value::TimeDelta(d), "microseconds") => int(d.micro),
                    (Value::Enum(m), "name") => Ok(Some(Value::str(&m.name))),
                    (Value::Enum(m), "value") => match &m.value {
                        Some(v) => Ok(Some(v.clone())),
                        None => {
                            Ok(self.unknown(format!("value of {} is not a literal", m.symbol())))
                        }
                    },
                    (_, attr) => Ok(self.unknown(format!(
                        "attribute .{attr} of a {} is outside the simulation subset",
                        obj.type_name()
                    ))),
                }
            }
            Expr::If(i) => {
                let t = self.eval(f, &i.test, depth)?;
                match t {
                    Some(t) if t.truthy() => self.eval(f, &i.body, depth),
                    Some(_) => self.eval(f, &i.orelse, depth),
                    None => {
                        f.blocked = Some("unknown test in a conditional expression".into());
                        Ok(None)
                    }
                }
            }
            Expr::Call(call) => self.call(f, expr, call, depth),
            Expr::List(l) => {
                let mut items = Vec::new();
                for e in l.elts.iter() {
                    if matches!(e, Expr::Starred(_)) {
                        return Ok(self.unknown("starred items are outside the simulation subset"));
                    }
                    let Some(v) = self.eval(f, e, depth)? else { return Ok(None) };
                    items.push(v);
                }
                Ok(Some(Value::list(items)))
            }
            Expr::Tuple(l) => {
                let mut items = Vec::new();
                for e in l.elts.iter() {
                    if matches!(e, Expr::Starred(_)) {
                        return Ok(self.unknown("starred items are outside the simulation subset"));
                    }
                    let Some(v) = self.eval(f, e, depth)? else { return Ok(None) };
                    items.push(v);
                }
                Ok(Some(Value::tuple(items)))
            }
            Expr::Dict(d) => {
                let out = Value::dict(Vec::new());
                let Value::Dict(cell) = &out else { unreachable!() };
                for item in &d.items {
                    let Some(k) = &item.key else {
                        return Ok(self.unknown("**unpacking in a dict is outside the simulation subset"));
                    };
                    let Some(k) = self.eval(f, k, depth)? else { return Ok(None) };
                    let Some(v) = self.eval(f, &item.value, depth)? else { return Ok(None) };
                    self.flow(value::dict_set(cell, k, v))?;
                }
                Ok(Some(out))
            }
            Expr::Subscript(s) => {
                // `Color["RED"]`: a member by name.
                if let Some(parts) = dotted(&s.value)
                    && !shadowed(f, parts[0])
                    && let Some(class) = self.resolve_in(f, &parts)
                    && self.snap.enums().classes.contains_key(&class)
                {
                    let Some(key) = self.eval(f, &s.slice, depth)? else { return Ok(None) };
                    let found = as_str(&key).and_then(|k| self.snap.enums().member(&class, k));
                    return match found {
                        Some(m) => Ok(Some(m)),
                        None => Err(Abort::Raise { exc: "KeyError".into(), msg: key.to_string() }),
                    };
                }
                let Some(obj) = self.eval(f, &s.value, depth)? else { return Ok(None) };
                if let Expr::Slice(sl) = s.slice.as_ref() {
                    let mut bound = |e: &Option<Box<Expr>>| -> R<Val> {
                        match e {
                            Some(e) => self.eval(f, e, depth),
                            None => Ok(Some(Value::None)),
                        }
                    };
                    let (lo, hi, st) = (bound(&sl.lower)?, bound(&sl.upper)?, bound(&sl.step)?);
                    let (Some(lo), Some(hi), Some(st)) = (lo, hi, st) else { return Ok(None) };
                    return self.flow(value::slice(&obj, &lo, &hi, &st));
                }
                let Some(key) = self.eval(f, &s.slice, depth)? else { return Ok(None) };
                self.flow(value::index(&obj, &key))
            }
            Expr::ListComp(c) => {
                let mut acc = Vec::new();
                match self.comprehension(f, &c.generators, 0, &CompKind::List(&c.elt), &mut acc, depth)? {
                    CompEnd::Unknown(r) => Ok(self.unknown(r)),
                    _ => Ok(Some(Value::list(acc.into_iter().map(|(_, v)| v).collect()))),
                }
            }
            Expr::DictComp(c) => {
                let mut acc = Vec::new();
                let Some(key) = c.key.as_deref() else {
                    return Ok(self.unknown("dict unpacking in a comprehension is outside the simulation subset"));
                };
                match self.comprehension(f, &c.generators, 0, &CompKind::Dict(key, &c.value), &mut acc, depth)? {
                    CompEnd::Unknown(r) => Ok(self.unknown(r)),
                    _ => {
                        let out = Value::dict(Vec::new());
                        let Value::Dict(cell) = &out else { unreachable!() };
                        for (k, v) in acc {
                            self.flow(value::dict_set(cell, k, v))?;
                        }
                        Ok(Some(out))
                    }
                }
            }
            Expr::Generator(_) => Ok(self.unknown(
                "generator expressions are simulated only as the argument of sum, min, max, any, all, sorted, list, tuple or str.join",
            )),
            Expr::FString(fs) => self.fstring(f, fs, depth),
            Expr::BytesLiteral(_) => {
                Ok(self.unknown("bytes values are outside the simulation subset"))
            }
            other => {
                let kind = format!("{other:?}");
                let kind = kind.split(['(', ' ', '{']).next().unwrap_or("?").to_owned();
                Ok(self.unknown(format!(
                    "expression {kind} is outside the simulation subset"
                )))
            }
        }
    }

    /// Bind `v` to an assignment target. `Some(ctl)` stops the block.
    fn assign(&mut self, f: &mut Frame<'_>, target: &Expr, v: Val, depth: usize) -> R<Option<Ctl>> {
        match target {
            Expr::Name(n) => {
                f.env.insert(n.id.to_string(), v);
                Ok(None)
            }
            Expr::Tuple(_) | Expr::List(_) => {
                let elts = match target {
                    Expr::Tuple(x) => &x.elts,
                    Expr::List(x) => &x.elts,
                    _ => unreachable!(),
                };
                if elts.iter().any(|e| matches!(e, Expr::Starred(_))) {
                    return Ok(Some(Ctl::Blocked(
                        "starred assignment is outside the simulation subset".into(),
                    )));
                }
                let items = match &v {
                    Some(v) => Some(match value::iterate(v) {
                        Ok(items) => items,
                        Err(e) => {
                            self.flow(e)?;
                            return Ok(Some(Ctl::Blocked(self.reason.clone().unwrap_or_default())));
                        }
                    }),
                    None => None,
                };
                if let Some(items) = &items
                    && items.len() != elts.len()
                {
                    let msg = if items.len() > elts.len() {
                        format!("too many values to unpack (expected {})", elts.len())
                    } else {
                        format!(
                            "not enough values to unpack (expected {}, got {})",
                            elts.len(),
                            items.len()
                        )
                    };
                    return Err(Abort::Raise {
                        exc: "ValueError".into(),
                        msg,
                    });
                }
                for (i, e) in elts.iter().enumerate() {
                    let item = items.as_ref().map(|x| x[i].clone());
                    if let Some(ctl) = self.assign(f, e, item, depth)? {
                        return Ok(Some(ctl));
                    }
                }
                Ok(None)
            }
            Expr::Subscript(s) => {
                let obj = self.eval(f, &s.value, depth)?;
                let key = self.eval(f, &s.slice, depth)?;
                match (obj, key, v) {
                    (Some(obj), Some(key), Some(v)) => self.store_item(&obj, key, v),
                    _ => Ok(Some(Ctl::Blocked(
                        "item assignment with an unknown container, key or value".into(),
                    ))),
                }
            }
            Expr::Attribute(a) => {
                let obj = self.eval(f, &a.value, depth)?;
                match (obj, v) {
                    (Some(Value::Object(o)), Some(v)) => {
                        self.set_attr(&o, a.attr.id.as_str(), v)?;
                        Ok(None)
                    }
                    (Some(other), Some(_)) if !matches!(other, Value::Object(_)) => {
                        Err(Abort::Raise {
                            exc: "AttributeError".into(),
                            msg: format!(
                                "'{}' object has no attribute '{}' and no __dict__ for setting new attributes",
                                other.type_name(),
                                a.attr.id
                            ),
                        })
                    }
                    _ => Ok(Some(Ctl::Blocked(
                        "attribute assignment with an unknown object or value".into(),
                    ))),
                }
            }
            _ => Ok(Some(Ctl::Blocked(format!(
                "assignment to {} is outside the simulation subset",
                f.module.text[target.range()].to_owned()
            )))),
        }
    }

    /// Resolve a name chain with the function's own imports first.
    fn resolve_in(&self, f: &Frame<'_>, parts: &[&str]) -> Option<String> {
        if let Some(target) = f.imports.get(parts[0]) {
            let full = std::iter::once(target.as_str())
                .chain(parts[1..].iter().copied())
                .collect::<Vec<_>>()
                .join(".");
            return Some(self.snap.enums().resolve_dotted(full));
        }
        self.snap.enums().resolve(&f.module_name, parts)
    }

    /// Ordering of Enum members whose class defines comparison methods
    /// (directly or through `functools.total_ordering`). `None` when the
    /// default rules apply; `Some(None)` when the result is unknown.
    fn enum_order(
        &mut self,
        op: &ast::CmpOp,
        l: &Value,
        r: &Value,
        depth: usize,
    ) -> R<Option<Val>> {
        let Value::Enum(m) = l else { return Ok(None) };
        let Some(def) = self.snap.enums().classes.get(&m.class).cloned() else {
            return Ok(None);
        };
        let name = match op {
            ast::CmpOp::Lt => "__lt__",
            ast::CmpOp::LtE => "__le__",
            ast::CmpOp::Gt => "__gt__",
            ast::CmpOp::GtE => "__ge__",
            _ => return Ok(None),
        };
        let class = m.class.clone();
        let call = |me: &mut Self, method: &str| -> R<Val> {
            let symbol = format!("{class}.{method}");
            me.invoke(
                &symbol,
                Binding::Call {
                    args: vec![Some(l.clone()), Some(r.clone())],
                    kwargs: Vec::new(),
                },
                depth + 1,
            )
        };
        if def.methods.iter().any(|x| x == name) {
            return Ok(Some(call(self, name)?.map(|v| Value::Bool(v.truthy()))));
        }
        if !(def.total_ordering && def.methods.iter().any(|x| x == "__lt__")) {
            return Ok(None);
        }
        // functools.total_ordering derived from __lt__.
        let Some(lt) = call(self, "__lt__")? else {
            return Ok(Some(None));
        };
        let eq = match value::equals(l, r) {
            Ok(b) => b,
            Err(_) => return Ok(Some(None)),
        };
        let v = match name {
            "__gt__" => !lt.truthy() && !eq,
            "__le__" => lt.truthy() || eq,
            _ => !lt.truthy(),
        };
        Ok(Some(Some(Value::Bool(v))))
    }

    fn set_attr(&mut self, o: &std::rc::Rc<value::Object>, name: &str, v: Value) -> R<()> {
        match o.kind {
            value::ObjectKind::NamedTuple => Err(Abort::Raise {
                exc: "AttributeError".into(),
                msg: format!("can't set attribute '{name}'"),
            }),
            value::ObjectKind::Dataclass if o.frozen => Err(Abort::Raise {
                exc: "FrozenInstanceError".into(),
                msg: format!("cannot assign to field '{name}'"),
            }),
            _ => {
                o.set(name, v);
                Ok(())
            }
        }
    }

    /// `Class(args)` for a class of the snapshot.
    fn construct(
        &mut self,
        class: &str,
        args: Vec<Val>,
        kwargs: Vec<(String, Val)>,
        depth: usize,
    ) -> R<Val> {
        use super::enums::{FieldDefault, RecordKind};
        let Some(def) = self.snap.enums().record_def(class).cloned() else {
            return Ok(self.unknown(format!("class {class} is not defined")));
        };
        if let Some(why) = &def.opaque {
            return Ok(self.unknown(format!(
                "instances of {class} are outside the simulation subset ({why})"
            )));
        }
        let short = class.rsplit('.').next().unwrap_or(class).to_owned();
        let kind = match def.kind {
            RecordKind::Dataclass => value::ObjectKind::Dataclass,
            RecordKind::NamedTuple => value::ObjectKind::NamedTuple,
            RecordKind::Plain => value::ObjectKind::Plain,
        };
        let obj = std::rc::Rc::new(value::Object {
            class: class.to_owned(),
            kind,
            frozen: def.frozen,
            eq: def.eq,
            order: def.order,
            fields: if def.kind == RecordKind::Plain {
                Vec::new()
            } else {
                def.fields.iter().map(|f| f.name.clone()).collect()
            },
            attrs: std::cell::RefCell::new(Vec::new()),
            unresolved: false,
        });
        if def.kind == RecordKind::Plain {
            let init = self
                .snap
                .enums()
                .find_method(class, "__init__")
                .map(|(s, _)| s);
            match init {
                Some(symbol) => {
                    let mut all = vec![Some(Value::Object(obj.clone()))];
                    all.extend(args);
                    let r = self.invoke(&symbol, Binding::Call { args: all, kwargs }, depth + 1)?;
                    if r.is_none() {
                        return Ok(None);
                    }
                }
                None if args.is_empty() && kwargs.is_empty() => {}
                None => {
                    return Err(Abort::Raise {
                        exc: "TypeError".into(),
                        msg: format!("{short}() takes no arguments"),
                    });
                }
            }
            return Ok(Some(Value::Object(obj)));
        }
        let what = if def.kind == RecordKind::NamedTuple {
            "__new__"
        } else {
            "__init__"
        };
        if args.len() > def.fields.len() {
            return Err(Abort::Raise {
                exc: "TypeError".into(),
                msg: format!(
                    "{short}.{what}() takes {} positional arguments but {} were given",
                    def.fields.len() + 1,
                    args.len() + 1
                ),
            });
        }
        let mut values: Vec<Option<Val>> = vec![None; def.fields.len()];
        for (i, a) in args.into_iter().enumerate() {
            values[i] = Some(a);
        }
        for (name, v) in kwargs {
            let Some(i) = def.fields.iter().position(|f| f.name == name) else {
                return Err(Abort::Raise {
                    exc: "TypeError".into(),
                    msg: format!("{short}.{what}() got an unexpected keyword argument '{name}'"),
                });
            };
            if values[i].is_some() {
                return Err(Abort::Raise {
                    exc: "TypeError".into(),
                    msg: format!("{short}.{what}() got multiple values for argument '{name}'"),
                });
            }
            values[i] = Some(v);
        }
        let mut attrs = Vec::new();
        for (fd, v) in def.fields.iter().zip(values) {
            let v = match (v, &fd.default) {
                (Some(v), _) => v,
                (None, FieldDefault::Literal(l)) => Some(Value::from_json_lit(l)),
                (None, FieldDefault::Opaque) => {
                    return Ok(self.unknown(format!(
                        "the default of {short}.{} is not a literal",
                        fd.name
                    )));
                }
                (None, FieldDefault::Required) => {
                    return Err(Abort::Raise {
                        exc: "TypeError".into(),
                        msg: format!(
                            "{short}.{what}() missing 1 required positional argument: '{}'",
                            fd.name
                        ),
                    });
                }
            };
            let Some(v) = v else {
                return Ok(self.unknown(format!("field '{}' of {short} is unknown", fd.name)));
            };
            attrs.push((fd.name.clone(), v));
        }
        *obj.attrs.borrow_mut() = attrs;
        if def.kind == RecordKind::Dataclass
            && let Some((symbol, "")) = self
                .snap
                .enums()
                .find_method(class, "__post_init__")
                .map(|(s, k)| (s, k.to_owned()))
                .as_ref()
                .map(|(s, k)| (s.clone(), k.as_str()))
        {
            let r = self.invoke(
                &symbol,
                Binding::Call {
                    args: vec![Some(Value::Object(obj.clone()))],
                    kwargs: Vec::new(),
                },
                depth + 1,
            )?;
            if r.is_none() {
                return Ok(None);
            }
        }
        Ok(Some(Value::Object(obj)))
    }

    /// `isinstance(x, T)` for builtin types and classes of the snapshot.
    fn isinstance(
        &mut self,
        f: &mut Frame<'_>,
        call: &ast::ExprCall,
        depth: usize,
    ) -> R<Option<Val>> {
        let [x, types] = &*call.arguments.args else {
            return Ok(None);
        };
        if !call.arguments.keywords.is_empty() {
            return Ok(None);
        }
        let exprs: Vec<&Expr> = match types {
            Expr::Tuple(t) => t.elts.iter().collect(),
            other => vec![other],
        };
        let mut names = Vec::new();
        for e in exprs {
            let Some(parts) = dotted(e) else {
                return Ok(None);
            };
            if parts.len() == 1
                && !f.env.contains_key(parts[0])
                && !f.locals.contains(parts[0])
                && matches!(
                    parts[0],
                    "int" | "float" | "str" | "bool" | "list" | "tuple" | "dict"
                )
                && self.resolve_in(f, &parts).is_none()
            {
                names.push(parts[0].to_owned());
                continue;
            }
            match self.resolve_in(f, &parts) {
                Some(full)
                    if self.snap.enums().records.contains_key(&full)
                        || self.snap.enums().classes.contains_key(&full)
                        || matches!(
                            full.as_str(),
                            "datetime.date"
                                | "datetime.datetime"
                                | "datetime.timedelta"
                                | "decimal.Decimal"
                        ) =>
                {
                    names.push(full)
                }
                _ => return Ok(None),
            }
        }
        let Some(v) = self.eval(f, x, depth)? else {
            return Ok(Some(None));
        };
        let is = |name: &str| -> bool {
            match (name, &v) {
                ("int", Value::Int(_) | Value::Bool(_)) => true,
                ("int", Value::Enum(m)) => m.kind == value::EnumKind::Int,
                ("str", Value::Str(_)) => true,
                ("str", Value::Enum(m)) => m.kind == value::EnumKind::Str,
                ("float", Value::Float(_))
                | ("bool", Value::Bool(_))
                | ("list", Value::List(_))
                | ("dict", Value::Dict(_)) => true,
                ("tuple", Value::Tuple(_)) => true,
                ("datetime.timedelta", Value::TimeDelta(_))
                | ("decimal.Decimal", Value::Decimal(_)) => true,
                // datetime is a subclass of date.
                ("datetime.date", Value::Date(_) | Value::DateTime(_))
                | ("datetime.datetime", Value::DateTime(_)) => true,
                ("tuple", Value::Object(o)) => o.kind == value::ObjectKind::NamedTuple,
                (class, Value::Enum(m)) => m.class == class,
                (class, Value::Object(o)) => {
                    o.class == class
                        || self
                            .snap
                            .enums()
                            .record_def(&o.class)
                            .is_some_and(|r| r.bases.iter().any(|b| b == class))
                }
                _ => false,
            }
        };
        Ok(Some(Some(Value::Bool(names.iter().any(|n| is(n))))))
    }

    /// `obj[key] = v` for lists and dicts.
    fn store_item(&mut self, obj: &Value, key: Value, v: Value) -> R<Option<Ctl>> {
        match obj {
            Value::Dict(d) => {
                self.flow(value::dict_set(d, key, v))?;
                Ok(None)
            }
            Value::List(l) => {
                let len = l.borrow().len() as i64;
                let i = match key {
                    Value::Int(i) => i,
                    Value::Bool(b) => b as i64,
                    other => {
                        return Err(Abort::Raise {
                            exc: "TypeError".into(),
                            msg: format!(
                                "list indices must be integers or slices, not {}",
                                other.type_name()
                            ),
                        });
                    }
                };
                let j = if i < 0 { i + len } else { i };
                if !(0..len).contains(&j) {
                    return Err(Abort::Raise {
                        exc: "IndexError".into(),
                        msg: "list assignment index out of range".into(),
                    });
                }
                l.borrow_mut()[j as usize] = v;
                Ok(None)
            }
            other => Err(Abort::Raise {
                exc: "TypeError".into(),
                msg: format!(
                    "'{}' object does not support item assignment",
                    other.type_name()
                ),
            }),
        }
    }

    /// Evaluate comprehension generators from `idx`, collecting into `acc`
    /// (values, or key/value pairs). Names bound by the comprehension do not
    /// leak into the function.
    fn comprehension(
        &mut self,
        f: &mut Frame<'_>,
        gens: &[ast::Comprehension],
        idx: usize,
        kind: &CompKind<'_>,
        acc: &mut Vec<(Value, Value)>,
        depth: usize,
    ) -> R<CompEnd> {
        let Some(g) = gens.get(idx) else {
            match kind {
                CompKind::List(e) => {
                    let Some(v) = self.eval(f, e, depth)? else {
                        return Ok(CompEnd::Unknown(
                            self.reason
                                .clone()
                                .unwrap_or_else(|| "unknown element".into()),
                        ));
                    };
                    acc.push((Value::None, v));
                }
                CompKind::Dict(k, v) => {
                    let (Some(k), Some(v)) = (self.eval(f, k, depth)?, self.eval(f, v, depth)?)
                    else {
                        return Ok(CompEnd::Unknown(
                            self.reason.clone().unwrap_or_else(|| "unknown item".into()),
                        ));
                    };
                    acc.push((k, v));
                }
                CompKind::AnyAll(e, all) => {
                    let Some(v) = self.eval(f, e, depth)? else {
                        return Ok(CompEnd::Unknown(
                            self.reason
                                .clone()
                                .unwrap_or_else(|| "unknown element".into()),
                        ));
                    };
                    if v.truthy() != *all {
                        return Ok(CompEnd::Decided(!*all));
                    }
                }
            }
            if acc.len() > value::MAX_ITEMS {
                return Ok(CompEnd::Unknown(
                    "comprehension produced too many items".into(),
                ));
            }
            return Ok(CompEnd::Done);
        };
        if g.is_async {
            return Ok(CompEnd::Unknown(
                "async comprehensions are outside the simulation subset".into(),
            ));
        }
        let Some(iterable) = self.eval(f, &g.iter, depth)? else {
            return Ok(CompEnd::Unknown(
                self.reason
                    .clone()
                    .unwrap_or_else(|| "unknown iterable".into()),
            ));
        };
        let items = match value::iterate(&iterable) {
            Ok(items) => items,
            Err(e) => {
                self.flow(e)?;
                return Ok(CompEnd::Unknown(self.reason.clone().unwrap_or_default()));
            }
        };
        let mut names = Vec::new();
        collect_names(&g.target, &mut names);
        let saved: Vec<(String, Option<Val>)> = names
            .iter()
            .map(|n| (n.clone(), f.env.get(n).cloned()))
            .collect();
        let mut end = CompEnd::Done;
        'items: for item in items {
            self.step()?;
            if let Some(ctl) = self.assign(f, &g.target, Some(item), depth)? {
                end = CompEnd::Unknown(match ctl {
                    Ctl::Blocked(r) => r,
                    _ => "unsupported comprehension target".into(),
                });
                break;
            }
            for cond in &g.ifs {
                match self.eval(f, cond, depth)? {
                    Some(c) if c.truthy() => {}
                    Some(_) => continue 'items,
                    None => {
                        end = CompEnd::Unknown(
                            self.reason
                                .clone()
                                .unwrap_or_else(|| "unknown condition".into()),
                        );
                        break 'items;
                    }
                }
            }
            match self.comprehension(f, gens, idx + 1, kind, acc, depth)? {
                CompEnd::Done => {}
                other => {
                    end = other;
                    break;
                }
            }
        }
        for (n, old) in saved {
            match old {
                Some(v) => {
                    f.env.insert(n, v);
                }
                None => {
                    f.env.remove(&n);
                }
            }
        }
        Ok(end)
    }

    /// Items of a call's only argument when it is a generator expression.
    fn generator_items(
        &mut self,
        f: &mut Frame<'_>,
        g: &ast::ExprGenerator,
        depth: usize,
    ) -> R<Option<Vec<Value>>> {
        let mut acc = Vec::new();
        match self.comprehension(
            f,
            &g.generators,
            0,
            &CompKind::List(&g.elt),
            &mut acc,
            depth,
        )? {
            CompEnd::Unknown(r) => {
                self.reason = Some(r);
                Ok(None)
            }
            _ => Ok(Some(acc.into_iter().map(|(_, v)| v).collect())),
        }
    }

    /// Methods of lists and dicts; `None` when `obj` is neither.
    fn container_method(&mut self, obj: &Value, method: &str, args: &[Value]) -> Option<R<Val>> {
        let raise = |exc: &str, msg: String| {
            Some(Err(Abort::Raise {
                exc: exc.into(),
                msg,
            }))
        };
        match obj {
            Value::List(l) => Some(match (method, args) {
                ("append", [x]) => {
                    if l.borrow().len() >= value::MAX_ITEMS {
                        return Some(Ok(self.unknown("list grew beyond the item limit")));
                    }
                    l.borrow_mut().push(x.clone());
                    Ok(Some(Value::None))
                }
                ("extend", [x]) => match value::iterate(x) {
                    Ok(more) => {
                        if l.borrow().len() + more.len() > value::MAX_ITEMS {
                            return Some(Ok(self.unknown("list grew beyond the item limit")));
                        }
                        l.borrow_mut().extend(more);
                        Ok(Some(Value::None))
                    }
                    Err(e) => self.flow(e),
                },
                ("insert", [i, x]) => {
                    let Value::Int(i) = i else {
                        return Some(Ok(
                            self.unknown("list.insert with a non-int index is outside the subset")
                        ));
                    };
                    let len = l.borrow().len() as i64;
                    let j = if *i < 0 {
                        (i + len).max(0)
                    } else {
                        (*i).min(len)
                    };
                    l.borrow_mut().insert(j as usize, x.clone());
                    Ok(Some(Value::None))
                }
                ("pop", []) => match l.borrow_mut().pop() {
                    Some(v) => Ok(Some(v)),
                    None => return raise("IndexError", "pop from empty list".into()),
                },
                ("pop", [Value::Int(i)]) => {
                    let len = l.borrow().len() as i64;
                    let j = if *i < 0 { i + len } else { *i };
                    if !(0..len).contains(&j) {
                        return raise("IndexError", "pop index out of range".into());
                    }
                    Ok(Some(l.borrow_mut().remove(j as usize)))
                }
                ("index", [x]) => {
                    let items = l.borrow().clone();
                    for (i, item) in items.iter().enumerate() {
                        match value::equals(item, x) {
                            Ok(true) => return Some(Ok(Some(Value::Int(i as i64)))),
                            Ok(false) => {}
                            Err(e) => return Some(self.flow(e)),
                        }
                    }
                    return raise("ValueError", format!("{x} is not in list"));
                }
                ("count", [x]) => {
                    let items = l.borrow().clone();
                    let mut n = 0;
                    for item in &items {
                        match value::equals(item, x) {
                            Ok(true) => n += 1,
                            Ok(false) => {}
                            Err(e) => return Some(self.flow(e)),
                        }
                    }
                    Ok(Some(Value::Int(n)))
                }
                ("copy", []) => Ok(Some(Value::list(l.borrow().clone()))),
                _ => Ok(self.unknown(format!(
                    "list.{method}() with these arguments is outside the simulation subset"
                ))),
            }),
            Value::Dict(d) => Some(match (method, args) {
                ("get", [k]) | ("get", [k, _]) => {
                    let found = match value::dict_find(&d.borrow(), k) {
                        Ok(found) => found,
                        Err(e) => return Some(self.flow(e)),
                    };
                    Ok(Some(match found {
                        Some(i) => d.borrow()[i].1.clone(),
                        None => args.get(1).cloned().unwrap_or(Value::None),
                    }))
                }
                ("keys", []) => Ok(Some(Value::View(
                    value::ViewKind::Keys,
                    d.borrow().iter().map(|(k, _)| k.clone()).collect(),
                ))),
                ("values", []) => Ok(Some(Value::View(
                    value::ViewKind::Values,
                    d.borrow().iter().map(|(_, v)| v.clone()).collect(),
                ))),
                ("items", []) => Ok(Some(Value::View(
                    value::ViewKind::Items,
                    d.borrow()
                        .iter()
                        .map(|(k, v)| Value::tuple(vec![k.clone(), v.clone()]))
                        .collect(),
                ))),
                ("pop", [k]) | ("pop", [k, _]) => {
                    let found = match value::dict_find(&d.borrow(), k) {
                        Ok(found) => found,
                        Err(e) => return Some(self.flow(e)),
                    };
                    match (found, args.get(1)) {
                        (Some(i), _) => Ok(Some(d.borrow_mut().remove(i).1)),
                        (None, Some(default)) => Ok(Some(default.clone())),
                        (None, None) => return raise("KeyError", k.to_string()),
                    }
                }
                ("setdefault", [k]) | ("setdefault", [k, _]) => {
                    let found = match value::dict_find(&d.borrow(), k) {
                        Ok(found) => found,
                        Err(e) => return Some(self.flow(e)),
                    };
                    match found {
                        Some(i) => Ok(Some(d.borrow()[i].1.clone())),
                        None => {
                            let v = args.get(1).cloned().unwrap_or(Value::None);
                            if let Err(e) = self.flow(value::dict_set(d, k.clone(), v.clone())) {
                                return Some(Err(e));
                            }
                            Ok(Some(v))
                        }
                    }
                }
                ("update", [Value::Dict(other)]) => {
                    let pairs = other.borrow().clone();
                    for (k, v) in pairs {
                        if let Err(e) = self.flow(value::dict_set(d, k, v)) {
                            return Some(Err(e));
                        }
                    }
                    Ok(Some(Value::None))
                }
                ("copy", []) => Ok(Some(Value::dict(d.borrow().clone()))),
                _ => Ok(self.unknown(format!(
                    "dict.{method}() with these arguments is outside the simulation subset"
                ))),
            }),
            _ => None,
        }
    }

    /// Builtins that consume a whole iterable.
    fn consume(
        &mut self,
        name: &str,
        receiver: &Option<(Val, String)>,
        items: Vec<Value>,
    ) -> R<Val> {
        match name {
            "sum" => self.flow(value::sum(&items, &Value::Int(0))),
            "min" | "max" => match items.len() {
                0 => Err(Abort::Raise {
                    exc: "ValueError".into(),
                    msg: format!("{name}() iterable argument is empty"),
                }),
                1 => Ok(items.into_iter().next()),
                _ => self.flow(value::min_max(name == "min", &items)),
            },
            "sorted" => self.flow(value::sorted(items)),
            "list" => Ok(Some(Value::list(items))),
            "tuple" => Ok(Some(Value::tuple(items))),
            "join" => {
                let sep = receiver
                    .as_ref()
                    .and_then(|(o, _)| o.as_ref())
                    .and_then(as_str)
                    .unwrap_or_default()
                    .to_owned();
                self.flow(value::join(&sep, &items))
            }
            other => Ok(self.unknown(format!("{other}() is outside the simulation subset"))),
        }
    }

    /// f-strings whose fields have no conversion or `!s`/`!r` and a literal
    /// format spec of `d` or `.Nf`.
    fn fstring(&mut self, f: &mut Frame<'_>, fs: &ast::ExprFString, depth: usize) -> R<Val> {
        let mut out = String::new();
        for part in fs.value.iter() {
            let elements = match part {
                ast::FStringPartRef::Literal(l) => {
                    out.push_str(l.value.as_ref());
                    continue;
                }
                ast::FStringPartRef::FString(x) => &x.elements,
            };
            for el in elements {
                match el {
                    ast::InterpolatedStringElement::Literal(l) => out.push_str(&l.value),
                    ast::InterpolatedStringElement::Interpolation(i) => {
                        if i.debug_text.is_some() {
                            return Ok(self
                                .unknown("f-string '=' fields are outside the simulation subset"));
                        }
                        let mut spec = String::new();
                        if let Some(fsp) = &i.format_spec {
                            for e in &fsp.elements {
                                match e {
                                    ast::InterpolatedStringElement::Literal(l) => spec.push_str(&l.value),
                                    _ => return Ok(self.unknown("nested f-string format specs are outside the simulation subset")),
                                }
                            }
                        }
                        let Some(v) = self.eval(f, &i.expression, depth)? else {
                            return Ok(None);
                        };
                        let v = match i.conversion {
                            ast::ConversionFlag::None => v,
                            ast::ConversionFlag::Str => match value::to_str(&v) {
                                Some(s) => Value::str(&s),
                                None => {
                                    return Ok(self.unknown(format!(
                                        "str() of {v} is outside the simulation subset"
                                    )));
                                }
                            },
                            ast::ConversionFlag::Repr => Value::str(&v.to_string()),
                            ast::ConversionFlag::Ascii => {
                                return Ok(self.unknown("!a is outside the simulation subset"));
                            }
                        };
                        match self.flow(value::format_value(&v, &spec))? {
                            Some(s) => out.push_str(value::as_str(&s).unwrap_or_default()),
                            None => return Ok(None),
                        }
                        if out.len() > value::MAX_STR_LEN {
                            return Ok(self.unknown(format!(
                                "strings longer than {} bytes are outside the subset",
                                value::MAX_STR_LEN
                            )));
                        }
                    }
                }
            }
        }
        Ok(Some(Value::str(&out)))
    }

    fn call(
        &mut self,
        f: &mut Frame<'_>,
        expr: &Expr,
        call: &ast::ExprCall,
        depth: usize,
    ) -> R<Val> {
        let id = self.id(f, "call", expr.range(), b'c');
        let label = f.module.text[call.func.range()].to_owned();
        let v = self.call_inner(f, &id, call, depth);
        let prov = if self.stub_calls.last().is_some_and(|s| s.callsite == id)
            && v.as_ref().is_ok_and(|x| x.is_some())
        {
            Provenance::Stub
        } else {
            Provenance::Computed
        };
        self.record(f, id, NodeKind::Callsite, label, &v, prov);
        v
    }

    fn call_inner(
        &mut self,
        f: &mut Frame<'_>,
        id: &str,
        call: &ast::ExprCall,
        depth: usize,
    ) -> R<Val> {
        // Python evaluates the callee expression, then arguments left to right.
        // `Color(value)`: look up an Enum member by value.
        let enum_class = dotted(&call.func)
            .filter(|p| !shadowed(f, p[0]))
            .and_then(|p| self.resolve_in(f, &p))
            .filter(|full| self.snap.enums().classes.contains_key(full));
        let record_class = dotted(&call.func)
            .filter(|p| !shadowed(f, p[0]))
            .and_then(|p| self.resolve_in(f, &p))
            .filter(|full| self.snap.enums().records.contains_key(full));
        let stdlib_call = dotted(&call.func)
            .filter(|p| !shadowed(f, p[0]))
            .and_then(|p| self.resolve_in(f, &p))
            .filter(|full| {
                STDLIB_CALLS.contains(&full.as_str())
                    || CLOCK_CALLS.contains(&full.as_str())
                    || MATH_CALLS.contains(&full.as_str())
            });
        if matches!(call.func.as_ref(), Expr::Name(n) if n.id.as_str() == "isinstance" && !f.env.contains_key("isinstance"))
            && let Some(r) = self.isinstance(f, call, depth)?
        {
            return Ok(r);
        }
        let mut receiver = None;
        if enum_class.is_none()
            && record_class.is_none()
            && stdlib_call.is_none()
            && let Expr::Attribute(a) = call.func.as_ref()
        {
            receiver = Some((self.eval(f, &a.value, depth)?, a.attr.id.to_string()));
        }
        // A generator expression as the only argument of a builtin that
        // consumes it (any/all lazily, the others fully).
        if let [Expr::Generator(g)] = &*call.arguments.args
            && call.arguments.keywords.is_empty()
        {
            let builtin = match (&receiver, self.snap.call_targets(id).map(Vec::as_slice)) {
                (Some((Some(obj), m)), _) if m == "join" && as_str(obj).is_some() => {
                    Some("join".to_owned())
                }
                (None, Some([t])) => t.strip_prefix("<builtin>.").map(str::to_owned),
                _ => None,
            };
            match builtin.as_deref() {
                Some(name @ ("any" | "all"))
                    if !self.stubs.contains_key(&format!("<builtin>.{name}")) =>
                {
                    let mut acc = Vec::new();
                    let all = name == "all";
                    return match self.comprehension(
                        f,
                        &g.generators,
                        0,
                        &CompKind::AnyAll(&g.elt, all),
                        &mut acc,
                        depth,
                    )? {
                        CompEnd::Done => Ok(Some(Value::Bool(all))),
                        CompEnd::Decided(b) => Ok(Some(Value::Bool(b))),
                        CompEnd::Unknown(r) => Ok(self.unknown(r)),
                    };
                }
                Some("sum" | "min" | "max" | "sorted" | "list" | "tuple" | "join") => {
                    let Some(items) = self.generator_items(f, g, depth)? else {
                        return Ok(None);
                    };
                    return self.consume(builtin.as_deref().unwrap_or_default(), &receiver, items);
                }
                _ => {
                    return Ok(
                        self.unknown("this generator expression is outside the simulation subset")
                    );
                }
            }
        }
        let mut args = Vec::new();
        for a in call.arguments.args.iter() {
            if matches!(a, Expr::Starred(_)) {
                return Ok(self.unknown("*args at a call site is outside the simulation subset"));
            }
            args.push(self.eval(f, a, depth)?);
        }
        let mut kwargs = Vec::new();
        for k in call.arguments.keywords.iter() {
            let Some(name) = &k.arg else {
                return Ok(self.unknown("**kwargs at a call site is outside the simulation subset"));
            };
            kwargs.push((name.id.to_string(), self.eval(f, &k.value, depth)?));
        }
        if let Some(class) = record_class {
            return self.construct(&class, args, kwargs, depth);
        }
        if let Some(name) = stdlib_call {
            if CLOCK_CALLS.contains(&name.as_str()) {
                return match self.stubs.get(&name) {
                    Some(v) => {
                        self.stub_calls.push(StubCall {
                            callsite: id.to_owned(),
                            callee: name.clone(),
                            args: Vec::new(),
                        });
                        Ok(Some(v.deep_copy()))
                    }
                    None => Ok(self.unknown(format!(
                        "{name}() reads the clock; stub {name} to supply a value"
                    ))),
                };
            }
            if args.iter().any(Option::is_none) || kwargs.iter().any(|(_, v)| v.is_none()) {
                return Ok(None);
            }
            let args: Vec<Value> = args.into_iter().flatten().collect();
            let kwargs: Vec<(String, Value)> = kwargs
                .into_iter()
                .map(|(k, v)| (k, v.unwrap_or(Value::None)))
                .collect();
            return self.flow(stdlib_construct(&name, &args, &kwargs));
        }
        if let Some((
            Some(
                obj @ (Value::Decimal(_)
                | Value::Date(_)
                | Value::DateTime(_)
                | Value::TimeDelta(_)),
            ),
            method,
        )) = &receiver
        {
            if args.iter().any(Option::is_none) || kwargs.iter().any(|(_, v)| v.is_none()) {
                return Ok(None);
            }
            let args: Vec<Value> = args.into_iter().flatten().collect();
            let kwargs: Vec<(String, Value)> = kwargs
                .into_iter()
                .map(|(k, v)| (k, v.unwrap_or(Value::None)))
                .collect();
            return self.flow(special_method(obj, method, &args, &kwargs));
        }
        if let Some((Some(Value::Object(o)), method)) = &receiver {
            let found = self
                .snap
                .enums()
                .find_method(&o.class, method)
                .map(|(s, k)| (s, k.to_owned()));
            if let Some((symbol, _)) = &found
                && let Some(v) = self.stubs.get(symbol)
            {
                let mut all_args = args.clone();
                all_args.extend(kwargs.iter().map(|(_, v)| v.clone()));
                self.stub_calls.push(StubCall {
                    callsite: id.to_owned(),
                    callee: symbol.clone(),
                    args: all_args,
                });
                return Ok(Some(v.deep_copy()));
            }
            return match found {
                Some((symbol, kind)) if kind.is_empty() => {
                    let mut all = vec![Some(Value::Object(o.clone()))];
                    all.extend(args);
                    self.invoke(&symbol, Binding::Call { args: all, kwargs }, depth + 1)
                }
                Some((symbol, kind)) if kind == "staticmethod" => {
                    self.invoke(&symbol, Binding::Call { args, kwargs }, depth + 1)
                }
                Some((_, kind)) => Ok(self.unknown(format!(
                    "calling a {kind} method is outside the simulation subset"
                ))),
                None => match o.get(method) {
                    Some(_) => {
                        Ok(self
                            .unknown("calling an attribute value is outside the simulation subset"))
                    }
                    None => Err(Abort::Raise {
                        exc: "AttributeError".into(),
                        msg: format!("'{}' object has no attribute '{method}'", o.class_name()),
                    }),
                },
            };
        }
        if let Some(class) = enum_class {
            if !kwargs.is_empty() || args.len() != 1 {
                return Ok(
                    self.unknown("Enum class calls other than Class(value) are outside the subset")
                );
            }
            let Some(v) = args[0].clone() else {
                return Ok(None);
            };
            return match self.snap.enums().by_value(&class, &v) {
                Ok(m) => Ok(Some(m)),
                Err(Some(msg)) => Err(Abort::Raise {
                    exc: "ValueError".into(),
                    msg,
                }),
                Err(None) => {
                    Ok(self.unknown(format!("member values of {class} are not all literals")))
                }
            };
        }
        if let Some((obj, method)) = &receiver
            && obj.as_ref().is_some_and(|o| as_str(o).is_some())
        {
            if !kwargs.is_empty() {
                return Ok(self.unknown("keyword arguments to str methods are outside the subset"));
            }
            let (Some(obj), true) = (obj, args.iter().all(Option::is_some)) else {
                return Ok(None);
            };
            let known: Vec<Value> = args.iter().flatten().cloned().collect();
            let s = as_str(obj).unwrap_or_default().to_owned();
            return self.flow(value::str_method(&s, method, &known));
        }
        if let Some((Some(obj), method)) = &receiver
            && matches!(obj, Value::List(_) | Value::Dict(_))
        {
            if !kwargs.is_empty() {
                return Ok(
                    self.unknown("keyword arguments to list/dict methods are outside the subset")
                );
            }
            if args.iter().any(Option::is_none) {
                return Ok(None);
            }
            let known: Vec<Value> = args.iter().flatten().cloned().collect();
            if let Some(r) = self.container_method(obj, method, &known) {
                return r;
            }
        }
        let targets = self.snap.call_targets(id).cloned().unwrap_or_default();
        if !targets.is_empty()
            && targets.iter().all(|t| gettext_kind(t).is_some())
            && kwargs.is_empty()
            && !targets.iter().any(|t| self.stubs.contains_key(t))
        {
            if args.iter().any(Option::is_none) {
                return Ok(None);
            }
            let known: Vec<Value> = args.iter().flatten().cloned().collect();
            let kind = gettext_kind(&targets[0]).unwrap_or("gettext");
            let picked = match (kind, known.as_slice()) {
                ("gettext", [m]) | ("pgettext", [_, m]) => Some(m.clone()),
                ("ngettext", [s, p, n]) | ("npgettext", [_, s, p, n]) => {
                    match value::equals(n, &Value::Int(1)) {
                        Ok(true) => Some(s.clone()),
                        Ok(false) => Some(p.clone()),
                        Err(e) => return self.flow(e),
                    }
                }
                _ => None,
            };
            if let Some(v) = picked {
                self.notes.insert(
                    "gettext calls return the untranslated text (no locale is active); stub them to model a translation".into(),
                );
                return Ok(Some(v));
            }
        }
        let callee = match targets.as_slice() {
            [] => {
                return Ok(self.unknown(format!(
                    "call target is unresolved ({})",
                    f.module.text[call.func.range()].to_owned()
                )));
            }
            [one] => one.clone(),
            many => return Ok(self.unknown(format!("{} possible call targets", many.len()))),
        };
        if let Some(v) = self.stubs.get(&callee) {
            let mut all_args = args.clone();
            all_args.extend(kwargs.iter().map(|(_, v)| v.clone()));
            self.stub_calls.push(StubCall {
                callsite: id.to_owned(),
                callee: callee.clone(),
                args: all_args,
            });
            return Ok(Some(v.deep_copy()));
        }
        if let Some(builtin) = callee.strip_prefix("<builtin>.") {
            if !kwargs.is_empty() {
                return Ok(self.unknown(format!(
                    "keyword arguments to {builtin}() are outside the simulation subset"
                )));
            }
            if args.iter().any(Option::is_none) {
                return Ok(None);
            }
            let known: Vec<Value> = args.iter().flatten().cloned().collect();
            return match (builtin, known.as_slice()) {
                ("min" | "max" | "sum" | "sorted" | "list" | "tuple", [one]) => {
                    let items = match value::iterate(one) {
                        Ok(items) => items,
                        Err(e) => return self.flow(e),
                    };
                    self.consume(builtin, &None, items)
                }
                ("sum", [it, start]) => match value::iterate(it) {
                    Ok(items) => self.flow(value::sum(&items, start)),
                    Err(e) => self.flow(e),
                },
                ("min", _) => self.flow(value::min_max(true, &known)),
                ("max", _) => self.flow(value::min_max(false, &known)),
                ("any" | "all", [one]) => match value::iterate(one) {
                    Ok(items) => {
                        let all = builtin == "all";
                        Ok(Some(Value::Bool(if all { items.iter().all(Value::truthy) } else { items.iter().any(Value::truthy) })))
                    }
                    Err(e) => self.flow(e),
                },
                ("list", []) => Ok(Some(Value::list(Vec::new()))),
                ("tuple", []) => Ok(Some(Value::tuple(Vec::new()))),
                ("dict", []) => Ok(Some(Value::dict(Vec::new()))),
                ("range", _) => self.flow(value::make_range(&known)),
                ("enumerate", [it]) | ("enumerate", [it, _]) => {
                    let start = match known.get(1) {
                        None => 0,
                        Some(Value::Int(i)) => *i,
                        Some(_) => return Ok(self.unknown("enumerate with a non-int start is outside the subset")),
                    };
                    match value::iterate(it) {
                        Ok(items) => Ok(Some(Value::View(
                            value::ViewKind::Enumerate,
                            items.into_iter().enumerate().map(|(i, v)| Value::tuple(vec![Value::Int(start + i as i64), v])).collect(),
                        ))),
                        Err(e) => self.flow(e),
                    }
                }
                ("zip", seqs) if !seqs.is_empty() => {
                    let mut lists = Vec::new();
                    for s in seqs {
                        match value::iterate(s) {
                            Ok(items) => lists.push(items),
                            Err(e) => return self.flow(e),
                        }
                    }
                    let n = lists.iter().map(Vec::len).min().unwrap_or(0);
                    Ok(Some(Value::View(
                        value::ViewKind::Zip,
                        (0..n).map(|i| Value::tuple(lists.iter().map(|l| l[i].clone()).collect())).collect(),
                    )))
                }
                ("abs", [Value::Float(x)]) => Ok(Some(Value::Float(x.abs()))),
                ("abs", [Value::Decimal(d)]) => self.flow(value::dec_flow(d.abs())),
                ("abs", [Value::TimeDelta(td)]) => self.flow(if td.days < 0 { value::negate(&known[0]) } else { value::Flow::Value(known[0].clone()) }),
                ("abs", [Value::Int(i)]) => Ok(i.checked_abs().map(Value::Int).or_else(|| self.unknown("integer overflow beyond i64"))),
                ("len", [v]) => self.flow(value::length(v)),
                ("int", [v]) => self.flow(value::to_int(v)),
                ("float", [v]) => self.flow(value::to_float(v)),
                ("bool", [v]) => Ok(Some(Value::Bool(v.truthy()))),
                ("round", [v]) => self.flow(value::round_value(v, None)),
                ("round", [v, n]) => self.flow(value::round_value(v, Some(n))),
                ("str", [v]) => match value::to_str(v) {
                    Some(s) => Ok(Some(Value::str(&s))),
                    None => Ok(self.unknown(format!("str() of {v} is outside the simulation subset"))),
                },
                _ => Ok(self.unknown(format!("builtin {builtin}() is outside the simulation subset; stub <builtin>.{builtin} to supply a value"))),
            };
        }
        if self.snap.function(&callee).is_some() {
            if self.snap.is_method(&callee) {
                return Ok(self.unknown(format!("method {callee} needs an object, which is outside the simulation subset; stub it to supply a value")));
            }
            return self.invoke(&callee, Binding::Call { args, kwargs }, depth + 1);
        }
        Ok(self.unknown(format!("boundary call to {callee} has no stub")))
    }
}

enum Binding {
    Named(Vec<(String, Val, Provenance, Option<String>)>),
    Call {
        args: Vec<Val>,
        kwargs: Vec<(String, Val)>,
    },
}

/// `x in (a, b, ...)`: Python checks `is` then `==` element by element.
fn member_of(x: &Value, items: &[Val]) -> Flow {
    for item in items {
        let Some(item) = item else {
            return value::unknown("an element of the container is unknown");
        };
        if let Flow::Value(Value::Bool(true)) = value::identical(x, item) {
            return Flow::Value(Value::Bool(true));
        }
        match value::equals(x, item) {
            Ok(true) => return Flow::Value(Value::Bool(true)),
            Ok(false) => {}
            Err(e) => return e,
        }
    }
    Flow::Value(Value::Bool(false))
}

/// Parameters and names stored anywhere in a function body (not in nested
/// functions or classes).
fn local_names(def: &ast::StmtFunctionDef) -> std::collections::HashSet<String> {
    use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
    struct V(std::collections::HashSet<String>);
    impl<'a> Visitor<'a> for V {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            match stmt {
                Stmt::FunctionDef(f) => {
                    self.0.insert(f.name.id.to_string());
                }
                Stmt::ClassDef(c) => {
                    self.0.insert(c.name.id.to_string());
                }
                Stmt::Import(i) => {
                    for a in &i.names {
                        let local = a.asname.as_ref().map_or_else(
                            || a.name.id.split('.').next().unwrap_or("").to_owned(),
                            |n| n.id.to_string(),
                        );
                        self.0.insert(local);
                    }
                }
                Stmt::ImportFrom(f) => {
                    for a in &f.names {
                        self.0
                            .insert(a.asname.as_ref().unwrap_or(&a.name).id.to_string());
                    }
                }
                Stmt::Global(g) => {
                    // Declared global: reads go to the module, which may change it.
                    self.0.extend(g.names.iter().map(|n| n.id.to_string()));
                }
                _ => walk_stmt(self, stmt),
            }
        }
        fn visit_expr(&mut self, expr: &'a Expr) {
            match expr {
                Expr::Name(n) if n.ctx == ast::ExprContext::Store => {
                    self.0.insert(n.id.to_string());
                }
                Expr::Lambda(_) => {}
                _ => walk_expr(self, expr),
            }
        }
    }
    let mut v = V(std::collections::HashSet::new());
    let p = &def.parameters;
    for pd in p
        .posonlyargs
        .iter()
        .chain(p.args.iter())
        .chain(p.kwonlyargs.iter())
    {
        v.0.insert(pd.parameter.name.id.to_string());
    }
    v.visit_body(&def.body);
    v.0
}

/// Names bound by an assignment target.
fn collect_names(target: &Expr, out: &mut Vec<String>) {
    match target {
        Expr::Name(n) => out.push(n.id.to_string()),
        Expr::Tuple(t) => t.elts.iter().for_each(|e| collect_names(e, out)),
        Expr::List(t) => t.elts.iter().for_each(|e| collect_names(e, out)),
        Expr::Starred(s) => collect_names(&s.value, out),
        _ => {}
    }
}

/// Constructors from `decimal` and `datetime` the evaluator models.
pub const STDLIB_CALLS: &[&str] = &[
    "decimal.Decimal",
    "datetime.date",
    "datetime.datetime",
    "datetime.timedelta",
    "datetime.date.fromisoformat",
    "datetime.datetime.fromisoformat",
];

/// Methods of Decimal and datetime values the evaluator computes.
pub const STDLIB_METHODS: &[&str] = &[
    "decimal.Decimal.quantize",
    "decimal.Decimal.normalize",
    "decimal.Decimal.is_zero",
    "datetime.date.weekday",
    "datetime.date.isoweekday",
    "datetime.date.isoformat",
    "datetime.date.toordinal",
    "datetime.date.strftime",
    "datetime.date.replace",
    "datetime.datetime.date",
    "datetime.datetime.weekday",
    "datetime.datetime.isoweekday",
    "datetime.datetime.isoformat",
    "datetime.datetime.strftime",
    "datetime.datetime.replace",
    "datetime.timedelta.total_seconds",
];

/// Functions of the `math` module the evaluator computes.
pub const MATH_CALLS: &[&str] = &[
    "math.ceil",
    "math.floor",
    "math.trunc",
    "math.isfinite",
    "math.isinf",
    "math.isnan",
    "math.fabs",
    "math.sqrt",
];

/// Calls that read the clock: they need a stub with this name.
pub const CLOCK_CALLS: &[&str] = &[
    "datetime.date.today",
    "datetime.datetime.now",
    "datetime.datetime.today",
    "datetime.datetime.utcnow",
];

/// `decimal.ROUND_HALF_UP` and friends are plain strings.
fn stdlib_constant(full: &str) -> Option<Value> {
    match full {
        "math.pi" => return Some(Value::Float(std::f64::consts::PI)),
        "math.e" => return Some(Value::Float(std::f64::consts::E)),
        "math.tau" => return Some(Value::Float(std::f64::consts::TAU)),
        "math.inf" => return Some(Value::Float(f64::INFINITY)),
        "math.nan" => return Some(Value::Float(f64::NAN)),
        _ => {}
    }
    let name = full.strip_prefix("decimal.")?;
    super::decimal::Rounding::from_name(name).map(|_| Value::str(name))
}

fn kw_ints(
    args: &[Value],
    kwargs: &[(String, Value)],
    names: &[&str],
) -> Result<Vec<Option<i64>>, Flow> {
    let mut out = vec![None; names.len()];
    if args.len() > names.len() {
        return Err(value::raise("TypeError", "too many arguments"));
    }
    let as_int = |v: &Value| -> Result<i64, Flow> {
        match v {
            Value::Int(i) => Ok(*i),
            Value::Bool(b) => Ok(*b as i64),
            Value::Float(_) => Err(value::unknown(
                "float arguments here are outside the simulation subset",
            )),
            other => Err(value::raise(
                "TypeError",
                &format!(
                    "'{}' object cannot be interpreted as an integer",
                    other.type_name()
                ),
            )),
        }
    };
    for (i, a) in args.iter().enumerate() {
        out[i] = Some(as_int(a)?);
    }
    for (k, v) in kwargs {
        let Some(i) = names.iter().position(|n| n == k) else {
            return Err(value::raise(
                "TypeError",
                &format!("'{k}' is an invalid keyword argument"),
            ));
        };
        if out[i].is_some() {
            return Err(value::raise(
                "TypeError",
                &format!("argument for function given by name ('{k}') and position"),
            ));
        }
        out[i] = Some(as_int(v)?);
    }
    Ok(out)
}

pub fn stdlib_construct(name: &str, args: &[Value], kwargs: &[(String, Value)]) -> Flow {
    use super::dates::{Date, DateTime, TimeDelta};
    use super::decimal::Dec;
    let bad = |msg: String| value::raise("ValueError", &msg);
    if let Some(func) = name.strip_prefix("math.") {
        return math_call(func, args, kwargs);
    }
    match name {
        "decimal.Decimal" => {
            if !kwargs.is_empty() {
                return value::unknown("Decimal(context=...) is outside the simulation subset");
            }
            match args {
                [] => value::dec_flow(Ok(Dec::zero())),
                [Value::Str(s)] => value::dec_flow(Dec::parse(s)),
                [Value::Int(i)] => value::dec_flow(Ok(Dec::from_i64(*i))),
                [Value::Bool(b)] => value::dec_flow(Ok(Dec::from_i64(*b as i64))),
                [Value::Float(x)] => value::dec_flow(Dec::from_f64(*x)),
                [d @ Value::Decimal(_)] => Flow::Value(d.clone()),
                [other] => value::raise(
                    "TypeError",
                    &format!(
                        "conversion from {} to Decimal is not supported",
                        other.type_name()
                    ),
                ),
                _ => value::raise("TypeError", "Decimal() takes at most 2 arguments"),
            }
        }
        "datetime.date" => match kw_ints(args, kwargs, &["year", "month", "day"]) {
            Ok(v) => match (v[0], v[1], v[2]) {
                (Some(y), Some(m), Some(d)) => match Date::new(y, m, d) {
                    Ok(d) => Flow::Value(Value::Date(d)),
                    Err(e) => bad(e),
                },
                _ => value::raise("TypeError", "date() missing required argument"),
            },
            Err(e) => e,
        },
        "datetime.datetime" => match kw_ints(
            args,
            kwargs,
            &[
                "year",
                "month",
                "day",
                "hour",
                "minute",
                "second",
                "microsecond",
            ],
        ) {
            Ok(v) => match (v[0], v[1], v[2]) {
                (Some(y), Some(m), Some(d)) => match Date::new(y, m, d).and_then(|date| {
                    DateTime::new(
                        date,
                        v[3].unwrap_or(0),
                        v[4].unwrap_or(0),
                        v[5].unwrap_or(0),
                        v[6].unwrap_or(0),
                    )
                }) {
                    Ok(d) => Flow::Value(Value::DateTime(d)),
                    Err(e) => bad(e),
                },
                _ => value::raise("TypeError", "datetime() missing required argument"),
            },
            Err(e) => e,
        },
        "datetime.timedelta" => match kw_ints(args, kwargs, &super::enums::TIMEDELTA_ARGS) {
            Ok(v) => {
                let vals: [i64; 7] = std::array::from_fn(|i| v[i].unwrap_or(0));
                match TimeDelta::from_us(super::enums::timedelta_us(&vals)) {
                    Some(td) => Flow::Value(Value::TimeDelta(td)),
                    None => value::raise(
                        "OverflowError",
                        "days=1000000000; must have magnitude <= 999999999",
                    ),
                }
            }
            Err(e) => e,
        },
        "datetime.date.fromisoformat" | "datetime.datetime.fromisoformat" => match args {
            [Value::Str(s)] if kwargs.is_empty() => {
                if name.ends_with("date.fromisoformat") {
                    match Date::parse(s) {
                        Ok(d) => Flow::Value(Value::Date(d)),
                        Err(e) => bad(e),
                    }
                } else {
                    match DateTime::parse(s) {
                        Ok(d) => Flow::Value(Value::DateTime(d)),
                        Err(e) => bad(e),
                    }
                }
            }
            _ => value::unknown(
                "fromisoformat with these arguments is outside the simulation subset",
            ),
        },
        _ => value::unknown(format!("{name}() is outside the simulation subset")),
    }
}

/// Methods of Decimal, date, datetime and timedelta values.
fn special_method(obj: &Value, method: &str, args: &[Value], kwargs: &[(String, Value)]) -> Flow {
    use super::dates::DateTime;
    use super::decimal::Rounding;
    let no_kwargs = kwargs.is_empty();
    match (obj, method, args) {
        (Value::Decimal(d), "quantize", [Value::Decimal(e)]) => {
            let mode = match kwargs {
                [] => Rounding::HalfEven,
                [(k, Value::Str(r))] if k == "rounding" => match Rounding::from_name(r) {
                    Some(m) => m,
                    None => {
                        return value::raise(
                            "TypeError",
                            "valid values for rounding are: [ROUND_CEILING, ROUND_FLOOR, ROUND_UP, ROUND_DOWN, ROUND_HALF_UP, ROUND_HALF_DOWN, ROUND_HALF_EVEN, ROUND_05UP]",
                        );
                    }
                },
                _ => {
                    return value::unknown(
                        "quantize arguments other than rounding= are outside the subset",
                    );
                }
            };
            value::dec_flow(d.quantize(e.exp, mode))
        }
        (Value::Decimal(d), "normalize", []) if no_kwargs => value::dec_flow(d.normalize()),
        (Value::Decimal(d), "is_zero", []) if no_kwargs => Flow::Value(Value::Bool(d.is_zero())),
        (Value::Date(d), "weekday", []) if no_kwargs => Flow::Value(Value::Int(d.weekday())),
        (Value::Date(d), "isoweekday", []) if no_kwargs => Flow::Value(Value::Int(d.weekday() + 1)),
        (Value::Date(d), "isoformat", []) if no_kwargs => Flow::Value(Value::str(&d.to_string())),
        (Value::Date(d), "toordinal", []) if no_kwargs => Flow::Value(Value::Int(d.ordinal())),
        (Value::DateTime(d), "date", []) if no_kwargs => Flow::Value(Value::Date(d.date)),
        (Value::DateTime(d), "weekday", []) if no_kwargs => {
            Flow::Value(Value::Int(d.date.weekday()))
        }
        (Value::DateTime(d), "isoweekday", []) if no_kwargs => {
            Flow::Value(Value::Int(d.date.weekday() + 1))
        }
        (Value::DateTime(d), "isoformat", []) if no_kwargs => {
            Flow::Value(Value::str(&d.to_string().replacen(' ', "T", 1)))
        }
        (Value::Date(_) | Value::DateTime(_), "strftime", [Value::Str(fmt)]) if no_kwargs => {
            let dt = match obj {
                Value::Date(d) => DateTime {
                    date: *d,
                    hour: 0,
                    minute: 0,
                    second: 0,
                    micro: 0,
                },
                Value::DateTime(d) => *d,
                _ => unreachable!(),
            };
            match super::dates::strftime(dt, fmt) {
                Some(s) => Flow::Value(Value::str(&s)),
                None => value::unknown(format!(
                    "strftime format {fmt:?} is outside the simulation subset"
                )),
            }
        }
        (Value::Date(d), "replace", []) => match kw_ints(&[], kwargs, &["year", "month", "day"]) {
            Ok(v) => match super::dates::Date::new(
                v[0].unwrap_or(d.year as i64),
                v[1].unwrap_or(d.month as i64),
                v[2].unwrap_or(d.day as i64),
            ) {
                Ok(n) => Flow::Value(Value::Date(n)),
                Err(e) => value::raise("ValueError", &e),
            },
            Err(e) => e,
        },
        (Value::DateTime(d), "replace", []) => {
            match kw_ints(
                &[],
                kwargs,
                &[
                    "year",
                    "month",
                    "day",
                    "hour",
                    "minute",
                    "second",
                    "microsecond",
                ],
            ) {
                Ok(v) => match super::dates::Date::new(
                    v[0].unwrap_or(d.date.year as i64),
                    v[1].unwrap_or(d.date.month as i64),
                    v[2].unwrap_or(d.date.day as i64),
                )
                .and_then(|date| {
                    DateTime::new(
                        date,
                        v[3].unwrap_or(d.hour as i64),
                        v[4].unwrap_or(d.minute as i64),
                        v[5].unwrap_or(d.second as i64),
                        v[6].unwrap_or(d.micro as i64),
                    )
                }) {
                    Ok(n) => Flow::Value(Value::DateTime(n)),
                    Err(e) => value::raise("ValueError", &e),
                },
                Err(e) => e,
            }
        }
        (Value::TimeDelta(td), "total_seconds", []) if no_kwargs => {
            let us = td.total_us();
            if us.abs() < (1 << 53) {
                Flow::Value(Value::Float(us as f64 / 1e6))
            } else {
                value::unknown("total_seconds() beyond exact float division")
            }
        }
        _ => value::unknown(format!(
            "{}.{method}() with these arguments is outside the simulation subset",
            obj.type_name()
        )),
    }
}

/// Whether a name is bound to a value in the frame (so it is not a module
/// or class reference).
fn shadowed(f: &Frame<'_>, name: &str) -> bool {
    f.env.contains_key(name) || (f.locals.contains(name) && !f.imports.contains_key(name))
}

/// gettext functions and methods that, with no locale active, return the
/// source text.
fn gettext_kind(target: &str) -> Option<&'static str> {
    let method = target
        .strip_prefix("gettext.NullTranslations.")
        .or_else(|| target.strip_prefix("gettext.GNUTranslations."))
        .or_else(|| target.strip_prefix("gettext."))?;
    match method {
        "gettext" => Some("gettext"),
        "ngettext" => Some("ngettext"),
        "pgettext" => Some("pgettext"),
        "npgettext" => Some("npgettext"),
        _ => None,
    }
}

/// Parents of builtin exceptions (and those the evaluator raises).
fn exception_parents(name: &str) -> &'static [&'static str] {
    match name {
        "ZeroDivisionError" | "OverflowError" | "FloatingPointError" => &["ArithmeticError"],
        "KeyError" | "IndexError" => &["LookupError"],
        "UnicodeError" => &["ValueError"],
        "RecursionError" | "NotImplementedError" => &["RuntimeError"],
        "ModuleNotFoundError" => &["ImportError"],
        "FileNotFoundError" | "PermissionError" | "TimeoutError" => &["OSError"],
        "FrozenInstanceError" => &["AttributeError"],
        "DivisionByZero" => &["DecimalException", "ZeroDivisionError"],
        "InvalidOperation" => &["DecimalException"],
        "DecimalException" => &["ArithmeticError"],
        "ArithmeticError" | "LookupError" | "ValueError" | "TypeError" | "AttributeError"
        | "RuntimeError" | "ImportError" | "OSError" | "NameError" | "AssertionError"
        | "StopIteration" => &["Exception"],
        _ => &[],
    }
}

fn is_known_exception(name: &str) -> bool {
    !exception_parents(name).is_empty() || matches!(name, "Exception" | "BaseException")
}

/// Whether an exception named `raised` is caught by `except handler`;
/// `None` when the hierarchy of a user-defined exception decides it.
fn exception_matches(raised: &str, handler: &str) -> Option<bool> {
    let raised = raised.rsplit('.').next().unwrap_or(raised);
    let handler = handler.rsplit('.').next().unwrap_or(handler);
    if raised == handler || handler == "BaseException" {
        return Some(true);
    }
    if !is_known_exception(raised) {
        // A user-defined exception: caught by Exception, otherwise unknown.
        return if handler == "Exception" {
            Some(true)
        } else {
            None
        };
    }
    let mut todo = vec![raised];
    while let Some(e) = todo.pop() {
        for p in exception_parents(e) {
            if *p == handler {
                return Some(true);
            }
            todo.push(p);
        }
    }
    if is_known_exception(handler) {
        Some(false)
    } else {
        None
    }
}

/// gettext calls modeled without a locale (for the report's stub list).
pub const GETTEXT_CALLS: &[&str] = &[
    "gettext.gettext",
    "gettext.ngettext",
    "gettext.pgettext",
    "gettext.npgettext",
    "gettext.NullTranslations.gettext",
    "gettext.NullTranslations.ngettext",
    "gettext.NullTranslations.pgettext",
    "gettext.NullTranslations.npgettext",
    "gettext.GNUTranslations.gettext",
    "gettext.GNUTranslations.ngettext",
    "gettext.GNUTranslations.pgettext",
    "gettext.GNUTranslations.npgettext",
];

/// Whether a call target is a gettext function modeled without a locale.
pub fn is_gettext(target: &str) -> bool {
    gettext_kind(target).is_some()
}

fn math_call(func: &str, args: &[Value], kwargs: &[(String, Value)]) -> Flow {
    let [x] = args else {
        return value::raise(
            "TypeError",
            &format!(
                "math.{func}() takes exactly one argument ({} given)",
                args.len()
            ),
        );
    };
    if !kwargs.is_empty() {
        return value::raise(
            "TypeError",
            &format!("math.{func}() takes no keyword arguments"),
        );
    }
    if let (Value::Int(_) | Value::Bool(_), "ceil" | "floor" | "trunc") = (x, func) {
        return value::to_int(x);
    }
    let f = match x {
        Value::Float(f) => *f,
        Value::Int(i) if i.unsigned_abs() <= 1 << 53 => *i as f64,
        Value::Bool(b) => *b as i64 as f64,
        Value::Int(_) => return value::unknown("int too large for exact float conversion"),
        other => {
            return value::raise(
                "TypeError",
                &format!("must be real number, not {}", other.type_name()),
            );
        }
    };
    let to_int = |f: f64| -> Flow {
        if f.is_nan() {
            value::raise("ValueError", "cannot convert float NaN to integer")
        } else if f.is_infinite() {
            value::raise("OverflowError", "cannot convert float infinity to integer")
        } else if f.abs() < 9.2e18 {
            Flow::Value(Value::Int(f as i64))
        } else {
            value::unknown("integer overflow beyond i64 (CPython has arbitrary precision)")
        }
    };
    match func {
        "ceil" => to_int(f.ceil()),
        "floor" => to_int(f.floor()),
        "trunc" => to_int(f.trunc()),
        "isfinite" => Flow::Value(Value::Bool(f.is_finite())),
        "isinf" => Flow::Value(Value::Bool(f.is_infinite())),
        "isnan" => Flow::Value(Value::Bool(f.is_nan())),
        "fabs" => Flow::Value(Value::Float(f.abs())),
        "sqrt" if f < 0.0 => value::raise("ValueError", "math domain error"),
        "sqrt" => Flow::Value(Value::Float(f.sqrt())),
        _ => value::unknown(format!("math.{func}() is outside the simulation subset")),
    }
}
