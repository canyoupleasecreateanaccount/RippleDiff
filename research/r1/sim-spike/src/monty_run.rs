//! Runs a slice in Monty (in-process `monty` crate) with source
//! instrumentation, because Monty has no tracing hook.
//!
//! Each traced expression `E` becomes `t__("<key>", E)`. `t__` is a host
//! function that records the value and returns it unchanged. Calls are
//! renamed to mangled slice names (from PyCG resolution), and boundary calls
//! to `x__<name>` host functions that return the scenario stub. OS calls
//! and any other host name are refused.

use std::collections::HashMap;
use std::time::Duration;

use monty::{MontyRun, RunProgress};
use monty_types::{
    CompileOptions, ExcType, ExtFunctionResult, MontyException, MontyObject, NameLookupResult, PrintWriter,
    ResourceLimits, ResourceTracker,
};
use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{Expr, Stmt};
use ruff_text_size::{Ranged, TextRange, TextSize};

use crate::slice::{Func, Slice};
use crate::trace::{Event, Run, StubCall};
use crate::value::{Flow, Value, unknown};

fn mangle(canonical: &str) -> String {
    canonical.replace(['.', '<', '>'], "_")
}

enum EditKind {
    Open(String),
    Close,
    Replace(TextSize, String),
}

struct Edit {
    at: TextSize,
    len: u32,
    kind: EditKind,
}

struct Instrument<'a> {
    func: &'a Func,
    slice: &'a Slice,
    stubs: &'a HashMap<String, Value>,
    edits: Vec<Edit>,
}

impl Instrument<'_> {
    fn wrap(&mut self, range: TextRange, kind: &str, label: &str) {
        let (line, col) = self.func.source.pos(range.start());
        let key = format!("{kind}|{}|{line}|{col}|{label}", self.func.canonical);
        let len = u32::from(range.len());
        self.edits.push(Edit { at: range.start(), len, kind: EditKind::Open(format!("t__({key:?}, ")) });
        self.edits.push(Edit { at: range.end(), len, kind: EditKind::Close });
    }
}

impl<'a> Visitor<'a> for Instrument<'_> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::Assign(s) => {
                if let [Expr::Name(t)] = s.targets.as_slice() {
                    self.wrap(s.value.range(), "assign", t.id.as_str());
                }
            }
            Stmt::Return(s) => {
                if let Some(v) = &s.value {
                    self.wrap(v.range(), "return", "");
                }
            }
            Stmt::If(s) => {
                self.wrap(s.test.range(), "cond", "if");
                for clause in &s.elif_else_clauses {
                    if let Some(t) = &clause.test {
                        self.wrap(t.range(), "cond", "if");
                    }
                }
            }
            _ => {}
        }
        walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        if let Expr::Call(call) = expr {
            let pos = self.func.source.pos(expr.range().start());
            if let Some([callee]) = self.slice.callees(&self.func.canonical, pos) {
                let new_name = if self.stubs.contains_key(callee) {
                    Some(format!("x__{}", mangle(callee)))
                } else if self.slice.functions.contains_key(callee) {
                    Some(format!("f__{}", mangle(callee)))
                } else {
                    None // builtins keep their name; Monty provides them
                };
                if let Some(name) = new_name {
                    let fr = call.func.range();
                    self.edits.push(Edit { at: fr.start(), len: 0, kind: EditKind::Replace(fr.end(), name) });
                }
                self.wrap(expr.range(), "call", callee);
            }
        }
        walk_expr(self, expr);
    }
}

/// Source of one function with instrumentation applied.
fn instrument(func: &Func, slice: &Slice, stubs: &HashMap<String, Value>) -> String {
    let mut ins = Instrument { func, slice, stubs, edits: Vec::new() };
    let name = func.def.name.range();
    ins.edits.push(Edit { at: name.start(), len: 0, kind: EditKind::Replace(name.end(), format!("f__{}", mangle(&func.canonical))) });
    ins.visit_body(&func.def.body);
    // At one offset: closes (innermost first), then opens (outermost first), then replacements.
    ins.edits.sort_by(|a, b| {
        let rank = |e: &Edit| match e.kind {
            EditKind::Close => (0, e.len as i64),
            EditKind::Open(_) => (1, -(e.len as i64)),
            EditKind::Replace(..) => (2, 0),
        };
        a.at.cmp(&b.at).then(rank(a).cmp(&rank(b)))
    });
    let text = &func.source.text;
    let range = func.def.range();
    let mut out = String::new();
    let mut cursor = range.start();
    for edit in &ins.edits {
        if edit.at > cursor {
            out.push_str(&text[TextRange::new(cursor, edit.at)]);
            cursor = edit.at;
        }
        match &edit.kind {
            EditKind::Open(s) => out.push_str(s),
            EditKind::Close => out.push(')'),
            EditKind::Replace(end, s) => {
                out.push_str(s);
                cursor = *end;
            }
        }
    }
    out.push_str(&text[TextRange::new(cursor, range.end())]);
    out
}

pub fn program(slice: &Slice, stubs: &HashMap<String, Value>, entry: &str, n_args: usize) -> String {
    let mut names: Vec<&String> = slice.functions.keys().collect();
    names.sort();
    let mut code = String::new();
    for name in names {
        code.push_str(&instrument(&slice.functions[name], slice, stubs));
        code.push_str("\n\n");
    }
    let args: Vec<String> = (0..n_args).map(|i| format!("a{i}")).collect();
    code.push_str(&format!("f__{}({})\n", mangle(entry), args.join(", ")));
    code
}

