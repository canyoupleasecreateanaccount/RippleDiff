//! Bounded evaluator over the Ruff AST for the SDD §7.4 simulation subset:
//! local assignments, arithmetic, comparisons (chained), `if/elif/else`,
//! conditional expressions, short-circuit `and`/`or`, `not`, `return`,
//! calls to slice functions with positional/keyword arguments and literal
//! defaults, `min`/`max`/`abs`, and explicit stubs for boundary calls.
//!
//! Everything else stops with `Flow::Unknown(reason)`. Nothing from the
//! target program is executed by a host runtime.

use std::collections::HashMap;

use ruff_python_ast::{self as ast, Expr, Number, Operator, Stmt, UnaryOp};
use ruff_text_size::Ranged;

use crate::slice::{Func, Slice};
use crate::trace::{Event, Run, StubCall};
use crate::value::{self, BinOp, CmpOp, Flow, Value, raise, unknown};

pub struct Limits {
    pub max_steps: u64,
    pub max_depth: usize,
}

pub struct Evaluator<'s> {
    slice: &'s Slice,
    stubs: &'s HashMap<String, Value>,
    limits: Limits,
    steps: u64,
    events: Vec<Event>,
    stub_calls: Vec<StubCall>,
}

type Env = HashMap<String, Value>;
type R<T> = Result<T, Flow>;

impl<'s> Evaluator<'s> {
    pub fn run(slice: &'s Slice, stubs: &'s HashMap<String, Value>, limits: Limits, entry: &str, args: Vec<Value>) -> Run {
        let mut ev = Evaluator { slice, stubs, limits, steps: 0, events: Vec::new(), stub_calls: Vec::new() };
        let outcome = match ev.call(entry, args, Vec::new(), 0) {
            Ok(v) => Flow::Value(v),
            Err(flow) => flow,
        };
        Run { outcome, events: ev.events, stub_calls: ev.stub_calls }
    }

    fn step(&mut self) -> R<()> {
        self.steps += 1;
        if self.steps > self.limits.max_steps {
            return Err(unknown(format!("step budget of {} exceeded", self.limits.max_steps)));
        }
        Ok(())
    }

    fn record(&mut self, func: &Func, kind: &'static str, node: &impl Ranged, label: String, value: Value) {
        let (line, col) = func.source.pos(node.range().start());
        self.events.push(Event { func: func.canonical.clone(), kind, line, col, label, value });
    }

    fn call(&mut self, canonical: &str, args: Vec<Value>, kwargs: Vec<(String, Value)>, depth: usize) -> R<Value> {
        if depth >= self.limits.max_depth {
            return Err(raise("RecursionError", "maximum recursion depth exceeded"));
        }
        let func = self.slice.functions.get(canonical)
            .ok_or_else(|| unknown(format!("no source for {canonical}")))?;
        let params = &func.def.parameters;
        if params.vararg.is_some() || params.kwarg.is_some() || !params.kwonlyargs.is_empty() {
            return Err(unknown(format!("{canonical}: *args, **kwargs and keyword-only parameters are outside the subset")));
        }
        let all: Vec<&ast::ParameterWithDefault> = params.posonlyargs.iter().chain(params.args.iter()).collect();
        if args.len() > all.len() {
            return Err(raise("TypeError", &format!("{canonical}() takes {} positional arguments but {} were given", all.len(), args.len())));
        }
        let mut env = Env::new();
        for (p, v) in all.iter().zip(args) {
            env.insert(p.parameter.name.id.to_string(), v);
        }
        for (name, v) in kwargs {
            let is_param = params.args.iter().any(|p| p.parameter.name.id.as_str() == name);
            if !is_param {
                return Err(raise("TypeError", &format!("{canonical}() got an unexpected keyword argument '{name}'")));
            }
            if env.insert(name.clone(), v).is_some() {
                return Err(raise("TypeError", &format!("{canonical}() got multiple values for argument '{name}'")));
            }
        }
        for p in &all {
            let name = p.parameter.name.id.to_string();
            if env.contains_key(&name) {
                continue;
            }
            match &p.default {
                // Defaults are evaluated once at definition time in module scope; only
                // literal defaults are reproducible here.
                Some(default) => {
                    let v = literal(default).ok_or_else(|| unknown(format!("{canonical}: non-literal default for '{name}'")))?;
                    env.insert(name, v);
                }
                None => return Err(raise("TypeError", &format!("{canonical}() missing required argument: '{name}'"))),
            }
        }
        Ok(self.block(func, &func.def.body, &mut env, depth)?.unwrap_or(Value::None))
    }

