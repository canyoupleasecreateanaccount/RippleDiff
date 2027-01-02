//! Packages that stand below another directory than the source root.
//!
//! A repository keeps its code in `src/`, `lib/` or `backend/`, or holds
//! several packages (`core/src/app/core`, `web/src/app/web`), and the code
//! imports them as they are installed: `import app.core`. Analyzed from the
//! root of the repository their files would be `core.src.app.core`, no
//! import would lead to them, and the calls between them would be lost.
//! Where the imports of the repository say so, such a package gets the name
//! they use. The report keeps the paths of the files.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::rc::Rc;

use pycg_analysis::results::{AnalysisPart, SiteEdge};
use ruff_python_ast::visitor::{Visitor, walk_stmt};
use ruff_python_ast::{ModModule, Stmt};
use ruff_text_size::Ranged;

use super::Rewrite;
use super::stdlib_names::STDLIB_MODULES;
use crate::fast::{HashMap, HashSet};
use crate::simulation::explore::is_test_or_example;

/// An import that finds its module counts for a directory; this many times
/// more of them than of those that do not make it one of the code's.
const SUPPORT: usize = 4;

/// Of two directories that hold the same module, one with this many times
/// more imports is the one meant.
const FAR_MORE: usize = 10;

/// The packages of one snapshot that get another name than their path.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Moves {
    /// Directory or file (without `.py`) below the source root, and the
    /// name the code imports it by: `core/src/app` is `app`.
    moved: BTreeMap<String, String>,
    /// The same with dots: `core.src.app` is `app`.
    dotted: BTreeMap<String, String>,
    /// Files that stay: another `__init__.py` has their place.
    stays: BTreeSet<String>,
    /// Directories at the source root that have the name of a library the
    /// code imports (`numpy/` with scripts, `import numpy`), and the name
    /// their files are analyzed under instead.
    beside: BTreeMap<String, String>,
}

/// Collects the imports of one file that name modules by other names than
/// the analysis does.
struct Rewrites<'m> {
    moves: &'m Moves,
    inside: &'m str,
    staged: &'m str,
    out: Vec<Rewrite>,
}

/// The package a relative import with `level` dots starts at, for a file.
fn package(path: &str, level: usize) -> Option<String> {
    let mut parts: Vec<&str> = path.split('/').collect();
    // The file, then a directory for each further dot.
    if parts.len() < level {
        return None;
    }
    parts.truncate(parts.len() - level);
    Some(parts.join("."))
}

impl Rewrites<'_> {
    fn push(&mut self, node: &impl Ranged, module: String) {
        let at = node.start().to_u32();
        self.out.push(Rewrite { at, module });
    }
}

impl Visitor<'_> for Rewrites<'_> {
    fn visit_stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::Import(i) => {
                for a in i.names.iter().filter(|a| a.asname.is_some()) {
                    if let Cow::Owned(module) = self.moves.symbol(a.name.id.as_str()) {
                        self.push(a, module);
                    }
                }
            }
            Stmt::ImportFrom(f) => {
                let level = f.level as usize;
                let module = f.module.as_ref().map_or("", |m| m.id.as_str());
                let full = |path: &str| {
                    let base = match level {
                        0 => String::new(),
                        _ => package(path, level)?,
                    };
                    let dot = match base.is_empty() || module.is_empty() {
                        true => "",
                        false => ".",
                    };
                    Some(format!("{base}{dot}{module}"))
                };
                let Some(meant) = full(self.inside) else {
                    return;
                };
                let known = self.moves.symbol(&meant);
                if level == 0 && known == meant.as_str()
                    || level > 0 && full(self.staged).as_deref() == Some(&*known)
                {
                    // `from src import app`: the package itself.
                    let is_top = |n: &str| {
                        let own = self.moves.dotted.get(&format!("{meant}.{n}"));
                        own.is_some_and(|own| own == n)
                    };
                    if !meant.is_empty() && f.names.iter().all(|a| is_top(a.name.id.as_str())) {
                        self.push(f, String::new());
                    }
                } else {
                    let known = known.into_owned();
                    self.push(f, known);
                }
            }
            _ => walk_stmt(self, stmt),
        }
    }
}

/// Imports of modules of the analyzed code that are not followed: they may
/// mean files of several directories, or leave a package that got another
/// name by the path around it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Missed {
    /// The name imported, and the directories that hold it.
    pub name: String,
    pub dirs: Vec<String>,
    /// Imports from inside the package of what is around it.
    pub leaves: bool,
    /// Imports in both snapshots.
    pub count: usize,
    /// The file of the first such import, and the import.
    pub first: (String, String),
}

impl Missed {
    /// Whether a function or class is in the modules these imports mean.
    pub fn concerns(&self, symbol: &str) -> bool {
        let within = |module: &str| {
            symbol
                .strip_prefix(module)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
        };
        match self.leaves {
            true => within(&self.name),
            false => (self.dirs.iter()).any(|d| within(&joined(d, &self.name).replace('/', "."))),
        }
    }

    pub fn message(&self) -> String {
        let Missed { name, count, .. } = self;
        let mut dirs: Vec<&str> = self.dirs.iter().take(3).map(String::as_str).collect();
        if self.dirs.len() > 3 {
            dirs.push("...");
        }
        let dirs = dirs.join(", ");
        let (file, import) = &self.first;
        match self.leaves {
            true => format!(
                "{count} import(s) of `{name}` (in {dirs}) in the two versions take modules from around it, while the code imports it by that name alone; calls through them are not followed (first: `{import}` in {file})"
            ),
            false => format!(
                "{count} import(s) of `{name}` in the two versions may mean modules in {} directories ({dirs}); they are not followed (first: `{import}` in {file}). Give one of them with --source-root",
                self.dirs.len()
            ),
        }
    }
}

/// How the files of both snapshots are named.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Layout {
    pub before: Moves,
    pub after: Moves,
    pub missed: Vec<Missed>,
}

impl Moves {
    pub fn is_empty(&self) -> bool {
        self.moved.is_empty()
    }

