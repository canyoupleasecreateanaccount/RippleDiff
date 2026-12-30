//! What changes Explore cannot run do: for a module or class body, the
//! names whose assignment changed, their old and new values and the
//! functions that read them; for a test, the checks it removed, added or
//! gave another expected value, and the analyzed functions it calls.

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};

use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{Expr, Stmt};
use ruff_text_size::Ranged;

use super::enums::{RecordKind, names_bound_in};
use super::readers::{Readers, chain, constructor_texts, target_chains};
use super::{ParsedModule, PythonSnapshot};
use crate::model::{ChangedSymbol, Impact, NodeKind};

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
    /// Statements that change what a name already holds, or an attribute of
    /// it (`LIMITS["a"] = 1`, `LIMITS.update(...)`, `m.Client.retries = 5`),
    /// by the name chain they change.
    changes: BTreeMap<String, Vec<String>>,
    /// The conditions of the statements around those, and whole loops, by
    /// the name chain they give or change a value of.
    under: BTreeMap<String, Vec<String>>,
    /// Every name bound here, in the blocks of statements too.
    bound: BTreeSet<String>,
    /// The statement of a class without its body.
    header: String,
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

/// The names a statement with blocks gives a value or whose value it
/// changes, as chains.
#[derive(Default)]
struct Given(BTreeSet<String>);

impl Given {
    fn add(&mut self, target: &Expr) {
        let mut chains = Vec::new();
        target_chains(target, &mut chains);
        self.0.extend(chains.iter().map(|c| c.join(".")));
    }
}

impl<'a> Visitor<'a> for Given {
    fn visit_stmt(&mut self, s: &'a Stmt) {
        match s {
            Stmt::FunctionDef(d) => {
                self.0.insert(d.name.id.to_string());
            }
            Stmt::ClassDef(c) => {
                self.0.insert(c.name.id.to_string());
            }
            Stmt::Assign(a) => a.targets.iter().for_each(|t| self.add(t)),
            Stmt::AnnAssign(a) if a.value.is_some() => self.add(&a.target),
            Stmt::AugAssign(a) => self.add(&a.target),
            Stmt::Delete(d) => d.targets.iter().for_each(|t| self.add(t)),
            Stmt::For(f) => {
                self.add(&f.target);
                walk_stmt(self, s);
            }
            Stmt::Expr(e) => {
                if let Expr::Call(c) = e.value.as_ref()
                    && let Expr::Attribute(f) = c.func.as_ref()
                {
                    self.add(&f.value);
                }
            }
            _ => walk_stmt(self, s),
        }
    }

