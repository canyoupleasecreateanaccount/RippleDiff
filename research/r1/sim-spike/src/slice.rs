//! Loads the functions a scenario needs and the call resolution for them.
//!
//! Call targets come from PyCG (`pycg/1` JSON, ADR 0001), keyed by caller and
//! callsite start. A single-module fallback resolves bare names for the
//! semantic probes, which have no PyCG run.

use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

use ruff_python_ast::visitor::{Visitor, walk_expr};
use ruff_python_ast::{Expr, Stmt, StmtFunctionDef};
use ruff_source_file::LineIndex;
use ruff_text_size::{Ranged, TextSize};

pub struct Source {
    pub text: String,
    pub index: LineIndex,
}

impl Source {
    /// (line from 1, column from 0 in UTF-8 bytes): PyCG's convention.
    pub fn pos(&self, offset: TextSize) -> (u64, u64) {
        let line = self.index.line_index(offset);
        let start = self.index.line_start(line, &self.text);
        (line.get() as u64, u32::from(offset - start) as u64)
    }
}

pub struct Func {
    pub canonical: String,
    pub def: StmtFunctionDef,
    pub source: Rc<Source>,
}

pub struct Slice {
    pub functions: HashMap<String, Func>,
    /// (caller, line, col) -> callee canonical names.
    pub sites: HashMap<(String, u64, u64), Vec<String>>,
}

fn load_module(path: &Path, module: &str, functions: &mut HashMap<String, Func>) -> Rc<Source> {
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    load_text(text, module, functions)
}

fn load_text(text: String, module: &str, functions: &mut HashMap<String, Func>) -> Rc<Source> {
    let parsed = ruff_python_parser::parse_module(&text).expect("parse").into_syntax();
    let source = Rc::new(Source { index: LineIndex::from_source_text(&text), text });
    for stmt in parsed.body {
        if let Stmt::FunctionDef(def) = stmt {
            let canonical = format!("{module}.{}", def.name.id);
            functions.insert(canonical.clone(), Func { canonical, def, source: source.clone() });
        }
    }
    source
}

impl Slice {
    pub fn from_pycg(root: &Path, pycg: &serde_json::Value) -> Slice {
        Self::from_pycg_with(pycg, |file| {
            let path = root.join(file);
            std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
        })
    }

    /// Same as `from_pycg`, with module sources supplied by the caller
    /// (for example embedded in a report, where there is no filesystem).
    pub fn from_pycg_with(pycg: &serde_json::Value, mut read: impl FnMut(&str) -> String) -> Slice {
        let mut functions = HashMap::new();
        for (module, info) in pycg["modules"].as_object().expect("modules") {
            if info["kind"] == "source" {
                load_text(read(info["file"].as_str().expect("file")), module, &mut functions);
            }
        }
        let mut sites = HashMap::new();
        for (caller, list) in pycg["calls"].as_object().expect("calls") {
            for site in list.as_array().expect("sites") {
                if site.get("implicit").is_some() {
                    continue;
                }
                let callees = site["callees"].as_array().expect("callees").iter()
                    .map(|c| c.as_str().expect("callee").to_owned()).collect();
                let key = (caller.clone(), site["line"].as_u64().expect("line"), site["col"].as_u64().expect("col"));
                sites.insert(key, callees);
            }
        }
        Slice { functions, sites }
    }

    /// Bare-name resolution within one module, for synthetic probes only.
    pub fn from_single_module(path: &Path, module: &str) -> Slice {
        let mut functions = HashMap::new();
        load_module(path, module, &mut functions);
        let names: Vec<String> = functions.keys().cloned().collect();
        let mut sites = HashMap::new();
        for func in functions.values() {
            let mut calls = CallCollector { found: Vec::new() };
            calls.visit_body(&func.def.body);
            for (offset, name) in calls.found {
                let (line, col) = func.source.pos(offset);
                let local = format!("{module}.{name}");
                let target = if names.contains(&local) { local } else { format!("<builtin>.{name}") };
                sites.insert((func.canonical.clone(), line, col), vec![target]);
            }
        }
        Slice { functions, sites }
    }

    pub fn callees(&self, caller: &str, pos: (u64, u64)) -> Option<&[String]> {
        self.sites.get(&(caller.to_owned(), pos.0, pos.1)).map(Vec::as_slice)
    }
}

struct CallCollector {
    found: Vec<(TextSize, String)>,
}

impl<'a> Visitor<'a> for CallCollector {
    fn visit_expr(&mut self, expr: &'a Expr) {
        if let Expr::Call(call) = expr {
            if let Expr::Name(name) = call.func.as_ref() {
                self.found.push((expr.range().start(), name.id.to_string()));
            }
        }
        walk_expr(self, expr);
    }
}
