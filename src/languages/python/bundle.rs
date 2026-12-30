//! Slice bundle: what simulation needs for one snapshot, small enough to
//! embed in `report.html` and load in the browser (wasm32, no PyCG).
//!
//! Contains the source of the modules that define the functions reachable
//! (through resolved calls) from the functions in scope, their scopes, the
//! call targets of their call sites, which of them are methods, and their
//! flow nodes (for NOT_EXECUTED cells and before/after alignment).

use crate::fast::HashMap;
use crate::fast::Id;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

use ruff_python_ast::{AnyNodeRef, StmtFunctionDef};
use ruff_text_size::{TextRange, TextSize};
use serde::{Deserialize, Serialize};

use super::enums::EnumIndex;
use super::eval::SimEnv;
use super::rebinding::{To, visit_at};
use super::{ParsedModule, PythonSnapshot, Rewrite, Scope, library, scope_root};
use crate::analysis::value::FlowGraph;

pub const BUNDLE_VERSION: &str = "1";

#[derive(Serialize, Deserialize, Debug)]
pub struct BundleModule {
    pub name: String,
    pub path: String,
    pub text: String,
    /// Imports read by another module name than the text has.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rewritten: Vec<Rewrite>,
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
    pub call_targets: BTreeMap<Id, Vec<Id>>,
    /// See `SimEnv::uneven_call`.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub uneven_calls: BTreeSet<String>,
    pub methods: Vec<String>,
    pub flow: FlowGraph,
    /// Enum classes and the import names that refer to them.
    #[serde(default)]
    pub enums: EnumIndex,
    /// Calls the evaluator computes itself (for the report's stub list).
    #[serde(default)]
    pub simulated_calls: Vec<String>,
    /// Inputs the repository passes to explored functions (Python literal
    /// source by entry and parameter), so the report explores as the CLI did.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub samples: BTreeMap<String, BTreeMap<String, Vec<String>>>,
}