    fn visit_expr(&mut self, _: &'a Expr) {}
}

/// What the names a statement with blocks sets depend on besides their own
/// statements: its conditions, or all of a loop.
fn conditions(stmt: &Stmt, module: &ParsedModule, body: &mut Body) {
    let text = |e: &Expr| squash(&module.text[e.range()]);
    let on = match stmt {
        Stmt::If(i) => {
            let more = i.elif_else_clauses.iter().filter_map(|c| c.test.as_ref());
            let tests: Vec<String> = std::iter::once(&*i.test).chain(more).map(text).collect();
            tests.join(" / ")
        }
        Stmt::For(_) | Stmt::While(_) | Stmt::Match(_) | Stmt::Delete(_) => {
            squash(&module.text[stmt.range()])
        }
        _ => return,
    };
    let mut given = Given::default();
    given.visit_stmt(stmt);
    for name in given.0 {
        body.under.entry(name).or_default().push(on.clone());
    }
}

fn collect(stmts: &[Stmt], module: &ParsedModule, body: &mut Body) {
    let text = |s: &Stmt| squash(&module.text[s.range()]);
    for stmt in stmts {
        conditions(stmt, module, body);
        body.bound.extend(names_bound_in(stmt));
        let mut changed = Vec::new();
        match stmt {
            Stmt::Assign(a) => a
                .targets
                .iter()
                .filter(|t| !t.is_name_expr())
                .for_each(|t| target_chains(t, &mut changed)),
            Stmt::AugAssign(a) if !a.target.is_name_expr() => {
                target_chains(&a.target, &mut changed)
            }
            Stmt::Expr(e) => {
                if let Expr::Call(c) = e.value.as_ref()
                    && let Expr::Attribute(f) = c.func.as_ref()
                {
                    target_chains(&f.value, &mut changed);
                }
            }
            _ => {}
        }
        for c in changed {
            body.changes
                .entry(c.join("."))
                .or_default()
                .push(text(stmt));
        }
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
            body.header = header.clone();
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
    index: [OnceCell<Readers<'a>>; 2],
}

/// The functions a changed symbol reaches through values made at import,
/// by the number of steps.
#[derive(Default)]
pub struct Reached {
    /// They read a value the change sets, directly or through others.
    pub readers: BTreeMap<String, u32>,
    /// They read a value made by a call that runs the changed function.
    pub of_calls: BTreeMap<String, u32>,
}

/// Adds what `from` reaches, with the fewest steps.
fn merge(into: &mut BTreeMap<String, u32>, from: BTreeMap<String, u32>) {
    for (f, step) in from {
        into.entry(f)
            .and_modify(|s| *s = step.min(*s))
            .or_insert(step);
    }
}

/// The class whose objects a constructor makes.
fn constructed(f: &str) -> Option<String> {
    let (class, name) = f.rsplit_once('.')?;
    matches!(name, "__init__" | "__new__" | "__post_init__").then(|| class.to_owned())
}

impl<'a> Levels<'a> {
    pub fn new(before: &'a PythonSnapshot, after: &'a PythonSnapshot) -> Self {
        Levels {
            before,
            after,
            index: [OnceCell::new(), OnceCell::new()],
        }
    }

    fn index(&self, after: bool) -> &Readers<'a> {
        let snap = if after { self.after } else { self.before };
        self.index[usize::from(after)].get_or_init(|| Readers::new(snap))
    }

    /// The functions that read the full name `name`, and how many there are.
    fn readers(&self, after: bool, name: &str) -> (Vec<String>, usize) {
        let found = self.index(after).direct(name);
        let total = found.len();
        (found.into_iter().take(MAX_READERS).collect(), total)
    }

    /// The functions a change of `c` reaches through values made at import:
    /// Explore runs them, as it runs the callers of a changed function.
    pub fn reached(&self, c: &ChangedSymbol, impact: &Impact) -> Reached {
        let symbol = c.symbol.as_str();
        let mut out = Reached::default();
        let entries = self.changed_entries(symbol, c.kind);
        for after in [false, true] {
            merge(
                &mut out.readers,
                self.index(after)
                    .reached(&entries[usize::from(after)], true),
            );
        }
        if c.kind != NodeKind::Function {
            let names = self.changed_values(symbol, c.kind);
            for after in [false, true] {
                merge(
                    &mut out.readers,
                    self.index(after).reached(&names[usize::from(after)], true),
                );
            }
            return out;
        }
        // What the definition says is read as an attribute of the function.
        let said = ["__doc__", "__annotations__"].map(|a| format!("{symbol}.{a}"));
        for after in [false, true] {
            merge(&mut out.readers, self.index(after).reached(&said, true));
        }
        // The attributes the constructor sets in another way.
        if let Some(class) = constructed(symbol) {
            let texts = [self.before, self.after].map(|s| constructor_texts(s, symbol));
            let names: Vec<String> = texts[0]
                .keys()
                .chain(texts[1].keys())
                .filter(|n| texts[0].get(*n) != texts[1].get(*n))
                .map(|n| format!("{class}.{n}"))
                .collect();
            for after in [false, true] {
                merge(&mut out.readers, self.index(after).reached(&names, true));
            }
        }
        // What the import gets from a call of it, or of what calls it.
        out.of_calls = self.made_by_calls(
            std::iter::once(symbol).chain(impact.callers.iter().map(|c| c.symbol.as_str())),
        );
        out
    }

    /// The functions that read what the import gets from calls of
    /// `functions`, by the number of steps.
    pub fn made_by_calls<'f>(
        &self,
        functions: impl Iterator<Item = &'f str>,
    ) -> BTreeMap<String, u32> {
        let calls: Vec<String> = functions
            .flat_map(|f| {
                // The readers know who makes an object with a generated
                // constructor, which the call graph does not.
                let class = constructed(f).filter(|_| !f.ends_with(".__post_init__"));
                [Some(f.to_owned()), class]
                    .into_iter()
                    .flatten()
                    .map(|n| format!("{n}()"))
            })
            .collect();
        let mut out = BTreeMap::new();
        for after in [false, true] {
            merge(&mut out, self.index(after).reached(&calls, false));
        }
        out
    }

    /// The names whose value changes because the import runs a statement of
    /// `symbol` in one version only, or another one in its place: the
    /// registry of a decorator of an added function or class, of the
    /// `__init_subclass__` or the metaclass of its base, or of a call
    /// (`register("csv", read_csv)`).
    fn changed_entries(&self, symbol: &str, kind: NodeKind) -> [Vec<String>; 2] {
        let snaps = [self.before, self.after];
        let place = |r: ruff_text_size::TextRange| [r.start().to_u32(), r.end().to_u32()];
        // The statements of each version, with their texts, and whether
        // those inside them count.
        let mut at: [Vec<([u32; 2], String, bool)>; 2] = Default::default();
        for (side, snap) in snaps.iter().enumerate() {
            match kind {
                NodeKind::Function => {
                    if let Some((def, _, module)) = snap.function(symbol)
                        && !def.decorator_list.is_empty()
                    {
                        let on = def.decorator_list.iter();
                        let on = on.map(|d| squash(&module.text[d.range()])).collect();
                        at[side].push((place(def.range()), on, true));
                    }
                }
                NodeKind::Class => {
                    let body = body_of(snap, symbol, kind);
                    if let Some((class, _)) = snap.class(symbol)
                        && let Some(body) = body
                    {
                        let text = format!("{} {:?}", body.header, body.names);
                        at[side].push((place(class.range()), text, false));
                    }
                }
                _ => {
                    let Some(module) = snap.modules.get(symbol) else {
                        continue;
                    };
                    let run = super::effective_body(&module.ast.body);
                    let run = run
                        .into_iter()
                        .filter(|s| !matches!(s, Stmt::FunctionDef(_) | Stmt::ClassDef(_)));
                    at[side].extend(run.map(|s| {
                        let text = squash(&module.text[s.range()]);
                        (place(s.range()), text, true)
                    }));
                }
            }
        }
        let texts = [0, 1].map(|side| {
            let all = at[side].iter().map(|(_, text, _)| text.as_str());
            all.collect::<BTreeSet<&str>>()
        });
        [0, 1].map(|side| {
            let snap = snaps[side];
            let module = match kind {
                NodeKind::Module => symbol,
                _ => super::eval::SimEnv::module_of(snap, symbol).unwrap_or(symbol),
            };
            let changed = at[side]
                .iter()
                .filter(|(_, text, _)| !texts[1 - side].contains(text.as_str()));
            let names: BTreeSet<&String> = changed
                .flat_map(|(at, _, inside)| {
                    let alone = kind == NodeKind::Class && texts[1 - side].is_empty();
                    snap.enums.changed_by(module, *at, *inside || alone)
                })
                .collect();
            names.into_iter().cloned().collect()
        })
    }

    /// The names the changed module or class body `symbol` gives another
    /// value, as `Readers` knows them, in each version.
    fn changed_values(&self, symbol: &str, kind: NodeKind) -> [Vec<String>; 2] {
        let snaps = [self.before, self.after];
        let bodies = snaps.map(|s| body_of(s, symbol, kind));
        let in_both = bodies.iter().all(Option::is_some);
        let bodies = bodies.map(Option::unwrap_or_default);
        let [old, new] = &bodies;
        let mut names: BTreeSet<String> = old
            .names
            .keys()
            .chain(new.names.keys())
            .filter(|n| old.names.get(*n) != new.names.get(*n))
            .map(|n| format!("{symbol}.{n}"))
            .collect();
        // A method of a base class reads it as `self.name`.
        let bases: BTreeSet<&str> = snaps
            .iter()
            .filter(|_| in_both && kind == NodeKind::Class)
            .filter_map(|s| s.enums.line_of(symbol))
            .flat_map(|line| line.into_iter().skip(1))
            .collect();
        if kind == NodeKind::Class {
            let of_bases: Vec<String> = names
                .iter()
                .filter_map(|n| n.rsplit_once('.'))
                .flat_map(|(_, n)| bases.iter().map(move |b| format!("{b}.{n}")))
                .collect();
            names.extend(of_bases);
            // Where the class itself is used: its constructor takes the
            // fields, and an Enum its values.
            let made_of_body = snaps.iter().any(|s| {
                s.enums.classes.contains_key(symbol)
                    || s.enums.is_model(symbol)
                    || s.enums
                        .record_def(symbol)
                        .is_some_and(|r| r.kind != RecordKind::Plain)
            });
            if (made_of_body && !names.is_empty()) || old.header != new.header {
                names.insert(format!("{symbol}()"));
            }
        } else {
            let imported = [self.before, self.after].map(|s| s.enums.imported(symbol));
            for (name, target) in imported[0] {
                if imported[1].get(name).is_some_and(|t| t != target) {
                    names.insert(format!("{symbol}:{name}"));
                }
            }
        }
        [0, 1].map(|side| {
            let snap = snaps[side];
            let module = match kind {
                NodeKind::Class => super::eval::SimEnv::module_of(snap, symbol).unwrap_or(symbol),
                _ => symbol,
            };
            let mut names = names.clone();
            let all = [&old.changes, &old.under, &new.changes, &new.under];
            let all: BTreeSet<&String> = all.into_iter().flat_map(|m| m.keys()).collect();
            for chain in all {
                if old.changes.get(chain) == new.changes.get(chain)
                    && old.under.get(chain) == new.under.get(chain)
                {
                    continue;
                }
                // A name of the class body, not of the module.
                if kind == NodeKind::Class && bodies.iter().any(|b| b.bound.contains(chain)) {
                    names.insert(format!("{symbol}.{chain}"));
                    let of_bases = bases.iter().map(|b| format!("{b}.{chain}"));
                    names.extend(of_bases);
                    continue;
                }
                let parts: Vec<&str> = chain.split('.').collect();
                names.insert(
                    snap.enums
                        .resolve(module, &parts)
                        .unwrap_or_else(|| format!("{module}.{chain}")),
                );
            }
            names.into_iter().collect()
        })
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
            let what = match (shown(b), shown(a)) {
                (Some(b), Some(a)) => {
                    let (b, a) = pair(&b, &a);
                    format!("{b} → {a}; {}", listed(&self.readers(true, &full), ""))
                }
                (None, Some(a)) => {
                    format!(
                        "added ({}); {}",
                        short(&a),
                        listed(&self.readers(true, &full), "")
                    )
                }
                (Some(b), None) => format!(
                    "removed (was {}); {}",
                    short(&b),
                    listed(&self.readers(false, &full), " in the old version")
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
            if let (parts, None) = chain(&call.func) {
                let parts = parts.into_iter().map(str::to_owned);
                self.body.calls.push(parts.collect());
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
            && !crate::simulation::explore::in_tests([&snap.modules], &full)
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
