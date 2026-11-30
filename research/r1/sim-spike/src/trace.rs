//! Trace events and run results shared by both engines.

use crate::value::{Flow, Value};

/// One observed value. Key = (func, kind, line, col): both engines key
/// events by the start of the same Ruff node, so traces line up.
#[derive(Clone, Debug)]
pub struct Event {
    pub func: String,
    pub kind: &'static str,
    pub line: u64,
    pub col: u64,
    pub label: String,
    pub value: Value,
}

impl Event {
    pub fn key(&self) -> (String, &'static str, u64, u64) {
        (self.func.clone(), self.kind, self.line, self.col)
    }
}

#[derive(Clone, Debug)]
pub struct StubCall {
    pub callee: String,
    pub args: Vec<Value>,
}

#[derive(Debug)]
pub struct Run {
    pub outcome: Flow,
    pub events: Vec<Event>,
    pub stub_calls: Vec<StubCall>,
}

impl Run {
    pub fn status(&self) -> String {
        match &self.outcome {
            Flow::Value(v) => format!("VALUE {v} ({})", v.type_name()),
            Flow::Raise { exc, msg } => format!("ERROR {exc}: {msg}"),
            Flow::Unknown(reason) => format!("UNKNOWN {reason}"),
        }
    }

    /// Last value recorded for an event matching kind and label in a function.
    pub fn find(&self, func: &str, kind: &str, label: &str) -> Option<Value> {
        self.events.iter().rev()
            .find(|e| e.func == func && e.kind == kind && e.label == label)
            .map(|e| e.value)
    }
}
