//! What a module-level name depends on: the top-level statements that bind
//! it, those that change it at import, and those that bind the names they
//! read, transitively, over all modules. A digest of their text tells two
//! versions of the value apart without running the code.

use crate::fast::{HashMap, HashSet};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{self as ast, Expr, Stmt};
use ruff_text_size::Ranged;

use crate::languages::python::ParsedModule;
use crate::languages::python::eval::global_names;

/// The most top-level statements one digest covers one by one. A name whose
/// binding reaches more code has a digest made of those of the statements it
/// reaches first (see [`Reach::digests`]).
const MAX_STATEMENTS: usize = 400;

/// What one top-level statement binds and reads. `values`: names bound
/// to a computed value (assignments, loop and `with` targets, `:=`, and
/// names its functions assign through `global`); `bound`: those and
/// the names of defs, classes and imports; `reads`: names and dotted
/// pairs (`mod.name`) read anywhere in it; `imports`: what the import
/// statements inside it (in a branch or a function) take.
#[derive(Default)]
struct Top {
    values: HashSet<String>,
    bound: HashSet<String>,
    reads: HashSet<String>,
    imports: HashSet<String>,
}
struct V<'t> {
    top: &'t mut Top,
    module: &'t str,
    package: bool,
    /// Inside the top-level statement.
    inside: bool,
    depth: u32,
    /// Inside a comprehension, whose targets are its own.
    comprehension: u32,
    /// Variables of the function that hold `globals()`; `None` when the
    /// module does not call it.
    namespaces: Option<HashSet<String>>,
}
/// Names a function body assigns, with the names it declares `global`.
#[derive(Default)]
struct Assigned {
    stores: HashSet<String>,
    globals: HashSet<String>,
}
impl<'a> Visitor<'a> for Assigned {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {}
            Stmt::Global(g) => self
                .globals
                .extend(g.names.iter().map(|n| n.id.to_string())),
            _ => walk_stmt(self, stmt),
        }
    }
    fn visit_expr(&mut self, expr: &'a Expr) {
        if let Expr::Name(n) = expr
            && n.ctx == ast::ExprContext::Store
        {
            self.stores.insert(n.id.to_string());
        }
        walk_expr(self, expr);
    }
}
impl<'a> Visitor<'a> for V<'_> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        if self.inside && matches!(stmt, Stmt::Import(_) | Stmt::ImportFrom(_)) {
            let taken = super::import_aliases(self.module, self.package, stmt);
            self.top.imports.extend(taken.into_iter().map(|(_, t)| t));
        }
        let outer = std::mem::replace(&mut self.inside, true);
        self.statement(stmt);
        self.inside = outer;
    }
    fn visit_expr(&mut self, expr: &'a Expr) {
        match expr {
            Expr::Name(n) if n.ctx == ast::ExprContext::Load => {
                self.top.reads.insert(n.id.to_string());
            }
            Expr::Name(n) if self.depth == 0 && self.comprehension == 0 => {
                self.top.values.insert(n.id.to_string());
                self.top.bound.insert(n.id.to_string());
            }
            Expr::Attribute(a) => {
                if let Expr::Name(n) = a.value.as_ref() {
                    self.top.reads.insert(format!("{}.{}", n.id, a.attr.id));
                }
            }
            // `globals()["name"] = value` in a function.
            Expr::Subscript(s)
                if self.depth > 0
                    && let Some(held) = &self.namespaces
                    && let Expr::StringLiteral(name) = &*s.slice
                    && match &*s.value {
                        Expr::Name(n) => held.contains(n.id.as_str()),
                        Expr::Call(c) => {
                            c.arguments.is_empty()
                                && matches!(&*c.func, Expr::Name(n) if n.id.as_str() == "globals")
                        }
                        _ => false,
                    } =>
            {
                let name = name.value.to_str().to_owned();
                if s.ctx.is_store() {
                    self.top.values.insert(name.clone());
                    self.top.bound.insert(name.clone());
                }
                self.top.reads.insert(name);
            }
            Expr::ListComp(_) | Expr::SetComp(_) | Expr::DictComp(_) | Expr::Generator(_) => {
                self.comprehension += 1;
                walk_expr(self, expr);
                self.comprehension -= 1;
                return;
            }
            _ => {}
        }
        walk_expr(self, expr);
    }
}
impl V<'_> {
    fn statement(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::FunctionDef(f) => {
                if self.depth == 0 {
                    self.top.bound.insert(f.name.id.to_string());
                }
                let mut a = Assigned::default();
                for s in &f.body {
                    a.visit_stmt(s);
                }
                for g in a.globals.intersection(&a.stores) {
                    self.top.values.insert(g.clone());
                    self.top.bound.insert(g.clone());
                }
                let held = self
                    .namespaces
                    .is_some()
                    .then(|| global_names::held(&f.body));
                let around = std::mem::replace(&mut self.namespaces, held);
                self.depth += 1;
                walk_stmt(self, stmt);
                self.depth -= 1;
                self.namespaces = around;
            }
            Stmt::ClassDef(c) => {
                if self.depth == 0 {
                    self.top.bound.insert(c.name.id.to_string());
                }
                self.depth += 1;
                walk_stmt(self, stmt);
                self.depth -= 1;
            }
            Stmt::Import(i) if self.depth == 0 => {
                for a in &i.names {
                    self.top.bound.insert(a.asname.as_ref().map_or_else(
                        || a.name.id.split('.').next().unwrap_or("").to_owned(),
                        |n| n.id.to_string(),
                    ));
                }
            }
            Stmt::ImportFrom(f) if self.depth == 0 => {
                for a in &f.names {
                    self.top
                        .bound
                        .insert(a.asname.as_ref().unwrap_or(&a.name).id.to_string());
                }
            }
            _ => walk_stmt(self, stmt),
        }
    }
}