impl PythonSnapshot {
    /// Bundle for simulating any function in `functions` (and what it calls)
    /// with objects of `classes` as inputs.
    pub fn bundle(&self, functions: &BTreeSet<String>, classes: &BTreeSet<String>) -> BundleData {
        let scope_of: HashMap<&str, &Scope> =
            self.scopes.iter().map(|s| (s.symbol.as_str(), s)).collect();
        let mut sites_by_fn: HashMap<&str, Vec<(&Id, &Vec<Id>)>> = HashMap::default();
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
        let mut records_seen: BTreeSet<String> = BTreeSet::new();
        // Modules whose module-level expressions a run may compute, and the
        // functions and classes those expressions name (fixed point).
        let mut expr_modules: BTreeSet<String> = BTreeSet::new();
        for class in classes {
            let of = match self.enums.classes.contains_key(class) {
                true => (self.enums.enum_line(class).into_iter())
                    .flat_map(|c| self.enums.symbols_in(c))
                    .collect(),
                false => self.methods_with_bases(vec![class.clone()], &mut records_seen),
            };
            queue.extend(of.into_iter().filter(|s| scope_of.contains_key(s.as_str())));
            expr_modules.extend(self.owner_module(class));
        }
        // What the code puts on `logging.Logger`: any call of a logger may
        // run it.
        for f in self
            .enums
            .logger_methods
            .values()
            .flat_map(|m| &m.functions)
        {
            if scope_of.contains_key(f.as_str()) {
                queue.push_back(f.clone());
            }
        }
        loop {
            while let Some(f) = queue.pop_front() {
                if !closure.insert(f.clone()) {
                    continue;
                }
                // A nested entry runs its enclosing function first.
                if let Some((owner, _)) = f.rsplit_once('.')
                    && self.function(owner).is_some()
                    && !closure.contains(owner)
                {
                    queue.push_back(owner.to_owned());
                }
                for (id, targets) in sites_by_fn.get(f.as_str()).into_iter().flatten() {
                    call_targets.insert((*id).clone(), (*targets).clone());
                    for t in targets.iter() {
                        if scope_of.contains_key(t.as_str()) && !closure.contains(t.as_str()) {
                            queue.push_back(t.to_string());
                        }
                    }
                }
                // What is registered with it (`functools.singledispatch`).
                for r in self.enums.dispatch.registered(&f).unwrap_or_default() {
                    expr_modules.insert(r.module.clone());
                    queue.extend(r.function.clone());
                }
                // Classes the function names (constructors, annotations, method
                // owners): all their methods can run on an instance.
                let mut records: Vec<String> = self.records_named_in(&f);
                if let Some((owner, _)) = f.rsplit_once('.')
                    && self.enums.record_def(owner).is_some()
                {
                    records.push(owner.to_owned());
                }
                records.extend(
                    self.enums
                        .local_records
                        .keys()
                        .filter(|k| k.rsplit_once('.').is_some_and(|(o, _)| o == f))
                        .cloned(),
                );
                // Classes defined in one branch of its module, or of the one a
                // name it uses comes from.
                let branches = &self.enums.branch_records;
                if !branches.is_empty() {
                    let of = scope_of.get(f.as_str()).map(|s| s.module.as_str());
                    records.extend(
                        (branches.iter())
                            .filter(|(_, r)| Some(r.module.as_str()) == of)
                            .map(|(k, _)| k.clone()),
                    );
                    records.extend(self.named_in(&f, |full| branches.contains_key(full)));
                }
                // Enum classes and what they derive from: their methods run on
                // members, when they are made, compared or shown.
                let mut enums = self.enums_named_in(&f);
                if let Some((owner, _)) = f.rsplit_once('.')
                    && self.enums.classes.contains_key(owner)
                {
                    enums.push(owner.to_owned());
                }
                for e in &enums {
                    for c in self.enums.enum_line(e) {
                        if !records_seen.insert(c.to_owned()) {
                            continue;
                        }
                        for symbol in self.enums.symbols_in(c) {
                            if scope_of.contains_key(symbol.as_str()) && !closure.contains(&symbol)
                            {
                                queue.push_back(symbol);
                            }
                        }
                    }
                }
                for symbol in self.methods_with_bases(records, &mut records_seen) {
                    if scope_of.contains_key(symbol.as_str()) && !closure.contains(&symbol) {
                        queue.push_back(symbol);
                    }
                }
            }
            let mut pending: Vec<String> = closure
                .iter()
                .filter_map(|f| scope_of.get(f.as_str()).map(|s| s.module.clone()))
                .chain(expr_modules.iter().cloned())
                // Modules a function uses as values (`m = block_token`).
                .chain(
                    closure
                        .iter()
                        .flat_map(|f| self.named_in(f, |full| self.modules.contains_key(full))),
                )
                .collect();
            let mut seen: BTreeSet<String> = BTreeSet::new();
            while let Some(m) = pending.pop() {
                if !seen.insert(m.clone()) {
                    continue;
                }
                expr_modules.insert(m.clone());
                for full in self.module_expr_refs(&m) {
                    let mut named = vec![full.clone()];
                    if let Some(def) = self.enums.records.get(&full) {
                        named.extend(def.symbols_run(&full));
                    }
                    for symbol in named {
                        if scope_of.contains_key(symbol.as_str()) && !closure.contains(&symbol) {
                            queue.push_back(symbol);
                        }
                    }
                    if let Some(owner) = self.owner_module(&full)
                        && expr_modules.insert(owner.clone())
                    {
                        pending.push(owner);
                    }
                }
            }
            if queue.is_empty() {
                break;
            }
        }
        let modules_used: BTreeSet<&str> = closure
            .iter()
            .filter_map(|f| scope_of.get(f.as_str()).map(|s| s.module.as_str()))
            .chain(expr_modules.iter().map(String::as_str))
            .collect();
        let modules = modules_used
            .iter()
            .filter_map(|m| {
                self.modules.get(*m).map(|pm| BundleModule {
                    name: (*m).to_owned(),
                    path: pm.path.to_string(),
                    text: pm.text.clone(),
                    rewritten: pm.rewritten.clone(),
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
        let called = call_targets.values().flatten().map(Id::as_str);
        for t in called.chain(closure.iter().map(String::as_str)) {
            if self.is_method(t) {
                methods.insert(t.to_owned());
            }
        }
        let mut flow = FlowGraph::default();
        for (id, n) in &self.flow.nodes {
            if closure.contains(n.function.as_str()) {
                flow.nodes.insert(id.clone(), n.clone());
            }
        }
        flow.functions = self
            .flow
            .functions
            .iter()
            .filter(|f| closure.contains(f.as_str()))
            .cloned()
            .collect();
        flow.incomplete = self
            .flow
            .incomplete
            .iter()
            .filter(|(k, _)| closure.contains(k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        BundleData {
            bundle_version: BUNDLE_VERSION.into(),
            prefix: self.prefix.into(),
            modules,
            scopes,
            uneven_calls: (self.uneven_calls.iter())
                .filter(|id| {
                    let of = id.split_once(":call:").and_then(|(_, t)| t.split_once('@'));
                    of.is_some_and(|(function, _)| closure.contains(function))
                })
                .cloned()
                .collect(),
            call_targets,
            methods: methods.into_iter().collect(),
            flow,
            enums: self.enums.slice(&modules_used),
            simulated_calls: super::eval::SIMULATED_CALLS
                .iter()
                .chain(super::eval::STDLIB_CALLS)
                .chain(super::eval::STDLIB_METHODS)
                .chain(super::eval::GETTEXT_CALLS)
                .chain(super::eval::MATH_CALLS)
                .chain(super::eval::OPERATOR_CALLS)
                .chain(super::eval::PURE_STDLIB_CALLS)
                .chain(super::eval::COLLECTION_CALLS)
                .map(|s| (*s).to_owned())
                .collect(),
            samples: BTreeMap::new(),
        }
    }
}

impl PythonSnapshot {
    /// The functions in the bodies of `records` and of their bases, without
    /// those of the classes in `seen`.
    fn methods_with_bases(
        &self,
        mut records: Vec<String>,
        seen: &mut BTreeSet<String>,
    ) -> Vec<String> {
        let mut out = Vec::new();
        while let Some(r) = records.pop() {
            if !seen.insert(r.clone()) {
                continue;
            }
            if let Some(def) = self.enums.record_def(&r) {
                records.extend(def.bases.iter().cloned());
                out.extend(self.enums.symbols_in(&r));
            }
        }
        out
    }

    /// Enum classes that a function's body names.
    fn enums_named_in(&self, function: &str) -> Vec<String> {
        self.named_in(function, |full| self.enums.classes.contains_key(full))
    }

    /// Full symbols the module-level expressions of `module` name.
    fn module_expr_refs(&self, module: &str) -> Vec<String> {
        use ruff_python_ast::visitor::{Visitor, walk_expr};
        struct Names(Vec<Vec<String>>);
        impl Visitor<'_> for Names {
            fn visit_expr(&mut self, expr: &ruff_python_ast::Expr) {
                if let Some(parts) = super::enums::dotted(expr) {
                    self.0.push(parts.into_iter().map(str::to_owned).collect());
                    if !matches!(expr, ruff_python_ast::Expr::Attribute(_)) {
                        return;
                    }
                }
                walk_expr(self, expr);
            }
        }
        let Some(pm) = self.modules.get(module) else {
            return Vec::new();
        };
        let prefix = format!("{module}.");
        let ranges: Vec<TextRange> = self
            .enums
            .module_exprs
            .range(prefix.clone()..)
            .take_while(|(k, _)| k.starts_with(&prefix))
            .filter(|(k, _)| !k[prefix.len()..].contains('.'))
            .map(|(_, r)| TextRange::new(TextSize::new(r[0]), TextSize::new(r[1])))
            .collect();
        // Statements that change those names at import time, which a run
        // repeats (`SPECS.update({...})`).
        let updates: Vec<TextRange> = self
            .enums
            .module_updates
            .range(prefix.clone()..)
            .take_while(|(k, _)| k.starts_with(&prefix))
            .filter(|(k, _)| !k[prefix.len()..].contains('.'))
            .chain(
                // What the module sets on its classes.
                self.enums
                    .class_updates
                    .range(prefix.clone()..)
                    .take_while(|(k, _)| k.starts_with(&prefix)),
            )
            .flat_map(|(_, rs)| rs.iter())
            .map(|r| TextRange::new(TextSize::new(r[0]), TextSize::new(r[1])))
            .collect();
        let mut names = Names(Vec::new());
        for stmt in super::effective_body(&pm.ast.body) {
            if updates.contains(&ruff_text_size::Ranged::range(stmt)) {
                names.visit_stmt(stmt);
                continue;
            }
            // The decorators and keywords of a class a run applies.
            if let ruff_python_ast::Stmt::ClassDef(c) = stmt
                && self
                    .enums
                    .made_by_code
                    .contains(&format!("{prefix}{}", c.name.as_str()))
            {
                for d in &c.decorator_list {
                    names.visit_expr(&d.expression);
                }
                for k in c.arguments.iter().flat_map(|a| a.keywords.iter()) {
                    names.visit_expr(&k.value);
                }
            }
            let value = match stmt {
                ruff_python_ast::Stmt::Assign(a) => Some(a.value.as_ref()),
                ruff_python_ast::Stmt::AnnAssign(a) => a.value.as_deref(),
                _ => None,
            };
            if let Some(v) = value
                && ranges.contains(&ruff_text_size::Ranged::range(v))
            {
                names.visit_expr(v);
            }
        }
        // What binds the name of a function again (`show = traced(show)`).
        let mut defs: Vec<String> = Vec::new();
        for (_, all) in self.enums.rebound.in_module(module) {
            for b in all {
                match &b.to {
                    To::Def(symbol) => defs.push(symbol.clone()),
                    To::Wrapped(at) | To::Value(at) | To::Block(at) => {
                        let range = TextRange::new(at[0].into(), at[1].into());
                        visit_at(&pm.ast.body, range, &mut names);
                    }
                }
            }
        }
        // Names imported from another module that a run computes there.
        let mut out: Vec<String> = self
            .enums
            .alias_targets(module)
            .into_iter()
            .filter(|t| {
                self.enums.module_exprs.contains_key(t) || self.enums.module_objects.contains_key(t)
            })
            .collect();
        out.extend(defs);
        for parts in names.0 {
            let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
            for n in (1..=parts.len()).rev() {
                if let Some(full) = self.enums.resolve(module, &parts[..n]) {
                    out.push(full);
                    break;
                }
            }
        }
        // `X = Class(...)`, `X = factory(...)` built when a run reads them.
        out.extend(
            self.enums
                .module_objects
                .range(prefix.clone()..)
                .take_while(|(k, _)| k.starts_with(&prefix))
                .filter(|(k, _)| !k[prefix.len()..].contains('.'))
                .map(|(_, o)| o.class.clone()),
        );
        out.sort();
        out.dedup();
        out
    }

    /// The analyzed module that defines (or is) a full symbol.
    fn owner_module(&self, full: &str) -> Option<String> {
        let mut cur = full;
        loop {
            if self.modules.contains_key(cur) {
                return Some(cur.to_owned());
            }
            cur = cur.rsplit_once('.')?.0;
        }
    }

    /// Record classes that a function's body or annotations name.
    fn records_named_in(&self, function: &str) -> Vec<String> {
        self.named_in(function, |full| self.enums.records.contains_key(full))
    }

    /// Classes a function's body or annotations name that satisfy `keep`.
    fn named_in(&self, function: &str, keep: impl Fn(&str) -> bool) -> Vec<String> {
        use ruff_python_ast::visitor::{Visitor, walk_expr};
        struct Names(Vec<Vec<String>>);
        impl Visitor<'_> for Names {
            fn visit_expr(&mut self, expr: &ruff_python_ast::Expr) {
                if let Some(parts) = super::enums::dotted(expr) {
                    self.0.push(parts.into_iter().map(str::to_owned).collect());
                    if !matches!(expr, ruff_python_ast::Expr::Attribute(_)) {
                        return;
                    }
                }
                walk_expr(self, expr);
            }
        }
        let Some((def, _, _)) = self.function(function) else {
            return Vec::new();
        };
        let Some(module) = self
            .scopes
            .iter()
            .find(|s| s.symbol == function)
            .map(|s| s.module.clone())
        else {
            return Vec::new();
        };
        let mut names = Names(Vec::new());
        names.visit_body(&def.body);
        let p = &def.parameters;
        for pd in p
            .posonlyargs
            .iter()
            .chain(p.args.iter())
            .chain(p.kwonlyargs.iter())
        {
            if let Some(a) = pd.parameter.annotation.as_deref() {
                names.visit_expr(a);
            }
            // A default that builds an object (`highlighter=Highlighter()`).
            if let Some(d) = pd.default.as_deref() {
                names.visit_expr(d);
            }
        }
        if let Some(r) = def.returns.as_deref() {
            names.visit_expr(r);
        }
        let mut out = Vec::new();
        for parts in names.0 {
            let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
            // `a.b.C.method` resolves through its prefixes too.
            for n in (1..=parts.len()).rev() {
                if let Some(full) = self.enums.resolve(&module, &parts[..n])
                    && keep(&full)
                {
                    out.push(full);
                    break;
                }
            }
        }
        out.sort();
        out.dedup();
        out
    }
}

/// A bundle loaded for simulation.
pub struct SimBundle {
    prefix: &'static str,
    modules: BTreeMap<String, ParsedModule>,
    scopes: Vec<Scope>,
    scope_index: HashMap<String, usize>,
    call_targets: HashMap<Id, Vec<Id>>,
    uneven_calls: BTreeSet<String>,
    methods: BTreeSet<String>,
    flow: FlowGraph,
    enums: EnumIndex,
    samples: crate::simulation::explore::samples::Samples,
}

impl SimBundle {
    /// Repository inputs for exploration carried by the bundle.
    pub fn samples(&self) -> &crate::simulation::explore::samples::Samples {
        &self.samples
    }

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
            // The command line bundles no module beyond the nesting limit; one
            // from elsewhere must not reach the parser, which recurses.
            if !super::nesting::within_limit(&m.text) {
                continue;
            }
            let Ok(parsed) = ruff_python_parser::parse_module(&m.text) else {
                continue;
            };
            let mut module = ParsedModule::new(m.path, m.text, parsed);
            module.rewrite(m.rewritten);
            modules.insert(m.name, module);
        }
        let scopes: Vec<Scope> = data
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
            scope_index: super::index_scopes(&scopes),
            scopes,
            call_targets: data.call_targets.into_iter().collect(),
            uneven_calls: data.uneven_calls,
            methods: data.methods.into_iter().collect(),
            flow: data.flow,
            enums: data.enums,
            samples: crate::simulation::explore::samples::from_source(&data.samples),
        })
    }
}