    /// Ok(Some(v)) = returned v; Ok(None) = fell off the end of the block.
    fn block(&mut self, func: &Func, body: &[Stmt], env: &mut Env, depth: usize) -> R<Option<Value>> {
        for stmt in body {
            self.step()?;
            match stmt {
                Stmt::Pass(_) => {}
                Stmt::Expr(s) => {
                    self.eval(func, &s.value, env, depth)?;
                }
                Stmt::Assign(s) => {
                    let [Expr::Name(target)] = s.targets.as_slice() else {
                        return Err(unknown("only single-name assignment is in the subset"));
                    };
                    let v = self.eval(func, &s.value, env, depth)?;
                    self.record(func, "assign", s.value.as_ref(), target.id.to_string(), v);
                    env.insert(target.id.to_string(), v);
                }
                Stmt::Return(s) => {
                    let v = match &s.value {
                        Some(e) => {
                            let v = self.eval(func, e, env, depth)?;
                            self.record(func, "return", e.as_ref(), String::new(), v);
                            v
                        }
                        None => Value::None,
                    };
                    return Ok(Some(v));
                }
                Stmt::If(s) => {
                    let mut clauses: Vec<(Option<&Expr>, &[Stmt])> = vec![(Some(s.test.as_ref()), s.body.as_slice())];
                    clauses.extend(s.elif_else_clauses.iter().map(|c| (c.test.as_ref(), c.body.as_slice())));
                    for (test, body) in clauses {
                        let taken = match test {
                            Some(t) => {
                                let v = self.eval(func, t, env, depth)?;
                                let b = v.truthy();
                                self.record(func, "cond", t, "if".into(), Value::Bool(b));
                                b
                            }
                            None => true,
                        };
                        if taken {
                            if let Some(v) = self.block(func, body, env, depth)? {
                                return Ok(Some(v));
                            }
                            break;
                        }
                    }
                }
                other => return Err(unknown(format!("statement {:?} is outside the subset", stmt_kind(other)))),
            }
        }
        Ok(None)
    }

    fn eval(&mut self, func: &Func, expr: &Expr, env: &mut Env, depth: usize) -> R<Value> {
        self.step()?;
        if let Some(v) = literal(expr) {
            return Ok(v);
        }
        let flow = match expr {
            Expr::Name(n) => match env.get(n.id.as_str()) {
                Some(v) => return Ok(*v),
                None => unknown(format!("name '{}' is not a local of {}", n.id, func.canonical)),
            },
            Expr::BinOp(b) => {
                let l = self.eval(func, &b.left, env, depth)?;
                let r = self.eval(func, &b.right, env, depth)?;
                let op = match b.op {
                    Operator::Add => BinOp::Add,
                    Operator::Sub => BinOp::Sub,
                    Operator::Mult => BinOp::Mul,
                    Operator::Div => BinOp::Div,
                    Operator::FloorDiv => BinOp::FloorDiv,
                    Operator::Mod => BinOp::Mod,
                    other => return Err(unknown(format!("operator {other:?} is outside the subset"))),
                };
                value::binop(op, l, r)
            }
            Expr::UnaryOp(u) => {
                let v = self.eval(func, &u.operand, env, depth)?;
                match u.op {
                    UnaryOp::Not => Flow::Value(Value::Bool(!v.truthy())),
                    UnaryOp::USub => value::negate(v),
                    UnaryOp::UAdd => value::binop(BinOp::Add, Value::Int(0), v),
                    UnaryOp::Invert => unknown("operator ~ is outside the subset"),
                }
            }
            Expr::BoolOp(b) => {
                // Python returns the deciding operand itself and stops evaluating there.
                let mut last = Value::None;
                for (i, e) in b.values.iter().enumerate() {
                    last = self.eval(func, e, env, depth)?;
                    let stop = match b.op {
                        ast::BoolOp::And => !last.truthy(),
                        ast::BoolOp::Or => last.truthy(),
                    };
                    if stop || i + 1 == b.values.len() {
                        break;
                    }
                }
                Flow::Value(last)
            }
            Expr::Compare(c) => {
                // Chained comparison: each operand evaluated once, stop at first False.
                let mut left = self.eval(func, &c.operands[0], env, depth)?;
                let mut result = Value::Bool(true);
                for (op, right_expr) in c.ops.iter().zip(c.operands[1..].iter()) {
                    let right = self.eval(func, right_expr, env, depth)?;
                    let op = match op {
                        ast::CmpOp::Lt => CmpOp::Lt,
                        ast::CmpOp::LtE => CmpOp::LtE,
                        ast::CmpOp::Gt => CmpOp::Gt,
                        ast::CmpOp::GtE => CmpOp::GtE,
                        ast::CmpOp::Eq => CmpOp::Eq,
                        ast::CmpOp::NotEq => CmpOp::NotEq,
                        other => return Err(unknown(format!("comparison {other:?} is outside the subset"))),
                    };
                    result = match value::compare(op, left, right) {
                        Flow::Value(v) => v,
                        other => return Err(other),
                    };
                    if !result.truthy() {
                        break;
                    }
                    left = right;
                }
                Flow::Value(result)
            }
            Expr::If(i) => {
                let t = self.eval(func, &i.test, env, depth)?;
                return if t.truthy() { self.eval(func, &i.body, env, depth) } else { self.eval(func, &i.orelse, env, depth) };
            }
            Expr::Call(call) => return self.eval_call(func, expr, call, env, depth),
            other => unknown(format!("expression {} is outside the subset", expr_kind(other))),
        };
        match flow {
            Flow::Value(v) => Ok(v),
            other => Err(other),
        }
    }

