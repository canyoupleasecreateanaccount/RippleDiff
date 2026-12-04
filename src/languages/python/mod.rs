//! Python adapter: Ruff index + PyCG call graph -> canonical snapshot graph.
//!
//! - Callables (modules, classes, functions, methods, nested functions) are
//!   indexed from the Ruff AST. Repeated definitions of one name in one scope
//!   become separate symbols `name`, `name#2`, ... (ADR 0003 rule 1).
//! - PyCG (ADR 0001) supplies call sites and targets. Each site is mapped to
//!   its Ruff node and given a line-free ID; the caller is the innermost
//!   indexed scope whose *body* contains the site, so decorators and default
//!   values belong to the enclosing scope, as in Python.

pub mod builtin_attrs;
pub mod bundle;
pub mod bytes;
pub mod dates;
pub mod decimal;
pub mod enums;
pub mod eval;
pub mod flow;
pub mod mutation;
pub mod paths;
pub mod regex;
pub mod stdlib_names;
pub mod unicode;
pub mod value;
pub mod watch;

use std::collections::{BTreeMap, HashMap};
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
use ruff_python_ast::{AnyNodeRef, ModModule, Stmt};
use ruff_source_file::{LineIndex, OneIndexed};
use ruff_text_size::{Ranged, TextRange, TextSize};

use crate::analysis::value::{FlowGraph, FlowLink, FlowNodeInfo};
use crate::model::{
    Callsite, Counts, Diagnostic, Edge, EdgeKind, Node, NodeKind, Resolution, Severity,
    SnapshotGraph, Span, UnresolvedCall,
};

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
    pub id: String,
    pub kind: NodeKind,
    pub span: Option<Span>,
    /// Statements whose syntax defines this symbol's code: the whole `def`
    /// for functions; the class header and its non-def body statements for
    /// classes; the module's non-def top-level statements for modules.
    pub fingerprint: Vec<Stmt>,
    /// Source text of the same statements, to tell formatting-only edits.
    pub text: String,
}

pub struct PythonSnapshot {
    /// Id prefix of this snapshot: `b` or `h` (ADR 0003).
    pub prefix: &'static str,
    pub graph: SnapshotGraph,
    pub flow: FlowGraph,
    pub(crate) modules: BTreeMap<String, ParsedModule>,
    pub(crate) scopes: Vec<Scope>,
    pub(crate) enums: enums::EnumIndex,
    /// Callsite id -> symbols of its CALLS targets (functions, classes or
    /// external names such as `<builtin>.min`).
    pub call_targets: HashMap<String, Vec<String>>,
    pub callables: BTreeMap<String, Callable>,
    pub diagnostics: Vec<Diagnostic>,
    pub counts: Counts,
}

/// A parsed module of a snapshot (fields are crate-internal).
pub struct ParsedModule {
    pub(crate) path: String,
    pub(crate) text: String,
    pub(crate) index: LineIndex,
    pub(crate) ast: ModModule,
}