    /// The path a file (relative to the source root) is analyzed at.
    pub fn staged<'p>(&self, inside: &'p str) -> Cow<'p, str> {
        if self.moved.is_empty() && self.beside.is_empty() || self.stays.contains(inside) {
            return Cow::Borrowed(inside);
        }
        let stem = inside.strip_suffix(".py").unwrap_or(inside);
        // The innermost: a package may hold others that are imported as such.
        let ends = stem.rmatch_indices('/').map(|(at, _)| at);
        for end in [stem.len()].into_iter().chain(ends) {
            if let Some(name) = self.moved.get(&stem[..end]) {
                return Cow::Owned(format!("{name}{}", &inside[end..]));
            }
        }
        if let Some((top, rest)) = inside.split_once('/')
            && let Some(name) = self.beside.get(top)
        {
            return Cow::Owned(format!("{name}/{rest}"));
        }
        Cow::Borrowed(inside)
    }

    /// A symbol written with the path of its file (`src.app.api.f`) as the
    /// analysis names it (`app.api.f`).
    pub fn symbol<'n>(&self, name: &'n str) -> Cow<'n, str> {
        if self.dotted.is_empty() {
            return Cow::Borrowed(name);
        }
        let ends = name.rmatch_indices('.').map(|(at, _)| at);
        for end in [name.len()].into_iter().chain(ends) {
            if let Some(short) = self.dotted.get(&name[..end]) {
                return Cow::Owned(format!("{short}{}", &name[end..]));
            }
        }
        Cow::Borrowed(name)
    }

    fn add(&mut self, place: &str, name: &str) {
        self.moved.insert(place.to_owned(), name.to_owned());
        self.dotted.insert(place.replace('/', "."), name.to_owned());
    }

    /// The imports of the file `inside` (its path below the source root)
    /// that name modules by other names than the analysis does.
    pub(super) fn rewrites(&self, inside: &str, ast: &ModModule) -> Vec<Rewrite> {
        if self.is_empty() {
            return Vec::new();
        }
        let mut found = Rewrites {
            moves: self,
            inside,
            staged: &self.staged(inside),
            out: Vec::new(),
        };
        found.visit_body(&ast.body);
        found.out
    }

    /// Calls of a module the code imports by its path too: they are the
    /// calls of the one module it is.
    pub(super) fn merge(&self, results: &mut AnalysisPart) {
        if self.is_empty() {
            return;
        }
        let site = |site: &str| {
            let (module, place) = site.split_once(':')?;
            match self.symbol(module) {
                Cow::Owned(module) => Some(format!("{module}:{place}")),
                Cow::Borrowed(_) => None,
            }
        };
        let mut at: HashMap<String, Vec<usize>> = HashMap::default();
        let mut copies = Vec::new();
        for edge in std::mem::take(&mut results.site_edges) {
            match site(&edge.site) {
                Some(own) => copies.push((own, edge)),
                None => {
                    at.entry(edge.site.clone())
                        .or_default()
                        .push(results.site_edges.len());
                    results.site_edges.push(edge);
                }
            }
        }
        for (own, edge) in copies {
            let of = at.entry(own.clone()).or_default();
            let same =
                (of.iter().copied()).find(|i| results.site_edges[*i].construct == edge.construct);
            match same {
                Some(i) => results.site_edges[i].callees.extend(edge.callees),
                None => {
                    of.push(results.site_edges.len());
                    let caller = self.symbol(&edge.caller).into_owned();
                    results.site_edges.push(SiteEdge {
                        site: own,
                        caller,
                        ..edge
                    });
                }
            }
        }
        for edge in &mut results.site_edges {
            let mut renamed = false;
            for callee in &mut edge.callees {
                if let Cow::Owned(own) = self.symbol(callee) {
                    *callee = own;
                    renamed = true;
                }
            }
            if renamed {
                edge.callees.sort();
                edge.callees.dedup();
            }
        }
        results.unresolved.retain(|u| site(&u.site).is_none());
    }

    /// The module of a file (relative to the repository) that got another
    /// name than its path; its imports are read as the analysis names them.
    pub fn read(&self, path: &str, source_root: &str, ast: &mut ModModule) -> Option<String> {
        if self.is_empty() && self.beside.is_empty() {
            return None;
        }
        let inside = path.strip_prefix(super::root_prefix(source_root).as_str())?;
        super::rewrite(ast, &self.rewrites(inside, ast));
        match self.staged(inside) {
            Cow::Owned(at) => Some(super::module_name(&at)),
            Cow::Borrowed(_) => None,
        }
    }

    /// The names given, each with the directories it stands in.
    pub fn names(&self) -> BTreeMap<&str, Vec<&str>> {
        let mut out: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for (dir, name) in &self.moved {
            let below = dir.rsplit_once('/').map_or("", |(d, _)| d);
            out.entry(name).or_default().push(below);
        }
        out
    }
}

/// An import statement: `from ..a.b import c, d`.
#[derive(Debug, PartialEq, Eq)]
struct Import {
    file: usize,
    /// The number of dots in front.
    level: usize,
    module: String,
    /// The names it takes from the module; none for `import a.b`.
    names: Vec<String>,
}

impl Import {
    fn text(&self) -> String {
        let dots = ".".repeat(self.level);
        let text = match self.names.is_empty() {
            true => format!("import {}", self.module),
            false => format!(
                "from {dots}{} import {}",
                self.module,
                self.names.join(", ")
            ),
        };
        text.chars().take(100).collect()
    }
}

/// One snapshot: its files relative to the source root.
struct Side<'a> {
    dir: &'a Path,
    prefix: &'a str,
    /// With the source root in front.
    paths: Vec<&'a str>,
    files: Vec<&'a str>,
    /// The files without `.py`.
    stems: HashSet<&'a str>,
    dirs: HashSet<&'a str>,
    /// Directories with an `__init__.py`.
    packages: HashSet<&'a str>,
    /// Names at the source root.
    tops: HashSet<&'a str>,
    imports: Vec<Import>,
    /// The files [`Side::text_of`] read.
    texts: RefCell<HashMap<String, Option<Rc<str>>>>,
}

/// A relative import.
struct Relative<'a> {
    /// The file it is in (from the repository's root), and its path below
    /// the source root without `.py`.
    file: &'a str,
    stem: &'a str,
    /// Its position in the snapshot's imports.
    import: usize,
    /// The paths of what it takes, or of its module.
    to: Vec<String>,
}

impl Relative<'_> {
    /// Whether it is in `place` (`src/app`) and takes what is around it.
    fn leaves(&self, place: &str) -> bool {
        let within = |p: &str| {
            p.strip_prefix(place)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        };
        within(self.stem) && !self.to.iter().all(|p| within(p))
    }
}

/// What an import finds in a directory.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Found {
    Yes,
    No,
    /// A directory without an `__init__.py`, of which nothing is taken.
    Unclear,
}