/// The names a statement binds when it runs, in itself, in the blocks it
/// runs and through `global` in the functions in it.
pub fn bound_at_import(stmt: &Stmt) -> HashSet<String> {
    let mut top = Top::default();
    V {
        top: &mut top,
        module: "",
        package: false,
        inside: false,
        depth: 0,
        comprehension: 0,
        namespaces: None,
    }
    .statement(stmt);
    top.bound
}

/// A top-level statement: its module and its place there.
type At<'a> = (&'a str, usize);

pub(super) struct Reach<'a> {
    modules: &'a BTreeMap<String, ParsedModule>,
    aliases: HashMap<&'a str, &'a BTreeMap<String, String>>,
    analyzed: &'a BTreeSet<String>,
    tops: BTreeMap<&'a str, Vec<Top>>,
    /// The statements that bind a name, by module.
    binders: BTreeMap<&'a str, HashMap<String, Vec<usize>>>,
    /// The statements whose import changes a name, by full symbol.
    changers: HashMap<String, Vec<At<'a>>>,
    /// See [`Reach::digests`].
    digests: OnceLock<HashMap<&'a str, Vec<u64>>>,
}

/// FNV-1a.
struct Hash(u64);

impl Hash {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
    fn add(&mut self, bytes: impl IntoIterator<Item = u8>) {
        for b in bytes {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    fn text(&self) -> String {
        format!("{:08x}", self.0 as u32)
    }
}

impl<'a> Reach<'a> {
    pub fn new(
        modules: &'a BTreeMap<String, ParsedModule>,
        aliases: &'a BTreeMap<&String, BTreeMap<String, String>>,
        analyzed: &'a BTreeSet<String>,
    ) -> Self {
        let tops: BTreeMap<&str, Vec<Top>> = modules
            .iter()
            .map(|(name, m)| {
                let calls = m.text.contains("globals()");
                let all = m.ast.body.iter().map(|stmt| {
                    let mut top = Top::default();
                    V {
                        top: &mut top,
                        module: name,
                        package: super::is_package(m),
                        inside: false,
                        depth: 0,
                        comprehension: 0,
                        namespaces: calls.then(HashSet::default),
                    }
                    .visit_stmt(stmt);
                    top
                });
                (name.as_str(), all.collect())
            })
            .collect();
        let binders = tops
            .iter()
            .map(|(m, all)| {
                let mut by: HashMap<String, Vec<usize>> = HashMap::default();
                for (i, t) in all.iter().enumerate() {
                    for n in &t.bound {
                        by.entry(n.clone()).or_default().push(i);
                    }
                }
                (*m, by)
            })
            .collect();
        Self {
            modules,
            aliases: aliases.iter().map(|(k, a)| (k.as_str(), a)).collect(),
            analyzed,
            tops,
            binders,
            changers: HashMap::default(),
            digests: OnceLock::new(),
        }
    }

    /// The top-level statement of `module` that holds the text at `at`.
    fn statement(&self, module: &str, at: [u32; 2]) -> Option<At<'a>> {
        let (name, m) = self.modules.get_key_value(module)?;
        let i = m
            .ast
            .body
            .partition_point(|s| s.range().end().to_u32() < at[1]);
        let r = m.ast.body.get(i)?.range();
        (r.start().to_u32() <= at[0]).then_some((name.as_str(), i))
    }

    /// Notes that the import runs the statements at `places` (each in its
    /// module) and that they change `full`. Whether all were found.
    pub fn changed<'p>(
        &mut self,
        full: &str,
        places: impl IntoIterator<Item = &'p (String, [u32; 2])>,
    ) -> bool {
        let mut all = true;
        self.digests = OnceLock::new();
        for (module, at) in places {
            match self.statement(module, *at) {
                Some(s) => {
                    let by = self.changers.entry(full.to_owned()).or_default();
                    if !by.contains(&s) {
                        by.push(s);
                    }
                }
                None => all = false,
            }
        }
        all
    }

