//! Calls of what the code takes from a module by a name it has as a value:
//! `globals()["do_" + action](x)`, `getattr(handlers, name)(x)`, and
//! `f = getattr(handlers, name)` with `f(x)` after it. The call graph has no
//! target for them. Every function and class of the module whose name fits
//! may be the one called.

use std::collections::{BTreeMap, BTreeSet};

use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{AnyNodeRef, Expr, ExprCall, Stmt, StmtFunctionDef};
use ruff_text_size::Ranged;

use super::names::Like;
use super::readers::{chain, is_own_module};
use super::{Callable, ParsedModule, Scope, SnapshotGraph, enums, names, place_of, scope_root};
use crate::fast::HashMap;
use crate::model::{Edge, EdgeKind, NodeKind, Resolution};

/// Most functions one call is linked to.
const MAX_TARGETS: usize = 200;

/// A read of a name of a module: the module, `None` for the one the code is
/// in, and the name.
type Read<'a> = (Option<Vec<&'a str>>, &'a Expr);

fn read(e: &Expr) -> Option<Read<'_>> {
    let globals = |e: &Expr| {
        matches!(e, Expr::Call(c) if c.arguments.is_empty()
            && matches!(&*c.func, Expr::Name(n) if n.id.as_str() == "globals"))
    };
    match e {
        Expr::Subscript(s) if globals(&s.value) => Some((None, &s.slice)),
        Expr::Call(c) => match (&*c.func, &*c.arguments.args) {
            (Expr::Attribute(a), [key, ..]) if a.attr.as_str() == "get" && globals(&a.value) => {
                Some((None, key))
            }
            (Expr::Name(f), [of, key, ..]) if f.id.as_str() == "getattr" => {
                if is_own_module(of) {
                    return Some((None, key));
                }
                let (parts, None) = chain(of) else {
                    return None;
                };
                Some((Some(parts), key))
            }
            _ => None,
        },
        _ => None,
    }
}

/// The calls and the names of one function or module, not of those in it.
#[derive(Default)]
struct Calls<'a> {
    bound: BTreeMap<&'a str, Vec<Read<'a>>>,
    calls: Vec<&'a ExprCall>,
}

impl<'a> Visitor<'a> for Calls<'a> {
    fn visit_stmt(&mut self, s: &'a Stmt) {
        match s {
            Stmt::FunctionDef(_) | Stmt::ClassDef(_) => return,
            Stmt::Assign(a) => {
                if let ([Expr::Name(n)], Some(r)) = (&*a.targets, read(&a.value)) {
                    self.bound.entry(n.id.as_str()).or_default().push(r);
                }
            }
            _ => {}
        }
        walk_stmt(self, s);
    }

    fn visit_expr(&mut self, e: &'a Expr) {
        match e {
            Expr::Call(c) => self.calls.push(c),
            Expr::Named(n) => {
                if let (Expr::Name(name), Some(r)) = (&*n.target, read(&n.value)) {
                    self.bound.entry(name.id.as_str()).or_default().push(r);
                }
            }
            _ => {}
        }
        walk_expr(self, e);
    }
}