fn to_value(obj: &MontyObject) -> Result<Value, Flow> {
    let r = obj.as_ref();
    match r.type_name() {
        "NoneType" => Ok(Value::None),
        "bool" => Ok(Value::Bool(r.as_bool().expect("bool"))),
        "int" => r.as_int().map(Value::Int).ok_or_else(|| unknown("int beyond i64 returned by Monty")),
        "float" => Ok(Value::Float(r.as_float().expect("float"))),
        other => Err(unknown(format!("value of type {other} is outside the subset"))),
    }
}

fn to_object(v: Value) -> MontyObject {
    match v {
        Value::None => MontyObject::none(),
        Value::Bool(b) => MontyObject::bool(b),
        Value::Int(i) => MontyObject::int(i),
        Value::Float(f) => MontyObject::float(f),
    }
}

fn exception(exc: &MontyException) -> Flow {
    Flow::Raise { exc: format!("{:?}", exc.exc_type()), msg: exc.message().unwrap_or("").to_owned() }
}

pub struct MontyLimits {
    /// `None` on targets without a clock (wasm32-unknown-unknown).
    pub turn_duration: Option<Duration>,
    pub max_recursion_depth: usize,
    pub max_suspensions: usize,
}

pub fn run(slice: &Slice, stubs: &HashMap<String, Value>, limits: &MontyLimits, entry: &str, args: Vec<Value>) -> (Run, String) {
    let code = program(slice, stubs, entry, args.len());
    let mut events = Vec::new();
    let mut stub_calls = Vec::new();
    let inputs: Vec<String> = (0..args.len()).map(|i| format!("a{i}")).collect();
    let mut stub_by_name: HashMap<String, (String, Value)> = HashMap::new();
    for (callee, v) in stubs {
        stub_by_name.insert(format!("x__{}", mangle(callee)), (callee.clone(), *v));
    }
    let outcome = (|| -> Flow {
        let run = match MontyRun::new(code.clone(), "slice.py", inputs, CompileOptions::default()) {
            Ok(r) => r,
            Err(e) => return unknown(format!("Monty compile error: {e}")),
        };
        let tracker = ResourceTracker::new(ResourceLimits {
            max_turn_duration: limits.turn_duration,
            max_feed_duration: limits.turn_duration.map(|d| d * 4),
            max_recursion_depth: limits.max_recursion_depth,
            max_suspensions: limits.max_suspensions,
            ..ResourceLimits::default()
        });
        let mut progress = match run.start(args.into_iter().map(to_object).collect(), tracker, PrintWriter::Disabled) {
            Ok(p) => p,
            Err(e) => return exception(&e),
        };
        let mut suspensions = 0usize;
        loop {
            suspensions += 1;
            if suspensions > limits.max_suspensions {
                return unknown(format!("suspension budget of {} exceeded", limits.max_suspensions));
            }
            let next = match progress {
                RunProgress::Complete(obj) => return match to_value(&obj) { Ok(v) => Flow::Value(v), Err(f) => f },
                RunProgress::NameLookup(lookup) => {
                    let name = lookup.name.clone();
                    let known = name == "t__" || stub_by_name.contains_key(&name);
                    let answer = if known { NameLookupResult::Value(MontyObject::function(name, None)) } else { NameLookupResult::Undefined };
                    lookup.resume(answer, PrintWriter::Disabled)
                }
                RunProgress::FunctionCall(call) => {
                    if call.function_name == "t__" {
                        let key = call.args.arg(0).and_then(|k| k.as_str().map(str::to_owned)).unwrap_or_default();
                        let obj = call.args.arg(1).map(|v| v.to_owned()).unwrap_or_else(MontyObject::none);
                        let value = match to_value(&obj) { Ok(v) => v, Err(f) => return f };
                        let parts: Vec<&str> = key.splitn(5, '|').collect();
                        let kind: &'static str = match parts[0] { "assign" => "assign", "return" => "return", "cond" => "cond", _ => "call" };
                        let recorded = if kind == "cond" { Value::Bool(value.truthy()) } else { value };
                        events.push(Event {
                            func: parts[1].to_owned(), kind,
                            line: parts[2].parse().unwrap_or(0), col: parts[3].parse().unwrap_or(0),
                            label: parts[4].to_owned(), value: recorded,
                        });
                        call.resume(ExtFunctionResult::Return(obj), PrintWriter::Disabled)
                    } else if let Some((callee, v)) = stub_by_name.get(&call.function_name) {
                        let args = call.args.args().map(|a| to_value(&a.to_owned()).unwrap_or(Value::None)).collect();
                        stub_calls.push(StubCall { callee: callee.clone(), args });
                        call.resume(ExtFunctionResult::Return(to_object(*v)), PrintWriter::Disabled)
                    } else {
                        let denied = MontyException::new(ExcType::RuntimeError, Some(format!("host function {} denied", call.function_name)));
                        call.abort(denied, PrintWriter::Disabled)
                    }
                }
                RunProgress::OsCall(os) => {
                    let denied = MontyException::new(ExcType::PermissionError, Some("OS access denied in simulation".to_owned()));
                    os.abort(denied, PrintWriter::Disabled)
                }
                RunProgress::ResolveFutures(_) => return unknown("async code is outside the subset"),
            };
            progress = match next {
                Ok(p) => p,
                Err(e) => return exception(&e),
            };
        }
    })();
    (Run { outcome, events, stub_calls }, code)
}
