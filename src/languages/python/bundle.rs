//! Slice bundle: what simulation needs for one snapshot, small enough to
//! embed in `report.html` and load in the browser (wasm32, no PyCG).
//!
//! Contains the source of the modules that define the functions reachable
//! (through resolved calls) from the functions in scope, their scopes, the
//! call targets of their call sites, which of them are methods, and their
//! flow nodes (for NOT_EXECUTED cells and before/after alignment).

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

use ruff_python_ast::{AnyNodeRef, StmtFunctionDef};
use ruff_source_file::LineIndex;
use ruff_text_size::{TextRange, TextSize};
use serde::{Deserialize, Serialize};

use super::enums::EnumIndex;
use super::eval::SimEnv;
use super::{ParsedModule, PythonSnapshot, Scope, scope_root};
use crate::analysis::value::FlowGraph;

pub const BUNDLE_VERSION: &str = "1";

#[derive(Serialize, Deserialize, Debug)]
pub struct BundleModule {
    pub name: String,
    pub path: String,
    pub text: String,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct BundleScope {
    pub symbol: String,
    pub module: String,
    /// Index path from the module body; -1 marks a def inside a compound statement.
    pub stmt_path: Vec<i64>,
    /// Byte range of the scope body.
    pub body: [u32; 2],
}

#[derive(Serialize, Deserialize, Debug)]
pub struct BundleData {
    pub bundle_version: String,
    pub prefix: String,
    pub modules: Vec<BundleModule>,
    pub scopes: Vec<BundleScope>,
    pub call_targets: BTreeMap<String, Vec<String>>,
    pub methods: Vec<String>,
    pub flow: FlowGraph,
    /// Enum classes and the import names that refer to them.
    #[serde(default)]
    pub enums: EnumIndex,
    /// Calls the evaluator computes itself (for the report's stub list).
    #[serde(default)]
    pub simulated_calls: Vec<String>,
}

impl PythonSnapshot {
    /// Bundle for simulating any function in `functions` (and what it calls).
    pub fn bundle(&self, functions: &BTreeSet<String>) -> BundleData {
        let scope_of: HashMap<&str, &Scope> =
            self.scopes.iter().map(|s| (s.symbol.as_str(), s)).collect();
        let mut sites_by_fn: HashMap<&str, Vec<(&String, &Vec<String>)>> = HashMap::new();
        for (id, targets) in &self.call_targets {
            // `<p>:call:<function>@<path>`
            let Some(rest) = id.splitn(3, ':').nth(2) else {
                continue;
            };
            let Some((function, _)) = rest.split_once('@') else {
                continue;
            };
            sites_by_fn.entry(function).or_default().push((id, targets));
        }
        let mut closure: BTreeSet<String> = BTreeSet::new();
        let mut queue: VecDeque<String> = functions
            .iter()
            .filter(|f| scope_of.contains_key(f.as_str()))
            .cloned()
            .collect();
        let mut call_targets = BTreeMap::new();
        while let Some(f) = queue.pop_front() {
            if !closure.insert(f.clone()) {
                continue;
            }
            for (id, targets) in sites_by_fn.get(f.as_str()).into_iter().flatten() {
                call_targets.insert((*id).clone(), (*targets).clone());
                for t in targets.iter() {
                    if scope_of.contains_key(t.as_str())
                        && !closure.contains(t)
                        && !self.is_method(t)
                    {
                        queue.push_back(t.clone());
                    }
                }
            }
        }
        let modules_used: BTreeSet<&str> = closure
            .iter()
            .filter_map(|f| scope_of.get(f.as_str()).map(|s| s.module.as_str()))
            .collect();
        let modules = modules_used
            .iter()
            .filter_map(|m| {
                self.modules.get(*m).map(|pm| BundleModule {
                    name: (*m).to_owned(),
                    path: pm.path.clone(),
                    text: pm.text.clone(),
                })
            })
            .collect();
        let scopes = self
            .scopes
            .iter()
            .filter(|s| modules_used.contains(s.module.as_str()))
            .map(|s| BundleScope {
                symbol: s.symbol.clone(),
                module: s.module.clone(),
                stmt_path: s
                    .stmt_path
                    .iter()
                    .map(|&i| if i == usize::MAX { -1 } else { i as i64 })
                    .collect(),
                body: [u32::from(s.body.start()), u32::from(s.body.end())],
            })
            .collect();
        let mut methods: BTreeSet<String> = BTreeSet::new();
        for targets in call_targets.values() {
            for t in targets {
                if self.is_method(t) {
                    methods.insert(t.clone());
                }
            }
        }
        let mut flow = FlowGraph::default();
        for (id, n) in &self.flow.nodes {
            if closure.contains(&n.function) {
                flow.nodes.insert(id.clone(), n.clone());
            }
        }
        flow.functions = self
            .flow
            .functions
            .intersection(&closure)
            .cloned()
            .collect();
        flow.incomplete = self
            .flow
            .incomplete
            .iter()
            .filter(|(k, _)| closure.contains(*k))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        BundleData {
            bundle_version: BUNDLE_VERSION.into(),
            prefix: self.prefix.into(),
            modules,
            scopes,
            call_targets,
            methods: methods.into_iter().collect(),
            flow,
            enums: self.enums.slice(&modules_used),
            simulated_calls: super::eval::SIMULATED_CALLS
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
        }
    }
}

/// A bundle loaded for simulation.
pub struct SimBundle {
    prefix: &'static str,
    modules: BTreeMap<String, ParsedModule>,
    scopes: Vec<Scope>,
    call_targets: HashMap<String, Vec<String>>,
    methods: BTreeSet<String>,
    flow: FlowGraph,
    enums: EnumIndex,
}

impl SimBundle {
    pub fn from_data(data: BundleData) -> Result<SimBundle, String> {
        if data.bundle_version != BUNDLE_VERSION {
            return Err(format!(
                "unsupported bundle version {}",
                data.bundle_version
            ));
        }
        let prefix = match data.prefix.as_str() {
            "b" => "b",
            "h" => "h",
            other => return Err(format!("invalid snapshot prefix {other:?}")),
        };
        let mut modules = BTreeMap::new();
        for m in data.modules {
            // A module that no longer parses is skipped: its functions report "no source".
            let Ok(parsed) = ruff_python_parser::parse_module(&m.text) else {
                continue;
            };
            let index = LineIndex::from_source_text(&m.text);
            modules.insert(
                m.name,
                ParsedModule {
                    path: m.path,
                    ast: parsed.into_syntax(),
                    index,
                    text: m.text,
                },
            );
        }
        let scopes = data
            .scopes
            .into_iter()
            .map(|s| Scope {
                symbol: s.symbol,
                module: s.module,
                stmt_path: s
                    .stmt_path
                    .iter()
                    .map(|&i| if i < 0 { usize::MAX } else { i as usize })
                    .collect(),
                body: TextRange::new(
                    TextSize::new(s.body[0]),
                    TextSize::new(s.body[1].max(s.body[0])),
                ),
            })
            .collect();
        Ok(SimBundle {
            prefix,
            modules,
            scopes,
            call_targets: data.call_targets.into_iter().collect(),
            methods: data.methods.into_iter().collect(),
            flow: data.flow,
            enums: data.enums,
        })
    }
}

impl SimEnv for SimBundle {
    fn prefix(&self) -> &'static str {
        self.prefix
    }

    fn function(&self, symbol: &str) -> Option<(&StmtFunctionDef, AnyNodeRef<'_>, &ParsedModule)> {
        let scope = self.scopes.iter().find(|s| s.symbol == symbol)?;
        let module = self.modules.get(&scope.module)?;
        match scope_root(&module.ast, scope)? {
            root @ AnyNodeRef::StmtFunctionDef(def) => Some((def, root, module)),
            _ => None,
        }
    }

    fn is_method(&self, symbol: &str) -> bool {
        self.methods.contains(symbol)
    }

    fn call_targets(&self, callsite: &str) -> Option<&Vec<String>> {
        self.call_targets.get(callsite)
    }

    fn flow(&self) -> &FlowGraph {
        &self.flow
    }

    fn enums(&self) -> &EnumIndex {
        &self.enums
    }

    fn module_of(&self, symbol: &str) -> Option<&str> {
        self.scopes
            .iter()
            .find(|s| s.symbol == symbol)
            .map(|s| s.module.as_str())
    }
}
