//! What changes Explore cannot run do: for a module or class body, the
//! names whose assignment changed, their old and new values and the
//! functions that read them; for a test, the checks it removed, added or
//! gave another expected value, and the analyzed functions it calls.

use crate::fast::HashMap;
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};

use ruff_python_ast::visitor::{Visitor, walk_expr};
use ruff_python_ast::{Expr, Stmt};
use ruff_text_size::Ranged;

use super::{ParsedModule, PythonSnapshot};
use crate::model::NodeKind;

/// Readers listed per changed name.
const MAX_READERS: usize = 8;
/// Changed names described per module or class.
const MAX_NAMES: usize = 12;
/// Characters of a value shown.
const MAX_VALUE: usize = 120;

/// One side's assignments by name, and its other statements (calls,
/// imports, class headers) by text.
#[derive(Default)]
struct Body {
    names: BTreeMap<String, Vec<String>>,
    other: BTreeSet<String>,
}

/// Source text on one line (compared in full, shortened when shown).
fn squash(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A value shortened for a note.
fn short(text: &str) -> String {
    if text.chars().count() > MAX_VALUE {
        format!("{}…", text.chars().take(MAX_VALUE).collect::<String>())
    } else {
        text.to_owned()
    }
}

/// An old and a new value shortened around their first difference, so a
/// change at the end of a long literal still shows.
fn pair(old: &str, new: &str) -> (String, String) {
    let (b, a): (Vec<char>, Vec<char>) = (old.chars().collect(), new.chars().collect());
    let common = b.iter().zip(&a).take_while(|(x, y)| x == y).count();
    let start = if common > MAX_VALUE / 2 {
        common - MAX_VALUE / 4
    } else {
        0
    };
    let cut = |c: &[char]| {
        let tail: String = c[start.min(c.len())..].iter().collect();
        format!("{}{}", if start > 0 { "…" } else { "" }, short(&tail))
    };
    (cut(&b), cut(&a))
}

fn target_names(target: &Expr, out: &mut Vec<String>) {
    match target {
        Expr::Name(n) => out.push(n.id.to_string()),
        Expr::Tuple(t) => t.elts.iter().for_each(|e| target_names(e, out)),
        Expr::List(l) => l.elts.iter().for_each(|e| target_names(e, out)),
        Expr::Starred(s) => target_names(&s.value, out),
        _ => {}
    }
}

fn collect(stmts: &[Stmt], module: &ParsedModule, body: &mut Body) {
    let text = |s: &Stmt| squash(&module.text[s.range()]);
    for stmt in stmts {
        match stmt {
            Stmt::Assign(a) => {
                let value = squash(&module.text[a.value.range()]);
                let mut names = Vec::new();
                a.targets.iter().for_each(|t| target_names(t, &mut names));
                if names.is_empty() {
                    body.other.insert(text(stmt));
                }
                for n in names {
                    body.names.entry(n).or_default().push(value.clone());
                }
            }
            Stmt::AnnAssign(a) => {
                let mut names = Vec::new();
                target_names(&a.target, &mut names);
                let shown = match &a.value {
                    Some(v) => format!(
                        "{} = {}",
                        squash(&module.text[a.annotation.range()]),
                        squash(&module.text[v.range()])
                    ),
                    None => squash(&module.text[a.annotation.range()]),
                };
                for n in names {
                    body.names.entry(n).or_default().push(shown.clone());
                }
            }
            Stmt::AugAssign(a) => {
                let mut names = Vec::new();
                target_names(&a.target, &mut names);
                for n in names {
                    body.names.entry(n).or_default().push(text(stmt));
                }
            }
            Stmt::If(i) => {
                collect(&i.body, module, body);
                for c in &i.elif_else_clauses {
                    collect(&c.body, module, body);
                }
            }
            Stmt::Try(t) => {
                collect(&t.body, module, body);
                collect(&t.orelse, module, body);
                collect(&t.finalbody, module, body);
                for h in &t.handlers {
                    let ruff_python_ast::ExceptHandler::ExceptHandler(h) = h;
                    collect(&h.body, module, body);
                }
            }
            Stmt::With(w) => collect(&w.body, module, body),
            // Docstrings and `pass` set nothing; functions and classes are
            // symbols of their own; imports only bring in names.
            Stmt::Pass(_)
            | Stmt::FunctionDef(_)
            | Stmt::ClassDef(_)
            | Stmt::Import(_)
            | Stmt::ImportFrom(_) => {}
            Stmt::Expr(e) if e.value.is_string_literal_expr() => {}
            _ => {
                body.other.insert(text(stmt));
            }
        }
    }
}

/// The statements a module or class symbol defines (not its functions).
fn body_of(snap: &PythonSnapshot, symbol: &str, kind: NodeKind) -> Option<Body> {
    let mut body = Body::default();
    match kind {
        NodeKind::Module => {
            let module = snap.modules.get(symbol)?;
            collect(&module.ast.body, module, &mut body);
            Some(body)
        }
        NodeKind::Class => {
            let (class, module) = snap.class(symbol)?;
            let mut header = String::new();
            for d in &class.decorator_list {
                header.push_str(&format!("@{} ", squash(&module.text[d.expression.range()])));
            }
            header.push_str(&format!("class {}", class.name.id));
            if let Some(args) = &class.arguments {
                header.push_str(&squash(&module.text[args.range()]));
            }
            body.other.insert(header);
            let own: Vec<Stmt> = class
                .body
                .iter()
                .filter(|s| !matches!(s, Stmt::FunctionDef(_) | Stmt::ClassDef(_)))
                .cloned()
                .collect();
            collect(&own, module, &mut body);
            Some(body)
        }
        _ => None,
    }
}

/// Dotted name chains a function body reads (`a`, `a.b.c`).
struct Chains(Vec<Vec<String>>);

impl Visitor<'_> for Chains {
    fn visit_expr(&mut self, expr: &Expr) {
        let mut parts = Vec::new();
        let mut cur = expr;
        loop {
            match cur {
                Expr::Attribute(a) => {
                    parts.push(a.attr.id.to_string());
                    cur = &a.value;
                }
                Expr::Name(n) => {
                    parts.push(n.id.to_string());
                    parts.reverse();
                    self.0.push(parts);
                    return;
                }
                _ => break,
            }
        }
        walk_expr(self, expr);
    }
}