impl<'a> Side<'a> {
    fn new(dir: &'a Path, files: &'a [String], prefix: &'a str) -> Self {
        let mut s = Side {
            dir,
            prefix,
            paths: Vec::new(),
            files: Vec::new(),
            stems: HashSet::default(),
            dirs: HashSet::default(),
            packages: HashSet::default(),
            tops: HashSet::default(),
            imports: Vec::new(),
            texts: RefCell::default(),
        };
        for path in files {
            let Some(inside) = path.strip_prefix(prefix) else {
                continue;
            };
            let Some(stem) = inside.strip_suffix(".py") else {
                continue;
            };
            s.paths.push(path);
            s.files.push(inside);
            s.stems.insert(stem);
            s.tops.insert(stem.split('/').next().unwrap_or(stem));
            for (at, _) in stem.match_indices('/') {
                s.dirs.insert(&stem[..at]);
            }
            if let Some(package) = stem.strip_suffix("/__init__") {
                s.packages.insert(package);
            }
        }
        s
    }

    fn text(&self, file: usize) -> Option<String> {
        std::fs::read_to_string(self.dir.join(self.paths[file])).ok()
    }

    fn read_imports(&mut self) {
        for file in 0..self.files.len() {
            if let Some(text) = self.text(file) {
                imports(&text, |level, module, names| {
                    self.imports.push(Import {
                        file,
                        level,
                        module: module.to_owned(),
                        names,
                    });
                });
            }
        }
    }

    fn text_of(&self, path: &str) -> Option<Rc<str>> {
        if let Some(known) = self.texts.borrow().get(path) {
            return known.clone();
        }
        let read = std::fs::read_to_string(self.dir.join(format!("{}{path}", self.prefix)));
        let text: Option<Rc<str>> = read.ok().map(Rc::from);
        (self.texts.borrow_mut()).insert(path.to_owned(), text.clone());
        text
    }

    /// Whether the module or package at `path` gives one of `names`; a
    /// library of the same name gives others.
    fn gives(&self, path: &str, names: &[String]) -> bool {
        self.gives_through(path, names, &mut BTreeSet::new())
    }

    /// [`Side::gives`], through `from .part import *` too; `seen` holds the
    /// modules looked at.
    fn gives_through(&self, path: &str, names: &[String], seen: &mut BTreeSet<String>) -> bool {
        if !seen.insert(path.to_owned()) {
            return false;
        }
        let package = self.packages.contains(path);
        let file = match package {
            true => format!("{path}/__init__.py"),
            false => format!("{path}.py"),
        };
        let Some(text) = self.text_of(&file) else {
            return false;
        };
        let part = |c: char| c.is_alphanumeric() || c == '_';
        let mut at = 0;
        // `library.Client` does not bind `Client`.
        let bound = text.split(|c| !part(c)).any(|word| {
            let start = at;
            at += word.len();
            at += text[at..].chars().next().map_or(0, char::len_utf8);
            !text[..start].ends_with('.')
                && (names.iter().any(|n| n == word) || matches!(word, "__getattr__" | "globals"))
        });
        let around = path.rsplit_once('/').map_or("", |(dir, _)| dir);
        let here = if package { path } else { around };
        bound
            || text.lines().any(|line| {
                let Some((from, "import")) = line
                    .trim()
                    .strip_prefix("from ")
                    .and_then(|l| l.split('#').next()?.trim_end().strip_suffix('*'))
                    .and_then(|l| l.trim_end().rsplit_once(char::is_whitespace))
                else {
                    return false;
                };
                let from = from.trim();
                let name = from.trim_start_matches('.');
                let level = from.len() - name.len();
                let mut dir = here;
                for _ in 1..level {
                    dir = dir.rsplit_once('/').map_or("", |(dir, _)| dir);
                }
                let of = match level {
                    0 => name.replace('.', "/"),
                    _ => joined(dir, &name.replace('.', "/")),
                };
                let of = of.trim_end_matches('/');
                // What a library gives is not known.
                !(self.stems.contains(of) || self.packages.contains(of))
                    || self.gives_through(of, names, seen)
            })
    }

    /// Whether `name` is a module or package at the source root. A mere
    /// directory there (`app/setup.py`, `app/src/app`) leaves the name to
    /// packages of other directories.
    fn holds(&self, name: &str) -> bool {
        self.stems.contains(name) || self.packages.contains(name)
    }

    /// What `import` finds when `dir` is where its module starts.
    fn finds(&self, dir: &str, import: &Import) -> Found {
        let path = joined(dir, &import.module.replace('.', "/"));
        let has = |p: &str| self.stems.contains(p) || self.dirs.contains(p);
        if self.stems.contains(path.as_str()) || self.packages.contains(path.as_str()) {
            let some = import.names.is_empty()
                || import.names.iter().any(|n| has(&format!("{path}/{n}")))
                || self.gives(&path, &import.names);
            if some { Found::Yes } else { Found::No }
        } else if !self.dirs.contains(path.as_str()) {
            Found::No
        } else if import.names.is_empty() {
            Found::Unclear
        } else if import.names.iter().any(|n| has(&format!("{path}/{n}"))) {
            Found::Yes
        } else {
            Found::No
        }
    }

    /// Whether `import` names a module in a directory at the source root.
    fn leads_to(&self, import: &Import) -> bool {
        let path = import.module.replace('.', "/");
        let has = |p: &str| self.stems.contains(p) || self.dirs.contains(p);
        path.contains('/') && has(&path)
            || (import.names.iter()).any(|n| n == "*" || has(&format!("{path}/{n}")))
    }

    /// Whether the file `import` is in would see the modules of `dir`: it
    /// stands below it, the package is one, or it is told where to look.
    /// Modules of a directory in a package are imported through that
    /// package, but by scripts next to them.
    fn sees(&self, dir: &str, import: &Import) -> bool {
        let top = import.module.split('.').next().unwrap_or("");
        let file = self.files[import.file];
        let rest = file
            .strip_prefix(dir)
            .and_then(|rest| rest.strip_prefix('/'));
        // A script that has the name of the library it imports.
        if rest.and_then(|r| r.strip_suffix(".py")) == Some(top) {
            return false;
        }
        // `import regex` next to `import modules.regex`: a library.
        if rest.is_some() && self.names_by_path(import.file, &format!("/{dir}/{top}")) {
            return false;
        }
        let around: Vec<&str> = dir
            .match_indices('/')
            .map(|(at, _)| &dir[..at])
            .chain([dir])
            .filter(|d| self.packages.contains(d))
            .collect();
        if !around.is_empty() {
            let last = dir.rsplit('/').next().unwrap_or(dir);
            return rest.is_some_and(|r| !r.contains('/'))
                || self
                    .text(import.file)
                    .is_some_and(|text| text.contains("sys.path"))
                || around.iter().any(|d| {
                    self.text_of(&format!("{d}/__init__.py"))
                        .is_some_and(|text| text.contains("sys.path") && text.contains(last))
                });
        }
        rest.is_some()
            || import.module.len() > top.len()
            || self.packages.contains(format!("{dir}/{top}").as_str())
            || self
                .text(import.file)
                .is_some_and(|text| text.contains("sys.path"))
    }