impl ParsedModule {
    pub(crate) fn source_at(&self, span: &Span) -> Option<&str> {
        if span.path != self.path {
            return None;
        }
        let start = self.offset(span.start_line, span.start_column.checked_sub(1)?)?;
        let end = self.offset(span.end_line, span.end_column.checked_sub(1)?)?;
        self.text.get(usize::from(start)..usize::from(end))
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
            Stmt::FunctionDef(f) => {
                let base = format!("{scope}.{}", f.name.id);
                let symbol = unique(&base, seen);
                let text = module.text[stmt.range()].to_owned();
                callables.insert(
                    symbol.clone(),
                    Callable {
                        id: format!("{}:fn:{symbol}", side.prefix()),
                        kind: NodeKind::Function,
                        span: Some(module.span(stmt.range())),
                        fingerprint: vec![stmt.clone()],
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
                let base = format!("{scope}.{}", c.name.id);
                let symbol = unique(&base, seen);
                let mut header = c.clone();
                header.body = c
                    .body
                    .iter()
                    .filter_map(strip_defs)
                    .collect::<Vec<_>>()
                    .into();
                let text = own_text(module, &c.body, Some(c.range), stmt.range());
                callables.insert(
                    symbol.clone(),
                    Callable {
                        id: format!("{}:cls:{symbol}", side.prefix()),
                        kind: NodeKind::Class,
                        span: Some(module.span(stmt.range())),
                        fingerprint: vec![Stmt::ClassDef(header)],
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
                let blocks: Vec<&[Stmt]> = match taken_branch(s, &module.ast.body) {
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
    fn walk<'a>(stmts: &'a [Stmt], module: &'a [Stmt], out: &mut Vec<&'a Stmt>) {
        for stmt in stmts {
            match stmt {
                Stmt::If(s) => match taken_branch(s, module) {
                    Some(Some(b)) => walk(b, module, out),
                    Some(None) => {}
                    None => out.push(stmt),
                },
                // `try: basestring` / `except NameError: basestring = str`:
                // the name is not a Python 3 builtin, so the handler runs.
                Stmt::Try(t) if py2_name_guard(t) => {
                    let ruff_python_ast::ExceptHandler::ExceptHandler(h) = &t.handlers[0];
                    walk(&h.body, module, out);
                    walk(&t.finalbody, module, out);
                }
                Stmt::Try(t) if import_guard_succeeds(t) => {
                    walk(&t.body, module, out);
                    walk(&t.orelse, module, out);
                    walk(&t.finalbody, module, out);
                }
                _ => out.push(stmt),
            }
        }
    }
    let mut out = Vec::new();
    walk(body, body, &mut out);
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
    use ruff_python_ast::{ExceptHandler, Expr};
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
    let ExceptHandler::ExceptHandler(h) = &t.handlers[0];
    let catches = match h.type_.as_deref() {
        None => true,
        Some(Expr::Name(n)) => matches!(n.id.as_str(), "NameError" | "Exception" | "BaseException"),
        Some(Expr::Tuple(tu)) => tu
            .elts
            .iter()
            .any(|e| matches!(e, Expr::Name(n) if n.id.as_str() == "NameError")),
        _ => false,
    };
    fails && catches
}

/// `try:` with only imports and simple assignments, handled by `except
/// ImportError` (or `ModuleNotFoundError`), whose imports cannot fail.
fn import_guard_succeeds(t: &ruff_python_ast::StmtTry) -> bool {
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
    let mut any_import = false;
    for st in &t.body {
        match st {
            Stmt::Import(i) => {
                any_import = true;
                if !i.names.iter().all(|a| stdlib(a.name.id.as_str())) {
                    return false;
                }
            }
            Stmt::ImportFrom(f) => {
                any_import = true;
                let ok = f.level > 0 || f.module.as_ref().is_some_and(|m| stdlib(m.id.as_str()));
                if !ok || f.names.iter().any(|a| a.name.id.as_str() == "*") {
                    return false;
                }
            }
            Stmt::Assign(_) | Stmt::AnnAssign(_) | Stmt::Pass(_) => {}
            _ => return false,
        }
    }
    handles_import && any_import
}

/// The block of `s` that Python 3 runs when every test up to it is a
/// version check: `Some(Some(block))`, `Some(None)` when no branch runs,
/// `None` when a test is not decidable.
fn taken_branch<'a>(s: &'a ruff_python_ast::StmtIf, module: &[Stmt]) -> Option<Option<&'a [Stmt]>> {
    if version_truth(&s.test, module, 0)? {
        return Some(Some(&s.body));
    }
    for c in &s.elif_else_clauses {
        match &c.test {
            None => return Some(Some(&c.body)),
            Some(t) if version_truth(t, module, 0)? => return Some(Some(&c.body)),
            Some(_) => {}
        }
    }
    Some(None)
}

/// Whether `e` is true on Python 3.8 or later, for the version checks
/// compatibility code uses; `None` for anything else.
pub(crate) fn version_truth(e: &ruff_python_ast::Expr, module: &[Stmt], depth: u8) -> Option<bool> {
    use ruff_python_ast::{CmpOp, Expr, Number, UnaryOp};
    if depth > 4 {
        return None;
    }
    // `sys.version_info` (or `version_info` imported from sys) and its parts.
    fn is_version_info(e: &Expr) -> bool {
        match e {
            Expr::Attribute(a) => {
                a.attr.as_str() == "version_info"
                    && matches!(&*a.value, Expr::Name(n) if n.id.as_str() == "sys")
            }
            _ => false,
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
    // The left side as a version: major only, or a (major, minor) tuple.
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
    match e {
        Expr::UnaryOp(u) if u.op == UnaryOp::Not => {
            version_truth(&u.operand, module, depth + 1).map(|b| !b)
        }
        // Every operand decided (the value is then one of these bools).
        Expr::BoolOp(b) => {
            let values: Option<Vec<bool>> = b
                .values
                .iter()
                .map(|v| version_truth(v, module, depth + 1))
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
        Expr::Name(n) => {
            // A module constant bound once to a version check.
            let mut found = None;
            for st in module {
                if let Stmt::Assign(a) = st
                    && let [Expr::Name(t)] = a.targets.as_slice()
                    && t.id == n.id
                {
                    if found.is_some() {
                        return None;
                    }
                    found = Some(&*a.value);
                }
            }
            version_truth(found?, module, depth + 1)
        }
        Expr::Compare(c) if c.ops.len() == 1 => {
            let side = match &c.operands[0] {
                l if is_version_info(l) => Side::Tuple,
                // `sys.version_info[:2]`
                Expr::Subscript(s)
                    if is_version_info(&s.value) && matches!(&*s.slice, Expr::Slice(_)) =>
                {
                    Side::Tuple
                }
                Expr::Subscript(s)
                    if is_version_info(&s.value) && small_int(&s.slice) == Some(0) =>
                {
                    Side::Major
                }
                Expr::Attribute(a) if a.attr.as_str() == "major" && is_version_info(&a.value) => {
                    Side::Major
                }
                _ => return None,
            };
            let right = &c.operands[1];
            let ord = match side {
                Side::Major => 3i64.cmp(&small_int(right)?),
                Side::Tuple => {
                    let Expr::Tuple(t) = right else { return None };
                    let parts: Option<Vec<i64>> = t.elts.iter().map(small_int).collect();
                    match parts?.as_slice() {
                        // (3, x, ...) is greater than (3,).
                        [3] => std::cmp::Ordering::Greater,
                        [major] => 3.cmp(major),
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
            Some(match (c.ops[0], ord) {
                (CmpOp::Eq, o) => o == Equal,
                (CmpOp::NotEq, o) => o != Equal,
                (CmpOp::Lt, o) => o == Less,
                (CmpOp::LtE, o) => o != Greater,
                (CmpOp::Gt, o) => o == Greater,
                (CmpOp::GtE, o) => o != Less,
                _ => return None,
            })
        }
        _ => None,
    }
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

/// Analyze one exported snapshot. `files` are repository-relative `.py`
/// paths; only those under `source_root` are analyzed.
#[cfg(feature = "cli")]
pub fn analyze(
    dir: &Path,
    files: &[String],
    source_root: &str,
    side: Side,
) -> Result<PythonSnapshot> {
    let root_prefix = match source_root.trim_matches('/') {
        "" | "." => String::new(),
        r => format!("{r}/"),
    };
    let mut diagnostics = Vec::new();
    let mut counts = Counts::default();
    let mut modules: BTreeMap<String, ParsedModule> = BTreeMap::new();
    let mut entry_points = Vec::new();
    for rel in files {
        let Some(inside) = rel.strip_prefix(&root_prefix) else {
            continue;
        };
        counts.python_files += 1;
        let name = module_name(inside);
        let text = match std::fs::read(dir.join(rel)).map(String::from_utf8) {
            Ok(Ok(t)) => t,
            _ => {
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
        match ruff_python_parser::parse_module(&text) {
            Ok(parsed) => {
                entry_points.push(OsString::from(inside));
                let index = LineIndex::from_source_text(&text);
                modules.insert(
                    name,
                    ParsedModule {
                        path: rel.clone(),
                        text,
                        index,
                        ast: parsed.into_syntax(),
                    },
                );
            }
            Err(e) => {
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

    // Index callables and scopes.
    let mut callables = BTreeMap::new();
    let mut scopes = Vec::new();
    for (name, module) in &modules {
        if name.is_empty() {
            continue;
        }
        let fingerprint: Vec<Stmt> = module.ast.body.iter().filter_map(strip_defs).collect();
        callables.insert(
            name.clone(),
            Callable {
                id: format!("{}:mod:{name}", side.prefix()),
                kind: NodeKind::Module,
                span: None,
                text: own_text(module, &module.ast.body, None, module.ast.range),
                fingerprint,
            },
        );
        let mut seen = HashMap::new();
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
                side, Some(module.path.clone())));
        }
    }
    let mut groups: HashMap<String, Vec<String>> = HashMap::new();
    for symbol in callables.keys() {
        let base = symbol.split_once('#').map_or(symbol.as_str(), |(b, _)| b);
        groups
            .entry(base.to_owned())
            .or_default()
            .push(symbol.clone());
    }

    // Run PyCG on the parsed files.
    let cwd = dir.join(source_root);
    let mut graph = SnapshotGraph::default();
    if !entry_points.is_empty() {
        let request = Request {
            entry_points,
            package: Some(OsString::from(".")),
            cap: Cap::Objects(pycg_analysis::CAP_DEFAULT_OBJECTS.into()),
            order: Order::Canonical,
        };
        let mut warnings = Vec::new();
        // An internal assertion of PyCG on unusual code is an analysis error,
        // not a crash of the whole run.
        let analysed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            analyse(&request, &cwd, &mut |w| {
                warnings.push(w.to_string_lossy().into_owned())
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
        })?
        .map_err(|e| anyhow!("call graph analysis failed ({}): {e}", side.name()))?;
        // Paths relative to the snapshot, not its temporary checkout.
        let prefix = format!("{}/", dir.display());
        for w in warnings {
            let w = w.replace(&prefix, "");
            diagnostics.push(diag(
                "RD301",
                Severity::Warning,
                format!("PyCG: {w}"),
                side,
                None,
            ));
        }
        let results = analysed.results;
        let mut nodes: BTreeMap<String, Node> = BTreeMap::new();
        for (symbol, c) in &callables {
            nodes.insert(
                c.id.clone(),
                Node {
                    id: c.id.clone(),
                    kind: c.kind,
                    language: "python",
                    symbol: symbol.clone(),
                    source: c.span.clone(),
                    function: None,
                    label: None,
                    expression: None,
                },
            );
        }
        let mut edges: BTreeMap<String, Edge> = BTreeMap::new();
        // Callsite id -> the PyCG site that owns it.
        let mut callsite_ids: HashMap<String, String> = HashMap::new();
        let mut unresolved = Vec::new();

        // Resolve a PyCG site to (caller id, callsite).
        let locate = |site: &str, construct: &Construct| -> Option<(String, Callsite)> {
            let (module_name, start, end) = parse_site(site)?;
            let module = modules.get(&module_name)?;
            let range = TextRange::new(
                module.offset(start.0, start.1)?,
                module.offset(end.0, end.1)?,
            );
            let scope = scopes
                .iter()
                .filter(|s| s.module == module_name && s.body.contains_range(range))
                .min_by_key(|s| s.body.len());
            let (caller_symbol, root) = match scope {
                Some(s) => (s.symbol.clone(), scope_root(&module.ast, s)?),
                None => (module_name.clone(), AnyNodeRef::from(&module.ast)),
            };
            let is_call = matches!(construct, Construct::Call);
            let path = paths::find_path(root, range, &|n| {
                !is_call || matches!(n, AnyNodeRef::ExprCall(_))
            })
            .unwrap_or_else(|| "?".into());
            let kind = construct_name(construct);
            let mut id = format!("{}:call:{caller_symbol}@{path}", side.prefix());
            if let Some(role) = kind.strip_prefix("implicit:") {
                id.push_str(&format!("#implicit:{role}"));
            }
            let caller_id = callables.get(&caller_symbol).map(|c| c.id.clone())?;
            Some((
                caller_id,
                Callsite {
                    id,
                    source: Some(module.span(range)),
                    construct: kind,
                },
            ))
        };

        for edge in &results.site_edges {
            let Some((caller_id, mut callsite)) = locate(&edge.site, &edge.construct) else {
                diagnostics.push(diag(
                    "RD302",
                    Severity::Warning,
                    format!("call site {} could not be mapped to source", edge.site),
                    side,
                    None,
                ));
                continue;
            };
            callsite.id = claim(&mut callsite_ids, callsite.id, &edge.site);
            let mut targets: Vec<String> = Vec::new();
            for callee in &edge.callees {
                match groups.get(callee) {
                    Some(defs) => targets.extend(defs.iter().map(|s| callables[s].id.clone())),
                    None => {
                        let id = format!("{}:ext:{callee}", side.prefix());
                        nodes.entry(id.clone()).or_insert_with(|| Node {
                            id: id.clone(),
                            kind: NodeKind::External,
                            language: "python",
                            symbol: callee.clone(),
                            source: None,
                            function: None,
                            label: None,
                            expression: None,
                        });
                        targets.push(id);
                    }
                }
            }
            let resolution = if targets.len() == 1 {
                Resolution::Resolved
            } else {
                Resolution::Possible
            };
            for to in targets {
                let id = format!("{}->{to}", callsite.id);
                edges.insert(
                    id.clone(),
                    Edge {
                        id,
                        kind: EdgeKind::Calls,
                        from: caller_id.clone(),
                        to,
                        resolution,
                        callsite: Some(callsite.clone()),
                        slot: None,
                    },
                );
            }
        }
        for u in &results.unresolved {
            match locate(&u.site, &Construct::Call) {
                Some((caller, mut callsite)) => {
                    callsite.id = claim(&mut callsite_ids, callsite.id, &u.site);
                    unresolved.push(UnresolvedCall {
                        caller,
                        callsite,
                        cause: u.cause.clone(),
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
        unresolved.sort_by(|a, b| a.callsite.id.cmp(&b.callsite.id));
        counts.call_edges = edges.len() as u64;
        counts.unresolved_calls = unresolved.len() as u64;
        graph.nodes = nodes.into_values().collect();
        graph.edges = edges.into_values().collect();
        graph.unresolved_calls = unresolved;
    }
    counts.callables = callables
        .values()
        .filter(|c| c.kind != NodeKind::Module)
        .count() as u64;
    let flow = build_flow(&modules, &scopes, &callables, &graph, side);
    let symbol_of: HashMap<&str, &str> = graph
        .nodes
        .iter()
        .map(|n| (n.id.as_str(), n.symbol.as_str()))
        .collect();
    let mut call_targets: HashMap<String, Vec<String>> = HashMap::new();
    for e in graph.edges.iter().filter(|e| e.kind == EdgeKind::Calls) {
        if let (Some(cs), Some(to)) = (&e.callsite, symbol_of.get(e.to.as_str())) {
            call_targets
                .entry(cs.id.clone())
                .or_default()
                .push((*to).to_owned());
        }
    }
    drop(symbol_of);
    counts.flow_functions = flow.functions.len() as u64;
    counts.flow_incomplete_functions = flow.incomplete.len() as u64;
    let enums = enums::EnumIndex::build(&modules);
    Ok(PythonSnapshot {
        prefix: side.prefix(),
        graph,
        flow,
        enums,
        modules,
        scopes,
        call_targets,
        callables,
        diagnostics,
        counts,
    })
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
        PythonSnapshot::function(self, symbol)
    }
    fn is_method(&self, symbol: &str) -> bool {
        PythonSnapshot::is_method(self, symbol)
    }
    fn call_targets(&self, callsite: &str) -> Option<&Vec<String>> {
        self.call_targets.get(callsite)
    }
    fn flow(&self) -> &FlowGraph {
        &self.flow
    }
    fn enums(&self) -> &enums::EnumIndex {
        &self.enums
    }
    fn module_of(&self, symbol: &str) -> Option<&str> {
        self.scopes
            .iter()
            .find(|s| s.symbol == symbol)
            .map(|s| s.module.as_str())
    }
    fn parsed_module(&self, name: &str) -> Option<&ParsedModule> {
        self.modules.get(name)
    }
}

impl PythonSnapshot {
    /// The `def` of a function symbol, its AST root (for paths) and module.
    pub(crate) fn function(
        &self,
        symbol: &str,
    ) -> Option<(
        &ruff_python_ast::StmtFunctionDef,
        AnyNodeRef<'_>,
        &ParsedModule,
    )> {
        let scope = self.scopes.iter().find(|s| s.symbol == symbol)?;
        let module = self.modules.get(&scope.module)?;
        let root = scope_root(&module.ast, scope)?;
        match root {
            AnyNodeRef::StmtFunctionDef(def) => Some((def, root, module)),
            _ => None,
        }
    }

    /// Whether a function symbol is defined directly in a class body.
    pub(crate) fn is_method(&self, symbol: &str) -> bool {
        let base = symbol.split('#').next().unwrap_or(symbol);
        base.rsplit_once('.')
            .and_then(|(parent, _)| self.callables.get(parent))
            .is_some_and(|c| c.kind == NodeKind::Class)
    }
}

struct FnInfo {
    params: Vec<(String, String, flow::ParamKind)>,
    returns: Vec<String>,
    /// Defined directly in a class body and not a staticmethod: the first
    /// parameter is bound by the call.
    bound: bool,
    /// Decorated with something other than staticmethod/classmethod: the
    /// decorator may change how arguments bind.
    decorated: bool,
}

/// Flow of every function, linked through call sites (ARG_TO_PARAM,
/// RETURN_TO_CALL) using the CALLS edges of the snapshot graph.
fn build_flow(
    modules: &BTreeMap<String, ParsedModule>,
    scopes: &[Scope],
    callables: &BTreeMap<String, Callable>,
    graph: &SnapshotGraph,
    side: Side,
) -> FlowGraph {
    let mut g = FlowGraph::default();
    let mut infos: HashMap<String, FnInfo> = HashMap::new();
    let mut receivers: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for scope in scopes {
        let Some(module) = modules.get(&scope.module) else {
            continue;
        };
        let Some(root) = scope_root(&module.ast, scope) else {
            continue;
        };
        let AnyNodeRef::StmtFunctionDef(def) = root else {
            continue;
        };
        let f = flow::build(&scope.symbol, def, root, module, side.prefix());
        g.functions.insert(scope.symbol.clone());
        if !f.incomplete.is_empty() {
            g.incomplete
                .insert(scope.symbol.clone(), f.incomplete.clone());
        }
        let decorator_names: Vec<String> = def
            .decorator_list
            .iter()
            .map(|d| module.text[d.expression.range()].to_owned())
            .collect();
        let is_static = decorator_names.iter().any(|d| d == "staticmethod");
        let base = scope.symbol.split('#').next().unwrap_or(&scope.symbol);
        let in_class = base
            .rsplit_once('.')
            .and_then(|(parent, _)| callables.get(parent))
            .is_some_and(|c| c.kind == NodeKind::Class);
        let decorated = decorator_names
            .iter()
            .any(|d| d != "staticmethod" && d != "classmethod");
        let mut returns = Vec::new();
        for (id, n) in &f.nodes {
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
                id.clone(),
                FlowNodeInfo {
                    function: scope.symbol.clone(),
                    kind,
                    label: n.label.clone(),
                    expression: n.expression.clone(),
                    span: n.span.clone(),
                    path: n.path.clone(),
                    key: n.key,
                    args: n.args.clone(),
                },
            );
        }
        for e in &f.edges {
            g.links.push(FlowLink {
                from: e.from.clone(),
                to: e.to.clone(),
                kind: match e.kind {
                    flow::FlowEdgeKind::DefUse => EdgeKind::DefUse,
                    flow::FlowEdgeKind::ControlDep => EdgeKind::ControlDep,
                },
                slot: e.slot.clone(),
                resolution: Resolution::Resolved,
            });
        }
        if let Some(c) = callables.get(&scope.symbol) {
            infos.insert(
                c.id.clone(),
                FnInfo {
                    params: f.params,
                    returns,
                    bound: in_class && !is_static,
                    decorated,
                },
            );
        }
    }

    // Argument slots used at each call node.
    let mut slots: HashMap<String, std::collections::BTreeSet<String>> = HashMap::new();
    for l in &g.links {
        if l.kind == EdgeKind::DefUse
            && let Some(s) = &l.slot
            && g.nodes
                .get(&l.to)
                .is_some_and(|n| n.kind == NodeKind::Callsite)
        {
            slots.entry(l.to.clone()).or_default().insert(s.clone());
        }
    }
    let mut linked = std::collections::BTreeSet::new();
    let mut new_links = Vec::new();
    let symbol_of: HashMap<&str, String> = callables
        .iter()
        .map(|(s, c)| (c.id.as_str(), s.clone()))
        .collect();
    // Flow nodes by function, for finding the node around an implicit call.
    let mut nodes_of: HashMap<&str, Vec<(&String, &FlowNodeInfo)>> = HashMap::new();
    for (id, n) in &g.nodes {
        if n.kind != NodeKind::Parameter {
            nodes_of
                .entry(n.function.as_str())
                .or_default()
                .push((id, n));
        }
    }
    for e in graph.edges.iter().filter(|e| e.kind == EdgeKind::Calls) {
        let Some(cs) = &e.callsite else { continue };
        let Some(info) = infos.get(&e.to) else {
            continue;
        };
        if cs.construct.starts_with("implicit:") {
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
        if !g.nodes.contains_key(&cs.id) {
            continue;
        }
        linked.insert(cs.id.clone());
        let base = if info.decorated {
            Resolution::Possible
        } else {
            e.resolution
        };
        for r in &info.returns {
            new_links.push(FlowLink {
                from: r.clone(),
                to: cs.id.clone(),
                kind: EdgeKind::ReturnToCall,
                slot: None,
                resolution: base,
            });
        }
        let positional: Vec<&(String, String, flow::ParamKind)> = info
            .params
            .iter()
            .filter(|p| p.2 == flow::ParamKind::Positional)
            .collect();
        let find = |kind: flow::ParamKind| info.params.iter().find(|p| p.2 == kind);
        let offset = usize::from(info.bound);
        let has_receiver = receivers.contains(&cs.id);
        for slot in slots.get(&cs.id).into_iter().flatten() {
            let mut targets: Vec<(&String, Resolution)> = Vec::new();
            if slot == "receiver" {
                if info.bound
                    && has_receiver
                    && let Some(p) = positional.first()
                {
                    targets.push((&p.1, base));
                }
            } else if slot == "args[*]" || slot == "kw:*" {
                for p in info.params.iter().filter(|p| {
                    matches!(
                        p.2,
                        flow::ParamKind::Positional | flow::ParamKind::KeywordOnly
                    )
                }) {
                    targets.push((&p.1, Resolution::Possible));
                }
            } else if let Some(i) = slot
                .strip_prefix("args[")
                .and_then(|s| s.strip_suffix(']'))
                .and_then(|s| s.parse::<usize>().ok())
            {
                match positional.get(i + offset) {
                    Some(p) => targets.push((&p.1, base)),
                    None => {
                        if let Some(p) = find(flow::ParamKind::VarArgs) {
                            targets.push((&p.1, base));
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
                    from: cs.id.clone(),
                    to: param.clone(),
                    kind: EdgeKind::ArgToParam,
                    slot: Some(slot.clone()),
                    resolution: res,
                });
            }
        }
    }
    g.links.extend(new_links);
    g.links.sort();
    g.links.dedup();
    g.opaque_calls = g
        .nodes
        .iter()
        .filter(|(id, n)| n.kind == NodeKind::Callsite && !linked.contains(*id))
        .map(|(id, _)| id.clone())
        .collect();
    g
}

#[cfg(test)]
mod tests {
    use super::*;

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