/// The dotted name chains each function reads, indexed by every name in
/// them, built once per snapshot when a changed name needs its readers.
struct ReadIndex {
    /// Function symbol, its module, and the chains it reads.
    functions: Vec<(String, String, Vec<Vec<String>>)>,
    /// Name -> indexes into `functions`.
    by_name: HashMap<String, Vec<usize>>,
}

impl ReadIndex {
    fn new(snap: &PythonSnapshot) -> Self {
        let mut functions = Vec::new();
        let mut by_name: HashMap<String, Vec<usize>> = HashMap::default();
        for (symbol, callable) in &snap.callables {
            if callable.kind != NodeKind::Function {
                continue;
            }
            let Some((def, _, _)) = snap.function(symbol) else {
                continue;
            };
            let module = super::eval::SimEnv::module_of(snap, symbol)
                .unwrap_or_default()
                .to_owned();
            let mut chains = Chains(Vec::new());
            chains.visit_body(&def.body);
            chains.0.sort();
            chains.0.dedup();
            let i = functions.len();
            let names: BTreeSet<&String> = chains.0.iter().flatten().collect();
            for n in names {
                by_name.entry(n.clone()).or_default().push(i);
            }
            functions.push((symbol.clone(), module, chains.0));
        }
        ReadIndex { functions, by_name }
    }