    /// Calls `add` with the owner and the name of each name of the analyzed
    /// code that statement `i` of `m` reads.
    fn read_by<'s>(&'s self, (m, i): At<'a>, mut add: impl FnMut(&'s str, &'s str)) {
        let aliases = self.aliases.get(m);
        for full in &self.tops[m][i].imports {
            if let Some((owner, n)) = full.rsplit_once('.')
                && self.analyzed.contains(owner)
            {
                add(owner, n);
            }
        }
        for r in &self.tops[m][i].reads {
            let (head, attr) = match r.split_once('.') {
                Some((h, a)) => (h, Some(a)),
                None => (r.as_str(), None),
            };
            if attr.is_none() {
                add(m, head);
            }
            let Some(full) = aliases.and_then(|a| a.get(head)) else {
                continue;
            };
            match attr {
                Some(a) if self.analyzed.contains(full) => add(full, a),
                Some(_) => {}
                None => {
                    if let Some((owner, n)) = full.rsplit_once('.')
                        && self.analyzed.contains(owner)
                    {
                        add(owner, n);
                    }
                }
            }
        }
    }

    /// Adds the module and the text of a statement to `hash`.
    fn hash_statement(&self, (m, i): At<'a>, hash: &mut Hash) {
        let module = &self.modules[m];
        let r = module.ast.body[i].range();
        hash.add(m.bytes());
        hash.add(module.text[usize::from(r.start())..usize::from(r.end())].bytes());
    }

    /// For each top-level statement a digest of it and of all it depends on:
    /// made for the whole code at once, from the statements up. Statements
    /// that depend on each other share one.
    fn digests(&self) -> &HashMap<&'a str, Vec<u64>> {
        self.digests.get_or_init(|| {
            // The statements by number, and after them the names they read.
            let mut statements: Vec<At<'a>> = Vec::new();
            let mut first: HashMap<&str, usize> = HashMap::default();
            for (m, all) in &self.tops {
                first.insert(m, statements.len());
                statements.extend((0..all.len()).map(|i| (*m, i)));
            }
            let mut names: HashMap<(&str, &str), usize> = HashMap::default();
            let mut next: Vec<Vec<usize>> = vec![Vec::new(); statements.len()];
            for at in 0..statements.len() {
                self.read_by(statements[at], |owner, n| {
                    let Some((owner, by)) = self.binders.get_key_value(owner) else {
                        return;
                    };
                    let Some((n, js)) = by.get_key_value(n) else {
                        return;
                    };
                    let node = *names.entry((owner, n.as_str())).or_insert_with(|| {
                        let of = |(m, i): &At| first[m] + i;
                        let changers = self.changers.get(&format!("{owner}.{n}"));
                        next.push(
                            js.iter()
                                .map(|&j| first[owner] + j)
                                .chain(changers.into_iter().flatten().map(of))
                                .collect(),
                        );
                        next.len() - 1
                    });
                    next[at].push(node);
                });
            }
            // Tarjan's algorithm gives the groups that depend on each other
            // after all the groups they depend on.
            const UNSEEN: usize = usize::MAX;
            let mut order = vec![UNSEEN; next.len()];
            let mut low = vec![0; next.len()];
            let mut open = vec![false; next.len()];
            let mut digest = vec![0u64; next.len()];
            let (mut count, mut stack, mut work) = (0, Vec::new(), Vec::new());
            for start in 0..next.len() {
                if order[start] != UNSEEN {
                    continue;
                }
                work.push((start, 0));
                while let Some((node, at)) = work.pop() {
                    if at == 0 {
                        order[node] = count;
                        low[node] = count;
                        count += 1;
                        stack.push(node);
                        open[node] = true;
                    } else {
                        // Back from the one before.
                        let done = next[node][at - 1];
                        if open[done] {
                            low[node] = low[node].min(low[done]);
                        }
                    }
                    let mut at = at;
                    let mut deeper = None;
                    while let Some(&to) = next[node].get(at) {
                        at += 1;
                        if order[to] == UNSEEN {
                            deeper = Some(to);
                            break;
                        }
                        if open[to] {
                            low[node] = low[node].min(order[to]);
                        }
                    }
                    if let Some(to) = deeper {
                        work.push((node, at));
                        work.push((to, 0));
                        continue;
                    }
                    if low[node] != order[node] {
                        continue;
                    }
                    let from = stack.iter().rposition(|&n| n == node).unwrap_or(0);
                    let group = stack.split_off(from);
                    let mut own: Vec<usize> = Vec::new();
                    let mut below: BTreeSet<u64> = BTreeSet::new();
                    for &n in &group {
                        open[n] = false;
                        if n < statements.len() {
                            own.push(n);
                        }
                    }
                    // Marked closed above; a group's own digest is not set.
                    let inside: HashSet<usize> = group.iter().copied().collect();
                    for &n in &group {
                        let to = next[n].iter().filter(|t| !inside.contains(t));
                        below.extend(to.map(|&t| digest[t]));
                    }
                    own.sort_unstable();
                    let mut hash = Hash::new();
                    for n in own {
                        self.hash_statement(statements[n], &mut hash);
                    }
                    for d in below {
                        hash.add(d.to_le_bytes());
                    }
                    for n in group {
                        digest[n] = hash.0;
                    }
                }
            }
            let mut out: HashMap<&'a str, Vec<u64>> = HashMap::default();
            for (n, (m, _)) in statements.iter().enumerate() {
                out.entry(m).or_default().push(digest[n]);
            }
            out
        })
    }

    /// The digest of what binds and changes the name `full` (of `module`)
    /// and of all that depends on; `None` when nothing binds it.
    pub fn digest(&self, full: &str, module: &str) -> Option<String> {
        let (module, by) = self.binders.get_key_value(module)?;
        let name = full.strip_prefix(*module)?.strip_prefix('.')?;
        // A class attribute: what makes the class.
        let first = name.split('.').next().unwrap_or(name);
        let mut work: Vec<At> = by.get(first)?.iter().map(|&i| (*module, i)).collect();
        work.extend(self.changers.get(full).into_iter().flatten());
        let begin = work.clone();
        let mut seen: BTreeSet<At> = BTreeSet::new();
        // The names whose statements are among them, by module: a script
        // binds and reads the same few names in most of its statements.
        let mut asked: HashSet<(&str, &str)> = HashSet::default();
        while let Some((m, i)) = work.pop() {
            if !seen.insert((m, i)) {
                continue;
            }
            if seen.len() > MAX_STATEMENTS {
                let digests = self.digests();
                let all: BTreeSet<u64> = begin.iter().map(|(m, i)| digests[m][*i]).collect();
                let mut hash = Hash::new();
                for d in all {
                    hash.add(d.to_le_bytes());
                }
                return Some(hash.text());
            }
            self.read_by((m, i), |owner, n| {
                if let Some((key, by)) = self.binders.get_key_value(owner)
                    && let Some(js) = by.get(n)
                    && asked.insert((*key, n))
                {
                    work.extend(js.iter().map(|&j| (*key, j)));
                    if !self.changers.is_empty() {
                        work.extend(
                            self.changers
                                .get(&format!("{owner}.{n}"))
                                .into_iter()
                                .flatten(),
                        );
                    }
                }
            });
        }
        let mut hash = Hash::new();
        for at in &seen {
            self.hash_statement(*at, &mut hash);
        }
        Some(hash.text())
    }

    /// See `EnumIndex::module_bound`: the digests of the names bound to a
    /// computed value that `known` does not cover.
    pub fn bound(&self, known: &dyn Fn(&str) -> bool) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        // The last parts of what modules import and read of modules
        // (`from pkg import __version__`, `pkg.__version__`).
        let tops = self.tops.values().flatten();
        let taken: HashSet<&str> = (self.aliases.values().flat_map(|a| a.values()))
            .chain(tops.flat_map(|t| t.imports.iter().chain(&t.reads)))
            .filter_map(|full| Some(full.rsplit_once('.')?.1))
            .filter(|n| n.starts_with('_'))
            .collect();
        for (module, all) in &self.tops {
            // Read in functions, by other module-level code or, for all this
            // module knows, by code that imports it with `*`.
            let read: HashSet<&str> = all
                .iter()
                .flat_map(|t| t.reads.iter().map(String::as_str))
                .collect();
            let candidates: BTreeSet<&str> = all
                .iter()
                .flat_map(|t| t.values.iter().map(String::as_str))
                .filter(|n| read.contains(n) || !n.starts_with('_') || taken.contains(n))
                .collect();
            for name in candidates {
                let full = format!("{module}.{name}");
                if !known(&full)
                    && let Some(digest) = self.digest(&full, module)
                {
                    out.insert(full, digest);
                }
            }
        }
        out
    }
}