    fn eval_call(&mut self, func: &Func, expr: &Expr, call: &ast::ExprCall, env: &mut Env, depth: usize) -> R<Value> {
        let pos = func.source.pos(expr.range().start());
        let callees = self.slice.callees(&func.canonical, pos)
            .ok_or_else(|| unknown(format!("unresolved call at {}:{}:{}", func.canonical, pos.0, pos.1)))?;
        let [callee] = callees else {
            return Err(unknown(format!("{} possible targets at {}:{}", callees.len(), pos.0, pos.1)));
        };
        let callee = callee.clone();
        // Arguments left to right, positional then keyword, as CPython does.
        let mut args = Vec::new();
        for a in call.arguments.args.iter() {
            if matches!(a, Expr::Starred(_)) {
                return Err(unknown("*args at a call site is outside the subset"));
            }
            args.push(self.eval(func, a, env, depth)?);
        }
        let mut kwargs = Vec::new();
        for k in call.arguments.keywords.iter() {
            let Some(name) = &k.arg else { return Err(unknown("**kwargs at a call site is outside the subset")) };
            kwargs.push((name.id.to_string(), self.eval(func, &k.value, env, depth)?));
        }
        let result = if let Some(v) = self.stubs.get(&callee) {
            self.stub_calls.push(StubCall { callee: callee.clone(), args: args.clone() });
            Ok(*v)
        } else if let Some(builtin) = callee.strip_prefix("<builtin>.") {
            if !kwargs.is_empty() {
                return Err(unknown(format!("keyword arguments to {builtin}() are outside the subset")));
            }
            match (builtin, args.as_slice()) {
                ("min", _) => into_r(value::min_max(true, &args)),
                ("max", _) => into_r(value::min_max(false, &args)),
                ("abs", [Value::Float(f)]) => Ok(Value::Float(f.abs())),
                ("abs", [Value::Int(i)]) => i.checked_abs().map(Value::Int).ok_or_else(|| unknown("integer overflow beyond i64")),
                _ => Err(unknown(format!("builtin {builtin}() is outside the subset"))),
            }
        } else if self.slice.functions.contains_key(&callee) {
            self.call(&callee, args, kwargs, depth + 1)
        } else {
            Err(unknown(format!("boundary call to {callee} has no stub")))
        }?;
        self.record(func, "call", expr, callee, result);
        Ok(result)
    }
}

fn into_r(flow: Flow) -> R<Value> {
    match flow {
        Flow::Value(v) => Ok(v),
        other => Err(other),
    }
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
        _ => None,
    }
}

fn stmt_kind(stmt: &Stmt) -> String {
    let debug = format!("{stmt:?}");
    debug.split(['(', ' ', '{']).next().unwrap_or("?").to_owned()
}

fn expr_kind(expr: &Expr) -> String {
    let debug = format!("{expr:?}");
    debug.split(['(', ' ', '{']).next().unwrap_or("?").to_owned()
}
