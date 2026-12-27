//! Real input values for exploration: literal arguments of the calls to an
//! explored function anywhere in the repository (tests included, also
//! outside the source root), and the rows of `@pytest.mark.parametrize`
//! tests that pass their parameters on to it. The code is only read.

use crate::fast::HashMap;
use std::collections::BTreeMap;
use std::path::Path;

use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{self as ast, Expr, ModModule, Stmt};

use crate::languages::python::enums::dotted;
use crate::languages::python::eval::{SimEnv, literal_default};
use crate::languages::python::value::Value;

/// Entry symbol -> parameter -> sample values.
pub type Samples = BTreeMap<String, BTreeMap<String, Vec<Value>>>;

/// Sample values kept per parameter.
pub const MAX_PER_PARAM: usize = 6;
const MAX_FILE_BYTES: u64 = 512 * 1024;
const MAX_FILES: usize = 5000;

/// Positional and keyword parameter names of each entry, with how many
/// leading parameters a call binds implicitly (`cls` of a classmethod).
struct Signature {
    positional: Vec<String>,
    keyword: Vec<String>,
}

/// Collect samples for `entries` from the `.py` files under `root`;
/// `named` gives the module of a file that has another name than its path,
/// and reads such names in the imports of the file.
pub fn mine(
    root: &Path,
    files: &[String],
    entries: &[String],
    env: &dyn SimEnv,
    named: &dyn Fn(&str, &mut ModModule) -> Option<String>,
) -> Samples {
    let mut sigs: HashMap<&str, Signature> = HashMap::default();
    for entry in entries {
        // Instance methods need a receiver whose class a call site does not
        // say; plain functions, static and class methods are mined.
        let kind = super::method_kind(env, entry);
        if env.is_method(entry)
            && !matches!(
                kind,
                Some(super::MethodKind::Static | super::MethodKind::Class)
            )
        {
            continue;
        }
        let Some((def, _, _)) = env.function(entry) else {
            continue;
        };
        let p = &def.parameters;
        let mut positional: Vec<String> = p
            .posonlyargs
            .iter()
            .chain(p.args.iter())
            .map(|a| a.parameter.name.id.to_string())
            .collect();
        if matches!(kind, Some(super::MethodKind::Class)) && !positional.is_empty() {
            positional.remove(0);
        }
        let keyword = positional
            .iter()
            .skip(p.posonlyargs.len())
            .cloned()
            .chain(p.kwonlyargs.iter().map(|a| a.parameter.name.id.to_string()))
            .collect();
        sigs.insert(
            entry.as_str(),
            Signature {
                positional,
                keyword,
            },
        );
    }
    let mut out = Samples::new();
    if sigs.is_empty() {
        return out;
    }
    // Only files that mention an entry's name are parsed.
    let names: Vec<&str> = sigs.keys().filter_map(|s| s.rsplit('.').next()).collect();
    for rel in files.iter().take(MAX_FILES) {
        let path = root.join(rel);
        if std::fs::metadata(&path).map_or(true, |m| m.len() > MAX_FILE_BYTES) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        if !names.iter().any(|n| text.contains(n)) {
            continue;
        }
        let Ok(parsed) = ruff_python_parser::parse_module(&text) else {
            continue;
        };
        let mut ast = parsed.into_syntax();
        let module = named(rel, &mut ast).unwrap_or_else(|| module_name(rel));
        let mut v = Calls {
            env,
            sigs: &sigs,
            module: &module,
            package: rel.ends_with("__init__.py"),
            imports: vec![HashMap::default()],
            params: Vec::new(),
            out: &mut out,
        };
        v.visit_body(&ast.body);
    }
    out
}

/// Samples as Python literal source, for the report bundle. Values whose
/// repr does not read back as the same literal are left out.
pub fn to_source(samples: &Samples) -> BTreeMap<String, BTreeMap<String, Vec<String>>> {
    let mut out = BTreeMap::new();
    for (entry, params) in samples {
        let mut ps = BTreeMap::new();
        for (param, values) in params {
            let src: Vec<String> = values
                .iter()
                .map(|v| v.to_string())
                .filter(|s| {
                    parse_literal(s).is_some_and(|back| values.iter().any(|v| v.same(&back)))
                })
                .collect();
            if !src.is_empty() {
                ps.insert(param.clone(), src);
            }
        }
        if !ps.is_empty() {
            out.insert(entry.clone(), ps);
        }
    }
    out
}