    /// Functions that read `full` (`pkg.config.TIMEOUT`, or an attribute
    /// of the class `pkg.models.User`), and how many there are.
    fn readers(
        &self,
        snap: &PythonSnapshot,
        full: &str,
        attr_of_self: Option<(&str, &str)>,
    ) -> (Vec<String>, usize) {
        let Some((owner, name)) = full.rsplit_once('.') else {
            return (Vec::new(), 0);
        };
        let mut found = BTreeSet::new();
        for &i in self
            .by_name
            .get(name)
            .map(Vec::as_slice)
            .unwrap_or_default()
        {
            let (symbol, module, chains) = &self.functions[i];
            let reads = chains.iter().any(|parts| {
                // A method reading the changed attribute of its own class.
                if let Some((class, attr)) = attr_of_self
                    && symbol.starts_with(&format!("{class}."))
                    && parts.len() >= 2
                    && matches!(parts[0].as_str(), "self" | "cls")
                    && parts[1] == attr
                {
                    return true;
                }
                let refs: Vec<&str> = parts.iter().map(String::as_str).collect();
                let resolved = snap.enums.resolve(module, &refs).or_else(|| {
                    // A name of the function's own module.
                    (module == owner).then(|| format!("{module}.{}", parts.join(".")))
                });
                resolved.is_some_and(|r| r == full || r.starts_with(&format!("{full}.")))
            });
            if reads {
                found.insert(symbol.clone());
            }
        }
        let total = found.len();
        (found.into_iter().take(MAX_READERS).collect(), total)
    }
}

fn listed(readers: &(Vec<String>, usize), side: &str) -> String {
    let (names, total) = readers;
    if *total == 0 {
        return format!("no function reads it{side}");
    }
    let more = if *total > names.len() {
        format!(" and {} more", total - names.len())
    } else {
        String::new()
    };
    format!("read by {}{more}{side}", names.join(", "))
}

/// Notes on changed module and class bodies of one comparison.
pub struct Levels<'a> {
    before: &'a PythonSnapshot,
    after: &'a PythonSnapshot,
    index: [OnceCell<ReadIndex>; 2],
}

impl<'a> Levels<'a> {
    pub fn new(before: &'a PythonSnapshot, after: &'a PythonSnapshot) -> Self {
        Levels {
            before,
            after,
            index: [OnceCell::new(), OnceCell::new()],
        }
    }

    fn readers(
        &self,
        after: bool,
        full: &str,
        class: Option<(&str, &str)>,
    ) -> (Vec<String>, usize) {
        let snap = if after { self.after } else { self.before };
        self.index[usize::from(after)]
            .get_or_init(|| ReadIndex::new(snap))
            .readers(snap, full, class)
    }

    /// The functions that read a name a changed module or class body sets
    /// (the new version's readers; the old one's for a removed name):
    /// Explore runs them with the changed value, as it runs the callers of
    /// a changed function.
    pub fn changed_readers(&self, symbol: &str, kind: NodeKind) -> Vec<String> {
        let (old, new) = (
            body_of(self.before, symbol, kind).unwrap_or_default(),
            body_of(self.after, symbol, kind).unwrap_or_default(),
        );
        let names: BTreeSet<&String> = old.names.keys().chain(new.names.keys()).collect();
        let mut out = BTreeSet::new();
        for name in names
            .into_iter()
            .filter(|n| old.names.get(*n) != new.names.get(*n))
            .take(MAX_NAMES)
        {
            let full = format!("{symbol}.{name}");
            let class = (kind == NodeKind::Class).then_some((symbol, name.as_str()));
            let after = new.names.contains_key(name);
            out.extend(self.readers(after, &full, class).0);
        }
        out.into_iter().collect()
    }