    /// Whether the file `file` imports the module at `path` by more of its
    /// path than its name.
    fn names_by_path(&self, file: usize, path: &str) -> bool {
        let first = self.imports.partition_point(|i| i.file < file);
        let of_file = self.imports[first..].iter().take_while(|i| i.file == file);
        let longer = |module: &str, name: &str| {
            let module = module.replace('.', "/");
            let full = joined(&module, name);
            full.contains('/') && path.ends_with(&format!("/{}", full.trim_end_matches('/')))
        };
        of_file.filter(|i| i.level == 0).any(|i| {
            i.module.contains('.') && longer(&i.module, "")
                || (i.names.iter()).any(|n| longer(&i.module, n))
        })
    }

    fn relative(&self, at: usize, import: &Import) -> Option<Relative<'a>> {
        let file = self.files[import.file];
        Some(Relative {
            file: self.paths[import.file],
            stem: file.strip_suffix(".py").unwrap_or(file),
            import: at,
            to: self.paths_of(import)?,
        })
    }

    /// The paths of what a relative import takes, or of its module; `None`
    /// for another import and above the source root.
    fn paths_of(&self, import: &Import) -> Option<Vec<String>> {
        if import.level == 0 {
            return None;
        }
        let mut parts: Vec<&str> = self.files[import.file].split('/').collect();
        if parts.len() < import.level {
            return None;
        }
        parts.truncate(parts.len() - import.level);
        let mut base = parts.join("/");
        for part in import.module.split('.').filter(|p| !p.is_empty()) {
            if !base.is_empty() {
                base.push('/');
            }
            base.push_str(part);
        }
        if import.names.is_empty() {
            return Some(vec![base]);
        }
        let named = import.names.iter().map(|n| match base.is_empty() {
            true => n.clone(),
            false => format!("{base}/{n}"),
        });
        Some(
            named
                .map(
                    |p| match self.stems.contains(&*p) || self.dirs.contains(&*p) {
                        true => p,
                        false => base.clone(),
                    },
                )
                .collect(),
        )
    }

    /// The files of `place`, relative to it.
    fn files_of<'s>(&'s self, place: &'s str) -> impl Iterator<Item = &'s str> {
        self.files
            .iter()
            .filter_map(move |f| f.strip_prefix(place)?.strip_prefix('/'))
    }

    /// An `__init__.py` that only makes several directories one package.
    fn only_joins(&self, inside: &str) -> bool {
        let at = self.files.iter().position(|f| *f == inside);
        at.and_then(|i| self.text(i)).is_some_and(|text| {
            text.contains("extend_path")
                || text.contains("declare_namespace")
                || text.lines().all(|l| {
                    let l = l.trim();
                    l.is_empty() || l.starts_with('#')
                })
        })
    }
}

/// Calls `each` with the imports of a text, by lines: those in comments and
/// longer texts, and `if x: import y` on one line, do not matter here.
fn imports(text: &str, mut each: impl FnMut(usize, &str, Vec<String>)) {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let line = line.trim_start();
        let plain = |s: &str| s.split('#').next().unwrap_or("").trim().to_owned();
        if let Some(rest) = line.strip_prefix("import ") {
            for item in plain(rest).split(',') {
                let name = item.split_whitespace().next().unwrap_or("");
                if !name.is_empty() && name.chars().all(|c| word(c) || c == '.') {
                    each(0, name, Vec::new());
                }
            }
            continue;
        }
        let Some(rest) = line.strip_prefix("from ") else {
            continue;
        };
        let Some((module, given)) = rest.split_once(" import") else {
            continue;
        };
        let module = module.trim();
        let name = module.trim_start_matches('.');
        if !name.chars().all(|c| word(c) || c == '.') {
            continue;
        }
        let level = module.len() - name.len();
        let mut given = plain(given);
        if given.starts_with('(') {
            while !given.contains(')') {
                let Some(more) = lines.next() else {
                    break;
                };
                given.push(' ');
                given.push_str(&plain(more));
            }
        } else {
            while given.ends_with('\\') {
                given.pop();
                given.push_str(&plain(lines.next().unwrap_or("")));
            }
        }
        let names = given
            .split([',', '(', ')'])
            .filter_map(|n| n.split_whitespace().next())
            .filter(|n| n.chars().all(word))
            .map(str::to_owned)
            .collect();
        each(level, name, names);
    }
}

/// The name of a directory and one in it.
fn joined(dir: &str, name: &str) -> String {
    match dir {
        "" => name.to_owned(),
        _ => format!("{dir}/{name}"),
    }
}

/// The part of two paths that is the same, in directories.
fn shared(a: &str, b: &str) -> usize {
    a.split('/')
        .zip(b.split('/'))
        .take_while(|(x, y)| x == y)
        .count()
}

impl Layout {
    /// A symbol a user gives, by the path of its file or as it is imported.
    pub fn symbol(&self, name: &str) -> String {
        match self.after.symbol(name) {
            Cow::Owned(short) => short,
            Cow::Borrowed(name) => self.before.symbol(name).into_owned(),
        }
    }

    /// Which packages are not named by the path of their files.
    pub fn message(&self) -> Option<String> {
        const SHOWN: usize = 5;
        let all: BTreeMap<&String, &String> =
            self.before.moved.iter().chain(&self.after.moved).collect();
        let mut shown: Vec<String> = all
            .iter()
            .take(SHOWN)
            .map(|(dir, name)| format!("{dir} is `{name}`"))
            .collect();
        if all.len() > SHOWN {
            shown.push(format!("{} more", all.len() - SHOWN));
        }
        let below = (!all.is_empty()).then(|| {
            format!(
                "packages and modules below other directories are named as the code imports them: {}",
                shown.join(", ")
            )
        });
        let all: BTreeMap<&String, &String> =
            (self.before.beside.iter().chain(&self.after.beside)).collect();
        let named: Vec<String> = all
            .iter()
            .take(SHOWN)
            .map(|(dir, name)| format!("{dir} is `{name}`"))
            .collect();
        let beside = (!all.is_empty()).then(|| {
            format!(
                "directories with the name of a library the code imports have another name here: {}",
                named.join(", ")
            )
        });
        match (below, beside) {
            (Some(a), Some(b)) => Some(format!("{a}; {b}")),
            (a, b) => a.or(b),
        }
    }