/// The inverse of [`to_source`]; unreadable entries are skipped.
pub fn from_source(src: &BTreeMap<String, BTreeMap<String, Vec<String>>>) -> Samples {
    src.iter()
        .map(|(entry, params)| {
            let ps = params
                .iter()
                .map(|(p, vs)| {
                    let vals = vs
                        .iter()
                        .filter_map(|s| parse_literal(s))
                        .take(MAX_PER_PARAM)
                        .collect();
                    (p.clone(), vals)
                })
                .collect();
            (entry.clone(), ps)
        })
        .collect()
}

fn parse_literal(src: &str) -> Option<Value> {
    let parsed = crate::languages::python::nesting::parse_expression(src)?;
    literal_default(parsed.expr())
}

/// `pkg/sub/mod.py` -> `pkg.sub.mod` (`src/` and `__init__` dropped).
fn module_name(rel: &str) -> String {
    let rel = rel.strip_suffix(".py").unwrap_or(rel);
    let rel = rel.strip_suffix("/__init__").unwrap_or(rel);
    let rel = rel.strip_prefix("src/").unwrap_or(rel);
    rel.replace('/', ".")
}

struct Calls<'a> {
    env: &'a dyn SimEnv,
    sigs: &'a HashMap<&'a str, Signature>,
    module: &'a str,
    package: bool,
    /// Local name -> dotted target, per scope (module first).
    imports: Vec<HashMap<String, String>>,
    /// Parametrized test parameters of the enclosing functions.
    params: Vec<HashMap<String, Vec<Value>>>,
    out: &'a mut Samples,
}

impl Calls<'_> {
    fn import(&mut self, stmt: &Stmt) {
        let scope = self.imports.last_mut().expect("a scope");
        match stmt {
            Stmt::Import(i) => {
                for a in &i.names {
                    let full = a.name.id.to_string();
                    match &a.asname {
                        Some(n) => scope.insert(n.id.to_string(), full),
                        None => {
                            let first = full.split('.').next().unwrap_or(&full).to_owned();
                            scope.insert(first.clone(), first)
                        }
                    };
                }
            }
            Stmt::ImportFrom(f) => {
                let base = match f.level {
                    0 => f.module.as_ref().map(|m| m.id.to_string()),
                    level => {
                        // Relative import: from the package of this module.
                        let mut parts: Vec<&str> = self.module.split('.').collect();
                        let up = if self.package { level - 1 } else { level } as usize;
                        if up > parts.len() {
                            return;
                        }
                        parts.truncate(parts.len() - up);
                        let mut base = parts.join(".");
                        if let Some(m) = &f.module {
                            if !base.is_empty() {
                                base.push('.');
                            }
                            base.push_str(m.id.as_str());
                        }
                        Some(base)
                    }
                };
                let Some(base) = base else { return };
                for a in &f.names {
                    if a.name.id.as_str() == "*" {
                        continue;
                    }
                    let local = a.asname.as_ref().unwrap_or(&a.name).id.to_string();
                    scope.insert(local, format!("{base}.{}", a.name.id));
                }
            }
            _ => {}
        }
    }

    /// The entry a callee expression names, through this file's imports and
    /// the analyzed package's re-exports.
    fn entry_of(&self, func: &Expr) -> Option<&str> {
        let parts = dotted(func)?;
        let target = self
            .imports
            .iter()
            .rev()
            .find_map(|s| s.get(parts[0]))
            .map(|base| {
                std::iter::once(base.as_str())
                    .chain(parts[1..].iter().copied())
                    .collect::<Vec<_>>()
                    .join(".")
            })
            // A function of the same module.
            .unwrap_or_else(|| format!("{}.{}", self.module, parts.join(".")));
        if let Some((k, _)) = self.sigs.get_key_value(target.as_str()) {
            return Some(k);
        }
        // `pkg.name` re-exported from `pkg.sub`: resolve through the index.
        let t: Vec<&str> = target.split('.').collect();
        for i in (1..t.len()).rev() {
            let module = t[..i].join(".");
            if let Some(full) = self.env.enums().resolve(&module, &t[i..])
                && let Some((k, _)) = self.sigs.get_key_value(full.as_str())
            {
                return Some(k);
            }
        }
        None
    }

    /// Values an argument expression can stand for: a literal, or a
    /// parametrized test parameter.
    fn values(&self, e: &Expr) -> Vec<Value> {
        if let Some(v) = literal_default(e) {
            return vec![v];
        }
        if let Expr::Name(n) = e {
            for scope in self.params.iter().rev() {
                if let Some(vs) = scope.get(n.id.as_str()) {
                    return vs.clone();
                }
            }
        }
        Vec::new()
    }

    fn record(&mut self, entry: &str, param: &str, values: Vec<Value>) {
        let slot = self
            .out
            .entry(entry.to_owned())
            .or_default()
            .entry(param.to_owned())
            .or_default();
        for v in values {
            if slot.len() >= MAX_PER_PARAM {
                break;
            }
            if !slot.iter().any(|x| x.same(&v)) {
                slot.push(v);
            }
        }
    }
}

