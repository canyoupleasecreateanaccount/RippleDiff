//! Disposable R0 spike.
//!
//! Calls `pycg_analysis::analyse` on a package directory, then parses every
//! module with the Ruff parser version PyCG pins and checks that each PyCG
//! callsite (`module:line:col#end_line:end_col`, optional `#n` suffix) maps to
//! exactly one AST node range. Explicit call sites must map to an `ExprCall`;
//! implicit sites and decorators may map to any expression, statement or
//! f-string interpolation node.
//!
//! Usage: pycg-lib-spike <package-dir>   (run from the directory that holds it)

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use pycg_analysis::results::{Construct, SiteEdge};
use pycg_analysis::{Cap, Order, Request, analyse};
use ruff_python_ast::visitor::{Visitor, walk_expr, walk_interpolated_string_element, walk_stmt};
use ruff_python_ast::{Expr, InterpolatedStringElement, ModModule, Stmt};
use ruff_source_file::{LineIndex, OneIndexed};
use ruff_text_size::{Ranged, TextRange, TextSize};

struct Ranges {
    calls: Vec<TextRange>,
    exprs: Vec<TextRange>,
}

impl<'a> Visitor<'a> for Ranges {
    fn visit_expr(&mut self, expr: &'a Expr) {
        if matches!(expr, Expr::Call(_)) {
            self.calls.push(expr.range());
        }
        self.exprs.push(expr.range());
        walk_expr(self, expr);
    }

    // Implicit calls can also anchor on statements (`x &= y`) and on
    // f-string interpolations (`{x}` calls `__format__`/`__str__`).
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        self.exprs.push(stmt.range());
        walk_stmt(self, stmt);
    }

    fn visit_interpolated_string_element(&mut self, element: &'a InterpolatedStringElement) {
        self.exprs.push(element.range());
        walk_interpolated_string_element(self, element);
    }
}

struct SiteSpan {
    module: String,
    start: (u64, u64),
    end: (u64, u64),
}

/// Parse `module:line:col#end_line:end_col` with an optional `#n` suffix.
fn site_span(site: &str) -> Option<SiteSpan> {
    let base = match site.rsplit_once('#') {
        Some((rest, n)) if n.bytes().all(|b| b.is_ascii_digit()) && rest.matches('#').count() == 1 => rest,
        _ => site,
    };
    let (rest, end_col) = base.rsplit_once(':')?;
    let (rest, end_line) = rest.rsplit_once('#')?;
    let (rest, col) = rest.rsplit_once(':')?;
    let (module, line) = rest.rsplit_once(':')?;
    Some(SiteSpan {
        module: module.to_owned(),
        start: (line.parse().ok()?, col.parse().ok()?),
        end: (end_line.parse().ok()?, end_col.parse().ok()?),
    })
}

/// Line from 1, column as a UTF-8 byte offset from 0 (Python `ast` convention).
fn offset(index: &LineIndex, text: &str, line: u64, col: u64) -> TextSize {
    let start = index.line_start(OneIndexed::new(line as usize).expect("line >= 1"), text);
    start + TextSize::new(col as u32)
}

fn module_file(root: &Path, module: &str) -> PathBuf {
    let rel: PathBuf = module.split('.').collect();
    let file = root.join(&rel).with_extension("py");
    if file.exists() { file } else { root.join(rel).join("__init__.py") }
}

fn main() {
    let package = std::env::args().nth(1).expect("usage: pycg-lib-spike <package-dir>");
    let cwd = std::env::current_dir().expect("cwd");
    let mut files: Vec<OsString> = Vec::new();
    let mut stack = vec![PathBuf::from(&package)];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("read dir") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "py") {
                files.push(path.into_os_string());
            }
        }
    }
    files.sort();

    let request = Request {
        entry_points: files,
        package: Some(OsString::from(".")),
        cap: Cap::Objects(1000u32.into()),
        order: Order::Canonical,
    };
    let mut warnings = Vec::new();
    let analysed = analyse(&request, &cwd, &mut |w| warnings.push(w.to_os_string()))
        .unwrap_or_else(|e| panic!("analyse failed: {e}"));
    for w in &warnings {
        eprintln!("warning: {}", w.to_string_lossy());
    }

    let mut parsed: BTreeMap<String, (String, LineIndex, Ranges)> = BTreeMap::new();

    let results = &analysed.results;
    let (mut exact_call, mut exact_expr, mut mismatched) = (0, 0, 0);
    let report = |edge: &SiteEdge, status: &str, snippet: &str| {
        println!("{status:<10} {:<40} {:<34} {:?} -> {:?}", edge.caller, snippet, edge.construct_kind(), edge.callees);
    };
    for edge in &results.site_edges {
        let span = site_span(&edge.site).unwrap_or_else(|| panic!("unparsed site {}", edge.site));
        if !load(&mut parsed, &cwd, &span.module) {
            println!("NO-SOURCE  {}", edge.site);
            continue;
        }
        let (text, index, ranges) = &parsed[&span.module];
        let range = TextRange::new(
            offset(index, text, span.start.0, span.start.1),
            offset(index, text, span.end.0, span.end.1),
        );
        let snippet = &text[range];
        let is_call = matches!(edge.construct, Construct::Call);
        if ranges.calls.contains(&range) {
            exact_call += 1;
            report(edge, "CALL", snippet);
        } else if !is_call && ranges.exprs.contains(&range) {
            exact_expr += 1;
            report(edge, "EXPR", snippet);
        } else {
            mismatched += 1;
            report(edge, "MISMATCH", snippet);
        }
    }
    let mut unresolved_mismatched = 0;
    for u in &results.unresolved {
        let span = site_span(&u.site).unwrap_or_else(|| panic!("unparsed site {}", u.site));
        let mapped = load(&mut parsed, &cwd, &span.module) && {
            let (text, index, ranges) = &parsed[&span.module];
            let range = TextRange::new(
                offset(index, text, span.start.0, span.start.1),
                offset(index, text, span.end.0, span.end.1),
            );
            ranges.calls.contains(&range) || ranges.exprs.contains(&range)
        };
        if !mapped {
            unresolved_mismatched += 1;
        }
        println!("UNRESOLVED {:<40} {} ({}){}", u.caller, u.site, u.cause, if mapped { "" } else { " MISMATCH" });
    }
    mismatched += unresolved_mismatched;
    println!("summary: site_edges={} exact_call={exact_call} exact_expr={exact_expr} unresolved={} unresolved_mismatched={unresolved_mismatched} mismatched_total={mismatched}",
        results.site_edges.len(), results.unresolved.len());
    if mismatched > 0 {
        std::process::exit(1);
    }
}

fn load(parsed: &mut BTreeMap<String, (String, LineIndex, Ranges)>, root: &Path, module: &str) -> bool {
    if parsed.contains_key(module) {
        return true;
    }
    let Ok(text) = std::fs::read_to_string(module_file(root, module)) else { return false };
    let module_ast: ModModule = ruff_python_parser::parse_module(&text).expect("parse").into_syntax();
    let mut ranges = Ranges { calls: Vec::new(), exprs: Vec::new() };
    ranges.visit_body(&module_ast.body);
    let index = LineIndex::from_source_text(&text);
    parsed.insert(module.to_owned(), (text, index, ranges));
    true
}

trait ConstructKind {
    fn construct_kind(&self) -> &'static str;
}

impl ConstructKind for SiteEdge {
    fn construct_kind(&self) -> &'static str {
        match self.construct {
            Construct::Call => "call",
            Construct::Decorator => "decorator",
            Construct::Role(_) => "implicit",
        }
    }
}