    /// How to name the files below `source_root` of two snapshots, each its
    /// directory and its files: the same package has the same name in both.
    pub fn of(before: (&Path, &[String]), after: (&Path, &[String]), source_root: &str) -> Layout {
        let prefix = super::root_prefix(source_root);
        let mut sides = [before, after].map(|(dir, files)| Side::new(dir, files, &prefix));
        // The names below a directory that is no package itself, by name.
        let mut below: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for side in &sides {
            for path in side.stems.iter().chain(&side.dirs) {
                let Some((dir, name)) = path.rsplit_once('/') else {
                    continue;
                };
                if name != "__init__"
                    && !side.packages.contains(dir)
                    && !STDLIB_MODULES.contains(&name)
                    && name.starts_with(|c: char| c.is_alphabetic() || c == '_')
                    && !is_test_or_example(&path.replace('/', "."))
                {
                    below
                        .entry(name.to_owned())
                        .or_default()
                        .insert(dir.to_owned());
                }
            }
        }
        below.retain(|name, _| !sides.iter().all(|s| s.holds(name)));
        // Mere directories at the root: whether an import finds something
        // there.
        let mut plain: BTreeMap<&str, Option<bool>> = BTreeMap::new();
        for side in &sides {
            for top in side.tops.iter().filter(|t| side.dirs.contains(*t)) {
                if !sides.iter().any(|s| s.holds(top)) && !STDLIB_MODULES.contains(top) {
                    plain.insert(top, None);
                }
            }
        }
        if below.is_empty() && plain.is_empty() {
            return Layout::default();
        }
        for side in &mut sides {
            side.read_imports();
        }
        // A module that imports its own name (`faker.py` with `from faker
        // import Faker`) means the library: so does the code next to it.
        for side in &sides {
            for import in side.imports.iter().filter(|i| i.level == 0) {
                let file = side.files[import.file];
                let (dir, name) = file.rsplit_once('/').unwrap_or(("", file));
                let name = name.strip_suffix(".py").unwrap_or(name);
                if import.module.split('.').next() == Some(name)
                    && let Some(dirs) = below.get_mut(name)
                {
                    dirs.remove(dir);
                }
            }
        }
        below.retain(|_, dirs| !dirs.is_empty());
        struct Support {
            dirs: BTreeMap<String, usize>,
            /// The imports that count for one of them, or for several alike.
            count: usize,
            /// Those of them that take something a library of the same name
            /// would not have, or stand next to the module.
            sure: usize,
            misses: usize,
            first: Option<(String, String)>,
        }
        let mut support: BTreeMap<&str, Support> = BTreeMap::new();
        // Packages imported by their path (`from apps.site import views`).
        let mut by_path: BTreeSet<&str> = BTreeSet::new();
        for side in &sides {
            for import in side.imports.iter().filter(|i| i.level == 0) {
                let top = import.module.split('.').next().unwrap_or("");
                if let Some(found) = plain.get_mut(top) {
                    *found = Some(*found == Some(true) || side.leads_to(import));
                }
                let mut dir = String::new();
                for part in import.module.split('.') {
                    if let Some((name, dirs)) = below.get_key_value(part)
                        && dirs.contains(&dir)
                    {
                        by_path.insert(name);
                    }
                    dir = joined(&dir, part);
                }
            }
        }
        for side in &sides {
            let mut seen: HashMap<(usize, &str, &str), bool> = HashMap::default();
            // Files that import what is at the root: the root is on their
            // path, so the directory they stand in need not be.
            let rooted: BTreeSet<usize> = (side.imports.iter())
                .filter(|i| {
                    let top = i.module.split('.').next().unwrap_or("");
                    i.level == 0
                        && side.tops.contains(top)
                        && !below.contains_key(top)
                        && side.leads_to(i)
                })
                .map(|i| i.file)
                .collect();
            for import in side.imports.iter().filter(|i| i.level == 0) {
                let top = import.module.split('.').next().unwrap_or("");
                let Some((top, dirs)) = below.get_key_value(top) else {
                    continue;
                };
                let taken = side.holds(top)
                    || side.tops.contains(top.as_str()) && side.finds("", import) != Found::No;
                if taken {
                    continue;
                }
                let found: Vec<(&String, Found)> =
                    dirs.iter().map(|d| (d, side.finds(d, import))).collect();
                let file = side.files[import.file];
                // The nearest of those that have it: copies equally near
                // are not told apart, so it counts for each.
                let have: Vec<(usize, &String)> = found
                    .iter()
                    .filter(|(d, f)| {
                        *f == Found::Yes
                            && *seen
                                .entry((import.file, d.as_str(), import.module.as_str()))
                                .or_insert_with(|| side.sees(d, import))
                    })
                    .map(|(d, _)| (shared(d, file), *d))
                    .collect();
                let most = have.iter().map(|(n, _)| *n).max();
                let s = support.entry(top).or_insert_with(|| Support {
                    dirs: BTreeMap::new(),
                    count: 0,
                    sure: 0,
                    misses: 0,
                    first: None,
                });
                match most {
                    Some(most) => {
                        s.count += 1;
                        let own = file.rsplit_once('/').map_or("", |(dir, _)| dir);
                        s.sure += usize::from(
                            !import.names.is_empty()
                                || import.module.len() > top.len()
                                || !rooted.contains(&import.file)
                                    && have.iter().any(|(_, dir)| *dir == own),
                        );
                        for (_, dir) in have.iter().filter(|(n, _)| *n == most) {
                            *s.dirs.entry((*dir).clone()).or_default() += 1;
                        }
                        s.first.get_or_insert_with(|| {
                            (side.paths[import.file].to_owned(), import.text())
                        });
                    }
                    None if found.iter().any(|(_, f)| *f != Found::No) => {}
                    None => s.misses += 1,
                }
            }
        }

        let mut out = Layout::default();
        let relative = sides.each_ref().map(|side| -> Vec<Relative<'_>> {
            let all = side.imports.iter().enumerate();
            all.filter_map(|(at, i)| side.relative(at, i)).collect()
        });
        for (name, s) in support {
            let total = s.count;
            if total == 0 || total < SUPPORT * s.misses {
                continue;
            }
            // `import genshin` alone does not tell the library of that name
            // from the package `apps/genshin`.
            if s.sure == 0 && (s.misses > 0 || by_path.contains(name)) {
                continue;
            }
            let mut dirs: Vec<(String, usize)> = s.dirs.into_iter().collect();
            dirs.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            // One that stands in another, or holds one, of the same name.
            let mut kept: Vec<(String, usize)> = Vec::new();
            for (dir, n) in dirs {
                let holds = |outer: &str, inner: &str| {
                    inner
                        .strip_prefix(joined(outer, name).as_str())
                        .is_some_and(|r| r.is_empty() || r.starts_with('/'))
                };
                if !kept.iter().any(|(k, _)| holds(k, &dir) || holds(&dir, k)) {
                    kept.push((dir, n));
                }
            }
            // The files both would give to one name.
            let twice = |side: &Side<'_>, kept: &[(String, usize)]| -> BTreeSet<String> {
                let mut seen = BTreeSet::new();
                let mut twice = BTreeSet::new();
                for (dir, _) in kept {
                    let place = joined(dir, name);
                    if side.stems.contains(place.as_str()) && !seen.insert(String::new()) {
                        twice.insert(String::new());
                    }
                    for f in side.files_of(&place) {
                        if !seen.insert(f.to_owned()) {
                            twice.insert(f.to_owned());
                        }
                    }
                }
                twice
            };
            // A directory of that name at the source root that has one of
            // their files too.
            let at_root = |side: &Side<'_>| {
                side.tops.contains(name)
                    && !side.holds(name)
                    && kept.iter().any(|(dir, _)| {
                        let place = joined(dir, name);
                        side.files_of(&place)
                            .any(|f| side.files.contains(&joined(name, f).as_str()))
                    })
            };
            if sides.iter().any(at_root) {
                out.missed.push(Missed {
                    name: name.to_owned(),
                    dirs: kept.into_iter().map(|(d, _)| d).collect(),
                    leaves: false,
                    count: total,
                    first: s.first.unwrap_or_default(),
                });
                continue;
            }
            let mut stays: [BTreeSet<String>; 2] = Default::default();
            if kept.len() > 1 {
                let joins = sides.iter().enumerate().all(|(i, side)| {
                    twice(side, &kept).iter().all(|f| {
                        f.ends_with("__init__.py") && {
                            let of: Vec<String> = kept
                                .iter()
                                .map(|(d, _)| format!("{d}/{name}/{f}"))
                                .filter(|p| side.files.contains(&p.as_str()))
                                .collect();
                            let own: Vec<&String> =
                                of.iter().filter(|p| !side.only_joins(p)).collect();
                            let first = own.first().copied().unwrap_or(&of[0]);
                            stays[i].extend(of.iter().filter(|p| *p != first).cloned());
                            own.len() <= 1
                        }
                    })
                });
                if !joins {
                    stays = Default::default();
                    let rest: usize = kept[1..].iter().map(|(_, n)| n).sum();
                    if kept[0].1 < FAR_MORE * rest {
                        out.missed.push(Missed {
                            name: name.to_owned(),
                            dirs: kept.into_iter().map(|(d, _)| d).collect(),
                            leaves: false,
                            count: total,
                            first: s.first.unwrap_or_default(),
                        });
                        continue;
                    }
                    kept.truncate(1);
                }
            }
            let places: Vec<String> = kept.iter().map(|(dir, _)| joined(dir, name)).collect();
            let lost = |r: &&Relative<'_>| places.iter().any(|place| r.leaves(place));
            let count: usize = relative.iter().map(|r| r.iter().filter(lost).count()).sum();
            if count * 2 >= total {
                continue;
            }
            let first = sides.iter().zip(&relative).find_map(|(side, relative)| {
                let r = relative.iter().find(lost)?;
                Some((r.file.to_owned(), side.imports[r.import].text()))
            });
            if let Some(first) = first {
                out.missed.push(Missed {
                    name: name.to_owned(),
                    dirs: kept.iter().map(|(d, _)| d.clone()).collect(),
                    leaves: true,
                    count,
                    first,
                });
            }
            let moves = [&mut out.before, &mut out.after];
            for ((side, moves), stays) in sides.iter().zip(moves).zip(stays) {
                if side.holds(name) {
                    continue;
                }
                for place in &places {
                    if side.dirs.contains(place.as_str()) || side.stems.contains(place.as_str()) {
                        moves.add(place, name);
                    }
                }
                moves.stays.extend(stays);
            }
        }
        // A directory none of the imports of its name finds something in is
        // not what they mean, unless it is a package of another directory.
        for (top, found) in &plain {
            let named = |m: &Moves| m.moved.values().any(|n| n == top);
            if *found != Some(false) || named(&out.before) || named(&out.after) {
                continue;
            }
            let mut name = format!("{top}_dir");
            while sides.iter().any(|s| s.tops.contains(name.as_str())) {
                name.push('_');
            }
            for moves in [&mut out.before, &mut out.after] {
                moves.beside.insert((*top).to_owned(), name.clone());
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The layout of a snapshot (the same before and after), and its files.
    fn layout(files: &[(&str, &str)]) -> Layout {
        let dir = tempfile::tempdir().unwrap();
        let names: Vec<String> = files.iter().map(|(p, _)| (*p).to_owned()).collect();
        for (path, text) in files {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        Layout::of((dir.path(), &names), (dir.path(), &names), ".")
    }

    fn staged(l: &Layout, path: &str) -> String {
        l.after.staged(path).into_owned()
    }

    fn empty() -> ModModule {
        ruff_python_parser::parse_module("").unwrap().into_syntax()
    }

    #[test]
    fn imports_are_read_from_the_text() {
        let mut found = Vec::new();
        imports(
            "import os, a.b as c  # why\nfrom ..x.y import (\n    p,  # one\n    q as r,\n)\n\
             if True:\n    from z import s, \\\n        t\nfrom . import u\nimportant = 1\n",
            |level, module, names| found.push((level, module.to_owned(), names.join(" "))),
        );
        let expected = [
            (0, "os", ""),
            (0, "a.b", ""),
            (2, "x.y", "p q"),
            (0, "z", "s t"),
            (1, "", "u"),
        ];
        let expected: Vec<_> = (expected.iter())
            .map(|(l, m, n)| (*l, (*m).to_owned(), (*n).to_owned()))
            .collect();
        assert_eq!(found, expected);
    }

    #[test]
    fn a_package_below_another_directory_has_the_name_it_is_imported_by() {
        let l = layout(&[
            ("setup.py", ""),
            ("src/app/__init__.py", ""),
            ("src/app/core.py", "def f():\n    return 1\n"),
            ("src/app/web.py", "from app.core import f\n"),
            ("tests/test_core.py", "from app import core\n"),
        ]);
        assert_eq!(staged(&l, "src/app/core.py"), "app/core.py");
        assert_eq!(staged(&l, "setup.py"), "setup.py");
        assert_eq!(l.symbol("src.app.core.f"), "app.core.f");
        assert_eq!(l.symbol("app.core.f"), "app.core.f");
        assert_eq!(
            l.after.read("src/app/core.py", ".", &mut empty()).unwrap(),
            "app.core"
        );
        assert_eq!(l.after.read("setup.py", ".", &mut empty()), None);
        assert!(l.missed.is_empty());
        assert!(l.message().unwrap().contains("src/app is `app`"));
    }

    #[test]
    fn a_plain_directory_at_the_root_leaves_its_name() {
        // `app/` holds no package, only what builds it.
        let l = layout(&[
            ("app/setup.py", "from setuptools import setup\n"),
            ("app/src/app/meta/__init__.py", "NAME = 'app'\n"),
            ("core/src/app/core/__init__.py", "def f(): pass\n"),
            (
                "web/src/app/web/__init__.py",
                "import app.meta\nfrom app.core import f\n",
            ),
        ]);
        assert_eq!(l.symbol("core.src.app.core.f"), "app.core.f");
        assert_eq!(
            staged(&l, "app/src/app/meta/__init__.py"),
            "app/meta/__init__.py"
        );
        assert_eq!(staged(&l, "app/setup.py"), "app/setup.py");
        // What stands there is found there.
        let l = layout(&[
            ("app/core.py", "def f(): pass\n"),
            ("old/app/core.py", "def f(): pass\n"),
            ("run.py", "from app.core import f\n"),
        ]);
        assert_eq!(l.symbol("old.app.core.f"), "old.app.core.f");
        assert!(l.missed.is_empty());
        // One file of both.
        let l = layout(&[
            ("app/setup.py", ""),
            ("lib/app/setup.py", ""),
            ("lib/app/core.py", "def f(): pass\n"),
            ("run.py", "from app.core import f\n"),
        ]);
        assert_eq!(l.symbol("lib.app.core.f"), "lib.app.core.f");
        assert_eq!(l.missed.len(), 1);
    }

    #[test]
    fn parts_of_one_package_in_several_directories_are_joined() {
        let l = layout(&[
            ("core/src/app/core/__init__.py", "def f(): pass\n"),
            ("web/src/app/web/__init__.py", "from app.core import f\n"),
            ("web/src/app/web/run.py", "from app.web import f\n"),
        ]);
        assert_eq!(
            staged(&l, "core/src/app/core/__init__.py"),
            "app/core/__init__.py"
        );
        assert_eq!(staged(&l, "web/src/app/web/run.py"), "app/web/run.py");
        // One of the `__init__.py` files has more than the package's path.
        let l = layout(&[
            ("a/app/__init__.py", ""),
            ("a/app/x.py", "def f(): pass\n"),
            ("b/app/__init__.py", "def g(): pass\n"),
            ("b/app/y.py", "from app import g\nfrom app.x import f\n"),
        ]);
        assert_eq!(staged(&l, "b/app/__init__.py"), "app/__init__.py");
        assert_eq!(staged(&l, "a/app/__init__.py"), "a/app/__init__.py");
        assert_eq!(staged(&l, "a/app/x.py"), "app/x.py");
    }

    #[test]
    fn copies_of_one_package_are_not_told_apart() {
        let l = layout(&[
            ("a/app/__init__.py", ""),
            ("a/app/x.py", "def f(): pass\n"),
            ("a/run.py", "from app.x import f\n"),
            ("b/app/__init__.py", ""),
            ("b/app/x.py", "def f(): pass\n"),
            ("b/run.py", "from app.x import f\n"),
        ]);
        assert!(l.after.is_empty());
        assert_eq!(l.missed.len(), 1);
        assert_eq!(l.missed[0].dirs, ["a", "b"]);
        assert!(l.missed[0].concerns("a.app.x.f"));
        assert!(!l.missed[0].concerns("a.run.main"));
    }

    #[test]
    fn copies_equally_near_to_an_import_are_not_told_apart() {
        let l = layout(&[
            ("a/lib/app/__init__.py", ""),
            ("a/lib/app/x.py", "def f(): pass\n"),
            ("b/lib/app/__init__.py", ""),
            ("b/lib/app/x.py", "def f(): pass\n"),
            ("tools/run.py", "from app.x import f\n"),
        ]);
        assert!(l.after.is_empty(), "{l:?}");
        assert_eq!(l.missed.len(), 1);
        assert_eq!(l.missed[0].dirs, ["a/lib", "b/lib"]);
        assert!(l.missed[0].concerns("b.lib.app.x.f"));
    }

    #[test]
    fn a_library_of_the_same_name_is_not_taken_for_a_directory() {
        // `clients.svg` uses the library `svg`.
        let l = layout(&[
            ("lib/clients/svg/__init__.py", "from .draw import Drawing\n"),
            ("lib/clients/svg/draw.py", "from svg import Circle\n"),
        ]);
        assert!(l.after.is_empty(), "{l:?}");
        // A script that has its library's name.
        let l = layout(&[("tools/yaml.py", "import yaml\n")]);
        assert!(l.after.is_empty(), "{l:?}");
        // A plugin in a package, imported by its path.
        let l = layout(&[
            ("app/__init__.py", ""),
            ("app/plugins/svg/__init__.py", ""),
            ("app/plugins/svg/draw.py", "import svg\n"),
        ]);
        assert!(l.after.is_empty(), "{l:?}");
    }

    #[test]
    fn scripts_import_the_files_next_to_them() {
        let l = layout(&[
            ("app/__init__.py", ""),
            ("app/tools/helper.py", "def f(): pass\n"),
            ("app/tools/run.py", "from helper import f\n"),
        ]);
        assert_eq!(staged(&l, "app/tools/helper.py"), "helper.py");
        assert_eq!(staged(&l, "app/tools/run.py"), "app/tools/run.py");
    }

    #[test]
    fn a_directory_put_on_the_path_by_its_package() {
        let files = [
            (
                "app/__init__.py",
                "import sys\nsys.path.insert(0, __path__[0] + '/_vendor')\n",
            ),
            ("app/_vendor/tiny/__init__.py", "def f(): pass\n"),
            ("app/sub/__init__.py", "from tiny import f\n"),
        ];
        let l = layout(&files);
        assert_eq!(
            staged(&l, "app/_vendor/tiny/__init__.py"),
            "tiny/__init__.py"
        );
        let l = layout(&[("app/__init__.py", ""), files[1], files[2]]);
        assert!(l.after.is_empty(), "{l:?}");
    }

    #[test]
    fn a_package_in_another_has_its_own_name() {
        let l = layout(&[
            (
                "src/app/__init__.py",
                "import sys\nsys.path.insert(0, __path__[0] + '/_vendor')\n",
            ),
            ("src/app/_vendor/tiny/__init__.py", "def f(): pass\n"),
            ("src/app/x.py", "from tiny import f\n"),
            ("src/app/y.py", "from app.x import f\n"),
        ]);
        let vendored = "src/app/_vendor/tiny/__init__.py";
        assert_eq!(staged(&l, vendored), "tiny/__init__.py");
        assert_eq!(staged(&l, "src/app/x.py"), "app/x.py");
        assert_eq!(l.symbol("src.app._vendor.tiny.f"), "tiny.f");
    }

    #[test]
    fn a_module_that_takes_what_is_around_it_keeps_its_path() {
        let l = layout(&[
            ("lib/tools/run.py", "from . import conf\n"),
            ("lib/tools/conf.py", ""),
            ("lib/tools/start.py", "import run\n"),
        ]);
        assert!(l.after.is_empty(), "{l:?}");
        let l = layout(&[
            (
                "lib/app/__init__.py",
                "from app import x\nfrom app import y\n",
            ),
            ("lib/app/x.py", "def f(): pass\n"),
            (
                "lib/app/y.py",
                "from app.x import f\nfrom ..extra import g\n",
            ),
            ("lib/extra.py", "def g(): pass\n"),
        ]);
        assert_eq!(staged(&l, "lib/app/x.py"), "app/x.py");
        assert_eq!(l.missed.len(), 1);
        assert!(l.missed[0].leaves && l.missed[0].concerns("app.x.f"));
    }

    #[test]
    fn a_module_that_imports_its_own_name_means_a_library() {
        let l = layout(&[
            ("app/gen/words.py", "from words import Words\nw = Words()\n"),
            (
                "app/gen/core.py",
                "from words import Words\nfrom app.gen.words import w\n",
            ),
        ]);
        assert_eq!(l.symbol("app.gen.words.w"), "app.gen.words.w");
        assert_eq!(l.message(), None);
    }

    #[test]
    fn a_file_that_imports_both_means_a_library_by_the_bare_name() {
        let files = |rename: &'static str| {
            [
                ("app/main.py", "import modules.rename\n"),
                ("app/modules/regex.py", "mark = 1\n"),
                ("app/modules/rename.py", rename),
            ]
        };
        for rename in [
            "import regex\nimport modules.regex as marks\n",
            "import regex\nfrom modules import regex as marks\n",
        ] {
            let l = layout(&files(rename));
            assert_eq!(staged(&l, "app/modules/regex.py"), "modules/regex.py");
        }
        let l = layout(&files("import regex\n"));
        assert_eq!(staged(&l, "app/modules/regex.py"), "regex.py");
    }

    #[test]
    fn a_library_is_told_from_a_package_imported_by_its_path() {
        // `apps/shop` and the library `shop`: `import shop` alone, while
        // the package is taken by its path.
        let files = [
            ("apps/shop/__init__.py", "from .tools import price\n"),
            (
                "apps/shop/tools.py",
                "import shop\nfrom shop.errors import Gone\n",
            ),
            (
                "apps/draw/card.py",
                "import shop\nfrom apps.shop.tools import price\n",
            ),
            ("apps/draw/list.py", "import shop\n"),
            ("main.py", "import shop\nimport apps.shop\n"),
        ];
        let l = layout(&files);
        assert!(l.after.is_empty(), "{l:?}");
        // Taken by its own name, it is the package.
        let l = layout(&[
            ("apps/shop/__init__.py", "from .tools import price\n"),
            ("apps/shop/tools.py", "def price(): pass\n"),
            ("main.py", "import shop\nfrom shop.tools import price\n"),
        ]);
        assert_eq!(staged(&l, "apps/shop/tools.py"), "shop/tools.py");
        // A module of that name next to a file that is run from the root.
        let mut with = files.to_vec();
        with.push(("parts/shop.py", "def part(): pass\n"));
        with.push(("parts/news.py", "import shop\nfrom apps.draw import card\n"));
        let l = layout(&with);
        assert!(l.after.is_empty(), "{l:?}");
        // A package that takes all names of its modules has theirs alone.
        let mut all = files.to_vec();
        all[0].1 = "from .tools import *\n";
        all.push(("apps/draw/new.py", "from shop import Client\n"));
        all.push(("apps/draw/more.py", "from shop.models import Item\n"));
        all.push(("apps/shop/models.py", "import shop\nx: shop.Item\n"));
        let l = layout(&all);
        assert!(l.after.is_empty(), "{l:?}");
        // Next to one that is not, it is the module.
        let l = layout(&[
            ("parts/shop.py", "def part(): pass\n"),
            ("parts/news.py", "import shop\n"),
        ]);
        assert_eq!(staged(&l, "parts/shop.py"), "shop.py");
    }

    #[test]
    fn a_directory_with_the_name_of_a_library_is_not_the_library() {
        let l = layout(&[
            ("numpy/4/car.py", "import numpy as np\nimport mdp\n"),
            ("numpy/4/mdp.py", "import numpy as np\n"),
            ("numpy/first.py", "from numpy import array\n"),
            ("tools/x.py", "from tools import y\n"),
            ("tools/y.py", ""),
        ]);
        assert_eq!(staged(&l, "numpy/first.py"), "numpy_dir/first.py");
        assert_eq!(staged(&l, "numpy/4/mdp.py"), "mdp.py");
        assert_eq!(staged(&l, "tools/x.py"), "tools/x.py");
        assert!(l.message().unwrap().contains("numpy is `numpy_dir`"));
        // A directory whose modules the code imports is a package.
        let l = layout(&[
            ("data/load.py", "import data\n"),
            ("run.py", "from data.load import f\n"),
        ]);
        assert_eq!(staged(&l, "data/load.py"), "data/load.py");
    }

    #[test]
    fn imports_by_path_are_read_by_the_name() {
        let l = layout(&[
            ("src/app/__init__.py", ""),
            ("src/app/x.py", "def f(): pass\n"),
            ("src/app/y.py", "from app.x import f\n"),
        ]);
        let read = |path: &str, text: &str| -> Vec<(u32, String)> {
            let parsed = ruff_python_parser::parse_module(text).unwrap();
            (l.after.rewrites(path, parsed.syntax()).into_iter())
                .map(|r| (r.at, r.module))
                .collect()
        };
        assert_eq!(
            read("run.py", "from src.app.x import f\n"),
            [(0, "app.x".into())]
        );
        assert_eq!(
            read("run.py", "from src import app\n"),
            [(0, String::new())]
        );
        assert_eq!(
            read("run.py", "import os, src.app.x as x\n"),
            [(11, "app.x".into())]
        );
        assert_eq!(
            read("run.py", "from .src.app import x\n"),
            [(0, "app".into())]
        );
        assert_eq!(read("run.py", "from app.x import f\nimport src.app\n"), []);
        assert_eq!(
            read("src/app/y.py", "from .x import f\nfrom . import x\n"),
            []
        );
        assert_eq!(
            read("src/app/y.py", "from ..z import f\n"),
            [(0, "src.z".into())]
        );
    }
}