    /// What a changed module or class body sets: each changed name with
    /// its old and new value and the functions that read it, then the
    /// other statements that were added or removed.
    pub fn notes(&self, symbol: &str, kind: NodeKind) -> Vec<String> {
        let (old, new) = (
            body_of(self.before, symbol, kind),
            body_of(self.after, symbol, kind),
        );
        let what = if kind == NodeKind::Class {
            "class"
        } else {
            "module"
        };
        let mut notes = Vec::new();
        // A class or module of one version only: say so instead of listing
        // its header as an added or removed statement.
        let alone = match (&old, &new) {
            (None, Some(_)) => Some(format!("new {what}")),
            (Some(_), None) => Some(format!("{what} removed")),
            _ => None,
        };
        let header = |b: &Option<Body>| {
            b.as_ref()
                .and_then(|b| {
                    b.other
                        .iter()
                        .find(|s| s.starts_with("class ") || s.starts_with('@'))
                })
                .cloned()
        };
        if let Some(line) = alone {
            notes.push(match header(&new).or_else(|| header(&old)) {
                Some(h) if kind == NodeKind::Class => format!("{line}: {}", short(&h)),
                _ => line,
            });
        }
        let one_side = notes.len();
        let (mut old, mut new) = (old.unwrap_or_default(), new.unwrap_or_default());
        if one_side > 0 && kind == NodeKind::Class {
            old.other.clear();
            new.other.clear();
        }
        let names: BTreeSet<&String> = old.names.keys().chain(new.names.keys()).collect();
        let mut changed = 0usize;
        for name in names {
            let (b, a) = (old.names.get(name), new.names.get(name));
            if b == a {
                continue;
            }
            changed += 1;
            if changed > MAX_NAMES {
                continue;
            }
            let full = format!("{symbol}.{name}");
            let shown = |v: Option<&Vec<String>>| v.map(|v| v.join(" / "));
            let class = (kind == NodeKind::Class).then_some((symbol, name.as_str()));
            let what = match (shown(b), shown(a)) {
                (Some(b), Some(a)) => {
                    let (b, a) = pair(&b, &a);
                    format!(
                        "{b} → {a}; {}",
                        listed(&self.readers(true, &full, class), "")
                    )
                }
                (None, Some(a)) => {
                    format!(
                        "added ({}); {}",
                        short(&a),
                        listed(&self.readers(true, &full, class), "")
                    )
                }
                (Some(b), None) => format!(
                    "removed (was {}); {}",
                    short(&b),
                    listed(&self.readers(false, &full, class), " in the old version")
                ),
                (None, None) => continue,
            };
            notes.push(format!("`{name}`: {what}"));
        }
        if changed > MAX_NAMES {
            notes.push(format!("{} more changed name(s)", changed - MAX_NAMES));
        }
        for s in new.other.difference(&old.other).take(MAX_NAMES) {
            notes.push(format!("added: {}", short(s)));
        }
        for s in old.other.difference(&new.other).take(MAX_NAMES) {
            notes.push(format!("removed: {}", short(s)));
        }
        notes
    }
}

/// Checks a test makes, at most this many listed per kind.
const MAX_CHECKS: usize = 6;

/// One check of a test: an `assert`, an `assert*` call or an expected
/// exception. Checks with the same key are the same check with another
/// expected value (`assert f(2) == 4` and `assert f(2) == 5`).
#[derive(Clone, PartialEq)]
struct Check {
    key: String,
    text: String,
}

/// What a test function checks, how it is marked, and what it calls.
#[derive(Default)]
struct TestBody {
    checks: Vec<Check>,
    /// `skip` and `xfail` decorators.
    markers: Vec<String>,
    /// `parametrize` decorators.
    params: Vec<String>,
    /// Name chains of the calls it makes.
    calls: Vec<Vec<String>>,
}

struct TestVisitor<'a> {
    module: &'a ParsedModule,
    body: TestBody,
}

fn is_check_call(func: &str) -> bool {
    let last = func.rsplit('.').next().unwrap_or(func);
    last.starts_with("assert")
        || last.starts_with("fail")
        || matches!(last, "raises" | "warns" | "deprecated_call" | "approx")
}

