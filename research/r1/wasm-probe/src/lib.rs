//! wasm32 entry point: run one scenario on an embedded slice.
//!
//! Input (JSON): {"pycg": <pycg/1>, "sources": {"path.py": "..."}, "entry": "...",
//!                "args": [..], "stubs": {"canonical": value}}
//! Output (JSON): {"outcome": .., "events": [[func, kind, line, col, label, type, repr], ..], "stub_calls": n}
#![allow(dead_code)]

#[path = "../../sim-spike/src/value.rs"]
mod value;
#[path = "../../sim-spike/src/slice.rs"]
mod slice;
#[path = "../../sim-spike/src/trace.rs"]
mod trace;
#[cfg(feature = "evaluator")]
#[path = "../../sim-spike/src/eval.rs"]
mod eval;
#[cfg(feature = "monty")]
#[path = "../../sim-spike/src/monty_run.rs"]
mod monty_run;

use std::collections::HashMap;

use value::{Flow, Value};

static mut OUTPUT: Vec<u8> = Vec::new();

#[unsafe(no_mangle)]
pub extern "C" fn alloc(len: usize) -> *mut u8 {
    let mut buf = Vec::<u8>::with_capacity(len);
    let ptr = buf.as_mut_ptr();
    std::mem::forget(buf);
    ptr
}

#[unsafe(no_mangle)]
pub extern "C" fn output_len() -> usize {
    unsafe { (*std::ptr::addr_of!(OUTPUT)).len() }
}

fn parse_value(v: &serde_json::Value) -> Value {
    match v {
        serde_json::Value::Null => Value::None,
        serde_json::Value::Bool(b) => Value::Bool(*b),
        serde_json::Value::Number(n) if n.is_i64() => Value::Int(n.as_i64().unwrap_or(0)),
        serde_json::Value::Number(n) => Value::Float(n.as_f64().unwrap_or(f64::NAN)),
        _ => Value::None,
    }
}

/// Takes ownership of `len` bytes at `ptr` (from `alloc`); returns a pointer to
/// the output, whose length is `output_len()`.
#[unsafe(no_mangle)]
pub extern "C" fn run(ptr: *mut u8, len: usize) -> *const u8 {
    let input = unsafe { Vec::from_raw_parts(ptr, len, len) };
    let req: serde_json::Value = serde_json::from_slice(&input).unwrap_or_default();
    let sources = req["sources"].as_object().cloned().unwrap_or_default();
    let slice = slice::Slice::from_pycg_with(&req["pycg"], |file| {
        sources.get(file).and_then(|s| s.as_str()).unwrap_or("").to_owned()
    });
    let entry = req["entry"].as_str().unwrap_or("");
    let args: Vec<Value> = req["args"].as_array().map(|a| a.iter().map(parse_value).collect()).unwrap_or_default();
    let stubs: HashMap<String, Value> = req["stubs"].as_object()
        .map(|o| o.iter().map(|(k, v)| (k.clone(), parse_value(v))).collect()).unwrap_or_default();

    #[cfg(feature = "evaluator")]
    let run = eval::Evaluator::run(&slice, &stubs, eval::Limits { max_steps: 10_000, max_depth: 64 }, entry, args);
    #[cfg(feature = "monty")]
    let run = monty_run::run(&slice, &stubs,
        &monty_run::MontyLimits { turn_duration: Some(std::time::Duration::from_millis(500)), max_recursion_depth: 64, max_suspensions: 10_000 }, entry, args).0;

    let outcome = match &run.outcome {
        Flow::Value(v) => serde_json::json!({"status": "VALUE", "type": v.type_name(), "repr": v.to_string()}),
        Flow::Raise { exc, msg } => serde_json::json!({"status": "ERROR", "exc": exc, "msg": msg}),
        Flow::Unknown(r) => serde_json::json!({"status": "UNKNOWN", "reason": r}),
    };
    let events: Vec<serde_json::Value> = run.events.iter()
        .map(|e| serde_json::json!([e.func, e.kind, e.line, e.col, e.label, e.value.type_name(), e.value.to_string()]))
        .collect();
    let out = serde_json::json!({"outcome": outcome, "events": events, "stub_calls": run.stub_calls.len()});
    unsafe {
        OUTPUT = serde_json::to_vec(&out).unwrap_or_default();
        (*std::ptr::addr_of!(OUTPUT)).as_ptr()
    }
}