impl SimEnv for SimBundle {
    fn prefix(&self) -> &'static str {
        self.prefix
    }

    fn function(&self, symbol: &str) -> Option<(&StmtFunctionDef, AnyNodeRef<'_>, &ParsedModule)> {
        let Some(&at) = self.scope_index.get(symbol) else {
            return library::function(symbol);
        };
        let scope = &self.scopes[at];
        let module = self.modules.get(&scope.module)?;
        match scope_root(&module.ast, scope)? {
            root @ AnyNodeRef::StmtFunctionDef(def) => Some((def, root, module)),
            _ => None,
        }
    }

    fn is_method(&self, symbol: &str) -> bool {
        self.methods.contains(symbol) || library::is_method(symbol)
    }

    fn call_targets(&self, callsite: &str) -> Option<&Vec<Id>> {
        self.call_targets.get(callsite)
    }

    fn uneven_call(&self, callsite: &str) -> bool {
        self.uneven_calls.contains(callsite)
    }

    fn flow(&self) -> &FlowGraph {
        &self.flow
    }

    fn enums(&self) -> &EnumIndex {
        &self.enums
    }

    fn module_of(&self, symbol: &str) -> Option<&str> {
        self.scope_index
            .get(symbol)
            .map(|&i| self.scopes[i].module.as_str())
            .or_else(|| library::module_of(symbol))
    }

    fn parsed_module(&self, name: &str) -> Option<&ParsedModule> {
        self.modules.get(name).or_else(|| library::module(name))
    }
}