impl Visitor<'_> for TestVisitor<'_> {
    fn visit_stmt(&mut self, stmt: &Stmt) {
        if let Stmt::Assert(a) = stmt {
            let text = squash(&self.module.text[stmt.range()]);
            let key = match &*a.test {
                Expr::Compare(c) if c.ops.len() == 1 => {
                    format!(
                        "assert {}",
                        squash(&self.module.text[c.operands[0].range()])
                    )
                }
                _ => text.clone(),
            };
            self.body.checks.push(Check { key, text });
        }
        ruff_python_ast::visitor::walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &Expr) {
        if let Expr::Call(call) = expr {
            let func = squash(&self.module.text[call.func.range()]);
            if is_check_call(&func) {
                let text = squash(&self.module.text[expr.range()]);
                let args = &call.arguments.args;
                // `assertEqual(actual, expected)`: the same check of
                // `actual`; `raises(Error)`: the same expected error.
                let key = match args.first() {
                    Some(first) if args.len() >= 2 || func.ends_with("raises") => {
                        format!("{func}({}", squash(&self.module.text[first.range()]))
                    }
                    _ => text.clone(),
                };
                self.body.checks.push(Check { key, text });
            }
            let mut chains = Chains(Vec::new());
            chains.visit_expr(&call.func);
            if let Some(first) = chains.0.into_iter().next() {
                self.body.calls.push(first);
            }
        }
        walk_expr(self, expr);
    }
}

fn test_body(snap: &PythonSnapshot, symbol: &str) -> Option<TestBody> {
    let (def, _, module) = snap.function(symbol)?;
    let mut visitor = TestVisitor {
        module,
        body: TestBody::default(),
    };
    for d in &def.decorator_list {
        let text = squash(&module.text[d.expression.range()]);
        if text.contains("skip") || text.contains("xfail") {
            visitor.body.markers.push(format!("@{text}"));
        } else if text.contains("parametrize") {
            visitor.body.params.push(format!("@{text}"));
        }
    }
    visitor.visit_body(&def.body);
    Some(visitor.body)
}

/// Analyzed functions and classes outside tests that a test calls.
fn tested(snap: &PythonSnapshot, symbol: &str, body: &TestBody) -> Vec<String> {
    let module = super::eval::SimEnv::module_of(snap, symbol).unwrap_or_default();
    let mut out = BTreeSet::new();
    for parts in &body.calls {
        let refs: Vec<&str> = parts.iter().map(String::as_str).collect();
        let Some(full) = snap.enums.resolve(module, &refs) else {
            continue;
        };
        if snap
            .callables
            .get(&full)
            .is_some_and(|c| matches!(c.kind, NodeKind::Function | NodeKind::Class))
            && !crate::simulation::explore::is_test_or_example(&full)
        {
            out.insert(full);
        }
    }
    out.into_iter().collect()
}

fn some(items: &[String], more: usize) -> String {
    let shown = items
        .iter()
        .take(more)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    if items.len() > more {
        format!("{shown} and {} more", items.len() - more)
    } else {
        shown
    }
}