/// `@pytest.mark.parametrize("a, b", [(1, 2), (3, 4)])`: values by name.
fn parametrized(def: &ast::StmtFunctionDef) -> HashMap<String, Vec<Value>> {
    let mut out: HashMap<String, Vec<Value>> = HashMap::default();
    for d in &def.decorator_list {
        let Expr::Call(c) = &d.expression else {
            continue;
        };
        if !dotted(&c.func).is_some_and(|p| p.last() == Some(&"parametrize")) {
            continue;
        }
        let [names, rows, ..] = &*c.arguments.args else {
            continue;
        };
        let names: Vec<String> = match names {
            Expr::StringLiteral(s) => s
                .value
                .to_str()
                .split(',')
                .map(|n| n.trim().to_owned())
                .filter(|n| !n.is_empty())
                .collect(),
            Expr::List(l) => l
                .elts
                .iter()
                .filter_map(|e| match e {
                    Expr::StringLiteral(s) => Some(s.value.to_str().to_owned()),
                    _ => None,
                })
                .collect(),
            Expr::Tuple(t) => t
                .elts
                .iter()
                .filter_map(|e| match e {
                    Expr::StringLiteral(s) => Some(s.value.to_str().to_owned()),
                    _ => None,
                })
                .collect(),
            _ => continue,
        };
        let rows: &[Expr] = match rows {
            Expr::List(l) => &l.elts,
            Expr::Tuple(t) => &t.elts,
            _ => continue,
        };
        for row in rows {
            // `pytest.param(1, 2, id="x")`: its positional arguments.
            let row = match row {
                Expr::Call(p) if dotted(&p.func).is_some_and(|x| x.last() == Some(&"param")) => {
                    p.arguments.args.to_vec()
                }
                Expr::Tuple(t) if names.len() > 1 => t.elts.clone(),
                Expr::List(l) if names.len() > 1 => l.elts.clone(),
                other => vec![other.clone()],
            };
            if row.len() != names.len() {
                continue;
            }
            for (name, e) in names.iter().zip(&row) {
                if let Some(v) = literal_default(e) {
                    let slot = out.entry(name.clone()).or_default();
                    if slot.len() < MAX_PER_PARAM * 2 && !slot.iter().any(|x| x.same(&v)) {
                        slot.push(v);
                    }
                }
            }
        }
    }
    out
}

impl Visitor<'_> for Calls<'_> {
    fn visit_stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::Import(_) | Stmt::ImportFrom(_) => self.import(stmt),
            Stmt::FunctionDef(f) => {
                for d in &f.decorator_list {
                    self.visit_expr(&d.expression);
                }
                self.imports.push(HashMap::default());
                self.params.push(parametrized(f));
                self.visit_body(&f.body);
                self.params.pop();
                self.imports.pop();
                return;
            }
            _ => {}
        }
        walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, e: &Expr) {
        if let Expr::Call(c) = e
            && let Some(entry) = self.entry_of(&c.func)
        {
            let entry = entry.to_owned();
            let sig = &self.sigs[entry.as_str()];
            let mut found: Vec<(String, Vec<Value>)> = Vec::new();
            for (i, a) in c.arguments.args.iter().enumerate() {
                if matches!(a, Expr::Starred(_)) {
                    break;
                }
                if let Some(name) = sig.positional.get(i) {
                    found.push((name.clone(), self.values(a)));
                }
            }
            for k in c.arguments.keywords.iter() {
                if let Some(name) = k.arg.as_ref().map(|n| n.id.to_string())
                    && sig.keyword.contains(&name)
                {
                    found.push((name, self.values(&k.value)));
                }
            }
            for (name, values) in found {
                self.record(&entry, &name, values);
            }
        }
        walk_expr(self, e);
    }
}
