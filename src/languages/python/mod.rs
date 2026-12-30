//! Python adapter: Ruff index + PyCG call graph -> canonical snapshot graph.
//!
//! - Callables (modules, classes, functions, methods, nested functions) are
//!   indexed from the Ruff AST. Repeated definitions of one name in one scope
//!   become separate symbols `name`, `name#2`, ... (ADR 0003 rule 1).
//! - PyCG (ADR 0001) supplies call sites and targets. Each site is mapped to
//!   its Ruff node and given a line-free ID; the caller is the innermost
//!   indexed scope whose *body* contains the site, so decorators and default
//!   values belong to the enclosing scope, as in Python.

mod alias;
pub mod builtin_attrs;
pub mod bundle;
pub mod bytes;
#[cfg(feature = "cli")]
mod cache;
pub mod changed_code;
mod comparisons;
pub mod dates;
pub mod decimal;
#[cfg(feature = "cli")]
mod descriptors;
pub mod dispatch;
pub mod enums;
pub mod eval;
pub mod flow;
#[cfg(feature = "cli")]
mod given_back;
mod hooks;
mod implicit;
pub mod isoformat;
mod kinds;
#[cfg(feature = "cli")]
pub mod layout;
#[cfg(feature = "cli")]
mod lazy;
pub mod level;
pub mod library;
mod loggers;
pub mod mutation;
#[cfg(feature = "cli")]
mod named_calls;
pub mod names;
mod never_none;
mod on_classes;
pub mod paths;
pub mod privates;
pub mod readers;
pub mod rebinding;
pub mod regex;
mod shared_targets;
pub mod sharing;
pub mod stdlib_classes;
pub mod stdlib_exceptions;
pub mod stdlib_names;
pub mod strptime;
pub mod unicode;
pub mod value;
pub mod watch;
pub(crate) mod way;

pub use shared_targets::share_call_targets;

use crate::fast::HashMap;
use crate::fast::{Id, Known};
use std::collections::{BTreeMap, BTreeSet};
#[cfg(feature = "cli")]
use std::ffi::OsString;
#[cfg(feature = "cli")]
use std::path::Path;

#[cfg(feature = "cli")]
use anyhow::{Result, anyhow};
#[cfg(feature = "cli")]
use pycg_analysis::results::{Construct, RolePart};
#[cfg(feature = "cli")]
use pycg_analysis::{Cap, Order, Request, analyse};
use ruff_python_ast::visitor::transformer::{Transformer, walk_stmt};
use ruff_python_ast::{AnyNodeRef, ModModule, Stmt};
use ruff_python_parser::Parsed;
use ruff_source_file::{LineIndex, OneIndexed};
use ruff_text_size::{Ranged, TextRange, TextSize};
use serde::{Deserialize, Serialize};

use self::implicit::{IMPLICIT, Implicit, Part};
use crate::analysis::value::{
    FlowGraph, FlowLink, FlowNodeInfo, GivenBack, LinkList, Object, SharedLinks, Walker, WriteGap,
};
use crate::model::{
    Callsite, Counts, Diagnostic, Edge, EdgeKind, Node, NodeKind, Resolution, Severity,
    SnapshotGraph, Span, UnresolvedCall,
};
use crate::simulation::explore::{in_tests, is_test_or_example};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Before,
    After,
}

impl Side {
    pub fn prefix(self) -> &'static str {
        match self {
            Side::Before => "b",
            Side::After => "h",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Side::Before => "before",
            Side::After => "after",
        }
    }
}

/// A module, class or function with what change detection needs.
pub struct Callable {
    pub id: Id,
    pub kind: NodeKind,
    pub span: Option<Span>,
    /// A hash of the syntax, without positions, of the statements that
    /// define this symbol's code: the whole `def` for functions; the class
    /// header and its non-def body statements for classes; the module's
    /// non-def top-level statements for modules (see `syntax_hash`). A hash,
    /// not the statements: a copy of every `def` doubled the memory a large
    /// code base takes.
    pub fingerprint: u128,
    /// A hash of the source text of the same statements, to tell
    /// formatting-only edits.
    pub text: u64,
}

pub struct PythonSnapshot {
    /// Id prefix of this snapshot: `b` or `h` (ADR 0003).
    pub prefix: &'static str,
    pub graph: SnapshotGraph,
    pub flow: FlowGraph,
    call_shapes: CallShapes,
    pub(crate) modules: BTreeMap<String, ParsedModule>,
    pub(crate) scopes: Vec<Scope>,
    /// Symbol -> index of its first scope in `scopes`.
    pub(crate) scope_index: HashMap<String, usize>,
    pub(crate) enums: enums::EnumIndex,
    /// Callsite id -> symbols of its CALLS targets (functions, classes or
    /// external names such as `<builtin>.min`).
    pub call_targets: HashMap<Id, Vec<Id>>,
    pub callables: BTreeMap<String, Callable>,
    pub diagnostics: Vec<Diagnostic>,
    pub counts: Counts,
    /// What runs of the evaluator found about the code alone (see
    /// `mutation::SharedMutations`), and the names each module binds.
    pub(crate) mutations: mutation::SharedMutations,
    pub(crate) module_bindings: eval::ModuleBindings,
    pub(crate) lookups: eval::SharedLookups,
    /// The changed statements of this version, once they are looked for
    /// (see `simulation::funcs::ChangedMembers`).
    pub(crate) changed_code: std::sync::OnceLock<changed_code::ChangedCode>,
    /// Calls without a target in the call graph that use the name of a
    /// changed function or of one of its callers, by callsite id: whether
    /// the analyzed code gives them something to call (see `find_callers`).
    pub(crate) traced_calls: HashMap<String, bool>,
    /// See `eval::SimEnv::uneven_call`.
    pub(crate) uneven_calls: crate::fast::HashSet<String>,
}

/// Explore threads share the two snapshots (`cli::explore_entries`).
const _: fn() = || {
    fn shared<T: Sync>() {}
    shared::<PythonSnapshot>();
};

/// A parsed module of a snapshot (fields are crate-internal).
pub struct ParsedModule {
    pub(crate) path: Id,
    pub(crate) text: String,
    pub(crate) index: LineIndex,
    pub(crate) ast: ModModule,
    /// Where the text of the file ends: after it come the imports
    /// `lazy::exports` adds.
    pub(crate) own_end: TextSize,
    /// Whether those imports are all that the module's own `__getattr__`
    /// gives to the analyzed code.
    pub(crate) getattr_known: bool,
    /// Imports read by another module name than the text has.
    pub(crate) rewritten: Vec<Rewrite>,
    compared: std::sync::OnceLock<crate::fast::HashSet<usize>>,
    pub(crate) names: NameFacts,
}

/// The text of the module.
impl AsRef<str> for ParsedModule {
    fn as_ref(&self) -> &str {
        &self.text
    }
}

/// What runs ask again and again about the names of a module, each found
/// once.
#[derive(Default)]
pub(crate) struct NameFacts {
    /// The names its functions declare `global`.
    pub(crate) globals: std::sync::OnceLock<crate::fast::HashSet<String>>,
    /// The names its statements bind, and whether it has an `import *`.
    pub(crate) bound: std::sync::OnceLock<(crate::fast::HashSet<String>, bool)>,
    /// Whether it may bind names its statements do not show.
    pub(crate) dynamic: std::sync::OnceLock<bool>,
    /// The attributes its statements set on objects (`self.state.user = x`).
    pub(crate) attributes_set: std::sync::OnceLock<crate::fast::HashSet<String>>,
}

/// An import that names a module of the analyzed code by the path of its
/// file (`from src.app.core import f`), while the analysis names the module
/// as most of the code imports it (`app.core`, see `layout`).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Rewrite {
    /// Where the statement starts, or the name in `import a.b as c`.
    pub at: u32,
    /// The module meant; empty where the names imported are modules
    /// themselves (`from src import app`).
    pub module: String,
}

/// Puts the modules meant into the import statements.
struct Rewriter<'r>(&'r [Rewrite]);

impl Rewriter<'_> {
    fn at(&self, start: TextSize) -> Option<&str> {
        let i = self.0.binary_search_by_key(&start.to_u32(), |r| r.at);
        Some(self.0[i.ok()?].module.as_str())
    }
}

impl Transformer for Rewriter<'_> {
    fn visit_stmt(&self, stmt: &mut Stmt) {
        match stmt {
            Stmt::Import(i) => {
                for a in &mut i.names {
                    if let Some(module) = self.at(a.range.start()) {
                        a.name.id = module.into();
                    }
                }
            }
            Stmt::ImportFrom(f) => match self.at(f.range.start()) {
                Some("") => {
                    *stmt = Stmt::Import(ruff_python_ast::StmtImport {
                        node_index: f.node_index.clone(),
                        range: f.range,
                        names: std::mem::take(&mut f.names),
                        is_lazy: f.is_lazy,
                    });
                }
                Some(module) => {
                    let range = f.module.as_ref().map_or(f.range, |m| m.range);
                    f.module = Some(ruff_python_ast::Identifier::new(module, range));
                    f.level = 0;
                }
                None => {}
            },
            _ => walk_stmt(self, stmt),
        }
    }
}

fn rewrite(ast: &mut ModModule, rewritten: &[Rewrite]) {
    if !rewritten.is_empty() {
        Rewriter(rewritten).visit_body(&mut ast.body);
    }
}

impl ParsedModule {
    /// Reads the imports `rewritten` names (in the order of the text) as
    /// imports of the modules meant.
    pub(crate) fn rewrite(&mut self, rewritten: Vec<Rewrite>) {
        rewrite(&mut self.ast, &rewritten);
        self.rewritten = rewritten;
        self.names = NameFacts::default();
    }

    pub(crate) fn new(path: String, text: String, parsed: Parsed<ModModule>) -> ParsedModule {
        let mut ast = parsed.into_syntax();
        privates::read(&mut ast, &text);
        ParsedModule {
            path: path.into(),
            index: LineIndex::from_source_text(&text),
            own_end: TextSize::of(&*text),
            getattr_known: false,
            rewritten: Vec::new(),
            compared: std::sync::OnceLock::new(),
            names: NameFacts::default(),
            text,
            ast,
        }
    }

    /// Whether the code uses the result of the comparison `e` as an object.
    pub(crate) fn compares_as_object(&self, e: &ruff_python_ast::Expr) -> bool {
        self.compared
            .get_or_init(|| comparisons::used_as_objects(&self.ast.body))
            .contains(&(std::ptr::from_ref(e) as usize))
    }

    /// The statements of the file itself.
    #[cfg(feature = "cli")]
    fn own_body(&self) -> &[Stmt] {
        let own = |s: &Stmt| s.start() < self.own_end;
        &self.ast.body[..self.ast.body.partition_point(own)]
    }

    pub(crate) fn source_at(&self, span: &Span) -> Option<&str> {
        if span.path != self.path {
            return None;
        }
        let start = self.offset(span.start_line, span.start_column.checked_sub(1)?)?;
        let end = self.offset(span.end_line, span.end_column.checked_sub(1)?)?;
        self.text.get(usize::from(start)..usize::from(end))
    }

    /// The line `offset` is on, from 1.
    pub(crate) fn line(&self, offset: TextSize) -> u32 {
        self.index.line_index(offset).get() as u32
    }

    /// The place in the text of a span of this module.
    fn range(&self, span: &Span) -> Option<TextRange> {
        let at = |line: u64, column: u64| {
            let line = ruff_source_file::OneIndexed::new(line as usize)?;
            let start = u32::from(self.index.line_start(line, &self.text));
            Some(TextSize::new(start + column.checked_sub(1)? as u32))
        };
        let start = at(span.start_line, span.start_column)?;
        let end = at(span.end_line, span.end_column)?;
        (start <= end).then(|| TextRange::new(start, end))
    }

    fn span(&self, range: TextRange) -> Span {
        let pos = |offset: TextSize| {
            let line = self.index.line_index(offset);
            let start = self.index.line_start(line, &self.text);
            (line.get() as u64, u64::from(u32::from(offset - start)) + 1)
        };
        let (start_line, start_column) = pos(range.start());
        let (end_line, end_column) = pos(range.end());
        Span {
            path: self.path.clone(),
            start_line,
            start_column,
            end_line,
            end_column,
        }
    }

    /// PyCG position (line from 1, column from 0 in UTF-8 bytes) to an offset.
    fn offset(&self, line: u64, col: u64) -> Option<TextSize> {
        let line = OneIndexed::new(usize::try_from(line).ok()?)?;
        if line.get() > self.index.line_count() {
            return None;
        }
        Some(self.index.line_start(line, &self.text) + TextSize::new(u32::try_from(col).ok()?))
    }
}

/// Where a scope's own code runs: (symbol, root node location, body range).
pub(crate) struct Scope {
    symbol: String,
    module: String,
    /// Index path from the module body to the def statement.
    stmt_path: Vec<usize>,
    body: TextRange,
}

fn module_name(rel: &str) -> String {
    let stem = rel.strip_suffix(".py").unwrap_or(rel);
    let stem = stem.strip_suffix("/__init__").unwrap_or(stem);
    if stem == "__init__" {
        String::new()
    } else {
        stem.replace('/', ".")
    }
}

fn body_range(body: &[Stmt], fallback: TextRange) -> TextRange {
    match (body.first(), body.last()) {
        (Some(first), Some(last)) => TextRange::new(first.range().start(), last.range().end()),
        _ => fallback,
    }
}

/// Collect defs in `body` (including inside if/try/with/for/while blocks, which
/// share the enclosing scope), recursing into each def's own body.
#[allow(clippy::too_many_arguments)]
fn index_defs(
    body: &[Stmt],
    scope: &str,
    module: &ParsedModule,
    module_name: &str,
    path: &mut Vec<usize>,
    seen: &mut HashMap<String, u32>,
    callables: &mut BTreeMap<String, Callable>,
    scopes: &mut Vec<Scope>,
    side: Side,
) {
    for (i, stmt) in body.iter().enumerate() {
        path.push(i);
        match stmt {
            // A declaration for type checkers: the implementation after
            // it is the function.
            Stmt::FunctionDef(f) if is_overload_stub(f, &module.ast.body) => {}
            Stmt::FunctionDef(f) => {
                let base = privates::symbol_in(scope, &f.name);
                let symbol = unique(&base, seen);
                let text = text_hash(&module.text[stmt.range()]);
                callables.insert(
                    symbol.clone(),
                    Callable {
                        id: format!("{}:fn:{symbol}", side.prefix()).into(),
                        kind: NodeKind::Function,
                        span: Some(module.span(stmt.range())),
                        fingerprint: syntax_hash([stmt]),
                        text,
                    },
                );
                scopes.push(Scope {
                    symbol: symbol.clone(),
                    module: module_name.to_owned(),
                    stmt_path: path.clone(),
                    body: body_range(&f.body, f.range),
                });
                index_defs(
                    &f.body,
                    &base,
                    module,
                    module_name,
                    path,
                    seen,
                    callables,
                    scopes,
                    side,
                );
            }
            Stmt::ClassDef(c) => {
                let base = privates::symbol_in(scope, &c.name);
                let symbol = unique(&base, seen);
                let mut header = c.clone();
                header.body = c
                    .body
                    .iter()
                    .filter_map(strip_defs)
                    .collect::<Vec<_>>()
                    .into();
                let text = text_hash(&own_text(module, &c.body, Some(c.range), stmt.range()));
                callables.insert(
                    symbol.clone(),
                    Callable {
                        id: format!("{}:cls:{symbol}", side.prefix()).into(),
                        kind: NodeKind::Class,
                        span: Some(module.span(stmt.range())),
                        fingerprint: syntax_hash([&Stmt::ClassDef(header)]),
                        text,
                    },
                );
                scopes.push(Scope {
                    symbol: symbol.clone(),
                    module: module_name.to_owned(),
                    stmt_path: path.clone(),
                    body: body_range(&c.body, c.range),
                });
                index_defs(
                    &c.body,
                    &base,
                    module,
                    module_name,
                    path,
                    seen,
                    callables,
                    scopes,
                    side,
                );
            }
            Stmt::If(s) => {
                // A version check (`if PY2:`, `if sys.version_info[0] == 2:`)
                // is decided statically: only the branch Python 3 runs
                // defines anything.
                let blocks: Vec<&[Stmt]> = match taken_branch(s, &module.ast.body, AnyPython) {
                    Some(Some(b)) => vec![b],
                    Some(None) => Vec::new(),
                    None => std::iter::once(s.body.as_slice())
                        .chain(s.elif_else_clauses.iter().map(|c| c.body.as_slice()))
                        .collect(),
                };
                for b in blocks {
                    index_nested(
                        b,
                        scope,
                        module,
                        module_name,
                        path,
                        seen,
                        callables,
                        scopes,
                        side,
                    );
                }
            }
            Stmt::Try(s) => {
                let mut blocks: Vec<&[Stmt]> = vec![&s.body, &s.orelse, &s.finalbody];
                for h in &s.handlers {
                    let ruff_python_ast::ExceptHandler::ExceptHandler(h) = h;
                    blocks.push(&h.body);
                }
                for b in blocks {
                    index_nested(
                        b,
                        scope,
                        module,
                        module_name,
                        path,
                        seen,
                        callables,
                        scopes,
                        side,
                    );
                }
            }
            Stmt::With(s) => index_nested(
                &s.body,
                scope,
                module,
                module_name,
                path,
                seen,
                callables,
                scopes,
                side,
            ),
            Stmt::For(s) => {
                index_nested(
                    &s.body,
                    scope,
                    module,
                    module_name,
                    path,
                    seen,
                    callables,
                    scopes,
                    side,
                );
                index_nested(
                    &s.orelse,
                    scope,
                    module,
                    module_name,
                    path,
                    seen,
                    callables,
                    scopes,
                    side,
                );
            }
            Stmt::While(s) => {
                index_nested(
                    &s.body,
                    scope,
                    module,
                    module_name,
                    path,
                    seen,
                    callables,
                    scopes,
                    side,
                );
                index_nested(
                    &s.orelse,
                    scope,
                    module,
                    module_name,
                    path,
                    seen,
                    callables,
                    scopes,
                    side,
                );
            }
            _ => {}
        }
        path.pop();
    }
}

/// Defs inside compound statements: same scope, but their statement path
/// cannot be expressed as module-body indices, so they are found by range.
#[allow(clippy::too_many_arguments)]
fn index_nested(
    body: &[Stmt],
    scope: &str,
    module: &ParsedModule,
    module_name: &str,
    path: &mut Vec<usize>,
    seen: &mut HashMap<String, u32>,
    callables: &mut BTreeMap<String, Callable>,
    scopes: &mut Vec<Scope>,
    side: Side,
) {
    // Mark nested paths with usize::MAX so root lookup uses range search.
    path.push(usize::MAX);
    index_defs(
        body,
        scope,
        module,
        module_name,
        path,
        seen,
        callables,
        scopes,
        side,
    );
    path.pop();
}

/// The module statements Python 3 runs at import, as far as they can be
/// told statically: the taken branch of a version check (`if PY2:`), and
/// the `try` body of `try: import ... except ImportError:` when every
/// import there is from the standard library or relative to the package.
/// Other statements are kept as they are.
pub fn effective_body(body: &[Stmt]) -> Vec<&Stmt> {
    statements_run(body, body, AnyPython)
}

/// The statements of the body of `c` that run when `module`, which has it,
/// is imported by the Python the evaluator follows.
fn class_statements<'a>(c: &'a ruff_python_ast::StmtClassDef, module: &'a [Stmt]) -> Vec<&'a Stmt> {
    statements_run(&c.body, module, Simulated)
}

/// The functions `index_defs` finds in the scope of `body`, in its order:
/// those with the same name get `#2`, `#3`, ... in their symbols.
fn defs_in_order<'a>(
    body: &'a [Stmt],
    module: &[Stmt],
    out: &mut Vec<&'a ruff_python_ast::StmtFunctionDef>,
) {
    for stmt in body {
        match stmt {
            Stmt::FunctionDef(f) if !is_overload_stub(f, module) => out.push(f),
            Stmt::If(s) => match taken_branch(s, module, AnyPython) {
                Some(b) => defs_in_order(b.unwrap_or_default(), module, out),
                None => {
                    defs_in_order(&s.body, module, out);
                    for c in &s.elif_else_clauses {
                        defs_in_order(&c.body, module, out);
                    }
                }
            },
            Stmt::Try(s) => {
                for b in [&s.body, &s.orelse, &s.finalbody] {
                    defs_in_order(b, module, out);
                }
                for h in &s.handlers {
                    let ruff_python_ast::ExceptHandler::ExceptHandler(h) = h;
                    defs_in_order(&h.body, module, out);
                }
            }
            Stmt::With(s) => defs_in_order(&s.body, module, out),
            Stmt::For(s) => {
                defs_in_order(&s.body, module, out);
                defs_in_order(&s.orelse, module, out);
            }
            Stmt::While(s) => {
                defs_in_order(&s.body, module, out);
                defs_in_order(&s.orelse, module, out);
            }
            _ => {}
        }
    }
}

/// The Python a version check is decided for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ForPython {
    /// 3.8 and every later one: decided when it is the same for all.
    AnyPython,
    /// The one the evaluator follows, `SIMULATED_MINOR`.
    Simulated,
}
use ForPython::{AnyPython, Simulated};

/// The evaluator follows CPython 3.13.
const SIMULATED_MINOR: i64 = 13;

fn statements_run<'a>(body: &'a [Stmt], module: &'a [Stmt], python: ForPython) -> Vec<&'a Stmt> {
    fn walk<'a>(stmts: &'a [Stmt], module: &'a [Stmt], python: ForPython, out: &mut Vec<&'a Stmt>) {
        for stmt in stmts {
            match stmt {
                Stmt::If(s) => match taken_branch(s, module, python) {
                    Some(Some(b)) => walk(b, module, python, out),
                    Some(None) => {}
                    None => out.push(stmt),
                },
                // `try: basestring` / `except NameError: basestring = str`:
                // the name is not a Python 3 builtin, so the handler runs.
                Stmt::Try(t) if py2_name_guard(t) => {
                    let ruff_python_ast::ExceptHandler::ExceptHandler(h) = &t.handlers[0];
                    walk(&h.body, module, python, out);
                    walk(&t.finalbody, module, python, out);
                }
                // `try: socket_map` / `except NameError: socket_map = {}`:
                // nothing before binds the name, so the handler runs.
                Stmt::Try(t) if unbound_name_probe(t, out, module) => {
                    let ruff_python_ast::ExceptHandler::ExceptHandler(h) = &t.handlers[0];
                    walk(&h.body, module, python, out);
                    walk(&t.finalbody, module, python, out);
                }
                Stmt::Try(t) if import_guard_succeeds(t, module) => {
                    walk(&t.body, module, python, out);
                    walk(&t.orelse, module, python, out);
                    walk(&t.finalbody, module, python, out);
                }
                _ => out.push(stmt),
            }
        }
    }
    let mut out = Vec::new();
    walk(body, module, python, &mut out);
    out
}

/// Python 2 builtins that do not exist in Python 3 (and that code rarely
/// defines or imports under the same name).
const PY2_ONLY_NAMES: &[&str] = &[
    "basestring",
    "unicode",
    "long",
    "xrange",
    "unichr",
    "raw_input",
    "execfile",
    "coerce",
];

/// `try:` whose first statement fails on a Python 2 builtin (`basestring`,
/// `text = unicode`, `range = xrange`, `unicode("")`), handled by `except
/// NameError` (or a bare `except`/`except Exception`): Python 3 runs the
/// first handler, and nothing after the failing statement.
fn py2_name_guard(t: &ruff_python_ast::StmtTry) -> bool {
    use ruff_python_ast::Expr;
    if t.handlers.is_empty() || t.is_star || t.body.is_empty() {
        return false;
    }
    fn py2(e: &Expr) -> bool {
        match e {
            Expr::Name(n) => PY2_ONLY_NAMES.contains(&n.id.as_str()),
            Expr::Call(c) => py2(&c.func),
            _ => false,
        }
    }
    let fails = match &t.body[0] {
        Stmt::Expr(e) => py2(&e.value),
        Stmt::Assign(a) => py2(&a.value),
        _ => false,
    };
    fails && catches_name_error(t)
}

/// The first handler of `t` catches `NameError` (or is bare, or catches
/// `Exception`/`BaseException`).
fn catches_name_error(t: &ruff_python_ast::StmtTry) -> bool {
    use ruff_python_ast::{ExceptHandler, Expr};
    let ExceptHandler::ExceptHandler(h) = &t.handlers[0];
    match h.type_.as_deref() {
        None => true,
        Some(Expr::Name(n)) => matches!(n.id.as_str(), "NameError" | "Exception" | "BaseException"),
        Some(Expr::Tuple(tu)) => tu
            .elts
            .iter()
            .any(|e| matches!(e, Expr::Name(n) if n.id.as_str() == "NameError")),
        _ => false,
    }
}

/// `try: name` (the whole body) with a first handler that catches
/// `NameError`, where `name` is no builtin, no statement run before
/// (`before`) binds it, and nothing in the module binds it otherwise
/// (`global name`, `globals()`, `exec`, a star import): reading it raises
/// `NameError`, so the handler runs.
fn unbound_name_probe(t: &ruff_python_ast::StmtTry, before: &[&Stmt], module: &[Stmt]) -> bool {
    use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
    use ruff_python_ast::{Expr, ExprContext};
    if t.handlers.is_empty() || t.is_star || !t.orelse.is_empty() {
        return false;
    }
    let [Stmt::Expr(e)] = t.body.as_slice() else {
        return false;
    };
    let Expr::Name(n) = &*e.value else {
        return false;
    };
    let name = n.id.as_str();
    if eval::PY_BUILTIN_NAMES.contains(&name)
        || (name.starts_with("__") && name.ends_with("__"))
        || !catches_name_error(t)
    {
        return false;
    }
    // Anything that may bind the name at import time.
    struct Binds<'n> {
        name: &'n str,
        nested: bool,
        found: bool,
    }
    impl<'a> Visitor<'a> for Binds<'_> {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            match stmt {
                Stmt::Global(g) if g.names.iter().any(|n| n.id.as_str() == self.name) => {
                    self.found = true;
                }
                Stmt::Import(i) => {
                    self.found |= !self.nested
                        && i.names.iter().any(|a| {
                            a.asname.as_ref().map_or_else(
                                || a.name.id.split('.').next().unwrap_or(""),
                                |n| n.id.as_str(),
                            ) == self.name
                        });
                }
                Stmt::ImportFrom(f) => {
                    self.found |= f.names.iter().any(|a| {
                        a.name.id.as_str() == "*"
                            || (!self.nested
                                && a.asname.as_ref().unwrap_or(&a.name).id.as_str() == self.name)
                    });
                }
                Stmt::FunctionDef(f) => {
                    self.found |= !self.nested && f.name.id.as_str() == self.name;
                    // Only `global name` counts inside a function.
                    let outer = std::mem::replace(&mut self.nested, true);
                    walk_stmt(self, stmt);
                    self.nested = outer;
                    return;
                }
                Stmt::ClassDef(c) => {
                    self.found |= !self.nested && c.name.id.as_str() == self.name;
                    let outer = std::mem::replace(&mut self.nested, true);
                    walk_stmt(self, stmt);
                    self.nested = outer;
                    return;
                }
                Stmt::Try(t) if !self.nested => {
                    for h in &t.handlers {
                        let ruff_python_ast::ExceptHandler::ExceptHandler(h) = h;
                        self.found |= h.name.as_ref().is_some_and(|n| n.id.as_str() == self.name);
                    }
                }
                Stmt::Match(_) if !self.nested => self.found = true,
                _ => {}
            }
            walk_stmt(self, stmt);
        }
        fn visit_expr(&mut self, expr: &'a Expr) {
            match expr {
                Expr::Name(n)
                    if !self.nested
                        && n.ctx == ExprContext::Store
                        && n.id.as_str() == self.name =>
                {
                    self.found = true;
                }
                Expr::Call(c)
                    if matches!(&*c.func, Expr::Name(f)
                        if matches!(f.id.as_str(), "globals" | "vars" | "locals" | "exec" | "eval" | "setattr")) =>
                {
                    self.found = true;
                }
                _ => {}
            }
            walk_expr(self, expr);
        }
    }
    // Bindings anywhere in the module: `global name` in a function, or a
    // dynamic binding.
    let mut v = Binds {
        name,
        nested: true,
        found: false,
    };
    for st in module {
        v.visit_stmt(st);
    }
    if v.found {
        return false;
    }
    // Module-level bindings run before the probe.
    v.nested = false;
    for st in before {
        v.visit_stmt(st);
    }
    !v.found
}

/// `try:` with only imports and simple assignments, handled by `except
/// ImportError` (or `ModuleNotFoundError`), whose imports cannot fail.
fn import_guard_succeeds(t: &ruff_python_ast::StmtTry, module: &[Stmt]) -> bool {
    use ruff_python_ast::{ExceptHandler, Expr};
    if t.handlers.is_empty() || t.is_star {
        return false;
    }
    let import_error = |e: &Expr| matches!(e, Expr::Name(n) if matches!(n.id.as_str(), "ImportError" | "ModuleNotFoundError"));
    let handles_import = t.handlers.iter().all(|h| {
        let ExceptHandler::ExceptHandler(h) = h;
        match h.type_.as_deref() {
            Some(Expr::Tuple(tu)) => tu.elts.iter().all(import_error),
            Some(e) => import_error(e),
            None => false,
        }
    });
    let stdlib = |name: &str| {
        let top = name.split('.').next().unwrap_or(name);
        stdlib_names::STDLIB_MODULES.contains(&top)
    };
    // Statements whose imports cannot fail, with the version checks among
    // them decided (`if sys.version_info >= (3, 11): import tomllib`).
    fn sure(
        stmts: &[Stmt],
        module: &[Stmt],
        stdlib: &dyn Fn(&str) -> bool,
        any_import: &mut bool,
    ) -> bool {
        for st in stmts {
            match st {
                Stmt::Import(i) => {
                    *any_import = true;
                    if !i.names.iter().all(|a| stdlib(a.name.id.as_str())) {
                        return false;
                    }
                }
                Stmt::ImportFrom(f) => {
                    *any_import = true;
                    let ok =
                        f.level > 0 || f.module.as_ref().is_some_and(|m| stdlib(m.id.as_str()));
                    if !ok || f.names.iter().any(|a| a.name.id.as_str() == "*") {
                        return false;
                    }
                }
                Stmt::If(s) => match taken_branch(s, module, AnyPython) {
                    Some(Some(b)) => {
                        if !sure(b, module, stdlib, any_import) {
                            return false;
                        }
                    }
                    Some(None) => {}
                    None => return false,
                },
                Stmt::Assign(_) | Stmt::AnnAssign(_) | Stmt::Pass(_) => {}
                _ => return false,
            }
        }
        true
    }
    let mut any_import = false;
    handles_import && sure(&t.body, module, &stdlib, &mut any_import) && any_import
}

/// The block of `s` that Python 3 runs when every test up to it is a
/// version check: `Some(Some(block))`, `Some(None)` when no branch runs,
/// `None` when a test is not decidable.
fn taken_branch<'a>(
    s: &'a ruff_python_ast::StmtIf,
    module: &[Stmt],
    python: ForPython,
) -> Option<Option<&'a [Stmt]>> {
    // `if __name__ == "__main__":` does not run when the module is imported.
    if let Some(main) = main_guard(&s.test) {
        if !main {
            return Some(Some(&s.body));
        }
        return match s.elif_else_clauses.first() {
            None => Some(None),
            Some(c) if c.test.is_none() => Some(Some(&c.body)),
            Some(_) => None,
        };
    }
    if version_truth_for(&s.test, module, 0, python)? {
        return Some(Some(&s.body));
    }
    for c in &s.elif_else_clauses {
        match &c.test {
            None => return Some(Some(&c.body)),
            Some(t) if version_truth_for(t, module, 0, python)? => return Some(Some(&c.body)),
            Some(_) => {}
        }
    }
    Some(None)
}

/// `Some(true)` for `__name__ == "__main__"`, `Some(false)` for
/// `__name__ != "__main__"` (either side first), `None` for anything else.
fn main_guard(e: &ruff_python_ast::Expr) -> Option<bool> {
    use ruff_python_ast::{CmpOp, Expr};
    let Expr::Compare(c) = e else { return None };
    let ([op], [left, right]) = (&*c.ops, &*c.operands) else {
        return None;
    };
    let is_name = |e: &Expr| matches!(e, Expr::Name(n) if n.id.as_str() == "__name__");
    let is_main = |e: &Expr| matches!(e, Expr::StringLiteral(s) if s.value.to_str() == "__main__");
    if !((is_name(left) && is_main(right)) || (is_main(left) && is_name(right))) {
        return None;
    }
    match op {
        CmpOp::Eq => Some(true),
        CmpOp::NotEq => Some(false),
        _ => None,
    }
}

/// Whether `e` is true on Python 3.8 or later, for the version checks
/// compatibility code uses; `None` for anything else.
pub(crate) fn version_truth(e: &ruff_python_ast::Expr, module: &[Stmt], depth: u8) -> Option<bool> {
    version_truth_for(e, module, depth, AnyPython)
}

/// `version_truth` for one Python.
fn version_truth_for(
    e: &ruff_python_ast::Expr,
    module: &[Stmt],
    depth: u8,
    python: ForPython,
) -> Option<bool> {
    use ruff_python_ast::{CmpOp, Expr, Number, UnaryOp};
    if depth > 4 {
        return None;
    }
    // The value a module-level name is bound to by its only assignment.
    fn bound_once<'m>(module: &'m [Stmt], name: &str) -> Option<&'m Expr> {
        let mut found = None;
        for st in module {
            if let Stmt::Assign(a) = st
                && let [Expr::Name(t)] = a.targets.as_slice()
                && t.id.as_str() == name
            {
                if found.is_some() {
                    return None;
                }
                found = Some(&*a.value);
            }
        }
        found
    }
    // `sys.version_info`, `version_info` imported from sys, or a module
    // name bound once to it (`py = sys.version_info`).
    fn is_version_info(e: &Expr, module: &[Stmt]) -> bool {
        fn direct(e: &Expr) -> bool {
            matches!(e, Expr::Attribute(a) if a.attr.as_str() == "version_info"
                && matches!(&*a.value, Expr::Name(n) if n.id.as_str() == "sys"))
        }
        match e {
            Expr::Name(n) => {
                let name = n.id.as_str();
                bound_once(module, name).is_some_and(direct)
                    || module.iter().any(|st| {
                        matches!(st, Stmt::ImportFrom(f)
                            if f.level == 0
                                && f.module.as_ref().is_some_and(|m| m.id.as_str() == "sys")
                                && f.names.iter().any(|a| a.name.id.as_str() == "version_info"
                                    && a.asname.as_ref().unwrap_or(&a.name).id.as_str() == name))
                    })
            }
            _ => direct(e),
        }
    }
    fn small_int(e: &Expr) -> Option<i64> {
        match e {
            Expr::NumberLiteral(n) => match &n.value {
                Number::Int(i) => i.as_i64(),
                _ => None,
            },
            _ => None,
        }
    }
    // How a version check reads the version: major only, or a tuple.
    enum Side {
        Major,
        Tuple,
    }
    // A string the interpreter reports: CPython on Linux, as the
    // evaluator assumes (`sys.platform`, `os.name`, ...).
    fn interpreter_str(e: &Expr) -> Option<&'static str> {
        let dotted = |e: &Expr| -> Option<String> {
            match e {
                Expr::Attribute(a) => match &*a.value {
                    Expr::Name(n) => Some(format!("{}.{}", n.id, a.attr)),
                    Expr::Attribute(b) => match &*b.value {
                        Expr::Name(n) => Some(format!("{}.{}.{}", n.id, b.attr, a.attr)),
                        _ => None,
                    },
                    _ => None,
                },
                Expr::Call(c) if c.arguments.args.is_empty() && c.arguments.keywords.is_empty() => {
                    match &*c.func {
                        Expr::Attribute(a) => match &*a.value {
                            Expr::Name(n) => Some(format!("{}.{}()", n.id, a.attr)),
                            _ => None,
                        },
                        _ => None,
                    }
                }
                _ => None,
            }
        };
        Some(match dotted(e)?.as_str() {
            "sys.platform" => "linux",
            "os.name" => "posix",
            "sys.implementation.name" => "cpython",
            "platform.python_implementation()" => "CPython",
            "platform.system()" => "Linux",
            _ => return None,
        })
    }
    fn str_lit(e: &Expr) -> Option<&str> {
        match e {
            Expr::StringLiteral(s) => Some(s.value.to_str()),
            _ => None,
        }
    }
    let truth = match e {
        Expr::UnaryOp(u) if u.op == UnaryOp::Not => {
            version_truth_for(&u.operand, module, depth + 1, python).map(|b| !b)
        }
        // Every operand decided (the value is then one of these bools).
        Expr::BoolOp(b) => {
            let values: Option<Vec<bool>> = b
                .values
                .iter()
                .map(|v| version_truth_for(v, module, depth + 1, python))
                .collect();
            let values = values?;
            Some(if b.op == ruff_python_ast::BoolOp::And {
                values.iter().all(|x| *x)
            } else {
                values.iter().any(|x| *x)
            })
        }
        // `hasattr(sys, "pypy_version_info")`: not on CPython.
        Expr::Call(c)
            if matches!(&*c.func, Expr::Name(n) if n.id.as_str() == "hasattr")
                && c.arguments.keywords.is_empty()
                && matches!(c.arguments.args.as_ref(),
                    [Expr::Name(m), a] if m.id.as_str() == "sys"
                        && str_lit(a) == Some("pypy_version_info")) =>
        {
            Some(false)
        }
        // `sys.platform.startswith("win")`.
        Expr::Call(c)
            if c.arguments.keywords.is_empty()
                && let Expr::Attribute(a) = &*c.func
                && a.attr.as_str() == "startswith"
                && let Some(s) = interpreter_str(&a.value)
                && let [arg] = c.arguments.args.as_ref()
                && let Some(prefix) = str_lit(arg) =>
        {
            Some(s.starts_with(prefix))
        }
        // `"__pypy__" in sys.builtin_module_names`.
        Expr::Compare(c)
            if c.ops.len() == 1
                && matches!(c.ops[0], CmpOp::In | CmpOp::NotIn)
                && str_lit(&c.operands[0]) == Some("__pypy__")
                && matches!(&c.operands[1], Expr::Attribute(a)
                    if a.attr.as_str() == "builtin_module_names") =>
        {
            Some(c.ops[0] == CmpOp::NotIn)
        }
        // `sys.platform == "win32"`, `os.name != "nt"`.
        Expr::Compare(c)
            if c.ops.len() == 1
                && matches!(
                    c.ops[0],
                    CmpOp::Eq | CmpOp::NotEq | CmpOp::In | CmpOp::NotIn
                )
                && interpreter_str(&c.operands[0]).is_some() =>
        {
            let s = interpreter_str(&c.operands[0])?;
            let hit = match (&c.ops[0], &c.operands[1]) {
                (CmpOp::Eq | CmpOp::NotEq, r) => s == str_lit(r)?,
                (_, Expr::Tuple(t)) => {
                    let items: Option<Vec<&str>> = t.elts.iter().map(str_lit).collect();
                    items?.contains(&s)
                }
                (_, Expr::List(t)) => {
                    let items: Option<Vec<&str>> = t.elts.iter().map(str_lit).collect();
                    items?.contains(&s)
                }
                _ => return None,
            };
            Some(if matches!(c.ops[0], CmpOp::Eq | CmpOp::In) {
                hit
            } else {
                !hit
            })
        }
        Expr::Attribute(a) if matches!(&*a.value, Expr::Name(n) if n.id.as_str() == "six") => {
            match a.attr.as_str() {
                "PY2" => Some(false),
                "PY3" => Some(true),
                _ => None,
            }
        }
        // A module constant bound once to a version check.
        Expr::Name(n) => version_truth_for(
            bound_once(module, n.id.as_str())?,
            module,
            depth + 1,
            python,
        ),
        // `sys.version_info >= (3, 8)`, with the version on either side,
        // or chained (`(2, 6) <= sys.version_info < (3,)`): every link
        // decided.
        Expr::Compare(c) => {
            let mut all = true;
            for (i, op) in c.ops.iter().enumerate() {
                let (left, right) = (&c.operands[i], &c.operands[i + 1]);
                all &= match version_side(left, module) {
                    Some(side) => version_compare(side, *op, right, python)?,
                    None => {
                        version_compare(version_side(right, module)?, flipped(*op)?, left, python)?
                    }
                };
            }
            Some(all)
        }
        _ => None,
    };
    // The version `e` reads, if it reads one.
    fn version_side(e: &Expr, module: &[Stmt]) -> Option<Side> {
        Some(match e {
            l if is_version_info(l, module) => Side::Tuple,
            // `sys.version_info[:2]`
            Expr::Subscript(s)
                if is_version_info(&s.value, module) && matches!(&*s.slice, Expr::Slice(_)) =>
            {
                Side::Tuple
            }
            Expr::Subscript(s)
                if is_version_info(&s.value, module) && small_int(&s.slice) == Some(0) =>
            {
                Side::Major
            }
            Expr::Attribute(a)
                if a.attr.as_str() == "major" && is_version_info(&a.value, module) =>
            {
                Side::Major
            }
            _ => return None,
        })
    }
    // `a < b` as `b > a`.
    fn flipped(op: CmpOp) -> Option<CmpOp> {
        Some(match op {
            CmpOp::Lt => CmpOp::Gt,
            CmpOp::LtE => CmpOp::GtE,
            CmpOp::Gt => CmpOp::Lt,
            CmpOp::GtE => CmpOp::LtE,
            CmpOp::Eq | CmpOp::NotEq => op,
            _ => return None,
        })
    }
    // The version of Python 3.8 or later against `right`.
    fn version_compare(side: Side, op: CmpOp, right: &Expr, python: ForPython) -> Option<bool> {
        let ord = match side {
            Side::Major => 3i64.cmp(&small_int(right)?),
            Side::Tuple => {
                let Expr::Tuple(t) = right else { return None };
                let parts: Option<Vec<i64>> = t.elts.iter().map(small_int).collect();
                match parts?.as_slice() {
                    // (3, x, ...) is greater than (3,).
                    [3] => std::cmp::Ordering::Greater,
                    [major] => 3.cmp(major),
                    [3, minor, rest @ ..] if python == Simulated => {
                        // (3, 13, x, ...) against (3, 13) is greater, and
                        // against (3, 13, y) not known.
                        match SIMULATED_MINOR.cmp(minor) {
                            std::cmp::Ordering::Equal if rest.is_empty() => {
                                std::cmp::Ordering::Greater
                            }
                            std::cmp::Ordering::Equal => return None,
                            o => o,
                        }
                    }
                    [3, minor] if *minor <= 8 => {
                        // 3.8+ against (3, m): greater, or equal only
                        // at 3.m itself, which a tuple prefix never is.
                        if *minor < 8 {
                            std::cmp::Ordering::Greater
                        } else {
                            return None;
                        }
                    }
                    [major, _] if *major != 3 => 3.cmp(major),
                    _ => return None,
                }
            }
        };
        use std::cmp::Ordering::*;
        Some(match (op, ord) {
            (CmpOp::Eq, o) => o == Equal,
            (CmpOp::NotEq, o) => o != Equal,
            (CmpOp::Lt, o) => o == Less,
            (CmpOp::LtE, o) => o != Greater,
            (CmpOp::Gt, o) => o == Greater,
            (CmpOp::GtE, o) => o != Less,
            _ => return None,
        })
    }
    truth
}

/// A value a module-level test computes from the environment and the
/// platform (`import_env_truth`).
#[derive(Clone, Debug, PartialEq)]
enum EnvLit {
    None,
    Bool(bool),
    Int(i64),
    Str(String),
}

impl EnvLit {
    fn truthy(&self) -> bool {
        match self {
            EnvLit::None => false,
            EnvLit::Bool(b) => *b,
            EnvLit::Int(i) => *i != 0,
            EnvLit::Str(s) => !s.is_empty(),
        }
    }
}

/// Whether a module-level test is true when the program runs on Linux with
/// the environment variables it reads unset (`if os.getenv("DEBUG"):`,
/// `if int(os.environ.get("X", "0")) > 0:`, `if sys.platform == "win32":`).
/// `None` for a test that reads anything else.
pub(crate) fn import_env_truth(e: &ruff_python_ast::Expr) -> Option<bool> {
    let mut reads = false;
    let v = env_value(e, &mut reads, 0)?;
    reads.then(|| v.truthy())
}

fn env_value(e: &ruff_python_ast::Expr, reads: &mut bool, depth: u8) -> Option<EnvLit> {
    use ruff_python_ast::{BoolOp, CmpOp, Expr, Number, UnaryOp};
    if depth > 8 {
        return None;
    }
    let path = |e: &Expr| -> Option<String> {
        let mut parts = Vec::new();
        let mut cur = e;
        loop {
            match cur {
                Expr::Attribute(a) => {
                    parts.push(a.attr.as_str().to_owned());
                    cur = &a.value;
                }
                Expr::Name(n) => {
                    parts.push(n.id.as_str().to_owned());
                    break;
                }
                _ => return None,
            }
        }
        parts.reverse();
        Some(parts.join("."))
    };
    let lit = |e: &Expr| -> Option<EnvLit> {
        Some(match e {
            Expr::NoneLiteral(_) => EnvLit::None,
            Expr::BooleanLiteral(b) => EnvLit::Bool(b.value),
            Expr::StringLiteral(s) => EnvLit::Str(s.value.to_str().to_owned()),
            Expr::NumberLiteral(n) => match &n.value {
                Number::Int(i) => EnvLit::Int(i.as_i64()?),
                _ => return None,
            },
            _ => return None,
        })
    };
    if let Some(v) = lit(e) {
        return Some(v);
    }
    let sub = |e: &Expr, reads: &mut bool| env_value(e, reads, depth + 1);
    match e {
        Expr::Attribute(_) => match path(e)?.as_str() {
            "sys.platform" => {
                *reads = true;
                Some(EnvLit::Str("linux".into()))
            }
            "os.name" => {
                *reads = true;
                Some(EnvLit::Str("posix".into()))
            }
            _ => None,
        },
        Expr::Call(c) => {
            let args = &c.arguments.args;
            let kw = &c.arguments.keywords;
            if let Expr::Attribute(a) = c.func.as_ref() {
                let method = a.attr.as_str();
                let receiver = path(&a.value);
                if matches!(method, "get" | "getenv")
                    && matches!(receiver.as_deref(), Some("os.environ" | "os"))
                {
                    // os.environ.get(NAME[, default]) / os.getenv(NAME[, default])
                    if !matches!(args.first(), Some(Expr::StringLiteral(_))) || args.len() > 2 {
                        return None;
                    }
                    let default = match (args.get(1), kw.as_ref()) {
                        (Some(d), []) => lit(d)?,
                        (None, [k]) if k.arg.as_ref().is_some_and(|n| n.as_str() == "default") => {
                            lit(&k.value)?
                        }
                        (None, []) => EnvLit::None,
                        _ => return None,
                    };
                    *reads = true;
                    return Some(default);
                }
                if receiver.as_deref() == Some("platform") && method == "system" && args.is_empty()
                {
                    *reads = true;
                    return Some(EnvLit::Str("Linux".into()));
                }
                if !kw.is_empty() {
                    return None;
                }
                let EnvLit::Str(s) = sub(&a.value, reads)? else {
                    return None;
                };
                return match (method, args.as_slice()) {
                    ("lower", []) => Some(EnvLit::Str(s.to_lowercase())),
                    ("upper", []) => Some(EnvLit::Str(s.to_uppercase())),
                    ("strip", []) => Some(EnvLit::Str(s.trim().to_owned())),
                    ("startswith" | "endswith", [x]) => {
                        let EnvLit::Str(x) = sub(x, reads)? else {
                            return None;
                        };
                        Some(EnvLit::Bool(if method == "startswith" {
                            s.starts_with(&x)
                        } else {
                            s.ends_with(&x)
                        }))
                    }
                    _ => None,
                };
            }
            let Expr::Name(n) = c.func.as_ref() else {
                return None;
            };
            let ([x], []) = (args.as_ref(), kw.as_ref()) else {
                return None;
            };
            let v = sub(x, reads)?;
            match (n.id.as_str(), v) {
                ("bool", v) => Some(EnvLit::Bool(v.truthy())),
                ("int", EnvLit::Int(i)) => Some(EnvLit::Int(i)),
                ("int", EnvLit::Bool(b)) => Some(EnvLit::Int(i64::from(b))),
                ("int", EnvLit::Str(s)) => s.trim().parse().ok().map(EnvLit::Int),
                ("str", EnvLit::Str(s)) => Some(EnvLit::Str(s)),
                _ => None,
            }
        }
        Expr::UnaryOp(u) if u.op == UnaryOp::Not => {
            Some(EnvLit::Bool(!sub(&u.operand, reads)?.truthy()))
        }
        Expr::BoolOp(b) => {
            let mut last = None;
            for v in &b.values {
                let x = sub(v, reads)?;
                let stop = match b.op {
                    BoolOp::And => !x.truthy(),
                    BoolOp::Or => x.truthy(),
                };
                last = Some(x);
                if stop {
                    break;
                }
            }
            last
        }
        Expr::Compare(c) => {
            let mut left = sub(&c.operands[0], reads)?;
            for (op, right) in c.ops.iter().zip(c.operands[1..].iter()) {
                // `"NAME" in os.environ`: not when it is unset.
                if matches!(op, CmpOp::In | CmpOp::NotIn)
                    && path(right).as_deref() == Some("os.environ")
                    && matches!(left, EnvLit::Str(_))
                {
                    *reads = true;
                    if matches!(op, CmpOp::NotIn) {
                        return Some(EnvLit::Bool(true));
                    }
                    return Some(EnvLit::Bool(false));
                }
                let ok = if matches!(op, CmpOp::In | CmpOp::NotIn) {
                    let items: Vec<EnvLit> = match right {
                        Expr::Tuple(t) => t
                            .elts
                            .iter()
                            .map(|x| sub(x, reads))
                            .collect::<Option<_>>()?,
                        Expr::List(t) => t
                            .elts
                            .iter()
                            .map(|x| sub(x, reads))
                            .collect::<Option<_>>()?,
                        Expr::Set(t) => t
                            .elts
                            .iter()
                            .map(|x| sub(x, reads))
                            .collect::<Option<_>>()?,
                        _ => return None,
                    };
                    matches!(op, CmpOp::In) == items.contains(&left)
                } else {
                    let r = sub(right, reads)?;
                    let order = match (&left, &r) {
                        (EnvLit::Int(a), EnvLit::Int(b)) => Some(a.cmp(b)),
                        (EnvLit::Str(a), EnvLit::Str(b)) => Some(a.cmp(b)),
                        _ => None,
                    };
                    match op {
                        CmpOp::Eq => left == r,
                        CmpOp::NotEq => left != r,
                        CmpOp::Is => left == EnvLit::None && r == EnvLit::None,
                        CmpOp::IsNot => !(left == EnvLit::None && r == EnvLit::None),
                        CmpOp::Lt => order? == std::cmp::Ordering::Less,
                        CmpOp::LtE => order? != std::cmp::Ordering::Greater,
                        CmpOp::Gt => order? == std::cmp::Ordering::Greater,
                        CmpOp::GtE => order? != std::cmp::Ordering::Less,
                        _ => return None,
                    }
                };
                if !ok {
                    return Some(EnvLit::Bool(false));
                }
                left = sub(right, reads).unwrap_or(EnvLit::None);
            }
            Some(EnvLit::Bool(true))
        }
        _ => None,
    }
}

/// Whether `def` is a `typing.overload` stub: `@overload` or
/// `@typing.overload` where the module imports that name from `typing` or
/// `typing_extensions`. Python replaces such a declaration by the
/// definition that follows it, and calling one that has no implementation
/// raises `NotImplementedError`.
fn is_overload_stub(def: &ruff_python_ast::StmtFunctionDef, module_body: &[Stmt]) -> bool {
    use ruff_python_ast::Expr;
    fn imported(body: &[Stmt], found: &dyn Fn(&Stmt) -> bool) -> bool {
        body.iter().any(|s| match s {
            Stmt::Import(_) | Stmt::ImportFrom(_) => found(s),
            Stmt::If(i) => {
                imported(&i.body, found)
                    || i.elif_else_clauses.iter().any(|c| imported(&c.body, found))
            }
            Stmt::Try(t) => {
                imported(&t.body, found)
                    || imported(&t.orelse, found)
                    || imported(&t.finalbody, found)
                    || t.handlers.iter().any(|h| {
                        let ruff_python_ast::ExceptHandler::ExceptHandler(h) = h;
                        imported(&h.body, found)
                    })
            }
            _ => false,
        })
    }
    let typing = |m: &str| matches!(m, "typing" | "typing_extensions");
    def.decorator_list.iter().any(|d| match &d.expression {
        Expr::Name(n) if n.id.as_str() == "overload" => imported(module_body, &|s| {
            matches!(s, Stmt::ImportFrom(i)
            if i.level == 0
                && i.module.as_ref().is_some_and(|m| typing(m.id.as_str()))
                && i.names.iter().any(|a| {
                    a.name.id.as_str() == "overload"
                        && a.asname.as_ref().is_none_or(|n| n.id.as_str() == "overload")
                }))
        }),
        Expr::Attribute(a) if a.attr.id.as_str() == "overload" => match a.value.as_ref() {
            Expr::Name(m) => imported(module_body, &|s| {
                matches!(s, Stmt::Import(i)
                if i.names.iter().any(|a| {
                    typing(a.name.id.as_str())
                        && a.asname.as_ref().map_or(a.name.id.as_str(), |n| n.id.as_str())
                            == m.id.as_str()
                }))
            }),
            _ => false,
        },
        _ => false,
    })
}

fn unique(base: &str, seen: &mut HashMap<String, u32>) -> String {
    let n = seen.entry(base.to_owned()).or_insert(0);
    *n += 1;
    if *n == 1 {
        base.to_owned()
    } else {
        format!("{base}#{n}")
    }
}

/// A copy of `stmt` without function and class definitions, also inside
/// compound statements: those are separate symbols with their own status.
/// A 128-bit hash of statements' syntax without positions, comments or
/// formatting (`ComparableStmt`): two hashes with different keys, so that
/// two different definitions read the same only with a chance of 2^-128.
fn syntax_hash<'a>(stmts: impl IntoIterator<Item = &'a Stmt>) -> u128 {
    use std::hash::{Hash, Hasher};
    let (mut a, mut b) = (
        std::hash::DefaultHasher::new(),
        std::hash::DefaultHasher::new(),
    );
    b.write_u8(0xa5);
    let mut n = 0usize;
    for s in stmts {
        let key = ruff_python_ast::comparable::ComparableStmt::from(s);
        key.hash(&mut a);
        key.hash(&mut b);
        n += 1;
    }
    a.write_usize(n);
    b.write_usize(n);
    (u128::from(a.finish()) << 64) | u128::from(b.finish())
}

/// A hash of source text (see `Callable::text`).
fn text_hash(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::hash::DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

fn strip_defs(stmt: &Stmt) -> Option<Stmt> {
    fn block(body: &[Stmt]) -> Vec<Stmt> {
        body.iter().filter_map(strip_defs).collect()
    }
    let mut s = stmt.clone();
    match &mut s {
        Stmt::FunctionDef(_) | Stmt::ClassDef(_) => return None,
        Stmt::If(x) => {
            x.body = block(&x.body).into();
            for c in &mut x.elif_else_clauses {
                c.body = block(&c.body).into();
            }
        }
        Stmt::Try(x) => {
            x.body = block(&x.body).into();
            x.orelse = block(&x.orelse).into();
            x.finalbody = block(&x.finalbody).into();
            for h in &mut x.handlers {
                let ruff_python_ast::ExceptHandler::ExceptHandler(h) = h;
                h.body = block(&h.body).into();
            }
        }
        Stmt::With(x) => x.body = block(&x.body).into(),
        Stmt::For(x) => {
            x.body = block(&x.body).into();
            x.orelse = block(&x.orelse).into();
        }
        Stmt::While(x) => {
            x.body = block(&x.body).into();
            x.orelse = block(&x.orelse).into();
        }
        _ => {}
    }
    Some(s)
}

/// Ranges of all function and class definitions inside `stmt` (or `stmt`
/// itself), not descending into the definitions.
fn def_ranges(stmt: &Stmt, out: &mut Vec<TextRange>) {
    let blocks: Vec<&[Stmt]> = match stmt {
        Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {
            out.push(stmt.range());
            return;
        }
        Stmt::If(x) => std::iter::once(x.body.as_slice())
            .chain(x.elif_else_clauses.iter().map(|c| c.body.as_slice()))
            .collect(),
        Stmt::Try(x) => {
            let mut v = vec![
                x.body.as_slice(),
                x.orelse.as_slice(),
                x.finalbody.as_slice(),
            ];
            for h in &x.handlers {
                let ruff_python_ast::ExceptHandler::ExceptHandler(h) = h;
                v.push(&h.body);
            }
            v
        }
        Stmt::With(x) => vec![x.body.as_slice()],
        Stmt::For(x) => vec![x.body.as_slice(), x.orelse.as_slice()],
        Stmt::While(x) => vec![x.body.as_slice(), x.orelse.as_slice()],
        _ => vec![],
    };
    for b in blocks {
        for s in b {
            def_ranges(s, out);
        }
    }
}

/// Source text of a scope's own code: the header (classes) plus every body
/// statement with nested definitions cut out.
fn own_text(
    module: &ParsedModule,
    body: &[Stmt],
    header: Option<TextRange>,
    whole: TextRange,
) -> String {
    let mut text = String::new();
    if let Some(h) = header {
        let header_end = body.first().map_or(whole.end(), |s| s.range().start());
        text.push_str(&module.text[TextRange::new(h.start(), header_end)]);
    }
    for s in body {
        let mut cut = Vec::new();
        def_ranges(s, &mut cut);
        let mut cursor = s.range().start();
        for r in cut {
            if r.start() > cursor {
                text.push_str(&module.text[TextRange::new(cursor, r.start())]);
            }
            cursor = cursor.max(r.end());
        }
        if s.range().end() > cursor {
            text.push_str(&module.text[TextRange::new(cursor, s.range().end())]);
        }
        text.push('\n');
    }
    text
}

/// Find the def statement for a scope, by index path or (for defs inside
/// compound statements) by matching body range.
fn scope_root<'a>(module: &'a ModModule, scope: &Scope) -> Option<AnyNodeRef<'a>> {
    if !scope.stmt_path.contains(&usize::MAX) {
        let mut body: &[Stmt] = &module.body;
        let mut node: Option<&Stmt> = None;
        for &i in &scope.stmt_path {
            let stmt = body.get(i)?;
            node = Some(stmt);
            body = match stmt {
                Stmt::FunctionDef(f) => &f.body,
                Stmt::ClassDef(c) => &c.body,
                _ => &[],
            };
        }
        return node.map(AnyNodeRef::from);
    }
    struct Finder<'a> {
        target: TextRange,
        found: Option<AnyNodeRef<'a>>,
    }
    impl<'a> ruff_python_ast::visitor::source_order::SourceOrderVisitor<'a> for Finder<'a> {
        fn enter_node(
            &mut self,
            node: AnyNodeRef<'a>,
        ) -> ruff_python_ast::visitor::source_order::TraversalSignal {
            use ruff_python_ast::visitor::source_order::TraversalSignal;
            if self.found.is_some() || !node.range().contains_range(self.target) {
                return TraversalSignal::Skip;
            }
            let body = match node {
                AnyNodeRef::StmtFunctionDef(f) => Some(body_range(&f.body, f.range)),
                AnyNodeRef::StmtClassDef(c) => Some(body_range(&c.body, c.range)),
                _ => None,
            };
            if body == Some(self.target) {
                self.found = Some(node);
                return TraversalSignal::Skip;
            }
            TraversalSignal::Traverse
        }
    }
    let mut finder = Finder {
        target: scope.body,
        found: None,
    };
    AnyNodeRef::from(module).visit_source_order(&mut finder);
    finder.found
}

/// `module:line:col#end_line:end_col` with an optional `#n` suffix.
/// Module name, start and end positions of a PyCG site.
type Site = (String, (u64, u64), (u64, u64));

fn parse_site(site: &str) -> Option<Site> {
    let base = match site.rsplit_once('#') {
        Some((rest, n))
            if n.bytes().all(|b| b.is_ascii_digit()) && rest.matches('#').count() == 1 =>
        {
            rest
        }
        _ => site,
    };
    let (rest, end_col) = base.rsplit_once(':')?;
    let (rest, end_line) = rest.rsplit_once('#')?;
    let (rest, col) = rest.rsplit_once(':')?;
    let (module, line) = rest.rsplit_once(':')?;
    Some((
        module.to_owned(),
        (line.parse().ok()?, col.parse().ok()?),
        (end_line.parse().ok()?, end_col.parse().ok()?),
    ))
}

#[cfg(feature = "cli")]
fn role_text(parts: &[RolePart]) -> String {
    parts
        .iter()
        .map(|p| match p {
            RolePart::Text(t) => t.clone(),
            RolePart::Flag(b) => {
                if *b {
                    "t".into()
                } else {
                    "f".into()
                }
            }
            RolePart::Number(n) => n.to_string(),
            RolePart::Parts(inner) => format!("({})", role_text(inner)),
        })
        .collect::<Vec<_>>()
        .join(":")
}

#[cfg(feature = "cli")]
fn construct_name(c: &Construct) -> String {
    match c {
        Construct::Call => "call".into(),
        Construct::Decorator => "decorator".into(),
        Construct::Role(parts) => format!("implicit:{}", role_text(parts)),
    }
}

/// Give a PyCG site its callsite id; if another site already holds the same
/// id, append the first free ordinal. PyCG output order is canonical, so the
/// assignment is deterministic.
fn claim(owners: &mut HashMap<String, String>, id: String, site: &str) -> String {
    let mut candidate = id.clone();
    let mut n = 1;
    loop {
        match owners.get(&candidate) {
            None => {
                owners.insert(candidate.clone(), site.to_owned());
                return candidate;
            }
            Some(owner) if owner == site => return candidate,
            Some(_) => {
                n += 1;
                candidate = format!("{id}#{n}");
            }
        }
    }
}

fn diag(
    code: &'static str,
    severity: Severity,
    message: String,
    side: Side,
    path: Option<String>,
) -> Diagnostic {
    Diagnostic {
        code,
        severity,
        message,
        snapshot: Some(side.name()),
        path,
    }
}

/// A nesting limit checked on source text before it is parsed.
///
/// The parser recurses per nested bracket and prefix operator, and every
/// pass after it (cloning statements for fingerprints, the flow, enum and
/// mutation visitors, the evaluator, dropping the tree) recurses per level
/// of the syntax tree. A file under the size limit can nest hundreds of
/// thousands of levels (`((((x))))`, `x + x + ...`, `x.a.a.a`, `----x`),
/// which overflowed the stack and aborted the whole run. The check reads the
/// token stream in a loop, so it needs no stack itself and also covers text
/// that the parser would reject while recursing.
pub mod nesting {
    use ruff_python_ast::token::TokenKind;
    use ruff_python_parser::{Mode, lexer};

    /// Deepest nesting accepted, counted as described at [`within_limit`].
    ///
    /// CPython itself refuses more than 200 nested brackets ("too many
    /// nested parentheses") and more than 100 indentation levels, so no
    /// program that runs is refused for its brackets or blocks. Operator
    /// chains count against the same limit; CPython accepts a few thousand
    /// there, so a source with more than 200 chained operators in one
    /// expression is skipped although Python would run it.
    ///
    /// The number is bounded by the evaluator, which needs about 4 KB of
    /// stack per level and repeats that for every active simulated call (up
    /// to 200 with a scenario's `max_depth`): measured, 199 nested calls of
    /// a function that recurses 200 deep need 155 MB, a third of the
    /// analysis thread's stack. The parser and the static passes need under
    /// 2 KB per level.
    pub const MAX_NESTING: u32 = 200;

    /// One bracket pair, or the statement outside all brackets.
    #[derive(Default)]
    struct Group {
        /// Nesting tokens in the current comma-separated element.
        ops: u32,
        /// Nesting tokens whose operand runs past commas (`yield a, b`).
        kept: u32,
        /// Deepest content of a bracket closed in the current element.
        inner: u32,
        /// Deepest element finished so far.
        deepest: u32,
        /// `lambda` parameter lists still open. Until its `:` a lambda is
        /// not over at a comma, and the parser goes on to its body even
        /// past a `;` or the end of the line when the `:` is missing.
        lambda_params: u32,
    }

    impl Group {
        /// Ends the current element; returns what it added to the path.
        fn end_element(&mut self) -> u32 {
            self.deepest = self.deepest.max(self.kept + self.ops + self.inner);
            self.inner = 0;
            std::mem::take(&mut self.ops)
        }
    }

    /// Whether `source` nests at most [`MAX_NESTING`] levels.
    ///
    /// The count is an upper bound of the depth of the syntax tree, up to a
    /// small constant factor: one level per enclosing block, per enclosing
    /// bracket, and per operator or prefix keyword in the same
    /// comma-separated element of each enclosing bracket (a chain such as
    /// `a + b + c` or `a.b.c` nests once per operator). Elements of a list,
    /// call or tuple are siblings, so the count restarts at each comma.
    /// `and`, `or` and comparisons are not counted: their chains are flat in
    /// the tree and the parser reads them in a loop.
    pub fn within_limit(source: &str) -> bool {
        !exceeds(source, MAX_NESTING)
    }

    /// Parses `text` as one expression; `None` when it is not one or nests
    /// more than [`MAX_NESTING`] levels.
    ///
    /// Text that the repository controls (a string annotation, the text of a
    /// default value, a decorator argument) is parsed this way, so a deeply
    /// nested string is skipped like a deeply nested file.
    pub fn parse_expression(
        text: &str,
    ) -> Option<ruff_python_parser::Parsed<ruff_python_ast::ModExpression>> {
        if !within_limit(text) {
            return None;
        }
        ruff_python_parser::parse_expression(text).ok()
    }

    fn exceeds(source: &str, max: u32) -> bool {
        let mut lexer = lexer::lex(source, Mode::Module);
        let mut groups = vec![Group::default()];
        let mut indent = 0u32;
        // Indentation plus the nesting tokens of every open element.
        let mut path = 0u32;
        // Tokens are at least one byte, except a dedent or the newline the
        // lexer adds at the end, which are fewer than the bytes. The bound
        // only guards against a lexer that stops making progress.
        for _ in 0..source.len().saturating_mul(2).saturating_add(16) {
            let kind = lexer.next_token();
            let open = groups.len() - 1;
            let statement_lambda_params = groups[0].lambda_params;
            let top = &mut groups[open];
            match kind {
                TokenKind::EndOfFile => return false,
                TokenKind::Lpar | TokenKind::Lsqb | TokenKind::Lbrace => {
                    // A bracket nests its content one level below the
                    // element it is in (a call, a subscript, a display).
                    top.ops += 1;
                    path += 1;
                    groups.push(Group::default());
                }
                TokenKind::Rpar | TokenKind::Rsqb | TokenKind::Rbrace if open > 0 => {
                    path -= top.end_element() + top.kept;
                    let deepest = top.deepest;
                    groups.pop();
                    let outer = &mut groups[open - 1];
                    outer.inner = outer.inner.max(deepest);
                }
                TokenKind::Comma if top.lambda_params == 0 => path -= top.end_element(),
                // A statement ends: nothing but blocks spans it. (The lexer
                // gives a newline inside brackets another kind.)
                TokenKind::Newline if statement_lambda_params == 0 => {
                    groups.truncate(1);
                    groups[0] = Group::default();
                    path = indent;
                }
                TokenKind::Semi if open == 0 && top.lambda_params == 0 => {
                    *top = Group::default();
                    path = indent;
                }
                TokenKind::Indent => {
                    indent += 1;
                    path += 1;
                }
                TokenKind::Dedent if indent > 0 => {
                    indent -= 1;
                    path = path.saturating_sub(1);
                }
                TokenKind::Colon => top.lambda_params = top.lambda_params.saturating_sub(1),
                TokenKind::Lambda => {
                    top.lambda_params += 1;
                    top.ops += 1;
                    path += 1;
                }
                TokenKind::Yield => {
                    top.kept += 1;
                    path += 1;
                }
                // Operators and keywords that nest their operand: binary and
                // unary operators, attribute access, and the prefixes the
                // parser follows by recursion (also in text it rejects, such
                // as `async async async`).
                TokenKind::Plus
                | TokenKind::Minus
                | TokenKind::Star
                | TokenKind::Slash
                | TokenKind::DoubleSlash
                | TokenKind::Percent
                | TokenKind::At
                | TokenKind::DoubleStar
                | TokenKind::LeftShift
                | TokenKind::RightShift
                | TokenKind::Amper
                | TokenKind::Vbar
                | TokenKind::CircumFlex
                | TokenKind::Tilde
                | TokenKind::Dot
                | TokenKind::ColonEqual
                | TokenKind::Not
                | TokenKind::Await
                | TokenKind::Async
                | TokenKind::If => {
                    top.ops += 1;
                    path += 1;
                }
                _ => {}
            }
            if path + groups[groups.len() - 1].inner > max {
                return true;
            }
        }
        true
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// The count for a source: the smallest limit it passes.
        fn nesting(source: &str) -> u32 {
            let (mut refused, mut passed) = (0, 100_000);
            assert!(!exceeds(source, passed));
            if !exceeds(source, 0) {
                return 0;
            }
            while passed - refused > 1 {
                let middle = refused + (passed - refused) / 2;
                if exceeds(source, middle) {
                    refused = middle;
                } else {
                    passed = middle;
                }
            }
            passed
        }

        #[test]
        fn ordinary_code_is_shallow() {
            assert_eq!(nesting("x = 1\n"), 0);
            assert_eq!(nesting("x = a + b\n"), 1);
            assert_eq!(nesting("x = f(a, b)\n"), 1);
            assert_eq!(nesting("x = f(a.b, c.d, e.f.g)\n"), 3);
            // A block, a call and an operator in an argument.
            assert_eq!(nesting("def f(x):\n    return g(x + 1, 2)\n"), 3);
            // Two blocks and a call; the count starts again after them.
            let nested = "def f():\n    if x:\n        return g(1)\n";
            assert_eq!(nesting(nested), 3);
            assert_eq!(nesting(&format!("{nested}y = [0]\n{nested}")), 3);
        }

        #[test]
        fn siblings_do_not_add_up() {
            let list = format!("x = [{}]\n", "a.b, ".repeat(5_000));
            assert_eq!(nesting(&list), 2);
            let lines = "x = a.b + c\n".repeat(5_000);
            assert_eq!(nesting(&lines), 2);
            let statements = format!("x = a.b + c{}\n", "; x = a.b + c".repeat(5_000));
            assert_eq!(nesting(&statements), 2);
            let calls = format!("x = [{}]\n", "f(a)(b)[c], ".repeat(5_000));
            assert_eq!(nesting(&calls), 4);
            // Flat in the tree, and read by the parser in a loop.
            assert_eq!(nesting(&format!("x = {}a\n", "a or ".repeat(5_000))), 0);
            assert_eq!(nesting(&format!("x = {}a\n", "a < ".repeat(5_000))), 0);
            assert_eq!(nesting(&format!("x = ({}'a')\n", "'a' ".repeat(5_000))), 1);
            let elifs = format!("if a:\n    pass\n{}", "elif a:\n    pass\n".repeat(5_000));
            assert_eq!(nesting(&elifs), 1);
        }

        #[test]
        fn every_deep_shape_is_counted() {
            let n = 1_000;
            let shapes = [
                format!("x = {}a{}\n", "(".repeat(n), ")".repeat(n)),
                format!("x = {}a{}\n", "[".repeat(n), "]".repeat(n)),
                format!("x = {}a{}\n", "{".repeat(n), "}".repeat(n)),
                format!("x = {}a{}\n", "f(".repeat(n), ")".repeat(n)),
                format!("x = a{}\n", "[0]".repeat(n)),
                format!("x = a{}\n", "()".repeat(n)),
                format!("x = a{}\n", ".b".repeat(n)),
                format!("x = {}1\n", "a + ".repeat(n)),
                format!("x = {}1\n", "a ** ".repeat(n)),
                format!("x = {}a\n", "-".repeat(n)),
                format!("x = {}a\n", "not ".repeat(n)),
                format!("x = {}a\n", "await ".repeat(n)),
                format!("x = {}a\n", "lambda: ".repeat(n)),
                format!("x = {}a\n", "lambda b, c: ".repeat(n)),
                format!("x = {}a\n", "lambda b=1, *c: ".repeat(n)),
                format!("x = {}1\n", "a if b else ".repeat(n)),
                format!("x = [{}a{}]\n", "*[".repeat(n), "]".repeat(n)),
                format!("x = {}a{}\n", "f\"{".repeat(n), "}\"".repeat(n)),
                format!("x = {}0{}\n", "(0, ".repeat(n), ")".repeat(n)),
                format!("{}def f(): pass\n", "async ".repeat(n)),
                // Text the parser rejects still makes it recurse.
                format!("x = {}a\n", "(".repeat(n)),
                format!("x = {}\n", "[-".repeat(n)),
            ];
            for source in &shapes {
                let head: String = source.chars().take(24).collect();
                assert!(nesting(source) >= n as u32, "{head}");
                assert!(!within_limit(source), "{head}");
            }
            let mut blocks = String::new();
            for depth in 0..n {
                blocks.push_str(&format!("{}if a:\n", " ".repeat(depth)));
            }
            blocks.push_str(&format!("{}pass\n", " ".repeat(n)));
            assert_eq!(nesting(&blocks), n as u32);
        }

        #[test]
        fn depth_adds_across_brackets() {
            // 100 brackets, each holding a chain of 4 operators before the
            // next bracket: the inner brackets are below those operators.
            let source = format!(
                "x = {}a{}\n",
                "(a + a + a + a + ".repeat(100),
                ")".repeat(100)
            );
            assert_eq!(nesting(&source), 500);
            // The same operators after each bracket closes: still above it.
            let source = format!(
                "x = {}a{}\n",
                "(".repeat(100),
                " + a + a + a + a)".repeat(100)
            );
            assert_eq!(nesting(&source), 500);
        }

        #[test]
        fn the_limit_is_inclusive() {
            let parens = |n: usize| format!("x = {}a{}\n", "(".repeat(n), ")".repeat(n));
            assert!(within_limit(&parens(MAX_NESTING as usize)));
            assert!(!within_limit(&parens(MAX_NESTING as usize + 1)));
        }

        #[test]
        fn broken_text_is_checked_without_a_panic() {
            for source in [
                "",
                ")))]]]}}}",
                "x = (\n",
                "x = '''unterminated",
                "x = f'{a",
                "\tif x:\n  y\n z\n",
                "lambda lambda lambda , , , : : :",
                "\u{0}\u{feff}$?`",
            ] {
                assert!(within_limit(source), "{source:?}");
            }
        }

        /// Depth of the tree the parser builds, counted in nodes.
        fn tree_depth(source: &str) -> usize {
            use ruff_python_ast::AnyNodeRef;
            use ruff_python_ast::visitor::source_order::{SourceOrderVisitor, TraversalSignal};
            #[derive(Default)]
            struct Depth {
                now: usize,
                deepest: usize,
            }
            impl<'a> SourceOrderVisitor<'a> for Depth {
                fn enter_node(&mut self, _: AnyNodeRef<'a>) -> TraversalSignal {
                    self.now += 1;
                    self.deepest = self.deepest.max(self.now);
                    TraversalSignal::Traverse
                }
                fn leave_node(&mut self, _: AnyNodeRef<'a>) {
                    self.now -= 1;
                }
            }
            let parsed = ruff_python_parser::parse_unchecked(
                source,
                ruff_python_parser::ParseOptions::from(Mode::Module),
            );
            let mut depth = Depth::default();
            AnyNodeRef::from(parsed.syntax()).visit_source_order(&mut depth);
            depth.deepest
        }

        /// The count is taken from tokens, the stack is used per tree node,
        /// and the parser also builds trees from text it rejects (a lambda
        /// without `:` takes the following lines as its parameters). So
        /// repeat every single token and every pair of tokens 1500 times in
        /// several places: whatever the limit accepts must give a shallow
        /// tree. This fails when a token that nests is not counted, or when
        /// the count restarts at a separator that the parser reads past.
        #[test]
        fn accepted_token_chains_give_shallow_trees() {
            const WORDS: &[&str] = &[
                "x",
                "1",
                ",",
                ";",
                ":",
                "=",
                ".",
                "\n",
                "\n    ",
                "\\\n",
                "+",
                "-",
                "*",
                "**",
                "@",
                "|",
                "<",
                "->",
                ":=",
                "and",
                "or",
                "not",
                "in",
                "is",
                "if",
                "else",
                "elif",
                "for",
                "lambda",
                "yield",
                "yield from",
                "await",
                "async",
                "with",
                "as",
                "import",
                "from",
                "def",
                "class",
                "del",
                "return",
                "match",
                "case",
                "type",
                "f'{x",
                "x,",
                "x:",
                "x =",
            ];
            let contexts = |chain: &str| {
                [
                    format!("{chain}\n"),
                    format!("x = {chain} x\n"),
                    format!("x = [{chain} x]\n"),
                    format!("def f(x):\n    return {chain} x\n"),
                    format!("x = lambda {chain} x: 0\n"),
                    format!("match x:\n    case {chain} x:\n        pass\n"),
                ]
            };
            let check = move || {
                let mut chains: Vec<String> = Vec::new();
                for first in WORDS {
                    chains.push(format!("{first} ").repeat(1_500));
                    for second in WORDS {
                        chains.push(format!("{first} {second} ").repeat(1_500));
                    }
                }
                let mut accepted = 0;
                for chain in &chains {
                    // A newline followed by a space would start a block.
                    let chain = chain.replace("\n ", "\n");
                    for source in contexts(&chain) {
                        if !within_limit(&source) {
                            continue;
                        }
                        accepted += 1;
                        let depth = tree_depth(&source);
                        let head: String = chain.chars().take(40).collect();
                        // A level of the count is at most a few nodes (a
                        // call is `Call`, `Arguments`, `Keyword`).
                        assert!(
                            depth <= 4 * MAX_NESTING as usize,
                            "tree depth {depth} for {head:?}"
                        );
                    }
                }
                // Most chains are flat (`x, x, x`) or short enough to pass.
                assert!(accepted > 1_000, "{accepted}");
            };
            // The parser recurses on what the limit wrongly accepts; give
            // it room so that the assertion fails, not the stack.
            std::thread::Builder::new()
                .stack_size(256 << 20)
                .spawn(check)
                .unwrap()
                .join()
                .unwrap();
        }
    }
}

/// `text` without the directory `dir` in front of the paths it names.
///
/// `/` and `\` count as the same separator: on Windows a path can be
/// written with either, also with both.
#[cfg(feature = "cli")]
fn without_dir(text: &str, dir: &str) -> String {
    // Both separators are one byte, so offsets are the same in `text`.
    let flat = |s: &str| s.replace('\\', "/");
    let dir = flat(dir);
    let dir = dir.trim_end_matches('/');
    if dir.is_empty() {
        return text.to_owned();
    }
    let prefix = format!("{dir}/");
    let flat_text = flat(text);
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    while let Some(at) = flat_text[from..].find(&prefix) {
        out.push_str(&text[from..from + at]);
        from += at + prefix.len();
    }
    out.push_str(&text[from..]);
    out
}

/// The repository-relative prefix of the files under `source_root`.
#[cfg(feature = "cli")]
fn root_prefix(source_root: &str) -> String {
    match source_root.trim_matches('/') {
        "" | "." => String::new(),
        r => format!("{r}/"),
    }
}

/// Imports that name modules under the source root with the root's own
/// directory name in front (`from src.pkg.util import f` with `--source-root
/// src`, where that module is `pkg.util`): they resolve to nothing, so the
/// calls through them are not followed. A warning with the count and the
/// first such import, unless a package of that name is under the root.
fn root_prefix_imports(
    modules: &BTreeMap<String, ParsedModule>,
    source_root: &str,
    side: Side,
) -> Option<Diagnostic> {
    let root = source_root.trim_matches('/');
    let top = root
        .rsplit('/')
        .next()
        .filter(|t| !t.is_empty() && *t != ".")?;
    if modules
        .keys()
        .any(|m| m == top || m.starts_with(&format!("{top}.")))
    {
        return None;
    }
    let known = |rest: &str| {
        let first = rest.split('.').next().unwrap_or(rest);
        modules
            .keys()
            .any(|m| m == first || m.starts_with(&format!("{first}.")))
    };
    struct Imports<'a> {
        top: &'a str,
        found: Vec<(TextRange, String)>,
    }
    impl<'a> ruff_python_ast::visitor::Visitor<'a> for Imports<'_> {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            let prefixed = |name: &str| {
                name.strip_prefix(self.top)
                    .and_then(|r| r.strip_prefix('.'))
                    .map(str::to_owned)
            };
            match stmt {
                Stmt::Import(i) => {
                    for a in &i.names {
                        if let Some(rest) = prefixed(a.name.as_str()) {
                            self.found.push((stmt.range(), rest));
                        }
                    }
                }
                Stmt::ImportFrom(i) if i.level == 0 => {
                    if let Some(rest) = i.module.as_ref().and_then(|m| prefixed(m.as_str())) {
                        self.found.push((stmt.range(), rest));
                    }
                }
                _ => {}
            }
            ruff_python_ast::visitor::walk_stmt(self, stmt);
        }
    }
    let mut count = 0usize;
    let mut first: Option<(String, String)> = None;
    for module in modules.values() {
        let mut v = Imports {
            top,
            found: Vec::new(),
        };
        ruff_python_ast::visitor::Visitor::visit_body(&mut v, &module.ast.body);
        for (range, rest) in v.found {
            if !known(&rest) {
                continue;
            }
            count += 1;
            if first.is_none() {
                let text: String = module.text[range].chars().take(100).collect();
                first = Some((module.path.to_string(), text));
            }
        }
    }
    let (path, text) = first?;
    let parent = match root.rsplit_once('/') {
        Some((p, _)) => p,
        None => ".",
    };
    Some(diag(
        "RD105",
        Severity::Warning,
        format!(
            "{count} import(s) name modules under the source root '{root}' with '{top}.' in front (first: `{text}`), but under that root their names start without it: these imports resolve to nothing and calls through them are not followed; analyze with --source-root {parent}"
        ),
        side,
        Some(path),
    ))
}

/// The snapshot files that a later pass may parse itself: under
/// `source_root` those that [`analyze`] kept (it removes a file it refuses
/// for its nesting), elsewhere those within the nesting limit.
#[cfg(feature = "cli")]
pub fn parseable_files(dir: &Path, files: &[String], source_root: &str) -> Vec<String> {
    let root_prefix = root_prefix(source_root);
    files
        .iter()
        .filter(|rel| {
            rel.starts_with(&root_prefix)
                || std::fs::read_to_string(dir.join(rel))
                    .is_ok_and(|text| nesting::within_limit(&text))
        })
        .cloned()
        .collect()
}

/// Analyze one exported snapshot. `files` are repository-relative `.py`
/// paths; only those under `source_root` are analyzed. A file refused for
/// its nesting is removed from `dir`, the snapshot's private copy.
#[cfg(feature = "cli")]
pub fn analyze(
    dir: &Path,
    files: &[String],
    source_root: &str,
    side: Side,
    cap: u32,
    cache_dir: Option<&Path>,
) -> Result<PythonSnapshot> {
    let moves = layout::Moves::default();
    Ok(stage(dir, files, source_root, &moves, side, cap, cache_dir)?.finish())
}

/// Puts the file `path` of a snapshot at `staged` too, where the call graph
/// analysis looks for it.
#[cfg(feature = "cli")]
fn place(path: &Path, staged: &Path) -> std::io::Result<()> {
    if let Some(parent) = staged.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match std::fs::hard_link(path, staged) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => {
            std::fs::copy(path, staged).map(|_| ())
        }
        other => other,
    }
}

/// A snapshot parsed and with its call graph, before its value flow is
/// built (`Staged::finish`). Large commits run the call graph analysis of
/// both snapshots before either flow, so that the memory PyCG takes for one
/// snapshot is not added to the other's whole analysis.
#[cfg(feature = "cli")]
pub struct Staged {
    side: Side,
    graph: SnapshotGraph,
    enums: enums::EnumIndex,
    modules: BTreeMap<String, ParsedModule>,
    scopes: Vec<Scope>,
    callables: BTreeMap<String, Callable>,
    diagnostics: Vec<Diagnostic>,
    counts: Counts,
}

/// How long the call graph of one version may take before a line on stderr
/// says what makes it faster.
#[cfg(feature = "cli")]
const SLOW_CALL_GRAPH: std::time::Duration = std::time::Duration::from_secs(60);
/// An object cap that needs far less time and memory than the default on
/// code whose classes call each other in many ways.
#[cfg(feature = "cli")]
const FAST_PYCG_CAP: u32 = 300;

/// `run`, the call graph with the object cap `cap`; nothing can stop it once
/// it runs, so when it takes long the user hears once what to do about it.
#[cfg(feature = "cli")]
fn said_when_slow<T>(cap: u32, run: impl FnOnce() -> T) -> T {
    static SAID: std::sync::Once = std::sync::Once::new();
    if cap <= FAST_PYCG_CAP {
        return run();
    }
    let (done, waiting) = std::sync::mpsc::channel::<()>();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            use std::sync::mpsc::RecvTimeoutError::Timeout;
            if matches!(waiting.recv_timeout(SLOW_CALL_GRAPH), Err(Timeout)) {
                SAID.call_once(|| {
                    use std::io::Write;
                    let _ = writeln!(
                        std::io::stderr(),
                        "The call graph has taken {} s so far. --pycg-cap {FAST_PYCG_CAP} needs less time and memory; some calls may then be unresolved.",
                        SLOW_CALL_GRAPH.as_secs()
                    );
                });
            }
        });
        // Dropped when `run` ends or panics: the waiting thread ends, too.
        let _done = done;
        run()
    })
}

/// Parse a snapshot and build its call graph (see `Staged`).
#[cfg(feature = "cli")]
pub fn stage(
    dir: &Path,
    files: &[String],
    source_root: &str,
    moves: &layout::Moves,
    side: Side,
    cap: u32,
    cache_dir: Option<&Path>,
) -> Result<Staged> {
    let root_prefix = root_prefix(source_root);
    let cwd = dir.join(source_root);
    let mut diagnostics = Vec::new();
    let mut counts = Counts::default();
    let mut modules: BTreeMap<String, ParsedModule> = BTreeMap::new();
    let mut entry_points = Vec::new();
    let mut unread = BTreeSet::new();
    for rel in files {
        let Some(inside) = rel.strip_prefix(&root_prefix) else {
            continue;
        };
        counts.python_files += 1;
        let at = moves.staged(inside);
        let mut name = module_name(&at);
        let text = match std::fs::read(dir.join(rel)).map(String::from_utf8) {
            Ok(Ok(t)) => t,
            _ => {
                unread.insert(name);
                counts.parse_failures += 1;
                diagnostics.push(diag(
                    "RD101",
                    Severity::Warning,
                    "file is not valid UTF-8; skipped".into(),
                    side,
                    Some(rel.clone()),
                ));
                continue;
            }
        };
        if !nesting::within_limit(&text) {
            unread.insert(name);
            counts.parse_failures += 1;
            diagnostics.push(diag(
                "RD103",
                Severity::Warning,
                format!(
                    "expressions or blocks nested deeper than {} levels; file skipped",
                    nesting::MAX_NESTING
                ),
                side,
                Some(rel.clone()),
            ));
            // PyCG and the sample mining read the snapshot themselves and
            // follow imports: without the file they cannot parse it either.
            let _ = std::fs::remove_file(dir.join(rel));
            continue;
        }
        match ruff_python_parser::parse_module(&text) {
            Ok(parsed) => {
                let mut at = at.as_ref();
                if at != inside
                    && (modules.contains_key(&name)
                        || place(&dir.join(rel), &cwd.join(at)).is_err())
                {
                    at = inside;
                    name = module_name(inside);
                }
                entry_points.push(OsString::from(at));
                modules.insert(name, ParsedModule::new(rel.clone(), text, parsed));
            }
            Err(e) => {
                unread.insert(name);
                counts.parse_failures += 1;
                diagnostics.push(diag(
                    "RD102",
                    Severity::Warning,
                    format!("syntax error, file skipped: {}", e.error),
                    side,
                    Some(rel.clone()),
                ));
            }
        }
    }

    // The call graph reads the files itself.
    let mut added = lazy::exports(&modules);
    for (name, lines) in loggers::lines(&modules) {
        let known = modules.get(&name).is_some_and(|m| m.getattr_known);
        let to = added.entry(name).or_insert_with(|| lazy::Exports {
            lines: String::new(),
            all: known,
        });
        to.lines.push_str(&lines);
    }
    for (name, given) in added {
        let Some(m) = modules.get_mut(&name) else {
            continue;
        };
        if given.lines.is_empty() {
            m.getattr_known = given.all;
            continue;
        }
        let text = format!("{}\n{}", m.text, given.lines);
        let Ok(parsed) = ruff_python_parser::parse_module(&text) else {
            continue;
        };
        let staged = m.path.strip_prefix(&root_prefix).map(|p| moves.staged(p));
        let written = std::fs::write(dir.join(m.path.as_str()), &text).is_ok()
            && staged.is_none_or(|at| std::fs::write(cwd.join(&*at), &text).is_ok());
        if written {
            let own_end = m.own_end;
            *m = ParsedModule::new(m.path.to_string(), text, parsed);
            m.own_end = own_end;
            m.getattr_known = given.all;
        }
    }

    // Only in the files the call graph reads (see `descriptors`).
    let mut read_as = descriptors::as_property(&modules);
    let moved = given_back::apart(&modules, &mut read_as);
    for (name, text) in &read_as {
        let path = &modules[name].path;
        let staged = path.strip_prefix(&root_prefix).map(|p| moves.staged(p));
        let _ = std::fs::write(dir.join(path.as_str()), text);
        if let Some(at) = staged {
            let _ = std::fs::write(cwd.join(&*at), text);
        }
    }

    for m in modules.values_mut() {
        if let Some(inside) = m.path.strip_prefix(&root_prefix) {
            let rewritten = moves.rewrites(inside, &m.ast);
            m.rewrite(rewritten);
        }
    }

    if let Some(d) = root_prefix_imports(&modules, source_root, side) {
        diagnostics.push(d);
    }

    // Index callables and scopes.
    let mut callables = BTreeMap::new();
    let mut scopes = Vec::new();
    for (name, module) in &modules {
        if name.is_empty() {
            continue;
        }
        let fingerprint = syntax_hash(
            &module
                .own_body()
                .iter()
                .filter_map(strip_defs)
                .collect::<Vec<_>>(),
        );
        callables.insert(
            name.clone(),
            Callable {
                id: format!("{}:mod:{name}", side.prefix()).into(),
                kind: NodeKind::Module,
                span: None,
                text: text_hash(&own_text(module, module.own_body(), None, module.ast.range)),
                fingerprint,
            },
        );
        let mut seen = HashMap::default();
        index_defs(
            &module.ast.body,
            name,
            module,
            name,
            &mut Vec::new(),
            &mut seen,
            &mut callables,
            &mut scopes,
            side,
        );
        for (base, n) in seen.iter().filter(|(_, n)| **n > 1) {
            diagnostics.push(diag("RD201", Severity::Info,
                format!("{base} is defined {n} times in one scope; calls to it are POSSIBLE edges to every definition"),
                side, Some(module.path.to_string())));
        }
    }
    let mut groups: HashMap<String, Vec<String>> = HashMap::default();
    for symbol in callables.keys() {
        let base = symbol.split_once('#').map_or(symbol.as_str(), |(b, _)| b);
        groups
            .entry(base.to_owned())
            .or_default()
            .push(symbol.clone());
    }

    // Run PyCG on the parsed files, or read the call graph it gave for the
    // same files before (`--cache-dir`).
    let mut graph = SnapshotGraph::default();
    let cache_key = cache_dir.map(|_| cache::key(&modules, &read_as, source_root, cap));
    let cached = cache_dir
        .zip(cache_key.as_deref())
        .and_then(|(d, k)| cache::load(d, k, side));
    let diagnostics_before = diagnostics.len();
    if let Some(c) = cached {
        graph = c.graph;
        diagnostics.extend(c.diagnostics);
        counts.call_edges = graph.edges.len() as u64;
        counts.unresolved_calls = graph.unresolved_calls.len() as u64;
    } else if !entry_points.is_empty() {
        'pycg: {
            let request = Request {
                entry_points,
                package: Some(OsString::from(".")),
                cap: Cap::Objects(cap.into()),
                order: Order::Canonical,
            };
            let mut warnings = Vec::new();
            // An internal assertion of PyCG on unusual code is an analysis error,
            // not a crash of the whole run.
            let analysed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                said_when_slow(cap, || {
                    analyse(&request, &cwd, &mut |w| {
                        warnings.push(w.to_string_lossy().into_owned())
                    })
                })
            }))
            .map_err(|p| {
                let msg = p
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| p.downcast_ref::<&str>().map(|s| (*s).to_owned()))
                    .unwrap_or_default();
                let first = msg.lines().next().unwrap_or("").to_owned();
                anyhow!(
                    "call graph analysis failed ({}): PyCG stopped on an internal error: {first}",
                    side.name()
                )
            })
            .and_then(|r| {
                r.map_err(|e| anyhow!("call graph analysis failed ({}): {e}", side.name()))
            });
            // PyCG stopped on an internal error: the snapshot goes on without
            // call relations, and the analysis says it is partial.
            let analysed = match analysed {
                Ok(a) => a,
                Err(e) => {
                    diagnostics.push(diag(
                        "RD303",
                        Severity::Warning,
                        format!("{e}; call relations of this snapshot are not known"),
                        side,
                        None,
                    ));
                    counts.call_graph_failed = true;
                    break 'pycg;
                }
            };
            // Paths relative to the snapshot, not its temporary checkout.
            let checkout = dir.display().to_string();
            for w in warnings {
                let w = without_dir(&w, &checkout);
                diagnostics.push(diag(
                    "RD301",
                    Severity::Warning,
                    format!("PyCG: {w}"),
                    side,
                    None,
                ));
            }
            let mut results = analysed.results;
            moves.merge(&mut results);
            moved.put_back(&mut results);
            let mut nodes: BTreeMap<Id, Node> = BTreeMap::new();
            for (symbol, c) in &callables {
                nodes.insert(
                    c.id.clone(),
                    Node {
                        id: c.id.clone(),
                        kind: c.kind,
                        language: "python",
                        symbol: symbol.clone().into(),
                        source: c.span.clone(),
                        function: None,
                        label: None,
                        expression: None,
                    },
                );
            }
            let mut edges: Vec<Edge> = Vec::new();
            // Callsite id -> the PyCG site that owns it.
            let mut callsite_ids: HashMap<String, String> = HashMap::default();
            let mut unresolved = Vec::new();

            // Scopes by module: a large repository has hundreds of thousands
            // of call sites and tens of thousands of scopes.
            let mut scopes_of: HashMap<&str, Vec<&Scope>> = HashMap::default();
            for s in &scopes {
                scopes_of.entry(s.module.as_str()).or_default().push(s);
            }
            // The calls PyCG names, and all the code has.
            let mut calls_of: HashMap<&str, BTreeMap<(u32, u32), CallName>> = modules
                .iter()
                .map(|(name, m)| (name.as_str(), calls_in(&m.ast)))
                .collect();
            let range_of = |site: &str| -> Option<(String, TextRange)> {
                let (module_name, start, end) = parse_site(site)?;
                let module = modules.get(&module_name)?;
                let range = TextRange::new(
                    module.offset(start.0, start.1)?,
                    module.offset(end.0, end.1)?,
                );
                Some((module_name, range))
            };
            // Resolve a PyCG site to (caller id, callsite).
            let locate = |module_name: &str,
                          range: TextRange,
                          construct: &Construct|
             -> Option<(Id, Callsite)> {
                let module = modules.get(module_name)?;
                let scope = scopes_of
                    .get(module_name)
                    .into_iter()
                    .flatten()
                    .filter(|s| s.body.contains_range(range))
                    .min_by_key(|s| s.body.len());
                let (caller_symbol, root) = match scope {
                    Some(s) => (s.symbol.clone(), scope_root(&module.ast, s)?),
                    None => (module_name.to_owned(), AnyNodeRef::from(&module.ast)),
                };
                let is_call = matches!(construct, Construct::Call);
                let path = paths::find_path(root, range, &|n| {
                    !is_call || matches!(n, AnyNodeRef::ExprCall(_))
                })
                .unwrap_or_else(|| "?".into());
                let kind = construct_name(construct);
                let mut id = format!("{}:call:{caller_symbol}@{path}", side.prefix());
                if let Some(role) = kind.strip_prefix(IMPLICIT) {
                    id.push_str(&format!("#implicit:{role}"));
                }
                let caller_id = callables.get(&caller_symbol).map(|c| c.id.clone())?;
                Some((
                    caller_id,
                    Callsite {
                        id: id.into(),
                        source: Some(module.span(range)),
                        construct: kind.into(),
                    },
                ))
            };

            // `from app.cli.__init__ import run`: PyCG reads the package once
            // more under that name.
            let again = |site: &str| {
                parse_site(site).is_some_and(|(m, _, _)| {
                    !modules.contains_key(&m)
                        && m.strip_suffix(".__init__")
                            .is_some_and(|p| modules.contains_key(p))
                })
            };
            let mut taken: HashMap<(String, (u32, u32)), String> = HashMap::default();
            for edge in results.site_edges.iter().filter(|e| !again(&e.site)) {
                let place = range_of(&edge.site);
                let name = place.as_ref().and_then(|(m, range)| {
                    // More than one edge may come from the call.
                    calls_of.get(m.as_str())?.get(&ends(*range))?.0.clone()
                });
                let found = place
                    .as_ref()
                    .and_then(|(m, range)| locate(m, *range, &edge.construct));
                if let (Some((m, range)), Construct::Call) = (&place, &edge.construct) {
                    taken.insert((m.clone(), ends(*range)), edge.site.clone());
                }
                let Some((caller_id, mut callsite)) = found else {
                    diagnostics.push(diag(
                        "RD302",
                        Severity::Warning,
                        format!("call site {} could not be mapped to source", edge.site),
                        side,
                        None,
                    ));
                    continue;
                };
                callsite.id = claim(&mut callsite_ids, callsite.id.into(), &edge.site).into();
                let mut targets: Vec<Id> = Vec::new();
                for callee in &edge.callees {
                    let own = || groups.get(&callee.replacen(".__init__.", ".", 1));
                    match groups.get(callee).or_else(own) {
                        Some(defs) => targets.extend(defs.iter().map(|s| callables[s].id.clone())),
                        None => {
                            let id = Id::from(format!("{}:ext:{callee}", side.prefix()));
                            nodes.entry(id.clone()).or_insert_with(|| Node {
                                id: id.clone(),
                                kind: NodeKind::External,
                                language: "python",
                                symbol: callee.clone().into(),
                                source: None,
                                function: None,
                                label: None,
                                expression: None,
                            });
                            targets.push(id);
                        }
                    }
                }
                // What tests hand a function of the product is outside the
                // scope anyway.
                let in_tests = |id: &Id| in_tests([&modules], &nodes[id].symbol);
                if targets.len() > MAX_CALL_TARGETS && !in_tests(&caller_id) {
                    targets.retain(|t| !in_tests(t));
                    if targets.is_empty() {
                        unresolved.push(UnresolvedCall {
                            name: name.map(Id::from),
                            caller: caller_id,
                            cause: "outside value: only functions of tests".into(),
                            callsite,
                        });
                        continue;
                    }
                }
                // PyCG's points-to sets can grow to hundreds of targets for
                // one call (a decorator factory in datalad gave 858 for every
                // decorated test): that says nothing about what is called and
                // made most of the graph. Such a call counts as unresolved.
                if targets.len() > MAX_CALL_TARGETS {
                    unresolved.push(UnresolvedCall {
                        name: name.map(Id::from),
                        caller: caller_id,
                        cause: format!(
                            "PyCG gave {} possible targets (more than {MAX_CALL_TARGETS}): too imprecise to follow",
                            targets.len()
                        ).into(),
                        callsite,
                    });
                    continue;
                }
                let resolution = if targets.len() == 1 {
                    Resolution::Resolved
                } else {
                    Resolution::Possible
                };
                for to in targets {
                    edges.push(Edge {
                        kind: EdgeKind::Calls,
                        from: caller_id.clone(),
                        to,
                        resolution,
                        callsite: Some(callsite.clone()),
                        slot: None,
                    });
                }
            }
            for u in results.unresolved.iter().filter(|u| !again(&u.site)) {
                let place = range_of(&u.site);
                if let Some((m, range)) = &place {
                    taken.insert((m.clone(), ends(*range)), u.site.clone());
                }
                let found = place
                    .as_ref()
                    .and_then(|(m, range)| locate(m, *range, &Construct::Call));
                match found {
                    Some((caller, mut callsite)) => {
                        callsite.id = claim(&mut callsite_ids, callsite.id.into(), &u.site).into();
                        let name = place.as_ref().and_then(|(m, range)| {
                            calls_of.get(m.as_str())?.get(&ends(*range))?.0.clone()
                        });
                        unresolved.push(UnresolvedCall {
                            name: name.map(Id::from),
                            caller,
                            callsite,
                            cause: u.cause.clone().into(),
                        });
                    }
                    None => diagnostics.push(diag(
                        "RD302",
                        Severity::Warning,
                        format!("unresolved site {} could not be mapped to source", u.site),
                        side,
                        None,
                    )),
                }
            }
            // Calls PyCG says nothing about (after code it takes for the end
            // of a function, in annotations). One by the name of a function
            // of the analyzed code may be a call of it.
            let mut named: crate::fast::HashSet<&str> = Default::default();
            for (symbol, c) in &callables {
                let mut parts = symbol.rsplit('.');
                let last = parts.next().unwrap_or(symbol);
                match last {
                    "__init__" | "__new__" => named.extend(parts.next()),
                    _ if c.kind != NodeKind::Module => {
                        named.insert(last);
                    }
                    _ => {}
                }
            }
            let on_classes = on_classes::OnClasses::of(&modules);
            named.extend(&on_classes.made);
            named.extend(dispatch::names(&modules));
            for (m, calls) in &mut calls_of {
                for (at, (name, held)) in std::mem::take(calls) {
                    let known = name.as_deref().is_some_and(|n| named.contains(n));
                    let site = taken.get(&((*m).to_owned(), at));
                    if !known || !held && site.is_some() {
                        continue;
                    }
                    let range = TextRange::new(at.0.into(), at.1.into());
                    if let Some((caller, mut callsite)) = locate(m, range, &Construct::Call) {
                        let own = || format!("{m}:{}:{}", at.0, at.1);
                        let site = site.cloned().unwrap_or_else(own);
                        callsite.id = claim(&mut callsite_ids, callsite.id.into(), &site).into();
                        unresolved.push(UnresolvedCall {
                            name: name.map(Id::from),
                            caller,
                            callsite,
                            cause: LEFT_OUT.into(),
                        });
                    }
                }
            }
            unresolved.sort_by(|a, b| a.callsite.id.cmp(&b.callsite.id));
            // Of a site named twice the last one.
            edges.reverse();
            edges.sort_by(Edge::by_id);
            edges.dedup_by(|a, b| a.by_id(b).is_eq());
            counts.call_edges = edges.len() as u64;
            counts.unresolved_calls = unresolved.len() as u64;
            graph.nodes = nodes.into_values().collect();
            graph.edges = edges;
            graph.unresolved_calls = unresolved;
        }
        if let (Some(d), Some(k)) = (cache_dir, cache_key.as_deref())
            && !counts.call_graph_failed
        {
            cache::store(d, k, &graph, &diagnostics[diagnostics_before..]);
        }
    }
    counts.callables = callables
        .values()
        .filter(|c| c.kind != NodeKind::Module)
        .count() as u64;
    let mut enums = enums::EnumIndex::build(&modules);
    enums.dispatch = dispatch::Dispatchers::of(&modules, &scopes, &enums);
    enums.rebound = rebinding::Rebound::of(&modules, &scopes);
    enums.logger_methods = loggers::methods(&modules, &enums);
    enums.unread = unread;
    resolve_self_calls(&mut graph, &modules, &scopes, &callables, &enums);
    let named = named_calls::named_calls(&graph, &modules, &scopes, &callables, &enums);
    if !named.is_empty() {
        add_calls(&mut graph, named);
    }
    dispatched_calls(&mut graph, &callables, &enums.dispatch);
    counts.call_edges = graph.edges.len() as u64;
    counts.unresolved_calls = graph.unresolved_calls.len() as u64;
    Ok(Staged {
        side,
        graph,
        enums,
        modules,
        scopes,
        callables,
        diagnostics,
        counts,
    })
}

#[cfg(feature = "cli")]
impl Staged {
    /// The snapshot without its value flow, which `PythonSnapshot::link`
    /// or `PythonSnapshot::find_callers` builds.
    pub fn finish(self) -> PythonSnapshot {
        let Staged {
            side,
            graph,
            enums,
            modules,
            scopes,
            callables,
            diagnostics,
            counts,
        } = self;
        let symbol_of: HashMap<&str, &Id> = graph
            .nodes
            .iter()
            .map(|n| (n.id.as_str(), &n.symbol))
            .collect();
        let mut call_targets: HashMap<Id, Vec<Id>> = HashMap::default();
        for e in graph.edges.iter().filter(|e| e.kind == EdgeKind::Calls) {
            if let (Some(cs), Some(to)) = (&e.callsite, symbol_of.get(e.to.as_str())) {
                call_targets
                    .entry(cs.id.clone())
                    .or_default()
                    .push((*to).clone());
            }
        }
        drop(symbol_of);
        PythonSnapshot {
            prefix: side.prefix(),
            graph,
            flow: FlowGraph::default(),
            call_shapes: CallShapes::default(),
            enums,
            modules,
            scope_index: index_scopes(&scopes),
            scopes,
            call_targets,
            callables,
            diagnostics,
            counts,
            mutations: Default::default(),
            module_bindings: Default::default(),
            lookups: Default::default(),
            changed_code: Default::default(),
            traced_calls: HashMap::default(),
            uneven_calls: Default::default(),
        }
        .with_followed_metaclasses()
    }
}

/// The name a call ends in: `predict` for `self.model.predict(x)`, `Foo` for
/// `Foo()`; none for `fns[i]()` or `(a or b)()`, or a site that is not a call.
fn called_name(func: &ruff_python_ast::Expr) -> Option<String> {
    use ruff_python_ast::Expr;
    match func {
        Expr::Name(_) | Expr::Attribute(_) => privates::last_written(func).map(str::to_owned),
        // `getattr(shape, "area")()`
        Expr::Call(c) => match flow::get_call(c) {
            Some((_, Expr::StringLiteral(s), _)) => Some(s.value.to_str().to_owned()),
            _ => None,
        },
        _ => None,
    }
}

/// The method a call of `operator.methodcaller` names: what it gives calls it.
fn held_method(c: &ruff_python_ast::ExprCall) -> Option<&str> {
    use ruff_python_ast::Expr;
    let callee = match c.func.as_ref() {
        Expr::Name(n) => n.id.as_str(),
        Expr::Attribute(a) => a.attr.as_str(),
        _ => return None,
    };
    match c.arguments.args.first() {
        Some(Expr::StringLiteral(s)) if callee == METHOD_CALLER => Some(s.value.to_str()),
        _ => None,
    }
}

const METHOD_CALLER: &str = "methodcaller";

/// The name a call ends in, and whether it only holds the method by the name
/// (see `held_method`).
#[cfg(feature = "cli")]
type CallName = (Option<String>, bool);

/// The unresolved call can be one of the function.
pub type Fits<'f> = dyn Fn(&PythonSnapshot, &UnresolvedCall, &str) -> bool + 'f;
/// The unresolved call in the function counts in the report if nothing else
/// is known about it than that it may be one of these.
pub type Matters<'f> = dyn Fn(&PythonSnapshot, &str, &UnresolvedCall, &[&str]) -> bool + 'f;

/// The calls of a module by where they are, with their names.
#[cfg(feature = "cli")]
fn calls_in(module: &ruff_python_ast::ModModule) -> BTreeMap<(u32, u32), CallName> {
    use ruff_python_ast::Expr;
    use ruff_python_ast::visitor::{Visitor, walk_expr};
    struct Calls(BTreeMap<(u32, u32), CallName>);
    impl<'a> Visitor<'a> for Calls {
        fn visit_expr(&mut self, e: &'a Expr) {
            if let Expr::Call(c) = e {
                let held = held_method(c);
                let name = held.map(str::to_owned).or_else(|| called_name(&c.func));
                self.0.insert(ends(c.range()), (name, held.is_some()));
            }
            walk_expr(self, e);
        }
    }
    let mut calls = Calls(BTreeMap::new());
    for s in &module.body {
        calls.visit_stmt(s);
    }
    calls.0
}

#[cfg(feature = "cli")]
fn ends(range: TextRange) -> (u32, u32) {
    (range.start().to_u32(), range.end().to_u32())
}

/// The cause of a call PyCG says nothing about.
#[cfg(feature = "cli")]
const LEFT_OUT: &str = "PyCG left the call out";

/// Most targets one call site may have in the call graph; a site PyCG
/// resolves to more is reported as unresolved.
const MAX_CALL_TARGETS: usize = 32;
/// The same where the search finds that these are all (`parse_...` methods
/// called by the name of a token).
const MAX_KNOWN_TARGETS: usize = 100;

/// The causes PyCG gives for a call it followed but could not narrow down
/// (the value holds too many objects, a computed attribute name, or more
/// possible targets than RippleDiff follows). Calls on values from outside
/// the analyzed code or with no known value (a parameter a framework fills)
/// are not among them.
pub(crate) fn lost_track(cause: &str) -> bool {
    ["saturated", "computed name", "PyCG gave", "PyCG left"]
        .iter()
        .any(|c| cause.starts_with(c))
}

/// Symbol -> index of its first scope (a lookup per name the evaluator
/// reads: a scan of every scope was most of the time on large projects).
pub(crate) fn index_scopes(scopes: &[Scope]) -> HashMap<String, usize> {
    let mut index = HashMap::with_capacity_and_hasher(scopes.len(), Default::default());
    for (i, s) in scopes.iter().enumerate() {
        index.entry(s.symbol.clone()).or_insert(i);
    }
    index
}

impl eval::SimEnv for PythonSnapshot {
    fn prefix(&self) -> &'static str {
        self.prefix
    }
    fn function(
        &self,
        symbol: &str,
    ) -> Option<(
        &ruff_python_ast::StmtFunctionDef,
        AnyNodeRef<'_>,
        &ParsedModule,
    )> {
        PythonSnapshot::function(self, symbol).or_else(|| library::function(symbol))
    }
    fn is_method(&self, symbol: &str) -> bool {
        PythonSnapshot::is_method(self, symbol) || library::is_method(symbol)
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
    fn enums(&self) -> &enums::EnumIndex {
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
    fn mutations(&self) -> Option<&mutation::SharedMutations> {
        Some(&self.mutations)
    }
    fn module_bindings(&self) -> Option<&eval::ModuleBindings> {
        Some(&self.module_bindings)
    }
    fn lookups(&self) -> Option<&eval::SharedLookups> {
        Some(&self.lookups)
    }
    fn changed_code(&self) -> Option<&changed_code::ChangedCode> {
        self.changed_code.get()
    }
}

/// How far a followed write may lead when it doesn't close all the gaps on
/// its way: nodes looked at, and functions the value did not reach before.
const MAX_FURTHER_NODES: usize = 5_000;
const MAX_FURTHER_FUNCTIONS: usize = 20;

/// How often calls are looked for along the way of a value in one flow, and
/// how often the flow is built anew with them (see
/// `PythonSnapshot::follow_values`).
const MAX_ROUNDS: usize = 8;
const MAX_REBUILDS: usize = 3;

/// The code of a snapshot, for the search for objects (see `alias`).
#[derive(Clone, Copy)]
struct Parts<'a> {
    modules: &'a BTreeMap<String, ParsedModule>,
    scopes: &'a [Scope],
    enums: &'a enums::EnumIndex,
    graph: &'a SnapshotGraph,
    prefix: &'static str,
    /// See `alias::Aliases::spare`.
    spare: usize,
}

impl<'a> Parts<'a> {
    /// The search, made when it is first needed.
    fn aliases<'b>(
        &self,
        aliases: &'b mut Option<alias::Aliases<'a>>,
    ) -> &'b mut alias::Aliases<'a> {
        aliases.get_or_insert_with(|| {
            alias::Aliases::new(
                self.modules,
                self.scopes,
                self.enums,
                self.graph,
                self.prefix,
                self.spare,
            )
        })
    }
}

fn side_of(prefix: &str) -> Side {
    match prefix == Side::Before.prefix() {
        true => Side::Before,
        false => Side::After,
    }
}

/// Makes calls found for call sites without a target part of the graph.
fn add_calls(graph: &mut SnapshotGraph, added: Vec<Edge>) {
    let found: crate::fast::HashSet<&str> = added
        .iter()
        .filter_map(|e| e.callsite.as_ref().map(|c| c.id.as_str()))
        .collect();
    graph
        .unresolved_calls
        .retain(|u| !found.contains(u.callsite.id.as_str()));
    drop(found);
    graph.edges.extend(added);
    graph.edges.sort_by(Edge::by_id);
    graph.edges.dedup_by(|a, b| a.by_id(b).is_eq());
}

/// Where the writes the flow stops at lead, by node.
#[derive(Default)]
struct Writes {
    known: HashMap<(String, bool), Result<LinkList, ()>>,
    shared: SharedLinks,
    /// Those that need a long search, which waits until the others have an
    /// answer (see `settle`).
    later: Vec<(String, bool)>,
    /// How many of them in a row have found no answer.
    failed: usize,
    /// The functions the code of modules and classes calls when it is
    /// imported.
    at_import: crate::fast::HashSet<String>,
    /// Only answers to all of them are of use; one had none.
    all: bool,
    gave_up: bool,
}

/// Long searches without an answer in a row, after which no more are made:
/// the report is partial then, and the others mostly end like them.
const MAX_FAILED: usize = 50;

impl Writes {
    /// The links from a node to the reads of what it is written into; none
    /// when the flow does not stop there or the search does not find all.
    fn links<'a>(
        &mut self,
        flow: &FlowGraph,
        node: &str,
        parts: Parts<'a>,
        aliases: &mut Option<alias::Aliases<'a>>,
    ) -> Option<LinkList> {
        if let Some(links) = self.shared.of(node) {
            return Some(links.clone());
        }
        self.ask(flow, node, parts, aliases)?.clone().ok()
    }

    /// `None`: the flow does not stop at the node; an error: the search does
    /// not find all reads.
    fn ask<'a>(
        &mut self,
        flow: &FlowGraph,
        node: &str,
        parts: Parts<'a>,
        aliases: &mut Option<alias::Aliases<'a>>,
    ) -> Option<&Result<LinkList, ()>> {
        if self.gave_up {
            return None;
        }
        let added = !flow.escapes.contains(node);
        let n = flow.nodes.get(node)?;
        // A call may add a value to an object (`add = rows.append`).
        let called = n.kind == NodeKind::Callsite;
        // What a function gives to the code of a module is no write of its
        // own.
        let given = n.kind == NodeKind::Return && self.at_import.contains(n.function.as_str());
        if added && !called && !given && !flow.added_escapes.contains(node)
            || in_tests([parts.modules], &n.function)
            || called && added && !parts.aliases(aliases).takes_adders()
        {
            return None;
        }
        let known = self.known.entry((node.to_owned(), added));
        let found = known.or_insert_with(|| {
            let found = parts.aliases(aliases).follow(flow, node, added, false);
            let later = matches!(found, Err(alias::Stop::Later));
            if later {
                self.later.push((node.to_owned(), added));
            }
            let found = Self::answer(found, added, &mut self.shared);
            self.gave_up = self.all && !later && found.is_err();
            found
        });
        Some(found)
    }

    fn answer(
        found: Result<Vec<FlowLink>, alias::Stop>,
        added: bool,
        shared: &mut SharedLinks,
    ) -> Result<LinkList, ()> {
        match found {
            Ok(links) => Ok(shared.share(links)),
            // A method of an object from other code: a call of it.
            Err(alias::Stop::Unknown) if added => Ok(LinkList::default()),
            Err(_) => Err(()),
        }
    }

    /// The hubs the lists lead to, with their links.
    fn hubs<'l>(&self, lists: impl Iterator<Item = &'l LinkList>) -> BTreeMap<Id, LinkList> {
        let mut hubs = BTreeMap::new();
        for l in lists.flat_map(|l| l.iter()) {
            if let Some(links) = self.shared.of(&l.to)
                && !hubs.contains_key(&l.to)
            {
                hubs.insert(l.to.clone(), links.clone());
            }
        }
        hubs
    }

    /// Makes the searches that wait; true: a write has links now, so that
    /// the values go further.
    fn settle<'a>(
        &mut self,
        flow: &FlowGraph,
        parts: Parts<'a>,
        aliases: &mut Option<alias::Aliases<'a>>,
    ) -> bool {
        let mut further = false;
        for (node, added) in std::mem::take(&mut self.later) {
            if self.failed >= MAX_FAILED || self.gave_up {
                break;
            }
            let found = parts.aliases(aliases).follow(flow, &node, added, true);
            let found = Self::answer(found, added, &mut self.shared);
            self.failed = match found {
                Ok(_) => 0,
                Err(()) => self.failed + 1,
            };
            self.gave_up = self.all && found.is_err();
            further |= found.as_ref().is_ok_and(|links| !links.is_empty());
            self.known.insert((node, added), found);
        }
        further
    }
}

fn place_of(s: &Span) -> (&str, [u64; 4]) {
    let at = [s.start_line, s.start_column, s.end_line, s.end_column];
    (s.path.as_str(), at)
}

/// The name of a decorator.
fn decorator(d: &ruff_python_ast::Decorator) -> Option<&str> {
    use ruff_python_ast::Expr;
    let e = match &d.expression {
        Expr::Call(c) => c.func.as_ref(),
        e => e,
    };
    match e {
        Expr::Name(n) => Some(n.id.as_str()),
        Expr::Attribute(a) => Some(a.attr.as_str()),
        _ => None,
    }
}

/// The names of the functions the code of modules and classes gives to a
/// call when it is imported (`run = lru_cache(work)`), those any code gives
/// to `partial`, and those set on classes (`Shape.area = compute`): the call
/// graph has no calls of what these give.
fn wrapped_functions(modules: &BTreeMap<String, ParsedModule>) -> crate::fast::HashSet<&str> {
    use ruff_python_ast::Expr;
    use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
    #[derive(Default)]
    struct Given<'m> {
        names: crate::fast::HashSet<&'m str>,
        in_function: bool,
    }
    impl<'m> Visitor<'m> for Given<'m> {
        fn visit_stmt(&mut self, s: &'m Stmt) {
            match s {
                Stmt::FunctionDef(f) => {
                    let around = std::mem::replace(&mut self.in_function, true);
                    self.visit_body(&f.body);
                    self.in_function = around;
                }
                // Not decorators and bases.
                Stmt::ClassDef(c) => self.visit_body(&c.body),
                _ => walk_stmt(self, s),
            }
        }
        fn visit_expr(&mut self, e: &'m Expr) {
            let partial = |e: &Expr| match e {
                Expr::Name(n) => alias::makes_partial(n.id.as_str()),
                Expr::Attribute(a) => alias::makes_partial(a.attr.as_str()),
                _ => false,
            };
            // `f.__get__(x)`.
            if let Expr::Attribute(a) = e
                && a.attr.as_str() == "__get__"
                && let Expr::Name(n) = a.value.as_ref()
            {
                self.names.insert(n.id.as_str());
            }
            if let Expr::Call(c) = e
                && (!self.in_function || partial(&c.func))
            {
                let named = c.arguments.keywords.iter().map(|k| &k.value);
                for a in c.arguments.args.iter().chain(named) {
                    self.names.extend(privates::last_written(a));
                }
            }
            walk_expr(self, e);
        }
    }
    let mut given = Given::default();
    for (name, m) in modules {
        if !is_test_or_example(name) {
            given.visit_body(&m.ast.body);
        }
    }
    given
        .names
        .extend(on_classes::OnClasses::of(modules).values);
    given.names
}

/// The functions the code of modules and classes calls outside functions.
fn called_at_import(
    graph: &SnapshotGraph,
    modules: &BTreeMap<String, ParsedModule>,
) -> crate::fast::HashSet<String> {
    let modules: crate::fast::HashSet<&str> = graph
        .nodes
        .iter()
        .filter(|n| matches!(n.kind, NodeKind::Module | NodeKind::Class))
        .filter(|n| !in_tests([modules], &n.symbol))
        .map(|n| n.id.as_str())
        .collect();
    let calls = graph.edges.iter().filter(|e| e.kind == EdgeKind::Calls);
    calls
        .filter(|e| modules.contains(e.from.as_str()))
        .filter_map(|e| Some(e.to.splitn(3, ':').nth(2)?.to_owned()))
        .collect()
}

/// What a search for callers found (see `PythonSnapshot::traced_callers`).
struct Traced {
    added: Vec<Edge>,
    /// See `PythonSnapshot::traced_calls`.
    calls: HashMap<String, bool>,
    /// The unresolved calls of objects from outside.
    from_outside: Vec<usize>,
    /// A call may have more targets than those found.
    open: bool,
}

/// Where values go (see `PythonSnapshot::follow_values`).
struct Followed {
    /// The calls the search added, and the functions given to calls.
    found: Vec<Edge>,
    handed: HandedFound,
    links: Vec<(Id, LinkList)>,
    /// The hubs these links lead to.
    hubs: BTreeMap<Id, LinkList>,
    lost: Vec<Id>,
    /// How many of the writes they reach can't be followed.
    stuck: usize,
    /// The graph with the calls found, if there are any.
    graph: Option<SnapshotGraph>,
    calls_missing: BTreeSet<Id>,
}

/// Most writes not followed for a search with more states: with more of
/// them, all are hardly ever followed then.
const MAX_STUCK: usize = 200;

/// The writes the values of `seeds` reach that can be followed, with their
/// links; those of `FlowGraph::added_escapes` that can't; and how many can't
/// in all.
fn followed_writes<'a>(
    flow: &FlowGraph,
    seeds: &[Id],
    max_nodes: usize,
    (parts, aliases): (Parts<'a>, &mut Option<alias::Aliases<'a>>),
    writes: &mut Writes,
) -> (Vec<(Id, LinkList)>, Vec<Id>, usize) {
    use crate::fast::HashSet;
    let adders = aliases.as_ref().is_some_and(|a| a.takes_adders());
    let given = !writes.at_import.is_empty();
    if flow.escapes.is_empty() && flow.added_escapes.is_empty() && !adders && !given {
        return Default::default();
    }
    let adds = |n: &str| {
        flow.added_escapes.contains(n)
            || flow
                .nodes
                .get(n)
                .is_some_and(|n| matches!(n.kind, NodeKind::Callsite | NodeKind::Return))
    };
    let mut followed: BTreeMap<Id, LinkList> = BTreeMap::new();
    let mut stuck: BTreeSet<Id> = BTreeSet::new();
    let mut walker = Walker::new(flow);
    let plain = walker.walk(seeds, max_nodes, &mut |_| None);
    loop {
        walker.walk(
            seeds,
            max_nodes,
            &mut |node| match writes.ask(flow, node, parts, aliases) {
                None => writes.shared.of(node).cloned(),
                Some(Ok(links)) => {
                    followed.insert(node.into(), links.clone());
                    Some(links.clone())
                }
                Some(Err(())) => {
                    stuck.insert(node.into());
                    None
                }
            },
        );
        if !writes.settle(flow, parts, aliases) {
            break;
        }
        stuck.clear();
    }
    let lost: Vec<Id> = stuck
        .iter()
        .filter(|n| adds(n) && !flow.escapes.contains(n.as_str()))
        .cloned()
        .collect();
    let in_scope = |n: &&Id| {
        let node = flow.nodes.get(n.as_str());
        node.is_none_or(|n| !in_tests([parts.modules], &n.function))
    };
    let open = stuck.iter().filter(in_scope).count();
    stuck.retain(|n| !plain.reached.contains_key(n.as_str()));
    if stuck.is_empty() {
        return (followed.into_iter().collect(), lost, open);
    }
    // Following a write to one that can't be followed spreads the value over
    // other functions and the report stays partial: only a short way is
    // worth it.
    let own: HashSet<u32> = plain
        .reached
        .keys()
        .filter_map(|n| {
            let n = walker.number(n);
            walker.function_at(n)
        })
        .collect();
    let mut by_number: HashMap<u32, &str> = HashMap::default();
    for (hub, links) in writes.hubs(followed.values()) {
        walker.add_list(&hub, &links);
    }
    for (node, links) in &followed {
        walker.add_list(node, links);
        by_number.insert(walker.number(node), node);
    }
    let stuck: HashSet<u32> = stuck.iter().map(|n| walker.number(n)).collect();
    let mut taken: HashSet<Id> = HashSet::default();
    // On the whole way of one taken: all they lead to is there too.
    let mut passed: HashSet<Id> = HashSet::default();
    // Many writes are read at the same places.
    let mut asked: HashMap<Vec<u32>, bool> = HashMap::default();
    let most = max_nodes.min(MAX_FURTHER_NODES);
    for node in plain.reached.keys() {
        let Some(links) = followed
            .get(node.as_str())
            .filter(|_| !passed.contains(node.as_str()))
        else {
            continue;
        };
        let worth = *asked.entry(walker.targets(links)).or_insert_with(|| {
            let (mut open, mut further) = (false, HashSet::default());
            let t = walker.walk_from(links, most, &mut |n, function| {
                open |= stuck.contains(&n);
                further.extend(function.filter(|f| !own.contains(f)));
                open && further.len() > MAX_FURTHER_FUNCTIONS
            });
            let closed = !t.truncated && !open;
            let worth = closed || further.len() <= MAX_FURTHER_FUNCTIONS;
            if worth {
                let through = t.reached.iter().filter_map(|(n, _)| by_number.get(n));
                let through = through.map(|n| Id::from(*n));
                match t.truncated {
                    true => taken.extend(through),
                    false => passed.extend(through),
                }
            }
            worth
        });
        if worth {
            taken.insert(node.clone());
        }
    }
    followed.retain(|n, _| taken.contains(n) || passed.contains(n));
    (followed.into_iter().collect(), lost, open)
}

impl PythonSnapshot {
    /// Takes no module the `other` version has for one from outside: an
    /// import of a module the change removed fails.
    pub fn without_modules_of(&mut self, other: &PythonSnapshot) {
        let other = &other.enums;
        (self.enums.submodules).retain(|m| !other.has_package(m));
    }

    /// Turns the classes away whose metaclass a run cannot follow.
    #[cfg(feature = "cli")]
    fn with_followed_metaclasses(mut self) -> PythonSnapshot {
        for (class, abstracts) in eval::metaclasses_tried(&self) {
            match abstracts {
                Some(names) => self.enums.leaves_abstract(&class, names),
                None => self.enums.turn_away(&class),
            }
        }
        self
    }

    /// Looks for callers of the changed functions among the calls the call
    /// graph has no target for: what the called object may be, by where the
    /// analyzed code got it. Those found become POSSIBLE calls of the graph.
    /// So do calls on an argument of a function nothing in the analyzed code
    /// calls, when few classes have a method by the name and the call `fits`
    /// it (the symbol of a function). When one is left that `matters`, the
    /// search is made again with more states, and taken if none is left then.
    /// Then builds the value flow.
    pub fn find_callers(&mut self, changed: &[String], fits: &Fits<'_>, matters: &Matters<'_>) {
        let checks = (fits, matters);
        let mut traced = self.traced_callers(changed, None, checks, (self.parts(0), &mut None));
        if traced.open {
            let parts = self.parts(alias::SPARE_STATES);
            let patient = self.traced_callers(changed, None, checks, (parts, &mut None));
            if !patient.open {
                traced = patient;
            }
        }
        let Traced {
            added,
            calls,
            from_outside,
            ..
        } = traced;
        self.traced_calls = calls;
        for i in from_outside {
            self.graph.unresolved_calls[i].cause = "outside value".into();
        }
        if !added.is_empty() {
            add_calls(&mut self.graph, added);
            self.counts.call_edges = self.graph.edges.len() as u64;
            self.counts.unresolved_calls = self.graph.unresolved_calls.len() as u64;
        }
        self.link();
    }

    /// Builds the value flow of the call graph as it is.
    pub fn link(&mut self) {
        (self.flow, self.call_shapes) = self.flow_with(&self.graph, &HandedFound::new());
        self.counts.flow_functions = self.flow.functions.len() as u64;
        self.counts.flow_incomplete_functions = self.flow.incomplete.len() as u64;
    }

    /// The value flow of the snapshot with the calls of `graph`.
    fn flow_with(&self, graph: &SnapshotGraph, handed: &HandedFound) -> (FlowGraph, CallShapes) {
        build_flow(
            &self.modules,
            &self.scopes,
            &self.callables,
            graph,
            &self.enums,
            (side_of(self.prefix), handed),
        )
    }

    fn parts(&self, spare: usize) -> Parts<'_> {
        Parts {
            modules: &self.modules,
            scopes: &self.scopes,
            enums: &self.enums,
            graph: &self.graph,
            prefix: self.prefix,
            spare,
        }
    }

    /// Follows the values of `seeds` where the flow stops: into the reads of
    /// the objects they are written into (see `FlowGraph::escapes`), through
    /// every reference the analyzed code has to them (see `alias`); to the
    /// callers of the functions they come out of as results, among the calls
    /// the call graph has no target for; and into the functions such calls
    /// they are given to may call. The calls found become POSSIBLE calls of
    /// the graph; the writes it can follow are escapes no more.
    pub fn follow_values(&mut self, seeds: &[Id], max_nodes: usize, fits: &Fits<'_>) {
        let Some(mut followed) = self.follow(seeds, max_nodes, fits, None) else {
            return;
        };
        if (1..=MAX_STUCK).contains(&followed.stuck) {
            if let Some(all) = self.follow(seeds, max_nodes, fits, Some(&followed)) {
                followed = Followed {
                    graph: all.graph.or(followed.graph),
                    ..all
                };
            } else if self.flow.nodes.is_empty() {
                // Two flows of a large snapshot at a time take too much
                // memory: the first one is built again when it is needed.
                let graph = followed.graph.as_ref().unwrap_or(&self.graph);
                (self.flow, self.call_shapes) = self.flow_with(graph, &followed.handed);
            }
        }
        self.take_followed(followed);
    }

    /// Looks for where the values of `seeds` go (see `follow_values`). The
    /// flow is of the graph with the calls found then.
    ///
    /// After a `first` search that did not find all, one with more states,
    /// which goes on with the calls found there: None if they are not
    /// enough either, and the flow is empty then unless it is still that of
    /// the first search.
    fn follow(
        &mut self,
        seeds: &[Id],
        max_nodes: usize,
        fits: &Fits<'_>,
        first: Option<&Followed>,
    ) -> Option<Followed> {
        let all = first.is_some();
        let parts = Parts {
            modules: &self.modules,
            scopes: &self.scopes,
            enums: &self.enums,
            graph: &self.graph,
            prefix: self.prefix,
            spare: if all { alias::SPARE_STATES } else { 0 },
        };
        let mut aliases: Option<alias::Aliases> = None;
        let mut writes = Writes {
            at_import: called_at_import(&self.graph, &self.modules),
            all,
            ..Writes::default()
        };
        let mut asked = crate::fast::HashSet::default();
        let mut handed = AskedHanded {
            found: first.map(|f| f.handed.clone()).unwrap_or_default(),
            ..AskedHanded::default()
        };
        let mut found: Vec<Edge> = first.map(|f| f.found.clone()).unwrap_or_default();
        let mut graph: Option<SnapshotGraph> = None;
        for _ in 0..MAX_REBUILDS {
            let search = (parts, &mut aliases);
            let known = handed.found.len();
            let state = (&mut writes, &mut asked, &mut handed);
            let mut more = self.calls_along(seeds, max_nodes, fits, search, state);
            if writes.gave_up {
                break;
            }
            let call = |e: &Edge| Some((e.callsite.as_ref()?.id.clone(), e.to.clone()));
            let had: crate::fast::HashSet<_> = found.iter().map(call).collect();
            more.retain(|e| !had.contains(&call(e)));
            if more.is_empty() && handed.found.len() == known {
                break;
            }
            found.extend(more);
            // Freed before the next ones are built: they are most of the
            // memory of a snapshot.
            drop(graph.take());
            self.flow = FlowGraph::default();
            self.call_shapes = CallShapes::default();
            let mut with_calls = self.graph.clone();
            add_calls(&mut with_calls, found.clone());
            (self.flow, self.call_shapes) = self.flow_with(&with_calls, &handed.found);
            graph = Some(with_calls);
        }
        // What is left of a search that failed after it built another flow.
        let failed = |snapshot: &mut Self, rebuilt: bool| {
            if rebuilt {
                snapshot.flow = FlowGraph::default();
                snapshot.call_shapes = CallShapes::default();
            }
            None
        };
        if writes.gave_up {
            return failed(self, graph.is_some());
        }
        let (links, lost, stuck) = followed_writes(
            &self.flow,
            seeds,
            max_nodes,
            (parts, &mut aliases),
            &mut writes,
        );
        if all && stuck > 0 {
            return failed(self, graph.is_some());
        }
        Some(Followed {
            hubs: writes.hubs(links.iter().map(|(_, l)| l)),
            links,
            lost,
            stuck,
            graph,
            found,
            handed: handed.found,
            calls_missing: aliases
                .map(|a| a.callers_lost.into_iter().map(Id::from).collect())
                .unwrap_or_default(),
        })
    }

    fn take_followed(&mut self, followed: Followed) {
        let Followed {
            links,
            hubs,
            lost,
            graph,
            calls_missing,
            ..
        } = followed;
        if !links.is_empty() {
            self.flow.calls_missing = calls_missing;
        }
        if let Some(graph) = graph {
            self.graph = graph;
            self.counts.call_edges = self.graph.edges.len() as u64;
            self.counts.unresolved_calls = self.graph.unresolved_calls.len() as u64;
        }
        let given = |flow: &FlowGraph, node: &str| {
            let node = flow.nodes.get(node);
            node.is_some_and(|n| n.kind == NodeKind::Return)
        };
        let mut added = Vec::new();
        for (node, links) in links {
            added.extend(LinkList::unwrap_or_clone(links));
            self.flow.escapes.remove(node.as_str());
            self.flow.escape_kinds.remove(node.as_str());
            if !given(&self.flow, &node) {
                self.flow.by_reference.insert(node);
            }
        }
        for (hub, links) in hubs {
            added.extend(LinkList::unwrap_or_clone(links));
            self.flow.hubs.insert(hub);
        }
        for node in lost {
            let kind = match given(&self.flow, &node) {
                true => WriteGap::ModuleName,
                false => WriteGap::OtherObject,
            };
            self.flow.escape(node, kind);
        }
        self.flow.add_links(added);
    }

    /// The calls to add to the graph for the values of `seeds` (see
    /// `follow_values`).
    fn calls_along<'a>(
        &self,
        seeds: &[Id],
        max_nodes: usize,
        fits: &Fits<'_>,
        (parts, aliases): (Parts<'a>, &mut Option<alias::Aliases<'a>>),
        (writes, asked, handed): (&mut Writes, &mut crate::fast::HashSet<Id>, &mut AskedHanded),
    ) -> Vec<Edge> {
        use crate::fast::HashSet;
        let mut found = Vec::new();
        let mut walker = Walker::new(&self.flow);
        for _ in 0..MAX_ROUNDS {
            let walked = loop {
                let walked = walker.walk(seeds, max_nodes, &mut |node| {
                    writes.links(&self.flow, node, parts, aliases)
                });
                if !writes.settle(&self.flow, parts, aliases) {
                    break walked;
                }
            };
            if writes.gave_up {
                return found;
            }
            let mut out: Vec<String> = Vec::new();
            let mut into: HashSet<String> = HashSet::default();
            // Arguments of calls that may be functions.
            let mut given: Vec<&(Id, Id)> = Vec::new();
            for id in walked.reached.keys() {
                let Some(n) = self.flow.nodes.get(id) else {
                    continue;
                };
                if in_tests([&self.modules], &n.function) {
                    continue;
                }
                if n.kind == NodeKind::Return {
                    if walked.to_callers.contains(id)
                        && let Some(c) = self.callables.get(n.function.as_str())
                        && asked.insert(c.id.as_str().into())
                    {
                        out.push(c.id.to_string());
                        given.extend(self.call_shapes.given_by_name(&n.function));
                    }
                } else if n.kind == NodeKind::Callsite
                    && self.flow.opaque_calls.contains(id)
                    && asked.insert(id.clone())
                {
                    into.insert(id.to_string());
                    given.extend(self.call_shapes.given_to(id));
                }
            }
            let mut links: Vec<FlowLink> = Vec::new();
            for key in given {
                if !handed.asked.insert(key.clone()) {
                    continue;
                }
                let functions = self.handed_to(key, parts, aliases);
                for f in &functions {
                    links.extend(self.call_shapes.handed(&self.flow.nodes, key, f));
                }
                if !functions.is_empty() {
                    handed.found.insert(key.clone(), functions);
                }
            }
            if out.is_empty() && into.is_empty() && links.is_empty() {
                break;
            }
            walker.add(&links);
            let checks: (_, &Matters<'_>) = (fits, &|_, _, _, _| false);
            let Traced { added, .. } =
                self.traced_callers(&out, Some(&into), checks, (parts, aliases));
            if added.is_empty() && links.is_empty() {
                break;
            }
            for e in &added {
                let links = self.call_shapes.links(&self.flow.nodes, e);
                if let Some(c) = &e.callsite {
                    walker.add_call(&c.id, &links);
                }
            }
            found.extend(added);
        }
        found
    }

    /// The functions an argument of a call of code outside the analyzed code
    /// may be (see `Aliases::handed`).
    fn handed_to<'a>(
        &self,
        (call, slot): &(Id, Id),
        parts: Parts<'a>,
        aliases: &mut Option<alias::Aliases<'a>>,
    ) -> Vec<HandedFunction> {
        let Some(n) = self.flow.nodes.get(call.as_str()) else {
            return Vec::new();
        };
        if in_tests([&self.modules], &n.function) {
            return Vec::new();
        }
        let found = parts.aliases(aliases).handed(&n.function, &n.span, slot);
        if found.len() > MAX_CALL_TARGETS {
            return Vec::new();
        }
        let found = found
            .into_iter()
            .filter(|(s, _)| !in_tests([&self.modules], s));
        found
            .filter_map(|(symbol, offset)| {
                let id = self.callables.get(&symbol)?.id.as_str().into();
                Some(HandedFunction { id, offset })
            })
            .collect()
    }

    /// The calls of `changed` and of their callers among those without a
    /// target; with `into`, of `changed` only, and the targets of these
    /// calls.
    fn traced_callers<'a>(
        &self,
        changed: &[String],
        into: Option<&crate::fast::HashSet<String>>,
        (fits, matters): (&Fits<'_>, &Matters<'_>),
        (parts, aliases): (Parts<'a>, &mut Option<alias::Aliases<'a>>),
    ) -> Traced {
        use crate::fast::HashSet;
        use std::collections::BTreeSet;
        let symbol_of: HashMap<&str, &str> = self
            .graph
            .nodes
            .iter()
            .map(|n| (n.id.as_str(), n.symbol.as_str()))
            .collect();
        let mut callers: HashMap<Id, Vec<Id>> = HashMap::default();
        for e in self
            .graph
            .edges
            .iter()
            .filter(|e| e.kind == EdgeKind::Calls)
        {
            callers
                .entry(e.to.clone())
                .or_default()
                .push(e.from.clone());
        }
        // Changed functions and their callers, by name and by symbol.
        let mut names: HashMap<String, BTreeSet<String>> = HashMap::default();
        let mut known: HashSet<String> = HashSet::default();
        let mut queue: Vec<String> = changed.to_vec();
        // PyCG may have one call thousands of times, once for each value the
        // callee came from (`select(...).where(...).where(...)`).
        let mut tried: HashSet<(&str, &str)> = HashSet::default();
        let mut added: Vec<Edge> = Vec::new();
        let mut open = false;
        // Only all of them are of use.
        let all = into.is_none() && parts.spare > 0;
        let mut traced: HashMap<String, bool> = HashMap::default();
        let mut owners: HashMap<&str, usize> = HashMap::default();
        let wrapped = wrapped_functions(parts.modules);
        type At<'s> = (&'s str, [u64; 4]);
        let mut sites: Option<HashMap<At<'_>, (&str, &Callsite)>> = None;
        while !queue.is_empty() && !(open && all) {
            while let Some(id) = queue.pop() {
                if !known.insert(id.clone()) {
                    continue;
                }
                if into.is_none() {
                    queue
                        .extend((callers.get(id.as_str()).into_iter().flatten()).map(String::from));
                }
                let Some(symbol) = symbol_of.get(id.as_str()) else {
                    continue;
                };
                let bare = symbol.split('#').next().unwrap_or(symbol);
                if self
                    .callables
                    .get(bare)
                    .is_none_or(|c| c.kind == NodeKind::Module)
                {
                    continue;
                }
                let mut path = bare.rsplit('.');
                let last = path.next().unwrap_or(bare);
                // A function in the one a wrapper is.
                let around = bare.rsplit_once('.').map(|(around, _)| around);
                let around = around.filter(|a| {
                    let around = self.callables.get(*a);
                    around.is_some_and(|c| !matches!(c.kind, NodeKind::Class | NodeKind::Module))
                });
                let around = around.and_then(|a| a.rsplit('.').next());
                if matches!(last, "__init__" | "__new__")
                    && let Some(owner) = path.next()
                {
                    names
                        .entry(owner.to_owned())
                        .or_default()
                        .insert(id.clone());
                }
                names.entry(last.to_owned()).or_default().insert(id.clone());
                // Who calls `show` calls what is registered with it.
                let through = self.enums.dispatch.dispatchers(symbol);
                for d in through {
                    let name = d.rsplit('.').next().unwrap_or(d);
                    names.entry(name.to_owned()).or_default().insert(id.clone());
                }
                let is_wrapped = |s: &String| {
                    let name = s.rsplit('.').next().unwrap_or(s);
                    wrapped.contains(name)
                };
                if !wrapped.contains(last)
                    && !around.is_some_and(|a| wrapped.contains(a))
                    && !through.iter().any(is_wrapped)
                {
                    continue;
                }
                let sites = sites.get_or_insert_with(|| {
                    let known = self.graph.edges.iter().filter_map(|e| {
                        let callsite = e.callsite.as_ref()?;
                        Some((e.from.as_str(), callsite))
                    });
                    let unresolved = &self.graph.unresolved_calls;
                    let unresolved = unresolved.iter().map(|u| (u.caller.as_str(), &u.callsite));
                    known
                        .chain(unresolved)
                        .filter_map(|(from, c)| Some((place_of(c.source.as_ref()?), (from, c))))
                        .collect()
                });
                let mut calls = parts.aliases(aliases).calls_of_wrapped(symbol);
                for d in through {
                    calls.extend(parts.aliases(aliases).calls_of_wrapped(d));
                }
                for at in calls {
                    let Some((from, callsite)) = sites.get(&place_of(&at)) else {
                        continue;
                    };
                    added.push(Edge {
                        kind: EdgeKind::Calls,
                        from: (*from).to_owned().into(),
                        to: id.clone().into(),
                        resolution: Resolution::Possible,
                        callsite: Some((*callsite).clone()),
                        slot: None,
                    });
                    if into.is_none() && !known.contains(*from) {
                        queue.push((*from).to_owned());
                    }
                }
            }
            for u in &self.graph.unresolved_calls {
                let name = u.name.as_deref().unwrap_or("");
                let Some(targets) = names.get(name) else {
                    continue;
                };
                let (Some(caller), Some(source)) =
                    (symbol_of.get(u.caller.as_str()), &u.callsite.source)
                else {
                    continue;
                };
                if in_tests([&self.modules], caller) || !tried.insert((&u.callsite.id, name)) {
                    continue;
                }
                let a = parts.aliases(aliases);
                let found = a.callees(caller, source);
                let Some(found) = found else { continue };
                let mut hit = false;
                let by_name = found.given
                    && !BUILTIN_METHODS.contains(&name)
                    && *owners.entry(name).or_insert_with(|| owners_of(self, name)) <= MAX_OWNERS;
                for to in targets {
                    let symbol = symbol_of[to.as_str()];
                    let through = self.enums.dispatch.dispatchers(symbol);
                    if !found.symbols.contains(symbol)
                        && !through.iter().any(|d| found.symbols.contains(d))
                        && !(by_name && self.is_method(symbol) && fits(self, u, symbol))
                    {
                        continue;
                    }
                    hit = true;
                    added.push(Edge {
                        kind: EdgeKind::Calls,
                        from: u.caller.clone(),
                        to: to.clone().into(),
                        resolution: Resolution::Possible,
                        callsite: Some(u.callsite.clone()),
                        slot: None,
                    });
                    if into.is_none() && !known.contains(u.caller.as_str()) {
                        queue.push(u.caller.to_string());
                    }
                }
                if hit || found.known {
                    traced.insert(u.callsite.id.to_string(), hit || !found.symbols.is_empty());
                } else if !open && into.is_none() {
                    let of = |id: &String| symbol_of[id.as_str()];
                    let targets: Vec<&str> = targets.iter().map(of).collect();
                    open = matters(self, caller, u, &targets);
                }
                if open && all {
                    break;
                }
            }
        }
        // Calls of changed functions PyCG lost track of: what they call, by
        // where the analyzed code got the called object.
        let id_of: HashMap<&str, &str> = symbol_of.iter().map(|(id, s)| (*s, *id)).collect();
        let changed: HashSet<&str> = changed.iter().map(String::as_str).collect();
        let done: HashSet<Id> = added
            .iter()
            .filter_map(|e| e.callsite.as_ref().map(|c| c.id.clone()))
            .collect();
        let mut from_outside: Vec<usize> = Vec::new();
        // PyCG takes what code of other libraries gives back (the object a
        // `partial` makes) for a value from outside, or its call for one of
        // that code.
        let without = self.graph.unresolved_calls.iter().enumerate();
        let without = without.filter_map(|(i, u)| {
            let lost = lost_track(&u.cause)
                || into.is_some()
                    && u.name
                        .as_deref()
                        .is_none_or(|n| !BUILTIN_METHODS.contains(&n));
            lost.then_some((Some(i), &u.caller, &u.callsite))
        });
        let objects: HashSet<&str> = match into {
            Some(_) => {
                let nodes = self.graph.nodes.iter();
                let made = nodes.filter(|n| alias::calls_an_object(n.kind, &n.symbol));
                made.map(|n| n.id.as_str()).collect()
            }
            None => HashSet::default(),
        };
        let of_objects = self.graph.edges.iter().filter_map(|e| {
            let called = e.kind == EdgeKind::Calls && objects.contains(e.to.as_str());
            let callsite = e.callsite.as_ref().filter(|_| called)?;
            Some((None, &e.from, callsite))
        });
        // Those looked at, with whether what they call is outside.
        let mut asked: HashMap<&str, bool> = HashMap::default();
        for (i, from, callsite) in without.chain(of_objects) {
            if open && all {
                break;
            }
            let (Some(caller), Some(source)) = (symbol_of.get(from.as_str()), &callsite.source)
            else {
                continue;
            };
            let wanted = match into {
                Some(calls) => calls.contains(callsite.id.as_str()),
                None => changed.contains(from.as_str()),
            };
            if !wanted || done.contains(callsite.id.as_str()) || in_tests([&self.modules], caller) {
                continue;
            }
            if let Some(outside) = asked.get(callsite.id.as_str()) {
                from_outside.extend(i.filter(|_| *outside));
                continue;
            }
            asked.insert(&callsite.id, false);
            let a = parts.aliases(aliases);
            let found = a.callees(caller, source);
            let Some(found) = found.filter(|f| f.known || into.is_some()) else {
                open = true;
                continue;
            };
            let registered = found.symbols.iter();
            let registered = registered.flat_map(|s| self.enums.dispatch.functions(s));
            let targets: std::collections::BTreeSet<&str> = found
                .symbols
                .iter()
                .map(|s| s.as_str())
                .chain(registered)
                .filter(|s| !in_tests([&self.modules], s))
                .filter_map(|s| id_of.get(s).copied())
                .collect();
            if targets.is_empty() {
                asked.insert(&callsite.id, true);
                from_outside.extend(i);
            } else if targets.len() <= MAX_KNOWN_TARGETS {
                added.extend(targets.into_iter().map(|to| Edge {
                    kind: EdgeKind::Calls,
                    from: from.clone(),
                    to: to.to_owned().into(),
                    resolution: Resolution::Possible,
                    callsite: Some(callsite.clone()),
                    slot: None,
                }));
            }
        }
        // The functions of decorators are called in place of those they are
        // on: PyCG has their calls of these.
        let site_of = |e: &Edge| e.callsite.as_ref().map(|c| c.id.clone());
        let have: HashSet<(Option<Id>, Id)> =
            added.iter().map(|e| (site_of(e), e.to.clone())).collect();
        let mut around: Vec<Edge> = Vec::new();
        for e in &added {
            let (Some(from), Some(to)) = (callers.get(e.to.as_str()), symbol_of.get(e.to.as_str()))
            else {
                continue;
            };
            let Some((def, ..)) = self.function(to).filter(|f| !f.0.decorator_list.is_empty())
            else {
                continue;
            };
            let names: HashSet<&str> = def.decorator_list.iter().filter_map(decorator).collect();
            let of = |id: &&Id| {
                let outer = symbol_of.get(id.as_str()).and_then(|s| s.rsplit_once('.'));
                outer.is_some_and(|(s, _)| s.split('.').any(|n| names.contains(n)))
            };
            for to in from.iter().filter(of).collect::<BTreeSet<_>>() {
                around.push(Edge {
                    to: to.clone(),
                    ..e.clone()
                });
            }
        }
        around.retain(|e| !have.contains(&(site_of(e), e.to.clone())));
        added.extend(around);
        Traced {
            added,
            calls: traced,
            from_outside,
            open,
        }
    }

    /// The `def` of a function symbol, its AST root (for paths) and module.
    pub(crate) fn function(
        &self,
        symbol: &str,
    ) -> Option<(
        &ruff_python_ast::StmtFunctionDef,
        AnyNodeRef<'_>,
        &ParsedModule,
    )> {
        let scope = &self.scopes[*self.scope_index.get(symbol)?];
        let module = self.modules.get(&scope.module)?;
        let root = scope_root(&module.ast, scope)?;
        match root {
            AnyNodeRef::StmtFunctionDef(def) => Some((def, root, module)),
            _ => None,
        }
    }

    /// Whether a function symbol is defined directly in a class body.
    /// The `class` statement of a class symbol and its module.
    pub(crate) fn class(
        &self,
        symbol: &str,
    ) -> Option<(&ruff_python_ast::StmtClassDef, &ParsedModule)> {
        let scope = &self.scopes[*self.scope_index.get(symbol)?];
        let module = self.modules.get(&scope.module)?;
        match scope_root(&module.ast, scope)? {
            AnyNodeRef::StmtClassDef(c) => Some((c, module)),
            _ => None,
        }
    }

    /// Parsed modules by file path.
    pub(crate) fn modules_by_path(&self) -> HashMap<&str, &ParsedModule> {
        self.modules
            .values()
            .map(|m| (m.path.as_str(), m))
            .collect()
    }

    pub(crate) fn is_method(&self, symbol: &str) -> bool {
        let base = symbol.split('#').next().unwrap_or(symbol);
        base.rsplit_once('.')
            .and_then(|(parent, _)| self.callables.get(parent))
            .is_some_and(|c| c.kind == NodeKind::Class)
    }
}

/// Most classes with a method by the name of a call for the call to be
/// a possible one of each (see `PythonSnapshot::find_callers`).
const MAX_OWNERS: usize = 3;

/// How many classes outside tests and examples have a method by the name.
fn owners_of(snap: &PythonSnapshot, name: &str) -> usize {
    snap.callables
        .keys()
        .filter(|s| {
            s.rsplit_once('.').is_some_and(|(_, n)| n == name)
                && snap.is_method(s)
                && !in_tests([&snap.modules], s)
        })
        .count()
}

/// Whether code run by a call of `eval` or `exec` sees the names of the
/// module that calls it: no mapping is given in their place.
fn own_names(c: &ruff_python_ast::ExprCall) -> bool {
    let named =
        |k: &&ruff_python_ast::Keyword| k.arg.as_ref().is_none_or(|n| n.id.as_str() == "globals");
    let given = c.arguments.args.get(1);
    let given = given.or_else(|| c.arguments.keywords.iter().find(named).map(|k| &k.value));
    given.is_none_or(|g| g.is_none_literal_expr() || g.is_starred_expr())
}

/// Methods of builtin containers, strings, files and threads: a call by
/// one of the names is seldom one of a class of the analyzed code.
const BUILTIN_METHODS: &[&str] = &[
    "acquire",
    "add",
    "append",
    "cancel",
    "clear",
    "close",
    "copy",
    "count",
    "decode",
    "discard",
    "encode",
    "endswith",
    "extend",
    "find",
    "flush",
    "format",
    "get",
    "index",
    "insert",
    "items",
    "join",
    "keys",
    "lower",
    "next",
    "open",
    "pop",
    "popitem",
    "put",
    "read",
    "readline",
    "readlines",
    "release",
    "remove",
    "replace",
    "result",
    "reverse",
    "seek",
    "set",
    "setdefault",
    "sort",
    "split",
    "start",
    "startswith",
    "strip",
    "tell",
    "union",
    "update",
    "upper",
    "values",
    "wait",
    "write",
    "writelines",
];

struct FnInfo {
    params: Vec<flow::Param>,
    returns: Vec<Id>,
    /// Defined directly in a class body and not a staticmethod: the first
    /// parameter is bound by the call.
    bound: bool,
    /// Bound by the object it is taken from, not by the class.
    instance: bool,
    /// Not defined in a class body: how many positional parameters it has
    /// without a default.
    required: Option<usize>,
    /// Some class may hold it (see `on_classes`).
    held: bool,
    /// Decorated with something other than staticmethod/classmethod: the
    /// decorator may change how arguments bind.
    decorated: bool,
}

/// Resolve calls of `self.m(...)` in instance methods that PyCG left
/// unresolved (it gives up on a class with a base from outside, such as
/// `numbers.Number`): the method the MRO of the class finds before any
/// class from elsewhere, and the overrides in its subclasses, which `self`
/// may also be (POSSIBLE then). Such a call stays unresolved when the MRO
/// is not known exactly, a class on the way may change how methods are
/// found (a class decorator, a metaclass, a custom `__getattribute__`, a
/// base the index could not resolve), the name is a property or assigned
/// in a class body, `self` is rebound, some code stores an attribute by
/// that name (`self.m = f` hides the method), or it has more than
/// `MAX_CALL_TARGETS` targets.
fn resolve_self_calls(
    graph: &mut SnapshotGraph,
    modules: &BTreeMap<String, ParsedModule>,
    scopes: &[Scope],
    callables: &BTreeMap<String, Callable>,
    enums: &enums::EnumIndex,
) {
    use crate::fast::HashSet;
    use ruff_python_ast::visitor::{Visitor, walk_expr};
    use ruff_python_ast::{Expr, ExprContext};
    use std::collections::BTreeSet;
    let records = &enums.records;
    let by_path: HashMap<&str, &ParsedModule> =
        modules.values().map(|m| (m.path.as_str(), m)).collect();
    let symbol_of: HashMap<&str, &str> = callables
        .iter()
        .map(|(s, c)| (c.id.as_str(), s.as_str()))
        .collect();
    let mut scope_of: HashMap<&str, &Scope> = HashMap::default();
    for s in scopes {
        scope_of.entry(s.symbol.as_str()).or_insert(s);
    }
    struct Rebinds<'n>(&'n str, bool);
    impl<'a> Visitor<'a> for Rebinds<'_> {
        fn visit_expr(&mut self, e: &'a Expr) {
            if let Expr::Name(n) = e
                && n.ctx == ExprContext::Store
                && n.id.as_str() == self.0
            {
                self.1 = true;
            }
            walk_expr(self, e);
        }
    }
    // (index in `unresolved_calls`, caller's class, method name).
    let mut calls: Vec<(usize, &str, String)> = Vec::new();
    for (i, u) in graph.unresolved_calls.iter().enumerate() {
        let Some(caller) = symbol_of.get(u.caller.as_str()) else {
            continue;
        };
        let Some((class, method)) = caller.rsplit_once('.') else {
            continue;
        };
        // An instance method directly in the class body.
        if !records
            .get(class)
            .and_then(|r| r.methods.get(&privates::mangled(class, method)))
            .is_some_and(|d| d.is_empty() || d == "property")
        {
            continue;
        }
        let Some(def) = scope_of
            .get(caller)
            .and_then(|s| scope_root(&modules.get(&s.module)?.ast, s))
            .and_then(|n| match n {
                AnyNodeRef::StmtFunctionDef(f) => Some(f),
                _ => None,
            })
        else {
            continue;
        };
        let Some(first) = def
            .parameters
            .posonlyargs
            .iter()
            .chain(&def.parameters.args)
            .next()
            .map(|p| p.parameter.name.id.as_str())
        else {
            continue;
        };
        let Some(text) = u
            .callsite
            .source
            .as_ref()
            .and_then(|span| by_path.get(span.path.as_str())?.source_at(span))
        else {
            continue;
        };
        let Ok(parsed) = ruff_python_parser::parse_expression(&format!("({text})")) else {
            continue;
        };
        let Expr::Call(call) = parsed.expr() else {
            continue;
        };
        let Expr::Attribute(a) = call.func.as_ref() else {
            continue;
        };
        if !matches!(a.value.as_ref(), Expr::Name(n) if n.id.as_str() == first) {
            continue;
        }
        let mut rebinds = Rebinds(first, false);
        rebinds.visit_body(&def.body);
        if !rebinds.1 {
            calls.push((i, class, privates::mangled(class, &a.attr)));
        }
    }
    if calls.is_empty() {
        return;
    }
    // Attribute names some code stores (`x.m = v`, `setattr(x, "m", v)`).
    struct Stores<'m>(HashSet<&'m str>);
    impl<'m> Visitor<'m> for Stores<'m> {
        fn visit_expr(&mut self, e: &'m Expr) {
            match e {
                Expr::Attribute(a) if a.ctx == ExprContext::Store => {
                    self.0.insert(a.attr.as_str());
                }
                Expr::Call(c) if matches!(c.func.as_ref(), Expr::Name(n) if n.id.as_str() == "setattr") => {
                    if let Some(Expr::StringLiteral(s)) = c.arguments.args.get(1) {
                        self.0.insert(s.value.to_str());
                    }
                }
                _ => {}
            }
            walk_expr(self, e);
        }
    }
    let mut stores = Stores(HashSet::default());
    for m in modules.values() {
        stores.visit_body(&m.ast.body);
    }
    let mut subclasses: HashMap<&str, Vec<&str>> = HashMap::default();
    for (s, r) in records {
        for b in &r.bases {
            subclasses.entry(b.as_str()).or_default().push(s.as_str());
        }
    }
    // A class of the analyzed code whose instances find methods as usual.
    let usual = |c: &str| {
        records.get(c).is_some_and(|r| {
            r.class_decorators.is_empty()
                && !r.methods.contains_key("__getattribute__")
                && !r.remade
                && !r.made_by_other()
                && (r.mro || !r.multiple_bases)
                && !r.opaque.as_deref().is_some_and(|o| {
                    o.starts_with("base class")
                        || o.starts_with("an unsupported base")
                        || o.starts_with("a metaclass")
                        || o == "a custom __getattribute__"
                })
        })
    };
    // The method an instance of `class` finds by the name: `None` when the
    // MRO reaches a class from elsewhere or something unusual first.
    let lookup = |class: &str, name: &str| -> Option<String> {
        let r = records.get(class)?;
        for k in std::iter::once(class).chain(r.bases.iter().map(String::as_str)) {
            if !usual(k) {
                return None;
            }
            let kr = &records[k];
            let found = match kr.methods.get(name) {
                Some(d) if d == "property" => return None,
                Some(_) => privates::own_name(k, name),
                None => match kr.method_aliases.get(name) {
                    Some(target) => privates::own_name(k, target),
                    None if kr.body_names.contains(name) => return None,
                    None => continue,
                },
            };
            let symbol = format!("{k}.{found}");
            if callables.contains_key(&format!("{symbol}#2")) {
                return None;
            }
            return callables.contains_key(&symbol).then_some(symbol);
        }
        None
    };
    let mut resolved: HashSet<usize> = HashSet::default();
    let mut new_edges = Vec::new();
    for (i, class, name) in calls {
        if stores.0.contains(name.as_str()) {
            continue;
        }
        let Some(own) = lookup(class, &name) else {
            continue;
        };
        let mut targets = BTreeSet::from([own]);
        let mut known = true;
        for s in subclasses.get(class).into_iter().flatten() {
            match lookup(s, &name) {
                Some(t) => {
                    targets.insert(t);
                }
                None => known = false,
            }
        }
        if !known || targets.len() > MAX_CALL_TARGETS {
            continue;
        }
        let u = &graph.unresolved_calls[i];
        let resolution = if targets.len() == 1 {
            Resolution::Resolved
        } else {
            Resolution::Possible
        };
        for t in targets {
            let to = callables[&t].id.clone();
            new_edges.push(Edge {
                kind: EdgeKind::Calls,
                from: u.caller.clone(),
                to,
                resolution,
                callsite: Some(u.callsite.clone()),
                slot: None,
            });
        }
        resolved.insert(i);
    }
    if resolved.is_empty() {
        return;
    }
    let mut i = 0;
    graph.unresolved_calls.retain(|_| {
        i += 1;
        !resolved.contains(&(i - 1))
    });
    graph.edges.extend(new_edges);
    graph.edges.sort_by(Edge::by_id);
    graph.edges.dedup_by(|a, b| a.by_id(b).is_eq());
}

/// A call of a function made by `functools.singledispatch` may run each
/// function registered with it.
fn dispatched_calls(
    graph: &mut SnapshotGraph,
    callables: &BTreeMap<String, Callable>,
    dispatch: &dispatch::Dispatchers,
) {
    if dispatch.is_empty() {
        return;
    }
    let targets: HashMap<&str, Vec<&str>> = dispatch
        .iter()
        .filter_map(|d| {
            let to = dispatch.functions(d);
            let to = to.filter_map(|f| Some(callables.get(f)?.id.as_str()));
            Some((callables.get(d)?.id.as_str(), to.collect()))
        })
        .collect();
    let mut added = Vec::new();
    for e in &mut graph.edges {
        let calls = e.kind == EdgeKind::Calls;
        let Some(to) = targets
            .get(e.to.as_str())
            .filter(|to| calls && !to.is_empty())
        else {
            continue;
        };
        added.extend(e.callsite.iter().flat_map(|_c| {
            to.iter().map(|to| Edge {
                to: (*to).to_owned().into(),
                resolution: Resolution::Possible,
                ..e.clone()
            })
        }));
        e.resolution = Resolution::Possible;
    }
    if !added.is_empty() {
        add_calls(graph, added);
    }
}

/// `cache.set(k, v)` with a `set` the analyzed code defines puts nothing
/// into the object by itself: the values go into the method.
fn drop_calls_of_analyzed(
    g: &mut FlowGraph,
    graph: &SnapshotGraph,
    selves: &mut [MethodSelf],
    globals: &mut GlobalUses,
) {
    let outside: BTreeSet<&str> = graph
        .nodes
        .iter()
        .filter(|n| n.kind == NodeKind::External)
        .map(|n| n.id.as_str())
        .collect();
    let (mut known, mut other) = (BTreeSet::new(), BTreeSet::new());
    for e in graph.edges.iter().filter(|e| e.kind == EdgeKind::Calls) {
        if let Some(c) = &e.callsite
            && !c.construct.starts_with(IMPLICIT)
            && let Some(n) = g.nodes.get(c.id.as_str())
        {
            match outside.contains(e.to.as_str()) {
                true => other.insert(&n.span),
                false => known.insert(&n.span),
            };
        }
    }
    let calls: BTreeSet<&str> = g
        .nodes
        .iter()
        .filter(|(_, n)| {
            n.kind == NodeKind::Expression && known.contains(&n.span) && !other.contains(&n.span)
        })
        .map(|(id, _)| id.as_str())
        .collect();
    let added = &g.added_writes;
    g.param_writes
        .retain(|(w, _)| !(added.contains(w) && calls.contains(w.as_str())));
    g.added_writes.retain(|w| !calls.contains(w.as_str()));
    g.added_escapes.retain(|w| !calls.contains(w.as_str()));
    for m in selves {
        m.writes
            .retain(|w| w.assigned || !calls.contains(w.node.as_str()));
    }
    for (_, _, _, writes) in &mut globals.writes {
        writes.retain(|w| w.assigned || !calls.contains(w.node.as_str()));
    }
}

/// See `flow::FunctionFlow::operands`.
type Operands = BTreeMap<(u32, u32, Id), Vec<(Part, Id)>>;

/// The sources of the implicit calls of functions of the analyzed code, by
/// the function they are in.
fn implicit_sites<'g>(
    graph: &'g SnapshotGraph,
    modules: &BTreeMap<String, ParsedModule>,
) -> HashMap<&'g str, crate::fast::HashSet<TextRange>> {
    let own: crate::fast::HashSet<&str> = graph
        .nodes
        .iter()
        .filter(|n| n.kind == NodeKind::Function)
        .map(|n| n.id.as_str())
        .collect();
    let at: HashMap<&str, &ParsedModule> = modules.values().map(|m| (m.path.as_str(), m)).collect();
    let mut sites: HashMap<&str, crate::fast::HashSet<TextRange>> = HashMap::default();
    for e in graph.edges.iter().filter(|e| e.kind == EdgeKind::Calls) {
        if let Some(c) = &e.callsite
            && c.construct.starts_with(IMPLICIT)
            && own.contains(e.to.as_str())
            && let Some(s) = &c.source
            && let Some(range) = at.get(s.path.as_str()).and_then(|m| m.range(s))
        {
            sites.entry(e.from.as_str()).or_default().insert(range);
        }
    }
    sites
}

/// What an implicit call gives to the parameters of the method it calls:
/// (node, slot, parameter). `within` are the parts of its source, `call` the
/// node of the source and its slots when it is a call of code outside the
/// analyzed code (`len(rate)`).
fn implicit_args(
    does: &Implicit<'_>,
    within: Option<(&Operands, (u32, u32))>,
    call: Option<(&str, Option<&Slots>)>,
    info: &FnInfo,
) -> Vec<(Id, Id, Id)> {
    // See `handed_links`: a method gets its object, not the source.
    if info.bound && does.is_handed() {
        return Vec::new();
    }
    let params: Vec<&Id> = info
        .params
        .iter()
        .filter(|p| p.2 == flow::ParamKind::Positional)
        .map(|p| &p.1)
        .collect();
    let mut out = Vec::new();
    let mut give = |node: &str, slot: &str, part: Part| {
        let to = does.takes(part, params.len());
        out.extend(to.map(|p| (node.into(), slot.into(), params[p].clone())));
    };
    if let Some((node, Some(slots))) = call {
        for slot in slots.into_iter().filter(|s| *s != "func") {
            let index = slot.strip_prefix("args[").and_then(|s| s.strip_suffix(']'));
            // One given by its name is not the object of `getattr`.
            let index = index.and_then(|i| i.parse().ok()).unwrap_or(1);
            give(node, slot, Part::Argument(index));
        }
    }
    if let Some((parts, (start, end))) = within {
        let from = (start, end, Id::default());
        let here = parts.range(from..);
        for ((_, _, node), slots) in here.take_while(|((s, e, _), _)| (*s, *e) == (start, end)) {
            for (part, slot) in slots {
                give(node, slot, *part);
            }
        }
    }
    out
}

/// Functions whose flow is built before it is linked: the flows of all at
/// once would take as much memory as the linked graph.
const FLOWS_AT_ONCE: usize = 1024;

/// Most threads that build the flow of one snapshot; two snapshots are
/// built at the same time.
const MAX_FLOW_THREADS: usize = 4;

/// Stack of the thread the analysis runs on.
///
/// The parser, the syntax-tree passes and the evaluator recurse; the main
/// thread's stack (8 MB on Linux and macOS, 1 MB on Windows) is small for
/// them. `nesting` bounds how deep source text can nest;
/// the evaluator then needs about 4 KB per nesting level for each active
/// simulated call: 155 MB measured for 199 levels in a function that
/// recurses 200 deep, the most a scenario can ask for. The stack is address
/// space only: memory is committed as it is used.
pub(crate) const ANALYSIS_STACK_BYTES: usize = 512 << 20;

/// `f` of every index, computed on a few threads.
fn in_order<T: Send>(range: std::ops::Range<usize>, f: &(dyn Fn(usize) -> T + Sync)) -> Vec<T> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
    let threads = cores.div_ceil(2).min(MAX_FLOW_THREADS);
    if threads < 2 || range.len() < 64 {
        return range.map(f).collect();
    }
    let next = AtomicUsize::new(range.start);
    let work = || {
        let mut done = Vec::new();
        loop {
            let from = next.fetch_add(16, Ordering::Relaxed);
            if from >= range.end {
                return done;
            }
            done.extend((from..range.end.min(from + 16)).map(|i| (i, f(i))));
        }
    };
    let mut done = std::thread::scope(|scope| {
        // Without a thread the others (or this one) do its part.
        let others: Vec<_> = (1..threads)
            .filter_map(|_| {
                std::thread::Builder::new()
                    .stack_size(ANALYSIS_STACK_BYTES)
                    .spawn_scoped(scope, work)
                    .ok()
            })
            .collect();
        let mut done = work();
        for t in others {
            done.extend(t.join().unwrap_or_else(|p| std::panic::resume_unwind(p)));
        }
        done
    });
    done.sort_unstable_by_key(|(i, _)| *i);
    done.into_iter().map(|(_, x)| x).collect()
}

/// Flow of every function, linked through call sites (ARG_TO_PARAM,
/// RETURN_TO_CALL) using the CALLS edges of the snapshot graph.
fn build_flow(
    modules: &BTreeMap<String, ParsedModule>,
    scopes: &[Scope],
    callables: &BTreeMap<String, Callable>,
    graph: &SnapshotGraph,
    enums: &enums::EnumIndex,
    (side, found): (Side, &HandedFound),
) -> (FlowGraph, CallShapes) {
    let mut g = FlowGraph::default();
    // Labels, paths in the syntax and slots are the same in many functions.
    let mut known = Known::default();
    let mut infos: HashMap<Id, FnInfo> = HashMap::default();
    let mut selves: Vec<MethodSelf> = Vec::new();
    let mut receivers: std::collections::BTreeSet<Id> = std::collections::BTreeSet::new();
    // Functions that return a new container, given that the calls listed
    // do (see `flow::FunctionFlow::fresh_return`), by callable id.
    let mut fresh_returns: HashMap<Id, std::collections::BTreeSet<Id>> = HashMap::default();
    let mut globals = GlobalUses::default();
    let on_classes = on_classes::OnClasses::of(modules);
    // Parameters with an object as their default.
    let mut defaults: BTreeSet<Id> = BTreeSet::new();
    let mut handed = Handed::of(callables, found);
    // Arguments that give an attribute's or a module-level name's object,
    // with the calling function (see `flow::FunctionFlow::attr_args`).
    let mut attr_args: BTreeMap<(Id, Id), (flow::ArgObject, Id)> = BTreeMap::new();
    // Parameter node -> the calls only which may keep its object, and
    // whether its function is a coroutine function (see
    // `flow::FunctionFlow::param_keeps`); escapes that follow when no callee
    // keeps a container (see `flow::FunctionFlow::kept_escapes`).
    let mut param_keeps: HashMap<Id, (Option<std::collections::BTreeSet<Id>>, bool)> =
        HashMap::default();
    let mut kept_escapes: Vec<(Id, Id, std::collections::BTreeSet<Id>)> = Vec::new();
    let sites = implicit_sites(graph, modules);
    let no_sites = crate::fast::HashSet::default();
    // Function -> the parts of the sources of its implicit calls.
    let mut operands: HashMap<Id, Operands> = HashMap::default();
    let functions = scopes.iter().filter_map(|scope| {
        let module = modules.get(scope.module.as_str())?;
        let root = scope_root(&module.ast, scope)?;
        let AnyNodeRef::StmtFunctionDef(def) = root else {
            return None;
        };
        Some((scope, module, root, def))
    });
    let functions: Vec<_> = functions.collect();
    let flow_of = |i: usize| {
        let (scope, module, root, def) = functions[i];
        let id = callables.get(scope.symbol.as_str()).map(|c| c.id.as_str());
        let sites = id.and_then(|id| sites.get(id)).unwrap_or(&no_sites);
        flow::build(&scope.symbol, def, root, module, side.prefix(), sites)
    };
    let flows = (0..functions.len())
        .step_by(FLOWS_AT_ONCE)
        .flat_map(|from| {
            let to = functions.len().min(from + FLOWS_AT_ONCE);
            in_order(from..to, &flow_of)
        });
    for (&(scope, module, _, def), mut f) in functions.iter().zip(flows) {
        let symbol = Id::from(&scope.symbol);
        if !f.operands.is_empty() {
            operands.insert(symbol.clone(), std::mem::take(&mut f.operands));
        }
        handed.add(scope, &mut f);
        globals.add(scope, &module.path, &mut f, callables);
        for (k, o) in std::mem::take(&mut f.attr_args) {
            attr_args.insert(k, (o, symbol.clone()));
        }
        g.functions.insert(symbol.clone());
        if !f.incomplete.is_empty() {
            g.incomplete.insert(symbol.clone(), f.incomplete.clone());
        }
        for e in &f.escapes {
            let kind = f
                .escape_kinds
                .get(e)
                .copied()
                .unwrap_or(WriteGap::OtherObject);
            g.escape(e.clone(), kind);
        }
        g.param_writes.append(&mut f.param_writes);
        kept_escapes.append(&mut f.kept_escapes);
        g.added_writes.append(&mut f.added_writes);
        g.added_escapes.append(&mut f.added_escapes);
        g.raised.append(&mut f.raised);
        g.held_writes.append(&mut f.held_writes);
        g.owned_args.append(&mut f.owned_args);
        let decorator_names: Vec<Id> = def
            .decorator_list
            .iter()
            .map(|d| module.text[d.expression.range()].into())
            .collect();
        for p in def.parameters.iter_non_variadic_params() {
            let name = p.parameter.name.id.as_str();
            if p.default.as_deref().is_some_and(|d| !flow::is_literal(d))
                && let Some((_, id, _)) = f.params.iter().find(|x| x.0 == name)
            {
                defaults.insert(id.clone());
            }
        }
        let is_static = decorator_names.iter().any(|d| d == "staticmethod");
        let base = scope.symbol.split('#').next().unwrap_or(&scope.symbol);
        let in_class = base
            .rsplit_once('.')
            .and_then(|(parent, _)| callables.get(parent))
            .is_some_and(|c| c.kind == NodeKind::Class);
        let decorated = decorator_names
            .iter()
            .any(|d| d != "staticmethod" && d != "classmethod");
        // A decorator may give the same object at every call (a cache).
        if !decorated
            && let (Some(c), Some(calls)) =
                (callables.get(scope.symbol.as_str()), f.fresh_return.take())
        {
            fresh_returns.insert(c.id.as_str().into(), calls);
        }
        // A decorator may keep the arguments (a cache).
        for (p, calls) in std::mem::take(&mut f.param_keeps) {
            param_keeps.insert(p, (calls.filter(|_| !decorated), def.is_async));
        }
        let instance_method =
            in_class && !is_static && !decorator_names.iter().any(|d| d == "classmethod");
        selves.push(MethodSelf {
            symbol: symbol.clone(),
            class: instance_method
                .then(|| base.rsplit_once('.').map(|(c, _)| c.into()))
                .flatten(),
            module: scope.module.as_str().into(),
            path: module.path.as_str().into(),
            writes: std::mem::take(&mut f.self_writes),
            reads: std::mem::take(&mut f.attr_reads),
            passed: std::mem::take(&mut f.self_passed),
        });
        let mut returns = Vec::new();
        for (id, mut n) in std::mem::take(&mut f.nodes) {
            let own = [&mut n.label, &mut n.expression, &mut n.path];
            own.into_iter()
                .chain(n.args.iter_mut().map(|(slot, _)| slot))
                .for_each(|text| known.share(text));
            n.args.shrink_to_fit();
            let kind = match n.kind {
                flow::FlowKind::Parameter => NodeKind::Parameter,
                flow::FlowKind::Expression => NodeKind::Expression,
                flow::FlowKind::Condition => NodeKind::Condition,
                flow::FlowKind::Return => NodeKind::Return,
                flow::FlowKind::Callsite => NodeKind::Callsite,
            };
            if kind == NodeKind::Return {
                returns.push(id.clone());
            }
            if n.receiver {
                receivers.insert(id.clone());
            }
            g.nodes.insert(
                id,
                FlowNodeInfo {
                    function: symbol.clone(),
                    kind,
                    label: n.label,
                    expression: n.expression,
                    span: n.span,
                    path: n.path,
                    key: n.key,
                    args: n.args,
                },
            );
        }
        for (from, to) in std::mem::take(&mut f.nested_defaults) {
            g.links.push(FlowLink {
                from,
                to,
                kind: EdgeKind::DefUse,
                slot: None,
                resolution: Resolution::Possible,
            });
        }
        for mut e in std::mem::take(&mut f.edges) {
            e.slot.iter_mut().for_each(|slot| known.share(slot));
            g.links.push(FlowLink {
                from: e.from,
                to: e.to,
                kind: match e.kind {
                    flow::FlowEdgeKind::DefUse => EdgeKind::DefUse,
                    flow::FlowEdgeKind::ControlDep => EdgeKind::ControlDep,
                },
                slot: e.slot,
                resolution: Resolution::Resolved,
            });
        }
        if let Some(c) = callables.get(scope.symbol.as_str()) {
            infos.insert(
                c.id.as_str().into(),
                FnInfo {
                    params: f.params,
                    returns,
                    bound: in_class && !is_static,
                    instance: instance_method,
                    required: (!in_class).then(|| {
                        let ps = &def.parameters;
                        let ps = ps.posonlyargs.iter().chain(&ps.args);
                        ps.filter(|p| p.default.is_none()).count()
                    }),
                    held: !in_class && on_classes.holds(&scope.symbol),
                    decorated,
                },
            );
        }
    }

    drop(known);
    // A nested function defined twice has no node by its plain name.
    let nodes = &g.nodes;
    g.links
        .retain(|l| nodes.contains_key(&l.to) && nodes.contains_key(&l.from));
    drop_calls_of_analyzed(&mut g, graph, &mut selves, &mut globals);
    closure_links(&mut g, &globals);
    // Argument slots used at each call node.
    let mut slots: HashMap<Id, Slots> = HashMap::default();
    for l in &g.links {
        if l.kind == EdgeKind::DefUse
            && let Some(s) = &l.slot
            && !s.starts_with(flow::OPERAND)
            && g.nodes
                .get(&l.to)
                .is_some_and(|n| n.kind == NodeKind::Callsite)
        {
            slots.entry(l.to.clone()).or_default().insert(s.clone());
        }
    }
    // Nothing in the function defines a name of the module or of a function
    // around it given as an argument (`f(CACHE)`).
    for (_, _, _, reads) in &globals.reads {
        for r in reads {
            if let (Some(call), Some(slot)) = (&r.consumer, &r.slot)
                && !slot.starts_with(flow::OPERAND)
                && g.nodes
                    .get(call)
                    .is_some_and(|n| n.kind == NodeKind::Callsite)
            {
                slots.entry(call.clone()).or_default().insert(slot.clone());
            }
        }
    }
    // A new container made in the argument (`f({"k": 1})`) may have no
    // definition flowing into the call: its slot still binds the parameter,
    // so that writes into it are followed back (see `param_write_back`).
    for (call, slot) in g.owned_args.keys() {
        if g.nodes
            .get(call)
            .is_some_and(|n| n.kind == NodeKind::Callsite)
        {
            slots.entry(call.clone()).or_default().insert(slot.clone());
        }
    }
    let mut linked: crate::fast::HashSet<Id> = crate::fast::HashSet::default();
    let mut new_links = Vec::new();
    let symbol_of: HashMap<&str, String> = callables
        .iter()
        .map(|(s, c)| (c.id.as_str(), s.clone()))
        .collect();
    // Flow nodes by function, for finding the node around an implicit call.
    let mut nodes_of: HashMap<&str, Vec<(&Id, &FlowNodeInfo)>> = HashMap::default();
    for (id, n) in &g.nodes {
        if n.kind != NodeKind::Parameter {
            nodes_of
                .entry(n.function.as_str())
                .or_default()
                .push((id, n));
        }
    }
    let class_names: crate::fast::HashSet<&str> = callables
        .iter()
        .filter(|(_, c)| c.kind == NodeKind::Class)
        .map(|(s, _)| s.rsplit('.').next().unwrap_or(s))
        .collect();
    let modules_at: HashMap<&str, &ParsedModule> =
        modules.values().map(|m| (m.path.as_str(), m)).collect();
    // Calls of classes with a generated `__init__`, or that of a base of
    // other code.
    let mut made: Vec<(&str, &str)> = Vec::new();
    let module_of: HashMap<&str, &str> = selves
        .iter()
        .map(|m| (m.symbol.as_str(), m.module.as_str()))
        .collect();
    // Callables each call node may call.
    let mut call_targets: HashMap<&str, Vec<&str>> = HashMap::default();
    for e in graph.edges.iter().filter(|e| e.kind == EdgeKind::Calls) {
        let Some(cs) = &e.callsite else { continue };
        if !cs.construct.starts_with(IMPLICIT) {
            call_targets
                .entry(cs.id.as_str())
                .or_default()
                .push(e.to.as_str());
        }
        let Some(info) = infos.get(e.to.as_str()) else {
            // `Event(rate=v)` calls the `__init__` of a base of other code.
            let class = symbol_of.get(e.to.as_str()).cloned().or_else(|| {
                let n = g
                    .nodes
                    .get(cs.id.as_str())
                    .filter(|_| e.to.ends_with(".__init__"))?;
                let module = module_of.get(n.function.as_str())?;
                instance_class(enums, module, &n.label).map(str::to_owned)
            });
            if let Some((class, r)) = class.and_then(|c| enums.records.get_key_value(c.as_str()))
                && !r.methods.contains_key("__init__")
                && !r.bases.iter().any(|b| {
                    let b = enums.records.get(b);
                    b.is_some_and(|b| b.methods.contains_key("__init__"))
                })
            {
                made.push((cs.id.as_str(), class.as_str()));
            }
            continue;
        };
        if cs.construct.starts_with(IMPLICIT) {
            // No call expression: the callee's return value flows into the
            // innermost flow node around the site (an f-string in an
            // assignment, a truth test in a condition, an operand in a return).
            let (Some(site), Some(caller)) = (&cs.source, symbol_of.get(e.from.as_str())) else {
                continue;
            };
            let container = nodes_of
                .get(caller.as_str())
                .into_iter()
                .flatten()
                .copied()
                .filter(|(_, n)| crate::analysis::value::span_contains(&n.span, site))
                .min_by_key(|(id, n)| {
                    (
                        n.span.end_line - n.span.start_line,
                        n.span.end_column.abs_diff(n.span.start_column),
                        (*id).clone(),
                    )
                });
            let callee = symbol_of.get(e.to.as_str()).map_or("", String::as_str);
            let within = operands.get(caller.as_str()).and_then(|o| {
                let range = modules_at.get(site.path.as_str())?.range(site)?;
                let at = (range.start().to_u32(), range.end().to_u32());
                Some((o, at))
            });
            let call = container.filter(|(_, n)| n.kind == NodeKind::Callsite && n.span == *site);
            let call = call.map(|(id, _)| (id.as_str(), slots.get(id)));
            let does = Implicit::of(&cs.construct, callee);
            let args = does.map(|d| implicit_args(&d, within, call, info));
            for (from, slot, to) in args.into_iter().flatten() {
                new_links.push(FlowLink {
                    from,
                    to,
                    kind: EdgeKind::ArgToParam,
                    slot: Some(slot),
                    resolution: Resolution::Possible,
                });
            }
            if let Some((cid, cn)) = container {
                let slot = if cn.kind == NodeKind::Callsite {
                    cn.args
                        .iter()
                        .find(|(_, s)| crate::analysis::value::span_contains(s, site))
                        .map(|(s, _)| s.clone())
                } else {
                    None
                };
                let res = if info.decorated {
                    Resolution::Possible
                } else {
                    e.resolution
                };
                for r in &info.returns {
                    new_links.push(FlowLink {
                        from: r.clone(),
                        to: cid.clone(),
                        kind: EdgeKind::ReturnToCall,
                        slot: slot.clone(),
                        resolution: res,
                    });
                }
            }
            continue;
        }
        if !g.nodes.contains_key(cs.id.as_str()) {
            continue;
        }
        linked.insert(cs.id.as_str().into());
        new_links.extend(call_links(
            &g.nodes,
            info,
            (e, &cs.id),
            slots.get(cs.id.as_str()),
            receivers.contains(cs.id.as_str()),
            &|c| class_names.contains(c),
            &|n| on_classes.has(n),
        ));
    }
    g.links.extend(new_links);
    let known = handed_links(
        &mut g,
        &handed,
        &globals,
        &infos,
        (&slots, &linked),
        &mut attr_args,
        (modules, callables, graph, enums),
    );
    lambda_links(&mut g, &handed, &slots, &linked, (modules, graph, &infos));
    let kept = free_kept_escapes(&mut g, &linked, &param_keeps, &kept_escapes);
    g.opaque_calls = g
        .nodes
        .iter()
        .filter(|(id, n)| n.kind == NodeKind::Callsite && !linked.contains(id.as_str()))
        .map(|(id, _)| id.clone())
        .collect();
    held_param_writes(&g, &attr_args, &mut selves, &mut globals);
    // The value parameter of each property setter (`@x.setter def x(self,
    // v)`), by `class.property`.
    let setter_params: HashMap<Id, Id> = enums
        .records
        .iter()
        .flat_map(|(class, r)| {
            r.property_setters
                .iter()
                .map(move |(name, setter)| (class, name, setter))
        })
        .filter_map(|(class, name, setter)| {
            let c = callables.get(&format!("{class}.{setter}"))?;
            let p = infos.get(c.id.as_str())?.params.get(1)?;
            Some((format!("{class}.{name}").into(), p.1.clone()))
        })
        .collect();
    // Parameter number `i` of the `__post_init__` of a class, after `self`.
    let hook_param = |class: &str, i: usize| {
        let (symbol, _) = enums.find_method(class, "__post_init__")?;
        let c = callables.get(symbol.as_str())?;
        Some(infos.get(c.id.as_str())?.params.get(i + 1)?.1.clone())
    };
    let prefix = side.prefix();
    let held = |s: &str| on_classes.holds(s);
    record_links(
        &mut g,
        &made,
        &slots,
        &selves,
        enums,
        prefix,
        (&hook_param, &held),
    );
    self_attributes(
        &mut g,
        &selves,
        &setter_params,
        modules,
        graph,
        enums,
        side.prefix(),
    );
    nonlocal_links(&mut g, &globals);
    global_links(&mut g, globals, &selves, modules, enums, side.prefix());
    let attr_sites: crate::fast::HashSet<(Id, Id)> = attr_args.into_keys().collect();
    let uncalled = uncalled_functions(modules, callables, graph);
    param_write_back(&mut g, &attr_sites, &uncalled);
    g.given_back.defaults = defaults;
    // A write into a parameter's object that a call may keep is one place
    // the flow does not follow, not two (the call, and the callers).
    for (v, w) in kept {
        if g.escapes.contains(v.as_str()) {
            g.escapes.remove(w.as_str());
            g.escape_kinds.remove(w.as_str());
        }
    }
    held_writes(&mut g, &fresh_returns, &call_targets);
    g.links.sort();
    g.links.dedup();
    let class_names = class_names.into_iter().map(Id::from).collect();
    let Handed {
        mut held, packed, ..
    } = handed;
    held.retain(|key, _| !known.contains(key));
    let mut held_by_name: HashMap<Id, Vec<(Id, Id)>> = HashMap::default();
    for (key, (method, called)) in &held {
        let object = called.then_some("__call__");
        for name in method.as_deref().into_iter().chain(object) {
            let named = held_by_name.entry(name.into()).or_default();
            named.push(key.clone());
        }
    }
    let shapes = CallShapes {
        infos,
        slots,
        held: held.into_keys().collect(),
        held_by_name,
        packed,
        receivers,
        class_names,
        on_classes: on_classes.owned(),
    };
    (g, shapes)
}

/// The argument slots used at a call, in order: a few, and there are a great
/// many calls.
#[derive(Default)]
struct Slots(Vec<Id>);

impl Slots {
    fn insert(&mut self, slot: Id) {
        if let Err(at) = self.0.binary_search(&slot) {
            self.0.insert(at, slot);
        }
    }
}

impl<'s> IntoIterator for &'s Slots {
    type Item = &'s Id;
    type IntoIter = std::slice::Iter<'s, Id>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

/// What `call_links` needs of the functions and the calls to link calls found
/// later.
#[derive(Default)]
pub(crate) struct CallShapes {
    infos: HashMap<Id, FnInfo>,
    slots: HashMap<Id, Slots>,
    receivers: std::collections::BTreeSet<Id>,
    class_names: crate::fast::HashSet<Id>,
    /// Attributes set on classes, and whether by computed name too (see
    /// `on_classes`).
    on_classes: (crate::fast::HashSet<String>, bool),
    /// Arguments that may be methods of objects, or objects that are called:
    /// (call node, slot), and by the name of the method (see `Handed`).
    held: BTreeSet<(Id, Id)>,
    held_by_name: HashMap<Id, Vec<(Id, Id)>>,
    packed: crate::fast::HashSet<(Id, Id)>,
}

impl CallShapes {
    /// The arguments of a call that may be functions.
    fn given_to(&self, call: &str) -> impl Iterator<Item = &(Id, Id)> {
        let from = (call.into(), Id::default());
        self.held.range(from..).take_while(move |(c, _)| c == call)
    }

    /// The arguments that may be the function of a symbol.
    fn given_by_name(&self, symbol: &str) -> impl Iterator<Item = &(Id, Id)> {
        let base = symbol.split('#').next().unwrap_or(symbol);
        let name = base.rsplit('.').next().unwrap_or(base);
        self.held_by_name.get(name).into_iter().flatten()
    }

    /// The links of a call of code outside the analyzed code to a function
    /// it gets at a slot.
    fn handed(
        &self,
        nodes: &BTreeMap<Id, FlowNodeInfo>,
        (call, at): &(Id, Id),
        f: &HandedFunction,
    ) -> Vec<FlowLink> {
        let (Some(n), Some(info)) = (nodes.get(call), self.infos.get(&f.id)) else {
            return Vec::new();
        };
        let callee = n.label.rsplit('.').next().unwrap_or(&n.label).trim();
        let link = |from: &str, to: &str, kind: EdgeKind, slot: Option<&Id>| FlowLink {
            from: from.into(),
            to: to.into(),
            kind,
            slot: slot.cloned(),
            resolution: Resolution::Possible,
        };
        let mut out = Vec::new();
        for slot in self.slots.get(call).into_iter().flatten() {
            let packed = self.packed.contains(&(call.clone(), slot.clone()));
            for p in handed_params(&info.params, callee, (at, slot, packed), f.offset) {
                out.push(link(call, p, EdgeKind::ArgToParam, Some(slot)));
            }
        }
        if let Some(object) = f.object(info) {
            out.push(link(call, object, EdgeKind::ArgToParam, Some(at)));
        }
        // What `partial` gives returns it when it is called.
        let later = callee == "partial" && at == "args[0]";
        if !later && !RESULT_UNUSED.contains(&callee) {
            let returns = info.returns.iter();
            out.extend(returns.map(|r| link(r, call, EdgeKind::ReturnToCall, None)));
        }
        out
    }
    fn links(&self, nodes: &BTreeMap<Id, FlowNodeInfo>, e: &Edge) -> Vec<FlowLink> {
        let (Some(cs), Some(info)) = (&e.callsite, self.infos.get(e.to.as_str())) else {
            return Vec::new();
        };
        if !nodes.contains_key(cs.id.as_str()) {
            return Vec::new();
        }
        call_links(
            nodes,
            info,
            (e, &cs.id),
            self.slots.get(cs.id.as_str()),
            self.receivers.contains(cs.id.as_str()),
            &|c| self.class_names.contains(c),
            &|n| self.on_classes.1 || self.on_classes.0.contains(n),
        )
    }
}

/// The links of a call to a function: its arguments to the parameters, and
/// what the function returns to the call.
fn call_links(
    nodes: &BTreeMap<Id, FlowNodeInfo>,
    info: &FnInfo,
    (e, call): (&Edge, &str),
    slots: Option<&Slots>,
    has_receiver: bool,
    is_class: &dyn Fn(&str) -> bool,
    on_class: &dyn Fn(&str) -> bool,
) -> Vec<FlowLink> {
    let mut new_links = Vec::new();
    let base = if info.decorated {
        Resolution::Possible
    } else {
        e.resolution
    };
    for r in &info.returns {
        new_links.push(FlowLink {
            from: r.clone(),
            to: call.into(),
            kind: EdgeKind::ReturnToCall,
            slot: None,
            resolution: base,
        });
    }
    // `methodcaller("run", x)`: what it gives calls the method with `x`.
    let label = nodes.get(call).map_or("", |n| n.label.as_str());
    let holds = label.rsplit('.').next() == Some(METHOD_CALLER);
    let positional: Vec<&(Id, Id, flow::ParamKind)> = info
        .params
        .iter()
        .filter(|p| p.2 == flow::ParamKind::Positional)
        .collect();
    let find = |kind: flow::ParamKind| info.params.iter().find(|p| p.2 == kind);
    // `Base.run(obj, x)`: the object is the first argument.
    let through_class = info.instance
        && nodes.get(call).is_some_and(|n| {
            let mut parts = n.label.rsplit('.');
            let method = parts.next();
            e.to.ends_with(&format!(".{}", method.unwrap_or("")))
                && parts.next().is_some_and(|c| is_class(c.trim()))
        });
    let mut offset = usize::from(info.bound && !through_class && !holds);
    let has_receiver = has_receiver && !through_class;
    // A function the class of the object holds (`Shape.area = compute`)
    // gets the object first; one the object holds does not.
    let given = slots.into_iter().flatten();
    let given = given.filter(|s| s.starts_with("args[")).count();
    // `f(self, x)` for a method held as its class holds it.
    if info.instance
        && !has_receiver
        && !e.to.ends_with(".__init__")
        && given == positional.len()
        && find(flow::ParamKind::VarArgs).is_none()
    {
        offset = 0;
    }
    let mut label_parts = label.rsplit('.');
    let name = label_parts.next().unwrap_or_default().trim();
    // (`methodcaller` gives the object in place of the name.)
    let method = info.required.is_some()
        && !holds
        && if has_receiver {
            on_class(name) && !label_parts.next().is_some_and(|c| is_class(c.trim()))
        } else {
            // `area = shape.area`, `area(x)`
            info.held && e.to.rsplit('.').next() != Some(name)
        }
        && (given < positional.len() || find(flow::ParamKind::VarArgs).is_some());
    let mut offsets = vec![offset];
    let unpacked = |slot: &str| matches!(slot, "args[*]" | "kw:*");
    if method {
        let named = slots.into_iter().flatten();
        let named = named.filter(|s| s.starts_with("kw:")).count();
        let any = slots.into_iter().flatten().any(|s| unpacked(s));
        if !any && info.required.is_some_and(|n| given + named < n) {
            offsets.clear();
        }
        offsets.push(1);
    }
    let least = offsets.iter().min().copied().unwrap_or_default();
    let args = nodes.get(call).map_or(&[][..], |n| &n.args);
    for slot in slots.into_iter().flatten() {
        if holds && matches!(slot.as_str(), "args[0]" | "func" | "receiver") {
            continue;
        }
        let mut targets: Vec<(&Id, Resolution)> = Vec::new();
        if slot == "receiver" {
            if (info.bound || method)
                && has_receiver
                && let Some(p) = positional.first()
            {
                targets.push((&p.1, base));
            } else if method && let Some(p) = find(flow::ParamKind::VarArgs) {
                targets.push((&p.1, base));
            }
        } else if slot == "func" {
            // A method held as a value (`getattr(shape, "area")()`,
            // `f = shape.area; f()`) has its object.
            if (info.instance || info.held && method)
                && !e.to.ends_with(".__init__")
                && let Some(p) = positional.first()
            {
                targets.push((&p.1, Resolution::Possible));
            }
        } else if unpacked(slot) || after_unpacked(args, slot) {
            let to = unpacked_params(&info.params, args, slot == "kw:*", least);
            targets.extend(to.into_iter().map(|p| (p, Resolution::Possible)));
        } else if let Some(i) = slot
            .strip_prefix("args[")
            .and_then(|s| s.strip_suffix(']'))
            .and_then(|s| s.parse::<usize>().ok())
        {
            for offset in &offsets {
                match positional.get(i + offset) {
                    Some(p) => targets.push((&p.1, base)),
                    None => {
                        if let Some(p) = find(flow::ParamKind::VarArgs) {
                            targets.push((&p.1, base));
                        }
                    }
                }
            }
        } else if let Some(name) = slot.strip_prefix("kw:") {
            match info.params.iter().find(|p| {
                p.0 == name
                    && matches!(
                        p.2,
                        flow::ParamKind::Positional | flow::ParamKind::KeywordOnly
                    )
            }) {
                Some(p) => targets.push((&p.1, base)),
                None => {
                    if let Some(p) = find(flow::ParamKind::VarKwargs) {
                        targets.push((&p.1, base));
                    }
                }
            }
        }
        for (param, res) in targets {
            new_links.push(FlowLink {
                from: call.into(),
                to: param.clone(),
                kind: EdgeKind::ArgToParam,
                slot: Some(slot.clone()),
                resolution: res,
            });
        }
    }
    new_links
}

/// Rounds of proving that functions return a new container through the
/// calls they return the results of; functions past it are not proven.
const MAX_FRESH_ROUNDS: usize = 64;

/// Item stores into what calls returned (see `FlowGraph::held_writes`) stay
/// followed when every function each call may call returns `None` or a
/// dict, list or set no other code holds (through such calls in turn, not
/// through recursion). Otherwise the container may be one other code holds
/// too (an entry of a cache, an attribute's object): the flow stops at the
/// write, which is an escape, so the whole object is not taken as changed.
fn held_writes(
    g: &mut FlowGraph,
    fresh_returns: &HashMap<Id, std::collections::BTreeSet<Id>>,
    call_targets: &HashMap<&str, Vec<&str>>,
) {
    use crate::fast::HashSet;
    if g.held_writes.is_empty() {
        return;
    }
    let new = |call: &str, proven: &HashSet<&str>| {
        call_targets
            .get(call)
            .is_some_and(|t| !t.is_empty() && t.iter().all(|f| proven.contains(f)))
    };
    let mut proven: HashSet<&str> = HashSet::default();
    for _ in 0..MAX_FRESH_ROUNDS {
        let more: Vec<&str> = fresh_returns
            .iter()
            .filter(|(f, calls)| {
                !proven.contains(f.as_str()) && calls.iter().all(|c| new(c, &proven))
            })
            .map(|(f, _)| f.as_str())
            .collect();
        if more.is_empty() {
            break;
        }
        proven.extend(more);
    }
    let mut stopped: HashSet<Id> = HashSet::default();
    for h in std::mem::take(&mut g.held_writes) {
        if h.calls.iter().all(|c| new(c, &proven)) {
            continue;
        }
        if let Some(f) = g.nodes.get(&h.write).map(|n| n.function.clone()) {
            g.incomplete
                .entry(f)
                .or_default()
                .insert(flow::ATTRIBUTE_WRITE.into());
        }
        for v in h.values {
            g.escape(v, WriteGap::CallResult);
        }
        stopped.insert(h.write);
    }
    if !stopped.is_empty() {
        g.links
            .retain(|l| !(l.kind == EdgeKind::DefUse && stopped.contains(l.to.as_str())));
    }
}

/// Writes into the object a parameter gives (see `FlowGraph::param_writes`)
/// where a caller passes the object an attribute or a module-level name
/// holds, or an object in it (`fill(self.store, n)`, through the callers'
/// own parameters in turn): writes into that attribute or name, followed
/// to its reads or left escapes as the caller's own would be (see
/// `self_attributes` and `global_links`).
fn held_param_writes(
    g: &FlowGraph,
    attr_args: &BTreeMap<(Id, Id), (flow::ArgObject, Id)>,
    selves: &mut [MethodSelf],
    globals: &mut GlobalUses,
) {
    use crate::fast::HashSet;
    use std::collections::VecDeque;
    if attr_args.is_empty() || g.param_writes.is_empty() {
        return;
    }
    let mut callers: HashMap<&str, Vec<(&str, &str)>> = HashMap::default();
    for l in &g.links {
        if let (EdgeKind::ArgToParam, Some(slot)) = (l.kind, l.slot.as_deref()) {
            callers
                .entry(l.to.as_str())
                .or_default()
                .push((l.from.as_str(), slot));
        }
    }
    let mut queue: VecDeque<(&str, &str)> = g
        .param_writes
        .iter()
        .map(|(w, p)| (w.as_str(), p.as_str()))
        .collect();
    let mut seen: HashSet<(&str, &str)> = HashSet::default();
    // (caller, write node, key of the object) -> the object.
    let mut derived: BTreeMap<(Id, Id, Id), flow::ArgObject> = BTreeMap::new();
    while let Some((w, p)) = queue.pop_front() {
        if !seen.insert((w, p)) || seen.len() > MAX_PARAM_WRITE_BACK {
            continue;
        }
        for &(call, slot) in callers.get(p).map_or(&[][..], Vec::as_slice) {
            let key = (call.into(), slot.into());
            match (g.owned_args.get(&key), attr_args.get(&key)) {
                (Some(Some(param)), _) => queue.push_back((w, param.as_str())),
                (_, Some((o, caller))) => {
                    derived.insert(
                        (caller.clone(), w.into(), format!("{o:?}").into()),
                        o.clone(),
                    );
                }
                _ => {}
            }
        }
    }
    for ((caller, w, _), o) in derived {
        let assigned = !g.added_writes.contains(w.as_str());
        match o {
            flow::ArgObject::Attr {
                attr,
                via_self,
                depth,
            } => {
                if let Some(m) = selves.iter_mut().find(|m| m.symbol == caller) {
                    m.writes.push(flow::SelfWrite {
                        attr,
                        node: w,
                        into: if depth == 0 {
                            flow::WriteInto::Object
                        } else {
                            flow::WriteInto::Nested
                        },
                        assigned,
                        via_self,
                        param: None,
                        depth,
                        receiver: None,
                    });
                }
            }
            flow::ArgObject::Global { name, depth } => {
                let write = flow::GlobalWrite {
                    name,
                    node: w,
                    rebind: false,
                    fresh: false,
                    assigned,
                    depth,
                };
                if let Some(e) = globals.writes.iter_mut().find(|e| e.0 == caller) {
                    e.3.push(write);
                } else if let Some((_, module, enclosing, _)) =
                    globals.reads.iter().find(|e| e.0 == caller)
                {
                    let entry = (
                        caller.clone(),
                        module.clone(),
                        enclosing.clone(),
                        vec![write],
                    );
                    globals.writes.push(entry);
                }
            }
        }
    }
}

/// Functions no analyzed code calls or names (by any name it loads or
/// spells in a string), dunder methods aside: code from elsewhere calls
/// them (a route, a hook, an entry point).
fn uncalled_functions(
    modules: &BTreeMap<String, ParsedModule>,
    callables: &BTreeMap<String, Callable>,
    graph: &SnapshotGraph,
) -> crate::fast::HashSet<String> {
    use crate::fast::HashSet;
    use ruff_python_ast::visitor::{Visitor, walk_expr};
    use ruff_python_ast::{Expr, ExprContext};
    struct Names<'m>(HashSet<&'m str>);
    impl<'m> Visitor<'m> for Names<'m> {
        fn visit_expr(&mut self, e: &'m Expr) {
            match e {
                Expr::Name(n) if n.ctx == ExprContext::Load => {
                    self.0.insert(n.id.as_str());
                }
                Expr::Attribute(a) if a.ctx == ExprContext::Load => {
                    self.0.insert(a.attr.as_str());
                }
                Expr::StringLiteral(s) => {
                    self.0.insert(s.value.to_str());
                }
                _ => {}
            }
            walk_expr(self, e);
        }
    }
    let called: HashSet<&str> = graph
        .edges
        .iter()
        .filter(|e| e.kind == EdgeKind::Calls)
        .map(|e| e.to.as_str())
        .collect();
    let mut names = Names(HashSet::default());
    for m in modules.values() {
        for s in &m.ast.body {
            names.visit_stmt(s);
        }
    }
    callables
        .iter()
        .filter(|(id, c)| {
            let base = id.split('#').next().unwrap_or(id);
            let short = base.rsplit('.').next().unwrap_or(base);
            c.kind == NodeKind::Function
                && !called.contains(id.as_str())
                && !short.starts_with("__")
                && !names.0.contains(short)
        })
        .map(|(id, _)| id.clone())
        .collect()
}

/// Most (write, parameter) pairs followed back to callers in one graph;
/// writes past it stay escapes.
const MAX_PARAM_WRITE_BACK: usize = 20_000;

/// Follow the writes into a container a reference to which was given only
/// to calls of the analyzed code (see `flow::FunctionFlow::kept_escapes`)
/// when no callee may keep one: each call's argument goes to parameters
/// only calls may keep (see `flow::FunctionFlow::param_keeps`), and so on
/// through the calls those are given to. A coroutine's arguments are held
/// until it is awaited, so its call is awaited right away. Other code may
/// keep what it gives an analyzed function (`partial(work, rows)`): only
/// calls of analyzed code count (`linked`). Returns the escapes left, each
/// with its write.
fn free_kept_escapes(
    g: &mut FlowGraph,
    linked: &crate::fast::HashSet<Id>,
    param_keeps: &HashMap<Id, (Option<std::collections::BTreeSet<Id>>, bool)>,
    kept_escapes: &[(Id, Id, std::collections::BTreeSet<Id>)],
) -> Vec<(Id, Id)> {
    if kept_escapes.is_empty() {
        return Vec::new();
    }
    // (call node, slot) -> the parameters the argument binds to.
    let mut params_of: HashMap<(&str, &str), Vec<&str>> = HashMap::default();
    for l in &g.links {
        if let (EdgeKind::ArgToParam, Some(slot)) = (l.kind, l.slot.as_deref()) {
            params_of
                .entry((l.from.as_str(), slot))
                .or_default()
                .push(l.to.as_str());
        }
    }
    // Parameters assumed to keep nothing, until a call they are given to
    // may keep them (the greatest solution: recursion keeps nothing).
    let mut free: HashMap<&str, bool> = param_keeps
        .iter()
        .map(|(p, (calls, _))| (p.as_str(), calls.is_some()))
        .collect();
    let keeps_none = |cause: &str, free: &HashMap<&str, bool>| -> bool {
        let mut parts = cause.split('\t');
        let (Some(call), Some(slot), Some(awaited)) = (parts.next(), parts.next(), parts.next())
        else {
            return false;
        };
        let params = params_of.get(&(call, slot)).map_or(&[][..], Vec::as_slice);
        linked.contains(call)
            && !params.is_empty()
            && params.iter().all(|p| {
                free.get(p).copied().unwrap_or(false)
                    && param_keeps
                        .get(*p)
                        .is_some_and(|(_, coroutine)| !coroutine || awaited == "1")
            })
    };
    loop {
        let mut changed = false;
        for (p, (calls, _)) in param_keeps {
            if !free.get(p.as_str()).copied().unwrap_or(false) {
                continue;
            }
            let ok = calls.iter().flatten().all(|c| keeps_none(c, &free));
            if !ok {
                free.insert(p.as_str(), false);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let mut kept = Vec::new();
    for (v, w, calls) in kept_escapes {
        if calls.iter().all(|c| keeps_none(c, &free)) {
            g.escapes.remove(v.as_str());
            g.escape_kinds.remove(v.as_str());
        } else {
            kept.push((v.clone(), w.clone()));
        }
    }
    kept
}

/// Follow writes into the object a parameter gives (see
/// `FlowGraph::param_writes`) back to the callers, to the definitions of the
/// argument in each one (POSSIBLE), when the argument is a name of an object
/// no other code holds before the call: a container the caller made, or
/// the object one of the caller's own parameters gives, followed on to its
/// callers in turn. An argument that gives an attribute's or a module-level
/// name's object (`attr_sites`) was followed as a write into it (see
/// `held_param_writes`). A write that reaches an object other code may hold
/// too (a call result, a name kept elsewhere) stays an escape. One into the
/// parameter of a function no analyzed code calls or names (`uncalled`, a
/// route or a hook that code from elsewhere calls) gives back what it
/// leaves in the object, as its result: no escape.
fn param_write_back(
    g: &mut FlowGraph,
    attr_sites: &crate::fast::HashSet<(Id, Id)>,
    uncalled: &crate::fast::HashSet<String>,
) {
    use crate::fast::HashSet;
    use std::collections::VecDeque;
    if g.param_writes.is_empty() {
        return;
    }
    let mut callers: HashMap<&str, Vec<(&str, &str)>> = HashMap::default();
    let mut into_call: HashMap<(&str, &str), Vec<&str>> = HashMap::default();
    for l in &g.links {
        match (l.kind, l.slot.as_deref()) {
            (EdgeKind::ArgToParam, Some(slot)) => callers
                .entry(l.to.as_str())
                .or_default()
                .push((l.from.as_str(), slot)),
            (EdgeKind::DefUse, Some(slot)) => into_call
                .entry((l.to.as_str(), slot))
                .or_default()
                .push(l.from.as_str()),
            _ => {}
        }
    }
    let mut queue: VecDeque<(Id, Id)> = std::mem::take(&mut g.param_writes).into();
    let mut seen: HashSet<(Id, Id)> = HashSet::default();
    let mut links = Vec::new();
    let mut escapes = Vec::new();
    let mut back = GivenBack {
        writes: queue.iter().cloned().collect(),
        ..Default::default()
    };
    while let Some((w, p)) = queue.pop_front() {
        if !seen.insert((w.clone(), p.clone())) {
            continue;
        }
        if seen.len() > MAX_PARAM_WRITE_BACK {
            escapes.push(w);
            continue;
        }
        let sites = callers.get(p.as_str()).map_or(&[][..], Vec::as_slice);
        let mut followed = !sites.is_empty();
        for &(call, slot) in sites {
            let key = (call.into(), slot.into());
            let Some(owner) = g.owned_args.get(&key) else {
                followed &= attr_sites.contains(&key);
                continue;
            };
            let known = back.calls.entry(p.clone()).or_default();
            if let Some(param) = owner {
                queue.push_back((w.clone(), param.clone()));
                known.insert((call.into(), Object::Given(param.clone())));
            }
            for d in into_call.get(&(call, slot)).into_iter().flatten() {
                known.insert((call.into(), Object::Made((*d).into())));
                links.push(FlowLink {
                    from: w.clone(),
                    to: (*d).into(),
                    kind: EdgeKind::DefUse,
                    slot: None,
                    resolution: Resolution::Possible,
                });
            }
        }
        let output = sites.is_empty()
            && g.nodes
                .get(p.as_str())
                .is_some_and(|n| uncalled.contains(n.function.as_str()));
        if !followed && !output {
            escapes.push(w);
        }
    }
    back.links = links.iter().cloned().collect();
    for l in &g.links {
        back.links.remove(l);
    }
    g.given_back = back;
    g.links.extend(links);
    for w in escapes {
        if g.added_writes.contains(w.as_str()) {
            g.added_escapes.insert(w);
            continue;
        }
        if let Some(f) = g.nodes.get(w.as_str()).map(|n| n.function.clone()) {
            g.incomplete
                .entry(f)
                .or_default()
                .insert(flow::ATTRIBUTE_WRITE.into());
        }
        g.escape(w, WriteGap::Parameter);
    }
}

/// What a function writes into attributes of its first parameter and reads
/// from attributes (see `flow::FunctionFlow`), with the class whose
/// instance method it is.
struct MethodSelf {
    symbol: Id,
    class: Option<Id>,
    /// The module's name, for the classes its code names.
    module: Id,
    path: Id,
    writes: Vec<flow::SelfWrite>,
    reads: std::collections::BTreeSet<flow::AttrRead>,
    passed: std::collections::BTreeSet<Id>,
}

/// Every place the analyzed code reads or stores an attribute by name.
#[derive(Default)]
struct AttributeSites<'m> {
    /// Attribute -> (module path, offset) of every read: `x.attr`, the
    /// target of `x.attr += v`, `getattr(x, "attr")`, `attrgetter("attr")`.
    loads: HashMap<&'m str, Vec<(&'m str, u32)>>,
    /// Attributes some code stores something other than a container made
    /// there or a literal into (class bodies included).
    shared: crate::fast::HashSet<&'m str>,
    /// Attributes some code stores anything into (class bodies included).
    stored: crate::fast::HashSet<&'m str>,
    /// Classes whose methods set attributes of `self` by computed name
    /// (`setattr(self, k, v)`), and whether code does of other objects.
    set_classes: crate::fast::HashSet<String>,
    set_any: bool,
    /// Classes with a `__setattr__` that only keeps the value under its
    /// name (see `hooks`).
    plain_hooks: crate::fast::HashSet<String>,
    /// Those where it is an item of the object, too (`self[name] = value`).
    item_hooks: crate::fast::HashSet<String>,
    /// `vars(x)` or `x.__dict__` on an object that may be any instance:
    /// any attribute may be read.
    dynamic_all: bool,
    /// Classes whose methods read `vars(self)`, `self.__dict__` or
    /// `getattr(self, name)`.
    dynamic_classes: crate::fast::HashSet<String>,
    /// `getattr(x, name)` or `attrgetter(name)` with a computed name on an
    /// object that may be any instance.
    dynamic_named: bool,
    /// (module path, offset) of every read by computed name on an object
    /// that may be an instance: `vars(x)`, `x.__dict__`, `getattr(x, name)`.
    dynamic_sites: crate::fast::HashSet<(&'m str, u32)>,
    /// `attrgetter(name)` with a computed name: the read happens where the
    /// getter is called, which is not known.
    dynamic_untracked: bool,
    /// The same for reads on a module in functions (`getattr(module, name)`),
    /// and the attributes some code stores on a module: such a read gives
    /// no attribute of an instance.
    module_reads: crate::fast::HashSet<(&'m str, u32)>,
    module_stores: crate::fast::HashSet<&'m str>,
    /// The same for reads on a class (`getattr(cls, name)`), which give only
    /// what is set in classes or on them.
    class_reads: crate::fast::HashSet<(&'m str, u32)>,
    class_stores: crate::fast::HashSet<&'m str>,
    /// Reads (in `loads`) through a class, not an instance: `Config.attr`,
    /// `cls.attr`, `type(x).attr`, `super().attr`.
    class_loads: crate::fast::HashSet<(&'m str, u32)>,
}

/// An object that is a class by its name: `Config`, `cls`, `type(x)`,
/// `super()` (not a constant like `SETTINGS`, which may be an instance).
fn class_like(e: &ruff_python_ast::Expr) -> bool {
    use ruff_python_ast::Expr;
    let camel = |n: &str| {
        n.chars().next().is_some_and(char::is_uppercase) && n.chars().any(char::is_lowercase)
    };
    match e {
        Expr::Name(n) => n.id.as_str() == "cls" || camel(n.id.as_str()),
        Expr::Attribute(a) => camel(a.attr.as_str()),
        Expr::Call(c) => {
            matches!(c.func.as_ref(), Expr::Name(f) if matches!(f.id.as_str(), "type" | "super"))
        }
        _ => false,
    }
}

/// A name of capital letters, of a constant (`SETTINGS`) unless a class of
/// the module has it: what it stands for may be an instance.
fn constant_like(module: &[Stmt], e: &ruff_python_ast::Expr) -> bool {
    use ruff_python_ast::Expr;
    let name = match e {
        Expr::Name(n) => n.id.as_str(),
        Expr::Attribute(a) => a.attr.as_str(),
        _ => return false,
    };
    let class = |s: &Stmt| matches!(s, Stmt::ClassDef(c) if c.name.as_str() == name);
    name.contains(char::is_uppercase)
        && !name.contains(char::is_lowercase)
        && !module.iter().any(class)
}

/// Names a module binds to modules at its top level: `import os`,
/// `import numpy as np`, `from . import box` when `box` is a module of the
/// analyzed code.
fn module_names<'m>(
    name: &str,
    m: &'m ParsedModule,
    modules: &BTreeMap<String, ParsedModule>,
) -> crate::fast::HashSet<&'m str> {
    fn walk<'m>(
        body: &'m [Stmt],
        package: &[&str],
        modules: &BTreeMap<String, ParsedModule>,
        out: &mut crate::fast::HashSet<&'m str>,
    ) {
        for stmt in body {
            match stmt {
                Stmt::Import(i) => {
                    for a in &i.names {
                        match &a.asname {
                            Some(n) => out.insert(n.id.as_str()),
                            None => out.insert(a.name.id.split('.').next().unwrap_or("")),
                        };
                    }
                }
                Stmt::ImportFrom(i) => {
                    let level = i.level as usize;
                    let base: Vec<&str> = if level == 0 {
                        Vec::new()
                    } else if level - 1 <= package.len() {
                        package[..package.len() - (level - 1)].to_vec()
                    } else {
                        continue;
                    };
                    let mut from = base.join(".");
                    if let Some(m) = &i.module {
                        if !from.is_empty() {
                            from.push('.');
                        }
                        from.push_str(m.id.as_str());
                    }
                    for a in &i.names {
                        let full = format!("{from}.{}", a.name.id);
                        if modules.contains_key(&full) {
                            out.insert(a.asname.as_ref().unwrap_or(&a.name).id.as_str());
                        }
                    }
                }
                Stmt::If(s) => {
                    walk(&s.body, package, modules, out);
                    for c in &s.elif_else_clauses {
                        walk(&c.body, package, modules, out);
                    }
                }
                Stmt::Try(t) => {
                    walk(&t.body, package, modules, out);
                    for h in &t.handlers {
                        let ruff_python_ast::ExceptHandler::ExceptHandler(h) = h;
                        walk(&h.body, package, modules, out);
                    }
                    walk(&t.orelse, package, modules, out);
                }
                _ => {}
            }
        }
    }
    let parts: Vec<&str> = name.split('.').collect();
    let package = if m.path.ends_with("__init__.py") {
        &parts[..]
    } else {
        &parts[..parts.len().saturating_sub(1)]
    };
    let mut out = crate::fast::HashSet::default();
    walk(&m.ast.body, package, modules, &mut out);
    out
}

/// The names of a file that hold nothing but modules wherever it binds them
/// (`import os`, `m = importlib.import_module(name)`), and those that hold
/// nothing but what code from elsewhere gives (`from ase import units`).
#[derive(Default)]
struct ModuleNames<'m> {
    modules: crate::fast::HashSet<&'m str>,
    outside: crate::fast::HashSet<&'m str>,
    /// Bound to anything else.
    other: crate::fast::HashSet<&'m str>,
}

impl<'m> ModuleNames<'m> {
    fn of(name: &str, m: &'m ParsedModule, modules: &BTreeMap<String, ParsedModule>) -> Self {
        use ruff_python_ast::visitor::{Visitor, walk_expr, walk_parameter, walk_stmt};
        use ruff_python_ast::{ExceptHandler, Expr, ExprContext, Parameter, Pattern};
        struct Bind<'m, 'a> {
            names: ModuleNames<'m>,
            module: (&'a str, bool),
            code: &'a BTreeMap<String, ParsedModule>,
        }
        impl Bind<'_, '_> {
            fn analyzed(&self, module: &str) -> bool {
                let root = module.split('.').next().unwrap_or(module);
                let within = self.code.range(root.to_owned()..).next();
                within.is_some_and(|(m, _)| m.split('.').next() == Some(root))
            }
        }
        impl<'m> Visitor<'m> for Bind<'m, '_> {
            fn visit_stmt(&mut self, stmt: &'m Stmt) {
                match stmt {
                    Stmt::Import(i) => {
                        for a in &i.names {
                            let own = a.name.id.split('.').next().unwrap_or("");
                            let name = a.asname.as_ref().map_or(own, |n| n.id.as_str());
                            self.names.modules.insert(name);
                        }
                    }
                    Stmt::ImportFrom(i) => {
                        let from = i.module.as_ref().map_or("", |m| m.id.as_str());
                        let elsewhere = i.level == 0 && !self.analyzed(from);
                        let (module, package) = self.module;
                        let of = i.module.as_ref().map(|m| m.id.as_str());
                        let base = enums::absolute(module, package, i.level, of);
                        for a in &i.names {
                            let name = a.asname.as_ref().unwrap_or(&a.name).id.as_str();
                            let sub = base.as_ref().map(|b| format!("{b}.{}", a.name.id));
                            if sub.is_some_and(|s| self.code.contains_key(&s)) {
                                self.names.modules.insert(name);
                                continue;
                            }
                            match elsewhere {
                                true => self.names.outside.insert(name),
                                false => self.names.other.insert(name),
                            };
                        }
                    }
                    Stmt::Assign(a) if gives_module(&a.value) => {
                        self.visit_expr(&a.value);
                        for t in &a.targets {
                            match t {
                                Expr::Name(n) => {
                                    self.names.modules.insert(n.id.as_str());
                                }
                                t => self.visit_expr(t),
                            }
                        }
                    }
                    Stmt::FunctionDef(f) => {
                        self.names.other.insert(f.name.id.as_str());
                        walk_stmt(self, stmt);
                    }
                    Stmt::ClassDef(c) => {
                        self.names.other.insert(c.name.id.as_str());
                        walk_stmt(self, stmt);
                    }
                    _ => walk_stmt(self, stmt),
                }
            }
            fn visit_expr(&mut self, e: &'m Expr) {
                if let Expr::Name(n) = e
                    && n.ctx == ExprContext::Store
                {
                    self.names.other.insert(n.id.as_str());
                }
                walk_expr(self, e);
            }
            fn visit_parameter(&mut self, p: &'m Parameter) {
                self.names.other.insert(p.name.id.as_str());
                walk_parameter(self, p);
            }
            fn visit_except_handler(&mut self, h: &'m ExceptHandler) {
                let ExceptHandler::ExceptHandler(e) = h;
                let name = e.name.as_ref().map(|n| n.id.as_str());
                self.names.other.extend(name);
                ruff_python_ast::visitor::walk_except_handler(self, h);
            }
            fn visit_pattern(&mut self, p: &'m Pattern) {
                let name = match p {
                    Pattern::MatchAs(p) => p.name.as_ref(),
                    Pattern::MatchStar(p) => p.name.as_ref(),
                    Pattern::MatchMapping(p) => p.rest.as_ref(),
                    _ => None,
                };
                self.names.other.extend(name.map(|n| n.id.as_str()));
                ruff_python_ast::visitor::walk_pattern(self, p);
            }
        }
        let mut bind = Bind {
            names: ModuleNames::default(),
            module: (name, enums::is_package(m)),
            code: modules,
        };
        bind.visit_body(&m.ast.body);
        bind.names
    }

    /// The expression gives a module.
    fn module(&self, e: &ruff_python_ast::Expr) -> bool {
        use ruff_python_ast::Expr;
        match e {
            Expr::Name(n) => {
                let n = n.id.as_str();
                n == "__builtins__"
                    || self.modules.contains(n)
                        && !self.outside.contains(n)
                        && !self.other.contains(n)
            }
            e => gives_module(e),
        }
    }

    /// The expression gives an object made by code from elsewhere.
    fn outside(&self, e: &ruff_python_ast::Expr) -> bool {
        use ruff_python_ast::Expr;
        match e {
            Expr::Name(n) => {
                let n = n.id.as_str();
                self.outside.contains(n) && !self.other.contains(n)
            }
            // `vars(parser.parse_args())`
            Expr::Call(c) => {
                matches!(c.func.as_ref(), Expr::Attribute(a) if a.attr.as_str() == "parse_args")
            }
            _ => false,
        }
    }
}

/// `importlib.import_module(name)`, `__import__(name)`, `sys.modules[name]`.
fn gives_module(e: &ruff_python_ast::Expr) -> bool {
    use ruff_python_ast::Expr;
    let named = |e: &Expr| match e {
        Expr::Name(n) => n.id.to_string(),
        Expr::Attribute(a) => a.attr.to_string(),
        _ => String::new(),
    };
    match e {
        Expr::Call(c) => matches!(named(&c.func).as_str(), "import_module" | "__import__"),
        Expr::Subscript(s) => {
            matches!(s.value.as_ref(), Expr::Attribute(a)
                if a.attr.as_str() == "modules" && named(&a.value) == "sys")
        }
        _ => false,
    }
}

/// `if __name__ == "__main__":`
fn script_block(stmt: &Stmt) -> bool {
    matches!(stmt, Stmt::If(i) if main_guard(&i.test) == Some(true))
}

/// An object that is a class or a module, not an instance: `Config`,
/// `cls`, `type(x)`, `super()`.
fn not_an_instance(e: &ruff_python_ast::Expr) -> bool {
    use ruff_python_ast::Expr;
    match e {
        Expr::Name(n) => {
            n.id.as_str() == "cls" || n.id.chars().next().is_some_and(char::is_uppercase)
        }
        Expr::Attribute(a) => a.attr.chars().next().is_some_and(char::is_uppercase),
        Expr::Call(c) => {
            matches!(c.func.as_ref(), Expr::Name(f) if matches!(f.id.as_str(), "type" | "super"))
        }
        _ => false,
    }
}

/// The top-level statements of the modules the product imports (not
/// tests, examples or scripts; see `attribute_sites`), without blocks that
/// run only as a script.
fn product_statements(modules: &BTreeMap<String, ParsedModule>) -> impl Iterator<Item = &Stmt> {
    modules
        .iter()
        .filter(|(name, _)| !enums::not_imported_by_product(name))
        .flat_map(|(_, m)| m.ast.body.iter().filter(|s| !script_block(s)))
}

fn attribute_sites(modules: &BTreeMap<String, ParsedModule>) -> AttributeSites<'_> {
    use ruff_python_ast::visitor::{Visitor, walk_comprehension, walk_expr, walk_stmt};
    use ruff_python_ast::{Expr, ExprContext};
    struct Scan<'m, 's> {
        path: &'m str,
        module: &'m str,
        sites: &'s mut AttributeSites<'m>,
        /// Symbols of the classes whose bodies we are in, and the class
        /// and first parameter of the method we are in.
        class: Vec<String>,
        method_self: Option<(String, &'m str)>,
        /// Names bound to modules (see `module_names`).
        module_names: crate::fast::HashSet<&'m str>,
        /// The same for names bound anywhere, when it was needed.
        bound: Option<ModuleNames<'m>>,
        code: (&'m ParsedModule, &'m BTreeMap<String, ParsedModule>),
        /// How many functions we are in.
        functions: usize,
        dicts: flow::DictUses,
        /// Reads and writes by the name an attribute hook is given that do
        /// what Python does without the hook: they are counted where the
        /// attribute is read or set (see `hooks`).
        own_reads: crate::fast::HashSet<TextRange>,
        own_sets: crate::fast::HashSet<TextRange>,
    }
    fn fresh(e: &Expr) -> bool {
        flow::fresh_kind(e).is_some() || flow::is_literal(e)
    }
    impl<'m> Scan<'m, '_> {
        fn is_module(&self, e: &Expr) -> bool {
            matches!(e, Expr::Name(n) if self.module_names.contains(n.id.as_str()))
        }
        fn bound(&mut self) -> &ModuleNames<'m> {
            let (own, all) = self.code;
            let module = self.module;
            self.bound
                .get_or_insert_with(|| ModuleNames::of(module, own, all))
        }
        /// A read of `attr` from `object`: not one when `object` is a
        /// module; through a class when it is one.
        fn load_from(&mut self, object: &Expr, attr: &'m str, at: TextSize) {
            if self.is_module(object) {
                return;
            }
            if class_like(object) {
                self.sites.class_loads.insert((self.path, at.to_u32()));
            }
            self.load(attr, at);
        }
        fn load(&mut self, attr: &'m str, at: TextSize) {
            self.sites
                .loads
                .entry(attr)
                .or_default()
                .push((self.path, at.to_u32()));
        }
        fn store(&mut self, target: &'m Expr, fresh: bool) {
            match target {
                Expr::Attribute(a) => {
                    if a.attr.as_str() == "__dict__" {
                        self.set_others(&a.value);
                    }
                    if !fresh {
                        self.sites.shared.insert(a.attr.as_str());
                    }
                    self.sites.stored.insert(a.attr.as_str());
                    if self.is_module(&a.value) || self.bound().module(&a.value) {
                        self.sites.module_stores.insert(a.attr.as_str());
                    }
                    self.visit_expr(&a.value);
                }
                Expr::Tuple(t) => t.elts.iter().for_each(|e| self.store(e, false)),
                Expr::List(l) => l.elts.iter().for_each(|e| self.store(e, false)),
                Expr::Starred(s) => self.store(&s.value, false),
                e => self.visit_expr(e),
            }
        }
        /// `setattr(object, "name", v)`.
        fn set_named(&mut self, object: &Expr, name: &'m str, fresh: bool) {
            if !fresh {
                self.sites.shared.insert(name);
            }
            self.sites.stored.insert(name);
            if self.is_module(object) || self.bound().module(object) {
                self.sites.module_stores.insert(name);
            }
        }
        /// Sets attributes of `object` by names the code computes.
        fn set_others(&mut self, object: &Expr) {
            if not_an_instance(object) || self.is_module(object) {
                return;
            }
            match &self.method_self {
                Some((class, first))
                    if matches!(object, Expr::Name(n) if n.id.as_str() == *first)
                        || matches!(object, Expr::Call(_)) =>
                {
                    self.sites.set_classes.insert(class.clone());
                }
                _ => self.sites.set_any = true,
            }
        }
        /// A read of attributes by computed name on `object`.
        fn dynamic(&mut self, object: &Expr, all: bool, at: TextSize) {
            let inside = self.functions > 0;
            if self.is_module(object) || self.bound().module(object) {
                if inside {
                    self.sites.module_reads.insert((self.path, at.to_u32()));
                }
                return;
            }
            let module = &self.code.0.ast.body;
            // `super().__getattribute__(name)`
            let own = !all && flow::is_super(object);
            if !own && (not_an_instance(object) || names::holds_class(module, object)) {
                if inside {
                    self.sites.class_reads.insert((self.path, at.to_u32()));
                }
                if !constant_like(module, object) {
                    return;
                }
            }
            // Code of a module runs before the analyzed code sets anything
            // on an object from elsewhere.
            if !inside && self.bound().outside(object) {
                return;
            }
            self.sites.dynamic_sites.insert((self.path, at.to_u32()));
            if let Some((class, first)) = &self.method_self
                && (own || matches!(object, Expr::Name(n) if n.id.as_str() == *first))
            {
                self.sites.dynamic_classes.insert(class.clone());
                return;
            }
            if all {
                self.sites.dynamic_all = true;
            } else {
                self.sites.dynamic_named = true;
            }
        }
    }
    impl<'m> Visitor<'m> for Scan<'m, '_> {
        fn visit_comprehension(&mut self, c: &'m ruff_python_ast::Comprehension) {
            self.dicts.reads(&c.iter);
            walk_comprehension(self, c);
        }
        fn visit_stmt(&mut self, stmt: &'m Stmt) {
            if let Stmt::For(f) = stmt {
                self.dicts.reads(&f.iter);
            }
            match stmt {
                Stmt::Assign(a) => {
                    self.visit_expr(&a.value);
                    let f = fresh(&a.value);
                    for t in &a.targets {
                        self.store(t, f);
                    }
                }
                Stmt::AnnAssign(a) => {
                    if let Some(v) = &a.value {
                        self.visit_expr(v);
                        self.store(&a.target, fresh(v));
                    }
                }
                Stmt::AugAssign(a) => {
                    self.visit_expr(&a.value);
                    if let Some(object) = flow::attributes_of(&a.target) {
                        self.set_others(object);
                    }
                    match a.target.as_ref() {
                        Expr::Attribute(t) => {
                            self.load_from(&t.value, t.attr.as_str(), t.range().start());
                            if self.is_module(&t.value) || self.bound().module(&t.value) {
                                self.sites.module_stores.insert(t.attr.as_str());
                            }
                            self.visit_expr(&t.value);
                        }
                        t => self.visit_expr(t),
                    }
                }
                Stmt::ClassDef(c) => {
                    // A dataclass, a named tuple or a model of other code gets
                    // its fields from the arguments of its constructor.
                    let given = (!c.decorator_list.is_empty() || !c.bases().is_empty())
                        && !c.body.iter().any(
                            |b| matches!(b, Stmt::FunctionDef(f) if f.name.id.as_str() == "__init__"),
                        );
                    // Class attributes are read through instances too.
                    for b in &c.body {
                        let (targets, value): (Vec<&Expr>, Option<&Expr>) = match b {
                            Stmt::Assign(a) => (a.targets.iter().collect(), Some(&a.value)),
                            Stmt::AnnAssign(a) => (vec![&a.target], a.value.as_deref()),
                            _ => continue,
                        };
                        for t in targets {
                            if let Expr::Name(n) = t {
                                if value.is_some_and(|v| !fresh(v))
                                    || given && b.is_ann_assign_stmt()
                                {
                                    self.sites.shared.insert(n.id.as_str());
                                }
                                self.sites.stored.insert(n.id.as_str());
                                self.sites.class_stores.insert(n.id.as_str());
                            }
                        }
                    }
                    let outer = self.method_self.take();
                    let name = match self.class.last() {
                        Some(parent) => privates::symbol_in(parent, &c.name),
                        None => privates::symbol_in(self.module, &c.name),
                    };
                    self.class.push(name);
                    walk_stmt(self, stmt);
                    self.class.pop();
                    self.method_self = outer;
                }
                Stmt::FunctionDef(f) => {
                    let outer = self.method_self.take();
                    // A method directly in a class body (not a nested def).
                    if outer.is_none()
                        && let Some(class) = self.class.last()
                        && let Some(p) = f
                            .parameters
                            .posonlyargs
                            .iter()
                            .chain(&f.parameters.args)
                            .next()
                    {
                        self.method_self = Some((class.clone(), p.parameter.name.id.as_str()));
                    }
                    if let Some((class, _)) = &self.method_self {
                        self.own_reads
                            .extend(hooks::own_reads(f).into_iter().flatten());
                        if let Some(s) = hooks::Setter::of(f) {
                            if s.is_plain() {
                                self.sites.plain_hooks.insert(class.clone());
                            }
                            if !s.items.is_empty() {
                                self.sites.item_hooks.insert(class.clone());
                            }
                            self.own_sets.extend(s.own);
                        }
                    }
                    let class = std::mem::take(&mut self.class);
                    self.functions += 1;
                    walk_stmt(self, stmt);
                    self.functions -= 1;
                    self.class = class;
                    self.method_self = outer;
                }
                _ => walk_stmt(self, stmt),
            }
        }
        fn visit_expr(&mut self, expr: &'m Expr) {
            let (own, all) = self.code;
            let module = self.module;
            let bound = &mut self.bound;
            let sets = self.dicts.expr(expr, |f| {
                let names = bound.get_or_insert_with(|| ModuleNames::of(module, own, all));
                names.outside(f)
            });
            for set in sets {
                if self.own_sets.contains(&expr.range()) {
                    continue;
                }
                match set.name {
                    Some(name) => self.set_named(set.object, name, set.value.is_some_and(fresh)),
                    None => self.set_others(set.object),
                }
            }
            match expr {
                // `x.__dict__[k] = v`, `del x.__dict__[k]`: no attribute read.
                Expr::Subscript(s)
                    if s.ctx != ExprContext::Load
                        && matches!(s.value.as_ref(), Expr::Attribute(a) if a.attr.as_str() == "__dict__") =>
                {
                    if let Expr::Attribute(a) = s.value.as_ref() {
                        self.visit_expr(&a.value);
                    }
                    self.visit_expr(&s.slice);
                    return;
                }
                // `rows = [OPTS]` after `OPTS = {}` in a class body: another
                // attribute holds the object.
                Expr::Name(n)
                    if !self.class.is_empty()
                        && n.ctx == ExprContext::Load
                        && self.sites.class_stores.contains(n.id.as_str()) =>
                {
                    self.sites.shared.insert(n.id.as_str());
                }
                Expr::Attribute(a) => match a.ctx {
                    ExprContext::Load => {
                        if a.attr.as_str() == "__dict__" {
                            self.dynamic(&a.value, true, a.range().start());
                        }
                        self.load_from(&a.value, a.attr.as_str(), a.range().start());
                    }
                    ExprContext::Store => {
                        self.sites.shared.insert(a.attr.as_str());
                        if class_like(&a.value) {
                            self.sites.class_stores.insert(a.attr.as_str());
                        }
                    }
                    _ => {}
                },
                Expr::Call(c) => {
                    let name = match c.func.as_ref() {
                        Expr::Name(n) => n.id.as_str(),
                        Expr::Attribute(a) => a.attr.as_str(),
                        _ => "",
                    };
                    let args = &c.arguments.args;
                    match (name, args.first()) {
                        ("vars", Some(object)) => self.dynamic(object, true, expr.range().start()),
                        ("getattr" | "__getattribute__", _) => match flow::get_call(c) {
                            Some((object, Expr::StringLiteral(s), _)) => {
                                self.load_from(object, s.value.to_str(), expr.range().start())
                            }
                            // Followed at the reads of the attribute.
                            Some(_) if self.own_reads.contains(&expr.range()) => {}
                            Some((object, ..)) => self.dynamic(object, false, expr.range().start()),
                            None => {}
                        },
                        ("attrgetter", _) => {
                            for a in args {
                                match a {
                                    Expr::StringLiteral(s) => {
                                        let first = s.value.to_str().split('.').next();
                                        self.load(first.unwrap_or(""), expr.range().start());
                                    }
                                    _ => {
                                        self.sites.dynamic_named = true;
                                        self.sites.dynamic_untracked = true;
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
            walk_expr(self, expr);
        }
    }
    let mut sites = AttributeSites::default();
    for (name, m) in modules {
        // Tests, examples and scripts are outside what the analyzed code
        // runs (see `enums::not_imported_by_product`), as is code that runs
        // only as a script.
        if enums::not_imported_by_product(name) {
            continue;
        }
        let mut scan = Scan {
            path: &m.path,
            module: name,
            sites: &mut sites,
            class: Vec::new(),
            method_self: None,
            module_names: module_names(name, m, modules),
            bound: None,
            code: (m, modules),
            functions: 0,
            dicts: Default::default(),
            own_reads: Default::default(),
            own_sets: Default::default(),
        };
        for stmt in m.ast.body.iter().filter(|s| !script_block(s)) {
            scan.visit_stmt(stmt);
        }
    }
    sites
}

/// Most reads of an attribute through objects other than `self` in the
/// class's methods that a write into it is linked to; more (a common name
/// like `name` or `data`) leaves the write an escape.
const MAX_OTHER_READS: usize = 200;

/// The same for a write followed by the attribute's name alone (the class
/// is not known, or code from elsewhere may read it): every read of a
/// common name (`code`, `message`) would take the value everywhere.
const MAX_OTHER_READS_BY_NAME: usize = 20;

/// Reads of an attribute past which the writes into it are linked to them
/// through one hub node, not each to each.
const MAX_DIRECT_READS: usize = 20;

/// Most reads by computed name (`vars(x)`, `getattr(x, name)`) that the
/// writes of every attribute are linked to; more leave such reads stopping
/// the writes of public attributes.
const MAX_DYNAMIC_READS: usize = 10;

/// The classes whose instances a method's `self` may be: the class, its
/// bases and every subclass of them in the analyzed code.
struct Family<'r> {
    classes: crate::fast::HashSet<&'r str>,
    /// Every class is a plain class of the analyzed code with its bases (no
    /// decorator, custom attribute access, or base or exception from
    /// elsewhere), and no method passes `self` to code from elsewhere.
    closed: bool,
    /// Names of properties and property setters of the classes.
    properties: crate::fast::HashSet<&'r str>,
    /// No class of the family has a `__setattr__` that does something else
    /// with a value than keep it, or reads attributes of `self` by computed
    /// name: an attribute written is one read by its name.
    by_name: bool,
}

/// The class of the analyzed code that `text` (as written in `module`,
/// `Foo` or `models.Foo`) names, whose instances are instances of it or
/// of its subclasses: not a protocol, which any class may match.
fn instance_class<'r>(enums: &'r enums::EnumIndex, module: &str, text: &str) -> Option<&'r str> {
    let parts: Vec<&str> = text.split('.').collect();
    let full = enums.resolve(module, &parts)?;
    let (k, r) = enums.records.get_key_value(&full)?;
    let protocol = |b: &String| b.rsplit('.').next() == Some("Protocol");
    (!r.bases.iter().any(protocol)).then_some(k.as_str())
}

/// The parameter of `__post_init__` of a class that gets the `InitVar` with a
/// number.
type HookParam<'f> = &'f dyn Fn(&str, usize) -> Option<Id>;

/// Links what a call gives the generated `__init__` of a dataclass, a named
/// tuple or a model to the reads of the fields: through `self` in the methods
/// of the class and its bases and in functions some class holds (`on_class`:
/// `Shape.area = compute_area`), and through parameters annotated with them.
/// The object itself may get there through code outside the analyzed code.
/// One a class of other code defines (a model of pydantic or Django) keeps
/// the arguments by their names. An `InitVar` is given to `__post_init__`.
fn record_links(
    g: &mut FlowGraph,
    made: &[(&str, &str)],
    slots: &HashMap<Id, Slots>,
    selves: &[MethodSelf],
    enums: &enums::EnumIndex,
    prefix: &str,
    (hook_param, on_class): (HookParam<'_>, &dyn Fn(&str) -> bool),
) {
    if made.is_empty() {
        return;
    }
    let mut reads: HashMap<&str, Vec<&flow::AttrRead>> = HashMap::default();
    let mut of_any: Vec<&flow::AttrRead> = Vec::new();
    for m in selves {
        let any = m.class.is_none() && on_class(&m.symbol);
        for r in m.reads.iter().filter(|r| r.consumer.is_some()) {
            if any && r.via_self {
                of_any.push(r);
                continue;
            }
            let own = m.class.as_deref().filter(|_| r.via_self);
            let class = own.or_else(|| {
                let t = r.receiver.as_deref().filter(|_| r.given)?;
                instance_class(enums, &m.module, t)
            });
            if let Some(c) = class {
                reads.entry(c).or_default().push(r);
            }
        }
    }
    let link = |from: &str, to: &str, kind: EdgeKind, slot: Option<Id>| FlowLink {
        from: from.into(),
        to: to.into(),
        kind,
        slot,
        resolution: Resolution::Possible,
    };
    for (call, class) in made {
        let record = &enums.records[*class];
        let given: Vec<&str> = record
            .taken()
            .iter()
            .filter(|f| !f.no_init)
            .map(|f| f.name.as_str())
            .collect();
        let plain = record.kind == enums::RecordKind::Plain;
        let by_place = record.taken().iter().filter(|f| !f.no_init && !f.kw_only);
        let by_place: Vec<&str> = by_place.map(|f| f.name.as_str()).collect();
        let handed: Vec<&str> = (record.taken().iter().filter(|f| f.init_only))
            .map(|f| f.name.as_str())
            .collect();
        for slot in slots.get(*call).into_iter().flatten() {
            let index = slot.strip_prefix("args[").and_then(|s| s.strip_suffix(']'));
            let fields = match (index, slot.strip_prefix("kw:")) {
                (Some("*"), _) | (_, Some("*")) => given.clone(),
                (Some(i), _) => {
                    let i = i.parse::<usize>().ok();
                    let name = i.and_then(|i| by_place.get(i));
                    name.into_iter().copied().collect()
                }
                (_, Some(name)) if plain || given.contains(&name) => vec![name],
                _ => Vec::new(),
            };
            for field in fields {
                if let Some(i) = handed.iter().position(|f| *f == field) {
                    if let Some(p) = hook_param(class, i) {
                        let to = link(call, &p, EdgeKind::ArgToParam, Some(slot.clone()));
                        g.links.push(to);
                    }
                    continue;
                }
                let hub = format!("{prefix}:hub:field:{class}.{field}");
                if !g.hubs.contains(hub.as_str()) {
                    let classes = std::iter::once(*class).chain(record.bases.iter().map(|b| &**b));
                    let of = classes.filter_map(|c| reads.get(c)).chain([&of_any]);
                    let of = of.flatten();
                    let of = of.filter(|r| r.attr == field || r.attr == flow::WHOLE_OBJECT);
                    let to: Vec<FlowLink> = of
                        .filter_map(|r| Some((r.consumer.as_ref()?, r.slot.clone())))
                        .map(|(c, slot)| link(&hub, c, EdgeKind::DefUse, slot))
                        .collect();
                    if to.is_empty() {
                        continue;
                    }
                    g.links.extend(to);
                    g.hubs.insert(hub.as_str().into());
                }
                let to_field = link(call, &hub, EdgeKind::ArgToParam, Some(slot.clone()));
                g.links.push(to_field);
            }
        }
    }
}

/// Follow writes into attributes of `self` (`self.total = v`,
/// `self.items[k] = v`, `self.items.append(v)`) to the reads of the
/// attribute (POSSIBLE: any instance) when those reads are all the analyzed
/// code has: the family of the class (see `Family`) is closed, no code reads
/// attributes by computed name (`getattr`, `vars`, `__dict__`) from an
/// object that may be an instance, and the reads of the attribute through
/// other objects than `self` in the family's methods are few (at most
/// `MAX_OTHER_READS`) and all in functions. A write into the attribute's
/// object also needs every value stored to the attribute to be a container
/// made there or a literal, so no code elsewhere holds the object.
///
/// A write into an attribute of another object (`state.total = v`,
/// `cfg.items[k] = v`, the first parameter of a function), or of `self`
/// in a family only code from elsewhere may also read (a base class from
/// elsewhere, a dataclass, an exception, a class decorator, `self` handed
/// to code from elsewhere), is followed by the attribute's name to every
/// read of an attribute of that name (see `FlowGraph::by_name`), on the
/// same conditions, when no class of the analyzed code has a property of
/// that name and, for `self`, no class of the family has a custom
/// `__setattr__`, `__getattribute__` or `__delattr__` or reads its
/// attributes by computed name. A value assigned to an attribute it does
/// not follow stays an escape (see `FlowGraph::escapes`).
fn self_attributes(
    g: &mut FlowGraph,
    selves: &[MethodSelf],
    setter_params: &HashMap<Id, Id>,
    modules: &BTreeMap<String, ParsedModule>,
    graph: &SnapshotGraph,
    enums: &enums::EnumIndex,
    prefix: &str,
) {
    use crate::fast::HashSet;
    use std::collections::BTreeSet;
    if selves.iter().all(|m| m.writes.is_empty()) {
        return;
    }
    let sites = attribute_sites(modules);
    let records = &enums.records;
    // Call sites with a callee in the analyzed code.
    let analyzed_calls: HashSet<&str> = graph
        .edges
        .iter()
        .filter(|e| e.kind == EdgeKind::Calls)
        .filter_map(|e| e.callsite.as_ref().map(|c| c.id.as_str()))
        .collect();
    // Attributes that functions set on objects which keep them as items, by
    // the function: they are read by other expressions, too.
    let item_sets: HashSet<(&str, &str)> = graph
        .edges
        .iter()
        .filter(|e| e.kind == EdgeKind::Calls)
        .filter_map(|e| {
            let construct = &e.callsite.as_ref()?.construct;
            let attr = construct
                .strip_prefix(IMPLICIT)?
                .strip_prefix("hook:Store:")?;
            let class = e.to.splitn(3, ':').nth(2)?.rsplit_once('.')?.0;
            let kept = sites.item_hooks.contains(class);
            kept.then_some((e.from.splitn(3, ':').nth(2)?, attr))
        })
        .collect();
    let mut by_class: HashMap<&str, Vec<&MethodSelf>> = HashMap::default();
    // Attribute -> its reads, each with the class of the object read from
    // when known: `self`'s in a method, or the class a name was annotated
    // with or made by (`x: Foo`, `x = Foo()`).
    type ClassRead<'r> = (&'r MethodSelf, &'r flow::AttrRead, Option<&'r str>);
    let mut reads_of: HashMap<&str, Vec<ClassRead>> = HashMap::default();
    for m in selves {
        if let Some(c) = &m.class {
            by_class.entry(c.as_str()).or_default().push(m);
        }
        for r in &m.reads {
            // Through the first parameter of a function that is not a
            // method too, by its annotation.
            let class = m.class.as_deref().filter(|_| r.via_self).or_else(|| {
                r.receiver
                    .as_deref()
                    .and_then(|t| instance_class(enums, &m.module, t))
            });
            reads_of
                .entry(r.attr.as_str())
                .or_default()
                .push((m, r, class));
        }
    }
    // Reads by computed name (`vars(x)`, `x.__dict__`, `getattr(x, name)`)
    // on objects that may be instances read any attribute: when they are
    // few and all in functions, they are readers of every attribute
    // written, and do not stop the writes from being followed.
    let mut dynamic_reads: Vec<(&flow::AttrRead, Option<&str>)> = Vec::new();
    let mut dynamic_covered: HashSet<(&str, u32)> = HashSet::default();
    let mut module_reads: Vec<&flow::AttrRead> = Vec::new();
    let mut class_reads: Vec<(&flow::AttrRead, Option<&str>)> = Vec::new();
    for (reader, r, class) in [flow::ANY_ATTRIBUTE, "__dict__"]
        .iter()
        .flat_map(|a| reads_of.get(a).into_iter().flatten())
    {
        let at = (reader.path.as_str(), r.offset);
        if sites.dynamic_sites.contains(&at) {
            dynamic_reads.push((r, *class));
            dynamic_covered.insert(at);
            if sites.class_reads.contains(&at) {
                class_reads.push((r, *class));
            }
        } else if sites.module_reads.contains(&at) {
            module_reads.push(r);
        } else if sites.class_reads.contains(&at) {
            class_reads.push((r, *class));
        }
    }
    let dynamic_followed =
        !sites.dynamic_untracked && dynamic_covered.len() == sites.dynamic_sites.len();
    // Base -> the classes it is a base of (`bases` is the whole chain).
    // Classes that are all a `dict` have no attribute in common by that.
    let mut subclasses: HashMap<&str, Vec<&str>> = HashMap::default();
    for (s, r) in records {
        for b in r.bases.iter().filter(|b| !library::is_container(b)) {
            subclasses.entry(b.as_str()).or_default().push(s.as_str());
        }
    }
    // Whether the classes a class is a base of are all ones another of its
    // own bases is a base of too.
    let mut within: HashMap<(&str, &str), bool> = HashMap::default();
    let mut is_within = |class: &str, base: &str| -> bool {
        let class = records.get_key_value(class).map(|(c, _)| c.as_str());
        // One of code outside the analyzed code too.
        let base = subclasses.get_key_value(base).map(|(b, _)| *b);
        let (Some(class), Some(base)) = (class, base) else {
            return false;
        };
        let has = |c: &str| records[c].bases.iter().any(|b| b == base);
        *within.entry((class, base)).or_insert_with(|| {
            let of = subclasses.get(class).into_iter().flatten();
            class != base && has(class) && of.into_iter().all(|s| has(s))
        })
    };
    // The class and its bases whose subclasses are the whole family: the
    // same for all classes of one with a common base.
    let mut tops = |class: &str| -> Vec<Id> {
        let bases = records.get(class).map_or(&[][..], |r| &r.bases);
        let up: Vec<&str> = std::iter::once(class)
            .chain(bases.iter().map(String::as_str))
            .collect();
        // Of two that are bases of each other the first one by name.
        let mut over = |c: &str, b: &str| is_within(c, b) && !(c < b && is_within(b, c));
        let top = |c: &&str| !up.iter().any(|b| over(c, b));
        let tops: BTreeSet<&str> = up.iter().copied().filter(top).collect();
        tops.into_iter().map(Id::from).collect()
    };
    let family = |tops: &[Id]| -> Family<'_> {
        let mut classes: HashSet<&str> = tops.iter().map(Id::as_str).collect();
        for b in tops {
            classes.extend(subclasses.get(b.as_str()).into_iter().flatten().copied());
        }
        let mut properties = HashSet::default();
        let mut closed = true;
        let mut by_name = true;
        for c in &classes {
            let Some((c, r)) = records.get_key_value(*c) else {
                closed = false;
                continue;
            };
            let dynamic = !dynamic_followed && sites.dynamic_classes.contains(c);
            by_name &= !dynamic
                && (!r.methods.contains_key("__setattr__") || sites.plain_hooks.contains(c));
            properties.extend(
                r.methods
                    .iter()
                    .filter(|(_, d)| *d == "property")
                    .map(|(n, _)| n.as_str())
                    .chain(r.property_setters.keys().map(String::as_str)),
            );
            closed &= !dynamic
                && r.kind == enums::RecordKind::Plain
                && r.opaque.is_none()
                && !r.remade
                && r.class_decorators.is_empty()
                && r.exception_base.is_none()
                && r.bases.iter().all(|b| records.contains_key(b))
                && [
                    "__getattr__",
                    "__getattribute__",
                    "__setattr__",
                    "__delattr__",
                ]
                .iter()
                .all(|m| !r.methods.contains_key(*m))
                && by_class.get(c.as_str()).into_iter().flatten().all(|m| {
                    m.passed
                        .iter()
                        .all(|cs| analyzed_calls.contains(cs.as_str()))
                });
        }
        // Keys borrowed from `records` outlive the closure's arguments.
        let classes = classes
            .into_iter()
            .filter_map(|c| records.get_key_value(c).map(|(k, _)| k.as_str()))
            .collect();
        Family {
            classes,
            closed,
            properties,
            by_name,
        }
    };
    // Writes into an object in an attribute's object (`self.items[k][j] =
    // v`) need every object on the way to be one no other code holds.
    let sharing = selves
        .iter()
        .flat_map(|m| &m.writes)
        .any(|w| w.into == flow::WriteInto::Nested)
        .then(|| sharing::Sharing::of_modules(product_statements(modules)));
    // The class of the object each write writes into, when known: `self`'s
    // in a method, or the class of another object (see
    // `flow::SelfWrite::receiver`).
    let written_class = |m: &MethodSelf, w: &flow::SelfWrite| -> Option<Id> {
        m.class.clone().filter(|_| w.via_self).or_else(|| {
            let t = w.receiver.as_deref()?;
            instance_class(enums, &m.module, t).map(Id::from)
        })
    };
    let mut families: HashMap<Id, std::rc::Rc<Family>> = HashMap::default();
    let mut by_tops: HashMap<Vec<Id>, std::rc::Rc<Family>> = HashMap::default();
    for m in selves.iter().filter(|m| !m.writes.is_empty()) {
        for w in &m.writes {
            if let Some(c) = written_class(m, w) {
                families.entry(c).or_insert_with_key(|c| {
                    let tops = by_tops.entry(tops(c));
                    let of = tops.or_insert_with_key(|tops| std::rc::Rc::new(family(tops)));
                    of.clone()
                });
            }
        }
    }
    // Properties and property setters of any class: a write by that name
    // may run code, and a read may compute.
    let all_properties: HashSet<&str> = records
        .values()
        .flat_map(|r| {
            r.methods
                .iter()
                .filter(|(_, d)| *d == "property")
                .map(|(n, _)| n.as_str())
                .chain(r.property_setters.keys().map(String::as_str))
        })
        .collect();
    // Property -> the value parameters of its setters, in any class.
    let mut setters_of: HashMap<&str, Vec<&Id>> = HashMap::default();
    for (key, param) in setter_params {
        if let Some((_, name)) = key.rsplit_once('.') {
            setters_of.entry(name).or_default().push(param);
        }
    }
    // A class no instance of the family can be an instance of: neither in
    // it nor a base of a class in it. The bases of classes in classes and
    // functions are not known here.
    let unrelated = |fam: &Family, c: &str| {
        !fam.classes.is_empty()
            && records.contains_key(c)
            && !fam.classes.contains(c)
            && subclasses
                .get(c)
                .is_none_or(|ss| ss.iter().all(|s| !fam.classes.contains(s)))
    };
    // Whether every read of the attribute by name is one of the reads
    // recorded in functions.
    let mut covered: HashMap<(&str, bool), bool> = HashMap::default();
    let mut new_links = Vec::new();
    // Attribute (and family, when narrowed to it) -> the hub its writes
    // reach its many reads through.
    let mut attr_hubs: HashMap<Id, Id> = HashMap::default();
    let mut whole_of: HashMap<Option<Id>, Vec<&flow::AttrRead>> = HashMap::default();
    let mut still_written: BTreeSet<&str> = BTreeSet::new();
    for m in selves {
        for w in &m.writes {
            let attr = w.attr.as_str();
            let dunder = attr.starts_with("__") && attr.ends_with("__");
            let private = attr.starts_with('_') && !dunder;
            let all_reads = reads_of.get(attr).map_or(&[][..], Vec::as_slice);
            // The family of the written object's class, when it is known.
            // An object other than `self` of a class with attribute hooks
            // is as one of no known class: its writes are followed by name
            // as before its class was known.
            let mut class = written_class(m, w);
            let mut fam = class.as_deref().and_then(|c| Some(&**families.get(c)?));
            if !(w.via_self && m.class.is_some()) && fam.is_some_and(|f| !f.by_name) {
                (class, fam) = (None, None);
            }
            // A property of the family with a setter: the value written is
            // the setter's parameter.
            if w.into == flow::WriteInto::Attribute
                && let Some(fam) = fam
                && fam.closed
                && fam.properties.contains(attr)
            {
                let params: BTreeSet<&Id> = fam
                    .classes
                    .iter()
                    .filter_map(|c| setter_params.get(format!("{c}.{attr}").as_str()))
                    .collect();
                if !params.is_empty() {
                    for p in params {
                        new_links.push(FlowLink {
                            from: w.node.clone(),
                            to: p.clone(),
                            kind: EdgeKind::DefUse,
                            slot: None,
                            resolution: Resolution::Possible,
                        });
                    }
                    continue;
                }
            }
            // Reads from instances of classes unrelated to the family
            // (through `self` in their methods, or a name annotated with or
            // made by one) read other objects' attributes.
            let narrowed: Vec<(&MethodSelf, &flow::AttrRead, Option<&str>)>;
            let reads = match fam {
                Some(fam)
                    if all_reads
                        .iter()
                        .any(|(_, _, c)| c.is_some_and(|c| unrelated(fam, c))) =>
                {
                    narrowed = all_reads
                        .iter()
                        .filter(|(_, _, c)| !c.is_some_and(|c| unrelated(fam, c)))
                        .copied()
                        .collect();
                    &narrowed[..]
                }
                _ => all_reads,
            };
            let hub_key = if reads.len() < all_reads.len() {
                format!("{attr}@{}", class.as_deref().unwrap_or_default())
            } else {
                attr.to_owned()
            };
            // An attribute of an instance: reads of the attribute through a
            // class (`Config.attr`, `cls.attr`, `super().attr`) read the
            // class's own attribute, not this one.
            let instance = class.is_some();
            let set_by_name = sites.set_any
                || sites
                    .set_classes
                    .iter()
                    .any(|c| fam.is_none_or(|f| f.classes.contains(c.as_str())));
            let shared = set_by_name || sites.shared.contains(attr);
            // Reads from objects not known to be instances of the family
            // (all reads when the class is not known).
            let other_reads = reads
                .iter()
                .filter(|(_, _, c)| {
                    !fam.is_some_and(|fam| c.is_some_and(|c| fam.classes.contains(c)))
                })
                .count();
            let common = (w.into != flow::WriteInto::Nested
                || sharing.as_ref().is_some_and(|s| s.attr_ok(attr, w.depth)))
                && !dunder
                && (dynamic_followed || (!sites.dynamic_all && (private || !sites.dynamic_named)))
                && (w.into == flow::WriteInto::Attribute || !shared)
                && other_reads <= MAX_OTHER_READS
                && *covered.entry((attr, instance)).or_insert_with(|| {
                    let at: HashSet<(&str, u32)> = all_reads
                        .iter()
                        .map(|(reader, r, _)| (reader.path.as_str(), r.offset))
                        .collect();
                    sites.loads.get(attr).is_none_or(|all| {
                        all.iter()
                            .all(|l| at.contains(l) || (instance && sites.class_loads.contains(l)))
                    })
                });
            let closed =
                common && fam.is_some_and(|fam| fam.closed && !fam.properties.contains(attr));
            // Otherwise by the attribute's name: the class is not known (an
            // object other than `self`, the first parameter of a function),
            // or only code outside the analyzed code may read the attribute
            // too (a base class from elsewhere, a dataclass's generated
            // methods, `self` handed to code from elsewhere).
            // The object an attribute holds was made by the analyzed code
            // (see `common`), not handed in from elsewhere.
            // A property of some class: an assignment runs its setter, if any.
            let setters = setters_of.get(attr).map_or(&[][..], Vec::as_slice);
            let by_name = !closed
                && common
                && other_reads <= MAX_OTHER_READS_BY_NAME
                && (!all_properties.contains(attr) || w.into == flow::WriteInto::Attribute)
                && (w.into == flow::WriteInto::Attribute || sites.stored.contains(attr))
                && fam.is_none_or(|fam| fam.by_name)
                && !item_sets.contains(&(m.symbol.as_str(), attr));
            if closed || by_name {
                if by_name {
                    g.by_name.insert(w.node.clone());
                    for p in setters {
                        new_links.push(FlowLink {
                            from: w.node.clone(),
                            to: (*p).clone(),
                            kind: EdgeKind::DefUse,
                            slot: None,
                            resolution: Resolution::Possible,
                        });
                    }
                }
                // Reads by computed name of what may be such an object.
                let may_be = |c: &Option<&str>| match (fam, c) {
                    (Some(fam), Some(c)) => !unrelated(fam, c),
                    _ => true,
                };
                let named =
                    |r: &flow::AttrRead| r.like.as_ref().is_none_or(|like| like.matches(attr));
                let computed = dynamic_reads
                    .iter()
                    .filter(|(r, c)| dynamic_followed && may_be(c) && named(r))
                    .map(|(r, _)| *r);
                let (any, some): (Vec<_>, Vec<_>) = computed.partition(|r| r.like.is_none());
                let of_module = class.is_none() && sites.module_stores.contains(attr);
                let of_module = module_reads
                    .iter()
                    .filter(|r| of_module && named(r))
                    .copied();
                // Reads of every field, when the class of one of the two
                // is known: `asdict(x)`, `x.model_dump()`.
                let of_family = fam.and(class.clone());
                let whole = &*whole_of.entry(of_family.clone()).or_insert_with(|| {
                    let fields = fam.is_none_or(|fam| {
                        let known = |c: &&str| records.get(*c);
                        fam.classes.iter().filter_map(known).any(|r| {
                            r.kind != enums::RecordKind::Plain
                                || r.bases.iter().any(|b| !records.contains_key(b))
                        })
                    });
                    let whole = reads_of.get(flow::WHOLE_OBJECT).into_iter().flatten();
                    whole
                        .filter(|(_, _, c)| fields && (fam.is_some() || c.is_some()) && may_be(c))
                        .map(|(_, r, _)| *r)
                        .collect::<Vec<_>>()
                });
                let on_classes = sites.class_stores.contains(attr);
                let of_class = class_reads
                    .iter()
                    .filter(|(r, c)| on_classes && may_be(c) && named(r))
                    .map(|(r, _)| *r);
                let link = |from: &str, to: &str, slot: &Option<Id>| FlowLink {
                    from: from.into(),
                    to: to.into(),
                    kind: EdgeKind::DefUse,
                    slot: slot.clone(),
                    resolution: Resolution::Possible,
                };
                // Many: each write reaches them through one hub.
                let many = any.len() > MAX_DYNAMIC_READS;
                if many {
                    let all = dynamic_reads.iter().filter(|(r, _)| r.like.is_none());
                    let of = match class.as_deref() {
                        Some(c) if any.len() < all.count() => format!("@{c}"),
                        _ => String::new(),
                    };
                    let hub = format!("{prefix}:hub:dynamic-attribute-reads{of}");
                    new_links.push(link(&w.node, &hub, &None));
                    if g.hubs.insert(hub.as_str().into()) {
                        let to = any
                            .iter()
                            .filter_map(|r| Some((r.consumer.as_ref()?, &r.slot)));
                        new_links.extend(to.map(|(c, slot)| link(&hub, c, slot)));
                    }
                }
                let many_whole = whole.len() > MAX_DYNAMIC_READS;
                if many_whole {
                    let of = of_family.map_or(String::new(), |c| format!("@{c}"));
                    let hub = format!("{prefix}:hub:whole-object-reads{of}");
                    new_links.push(link(&w.node, &hub, &None));
                    if g.hubs.insert(hub.as_str().into()) {
                        let to = whole
                            .iter()
                            .filter_map(|r| Some((r.consumer.as_ref()?, &r.slot)));
                        new_links.extend(to.map(|(c, slot)| link(&hub, c, slot)));
                    }
                }
                let whole = if many_whole { &[][..] } else { &whole[..] };
                let direct = if many { &[][..] } else { &any[..] };
                let computed = direct.iter().chain(&some).copied().chain(of_module);
                for r in computed.chain(of_class).chain(whole.iter().copied()) {
                    if let Some(c) = &r.consumer {
                        new_links.push(FlowLink {
                            from: w.node.clone(),
                            to: c.clone(),
                            kind: EdgeKind::DefUse,
                            slot: r.slot.clone(),
                            resolution: Resolution::Possible,
                        });
                    }
                }
                // Many reads: every write of the attribute reaches them
                // through one hub.
                let from = if reads.len() > MAX_DIRECT_READS {
                    attr_hubs
                        .entry(hub_key.into())
                        .or_insert_with_key(|key| {
                            let id = format!("{prefix}:hub:attribute-reads:{key}");
                            for (_, r, _) in reads {
                                if let Some(c) = &r.consumer {
                                    new_links.push(FlowLink {
                                        from: id.as_str().into(),
                                        to: c.clone(),
                                        kind: EdgeKind::DefUse,
                                        slot: r.slot.clone(),
                                        resolution: Resolution::Possible,
                                    });
                                }
                            }
                            g.hubs.insert(id.as_str().into());
                            id.into()
                        })
                        .clone()
                } else {
                    for (_, r, _) in reads {
                        if let Some(c) = &r.consumer {
                            new_links.push(FlowLink {
                                from: w.node.clone(),
                                to: c.clone(),
                                kind: EdgeKind::DefUse,
                                slot: r.slot.clone(),
                                resolution: Resolution::Possible,
                            });
                        }
                    }
                    continue;
                };
                new_links.push(FlowLink {
                    from: w.node.clone(),
                    to: from,
                    kind: EdgeKind::DefUse,
                    slot: None,
                    resolution: Resolution::Possible,
                });
            } else if let (true, Some(p)) = (w.assigned, &w.param) {
                // Into the object a parameter gives: followed back to the
                // callers (see `param_write_back`).
                g.param_writes.push((w.node.clone(), p.clone()));
            } else if w.assigned {
                // The first condition of `common`, then of `by_name`, that
                // does not hold.
                let kind = if w.into == flow::WriteInto::Nested
                    && !sharing.as_ref().is_some_and(|s| s.attr_ok(attr, w.depth))
                {
                    WriteGap::SharedObject
                } else if dunder {
                    WriteGap::Dunder
                } else if !(dynamic_followed
                    || (!sites.dynamic_all && (private || !sites.dynamic_named)))
                {
                    WriteGap::ComputedName
                } else if w.into != flow::WriteInto::Attribute && shared {
                    WriteGap::SharedObject
                } else if other_reads > MAX_OTHER_READS {
                    WriteGap::ManyReaders
                } else if !common {
                    WriteGap::ReadElsewhere
                } else if other_reads > MAX_OTHER_READS_BY_NAME {
                    WriteGap::ManyReaders
                } else if all_properties.contains(attr) && w.into != flow::WriteInto::Attribute {
                    WriteGap::Property
                } else if w.into != flow::WriteInto::Attribute && !sites.stored.contains(attr) {
                    WriteGap::SharedObject
                } else {
                    WriteGap::AttributeHooks
                };
                g.escape(w.node.clone(), kind);
                still_written.insert(m.symbol.as_str());
            } else {
                g.added_escapes.insert(w.node.clone());
            }
        }
    }
    for symbol in still_written {
        g.incomplete
            .entry(symbol.into())
            .or_default()
            .insert(flow::ATTRIBUTE_WRITE.into());
    }
    g.links.extend(new_links);
}

/// A function's writes into names it declares `nonlocal` (see
/// `GlobalUses::nonlocal_writes`).
type NonlocalWrites = (Id, Vec<Id>, Vec<(Id, Id)>);

/// Reads and writes of module-level names in the functions (see
/// `flow::FunctionFlow::global_reads`), gathered while their flows are
/// built.
#[derive(Default)]
struct GlobalUses {
    /// (function symbol, module, functions it is nested in, reads).
    reads: Vec<(Id, Id, Vec<Id>, Vec<flow::GlobalRead>)>,
    /// (function symbol, module, functions it is nested in, writes).
    writes: Vec<(Id, Id, Vec<Id>, Vec<flow::GlobalWrite>)>,
    /// Module path -> offsets of the name reads the flow builder saw.
    seen: HashMap<Id, crate::fast::HashSet<u32>>,
    /// Function symbol -> its local names.
    locals: HashMap<Id, std::collections::BTreeSet<Id>>,
    /// (function symbol, functions it is nested in, writes into names it
    /// declares `nonlocal`: name, value node).
    nonlocal_writes: Vec<NonlocalWrites>,
    /// Function symbol (without `#n`) -> reads of names it or a function
    /// nested in it declares `nonlocal`.
    closure_reads: HashMap<Id, Vec<flow::GlobalRead>>,
    /// Function symbol (without `#n`) -> names functions nested in it
    /// declare `nonlocal`, with the offsets of every read of each in its
    /// body.
    nonlocal_names: HashMap<Id, BTreeMap<Id, Vec<u32>>>,
    /// Function symbol -> names nested code uses, with the nodes that give
    /// them their values.
    captured_defs: HashMap<Id, BTreeMap<Id, std::collections::BTreeSet<Id>>>,
    /// Function symbol -> the functions it is nested in, nearest first.
    enclosing: HashMap<Id, Vec<Id>>,
}

impl GlobalUses {
    fn add(
        &mut self,
        scope: &Scope,
        path: &str,
        f: &mut flow::FunctionFlow,
        callables: &BTreeMap<String, Callable>,
    ) {
        let seen = self.seen.entry(path.into()).or_default();
        seen.extend(f.local_loads.drain(..));
        seen.extend(f.global_reads.iter().map(|r| r.offset));
        let mut enclosing = Vec::new();
        let mut cur = scope.symbol.split('#').next().unwrap_or(&scope.symbol);
        while let Some((parent, _)) = cur.rsplit_once('.') {
            match callables.get(parent) {
                Some(c) if c.kind == NodeKind::Function => enclosing.push(parent.into()),
                Some(_) => {}
                None => break,
            }
            cur = parent;
        }
        let reads = std::mem::take(&mut f.global_reads);
        let writes = std::mem::take(&mut f.global_writes);
        let mut captured = std::mem::take(&mut f.captured_defs);
        captured.retain(|n, _| f.locals.contains(n));
        if !captured.is_empty() {
            self.captured_defs
                .insert(scope.symbol.as_str().into(), captured);
        }
        if !enclosing.is_empty() {
            self.enclosing
                .insert(scope.symbol.as_str().into(), enclosing.clone());
        }
        let base = scope.symbol.split('#').next().unwrap_or(&scope.symbol);
        if !f.nonlocal_writes.is_empty() {
            self.nonlocal_writes.push((
                scope.symbol.as_str().into(),
                enclosing.clone(),
                std::mem::take(&mut f.nonlocal_writes),
            ));
        }
        if !f.closure_reads.is_empty() {
            self.closure_reads
                .entry(base.into())
                .or_default()
                .append(&mut f.closure_reads);
        }
        for (name, offsets) in std::mem::take(&mut f.nonlocal_names) {
            self.nonlocal_names
                .entry(base.into())
                .or_default()
                .entry(name)
                .or_default()
                .extend(offsets);
        }
        if !writes.is_empty() {
            self.writes.push((
                scope.symbol.as_str().into(),
                scope.module.as_str().into(),
                enclosing.clone(),
                writes,
            ));
        }
        if !reads.is_empty() {
            self.reads.push((
                scope.symbol.as_str().into(),
                scope.module.as_str().into(),
                enclosing,
                reads,
            ));
        }
        self.locals
            .insert(scope.symbol.as_str().into(), std::mem::take(&mut f.locals));
    }
}

/// What binds a name at module level.
enum Binding {
    /// `import ...` / `from ... import ...`: the absolute dotted name.
    Import(String),
    /// Anything else.
    Def(Made),
}

/// What a module-level name is bound to where it is not imported.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Made {
    /// A plain value: `None`, a number, a text.
    Literal,
    /// A dict, list or set made there: no other code holds the object.
    Fresh,
    Other,
}

/// What a name read in a module refers to.
#[derive(PartialEq, Eq)]
enum NameTarget {
    /// A module-level name (`module.name`), here or elsewhere.
    Symbol(String),
    /// A builtin or a module.
    Other,
    /// Bound in more than one way, or a `from m import *` may bind it.
    Unknown,
}

#[derive(Default)]
struct ModuleBindings {
    /// (module, name) -> what binds it at module level.
    bindings: HashMap<(String, String), Vec<Binding>>,
    /// The modules a module imports every name of (`from m import *`), in
    /// order; empty text: one it cannot name.
    star: HashMap<String, Vec<String>>,
    /// `__all__` of the modules where it is a literal list; `None` where it
    /// is made in another way.
    all: HashMap<String, Option<Vec<String>>>,
    /// Imports inside functions and class bodies: (module, target).
    inner_imports: Vec<(String, String)>,
    /// Module -> names bound by imports anywhere in it.
    imported: HashMap<String, crate::fast::HashSet<String>>,
    /// (module, name) of those bound only in `if __name__ == "__main__":`,
    /// which code that imports the module does not get.
    script: crate::fast::HashSet<(String, String)>,
}

impl ModuleBindings {
    fn of(modules: &BTreeMap<String, ParsedModule>) -> Self {
        use ruff_python_ast::Expr;
        use ruff_python_ast::statement_visitor::{StatementVisitor, walk_stmt};
        struct Scan<'a> {
            module: &'a str,
            package: bool,
            depth: usize,
            script: bool,
            out: &'a mut ModuleBindings,
        }
        impl Scan<'_> {
            fn add(&mut self, name: String, binding: Binding) {
                let key = (self.module.to_owned(), name);
                if !self.script {
                    self.out.script.remove(&key);
                } else if !self.out.bindings.contains_key(&key) {
                    self.out.script.insert(key.clone());
                }
                let found = self.out.bindings.entry(key).or_default();
                // `import pkg.a` and `import pkg.b` bind `pkg` to one module.
                let again = |b: &Binding| matches!((b, &binding), (Binding::Import(a), Binding::Import(b)) if a == b);
                if !found.iter().any(again) {
                    found.push(binding);
                }
            }
            fn def(&mut self, name: &str, made: Made) {
                if self.depth == 0 {
                    self.add(name.to_owned(), Binding::Def(made));
                }
            }
            fn target(&mut self, e: &Expr, made: Made) {
                match e {
                    Expr::Name(n) => self.def(n.id.as_str(), made),
                    Expr::Tuple(t) => t.elts.iter().for_each(|e| self.target(e, Made::Other)),
                    Expr::List(l) => l.elts.iter().for_each(|e| self.target(e, Made::Other)),
                    Expr::Starred(s) => self.target(&s.value, Made::Other),
                    _ => {}
                }
            }
        }
        fn made(e: &Expr) -> Made {
            match e {
                e if flow::is_literal(e) => Made::Literal,
                e if flow::fresh_kind(e) == Some(flow::Fresh::Builtin) => Made::Fresh,
                _ => Made::Other,
            }
        }
        impl<'b> StatementVisitor<'b> for Scan<'_> {
            fn visit_stmt(&mut self, stmt: &'b Stmt) {
                match stmt {
                    Stmt::FunctionDef(f) => {
                        self.def(f.name.id.as_str(), Made::Other);
                        self.depth += 1;
                        self.visit_body(&f.body);
                        self.depth -= 1;
                    }
                    Stmt::ClassDef(c) => {
                        self.def(c.name.id.as_str(), Made::Other);
                        self.depth += 1;
                        self.visit_body(&c.body);
                        self.depth -= 1;
                    }
                    Stmt::Import(_) | Stmt::ImportFrom(_) => {
                        if let Stmt::ImportFrom(f) = stmt
                            && self.depth == 0
                            && f.names.iter().any(|a| a.name.id.as_str() == "*")
                        {
                            let from = enums::absolute(
                                self.module,
                                self.package,
                                f.level,
                                f.module.as_ref().map(|x| x.id.as_str()),
                            );
                            self.out
                                .star
                                .entry(self.module.to_owned())
                                .or_default()
                                .push(from.unwrap_or_default());
                        }
                        for (local, target) in
                            enums::import_aliases(self.module, self.package, stmt)
                        {
                            self.out
                                .imported
                                .entry(self.module.to_owned())
                                .or_default()
                                .insert(local.clone());
                            if self.depth == 0 {
                                self.add(local, Binding::Import(target));
                            } else {
                                self.out
                                    .inner_imports
                                    .push((self.module.to_owned(), target));
                            }
                        }
                    }
                    Stmt::Assign(a) => {
                        // `a = b = {}`: two names of one object.
                        let made = match made(&a.value) {
                            Made::Fresh if a.targets.len() > 1 => Made::Other,
                            made => made,
                        };
                        for t in &a.targets {
                            self.target(t, made);
                        }
                    }
                    Stmt::AnnAssign(a) => {
                        if let Some(v) = &a.value {
                            self.target(&a.target, made(v));
                        }
                    }
                    Stmt::AugAssign(a) => self.target(&a.target, Made::Other),
                    Stmt::If(i) if script_block(stmt) => {
                        let around = std::mem::replace(&mut self.script, true);
                        self.visit_body(&i.body);
                        self.script = around;
                        for c in &i.elif_else_clauses {
                            self.visit_body(&c.body);
                        }
                    }
                    // `del name`: nothing reads what the name stood for later.
                    Stmt::For(f) => {
                        self.target(&f.target, Made::Other);
                        walk_stmt(self, stmt);
                    }
                    Stmt::With(w) => {
                        for i in &w.items {
                            if let Some(v) = &i.optional_vars {
                                self.target(v, Made::Other);
                            }
                        }
                        walk_stmt(self, stmt);
                    }
                    Stmt::Try(t) => {
                        for h in &t.handlers {
                            let ruff_python_ast::ExceptHandler::ExceptHandler(h) = h;
                            if let Some(n) = &h.name {
                                self.def(n.id.as_str(), Made::Other);
                            }
                        }
                        walk_stmt(self, stmt);
                    }
                    _ => walk_stmt(self, stmt),
                }
            }
        }
        let mut out = ModuleBindings::default();
        for (name, m) in modules {
            let mut scan = Scan {
                module: name,
                package: m.path.ends_with("__init__.py"),
                depth: 0,
                script: false,
                out: &mut out,
            };
            scan.visit_body(&m.ast.body);
            if out
                .bindings
                .contains_key(&(name.clone(), "__all__".to_owned()))
            {
                out.all.insert(name.clone(), enums::literal_all(m));
            }
        }
        out
    }

    /// What a name a module does not bind itself refers to when it has
    /// `from m import *`. `seen`: the modules looked at for it, which may
    /// import each other's names.
    fn starred<'a>(
        &'a self,
        module: &'a str,
        name: &str,
        modules: &BTreeMap<String, ParsedModule>,
        depth: usize,
        seen: &mut Vec<&'a str>,
    ) -> NameTarget {
        seen.push(module);
        let mut elsewhere: Vec<&String> = Vec::new();
        // What a module has under the name whose `__all__` is computed.
        let mut maybe: Option<NameTarget> = None;
        for from in self.star.get(module).into_iter().flatten().rev() {
            if !modules.contains_key(from) {
                if from.is_empty() {
                    return NameTarget::Unknown;
                }
                elsewhere.push(from);
                continue;
            }
            let all = self.all.get(from);
            let public = match all {
                Some(Some(all)) => all.iter().any(|n| n == name),
                Some(None) => true,
                None => !name.starts_with('_'),
            };
            if !public || seen.contains(&from.as_str()) {
                continue;
            }
            if depth >= 8 {
                return NameTarget::Unknown;
            }
            let found = if self.bindings.contains_key(&(from.clone(), name.to_owned())) {
                self.resolve(from, name, modules, depth + 1)
            } else if modules.contains_key(&format!("{from}.{name}")) {
                // A submodule the package imports somewhere.
                NameTarget::Unknown
            } else if self.star.contains_key(from) {
                match self.starred(from, name, modules, depth, seen) {
                    // Not one of its names.
                    NameTarget::Other => continue,
                    found => found,
                }
            } else {
                continue;
            };
            // A module outside the analyzed code imported later may have
            // the name too. What it holds then is from outside.
            match (&maybe, all) {
                (None, Some(None)) => maybe = Some(found),
                (Some(m), _) if *m != found => return NameTarget::Unknown,
                _ => return found,
            }
        }
        if let Some(found) = maybe {
            return found;
        }
        match elsewhere.first() {
            Some(from) if !eval::PY_BUILTIN_NAMES.contains(&name) => {
                NameTarget::Symbol(format!("{from}.{name}"))
            }
            _ => NameTarget::Other,
        }
    }

    /// What `name` read in `module` (outside any function that binds it)
    /// refers to.
    fn resolve(
        &self,
        module: &str,
        name: &str,
        modules: &BTreeMap<String, ParsedModule>,
        depth: usize,
    ) -> NameTarget {
        match self.bindings.get(&(module.to_owned(), name.to_owned())) {
            Some(bs) => {
                let mut found: Option<String> = None;
                for b in bs {
                    let t = match b {
                        Binding::Def(_) => format!("{module}.{name}"),
                        Binding::Import(target) => match self.follow(target, modules, depth) {
                            NameTarget::Symbol(s) => s,
                            other if bs.len() == 1 => return other,
                            _ => return NameTarget::Unknown,
                        },
                    };
                    match &found {
                        Some(f) if *f != t => return NameTarget::Unknown,
                        _ => found = Some(t),
                    }
                }
                found.map_or(NameTarget::Unknown, NameTarget::Symbol)
            }
            None if self.star.contains_key(module) => {
                // The key of the map lives as long as the names in it.
                let (module, _) = self.star.get_key_value(module).expect("just found");
                self.starred(module, name, modules, depth, &mut Vec::new())
            }
            None if eval::PY_BUILTIN_NAMES.contains(&name) => NameTarget::Other,
            None => NameTarget::Symbol(format!("{module}.{name}")),
        }
    }

    /// What an imported dotted name refers to.
    fn follow(
        &self,
        target: &str,
        modules: &BTreeMap<String, ParsedModule>,
        depth: usize,
    ) -> NameTarget {
        if modules.contains_key(target) {
            return NameTarget::Other;
        }
        match target.rsplit_once('.') {
            Some((m, n)) if modules.contains_key(m) => {
                if depth < 8 {
                    self.resolve(m, n, modules, depth + 1)
                } else {
                    NameTarget::Unknown
                }
            }
            // Outside the analyzed code.
            _ => NameTarget::Symbol(target.to_owned()),
        }
    }
}

/// Link what gives a name its value to the reads of the name in the code
/// nested in the function (`def show(x)` with `def inner(): return x`).
fn closure_links(g: &mut FlowGraph, uses: &GlobalUses) {
    let mut links = Vec::new();
    let free = uses.reads.iter().map(|(f, _, _, reads)| (f, reads));
    for (f, reads) in free.chain(&uses.closure_reads) {
        let Some(enclosing) = uses.enclosing.get(f) else {
            continue;
        };
        for r in reads {
            let Some(c) = r.consumer.as_ref().filter(|_| !r.declared) else {
                continue;
            };
            let owner = enclosing.iter().find(|e| {
                uses.locals
                    .get(*e)
                    .is_some_and(|l| l.contains(r.name.as_str()))
            });
            let own = uses
                .locals
                .get(f)
                .is_some_and(|l| l.contains(r.name.as_str()));
            let defs = owner
                .filter(|_| !own)
                .and_then(|o| uses.captured_defs.get(o)?.get(r.name.as_str()));
            links.extend(defs.into_iter().flatten().map(|d| FlowLink {
                from: d.clone(),
                to: c.clone(),
                kind: EdgeKind::DefUse,
                slot: r.slot.clone(),
                resolution: Resolution::Possible,
            }));
        }
    }
    g.links.extend(links);
}

/// Functions given as arguments (`pool.submit(work, n)`, `map(work, xs)`),
/// for the calls of code outside the analyzed code.
struct Handed<'c> {
    /// The functions some arguments are, found by where they come from.
    found: &'c HandedFound,
    /// Arguments that may be methods of objects, or objects that are called
    /// (see `flow::FunctionFlow::held_args`).
    held: BTreeMap<(Id, Id), (Option<Id>, bool)>,
    /// The names functions and classes have.
    names: crate::fast::HashSet<&'c str>,
    /// (calling function, call node, slot, the argument as written).
    args: Vec<(Id, Id, Id, Id)>,
    lambdas: Vec<HandedLambda>,
    packed: crate::fast::HashSet<(Id, Id)>,
}

/// Most nodes a lambda is followed to as a value.
const MAX_LAMBDA_NODES: usize = 500;

/// A lambda with parameters.
struct HandedLambda {
    /// The function it is in.
    symbol: Id,
    /// What reads it: a call node with the slot, or a value node.
    reader: (Id, Option<Id>),
    params: Vec<flow::Param>,
}

/// A function given to a call, and how many of its first parameters the
/// call does not give (`self` of a method taken from an object).
#[derive(Clone)]
struct HandedFunction {
    id: Id,
    offset: usize,
}

impl HandedFunction {
    /// The parameter that gets the object a method is taken from.
    fn object<'i>(&self, info: &'i FnInfo) -> Option<&'i Id> {
        let first = info.params.first().filter(|_| self.offset == 1)?;
        (first.2 == flow::ParamKind::Positional && !self.id.ends_with(".__init__"))
            .then_some(&first.1)
    }
}

/// The functions arguments of calls are, by (call node, slot).
type HandedFound = BTreeMap<(Id, Id), Vec<HandedFunction>>;

/// The arguments asked about, and those that are functions.
#[derive(Default)]
struct AskedHanded {
    asked: crate::fast::HashSet<(Id, Id)>,
    found: HandedFound,
}

/// Calls whose result does not depend on what the functions they are given
/// return.
const RESULT_UNUSED: [&str; 50] = [
    "Process",
    "Thread",
    "Timer",
    "add",
    "add_api_route",
    "add_argument",
    "add_callback",
    "add_command",
    "add_done_callback",
    "add_event_handler",
    "add_handler",
    "add_job",
    "add_listener",
    "add_middleware",
    "add_route",
    "add_signal_handler",
    "add_url_rule",
    "addfinalizer",
    "after",
    "after_idle",
    "append",
    "bind",
    "call_at",
    "call_later",
    "call_soon",
    "call_soon_threadsafe",
    "connect",
    "do",
    "extend",
    "finalize",
    "insert",
    "isinstance",
    "issubclass",
    "on",
    "on_event",
    "register",
    "set_defaults",
    "setattr",
    "settrace",
    "signal",
    "spawn_callback",
    "start_new_thread",
    "start_soon",
    "subscribe",
    "update",
    "print",
    "debug",
    "info",
    "warning",
    "hasattr",
];

/// Builtins that do not give back a function they get.
const GIVES_PLAIN: [&str; 16] = [
    "abs",
    "all",
    "any",
    "bool",
    "bytes",
    "float",
    "hash",
    "int",
    "isinstance",
    "len",
    "print",
    "range",
    "repr",
    "round",
    "str",
    "sum",
];

/// Calls that give a function the items of their arguments, or of the
/// object they are a method of.
const GIVES_ITEMS: [&str; 20] = [
    "accumulate",
    "agg",
    "aggregate",
    "apply",
    "applymap",
    "filter",
    "foreach",
    "groupby",
    "imap",
    "imap_unordered",
    "map",
    "max",
    "min",
    "pipe",
    "reduce",
    "sort",
    "sort_values",
    "sorted",
    "starmap",
    "transform",
];

impl<'c> Handed<'c> {
    fn of(callables: &'c BTreeMap<String, Callable>, found: &'c HandedFound) -> Self {
        let last = |s: &'c String| {
            let base = s.split('#').next().unwrap_or(s);
            base.rsplit('.').next().unwrap_or(base)
        };
        Handed {
            found,
            held: BTreeMap::new(),
            names: callables.keys().map(last).collect(),
            args: Vec::new(),
            lambdas: Vec::new(),
            packed: crate::fast::HashSet::default(),
        }
    }

    fn add(&mut self, scope: &Scope, f: &mut flow::FunctionFlow) {
        let mut calls: crate::fast::HashSet<Id> = crate::fast::HashSet::default();
        for ((call, slot), text) in std::mem::take(&mut f.named_args) {
            let last = text.rsplit('.').next().unwrap_or(&text);
            if self.names.contains(last.trim()) {
                calls.insert(call.clone());
                self.args
                    .push((scope.symbol.as_str().into(), call, slot, text));
            }
        }
        for (key, (method, called)) in std::mem::take(&mut f.held_args) {
            let method = method.filter(|m| self.names.contains(m.as_str()));
            if called || method.is_some() {
                calls.insert(key.0.clone());
                self.held.insert(key, (method, called));
            }
        }
        for ((to, slot, _), params) in std::mem::take(&mut f.lambdas) {
            if slot.is_some() {
                calls.insert(to.clone());
            }
            self.lambdas.push(HandedLambda {
                symbol: scope.symbol.as_str().into(),
                reader: (to, slot),
                params,
            });
        }
        let packed = std::mem::take(&mut f.packed_args);
        self.packed.extend(
            packed
                .into_iter()
                .filter(|(c, _)| calls.contains(c.as_str())),
        );
    }
}

/// The parameters of a function an argument slot of a call binds to, with
/// `offset` parameters given before the arguments.
fn bound_params<'i>(params: &'i [flow::Param], slot: &str, offset: usize) -> Vec<&'i Id> {
    use flow::ParamKind::{KeywordOnly, Positional, VarArgs, VarKwargs};
    let of = |kinds: &'static [flow::ParamKind]| {
        params
            .iter()
            .filter(move |p| kinds.contains(&p.2))
            .map(|p| &p.1)
    };
    let named = [Positional, KeywordOnly];
    if let Some(i) = slot
        .strip_prefix("args[")
        .and_then(|s| s.strip_suffix(']'))
        .and_then(|s| s.parse::<usize>().ok())
    {
        let at = of(&[Positional]).nth(i + offset);
        return at.or_else(|| of(&[VarArgs]).next()).into_iter().collect();
    }
    match slot.strip_prefix("kw:").filter(|n| *n != "*") {
        Some(name) => params
            .iter()
            .find(|p| p.0 == name && named.contains(&p.2))
            .map(|p| &p.1)
            .or_else(|| of(&[VarKwargs]).next())
            .into_iter()
            .collect(),
        None => unpacked_params(params, &[], slot == "kw:*", offset),
    }
}

/// The arguments given by their places before the first `*xs`.
fn before_unpacked(args: &[(Id, Span)]) -> usize {
    args.iter()
        .take_while(|a| a.0 != "args[*]")
        .filter(|a| slot_index(&a.0).is_some())
        .count()
}

/// Whether the argument at `slot` comes after a `*xs`: its place is not
/// known.
fn after_unpacked(args: &[(Id, Span)], slot: &str) -> bool {
    slot_index(slot).is_some_and(|i| i >= before_unpacked(args))
        && args.iter().any(|a| a.0 == "args[*]")
}

/// The parameters that may get what `*xs`, or `**xs` if `named`, gives in a
/// call with these arguments, with `offset` parameters given before them.
fn unpacked_params<'i>(
    params: &'i [flow::Param],
    args: &[(Id, Span)],
    named: bool,
    offset: usize,
) -> Vec<&'i Id> {
    use flow::ParamKind::{KeywordOnly, Positional, VarArgs, VarKwargs};
    let positional = params.iter().filter(|p| p.2 == Positional);
    let others = params.iter().filter(|p| match p.2 {
        Positional => false,
        KeywordOnly | VarKwargs => named,
        VarArgs => !named,
    });
    let given = |p: &&flow::Param| {
        let slot = |a: &(Id, Span)| a.0.strip_prefix("kw:") == Some(p.0.as_str());
        matches!(p.2, VarArgs | VarKwargs) || !args.iter().any(slot)
    };
    positional
        .skip(offset + before_unpacked(args))
        .chain(others)
        .filter(given)
        .map(|p| &p.1)
        .collect()
}

/// The place of a positional argument.
fn slot_index(slot: &str) -> Option<usize> {
    slot.strip_prefix("args[")?.strip_suffix(']')?.parse().ok()
}

/// The parameters of a function given at slot `at` to a call of outside code
/// that may get what the call has at another slot (`packed`: a display).
fn handed_params<'i>(
    params: &'i [flow::Param],
    callee: &str,
    (at, slot, packed): (&str, &str, bool),
    offset: usize,
) -> Vec<&'i Id> {
    let items = GIVES_ITEMS.contains(&callee);
    if slot == at || slot == "func" || (slot == "receiver" && !items) {
        return Vec::new();
    }
    match (slot_index(at), slot_index(slot)) {
        // An argument before the function is for the call itself.
        (Some(j), Some(i)) if i < j && !items => Vec::new(),
        (Some(j), Some(i)) if i > j && !packed && !matches!(callee, "reduce" | "accumulate") => {
            bound_params(params, &format!("args[{}]", i - j - 1), offset)
        }
        (Some(_), None) if slot.starts_with("kw:") && params.iter().any(|p| slot[3..] == p.0) => {
            bound_params(params, slot, offset)
        }
        // `Thread(target=run, args=xs, kwargs=named)`
        _ => {
            let mut to = bound_params(params, "args[*]", offset);
            for p in bound_params(params, "kw:*", offset) {
                if !to.contains(&p) {
                    to.push(p);
                }
            }
            to
        }
    }
}

/// Link what calls give a lambda to its parameters (POSSIBLE): the calls the
/// lambda gets to as a value (`f = lambda v: ...`, `f(x)`; `apply(lambda v:
/// ..., x)` with `def apply(f, x): return f(x)`), and the other arguments of
/// calls of outside code that get it (`map(lambda v: ..., xs)`).
fn lambda_links(
    g: &mut FlowGraph,
    handed: &Handed,
    slots: &HashMap<Id, Slots>,
    linked: &crate::fast::HashSet<Id>,
    (modules, graph, infos): (
        &BTreeMap<String, ParsedModule>,
        &SnapshotGraph,
        &HashMap<Id, FnInfo>,
    ),
) {
    use crate::fast::HashSet;
    type To<'a> = (&'a str, Option<&'a str>, &'a EdgeKind);
    let mut out: HashMap<&str, Vec<To>> = HashMap::default();
    if !handed.lambdas.is_empty() {
        for l in &g.links {
            let to = (l.to.as_str(), l.slot.as_deref(), &l.kind);
            out.entry(&l.from).or_default().push(to);
        }
    }
    // Calls of classes of the code: the object keeps the lambda.
    let classes: HashSet<&str> = graph
        .nodes
        .iter()
        .filter(|n| n.kind == NodeKind::Class)
        .map(|n| n.id.as_str())
        .collect();
    let makes: HashSet<&str> = graph
        .edges
        .iter()
        .filter(|e| e.kind == EdgeKind::Calls && classes.contains(e.to.as_str()))
        .filter_map(|e| Some(e.callsite.as_ref()?.id.as_str()))
        .collect();
    let mut links: Vec<FlowLink> = Vec::new();
    for l in &handed.lambdas {
        let params = &l.params;
        // With what `partial` gave it, and whether it may be what outside
        // code made of the lambda.
        let mut at = vec![(l.reader.0.as_str(), l.reader.1.as_deref(), 0, false)];
        let mut seen: HashSet<(&str, Option<&str>, usize, bool)> = at.iter().copied().collect();
        while let Some((node, slot, given, made)) = at.pop() {
            let Some(n) = g.nodes.get(node) else { continue };
            let call = n.kind == NodeKind::Callsite;
            let (mut next_given, mut next_made) = (given, made);
            if let (true, Some(at)) = (call, slot) {
                let callee = n.label.rsplit('.').next().unwrap_or(&n.label).trim();
                if at != "func" && GIVES_PLAIN.contains(&callee) {
                    continue;
                }
                let function = |at: &str| match at.strip_prefix("kw:") {
                    Some(name) => flow::calls_named(callee, name),
                    None => {
                        slot_index(at).is_some_and(|i| flow::called_argument(callee) == Some(i))
                    }
                };
                for s in slots.get(node).into_iter().flatten() {
                    let packed = handed.packed.contains(&(node.into(), s.clone()));
                    let to = match at {
                        "func" if s != "func" && s != "receiver" => bound_params(params, s, given),
                        "func" | "receiver" => Vec::new(),
                        _ if linked.contains(node) || makes.contains(node) => Vec::new(),
                        // `json.dump(rows.map(lambda v: ...), f)`
                        _ if made && !function(at) => Vec::new(),
                        _ => handed_params(params, callee, (at, s, packed), given),
                    };
                    links.extend(to.into_iter().map(|p| FlowLink {
                        from: node.into(),
                        to: p.clone(),
                        kind: EdgeKind::ArgToParam,
                        slot: Some(s.clone()),
                        resolution: Resolution::Possible,
                    }));
                }
                if callee == "partial" && at == "args[0]" {
                    let first = n.args.iter().filter(|a| slot_index(&a.0).is_some());
                    next_given += first.count().saturating_sub(1);
                } else if at != "func" {
                    next_made |= !linked.contains(node);
                }
            }
            if seen.len() > MAX_LAMBDA_NODES {
                continue;
            }
            for (to, s, kind) in out.get(node).into_iter().flatten() {
                let next = match kind {
                    // What a call gives is another value than the lambda,
                    // except when outside code may give it back.
                    EdgeKind::ArgToParam if *s == slot => (*to, None, next_given, next_made),
                    EdgeKind::ArgToParam => continue,
                    _ if call
                        && (slot == Some("func") || slot.is_some() && linked.contains(node)) =>
                    {
                        continue;
                    }
                    EdgeKind::DefUse => (*to, *s, next_given, next_made),
                    _ => (*to, None, next_given, next_made),
                };
                if seen.insert(next) {
                    at.push(next);
                }
            }
        }
    }
    lambda_targets(g, handed, slots, (modules, graph, infos), &mut links);
    g.links.extend(links);
}

/// Link the arguments of the calls the call graph has of lambdas (by the
/// scope a lambda is in: any one there the arguments fit). One of a module's
/// or a class's own code has no nodes: what its calls in the body take from
/// its parameters is linked to the parameters of the functions they call.
fn lambda_targets(
    g: &FlowGraph,
    handed: &Handed,
    slots: &HashMap<Id, Slots>,
    (modules, graph, infos): (
        &BTreeMap<String, ParsedModule>,
        &SnapshotGraph,
        &HashMap<Id, FnInfo>,
    ),
    links: &mut Vec<FlowLink>,
) {
    use flow::ParamKind::{KeywordOnly, Positional, VarArgs, VarKwargs};
    let mut calls: Vec<(&str, &str)> = Vec::new();
    for e in graph.edges.iter().filter(|e| e.kind == EdgeKind::Calls) {
        let Some(mut scope) = e.to.splitn(3, ':').nth(2).filter(|s| s.ends_with('>')) else {
            continue;
        };
        while let Some((outer, last)) = scope.rsplit_once('.')
            && last.starts_with("<lambda")
        {
            scope = outer;
        }
        if let Some(c) = &e.callsite
            && !scope.ends_with('>')
            && slots.contains_key(c.id.as_str())
        {
            calls.push((scope, c.id.as_str()));
        }
    }
    if calls.is_empty() {
        return;
    }
    let fits = |call: &str, params: &[flow::Param]| {
        let Some(n) = g.nodes.get(call) else {
            return false;
        };
        let of = |kind| params.iter().filter(move |p| p.2 == kind);
        let count = n.args.iter().filter(|a| slot_index(&a.0).is_some()).count();
        let known = |name: &str| {
            let mut named = of(Positional).chain(of(KeywordOnly));
            name == "*" || named.any(|p| p.0 == name)
        };
        (count <= of(Positional).count() || of(VarArgs).next().is_some())
            && (of(VarKwargs).next().is_some()
                || n.args
                    .iter()
                    .filter_map(|a| a.0.strip_prefix("kw:"))
                    .all(known))
    };
    let mut link = |from: &str, to: &str, slot: &str| {
        links.push(FlowLink {
            from: from.into(),
            to: to.into(),
            kind: EdgeKind::ArgToParam,
            slot: Some(slot.into()),
            resolution: Resolution::Possible,
        });
    };
    let mut in_functions: HashMap<&str, Vec<&HandedLambda>> = HashMap::default();
    for l in &handed.lambdas {
        let symbol = l.symbol.split('#').next().unwrap_or(&l.symbol);
        in_functions.entry(symbol).or_default().push(l);
    }
    // Lambdas of the code of modules, by scope.
    let mut outside: HashMap<&str, Vec<ModuleLambda>> = HashMap::default();
    let mut calls_in = None;
    for (scope, call) in calls {
        let given = slots[call]
            .into_iter()
            .filter(|s| *s != "func" && *s != "receiver");
        if let Some(own) = in_functions.get(scope) {
            for l in own.iter().filter(|l| fits(call, &l.params)) {
                for s in given.clone() {
                    for p in bound_params(&l.params, s, 0) {
                        link(call, p, s);
                    }
                }
            }
            continue;
        }
        let found = outside.entry(scope).or_insert_with(|| {
            module_lambdas(
                scope,
                modules,
                calls_in.get_or_insert_with(|| calls_by_path(graph)),
            )
        });
        for l in found.iter().filter(|l| fits(call, &l.params)) {
            for s in given.clone() {
                for name in bound_params(&l.params, s, 0) {
                    for (callee, slot, names) in &l.calls {
                        let Some(info) = infos.get(callee).filter(|_| names.contains(name)) else {
                            continue;
                        };
                        for p in bound_params(&info.params, slot, usize::from(info.bound)) {
                            link(call, p, s);
                        }
                    }
                }
            }
        }
    }
}

/// A lambda in the code of a module or a class outside functions.
struct ModuleLambda {
    params: Vec<flow::Param>,
    /// The calls in its body: the callee (node id), an argument slot and the
    /// names the argument reads.
    calls: Vec<(Id, Id, crate::fast::HashSet<Id>)>,
}

/// Where the calls of each file are, and what they call.
fn calls_by_path(graph: &SnapshotGraph) -> HashMap<&str, Vec<(&Span, &str)>> {
    let mut out: HashMap<&str, Vec<(&Span, &str)>> = HashMap::default();
    for e in graph.edges.iter().filter(|e| e.kind == EdgeKind::Calls) {
        if let Some(at) = e.callsite.as_ref().and_then(|c| c.source.as_ref()) {
            let calls = out.entry(at.path.as_str()).or_default();
            calls.push((at, e.to.as_str()));
        }
    }
    out
}

/// The lambdas with parameters of a module's or a class's own code.
fn module_lambdas(
    scope: &str,
    modules: &BTreeMap<String, ParsedModule>,
    calls: &HashMap<&str, Vec<(&Span, &str)>>,
) -> Vec<ModuleLambda> {
    use flow::ParamKind::{KeywordOnly, Positional, VarArgs, VarKwargs};
    use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
    use ruff_python_ast::{Expr, ExprCall, ExprLambda, Stmt};
    #[derive(Default)]
    struct Lambdas<'a>(Vec<&'a ExprLambda>);
    impl<'a> Visitor<'a> for Lambdas<'a> {
        fn visit_stmt(&mut self, s: &'a Stmt) {
            match s {
                Stmt::FunctionDef(f) => {
                    f.decorator_list
                        .iter()
                        .for_each(|d| self.visit_expr(&d.expression));
                    self.visit_parameters(&f.parameters);
                }
                _ => walk_stmt(self, s),
            }
        }
        fn visit_expr(&mut self, e: &'a Expr) {
            if let Expr::Lambda(l) = e {
                self.0.push(l);
            }
            walk_expr(self, e);
        }
    }
    #[derive(Default)]
    struct Calls<'a>(Vec<&'a ExprCall>);
    impl<'a> Visitor<'a> for Calls<'a> {
        fn visit_expr(&mut self, e: &'a Expr) {
            if let Expr::Call(c) = e {
                self.0.push(c);
            }
            walk_expr(self, e);
        }
    }
    struct Names(crate::fast::HashSet<Id>);
    impl<'a> Visitor<'a> for Names {
        fn visit_expr(&mut self, e: &'a Expr) {
            if let Expr::Name(n) = e {
                self.0.insert(n.id.as_str().into());
            }
            walk_expr(self, e);
        }
    }
    let mut names = std::iter::successors(Some(scope), |s| s.rsplit_once('.').map(|(s, _)| s));
    let Some(module) = names.find_map(|m| modules.get(m)) else {
        return Vec::new();
    };
    let mut callees: HashMap<(u64, u64, u64, u64), Vec<&str>> = HashMap::default();
    let key = |s: &Span| (s.start_line, s.start_column, s.end_line, s.end_column);
    for (at, to) in calls.get(module.path.as_str()).into_iter().flatten() {
        callees.entry(key(at)).or_default().push(to);
    }
    let mut lambdas = Lambdas::default();
    for s in &module.ast.body {
        lambdas.visit_stmt(s);
    }
    let mut out = Vec::new();
    for l in lambdas.0 {
        let Some(p) = &l.parameters else { continue };
        let param = |p: &ruff_python_ast::Parameter, kind| {
            let name = Id::from(p.name.id.as_str());
            (name.clone(), name, kind)
        };
        let plain = p.posonlyargs.iter().chain(&p.args);
        let params: Vec<flow::Param> = plain
            .map(|x| param(&x.parameter, Positional))
            .chain(p.vararg.iter().map(|x| param(x, VarArgs)))
            .chain(
                p.kwonlyargs
                    .iter()
                    .map(|x| param(&x.parameter, KeywordOnly)),
            )
            .chain(p.kwarg.iter().map(|x| param(x, VarKwargs)))
            .collect();
        let mut inner = Calls::default();
        inner.visit_expr(&l.body);
        let mut calls = Vec::new();
        for c in inner.0 {
            let Some(to) = callees.get(&key(&module.span(c.range()))) else {
                continue;
            };
            let positional = c.arguments.args.iter().enumerate().map(|(i, a)| match a {
                Expr::Starred(_) => ("args[*]".to_owned(), a),
                a => (format!("args[{i}]"), a),
            });
            let keywords = c.arguments.keywords.iter().map(|k| {
                let name = k.arg.as_ref().map_or("*", |n| n.id.as_str());
                (format!("kw:{name}"), &k.value)
            });
            for (slot, a) in positional.chain(keywords) {
                let mut names = Names(crate::fast::HashSet::default());
                names.visit_expr(a);
                for t in to {
                    calls.push(((*t).into(), slot.as_str().into(), names.0.clone()));
                }
            }
        }
        out.push(ModuleLambda { params, calls });
    }
    out
}

/// Link the other arguments of a call of code outside the analyzed code to
/// the parameters of the functions it is given, and what those return to
/// its result (POSSIBLE): `pool.submit(work, n)`, `map(work, xs)`,
/// `Thread(target=work, args=(n,))`, `partial(work, n)` and the calls of
/// what it gives.
fn handed_links(
    g: &mut FlowGraph,
    handed: &Handed,
    uses: &GlobalUses,
    infos: &HashMap<Id, FnInfo>,
    (slots, linked): (&HashMap<Id, Slots>, &crate::fast::HashSet<Id>),
    attr_args: &mut BTreeMap<(Id, Id), (flow::ArgObject, Id)>,
    (modules, callables, graph, enums): (
        &BTreeMap<String, ParsedModule>,
        &BTreeMap<String, Callable>,
        &SnapshotGraph,
        &enums::EnumIndex,
    ),
) -> crate::fast::HashSet<(Id, Id)> {
    let mut known = crate::fast::HashSet::default();
    let calls: Vec<_> = handed
        .args
        .iter()
        .filter(|(_, call, _, _)| !linked.contains(call))
        .collect();
    if calls.is_empty() && handed.found.is_empty() {
        return known;
    }
    let bindings = ModuleBindings::of(modules);
    let function = |symbol: &str, text: &str| -> Option<HandedFunction> {
        let of = |symbol: &str, offset: usize| -> Option<HandedFunction> {
            let c = callables.get(symbol)?;
            let (c, offset) = match c.kind {
                NodeKind::Class => (callables.get(&format!("{symbol}.__init__"))?, 1),
                _ => (c, offset),
            };
            Some(HandedFunction {
                id: c.id.as_str().into(),
                offset,
            })
        };
        let base = symbol.split('#').next().unwrap_or(symbol);
        let (first, rest) = text
            .split_once('.')
            .map_or((text, None), |(f, r)| (f, Some(r)));
        let is_local = |f: &str| uses.locals.get(f).is_some_and(|l| l.contains(first));
        let class = base.rsplit_once('.').map(|(c, _)| c);
        if is_local(symbol) {
            return match (rest, class) {
                (None, _) => of(&format!("{base}.{first}"), 0),
                // `self.work`, `cls.work`.
                (Some(m), Some(class)) if matches!(first, "self" | "cls") && !m.contains('.') => {
                    let (found, kind) = enums.find_method(class, &privates::mangled(class, m))?;
                    let offset = usize::from(kind != "staticmethod");
                    of(&found, offset).filter(|_| kind != "property")
                }
                _ => None,
            };
        }
        for e in uses.enclosing.get(symbol).into_iter().flatten() {
            if is_local(e) {
                return of(&format!("{e}.{first}"), 0).filter(|_| rest.is_none());
            }
        }
        let module = modules
            .keys()
            .filter(|m| {
                base.strip_prefix(m.as_str())
                    .is_some_and(|r| r.starts_with('.'))
            })
            .max_by_key(|m| m.len())?;
        let mut dotted = match bindings.resolve(module, first, modules, 0) {
            NameTarget::Symbol(s) => s,
            NameTarget::Other => match bindings
                .bindings
                .get(&(module.clone(), first.to_owned()))?
                .as_slice()
            {
                [Binding::Import(t)] => t.clone(),
                _ => return None,
            },
            NameTarget::Unknown => return None,
        };
        let Some(rest) = rest else {
            return of(&dotted, 0);
        };
        dotted = format!("{dotted}.{rest}");
        match bindings.follow(&dotted, modules, 0) {
            NameTarget::Symbol(s) => of(&s, 0).or_else(|| {
                // `Work.run` of a class.
                let (class, _) = s.rsplit_once('.')?;
                let (found, kind) = enums.find_method(class, &privates::attribute_of(&s))?;
                of(&found, usize::from(kind == "classmethod")).filter(|_| kind != "property")
            }),
            _ => None,
        }
    };
    // Arguments the function gets the items of, not the object itself.
    let mut items: Vec<(Id, Id)> = Vec::new();
    let mut links: Vec<FlowLink> = Vec::new();
    let mut link = |from: &str, to: &str, kind: EdgeKind, slot: Option<&str>| {
        links.push(FlowLink {
            from: from.into(),
            to: to.into(),
            kind,
            slot: slot.map(Id::from),
            resolution: Resolution::Possible,
        });
    };
    let none = Slots::default();
    let given = |call: &str| slots.get(call).unwrap_or(&none);
    // Calls of `partial`: the function, and the parameters it gives.
    let mut partials: Vec<(&str, &str, usize)> = Vec::new();
    let mut functions: Vec<(&str, &str, HandedFunction)> = Vec::new();
    // `f = wrapped(f)`
    let rebound = |symbol: &str, text: &str| {
        let first = text.split('.').next().unwrap_or(text);
        let of = |m: &str| bindings.bindings.get(&(m.to_owned(), first.to_owned()));
        std::iter::successors(Some(symbol), |s| Some(s.rsplit_once('.')?.0))
            .find_map(of)
            .is_some_and(|b| b.len() > 1)
    };
    for (symbol, call, at, text) in calls {
        if let Some(f) = function(symbol, text) {
            let wrapped = infos.get(&f.id).is_some_and(|i| i.decorated);
            if !wrapped && !rebound(symbol, text) {
                known.insert((call.clone(), at.clone()));
            }
            functions.push((call, at, f));
        }
    }
    for ((call, at), found) in handed.found {
        functions.extend(found.iter().map(|f| (&**call, &**at, f.clone())));
    }
    for (call, at, f) in functions {
        let Some(n) = g.nodes.get(call).filter(|n| n.kind == NodeKind::Callsite) else {
            continue;
        };
        let Some((id, info)) = infos.get_key_value(&f.id) else {
            continue;
        };
        let callee = n.label.rsplit('.').next().unwrap_or(&n.label).trim();
        for slot in given(call) {
            let key = (call.into(), slot.clone());
            let packed = handed.packed.contains(&key);
            if packed || GIVES_ITEMS.contains(&callee) {
                items.push(key);
            }
            for p in handed_params(&info.params, callee, (at, slot, packed), f.offset) {
                link(call, p, EdgeKind::ArgToParam, Some(slot));
            }
        }
        if let Some(object) = f
            .object(info)
            .filter(|_| handed.held.contains_key(&(call.into(), at.into())))
        {
            link(call, object, EdgeKind::ArgToParam, Some(at));
        }
        if callee == "partial" && at == "args[0]" {
            let first = n
                .args
                .iter()
                .filter(|(s, _)| slot_index(s).is_some())
                .count();
            partials.push((call, id, f.offset + first.saturating_sub(1)));
        } else if !RESULT_UNUSED.contains(&callee) {
            for r in &info.returns {
                link(r, call, EdgeKind::ReturnToCall, None);
            }
        }
    }
    if !partials.is_empty() {
        let mut out: HashMap<&str, Vec<(&str, Option<&str>)>> = HashMap::default();
        for l in g.links.iter().filter(|l| l.kind == EdgeKind::DefUse) {
            out.entry(&l.from)
                .or_default()
                .push((&l.to, l.slot.as_deref()));
        }
        // Calls the call graph has of the function, by another name.
        let mut called: HashMap<&str, Vec<&str>> = HashMap::default();
        let functions: crate::fast::HashSet<&str> = partials.iter().map(|p| p.1).collect();
        for e in graph.edges.iter().filter(|e| e.kind == EdgeKind::Calls) {
            if let Some(c) = &e.callsite
                && functions.contains(e.to.as_str())
            {
                called.entry(e.to.as_str()).or_default().push(&c.id);
            }
        }
        for (call, id, offset) in partials {
            let info = &infos[id];
            let mut calls: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
            let (mut at, mut seen) = (vec![call], crate::fast::HashSet::default());
            while let Some(n) = at.pop() {
                for (to, slot) in out.get(n).into_iter().flatten() {
                    let kind = g.nodes.get(*to).map(|n| &n.kind);
                    if *slot == Some("func") {
                        calls.insert(to);
                    } else if kind == Some(&NodeKind::Expression) && seen.insert(*to) {
                        at.push(to);
                    }
                }
            }
            let name = id.rsplit('.').next().unwrap_or(id);
            for c in called.get(id).into_iter().flatten() {
                let other = |n: &FlowNodeInfo| n.label.rsplit('.').next() != Some(name);
                if g.nodes.get(*c).is_some_and(other) {
                    calls.insert(c);
                }
            }
            for c in calls {
                for slot in given(c)
                    .into_iter()
                    .filter(|s| *s != "func" && *s != "receiver")
                {
                    for p in bound_params(&info.params, slot, offset) {
                        link(c, p, EdgeKind::ArgToParam, Some(slot));
                    }
                }
                for r in &info.returns {
                    link(r, c, EdgeKind::ReturnToCall, None);
                }
            }
        }
    }
    g.links.extend(links);
    for key in items {
        g.owned_args.remove(&key);
        attr_args.remove(&key);
    }
    known
}

/// Link writes into names a nested function declares `nonlocal` to every
/// read of the name in the function that binds it and in the functions
/// nested there, when all of them are known: each read in its body is one
/// the flow builder saw, and it does not read its names by computed name
/// (`locals()`). Writes that cannot be followed stay escapes.
fn nonlocal_links(g: &mut FlowGraph, uses: &GlobalUses) {
    let mut new_links = Vec::new();
    let nested = Nested::of(uses);
    for (symbol, enclosing, writes) in &uses.nonlocal_writes {
        for (name, node) in writes {
            // The function that binds the name: the nearest one it is
            // nested in with the name local.
            let owner = enclosing
                .iter()
                .position(|e| uses.locals.get(e).is_some_and(|l| l.contains(name)));
            let readers = owner.and_then(|i| nonlocal_readers(uses, &nested, &enclosing[i], name));
            let Some(readers) = readers else {
                g.escape(node.clone(), WriteGap::Enclosing);
                g.incomplete
                    .entry(symbol.clone())
                    .or_default()
                    .insert(flow::GLOBAL_WRITE.into());
                continue;
            };
            for r in readers {
                if let Some(c) = &r.consumer
                    && c != node
                {
                    new_links.push(FlowLink {
                        from: node.clone(),
                        to: c.clone(),
                        kind: EdgeKind::DefUse,
                        slot: r.slot.clone(),
                        resolution: Resolution::Possible,
                    });
                }
            }
        }
    }
    g.links.extend(new_links);
}

/// What `GlobalUses` has of the functions some code nested in them writes
/// names of, by these functions: a large snapshot has tens of thousands.
#[derive(Default)]
struct Nested<'u> {
    /// `GlobalUses::closure_reads` of the function and of those nested in it.
    closure_reads: HashMap<&'u str, Vec<(&'u str, &'u Vec<flow::GlobalRead>)>>,
    /// Places in `GlobalUses::reads`: those of the function and of those
    /// nested in it.
    reads: HashMap<&'u str, Vec<usize>>,
}

impl<'u> Nested<'u> {
    fn of(uses: &'u GlobalUses) -> Nested<'u> {
        let mut out = Nested::default();
        if uses.nonlocal_writes.is_empty() {
            return out;
        }
        for (f, reads) in &uses.closure_reads {
            let around = std::iter::successors(Some(f.as_str()), |f| Some(f.rsplit_once('.')?.0));
            for owner in around.filter(|f| uses.nonlocal_names.contains_key(*f)) {
                let of = out.closure_reads.entry(owner).or_default();
                of.push((f.as_str(), reads));
            }
        }
        for (i, (f, _, enclosing, _)) in uses.reads.iter().enumerate() {
            let own = f.split('#').next().unwrap_or(f);
            let around = std::iter::once(own).chain(enclosing.iter().map(Id::as_str));
            for owner in around.filter(|f| uses.nonlocal_names.contains_key(*f)) {
                out.reads.entry(owner).or_default().push(i);
            }
        }
        out
    }
}

/// The reads of `name`, local to function `owner`, in it and in the
/// functions nested there; `None` when some read is not known.
fn nonlocal_readers<'u>(
    uses: &'u GlobalUses,
    nested: &Nested<'u>,
    owner: &str,
    name: &str,
) -> Option<Vec<&'u flow::GlobalRead>> {
    let offsets = uses.nonlocal_names.get(owner)?.get(name)?;
    let mut readers: Vec<&flow::GlobalRead> = Vec::new();
    for (f, reads) in nested.closure_reads.get(owner).into_iter().flatten() {
        let local = uses.locals.get(*f).is_some_and(|l| l.contains(name));
        if (*f == owner) == local {
            readers.extend(reads.iter().filter(|r| r.name == name));
        }
    }
    for i in nested.reads.get(owner).into_iter().flatten() {
        let (f, _, enclosing, reads) = &uses.reads[*i];
        let base = f.split('#').next().unwrap_or(f);
        if base == owner
            && reads
                .iter()
                .any(|r| matches!(r.name.as_str(), "locals" | "vars"))
        {
            return None;
        }
        // Nested in `owner`, with no function between binding the name.
        let Some(i) = enclosing.iter().position(|e| e == owner) else {
            continue;
        };
        if enclosing[..i]
            .iter()
            .map(Id::as_str)
            .chain(std::iter::once(f.as_str()))
            .any(|e| uses.locals.get(e).is_some_and(|l| l.contains(name)))
        {
            continue;
        }
        readers.extend(reads.iter().filter(|r| r.name == name && !r.declared));
    }
    let seen: crate::fast::HashSet<u32> = readers.iter().map(|r| r.offset).collect();
    offsets.iter().all(|o| seen.contains(o)).then_some(readers)
}

/// Where the whole code reads names that may be module-level names some
/// function writes into, and what may read them some other way.
#[derive(Default)]
struct NameSites {
    /// (module path, offset, name) of every read of one of the names.
    loads: Vec<(String, u32, String)>,
    /// (module path, offset, dotted name) of every read of one of the names
    /// as an attribute of an imported module (`config.CACHE`): a read of
    /// the name when the flow builder saw it.
    module_reads: Vec<(String, u32, String)>,
    /// Names stored or deleted as an attribute of a module, or read through
    /// a module imported in a function.
    module_attrs: crate::fast::HashSet<String>,
    /// Names deleted somewhere (`del CACHE`).
    deleted: crate::fast::HashSet<String>,
    /// Modules whose names are read by computed name (`globals()`).
    dynamic_modules: crate::fast::HashSet<String>,
    /// Imported names (dotted) read by computed name (`getattr(config, n)`).
    dynamic_prefixes: Vec<String>,
    /// `sys.modules`, `importlib.import_module`, `__import__`.
    dynamic_all: bool,
}

fn name_sites(
    modules: &BTreeMap<String, ParsedModule>,
    bindings: &ModuleBindings,
    names: &crate::fast::HashSet<String>,
    attrs: &crate::fast::HashSet<String>,
) -> NameSites {
    use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
    use ruff_python_ast::{Expr, ExprContext};
    struct Scan<'a> {
        module: &'a str,
        path: &'a str,
        bindings: &'a ModuleBindings,
        names: &'a crate::fast::HashSet<String>,
        attrs: &'a crate::fast::HashSet<String>,
        out: &'a mut NameSites,
    }
    impl Scan<'_> {
        /// The dotted name an imported name of this module stands for.
        fn imported(&self, name: &str) -> Option<String> {
            if !self
                .bindings
                .imported
                .get(self.module)
                .is_some_and(|i| i.contains(name))
            {
                return None;
            }
            let module_level = self
                .bindings
                .bindings
                .get(&(self.module.to_owned(), name.to_owned()))
                .and_then(|bs| {
                    bs.iter().find_map(|b| match b {
                        Binding::Import(t) => Some(t.clone()),
                        Binding::Def(_) => None,
                    })
                });
            // Imported inside a function: any module.
            Some(module_level.unwrap_or_default())
        }
        fn root(e: &Expr) -> Option<&str> {
            match e {
                Expr::Name(n) => Some(n.id.as_str()),
                Expr::Attribute(a) => Self::root(&a.value),
                _ => None,
            }
        }
        /// The dotted name `e` stands for, its root standing for `root`.
        fn dotted(e: &Expr, root: &str) -> Option<String> {
            match e {
                Expr::Name(_) if !root.is_empty() => Some(root.to_owned()),
                Expr::Attribute(a) => {
                    Self::dotted(&a.value, root).map(|d| format!("{d}.{}", a.attr))
                }
                _ => None,
            }
        }
    }
    impl<'b> Visitor<'b> for Scan<'_> {
        fn visit_stmt(&mut self, stmt: &'b Stmt) {
            if let Stmt::AugAssign(a) = stmt
                && let Expr::Name(n) = a.target.as_ref()
                && self.names.contains(n.id.as_str())
            {
                self.out.loads.push((
                    self.path.to_owned(),
                    n.range.start().to_u32(),
                    n.id.to_string(),
                ));
            }
            walk_stmt(self, stmt);
        }
        fn visit_expr(&mut self, expr: &'b Expr) {
            match expr {
                Expr::Name(n) if self.names.contains(n.id.as_str()) => match n.ctx {
                    ExprContext::Load => self.out.loads.push((
                        self.path.to_owned(),
                        n.range.start().to_u32(),
                        n.id.to_string(),
                    )),
                    ExprContext::Del => {
                        self.out.deleted.insert(n.id.to_string());
                    }
                    _ => {}
                },
                Expr::Attribute(a) => {
                    if a.attr.as_str() == "modules"
                        && matches!(a.value.as_ref(), Expr::Name(n) if n.id.as_str() == "sys")
                    {
                        self.out.dynamic_all = true;
                    }
                    if let Some(root) = Self::root(&a.value)
                        && let Some(t) = self.imported(root)
                    {
                        if self.attrs.contains(a.attr.as_str()) {
                            match (a.ctx, Self::dotted(&a.value, &t)) {
                                (ExprContext::Load, Some(d)) => self.out.module_reads.push((
                                    self.path.to_owned(),
                                    a.range.start().to_u32(),
                                    format!("{d}.{}", a.attr),
                                )),
                                _ => {
                                    self.out.module_attrs.insert(a.attr.to_string());
                                }
                            }
                        }
                        if a.attr.as_str() == "__dict__" {
                            self.out.dynamic_prefixes.push(t);
                        }
                    }
                }
                Expr::Call(c) => match c.func.as_ref() {
                    Expr::Name(f) => match f.id.as_str() {
                        "globals" | "eval" | "exec" if own_names(c) => {
                            self.out.dynamic_modules.insert(self.module.to_owned());
                        }
                        "vars" if c.arguments.args.is_empty() => {
                            self.out.dynamic_modules.insert(self.module.to_owned());
                        }
                        "__import__" => self.out.dynamic_all = true,
                        "getattr" | "setattr" | "delattr" | "hasattr" | "vars" => {
                            if let Some(first) = c.arguments.args.first()
                                && let Some(root) = Self::root(first)
                                && let Some(t) = self.imported(root)
                            {
                                self.out.dynamic_prefixes.push(t);
                            }
                        }
                        _ => {}
                    },
                    Expr::Attribute(a) if a.attr.as_str() == "import_module" => {
                        self.out.dynamic_all = true;
                    }
                    _ => {}
                },
                _ => {}
            }
            walk_expr(self, expr);
        }
    }
    let mut out = NameSites::default();
    for (name, m) in modules {
        let mut scan = Scan {
            module: name,
            path: &m.path,
            bindings,
            names,
            attrs,
            out: &mut out,
        };
        for s in &m.ast.body {
            scan.visit_stmt(s);
        }
    }
    out
}

/// Names bound to what another module-level name holds, by a plain
/// assignment of the name.
#[derive(Default)]
struct NameAliases {
    /// `ALIAS = CACHE` at the top level of a module, `ALIAS` bound nowhere
    /// else at module level: `module.ALIAS` -> what `CACHE` refers to,
    /// with the (module path, offset) of the read of `CACHE`.
    module: HashMap<String, (String, (String, u32))>,
    /// `table = CACHE` in the body of a top-level class that binds no
    /// `CACHE` itself: (attribute, what `CACHE` refers to, (module path,
    /// offset) of the read).
    class: Vec<(String, String, (String, u32))>,
}

fn name_aliases(
    modules: &BTreeMap<String, ParsedModule>,
    bindings: &ModuleBindings,
) -> NameAliases {
    use ruff_python_ast::Expr;
    // `X = Y` with names: (X, Y, offset of Y).
    fn plain(s: &Stmt) -> Option<(&str, &str, u32)> {
        let (target, value) = match s {
            Stmt::Assign(a) if a.targets.len() == 1 => (&a.targets[0], a.value.as_ref()),
            Stmt::AnnAssign(a) => (a.target.as_ref(), a.value.as_deref()?),
            _ => return None,
        };
        match (target, value) {
            (Expr::Name(t), Expr::Name(v)) => {
                Some((t.id.as_str(), v.id.as_str(), v.range.start().to_u32()))
            }
            _ => None,
        }
    }
    let mut out = NameAliases::default();
    for (module, m) in modules {
        for s in &m.ast.body {
            if let Some((x, y, offset)) = plain(s)
                && bindings
                    .bindings
                    .get(&(module.clone(), x.to_owned()))
                    .is_some_and(|bs| bs.len() == 1)
                && let NameTarget::Symbol(t) = bindings.resolve(module, y, modules, 0)
            {
                out.module
                    .insert(format!("{module}.{x}"), (t, (m.path.to_string(), offset)));
            }
            if let Stmt::ClassDef(c) = s {
                let bound: crate::fast::HashSet<&str> = c
                    .body
                    .iter()
                    .flat_map(|s| match s {
                        Stmt::Assign(a) => a.targets.iter().collect::<Vec<_>>(),
                        Stmt::AnnAssign(a) => vec![a.target.as_ref()],
                        Stmt::AugAssign(a) => vec![a.target.as_ref()],
                        _ => Vec::new(),
                    })
                    .filter_map(|t| match t {
                        Expr::Name(n) => Some(n.id.as_str()),
                        _ => None,
                    })
                    .chain(c.body.iter().filter_map(|s| match s {
                        Stmt::FunctionDef(f) => Some(f.name.id.as_str()),
                        Stmt::ClassDef(c) => Some(c.name.id.as_str()),
                        _ => None,
                    }))
                    .collect();
                for s in &c.body {
                    if let Some((x, y, offset)) = plain(s)
                        && !bound.contains(y)
                        && let NameTarget::Symbol(t) = bindings.resolve(module, y, modules, 0)
                    {
                        out.class
                            .push((x.to_owned(), t, (m.path.to_string(), offset)));
                    }
                }
            }
        }
    }
    out
}

/// Link writes into module-level names (`CACHE[k] = v`, `global X; X =
/// v`) to every read of the name in the whole code, when all of them are
/// known: reads in functions the flow builder saw, through the module
/// (`config.CACHE`), or through other names of the object (`ALIAS =
/// CACHE` at module level, or a class attribute bound to it whose reads by
/// name are all in functions), and none by computed name (`globals()`) or
/// elsewhere at module level or in a class body; and, for writes into the
/// object a name holds, a dict, list or set made at module level (or by
/// every rebinding). Writes that cannot be followed stay escapes.
fn global_links(
    g: &mut FlowGraph,
    uses: GlobalUses,
    selves: &[MethodSelf],
    modules: &BTreeMap<String, ParsedModule>,
    _enums: &enums::EnumIndex,
    prefix: &str,
) {
    use crate::fast::HashSet;
    use std::collections::BTreeSet;
    if uses.writes.is_empty() {
        return;
    }
    let bindings = ModuleBindings::of(modules);
    let found = name_aliases(modules, &bindings);
    // The module-level name each write is into.
    let raw: Vec<Vec<Option<String>>> = uses
        .writes
        .iter()
        .map(|(_, module, enclosing, writes)| {
            writes
                .iter()
                .map(|w| {
                    // A name of a function this one is nested in.
                    let closure = !w.rebind
                        && enclosing.iter().any(|e| {
                            uses.locals
                                .get(e)
                                .is_some_and(|l| l.contains(w.name.as_str()))
                        });
                    match bindings.resolve(module, &w.name, modules, 0) {
                        NameTarget::Symbol(s) if !closure => Some(s),
                        _ => None,
                    }
                })
                .collect()
        })
        .collect();
    // Other names of a name's object: module-level names bound to it
    // once (`ALIAS = CACHE`) and never rebound by a function.
    let mut direct: HashMap<&str, &str> = found
        .module
        .iter()
        .map(|(a, (t, _))| (a.as_str(), t.as_str()))
        .collect();
    for ((_, _, _, writes), ts) in uses.writes.iter().zip(&raw) {
        for (w, t) in writes.iter().zip(ts) {
            if let (true, Some(t)) = (w.rebind, t) {
                direct.remove(t.as_str());
            }
        }
    }
    let aliases: HashMap<&str, &str> = direct
        .keys()
        .map(|a| {
            let mut t = *a;
            for _ in 0..8 {
                match direct.get(t) {
                    Some(n) if n != a => t = *n,
                    _ => break,
                }
            }
            (*a, t)
        })
        .filter(|(a, t)| a != t)
        .collect();
    let canonical =
        |s: String| -> String { aliases.get(s.as_str()).map_or(s, |t| (*t).to_owned()) };
    let resolved: Vec<Vec<Option<String>>> = raw
        .into_iter()
        .map(|ts| ts.into_iter().map(|t| t.map(canonical)).collect())
        .collect();
    let targets: BTreeSet<&str> = resolved
        .iter()
        .flatten()
        .flatten()
        .map(String::as_str)
        .collect();
    // Names that may stand for each target: its own and the names
    // importing it.
    let mut names: HashMap<String, BTreeSet<&str>> = HashMap::default();
    let mut attrs: HashSet<String> = HashSet::default();
    for t in &targets {
        let own = t.rsplit_once('.').map_or(*t, |(_, n)| n);
        names.entry(own.to_owned()).or_default().insert(t);
        attrs.insert(own.to_owned());
    }
    // Module-level names that are other names of a target's object.
    let mut alias_loads: HashSet<(&str, u32)> = HashSet::default();
    for (a, t) in &aliases {
        if let Some(t) = targets.get(t) {
            let own = a.rsplit_once('.').map_or(*a, |(_, n)| n);
            names.entry(own.to_owned()).or_default().insert(t);
            attrs.insert(own.to_owned());
            if let Some((_, (path, offset))) = found.module.get(*a) {
                alias_loads.insert((path.as_str(), *offset));
            }
        }
    }
    for ((module, local), bs) in &bindings.bindings {
        let _ = module;
        for b in bs {
            if let Binding::Import(target) = b
                && let NameTarget::Symbol(s) = bindings.follow(target, modules, 0)
                && let Some(t) = targets.get(canonical(s).as_str())
            {
                names.entry(local.clone()).or_default().insert(t);
            }
        }
    }
    let watched: HashSet<String> = names.keys().cloned().collect();
    let sites = name_sites(modules, &bindings, &watched, &attrs);
    // Targets something may read without the flow knowing.
    let mut unknown: HashSet<&str> = HashSet::default();
    // Reads of each target: (consumer, slot).
    type Reader<'r> = (&'r Option<Id>, &'r Option<Id>);
    let mut reads_of: HashMap<&str, Vec<Reader>> = HashMap::default();
    // Class attributes bound to a target's object (`table = CACHE` in a
    // class body): their reads by name are reads of the target, when all
    // are in functions and few.
    let class_aliases: Vec<(&str, &str, (&str, u32))> = found
        .class
        .iter()
        .filter_map(|(attr, s, (path, offset))| {
            let t = targets.get(canonical(s.clone()).as_str())?;
            Some((attr.as_str(), *t, (path.as_str(), *offset)))
        })
        .collect();
    if !class_aliases.is_empty() {
        let attr_sites = attribute_sites(modules);
        for (attr, t, at) in &class_aliases {
            let reads: Vec<(&str, &flow::AttrRead)> = selves
                .iter()
                .flat_map(|m| m.reads.iter().map(move |r| (m.path.as_str(), r)))
                .filter(|(_, r)| r.attr == *attr)
                .collect();
            let known: HashSet<(&str, u32)> = reads.iter().map(|(p, r)| (*p, r.offset)).collect();
            let all_known = !attr_sites.dynamic_all
                && !attr_sites.dynamic_named
                && attr_sites
                    .loads
                    .get(attr)
                    .is_none_or(|l| l.iter().all(|l| known.contains(l)));
            if all_known && reads.len() <= MAX_OTHER_READS_BY_NAME {
                alias_loads.insert(*at);
                let entry = reads_of.entry(t).or_default();
                entry.extend(reads.iter().map(|(_, r)| (&r.consumer, &r.slot)));
            }
        }
    }
    for (path, offset, name) in &sites.loads {
        if !uses
            .seen
            .get(path.as_str())
            .is_some_and(|s| s.contains(offset))
            && !alias_loads.contains(&(path.as_str(), *offset))
        {
            unknown.extend(names.get(name.as_str()).into_iter().flatten().copied());
        }
    }
    // Reads through the module (`config.CACHE`): the attribute reads the
    // flow builder saw.
    if !sites.module_reads.is_empty() {
        let wanted: HashSet<(&str, u32)> = sites
            .module_reads
            .iter()
            .map(|(p, o, _)| (p.as_str(), *o))
            .collect();
        let mut seen_attrs: HashMap<(&str, u32, &str), &flow::AttrRead> = HashMap::default();
        for m in selves {
            for r in &m.reads {
                if !r.via_self && wanted.contains(&(m.path.as_str(), r.offset)) {
                    seen_attrs.insert((m.path.as_str(), r.offset, r.attr.as_str()), r);
                }
            }
        }
        for (path, offset, dotted) in &sites.module_reads {
            let own = dotted.rsplit_once('.').map_or(dotted.as_str(), |(_, n)| n);
            match bindings.follow(dotted, modules, 0) {
                NameTarget::Symbol(s) => {
                    if let Some(t) = targets.get(canonical(s).as_str()) {
                        match seen_attrs.get(&(path.as_str(), *offset, own)) {
                            Some(r) => reads_of.entry(t).or_default().push((&r.consumer, &r.slot)),
                            None => {
                                unknown.insert(t);
                            }
                        }
                    }
                }
                NameTarget::Other => {}
                NameTarget::Unknown => {
                    unknown.extend(names.get(own).into_iter().flatten().copied());
                }
            }
        }
    }
    for n in sites.deleted.iter().chain(&sites.module_attrs) {
        unknown.extend(names.get(n.as_str()).into_iter().flatten().copied());
    }
    for t in &targets {
        let module = t.rsplit_once('.').map_or("", |(m, _)| m);
        if sites.dynamic_all
            || sites.dynamic_modules.contains(module)
            || sites
                .dynamic_prefixes
                .iter()
                .any(|p| p.is_empty() || t.starts_with(&format!("{p}.")))
        {
            unknown.insert(t);
        }
    }
    for (module, target) in &bindings.inner_imports {
        let _ = module;
        if let NameTarget::Symbol(s) = bindings.follow(target, modules, 0)
            && let Some(t) = targets.get(s.as_str())
        {
            unknown.insert(t);
        }
    }
    for (_, module, enclosing, reads) in &uses.reads {
        for r in reads {
            let Some(ts) = names.get(r.name.as_str()) else {
                continue;
            };
            // A name of a function this one is nested in.
            if !r.declared
                && enclosing.iter().any(|e| {
                    uses.locals
                        .get(e)
                        .is_some_and(|l| l.contains(r.name.as_str()))
                })
            {
                continue;
            }
            match bindings.resolve(module, &r.name, modules, 0) {
                NameTarget::Symbol(s) => {
                    if let Some(t) = targets.get(canonical(s).as_str()) {
                        reads_of.entry(t).or_default().push((&r.consumer, &r.slot));
                    }
                }
                NameTarget::Other => {}
                NameTarget::Unknown => unknown.extend(ts.iter().copied()),
            }
        }
    }
    // Targets whose object no other code holds: made at module level (or
    // by every rebinding) as a new dict, list or set.
    let mut rebinds: HashMap<&str, bool> = HashMap::default();
    for ((_, _, _, writes), targets) in uses.writes.iter().zip(&resolved) {
        for (w, t) in writes.iter().zip(targets) {
            if let (true, Some(t)) = (w.rebind, t) {
                *rebinds.entry(t.as_str()).or_insert(true) &= w.fresh;
            }
        }
    }
    let own = |t: &str| -> bool {
        let Some((module, name)) = t.rsplit_once('.') else {
            return false;
        };
        let defs = bindings.bindings.get(&(module.to_owned(), name.to_owned()));
        modules.contains_key(module)
            && rebinds.get(t).is_none_or(|f| *f)
            && (defs.is_some() || rebinds.contains_key(t))
            && defs.is_none_or(|bs| {
                let own = |b: &Binding| matches!(b, Binding::Def(Made::Fresh | Made::Literal));
                bs.iter().all(own)
            })
    };
    // Writes into an object in a name's object (`CACHE[k][j] = v`) need
    // every object on the way to be one no other code holds, through any
    // name of the target or the module's attribute (`config.CACHE`).
    let sharing = uses
        .writes
        .iter()
        .flat_map(|(_, _, _, ws)| ws)
        .any(|w| w.depth > 0)
        .then(|| sharing::Sharing::of_modules(product_statements(modules)));
    let nested_ok = |t: &str, depth: usize| -> bool {
        let Some(sharing) = &sharing else {
            return false;
        };
        let own = t.rsplit_once('.').map_or(t, |(_, n)| n);
        sharing.attr_ok(own, depth)
            && names
                .iter()
                .filter(|(_, ts)| ts.contains(t))
                .all(|(local, _)| sharing.names.get(local.as_str()).is_none_or(|d| *d > depth))
    };
    let mut hubs: HashMap<&str, Id> = HashMap::default();
    let mut new_links = Vec::new();
    for ((symbol, _, _, writes), targets) in uses.writes.iter().zip(&resolved) {
        for (w, t) in writes.iter().zip(targets) {
            let followed = t.as_deref().filter(|t| {
                !unknown.contains(t)
                    && (w.rebind || own(t))
                    && (w.depth == 0 || nested_ok(t, w.depth))
            });
            let Some(t) = followed else {
                if w.assigned {
                    g.escape(w.node.clone(), WriteGap::ModuleName);
                    g.incomplete.entry(symbol.clone()).or_default().insert(
                        if w.rebind {
                            flow::GLOBAL_WRITE
                        } else {
                            flow::ATTRIBUTE_WRITE
                        }
                        .into(),
                    );
                } else {
                    g.added_escapes.insert(w.node.clone());
                }
                continue;
            };
            let reads = reads_of.get(t).map_or(&[][..], Vec::as_slice);
            if reads.len() > MAX_DIRECT_READS {
                let hub = hubs.entry(t).or_insert_with(|| {
                    let id = format!("{prefix}:hub:global-reads:{t}");
                    for (consumer, slot) in reads {
                        if let Some(c) = consumer {
                            new_links.push(FlowLink {
                                from: id.as_str().into(),
                                to: c.clone(),
                                kind: EdgeKind::DefUse,
                                slot: (*slot).clone(),
                                resolution: Resolution::Possible,
                            });
                        }
                    }
                    g.hubs.insert(id.as_str().into());
                    id.into()
                });
                new_links.push(FlowLink {
                    from: w.node.clone(),
                    to: hub.clone(),
                    kind: EdgeKind::DefUse,
                    slot: None,
                    resolution: Resolution::Possible,
                });
            } else {
                for (consumer, slot) in reads {
                    if let Some(c) = consumer
                        && *c != w.node
                    {
                        new_links.push(FlowLink {
                            from: w.node.clone(),
                            to: c.clone(),
                            kind: EdgeKind::DefUse,
                            slot: (*slot).clone(),
                            resolution: Resolution::Possible,
                        });
                    }
                }
            }
        }
    }
    g.links.extend(new_links);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "cli")]
    #[test]
    fn the_checkout_directory_is_removed_with_either_separator() {
        let windows = r"C:\Users\ci\AppData\Local\Temp\ripplediff-Ab12";
        for (text, expected) in [
            (
                r"cannot read C:\Users\ci\AppData\Local\Temp\ripplediff-Ab12\pkg\m.py",
                r"cannot read pkg\m.py",
            ),
            (
                "C:/Users/ci/AppData/Local/Temp/ripplediff-Ab12/pkg/m.py: skipped",
                "pkg/m.py: skipped",
            ),
            (
                r"C:\Users\ci\AppData\Local\Temp\ripplediff-Ab12/pkg/m.py",
                "pkg/m.py",
            ),
            // Another directory that starts the same way.
            (
                r"C:\Users\ci\AppData\Local\Temp\ripplediff-Ab12x\m.py",
                r"C:\Users\ci\AppData\Local\Temp\ripplediff-Ab12x\m.py",
            ),
        ] {
            assert_eq!(without_dir(text, windows), expected);
        }
        assert_eq!(
            without_dir(
                "/tmp/ripplediff-Ab12/a.py imports /tmp/ripplediff-Ab12/b/é.py",
                "/tmp/ripplediff-Ab12/"
            ),
            "a.py imports b/é.py"
        );
        assert_eq!(without_dir("é: /tmp/d", "/tmp/d"), "é: /tmp/d");
        assert_eq!(without_dir("a/b", ""), "a/b");
    }

    #[test]
    fn module_names() {
        assert_eq!(module_name("shop/api.py"), "shop.api");
        assert_eq!(module_name("shop/__init__.py"), "shop");
        assert_eq!(module_name("main.py"), "main");
    }

    #[test]
    fn site_strings() {
        assert_eq!(
            parse_site("shop.api:6:11#6:40"),
            Some(("shop.api".into(), (6, 11), (6, 40)))
        );
        assert_eq!(
            parse_site("pkg.m:3:4#3:9#2"),
            Some(("pkg.m".into(), (3, 4), (3, 9)))
        );
    }
}