impl Levels<'_> {
    /// What a changed test checks now: checks removed, added or given
    /// another expected value, skip and xfail markers, parameters, and the
    /// analyzed functions it calls (those changed in this diff marked).
    pub fn test_notes(&self, symbol: &str, changed: &dyn Fn(&str) -> bool) -> Vec<String> {
        let old = test_body(self.before, symbol);
        let new = test_body(self.after, symbol);
        let calls = |snap, body: &TestBody| {
            tested(snap, symbol, body)
                .into_iter()
                .map(|s| {
                    if changed(&s) {
                        format!("{s} (changed)")
                    } else {
                        s
                    }
                })
                .collect::<Vec<_>>()
        };
        let calling = |list: Vec<String>, verb: &str| {
            if list.is_empty() {
                String::new()
            } else {
                format!("; {verb} {}", some(&list, MAX_READERS))
            }
        };
        let mut notes = Vec::new();
        // A fixture, fake or helper in the tests: no checks to compare,
        // only the analyzed code it uses.
        let name = symbol.rsplit('.').next().unwrap_or(symbol);
        let checks = |b: &Option<TestBody>| b.as_ref().is_some_and(|b| !b.checks.is_empty());
        if !name.starts_with("test") && !checks(&old) && !checks(&new) {
            let (snap, body) = match (&new, &old) {
                (Some(b), _) => (self.after, b),
                (None, Some(b)) => (self.before, b),
                (None, None) => return notes,
            };
            let list = calls(snap, body);
            if !list.is_empty() {
                notes.push(format!(
                    "helper in the tests (no checks); calls {}",
                    some(&list, MAX_READERS)
                ));
            }
            return notes;
        }
        match (old, new) {
            (None, Some(new)) => {
                notes.push(format!(
                    "new test with {} check(s){}",
                    new.checks.len(),
                    calling(calls(self.after, &new), "calls")
                ));
                for c in new.checks.iter().take(MAX_CHECKS) {
                    notes.push(format!("checks: {}", short(&c.text)));
                }
            }
            (Some(old), None) => notes.push(format!(
                "test removed: it had {} check(s){}",
                old.checks.len(),
                calling(calls(self.before, &old), "and called")
            )),
            (Some(old), Some(new)) => {
                notes.push(format!(
                    "test changed: {} check(s) → {}{}",
                    old.checks.len(),
                    new.checks.len(),
                    calling(calls(self.after, &new), "calls")
                ));
                let mut added: Vec<&Check> = new
                    .checks
                    .iter()
                    .filter(|c| !old.checks.contains(c))
                    .collect();
                let removed: Vec<&Check> = old
                    .checks
                    .iter()
                    .filter(|c| !new.checks.contains(c))
                    .collect();
                let mut lines = Vec::new();
                let mut gone = Vec::new();
                for r in removed {
                    match added.iter().position(|a| a.key == r.key) {
                        Some(i) => {
                            let a = added.remove(i);
                            let (r, a) = pair(&r.text, &a.text);
                            lines.push(format!("expected value changed: {r} → {a}"));
                        }
                        None => gone.push(r),
                    }
                }
                lines.extend(
                    gone.iter()
                        .map(|r| format!("check removed: {}", short(&r.text))),
                );
                lines.extend(
                    added
                        .iter()
                        .map(|a| format!("check added: {}", short(&a.text))),
                );
                let total = lines.len();
                notes.extend(lines.into_iter().take(MAX_CHECKS));
                if total > MAX_CHECKS {
                    notes.push(format!("{} more changed check(s)", total - MAX_CHECKS));
                }
                for m in new.markers.iter().filter(|m| !old.markers.contains(m)) {
                    notes.push(format!("now skipped or expected to fail: {m}"));
                }
                for m in old.markers.iter().filter(|m| !new.markers.contains(m)) {
                    notes.push(format!("no longer skipped or expected to fail: {m}"));
                }
                if old.params != new.params {
                    let (b, a) = pair(&old.params.join(" "), &new.params.join(" "));
                    notes.push(format!("parameters changed: {b} → {a}"));
                }
                if total == 0 && old.markers == new.markers && old.params == new.params {
                    notes.push(
                        "the checks are the same: the change is in the setup or the inputs".into(),
                    );
                }
            }
            (None, None) => {}
        }
        notes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_values_show_their_first_difference() {
        let old = format!("[{}1]", "0, ".repeat(100));
        let new = format!("[{}2]", "0, ".repeat(100));
        let (b, a) = pair(&old, &new);
        assert!(b.starts_with('…') && b.ends_with(", 1]"), "{b}");
        assert!(a.starts_with('…') && a.ends_with(", 2]"), "{a}");
        assert!(b.chars().count() <= MAX_VALUE + 2, "{b}");
        assert_eq!(pair("3", "5"), ("3".into(), "5".into()));
        let long = "x".repeat(300);
        assert_eq!(pair(&long, "y").0.chars().count(), MAX_VALUE + 1);
    }
}