/// The POSSIBLE calls for the calls of that kind without a target.
pub(super) fn named_calls(
    graph: &SnapshotGraph,
    modules: &BTreeMap<String, ParsedModule>,
    scopes: &[Scope],
    callables: &BTreeMap<String, Callable>,
    enums: &enums::EnumIndex,
) -> Vec<Edge> {
    let reads = |m: &ParsedModule| m.text.contains("globals()") || m.text.contains("getattr(");
    let code: BTreeMap<&str, &ParsedModule> = (modules.iter())
        .filter(|(_, m)| reads(m))
        .map(|(name, m)| (name.as_str(), m))
        .collect();
    let paths: BTreeSet<&str> = code.values().map(|m| m.path.as_str()).collect();
    let mut open: HashMap<(&str, [u64; 4]), usize> = HashMap::default();
    for (i, u) in graph.unresolved_calls.iter().enumerate() {
        if let Some(source) = &u.callsite.source
            && paths.contains(source.path.as_str())
        {
            open.insert(place_of(source), i);
        }
    }
    let mut added = Vec::new();
    if open.is_empty() {
        return added;
    }
    let mut given: HashMap<String, Vec<(String, String)>> = HashMap::default();
    for scope in scopes {
        let Some(parsed) = code.get(scope.module.as_str()) else {
            continue;
        };
        let (body, imports) = match scope_root(&parsed.ast, scope) {
            Some(AnyNodeRef::StmtFunctionDef(f)) => {
                (&f.body, enums::local_aliases(parsed, &scope.module, f))
            }
            Some(AnyNodeRef::ModModule(m)) => (&m.body, BTreeMap::new()),
            _ => continue,
        };
        let mut found = Calls::default();
        found.visit_body(body);
        for call in &found.calls {
            let func = &*call.func;
            let direct = read(func);
            let reads: Vec<&Read<'_>> = match func {
                Expr::Name(n) => found
                    .bound
                    .get(n.id.as_str())
                    .into_iter()
                    .flatten()
                    .collect(),
                _ => direct.iter().collect(),
            };
            if reads.is_empty() {
                continue;
            }
            let span = parsed.span(call.range());
            let Some(&i) = open.get(&place_of(&span)) else {
                continue;
            };
            let u = &graph.unresolved_calls[i];
            let mut targets: BTreeSet<&str> = BTreeSet::new();
            for (of, key) in reads {
                let module = match of {
                    None => scope.module.clone(),
                    Some(parts) => {
                        let local = imports.get(parts[0]).map(|full| {
                            let rest = parts[1..].iter().copied();
                            let all: Vec<&str> =
                                std::iter::once(full.as_str()).chain(rest).collect();
                            enums.resolve_dotted(all.join("."))
                        });
                        match local.or_else(|| enums.resolve(&scope.module, parts)) {
                            Some(full) if modules.contains_key(&full) => full,
                            _ => continue,
                        }
                    }
                };
                let like = names::like(&parsed.ast.body, key);
                let all = given
                    .entry(module)
                    .or_insert_with_key(|m| functions_of(m, callables, enums));
                let fit = all.iter().filter(|(name, _)| match (&like, key) {
                    (_, Expr::StringLiteral(s)) => s.value.to_str() == name,
                    (Some(like), _) => Like::matches(like, name),
                    (None, _) => true,
                });
                let def = |symbol: &str| {
                    let scope = scopes.iter().find(|s| s.symbol == symbol)?;
                    match scope_root(&modules.get(&scope.module)?.ast, scope) {
                        Some(AnyNodeRef::StmtFunctionDef(f)) => Some(f),
                        _ => None,
                    }
                };
                let taken = fit.filter(|(name, f)| {
                    let constructor = !f.ends_with(&format!(".{name}")) && f.ends_with(".__init__");
                    def(f).is_none_or(|def| takes(def, constructor, call))
                });
                targets.extend(taken.filter_map(|(_, f)| Some(callables.get(f)?.id.as_str())));
            }
            if targets.len() > MAX_TARGETS {
                continue;
            }
            added.extend(targets.into_iter().map(|to| Edge {
                id: format!("{}->{to}", u.callsite.id),
                kind: EdgeKind::Calls,
                from: u.caller.clone(),
                to: to.to_owned(),
                resolution: Resolution::Possible,
                callsite: Some(u.callsite.clone()),
                slot: None,
            }));
        }
    }
    added
}

/// Whether the parameters of a function take the arguments of a call.
/// `bound`: the first one gets the object.
fn takes(def: &StmtFunctionDef, bound: bool, call: &ExprCall) -> bool {
    let p = &*def.parameters;
    let given = &call.arguments;
    let spread = given.args.iter().any(Expr::is_starred_expr)
        || given.keywords.iter().any(|k| k.arg.is_none());
    if spread || !def.decorator_list.is_empty() {
        return true;
    }
    let mut places = p.posonlyargs.iter().chain(&p.args);
    if bound {
        places.next();
    }
    let places: Vec<_> = places.collect();
    let by_name = |name: &str| {
        given
            .keywords
            .iter()
            .any(|k| k.arg.as_deref() == Some(name))
    };
    let named = |name: &str| {
        let mut all = p.args.iter().chain(&p.kwonlyargs);
        p.kwarg.is_some() || all.any(|q| q.parameter.name.as_str() == name)
    };
    let missing = |(i, q): (usize, &&ruff_python_ast::ParameterWithDefault)| {
        i >= given.args.len() && q.default.is_none() && !by_name(q.parameter.name.as_str())
    };
    (p.vararg.is_some() || given.args.len() <= places.len())
        && given
            .keywords
            .iter()
            .filter_map(|k| k.arg.as_deref())
            .all(named)
        && !places.iter().enumerate().any(missing)
        && !(p.kwonlyargs.iter())
            .any(|q| q.default.is_none() && !by_name(q.parameter.name.as_str()))
}

/// The names of `module` that a call of runs a function of the analyzed
/// code, with that function: for a class its constructor.
fn functions_of(
    module: &str,
    callables: &BTreeMap<String, Callable>,
    enums: &enums::EnumIndex,
) -> Vec<(String, String)> {
    let run = |symbol: &str| -> Option<String> {
        if let Some(line) = enums.line_of(symbol) {
            let made = |c: &str| format!("{c}.__init__");
            let mut line = line.into_iter().map(made);
            return line.find(|f| callables.contains_key(f));
        }
        let c = callables.get(symbol)?;
        (!matches!(c.kind, NodeKind::Class | NodeKind::Module)).then(|| symbol.to_owned())
    };
    let prefix = format!("{module}.");
    let own = (callables.range(prefix.clone()..))
        .take_while(|(s, _)| s.starts_with(&prefix))
        .map(|(s, _)| (&s[prefix.len()..], s.as_str()))
        .filter(|(name, _)| !name.contains(['.', '#', '<']));
    let imported = enums.imported(module).iter();
    let imported = imported.map(|(name, full)| (name.as_str(), full.as_str()));
    own.chain(imported)
        .filter_map(|(name, full)| Some((name.to_owned(), run(full)?)))
        .collect()
}
