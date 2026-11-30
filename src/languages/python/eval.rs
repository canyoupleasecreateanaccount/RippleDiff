//! Bounded evaluator for the simulation subset (ADR 0002, SDD §9).
//!
//! Walks the snapshot's Ruff AST; never runs target code with a host
//! runtime. Supported: local assignments (`=`, `+=`, annotated), arithmetic,
//! chained comparisons, `not`, `and`/`or`, conditional expressions,
//! `if/elif/else`, `return`, `raise` of a named exception, calls to
//! functions in the snapshot (positional, keyword, literal defaults),
//! `min`/`max`/`abs`/`len`/`str`, str values and ASCII str methods, Enum
//! members (resolved through imports, see `enums`), `is` and `in`, and stubs
//! for any callee symbol.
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
}

type R<T> = Result<T, Abort>;

/// How a block ended.
enum Ctl {
    Normal,
    Return(Val),
    Blocked(String),
}

struct Frame<'a> {
    symbol: String,
    root: AnyNodeRef<'a>,
    module: &'a ParsedModule,
    module_name: String,
    /// Names assigned anywhere in the function (Python makes them local).
    locals: std::collections::HashSet<String>,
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
            Ok(Some(x)) => (CellStatus::Value, Some(x.clone()), None),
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
            Ok(Ctl::Normal) => Ok(Some(Value::None)),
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
                    let [Expr::Name(target)] = s.targets.as_slice() else {
                        return Ok(Ctl::Blocked(
                            "only single-name assignment is in the simulation subset".into(),
                        ));
                    };
                    let id = self.id(f, "expr", s.value.range(), b'e');
                    let v = self.eval(f, &s.value, depth);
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
                Stmt::AugAssign(s) => {
                    let Expr::Name(target) = s.target.as_ref() else {
                        return Ok(Ctl::Blocked("augmented assignment to a non-name".into()));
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
                    let v = rhs.and_then(|r| self.binop(s.op, old, r));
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
                None if f.locals.contains(n.id.as_str()) => Ok(self.unknown(format!(
                    "local '{}' is read before it is assigned on this path",
                    n.id
                ))),
                None => match self
                    .snap
                    .enums()
                    .resolve(&f.module_name, &[n.id.as_str()])
                    .and_then(|full| self.snap.enums().constant(&full))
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
                        let outcome = match (&left, &right) {
                            (Some(l), Some(r)) => match op {
                                ast::CmpOp::Lt => value::compare(CmpOp::Lt, l, r),
                                ast::CmpOp::LtE => value::compare(CmpOp::LtE, l, r),
                                ast::CmpOp::Gt => value::compare(CmpOp::Gt, l, r),
                                ast::CmpOp::GtE => value::compare(CmpOp::GtE, l, r),
                                ast::CmpOp::Eq => value::compare(CmpOp::Eq, l, r),
                                ast::CmpOp::NotEq => value::compare(CmpOp::NotEq, l, r),
                                ast::CmpOp::Is | ast::CmpOp::IsNot => value::identical(l, r),
                                ast::CmpOp::In | ast::CmpOp::NotIn => match as_str(r) {
                                    Some(h) => value::contains_str(l, h),
                                    None => value::unknown(format!(
                                        "'in' on a {} is outside the simulation subset",
                                        r.type_name()
                                    )),
                                },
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
                    && !f.env.contains_key(parts[0])
                    && !f.locals.contains(parts[0])
                    && let Some(full) = self.snap.enums().resolve(&f.module_name, &parts)
                {
                    if let Some(v) = self.snap.enums().member_by_symbol(&full) {
                        return Ok(Some(v));
                    }
                    if let Some(v) = self.snap.enums().constant(&full) {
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
                match (&obj, a.attr.id.as_str()) {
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
            .filter(|p| !f.env.contains_key(p[0]) && !f.locals.contains(p[0]))
            .and_then(|p| self.snap.enums().resolve(&f.module_name, &p))
            .filter(|full| self.snap.enums().classes.contains_key(full));
        let mut receiver = None;
        if enum_class.is_none()
            && let Expr::Attribute(a) = call.func.as_ref()
        {
            receiver = Some((self.eval(f, &a.value, depth)?, a.attr.id.to_string()));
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
        let targets = self.snap.call_targets(id).cloned().unwrap_or_default();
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
            return Ok(Some(v.clone()));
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
                ("min", _) => self.flow(value::min_max(true, &known)),
                ("max", _) => self.flow(value::min_max(false, &known)),
                ("abs", [Value::Float(x)]) => Ok(Some(Value::Float(x.abs()))),
                ("abs", [Value::Int(i)]) => Ok(i.checked_abs().map(Value::Int).or_else(|| self.unknown("integer overflow beyond i64"))),
                ("len", [v]) => match as_str(v) {
                    Some(s) => Ok(Some(Value::Int(s.chars().count() as i64))),
                    None => Ok(self.unknown(format!("len() of a {} is outside the simulation subset", v.type_name()))),
                },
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
