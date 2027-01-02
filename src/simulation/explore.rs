//! Automatic exploration: generate scenarios for an entry function and run
//! them in both versions to find where behavior diverges.
//!
//! Candidate values per parameter come from its annotation (`int`, `float`,
//! `bool`; unannotated parameters get numbers) and from the numeric
//! constants in the entry and every function it reaches, with their
//! neighbors, because divergences cluster at boundaries (`qty >= 10` gives
//! 9, 10, 11). Calls that cannot be simulated become stub dimensions.
//! Combinations are chosen deterministically. Large grids sample individual
//! values and pairs before spending any remaining budget on higher-order
//! combinations.

use crate::fast::{HashMap, HashSet};
use crate::languages::python::watch::Tracked;
use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use ruff_python_ast::comparable::ComparableExpr;
use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{self as ast, Expr, Number, Operator, Stmt, StmtFunctionDef};

use crate::languages::python::dates::{Date, DateTime, TimeDelta};
use crate::languages::python::decimal::Dec;
use crate::languages::python::enums::{
    EnumIndex, FieldDef, FieldDefault, Lit, RecordDef, RecordKind, dotted, local_aliases,
};
use crate::languages::python::eval::{
    CLOCK_CALLS, ENVIRONMENT_CALLS, SET_BEFORE, SIMULATED_CALLS, STDLIB_CALLS, STDLIB_METHODS,
    SimEnv, class_constant, environ, environment_values, is_class_of_builtins, literal_default,
    stdlib_construct,
};
use crate::languages::python::privates::attribute_of;
use crate::languages::python::value::Flow;
use crate::languages::python::value::{GOES_ON, Object, ObjectKind, Value};
use crate::model::{
    CaseResult, CaseScenario, Comparison3, Confidence, Exploration, ExploreCase, ExploreCounts,
    ExploreDimension, NodeKind, RanCase, RunStatus, TypedValue,
};

use super::{SCENARIO_VERSION, ScenarioLimits, ScenarioSpec, work};

#[cfg(feature = "cli")]
mod replay;
pub(crate) use objects::built_differently;
#[cfg(feature = "cli")]
pub(crate) use replay::Replay;

pub(crate) type Inputs = BTreeMap<String, Value>;
type Dimension = (String, &'static str, Vec<Value>);
type Parameter = (String, Option<String>, Option<Value>);

mod sampling;
mod sided;
use nones::Nones;
use sampling::combinations;

pub mod broken;
mod date_texts;
mod gathered;
mod handed;
mod json_texts;
mod lookups;
mod members;
mod models;
mod named;
mod nested;
mod nones;
pub(super) mod objects;
mod places;
pub mod ran;
mod reach;
mod receiver;
mod regex_texts;
pub mod samples;
mod tables;
mod towards;
mod unbuilt;

pub const DEFAULT_MAX_CASES: usize = 64;
/// Upper bound for a requested number of cases.
pub const HARD_MAX_CASES: usize = 4096;
const MAX_VALUES_PER_INPUT: usize = 10;
/// Keys of a container a parameter is looked up in: of entries the change
/// touches, and of others.
const MAX_CHANGED_KEYS: usize = 5;
const MAX_OTHER_KEYS: usize = 2;

/// A function a parameter reaches: its definition, the name it has there,
/// its module, the version (after, before) and its symbol.
type Owner<'a> = (&'a StmtFunctionDef, String, Option<String>, usize, String);

const MAX_VALUES_PER_STUB: usize = 4;

#[derive(Default)]
struct Literals {
    ints: BTreeSet<i64>,
    floats: Vec<f64>,
    strs: Vec<String>,
    /// `strs[..compared]` appear in comparisons.
    compared: usize,
    /// Decimal, date, datetime, timedelta and bytes constants of the code.
    special: Vec<Value>,
    /// The classes whose objects their constructors build: those the change
    /// builds differently and those whose methods the code calls.
    built: std::sync::Arc<BTreeSet<String>>,
    /// Whether a constructor goes on after what fails in it.
    unfinished: bool,
    /// Numbers and texts only one version has (see `sided`).
    sided: Vec<Value>,
    /// Members of `Enum` classes the code names, those only one version
    /// names first.
    members: Vec<Value>,
    /// The names of the attributes the code reads.
    reads: BTreeSet<String>,
    /// How the code reads the dicts and lists that attributes hold.
    attributes: BTreeMap<String, nested::Shape>,
}

impl Visitor<'_> for Literals {
    fn visit_stmt(&mut self, stmt: &Stmt) {
        // Docstrings are not values the code compares against.
        if let Stmt::Expr(e) = stmt
            && matches!(e.value.as_ref(), Expr::StringLiteral(_))
        {
            return;
        }
        // Error and warning messages are not values the code compares
        // against: `raise ValueError("bad version")`, `warnings.warn(...)`.
        if matches!(stmt, Stmt::Raise(_)) {
            return;
        }
        if let Stmt::Expr(e) = stmt
            && let Expr::Call(c) = e.value.as_ref()
            && dotted(&c.func).is_some_and(|parts| {
                matches!(
                    parts.first(),
                    Some(
                        &"warnings"
                            | &"logging"
                            | &"logger"
                            | &"log"
                            | &"LOGGER"
                            | &"_logger"
                            | &"log_"
                    )
                ) || parts.last() == Some(&"warn")
            })
        {
            return;
        }
        walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &Expr) {
        // Strings the code compares against come first.
        if let Expr::Compare(c) = expr {
            for operand in c.operands.iter() {
                let items: Vec<&Expr> = match operand {
                    Expr::Tuple(x) => x.elts.iter().collect(),
                    Expr::List(x) => x.elts.iter().collect(),
                    Expr::Set(x) => x.elts.iter().collect(),
                    other => vec![other],
                };
                for item in items {
                    if let Expr::StringLiteral(s) = item {
                        let s = s.value.to_str();
                        if let Some(i) = self.strs.iter().position(|x| x == s) {
                            if i >= self.compared {
                                let v = self.strs.remove(i);
                                self.strs.insert(self.compared, v);
                                self.compared += 1;
                            }
                        } else if s.len() <= 200 {
                            self.strs.insert(self.compared, s.to_owned());
                            self.compared += 1;
                        }
                    }
                }
            }
        }
        if let Expr::StringLiteral(s) = expr {
            let s = s.value.to_str();
            if s.len() <= 200 && !self.strs.iter().any(|x| x == s) {
                self.strs.push(s.to_owned());
            }
        }
        if let Expr::Attribute(a) = expr {
            self.reads.insert(a.attr.id.to_string());
        }
        if let Expr::BytesLiteral(b) = expr {
            let v = Value::Bytes(b.value.bytes().collect());
            if b.value.bytes().count() <= 200 && !self.special.contains(&v) {
                self.special.push(v);
            }
        }
        if let Expr::NumberLiteral(n) = expr {
            match &n.value {
                Number::Int(i) => {
                    if let Some(v) = i.as_i64() {
                        self.ints.insert(v);
                    }
                }
                Number::Float(f) => {
                    if f.is_finite() && !self.floats.iter().any(|x| x.to_bits() == f.to_bits()) {
                        self.floats.push(*f);
                    }
                }
                Number::Complex { .. } => {}
            }
        }
        walk_expr(self, expr);
    }
}

/// A call with literal arguments: callee chain, positional and keyword values.
type LiteralCall = (Vec<String>, Vec<Value>, Vec<(String, Value)>);

/// Name and attribute chains read in a function body, and calls with only
/// literal arguments (`date(2024, 1, 1)`, `Decimal("0.2")`).
struct Names(Vec<Vec<String>>, Vec<LiteralCall>);

impl Visitor<'_> for Names {
    fn visit_expr(&mut self, expr: &Expr) {
        if let Expr::Call(c) = expr
            && let Some(parts) = dotted(&c.func)
        {
            let args: Option<Vec<Value>> = c.arguments.args.iter().map(literal_default).collect();
            let kwargs: Option<Vec<(String, Value)>> = c
                .arguments
                .keywords
                .iter()
                .map(|k| Some((k.arg.as_ref()?.id.to_string(), literal_default(&k.value)?)))
                .collect();
            if let (Some(args), Some(kwargs)) = (args, kwargs) {
                self.1
                    .push((parts.into_iter().map(str::to_owned).collect(), args, kwargs));
            }
        }
        if matches!(expr, Expr::Name(_) | Expr::Attribute(_))
            && let Some(parts) = dotted(expr)
        {
            let parts: Vec<String> = parts.into_iter().map(str::to_owned).collect();
            if !self.0.contains(&parts) {
                self.0.push(parts);
            }
            return;
        }
        // `getattr(config, "LIMIT")`.
        if let Expr::Call(c) = expr
            && matches!(c.func.as_ref(), Expr::Name(n) if n.id.as_str() == "getattr")
            && let [of, Expr::StringLiteral(name), ..] = &*c.arguments.args
            && let Some(parts) = dotted(of)
        {
            let parts = parts.into_iter().map(str::to_owned);
            self.0
                .push(parts.chain([name.value.to_str().to_owned()]).collect());
        }
        walk_expr(self, expr);
    }
}

/// Whether the parameter `name` of `function` has a default value in both
/// versions, and another one in each.
fn default_changed(before: &dyn SimEnv, after: &dyn SimEnv, function: &str, name: &str) -> bool {
    fn of<'a>(
        env: &'a dyn SimEnv,
        function: &str,
        name: &str,
    ) -> Option<(ComparableExpr<'a>, Vec<Option<Value>>)> {
        let (def, _, _) = env.function(function)?;
        let value = def.parameters.find(name)?.default()?;
        // Constants it names.
        let mut names = Names(Vec::new(), Vec::new());
        names.visit_expr(value);
        let module = env.module_of(function)?;
        let constants = names.0.iter().map(|parts| {
            let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
            env.enums().constant(&env.enums().resolve(module, &parts)?)
        });
        Some((ComparableExpr::from(value), constants.collect()))
    }
    let (Some((a, of_a)), Some((b, of_b))) =
        (of(before, function, name), of(after, function, name))
    else {
        return false;
    };
    a != b
        || of_a.iter().zip(&of_b).any(|(x, y)| match (x, y) {
            (Some(x), Some(y)) => x.type_tag() != y.type_tag() || !x.same(y),
            (x, y) => x.is_some() != y.is_some(),
        })
}

/// The URLs a docstring shows: `scheme://...` up to the first space or
/// quote, without trailing punctuation.
fn doc_urls(doc: &str) -> Vec<String> {
    let mut out = Vec::new();
    for word in doc
        .split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<' | '>' | '(' | ')'))
    {
        let Some((scheme, rest)) = word.split_once("://") else {
            continue;
        };
        let rest = rest.trim_end_matches(['.', ',', ';', ':']);
        if !scheme.is_empty()
            && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
            && !rest.is_empty()
            && !rest.contains('{')
        {
            let url = format!("{scheme}://{rest}");
            if !out.contains(&url) {
                out.push(url);
            }
        }
    }
    out
}

impl Literals {
    /// For code that splits URLs (`urlsplit`, `urlparse`): host names the
    /// code compares against (`parsed.hostname == "api.example.com"`) also
    /// as URLs, so that the split finds them.
    ///
    /// URLs the docstrings of the functions show (`qbittorrent+http://...`)
    /// come first; with none, and no URL among the code's own texts, one
    /// plain URL, so that the split has a scheme and a host to find.
    fn add_urls(&mut self, documented: &[String]) {
        for url in documented.iter().take(3) {
            if !self.strs.contains(url) {
                self.strs.insert(self.compared, url.clone());
                self.compared += 1;
            }
        }
        // One of the code's own comes with the texts it compares, not after
        // all that it only holds. A bare scheme (`"https://"`) is none.
        let whole = |s: &String| {
            s.split_once("://")
                .is_some_and(|(_, host)| !host.is_empty())
        };
        if documented.is_empty() && !self.strs[..self.compared].iter().any(whole) {
            let url = match self.strs.iter().position(whole) {
                Some(at) => self.strs.remove(at),
                None => "https://example.com/path?q=1".into(),
            };
            self.strs.insert(self.compared, url);
            self.compared += 1;
        }
        let hosts: Vec<String> = self.strs[..self.compared]
            .iter()
            .filter(|s| {
                s.contains('.')
                    && !s.starts_with('.')
                    && !s.ends_with('.')
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
            })
            .take(3)
            .cloned()
            .collect();
        for h in hosts {
            let url = format!("https://{h}/");
            if !self.strs.contains(&url) {
                self.strs.insert(self.compared, url);
                self.compared += 1;
            }
        }
    }

    /// For code that makes `pathlib` paths: the names and suffixes the
    /// code compares against (`parsed.parts[0] != "wiki"`, `p.suffix ==
    /// ".md"`) joined into relative paths (`wiki/page.md`), so that a path
    /// made from the input can pass such checks.
    fn add_paths(&mut self) {
        let compared = &self.strs[..self.compared];
        let simple = |s: &str| {
            !s.is_empty()
                && s.len() <= 30
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        };
        let dirs: Vec<&String> = compared.iter().filter(|s| simple(s)).take(2).collect();
        let suffixes: Vec<&String> = compared
            .iter()
            .filter(|s| s.len() <= 10 && s.strip_prefix('.').is_some_and(simple))
            .take(2)
            .collect();
        let mut paths: Vec<String> = Vec::new();
        match (dirs.first(), suffixes.is_empty()) {
            (Some(d), false) => {
                for x in &suffixes {
                    paths.push(format!("{d}/page{x}"));
                }
            }
            (Some(d), true) => paths.push(format!("{d}/page")),
            (None, false) => {
                for x in &suffixes {
                    paths.push(format!("docs/page{x}"));
                }
            }
            (None, true) => {}
        }
        // First: an input that passes the checks reaches the code after
        // them, where the other texts only reach the first check.
        for (i, path) in paths.into_iter().enumerate() {
            if !self.strs.contains(&path) {
                self.strs.insert(i, path);
                self.compared += 1;
            }
        }
    }

    fn add(&mut self, v: &Value) {
        match v {
            Value::Int(i) => {
                self.ints.insert(*i);
            }
            Value::Float(f)
                if f.is_finite() && !self.floats.iter().any(|x| x.to_bits() == f.to_bits()) =>
            {
                self.floats.push(*f);
            }
            Value::Decimal(_) | Value::Date(_) | Value::DateTime(_) | Value::TimeDelta(_) => {
                if !self.special.iter().any(|x| x.same(v)) {
                    self.special.push(v.clone());
                }
            }
            // Long texts (a template, an embedded document) are no useful
            // sample and may be over the evaluator's string limit.
            Value::Str(s) if s.len() <= 200 && !self.strs.iter().any(|x| **x == **s) => {
                // Constants are usually compared against: put them first.
                self.strs.insert(self.compared, s.to_string());
                self.compared += 1;
            }
            _ => {}
        }
    }
}

/// Functions reachable from `entry` through resolved calls, and the validators
/// of the pydantic models they name.
fn closure(env: &dyn SimEnv, entry: &str) -> Vec<String> {
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut todo = vec![entry.to_owned()];
    while let Some(f) = todo.pop() {
        if !seen.insert(f.clone()) {
            continue;
        }
        for (id, n) in env.flow().nodes_of(&f) {
            if n.kind == NodeKind::Callsite {
                for t in env.call_targets(id).into_iter().flatten() {
                    if env.function(t).is_some() && !env.is_method(t) {
                        todo.push(t.to_string());
                    }
                }
            }
        }
        let models = models::named_in(env, &f);
        todo.extend(models.into_iter().flat_map(models::validators));
    }
    seen.into_iter().collect()
}

/// Calls in the slice that the evaluator cannot run: they need a stub.
fn boundaries(
    env: &dyn SimEnv,
    functions: &[String],
    fixed_stubs: &BTreeMap<String, Value>,
) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for (id, n) in functions.iter().flat_map(|f| env.flow().nodes_of(f)) {
        if n.kind != NodeKind::Callsite {
            continue;
        }
        for t in env.call_targets(id).into_iter().flatten() {
            // An explicit shared scenario assumption can override a modeled
            // external call (for example gettext) or supply an unsupported
            // stdlib result. Keep analyzing calls defined in the snapshot.
            if fixed_stubs.contains_key(t.as_str()) && env.function(t).is_none() {
                out.insert(t.to_string());
                continue;
            }
            let supported = crate::languages::python::eval::is_gettext(t)
                || SIMULATED_CALLS.contains(&t.as_str())
                || STDLIB_CALLS.contains(&t.as_str())
                || crate::languages::python::eval::COROUTINE_RUNNERS.contains(&t.as_str())
                || crate::languages::python::eval::MATH_CALLS.contains(&t.as_str())
                || crate::languages::python::eval::OPERATOR_CALLS.contains(&t.as_str())
                || STDLIB_METHODS.contains(&t.as_str());
            // An exception class (`ValueError`, `fastapi.HTTPException`):
            // `raise` names it by the class, and a made-up value for the
            // call would only multiply the cases.
            let exception = t
                .strip_prefix("<builtin>.")
                .or_else(|| (env.function(t).is_none()).then(|| t.rsplit('.').next().unwrap_or(t)))
                .is_some_and(|n| {
                    n.starts_with(|c: char| c.is_ascii_uppercase())
                        && (n.ends_with("Error")
                            || n.ends_with("Exception")
                            || n.ends_with("Warning"))
                });
            let record_method = t.rsplit_once('.').is_some_and(|(owner, _)| {
                env.enums()
                    .record_def(owner)
                    .is_some_and(|r| r.opaque.is_none())
            });
            let simulatable = env.function(t).is_some()
                && (!env.is_method(t) || record_method)
                && !is_placeholder(env.function(t).map(|f| f.0));
            let enum_class = env.enums().classes.contains_key(t.as_str());
            // Builtins and standard library calls the evaluator does not model
            // stay unknown: arbitrary stub values would make up results.
            let stdlib = t.starts_with("<builtin>.")
                || STDLIB_MODULES
                    .iter()
                    .any(|m| t.starts_with(&format!("{m}.")));
            // `__init__` and other dunders shape objects: a stub would leave
            // them half-built.
            let dunder = t.rsplit('.').next().is_some_and(|n| n.starts_with("__"));
            // A lambda of the code runs as it is.
            let lambda = t
                .rsplit('.')
                .next()
                .is_some_and(|n| n.starts_with("<lambda"));
            if !supported
                && !enum_class
                && !exception
                && !simulatable
                && !stdlib
                && !dunder
                && !lambda
            {
                out.insert(t.to_string());
            }
        }
    }
    out
}

/// Return types of standard-library calls Explore stubs (as typeshed gives
/// them), as type tags (see [`candidates`]): a stub of `Path.read_text`
/// is a str and of `Path.is_file` a bool, never a made-up number.
const STDLIB_RETURNS: &[(&str, &str)] = &[
    ("pathlib.Path.read_text", "str"),
    ("pathlib.Path.read_bytes", "bytes"),
    ("pathlib.Path.write_text", "int"),
    ("pathlib.Path.write_bytes", "int"),
    ("pathlib.Path.is_file", "bool"),
    ("pathlib.Path.is_dir", "bool"),
    ("pathlib.Path.exists", "bool"),
    ("pathlib.Path.is_symlink", "bool"),
    ("pathlib.Path.is_absolute", "bool"),
    ("pathlib.Path.is_mount", "bool"),
    ("pathlib.Path.is_relative_to", "bool"),
    ("pathlib.Path.is_socket", "bool"),
    ("pathlib.Path.is_fifo", "bool"),
    ("pathlib.Path.match", "bool"),
    ("pathlib.Path.full_match", "bool"),
    ("pathlib.Path.samefile", "bool"),
    ("pathlib.Path.as_posix", "str"),
    ("pathlib.Path.as_uri", "str"),
    ("pathlib.Path.owner", "str"),
    ("pathlib.Path.group", "str"),
    ("pathlib.Path.mkdir", "None"),
    ("pathlib.Path.touch", "None"),
    ("pathlib.Path.unlink", "None"),
    ("pathlib.Path.rmdir", "None"),
    ("pathlib.Path.chmod", "None"),
    ("pathlib.Path.symlink_to", "None"),
    ("shutil.which", "optional:str"),
    ("shutil.copy", "str"),
    ("shutil.copy2", "str"),
    ("shutil.copyfile", "str"),
    ("shutil.copytree", "str"),
    ("shutil.move", "str"),
    ("shutil.rmtree", "None"),
    ("subprocess.call", "int"),
    ("subprocess.check_call", "int"),
    ("subprocess.getoutput", "str"),
    ("subprocess.getstatusoutput", r#"tuple:["int","str"]"#),
    ("socket.gethostname", "str"),
    ("socket.gethostbyname", "str"),
    ("socket.getfqdn", "str"),
    ("platform.system", "str"),
    ("platform.machine", "str"),
    ("platform.node", "str"),
    ("platform.release", "str"),
    ("platform.version", "str"),
    ("platform.platform", "str"),
    ("platform.processor", "str"),
    ("platform.python_version", "str"),
    ("platform.python_implementation", "str"),
    ("getpass.getuser", "str"),
    ("random.random", "float"),
    ("random.uniform", "float"),
    ("random.gauss", "float"),
    ("random.randint", "int"),
    ("random.randrange", "int"),
    ("random.getrandbits", "int"),
    ("secrets.token_hex", "str"),
    ("secrets.token_urlsafe", "str"),
    ("secrets.token_bytes", "bytes"),
    ("secrets.randbelow", "int"),
    ("base64.b64encode", "bytes"),
    ("base64.b64decode", "bytes"),
    ("base64.urlsafe_b64encode", "bytes"),
    ("base64.urlsafe_b64decode", "bytes"),
    ("base64.b32encode", "bytes"),
    ("base64.b32decode", "bytes"),
    ("base64.b16encode", "bytes"),
    ("base64.b16decode", "bytes"),
    ("urllib.parse.quote", "str"),
    ("urllib.parse.quote_plus", "str"),
    ("urllib.parse.unquote", "str"),
    ("urllib.parse.unquote_plus", "str"),
    ("urllib.parse.urlencode", "str"),
    ("urllib.parse.urljoin", "str"),
    ("urllib.parse.urlunparse", "str"),
    ("shlex.quote", "str"),
    ("shlex.join", "str"),
    ("shlex.split", "list:str"),
    ("glob.glob", "list:str"),
    ("glob.escape", "str"),
    ("fnmatch.fnmatch", "bool"),
    ("fnmatch.fnmatchcase", "bool"),
    ("fnmatch.filter", "list:str"),
    ("tempfile.mkdtemp", "str"),
    ("tempfile.gettempdir", "str"),
    ("tempfile.mkstemp", r#"tuple:["int","str"]"#),
    (
        "mimetypes.guess_type",
        r#"tuple:["optional:str","optional:str"]"#,
    ),
    ("mimetypes.guess_extension", "optional:str"),
    ("html.escape", "str"),
    ("html.unescape", "str"),
    ("zlib.compress", "bytes"),
    ("zlib.decompress", "bytes"),
    ("zlib.crc32", "int"),
    ("zlib.adler32", "int"),
    ("gzip.compress", "bytes"),
    ("gzip.decompress", "bytes"),
    ("binascii.hexlify", "bytes"),
    ("binascii.unhexlify", "bytes"),
    ("binascii.crc32", "int"),
    ("unicodedata.normalize", "str"),
    ("unicodedata.category", "str"),
    ("unicodedata.name", "str"),
    ("locale.getpreferredencoding", "str"),
    ("webbrowser.open", "bool"),
];

/// The type tag [`STDLIB_RETURNS`] gives for a standard-library call; a
/// method of any `pathlib` path class is looked up on `Path`.
fn stdlib_return(callee: &str) -> Option<&'static str> {
    let lookup = |name: &str| {
        STDLIB_RETURNS
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, ty)| *ty)
    };
    lookup(callee).or_else(|| {
        let rest = callee.strip_prefix("pathlib.")?;
        let (class, method) = rest.split_once('.')?;
        (class.ends_with("Path") && !method.contains('.'))
            .then(|| lookup(&format!("pathlib.Path.{method}")))
            .flatten()
    })
}

/// Standard library modules: their unmodeled calls are never stubbed by
/// exploration.
const STDLIB_MODULES: &[&str] = &[
    "typing",
    "operator",
    "functools",
    "itertools",
    "collections",
    "re",
    "os",
    "sys",
    "math",
    "inspect",
    "warnings",
    "copy",
    "json",
    "string",
    "enum",
    "abc",
    "types",
    "datetime",
    "decimal",
    "time",
    "calendar",
    "io",
    "struct",
    "bisect",
    "heapq",
    "contextlib",
    "dataclasses",
    "numbers",
    "fractions",
    "logging",
];

/// A body that only raises, passes or is `...`: an integration placeholder.
fn is_placeholder(def: Option<&StmtFunctionDef>) -> bool {
    use ruff_python_ast::Stmt;
    let Some(def) = def else { return false };
    let body: Vec<&Stmt> = def
        .body
        .iter()
        .filter(
            |s| !matches!(s, Stmt::Expr(e) if matches!(e.value.as_ref(), Expr::StringLiteral(_))),
        )
        .collect();
    !body.is_empty()
        && body.iter().all(|s| match s {
            Stmt::Raise(_) | Stmt::Pass(_) => true,
            Stmt::Expr(e) => matches!(e.value.as_ref(), Expr::EllipsisLiteral(_)),
            _ => false,
        })
}

/// A parameter or return annotation as a type tag: `int`, `str`, ...,
/// `enum:<class symbol>` for an Enum class of the snapshot, and
/// `optional:<tag>` for `Optional[T]` / `T | None`.
fn annotation_type(env: &dyn SimEnv, module: &str, expr: Option<&Expr>) -> Option<String> {
    let expr = expr?;
    let named = |parts: Vec<&str>| -> String {
        match env.enums().resolve(module, &parts) {
            // `if TYPE_CHECKING: Word = Annotated[str, ...]`, a class at
            // run time.
            Some(full)
                if env.enums().annotation_aliases.contains_key(&full)
                    && ALIAS_DEPTH.with(|d| d.get()) < 4 =>
            {
                let text = env.enums().annotation_aliases[&full].clone();
                let alias_module = full.rsplit_once('.').map_or(module, |x| x.0).to_owned();
                ALIAS_DEPTH.with(|d| d.set(d.get() + 1));
                let tag = crate::languages::python::nesting::parse_expression(&text)
                    .and_then(|parsed| annotation_type(env, &alias_module, Some(parsed.expr())));
                ALIAS_DEPTH.with(|d| d.set(d.get() - 1));
                tag.unwrap_or_else(|| "?".into())
            }
            Some(full) if env.enums().classes.contains_key(&full) => format!("enum:{full}"),
            // The numeric ABCs: numbers of the builtin kinds.
            Some(full) if full == "numbers.Integral" => "int".into(),
            Some(full)
                if matches!(
                    full.as_str(),
                    "numbers.Number" | "numbers.Complex" | "numbers.Real" | "numbers.Rational"
                ) =>
            {
                "float".into()
            }
            // `String = Union[str, bytes]`: a module-level alias.
            Some(full)
                if env.enums().type_aliases.contains_key(&full)
                    && ALIAS_DEPTH.with(|d| d.get()) < 4 =>
            {
                let text = env.enums().type_aliases[&full].clone();
                let alias_module = full.rsplit_once('.').map_or(module, |x| x.0).to_owned();
                ALIAS_DEPTH.with(|d| d.set(d.get() + 1));
                let tag = crate::languages::python::nesting::parse_expression(&text)
                    .and_then(|parsed| annotation_type(env, &alias_module, Some(parsed.expr())));
                ALIAS_DEPTH.with(|d| d.set(d.get() - 1));
                tag.unwrap_or_else(|| "?".into())
            }
            // `NumberOrString: TypeAlias = "float | str"`: the alias text.
            Some(full)
                if matches!(env.enums().constants.get(&full), Some(Lit::Str(_)))
                    && ALIAS_DEPTH.with(|d| d.get()) < 4 =>
            {
                let Some(Lit::Str(text)) = env.enums().constants.get(&full) else {
                    unreachable!()
                };
                let alias_module = full.rsplit_once('.').map_or(module, |x| x.0).to_owned();
                ALIAS_DEPTH.with(|d| d.set(d.get() + 1));
                let tag = crate::languages::python::nesting::parse_expression(text)
                    .and_then(|parsed| annotation_type(env, &alias_module, Some(parsed.expr())));
                ALIAS_DEPTH.with(|d| d.set(d.get() - 1));
                tag.unwrap_or_else(|| "?".into())
            }
            Some(full)
                if env.enums().module_record(&full).is_some_and(|r| {
                    r.opaque.is_none() && r.kind != RecordKind::Plain
                        || models::by_fields(env, &full, r).is_some()
                }) =>
            {
                format!("record:{full}")
            }
            // Another class of the analyzed code (see `lits.built`).
            Some(full)
                if env
                    .enums()
                    .module_record(&full)
                    .is_some_and(|r| r.opaque.is_none()) =>
            {
                format!("object:{full}")
            }
            _ => match *parts.last().unwrap_or(&"?") {
                // A bare `dict` (`cfg: dict`): str keys, values of any kind,
                // and the shapes its reads (`cfg.get("debug")`) show.
                "dict" | "Dict" | "Mapping" | "MutableMapping" => r#"dict:["str","?"]"#.to_owned(),
                // A bare `list`, `tuple` or set: items of any kind.
                "list" | "List" | "Sequence" | "MutableSequence" | "Iterable" | "Collection" => {
                    "list:?".to_owned()
                }
                "tuple" | "Tuple" => "tuples:?".to_owned(),
                "set" | "Set" | "MutableSet" => "set:?".to_owned(),
                "frozenset" | "FrozenSet" | "AbstractSet" => "frozenset:?".to_owned(),
                // Protocols that int/float satisfy.
                "SupportsInt" | "SupportsIndex" => "int".to_owned(),
                "SupportsFloat" => "float".to_owned(),
                "Hashable" => "?".to_owned(),
                "AnyStr" => "str".to_owned(),
                // A type parameter of the function or its class
                // (`def first[T](xs: list[T]) -> T`).
                other if parts.len() == 1 && is_type_parameter(other) => "?".to_owned(),
                other => other.to_owned(),
            },
        }
    };
    Some(match expr {
        Expr::Name(_) | Expr::Attribute(_) => match dotted(expr) {
            Some(parts) => named(parts),
            None => "?".into(),
        },
        // A string annotation (`"float | str"`, `"Order"`) is parsed.
        Expr::StringLiteral(s) => {
            match crate::languages::python::nesting::parse_expression(s.value.to_str()) {
                Some(parsed) if !matches!(parsed.expr(), Expr::StringLiteral(_)) => {
                    annotation_type(env, module, Some(parsed.expr()))?
                }
                _ => "?".into(),
            }
        }
        Expr::NoneLiteral(_) => "None".into(),
        Expr::Subscript(s) if dotted(&s.value).is_some_and(|p| p.last() == Some(&"Literal")) => {
            // `Literal["a", "b"]`: exactly these values (as scenario JSON).
            let items: Vec<&Expr> = match s.slice.as_ref() {
                Expr::Tuple(t) => t.elts.iter().collect(),
                other => vec![other],
            };
            let mut values = Vec::new();
            for item in items {
                match literal_default(item) {
                    Some(v) => values.push(super::to_json(&v)),
                    None => return Some("?".into()),
                }
            }
            format!("literal:{}", serde_json::Value::Array(values))
        }
        Expr::Subscript(s)
            if dotted(&s.value).is_some_and(|p| {
                matches!(
                    *p.last().unwrap_or(&""),
                    "list" | "List" | "Sequence" | "Iterable" | "Collection" | "MutableSequence"
                )
            }) =>
        {
            format!("list:{}", annotation_type(env, module, Some(&s.slice))?)
        }
        // `AbstractSet` cannot be changed through, so a frozenset stands
        // for it.
        Expr::Subscript(s)
            if dotted(&s.value).is_some_and(|p| {
                matches!(
                    *p.last().unwrap_or(&""),
                    "set" | "Set" | "MutableSet" | "frozenset" | "FrozenSet" | "AbstractSet"
                )
            }) =>
        {
            let frozen = dotted(&s.value).is_some_and(|p| {
                matches!(
                    *p.last().unwrap_or(&""),
                    "frozenset" | "FrozenSet" | "AbstractSet"
                )
            });
            let kind = if frozen { "frozenset" } else { "set" };
            format!("{kind}:{}", annotation_type(env, module, Some(&s.slice))?)
        }
        Expr::Subscript(s)
            if dotted(&s.value).is_some_and(|p| {
                matches!(
                    *p.last().unwrap_or(&""),
                    "dict" | "Dict" | "Mapping" | "MutableMapping"
                )
            }) =>
        {
            let Expr::Tuple(kv) = s.slice.as_ref() else {
                return Some("?".into());
            };
            let [k, v] = &*kv.elts else {
                return Some("?".into());
            };
            let tags = [
                annotation_type(env, module, Some(k))?,
                annotation_type(env, module, Some(v))?,
            ];
            format!("dict:{}", serde_json::json!(tags))
        }
        Expr::Subscript(s)
            if dotted(&s.value)
                .is_some_and(|p| matches!(*p.last().unwrap_or(&""), "tuple" | "Tuple")) =>
        {
            let elts: Vec<&Expr> = match s.slice.as_ref() {
                Expr::Tuple(t) => t.elts.iter().collect(),
                other => vec![other],
            };
            if let [one, Expr::EllipsisLiteral(_)] = elts.as_slice() {
                format!("tuples:{}", annotation_type(env, module, Some(one))?)
            } else {
                let tags: Option<Vec<String>> = elts
                    .iter()
                    .map(|e| annotation_type(env, module, Some(e)))
                    .collect();
                format!("tuple:{}", serde_json::json!(tags?))
            }
        }
        // `Annotated[str, Query()]`: the type, without what it carries.
        Expr::Subscript(s) if dotted(&s.value).is_some_and(|p| p.last() == Some(&"Annotated")) => {
            match s.slice.as_ref() {
                Expr::Tuple(t) if !t.elts.is_empty() => {
                    annotation_type(env, module, Some(&t.elts[0]))?
                }
                _ => "?".into(),
            }
        }
        Expr::Subscript(s) if dotted(&s.value).is_some_and(|p| p.last() == Some(&"Optional")) => {
            format!("optional:{}", annotation_type(env, module, Some(&s.slice))?)
        }
        // `type[Order]`: the class itself, or one derived from it.
        Expr::Subscript(s)
            if dotted(&s.value)
                .is_some_and(|p| matches!(*p.last().unwrap_or(&""), "type" | "Type")) =>
        {
            class_annotation(env, module, &s.slice)
        }
        // `ClassVar[int]`, `Mapped[int]`: what an object of the class holds.
        Expr::Subscript(s)
            if dotted(&s.value).is_some_and(|p| {
                matches!(
                    *p.last().unwrap_or(&""),
                    "ClassVar"
                        | "Final"
                        | "Required"
                        | "NotRequired"
                        | "ReadOnly"
                        | "Mapped"
                        | "InitVar"
                )
            }) =>
        {
            annotation_type(env, module, Some(&s.slice))?
        }
        // `Callable[[int], str]`: a function from outside the analyzed code,
        // as a bare `Callable` is (numbers would only raise made-up errors).
        Expr::Subscript(s) if dotted(&s.value).is_some_and(|p| p.last() == Some(&"Callable")) => {
            "Callable".into()
        }
        Expr::BinOp(b) if b.op == Operator::BitOr => {
            union_annotation(env, module, &alternatives(expr))?
        }
        Expr::Subscript(s) if dotted(&s.value).is_some_and(|p| p.last() == Some(&"Union")) => {
            let items: Vec<&Expr> = match s.slice.as_ref() {
                Expr::Tuple(t) => t.elts.iter().collect(),
                other => vec![other],
            };
            union_annotation(env, module, &items)?
        }
        // `Queue[int]`, `Page[Item]`: an object of the class.
        Expr::Subscript(s) => match dotted(&s.value) {
            Some(parts) => named(parts),
            None => "?".into(),
        },
        _ => "?".into(),
    })
}

/// The types of `A | B | C`, in order.
fn alternatives(expr: &Expr) -> Vec<&Expr> {
    let (mut all, mut left) = (Vec::new(), expr);
    while let Expr::BinOp(b) = left
        && b.op == Operator::BitOr
    {
        all.push(b.right.as_ref());
        left = &b.left;
    }
    all.push(left);
    all.reverse();
    all
}

/// The tag of a type that is one of `items`. A union in a union is part of
/// it: nested, each level would escape the text of the one inside again,
/// which doubles its length.
fn union_annotation(env: &dyn SimEnv, module: &str, items: &[&Expr]) -> Option<String> {
    let none = items.iter().any(|e| matches!(e, Expr::NoneLiteral(_)));
    let mut tags: Vec<String> = Vec::new();
    for item in items.iter().filter(|e| !matches!(e, Expr::NoneLiteral(_))) {
        let tag = annotation_type(env, module, Some(item))?;
        let inner = tag.strip_prefix("union:");
        match inner.and_then(|t| serde_json::from_str::<Vec<String>>(t).ok()) {
            Some(inner) => tags.extend(inner),
            None => tags.push(tag),
        }
    }
    let inner = match tags.as_slice() {
        [one] => one.clone(),
        many => format!("union:{}", serde_json::json!(many)),
    };
    Some(match none {
        true => format!("optional:{inner}"),
        false => inner,
    })
}

/// Whether a name that nothing binds is written as type parameters are:
/// one capital letter, with or without a number.
fn is_type_parameter(name: &str) -> bool {
    let rest = name.strip_prefix(|c: char| c.is_ascii_uppercase());
    rest.is_some_and(|r| r.bytes().all(|b| b.is_ascii_digit()))
}

/// What `type[...]` takes: `type:<class>`, or `type:` when the class is not
/// one of the analyzed code or a builtin one.
fn class_annotation(env: &dyn SimEnv, module: &str, of: &Expr) -> String {
    let class = match of {
        Expr::StringLiteral(s) => {
            let parsed = crate::languages::python::nesting::parse_expression(s.value.to_str());
            return match parsed {
                Some(p) if !matches!(p.expr(), Expr::StringLiteral(_)) => {
                    class_annotation(env, module, p.expr())
                }
                _ => "type:".to_owned(),
            };
        }
        // `type[A] | type[B]` written as `type[A | B]`.
        Expr::BinOp(b) if b.op == Operator::BitOr => &b.left,
        Expr::Subscript(s) => &s.value,
        other => other,
    };
    let Some(parts) = dotted(class) else {
        return "type:".to_owned();
    };
    let full = env.enums().resolve(module, &parts);
    match full {
        Some(full) if env.enums().body_of(&full).is_some() => format!("type:{full}"),
        _ => match parts.as_slice() {
            [name] if is_class_of_builtins(name) && *name != "object" => format!("type:{name}"),
            _ => "type:".to_owned(),
        },
    }
}

/// A type tag, but `None` for one that tells nothing (`x: Any`): the code
/// that uses the value tells more.
fn telling(tag: Option<String>) -> Option<String> {
    tag.filter(|t| !matches!(t.as_str(), "?" | "Any" | "object"))
}

/// The values of what a container holds: those of its type, or an object of
/// a class the analyzed code does not show.
fn held_candidates(
    ty: &str,
    lits: &Literals,
    cap: usize,
    envs: &[&dyn SimEnv],
) -> Option<Vec<Value>> {
    candidates(Some(ty), lits, cap, envs).or_else(|| {
        let (nullable, label) = opaque_class(ty)?;
        let mut values = vec![external_input(&label)];
        if nullable {
            values.push(Value::None);
        }
        values.truncate(cap.max(1));
        Some(values)
    })
}

/// The class `class` and the first ones derived from it that every version
/// defines.
fn class_candidates(class: &str, cap: usize, envs: &[&dyn SimEnv]) -> Vec<Value> {
    let everywhere = |c: &str| envs.iter().all(|e| e.enums().body_of(c).is_some());
    if is_class_of_builtins(class) {
        let mut names = vec![class];
        if class == "Exception" || class == "BaseException" {
            names.push("ValueError");
        }
        return names.iter().map(|c| Value::Class((*c).into())).collect();
    }
    if !everywhere(class) {
        return Vec::new();
    }
    let below = envs.iter().flat_map(|e| e.enums().derived_from(class));
    let mut out = vec![Value::Class(class.into())];
    for c in below.filter(|c| everywhere(c)) {
        if out.len() >= cap.min(3) {
            break;
        }
        push(&mut out, Value::Class(c.as_str().into()));
    }
    out
}

/// Literals a parameter is compared with where it is used, in order:
/// `p == "x"`, `p != 3`, `p in ("a", "b")`, `p.lower() == "x"` and the
/// `case "x":` of a `match p`, and the items of a module constant it is
/// looked up in (`kind not in KINDS`; `constant` gives a name's value).
/// Explore tries them first for that parameter, where the function-wide
/// literals are shared by all.
fn compared_with(
    def: &StmtFunctionDef,
    param: &str,
    constant: &dyn Fn(&str) -> Option<Value>,
) -> Vec<Value> {
    struct Finder<'a> {
        param: &'a str,
        constant: &'a dyn Fn(&str) -> Option<Value>,
        out: Vec<Value>,
    }
    impl Finder<'_> {
        /// The parameter, or a case change of it (`p.lower()`).
        fn is_param(&self, e: &Expr) -> bool {
            match e {
                Expr::Name(n) => n.id.as_str() == self.param,
                Expr::Call(c) if c.arguments.args.is_empty() && c.arguments.keywords.is_empty() => {
                    matches!(c.func.as_ref(), Expr::Attribute(a)
                        if matches!(a.attr.as_str(), "lower" | "upper" | "strip" | "casefold")
                            && self.is_param(&a.value))
                }
                _ => false,
            }
        }
        fn take(&mut self, e: &Expr, many: bool) {
            // `p in KINDS` of a module constant: its items (a dict's keys).
            if many
                && let Expr::Name(n) = e
                && let Some(v) = (self.constant)(n.id.as_str())
            {
                let items: Vec<Value> = match &v {
                    Value::Tuple(t) => t.to_vec(),
                    Value::List(l) => l.borrow().iter().cloned().collect(),
                    Value::Set(items, _) => items.borrow().iter().cloned().collect(),
                    Value::Dict(d) => d.borrow().iter().map(|(k, _)| k.clone()).collect(),
                    _ => Vec::new(),
                };
                for v in items {
                    let fits = match &v {
                        Value::Str(s) => s.len() <= 200,
                        Value::Int(_) | Value::Float(_) => true,
                        _ => false,
                    };
                    if fits && !self.out.iter().any(|x| x.same(&v)) {
                        self.out.push(v);
                    }
                }
                return;
            }
            let items: Vec<&Expr> = match e {
                Expr::Tuple(t) if many => t.elts.iter().collect(),
                Expr::List(t) if many => t.elts.iter().collect(),
                Expr::Set(t) if many => t.elts.iter().collect(),
                other => vec![other],
            };
            for item in items {
                let v = match item {
                    // A module constant, or an `Enum` member that is a text
                    // or a number itself.
                    Expr::Name(_) | Expr::Attribute(_) => {
                        let named = dotted(item).and_then(|p| (self.constant)(&p.join(".")));
                        match named {
                            Some(Value::Str(s)) if s.len() <= 200 => Value::Str(s),
                            Some(v @ (Value::Int(_) | Value::Float(_))) => v,
                            _ => continue,
                        }
                    }
                    Expr::StringLiteral(s) if s.value.to_str().len() <= 200 => {
                        Value::str(s.value.to_str())
                    }
                    Expr::NumberLiteral(_) => match literal_default(item) {
                        Some(v) => v,
                        None => continue,
                    },
                    _ => continue,
                };
                if !self.out.iter().any(|x| x.same(&v)) {
                    self.out.push(v);
                }
            }
        }
    }
    impl Visitor<'_> for Finder<'_> {
        fn visit_stmt(&mut self, stmt: &Stmt) {
            if let Stmt::Match(m) = stmt
                && self.is_param(&m.subject)
            {
                fn values<'p>(p: &'p ast::Pattern, out: &mut Vec<&'p Expr>) {
                    match p {
                        ast::Pattern::MatchValue(v) => out.push(&v.value),
                        ast::Pattern::MatchOr(o) => {
                            for q in &o.patterns {
                                values(q, out);
                            }
                        }
                        ast::Pattern::MatchAs(a) => {
                            if let Some(q) = &a.pattern {
                                values(q, out);
                            }
                        }
                        _ => {}
                    }
                }
                for case in &m.cases {
                    let mut found = Vec::new();
                    values(&case.pattern, &mut found);
                    for e in found {
                        self.take(e, false);
                    }
                }
            }
            walk_stmt(self, stmt);
        }
        fn visit_expr(&mut self, expr: &Expr) {
            if let Expr::Compare(c) = expr {
                let mut left: &Expr = &c.operands[0];
                for (op, right) in c.ops.iter().zip(c.operands[1..].iter()) {
                    match op {
                        ast::CmpOp::Eq | ast::CmpOp::NotEq => {
                            if self.is_param(left) {
                                self.take(right, false);
                            } else if self.is_param(right) {
                                self.take(left, false);
                            }
                        }
                        ast::CmpOp::In | ast::CmpOp::NotIn if self.is_param(left) => {
                            self.take(right, true);
                        }
                        _ => {}
                    }
                    left = right;
                }
            }
            walk_expr(self, expr);
        }
    }
    let mut f = Finder {
        param,
        constant,
        out: Vec::new(),
    };
    f.visit_body(&def.body);
    f.out
}

fn push(list: &mut Vec<Value>, v: Value) {
    if !list.iter().any(|x| x.same(&v)) {
        list.push(v);
    }
}

/// Candidate values for a type tag; `None` when the type is outside the subset.
/// Text samples tried for every `str` parameter after its literals: mixed
/// case, inner and outer whitespace, and digits only (`int(s)`,
/// `s.isdigit()`, a pattern of digits).
const GENERIC_STRS: [&str; 3] = ["Ab c", " x1 ", "42"];

fn candidates(
    ty: Option<&str>,
    lits: &Literals,
    cap: usize,
    envs: &[&dyn SimEnv],
) -> Option<Vec<Value>> {
    // `Any`, `object` and annotations we cannot read: as if unannotated.
    let ty = match ty {
        Some("Any" | "object" | "?") => None,
        t => t,
    };
    let mut out = Vec::new();
    let strs = |out: &mut Vec<Value>| {
        // Each one once (`Literals`), and no more than can be kept.
        let first = out.len();
        for s in lits.strs.iter().take(cap.max(first) + 1) {
            if !out[..first]
                .iter()
                .any(|v| matches!(v, Value::Str(x) if **x == **s))
            {
                out.push(Value::str(s));
            }
        }
        push(out, Value::str(""));
        // Generic text after the code's own literals, so case, strip, split
        // and parsing changes show.
        for s in GENERIC_STRS {
            push(out, Value::str(s));
        }
    };
    if let Some(inner) = ty.and_then(|t| t.strip_prefix("optional:")) {
        let mut values = candidates(Some(inner), lits, cap.saturating_sub(1).max(1), envs)?;
        values.insert(values.len().min(1), Value::None);
        values.truncate(cap);
        return Some(values);
    }
    if let Some(class) = ty.and_then(|t| t.strip_prefix("object:")) {
        return (lits.built.contains(class))
            .then(|| objects::built_objects(class, lits, cap, envs))
            .flatten();
    }
    if let Some(class) = ty.and_then(|t| t.strip_prefix("type:")) {
        let mut classes = class_candidates(class, cap, envs);
        if classes.is_empty() {
            let label = class.rsplit('.').next().filter(|l| !l.is_empty());
            classes.push(external_input(label.unwrap_or("type")));
        }
        return Some(classes);
    }
    // Containers: a few small ones built from the element candidates.
    for (prefix, tuple) in [("list:", false), ("tuples:", true)] {
        if let Some(inner) = ty.and_then(|t| t.strip_prefix(prefix)) {
            let e = held_candidates(inner, lits, 3, envs)?;
            let make = |items: Vec<Value>| {
                if tuple {
                    Value::tuple(items)
                } else {
                    Value::list(items)
                }
            };
            let mut shapes = vec![make(Vec::new())];
            if let Some(a) = e.first() {
                shapes.push(make(vec![a.clone()]));
            }
            if e.len() >= 2 {
                shapes.push(make(vec![e[0].clone(), e[1].clone()]));
                shapes.push(make(vec![
                    e[1].clone(),
                    e[0].clone(),
                    e[e.len() - 1].clone(),
                ]));
            }
            shapes.truncate(cap);
            return Some(shapes);
        }
    }
    // Sets: empty, one item and two (whose order only iterating shows).
    for (prefix, frozen) in [("set:", false), ("frozenset:", true)] {
        if let Some(inner) = ty.and_then(|t| t.strip_prefix(prefix)) {
            let e = held_candidates(inner, lits, 3, envs)?;
            let mut shapes = vec![Vec::new()];
            if let Some(a) = e.first() {
                shapes.push(vec![a.clone()]);
            }
            if e.len() >= 2 {
                shapes.push(vec![e[0].clone(), e[1].clone()]);
            }
            let mut sets = Vec::new();
            for items in shapes {
                // Unhashable items (a list) make no set.
                if let Flow::Value(v) = crate::languages::python::value::make_set(items, frozen) {
                    push(&mut sets, v);
                }
            }
            sets.truncate(cap);
            return Some(sets);
        }
    }
    if let Some(json) = ty.and_then(|t| t.strip_prefix("tuple:")) {
        let tags: Vec<String> = serde_json::from_str(json).ok()?;
        let per: Vec<Vec<Value>> = tags
            .iter()
            .map(|t| held_candidates(t, lits, cap, envs))
            .collect::<Option<_>>()?;
        if per.iter().any(Vec::is_empty) {
            return None;
        }
        let base: Vec<Value> = per.iter().map(|c| c[0].clone()).collect();
        out.push(Value::tuple(base.clone()));
        for (i, c) in per.iter().enumerate() {
            for v in c.iter().skip(1) {
                let mut items = base.clone();
                items[i] = v.clone();
                push(&mut out, Value::tuple(items));
            }
        }
        out.truncate(cap);
        return Some(out);
    }
    if let Some(json) = ty.and_then(|t| t.strip_prefix("dict:")) {
        let tags: Vec<String> = serde_json::from_str(json).ok()?;
        let [kt, vt] = tags.as_slice() else {
            return None;
        };
        let ks = held_candidates(kt, lits, 3, envs)?;
        let vs = held_candidates(vt, lits, 3, envs)?;
        out.push(Value::dict(Vec::new()));
        if let (Some(k), Some(v)) = (ks.first(), vs.first()) {
            out.push(Value::dict(vec![(k.clone(), v.clone())]));
        }
        if ks.len() >= 2 && vs.len() >= 2 && !ks[0].same(&ks[1]) {
            out.push(Value::dict(vec![
                (ks[0].clone(), vs[1].clone()),
                (ks[1].clone(), vs[0].clone()),
            ]));
        }
        out.truncate(cap);
        return Some(out);
    }
    if let Some(json) = ty.and_then(|t| t.strip_prefix("union:")) {
        // Members interleaved, so every type is tried early.
        let tags: Vec<String> = serde_json::from_str(json).ok()?;
        let parts = tags
            .iter()
            .map(|t| candidates(Some(t), lits, cap, envs))
            .collect::<Vec<_>>();
        if parts.iter().all(Option::is_none) {
            return None;
        }
        // `Union[Member, int]`: also an object of the class not shown here,
        // after two of the others.
        let outside = (parts.iter().zip(&tags))
            .filter(|(values, _)| values.is_none())
            .find_map(|(_, tag)| Some(external_input(&opaque_class(tag)?.1)));
        let parts: Vec<Vec<Value>> = parts.into_iter().flatten().collect();
        for k in 0..cap {
            for p in &parts {
                if let Some(v) = p.get(k) {
                    push(&mut out, v.clone());
                }
            }
        }
        if let Some(outside) = outside {
            out.insert(out.len().min(cap.saturating_sub(1)).min(2), outside);
        }
        out.truncate(cap);
        return Some(out);
    }
    if let Some(class) = ty.and_then(|t| t.strip_prefix("record:")) {
        return record_candidates(class, lits, cap, envs);
    }
    if let Some(json) = ty.and_then(|t| t.strip_prefix("literal:")) {
        let items: Vec<serde_json::Value> = serde_json::from_str(json).ok()?;
        for item in &items {
            push(&mut out, super::value_of(item).ok()?);
        }
        out.truncate(cap);
        return Some(out);
    }
    if let Some(class) = ty.and_then(|t| t.strip_prefix("enum:")) {
        for env in envs {
            for m in env.enums().members(class) {
                push(&mut out, m);
            }
        }
        // With more than fit, those the code names come first, and one it
        // does not name last.
        if out.len() > cap {
            let of_class = |v: &&Value| matches!(v, Value::Enum(m) if m.class == class);
            let mut first: Vec<Value> = lits.members.iter().filter(of_class).cloned().collect();
            out.retain(|v| !first.iter().any(|x| x.same(v)));
            if !out.is_empty() {
                first.truncate(cap - 1);
            }
            first.append(&mut out);
            out = first;
        }
        out.truncate(cap);
        return (!out.is_empty()).then_some(out);
    }
    // The first `cap` values are kept: with the thousands of numbers of a
    // generated parser, comparing each with all before it took minutes.
    let ints = |out: &mut Vec<Value>| {
        for &l in &lits.ints {
            if out.len() >= cap {
                return;
            }
            for v in [l, l.saturating_sub(1), l.saturating_add(1)] {
                push(out, Value::Int(v));
            }
        }
        for f in &lits.floats {
            if out.len() >= cap {
                return;
            }
            if f.abs() < 1e15 {
                let base = f.floor() as i64;
                push(out, Value::Int(base));
                push(out, Value::Int(base + 1));
            }
        }
        for v in [0, 1, -1, 2, 100] {
            push(out, Value::Int(v));
        }
    };
    let floats = |out: &mut Vec<Value>| {
        for &f in &lits.floats {
            if out.len() >= cap {
                return;
            }
            push(out, Value::Float(f));
        }
        for &l in &lits.ints {
            if out.len() >= cap {
                return;
            }
            if l.unsigned_abs() < (1 << 53) {
                push(out, Value::Float(l as f64));
            }
        }
        for v in [0.0, 1.0, -1.0, 0.5, 100.0] {
            push(out, Value::Float(v));
        }
    };
    match ty {
        Some("int") => ints(&mut out),
        Some("float") => floats(&mut out),
        Some("bool") => {
            out = vec![Value::Bool(false), Value::Bool(true)];
        }
        Some("str") => strs(&mut out),
        Some("bytes") => {
            for v in &lits.special {
                if matches!(v, Value::Bytes(_)) {
                    push(&mut out, v.clone());
                }
            }
            for s in &lits.strs {
                if out.len() >= cap {
                    break;
                }
                push(&mut out, Value::Bytes(s.as_bytes().into()));
            }
            // Empty, ASCII, valid UTF-8 beyond ASCII and invalid UTF-8.
            for b in [&b""[..], b"Ab c", b"caf\xc3\xa9", b"\xff\xfe"] {
                push(&mut out, Value::Bytes(b.into()));
            }
        }
        Some("Decimal") => {
            for v in &lits.special {
                if let Value::Decimal(d) = v {
                    // The boundary and one unit of its last digit either side.
                    let unit = Dec {
                        neg: false,
                        coef: 1u32.into(),
                        exp: d.exp,
                        special: None,
                    };
                    push(&mut out, v.clone());
                    for n in [d.sub(&unit), d.add(&unit)].into_iter().flatten() {
                        push(&mut out, Value::Decimal(std::rc::Rc::new(n)));
                    }
                }
            }
            for &l in &lits.ints {
                if out.len() >= cap {
                    break;
                }
                push(&mut out, Value::Decimal(std::rc::Rc::new(Dec::from_i64(l))));
            }
            for s in ["0", "0.01", "1", "-1", "100"] {
                if let Ok(d) = Dec::parse(s) {
                    push(&mut out, Value::Decimal(std::rc::Rc::new(d)));
                }
            }
        }
        Some("date") => {
            for v in &lits.special {
                let d = match v {
                    Value::Date(d) => *d,
                    Value::DateTime(d) => d.date,
                    _ => continue,
                };
                push(&mut out, Value::Date(d));
                for n in [d.add_days(-1), d.add_days(1)].into_iter().flatten() {
                    push(&mut out, Value::Date(n));
                }
            }
            // Offsets the code adds (`due + timedelta(days=14)`) from the
            // first date: the boundary and a day either side.
            let anchor = out.first().and_then(|v| match v {
                Value::Date(d) => Some(*d),
                _ => None,
            });
            let anchor = anchor.unwrap_or(Date {
                year: 2024,
                month: 1,
                day: 1,
            });
            push(&mut out, Value::Date(anchor));
            for v in &lits.special {
                if let Value::TimeDelta(td) = v {
                    for k in [0, -1, 1] {
                        if let Some(n) = anchor.add_days(td.days + k) {
                            push(&mut out, Value::Date(n));
                        }
                    }
                }
            }
            for (y, m, d) in [(2024, 2, 29), (2024, 12, 31)] {
                push(
                    &mut out,
                    Value::Date(Date {
                        year: y,
                        month: m,
                        day: d,
                    }),
                );
            }
        }
        Some("datetime") => {
            let second = TimeDelta {
                days: 0,
                seconds: 1,
                micro: 0,
            };
            let minus = TimeDelta {
                days: -1,
                seconds: 86_399,
                micro: 0,
            };
            for v in &lits.special {
                let dt = match v {
                    Value::DateTime(d) => *d,
                    Value::Date(d) => DateTime {
                        date: *d,
                        hour: 0,
                        minute: 0,
                        second: 0,
                        micro: 0,
                    },
                    _ => continue,
                };
                push(&mut out, Value::DateTime(dt));
                for n in [dt.checked_add(minus), dt.checked_add(second)]
                    .into_iter()
                    .flatten()
                {
                    push(&mut out, Value::DateTime(n));
                }
            }
            for (date, h) in [
                (
                    Date {
                        year: 2024,
                        month: 1,
                        day: 1,
                    },
                    0,
                ),
                (
                    Date {
                        year: 2024,
                        month: 6,
                        day: 30,
                    },
                    23,
                ),
            ] {
                push(
                    &mut out,
                    Value::DateTime(DateTime {
                        date,
                        hour: h,
                        minute: 0,
                        second: 0,
                        micro: 0,
                    }),
                );
            }
        }
        Some("timedelta") => {
            let day = |n: i64| TimeDelta::from_us(n as i128 * 86_400_000_000);
            for v in &lits.special {
                if let Value::TimeDelta(td) = v {
                    push(&mut out, v.clone());
                    for n in [
                        td.total_us() - 86_400_000_000,
                        td.total_us() + 86_400_000_000,
                    ] {
                        if let Some(n) = TimeDelta::from_us(n) {
                            push(&mut out, Value::TimeDelta(n));
                        }
                    }
                }
            }
            // Zero, a second, an hour and a day either way: negative
            // intervals shorter than a day normalize to days=-1 plus seconds,
            // a classic source of bugs.
            let second = 1_000_000i128;
            for us in [0, second, -second, 3600 * second, -3600 * second] {
                if let Some(td) = TimeDelta::from_us(us) {
                    push(&mut out, Value::TimeDelta(td));
                }
            }
            for n in [1, -1, 30] {
                if let Some(td) = day(n) {
                    push(&mut out, Value::TimeDelta(td));
                }
            }
        }
        Some("None") => out = vec![Value::None],
        // Used in arithmetic: both numeric kinds, no text.
        Some("number") => {
            let (mut i, mut f) = (Vec::new(), Vec::new());
            ints(&mut i);
            floats(&mut f);
            for k in 0..i.len().max(f.len()) {
                if let Some(v) = i.get(k) {
                    push(&mut out, v.clone());
                }
                if let Some(v) = f.get(k) {
                    push(&mut out, v.clone());
                }
            }
        }
        None => {
            // Unannotated: mix both numeric kinds.
            let (mut i, mut f) = (Vec::new(), Vec::new());
            ints(&mut i);
            floats(&mut f);
            for k in 0..i.len().max(f.len()) {
                if let Some(v) = i.get(k) {
                    push(&mut out, v.clone());
                }
                if let Some(v) = f.get(k) {
                    push(&mut out, v.clone());
                }
            }
            // Untyped code often compares parameters with strings: only
            // strings the code compares against, not every literal.
            if lits.compared > 0 {
                let mut s = Vec::new();
                for x in &lits.strs[..lits.compared] {
                    if s.len() >= cap {
                        break;
                    }
                    push(&mut s, Value::str(x));
                }
                push(&mut s, Value::str(""));
                let keep = cap.saturating_sub(s.len().min(cap / 2));
                out.truncate(keep);
                out.extend(s);
            }
        }
        Some(_) => return None,
    }
    out.truncate(cap);
    if cap > 1 {
        sided::put(&mut out, ty, &lits.sided);
    }
    Some(out)
}

fn typed(v: &Value) -> TypedValue {
    TypedValue::of(v)
}

fn json(v: &Value) -> serde_json::Value {
    super::to_json(v)
}

thread_local! {
    /// Nesting of type alias expansion.
    static ALIAS_DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Nesting of record candidates (a record field of a record type...).
    static RECORD_DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Candidate values per field of a dataclass or NamedTuple (the default
/// first when it has one).
fn record_fields(
    class: &str,
    lits: &Literals,
    envs: &[&dyn SimEnv],
) -> Option<(RecordDef, Vec<Vec<Value>>)> {
    let (env, mut def) = envs
        .iter()
        .find_map(|e| e.enums().module_record(class).map(|d| (*e, d.clone())))?;
    if RECORD_DEPTH.with(|d| d.get()) >= 2 {
        return None;
    }
    // What only `__post_init__` gets (`InitVar`), when it runs.
    let hooked = |e: &&dyn SimEnv| e.enums().find_method(class, "__post_init__").is_some();
    if envs.iter().any(hooked) && !def.given.is_empty() {
        def.fields = std::mem::take(&mut def.given);
    }
    // A field only one version has, with a default (`py_out_param: bool =
    // False` added by the change): it keeps that default, so both versions
    // build the same object, as a constructor parameter only one version
    // takes does.
    if def.model.is_some() {
        def.fields = models::model_of(class, envs)?.as_fields();
    }
    def.fields.retain(|f| {
        matches!(f.default, FieldDefault::Required)
            || envs.iter().all(|e| {
                let record = e.enums().module_record(class);
                record.is_none_or(|d| d.takes(&f.name))
            })
    });
    RECORD_DEPTH.with(|d| d.set(d.get() + 1));
    let of_field = |f: &FieldDef| {
        let tag = f.annotation.as_deref().and_then(|a| {
            let parsed = crate::languages::python::nesting::parse_expression(a)?;
            let module = models::module_of_field(&def, &f.name).unwrap_or(&def.module);
            annotation_type(env, module, Some(parsed.expr()))
        });
        let mut values = match tag.as_deref() {
            Some(tag) => held_candidates(tag, lits, 4, envs),
            None => named::candidates_named(None, &f.name, lits, 4, envs),
        }
        // Of a type nothing is made for: a value from outside.
        .unwrap_or_else(|| vec![external_input(&f.name)]);
        if let Some(shape) = lits.attributes.get(&f.name) {
            let tag = tag.as_deref();
            values = nested::compared_first(values, shape);
            values = nested::in_front(Some(values), shape, tag, tag, &f.name, lits, envs, 4)?;
            values.truncate(4);
        }
        if let FieldDefault::Literal(l) = &f.default {
            let d = Value::from_json_lit(l);
            values.retain(|v| !v.same(&d));
            // An empty default says nothing of what the code reads in it.
            let empty = match &d {
                Value::Dict(d) => d.borrow().is_empty(),
                Value::List(l) => l.borrow().is_empty(),
                Value::None => true,
                _ => false,
            };
            let read = lits
                .attributes
                .get(&f.name)
                .is_some_and(nested::Shape::is_container);
            let at = usize::from(empty && read && !values.is_empty());
            values.insert(at, d);
            values.truncate(4);
        }
        (!values.is_empty()).then_some(values)
    };
    let per: Option<Vec<Vec<Value>>> = match def.model {
        Some(_) => {
            let made = |f: &FieldDef| {
                let read = lits.reads.contains(&f.name);
                let values = of_field(f);
                Some((
                    f.clone(),
                    models::values_of_field(env, &def, &f.name, values, read, 5)?,
                ))
            };
            let (fields, per) = def.fields.iter().filter_map(made).unzip();
            def.fields = fields;
            Some(per)
        }
        None => def.fields.iter().map(of_field).collect(),
    };
    RECORD_DEPTH.with(|d| d.set(d.get() - 1));
    Some((def, per?))
}

/// Whether an object of the dataclass is made by calling it: its class has
/// a `__post_init__`, which may set more than the fields, or fields only
/// one version has get their default.
fn made_by_call(class: &str, def: &RecordDef, envs: &[&dyn SimEnv]) -> bool {
    let hook = match def.attrs {
        true => "__attrs_post_init__",
        false => "__post_init__",
    };
    let takes = |e: &&dyn SimEnv| {
        e.enums()
            .module_record(class)
            .is_none_or(|d| def.fields.iter().all(|f| d.takes(&f.name)))
    };
    let computed = |e: &&dyn SimEnv| {
        e.enums().module_record(class).is_some_and(|d| {
            let known = |name: &str| def.fields.iter().any(|f| f.name == name);
            (d.taken().iter())
                .any(|f| !known(&f.name) && !matches!(f.default, FieldDefault::Literal(_)))
        })
    };
    if def.model.is_some() {
        return true;
    }
    def.kind == RecordKind::Dataclass
        && (envs
            .iter()
            .any(|e| e.enums().find_method(class, hook).is_some())
            || envs.iter().any(computed))
        && envs.iter().all(takes)
}

/// An object of a dataclass or NamedTuple with these field values, or, with
/// `call`, the call that makes it: `Some(true)` for one that goes on after
/// what fails in it.
fn make_record(class: &str, def: &RecordDef, values: Vec<Value>, call: Option<bool>) -> Value {
    if let Some(unfinished) = call {
        let args = match &def.model {
            Some(model) => models::arguments(model, def, values),
            None => (def.fields.iter().zip(values))
                .filter(|(f, _)| !f.no_init)
                .map(|(f, v)| (f.parameter(def.attrs), v))
                .collect(),
        };
        return Value::New(std::rc::Rc::new(crate::languages::python::value::NewVal {
            class: class.to_owned(),
            args,
            unfinished,
        }));
    }
    Value::Object(std::rc::Rc::new(Object {
        class: class.to_owned(),
        kind: match def.kind {
            RecordKind::NamedTuple => ObjectKind::NamedTuple,
            _ => ObjectKind::Dataclass,
        },
        frozen: def.frozen,
        hashed: def.hashed,
        eq: def.eq,
        order: def.order,
        fields: (def.fields.iter().filter(|f| !f.init_only))
            .map(|f| f.name.clone())
            .collect(),
        unshown: def.unshown(),
        uncompared: def.uncompared(),
        attrs: Tracked::new(
            (def.fields.iter().zip(values))
                .filter(|(f, _)| !f.init_only)
                .map(|(f, v)| (f.name.clone(), v))
                .collect(),
        ),
        unresolved: false,
        left: Default::default(),
        unknown: Default::default(),
        custom: crate::languages::python::enums::CUSTOM_DUNDERS
            .iter()
            .any(|d| def.methods.contains_key(*d)),
    }))
}

/// Instances of a dataclass or NamedTuple nested in another value: every
/// field at its first value, then one field varied at a time. (A record
/// parameter is explored field by field instead, see `explore`.)
fn record_candidates(
    class: &str,
    lits: &Literals,
    cap: usize,
    envs: &[&dyn SimEnv],
) -> Option<Vec<Value>> {
    let (def, per) = record_fields(class, lits, envs)?;
    let base: Vec<Value> = per.iter().map(|c| c[0].clone()).collect();
    let call = made_by_call(class, &def, envs).then_some(lits.unfinished);
    let mut out = vec![make_record(class, &def, base.clone(), call)];
    // One other value of each field the code reads, then a further one, then
    // the fields it does not read.
    let read = |i: usize| lits.reads.contains(&def.fields[i].name);
    let mut others: Vec<(bool, usize, usize)> = (per.iter().enumerate())
        .flat_map(|(i, c)| (1..c.len()).map(move |n| (n, i)))
        .map(|(n, i)| (!read(i), n, i))
        .collect();
    others.sort_unstable();
    for (_, n, i) in others.into_iter().take(cap.saturating_sub(1)) {
        let mut values = base.clone();
        values[i] = per[i][n].clone();
        out.push(make_record(class, &def, values, call));
    }
    Some(out)
}

/// A synthesized input: parameter, label, attribute dimensions, and for
/// `=None` parameters the dimension choosing between None and the object.
type Synthesized = (String, String, Vec<(String, usize)>, Option<usize>);

/// The dimension that chooses between the object `name` and None.
fn none_or_object(dims: &mut Vec<(String, &'static str, Vec<Value>)>, name: &str) -> usize {
    let values = vec![Value::str("object"), Value::None];
    dims.push((name.to_owned(), "field", values));
    dims.len() - 1
}

/// Makes None the second of the values made up for one input.
fn with_none(values: &mut Vec<Value>, most: usize) {
    if !values.iter().any(|v| matches!(v, Value::None)) {
        values.insert(values.len().min(1), Value::None);
        values.truncate(most);
    }
}

/// Whether the dimension `name` (`order.status`) belongs to the input `of`.
fn is_field_of(name: &str, of: &str) -> bool {
    name.split_once('.').is_some_and(|(owner, _)| owner == of)
}

/// Most attributes of a synthesized input; a function reading more is
/// skipped rather than given a partial object.
const MAX_SYNTHESIZED_ATTRS: usize = 8;

/// Attributes a function reads from a parameter (`p.x`, `getattr(p, "x")`),
/// in order of first use, and whether the parameter is used directly as a
/// value in another way (called, iterated, compared...). `None` when the
/// parameter is never used through an attribute.
fn attribute_reads(def: &StmtFunctionDef, param: &str) -> Option<Vec<String>> {
    struct Reads<'a> {
        param: &'a str,
        attrs: Vec<String>,
        reassigned: bool,
    }
    impl Visitor<'_> for Reads<'_> {
        fn visit_stmt(&mut self, stmt: &Stmt) {
            if matches!(stmt, Stmt::FunctionDef(_) | Stmt::ClassDef(_)) {
                return;
            }
            walk_stmt(self, stmt);
        }
        fn visit_expr(&mut self, expr: &Expr) {
            match expr {
                Expr::Attribute(a) if matches!(a.value.as_ref(), Expr::Name(n) if n.id.as_str() == self.param) =>
                {
                    let name = a.attr.id.to_string();
                    if !name.starts_with("__") && !self.attrs.contains(&name) {
                        self.attrs.push(name);
                    }
                    return;
                }
                Expr::Call(c) if matches!(c.func.as_ref(), Expr::Name(n) if matches!(n.id.as_str(), "getattr" | "hasattr")) => {
                    if let [Expr::Name(n), Expr::StringLiteral(s), ..] = &*c.arguments.args
                        && n.id.as_str() == self.param
                    {
                        let name = s.value.to_str().to_owned();
                        if !self.attrs.contains(&name) {
                            self.attrs.push(name);
                        }
                    }
                }
                Expr::Name(n)
                    if n.id.as_str() == self.param
                        && n.ctx == ruff_python_ast::ExprContext::Store =>
                {
                    self.reassigned = true;
                }
                _ => {}
            }
            walk_expr(self, expr);
        }
    }
    let mut r = Reads {
        param,
        attrs: Vec::new(),
        reassigned: false,
    };
    r.visit_body(&def.body);
    (!r.attrs.is_empty() && !r.reassigned).then_some(r.attrs)
}

/// A call of a method dicts have with arguments they do not take:
/// `queue.get()`, `store.get(name, as_obj=False)`.
fn no_dict_takes(method: &str, args: &ast::Arguments) -> bool {
    let starred = args.args.iter().any(Expr::is_starred_expr);
    let (least, most) = match method {
        "get" | "setdefault" => (1, 2),
        "items" | "keys" | "values" => (0, 0),
        _ => return false,
    };
    !args.keywords.is_empty() || !starred && !(least..=most).contains(&args.args.len())
}

/// Special attributes of functions, classes and objects of classes that no
/// value of a builtin type has.
const OBJECT_DUNDERS: &[&str] = &[
    "__code__",
    "__defaults__",
    "__dict__",
    "__func__",
    "__globals__",
    "__kwdefaults__",
    "__module__",
    "__mro__",
    "__name__",
    "__qualname__",
    "__signature__",
    "__wrapped__",
];

/// Method and attribute names of the builtin types exploration generates
/// (str, bytes, list, tuple, dict, set, numbers, dates): reading one of
/// them says nothing about the value being an object of another class.
const BUILTIN_ATTRS: &[&str] = &[
    "add",
    "append",
    "as_integer_ratio",
    "bit_length",
    "capitalize",
    "casefold",
    "center",
    "clear",
    "conjugate",
    "copy",
    "count",
    "date",
    "day",
    "days",
    "decode",
    "denominator",
    "difference",
    "difference_update",
    "discard",
    "encode",
    "endswith",
    "expandtabs",
    "extend",
    "find",
    "format",
    "format_map",
    "fromkeys",
    "get",
    "hex",
    "hour",
    "imag",
    "index",
    "insert",
    "intersection",
    "intersection_update",
    "is_integer",
    "isalnum",
    "isalpha",
    "isascii",
    "isdecimal",
    "isdigit",
    "isdisjoint",
    "isidentifier",
    "islower",
    "isnumeric",
    "isoformat",
    "isoweekday",
    "isprintable",
    "isspace",
    "issubset",
    "issuperset",
    "istitle",
    "isupper",
    "items",
    "join",
    "keys",
    "ljust",
    "lower",
    "lstrip",
    "maketrans",
    "microsecond",
    "microseconds",
    "minute",
    "month",
    "numerator",
    "partition",
    "pop",
    "popitem",
    "real",
    "remove",
    "removeprefix",
    "removesuffix",
    "replace",
    "reverse",
    "rfind",
    "rindex",
    "rjust",
    "rpartition",
    "rsplit",
    "rstrip",
    "second",
    "seconds",
    "setdefault",
    "sort",
    "split",
    "splitlines",
    "startswith",
    "strftime",
    "strip",
    "swapcase",
    "symmetric_difference",
    "symmetric_difference_update",
    "time",
    "timestamp",
    "title",
    "to_bytes",
    "total_seconds",
    "translate",
    "union",
    "update",
    "upper",
    "values",
    "weekday",
    "year",
    "zfill",
];

/// How a function uses a name whose type nothing declares.
#[derive(Default)]
struct ObjectUse {
    /// The name itself is called or awaited (`callback(x)`).
    called: bool,
    /// Attributes read from it that no builtin type has (`session.log`).
    foreign: Vec<String>,
    /// Attributes of it that are called or read through (`client.send(x)`,
    /// `app.config.debug`): objects or methods, not plain values.
    deep: Vec<String>,
    /// Attributes of it that are called.
    methods: Vec<String>,
}

impl ObjectUse {
    /// The name holds an object of a class the analyzed code does not show.
    fn is_object(&self) -> bool {
        self.called || !self.foreign.is_empty()
    }
}

/// Whether the call `c` calls the argument `is_it` accepts: `map(f, xs)`,
/// `sorted(xs, key=f)`, `partial(f, 1)`, `Thread(target=f)`.
fn calls_argument(c: &ast::ExprCall, is_it: &dyn Fn(&Expr) -> bool) -> bool {
    let name = match c.func.as_ref() {
        Expr::Name(n) => n.id.as_str(),
        Expr::Attribute(a) => a.attr.id.as_str(),
        _ => return false,
    };
    let at = match name {
        "map" | "filter" | "reduce" | "partial" | "submit" | "to_thread" | "starmap"
        | "run_sync" => Some(0),
        "run_in_executor" => Some(1),
        _ => None,
    };
    let keyword = match name {
        "sorted" | "min" | "max" | "sort" | "groupby" => "key",
        "Thread" | "Process" => "target",
        _ => "",
    };
    at.and_then(|i| c.arguments.args.get(i)).is_some_and(is_it)
        || c.arguments
            .keywords
            .iter()
            .any(|k| k.arg.as_ref().is_some_and(|a| a.id.as_str() == keyword) && is_it(&k.value))
}

/// Whether `stmt` makes the items of a mapping the attributes of an object
/// (`self.__dict__ = conf`, `vars(self).update(conf)`, `for k, v in
/// conf.items(): setattr(self, k, v)`): a made-up dict has none of the
/// names the code reads, a mapping from outside any of them.
fn attributes_from(stmt: &Stmt, is_it: &dyn Fn(&Expr) -> bool) -> bool {
    let called = |e: &Expr, name: &str| matches!(e, Expr::Name(n) if n.id.as_str() == name);
    let attrs = |e: &Expr| match e {
        Expr::Attribute(a) => a.attr.id.as_str() == "__dict__",
        Expr::Call(c) => called(&c.func, "vars"),
        _ => false,
    };
    match stmt {
        Stmt::Assign(a) => is_it(&a.value) && a.targets.iter().any(attrs),
        Stmt::Expr(e) => matches!(e.value.as_ref(), Expr::Call(c)
            if c.arguments.args.iter().any(is_it)
                && matches!(c.func.as_ref(), Expr::Attribute(f)
                    if f.attr.id.as_str() == "update" && attrs(&f.value))),
        Stmt::For(s) => {
            let items = matches!(s.iter.as_ref(), Expr::Call(c)
                if matches!(c.func.as_ref(), Expr::Attribute(f)
                    if f.attr.id.as_str() == "items" && is_it(&f.value)));
            let key = match s.target.as_ref() {
                Expr::Tuple(t) => t.elts.first(),
                _ => None,
            };
            let (true, Some(Expr::Name(key))) = (items, key) else {
                return false;
            };
            s.body.iter().any(|stmt| {
                matches!(stmt, Stmt::Expr(e) if matches!(e.value.as_ref(), Expr::Call(c)
                    if called(&c.func, "setattr")
                        && matches!(c.arguments.args.get(1), Some(Expr::Name(n)) if n.id == key.id)))
            })
        }
        _ => false,
    }
}

/// Whether a call is `isinstance(x, it)` or `issubclass(x, it)`.
fn type_argument(c: &ast::ExprCall, is_it: &dyn Fn(&Expr) -> bool) -> bool {
    matches!(c.func.as_ref(), Expr::Name(n) if matches!(n.id.as_str(), "isinstance" | "issubclass"))
        && c.arguments.args.get(1).is_some_and(is_it)
}

fn object_use(def: &StmtFunctionDef, param: &str) -> ObjectUse {
    struct V<'a> {
        param: &'a str,
        /// Local names that are called or read through.
        used: HashSet<&'a str>,
        out: ObjectUse,
    }
    impl V<'_> {
        /// `debug = logger.debug`, then `debug("...")`.
        fn bound(&mut self, target: &Expr, value: &Expr) {
            match (target, value) {
                (Expr::Name(n), value) if self.used.contains(n.id.as_str()) => {
                    if let Some(a) = self.attr_of_param(value)
                        && !self.out.deep.iter().any(|x| x == a)
                    {
                        self.out.deep.push(a.to_owned());
                    }
                }
                (Expr::Tuple(t), Expr::Tuple(v)) if t.elts.len() == v.elts.len() => {
                    for (t, v) in t.elts.iter().zip(&v.elts) {
                        self.bound(t, v);
                    }
                }
                _ => {}
            }
        }
        fn attr_of_param<'e>(&self, e: &'e Expr) -> Option<&'e str> {
            match e {
                Expr::Attribute(a) if matches!(a.value.as_ref(), Expr::Name(n) if n.id.as_str() == self.param) => {
                    Some(a.attr.id.as_str())
                }
                _ => None,
            }
        }
    }
    impl Visitor<'_> for V<'_> {
        fn visit_stmt(&mut self, stmt: &Stmt) {
            let is_param = |e: &Expr| matches!(e, Expr::Name(n) if n.id.as_str() == self.param);
            match stmt {
                Stmt::ClassDef(_) => return,
                // `async for x in stream`, `async with session`: no builtin
                // type goes there.
                Stmt::For(s) if s.is_async && is_param(&s.iter) => self.out.called = true,
                Stmt::With(w)
                    if w.is_async && w.items.iter().any(|i| is_param(&i.context_expr)) =>
                {
                    self.out.called = true;
                }
                _ if attributes_from(stmt, &is_param) => self.out.called = true,
                Stmt::Assign(a) => {
                    for t in &a.targets {
                        self.bound(t, &a.value);
                    }
                }
                _ => {}
            }
            walk_stmt(self, stmt);
        }
        fn visit_comprehension(&mut self, c: &ruff_python_ast::Comprehension) {
            if c.is_async && matches!(&c.iter, Expr::Name(n) if n.id.as_str() == self.param) {
                self.out.called = true;
            }
            ruff_python_ast::visitor::walk_comprehension(self, c);
        }
        fn visit_expr(&mut self, expr: &Expr) {
            let is_param = |e: &Expr| matches!(e, Expr::Name(n) if n.id.as_str() == self.param);
            match expr {
                Expr::Call(c) if is_param(c.func.as_ref()) => self.out.called = true,
                Expr::Await(a) if is_param(a.value.as_ref()) => self.out.called = true,
                Expr::Call(c) if calls_argument(c, &is_param) => self.out.called = true,
                // `json.loads(text)`: no made-up text holds what the code
                // reads from it, one from outside does.
                Expr::Call(c) if json_texts::parses(c, &is_param) => self.out.called = true,
                Expr::Call(c) if json_texts::parses(c, &|e| self.attr_of_param(e).is_some()) => {
                    let a = (c.arguments.args.first()).and_then(|e| self.attr_of_param(e));
                    self.out.deep.extend(a.map(str::to_owned));
                }
                // `isinstance(x, p)`, `isinstance(x, config.types)`: a type.
                Expr::Call(c) if type_argument(c, &is_param) => self.out.called = true,
                Expr::Call(c) if type_argument(c, &|e| self.attr_of_param(e).is_some()) => {
                    let a = (c.arguments.args.get(1)).and_then(|e| self.attr_of_param(e));
                    self.out.deep.extend(a.map(str::to_owned));
                }
                // No builtin value has a `__dict__`.
                Expr::Call(c)
                    if matches!(c.func.as_ref(), Expr::Name(n) if matches!(n.id.as_str(), "vars" | "dir"))
                        && matches!(&*c.arguments.args, [a] if is_param(a)) =>
                {
                    self.out.called = true;
                }
                // `getattr(p, name)`: which attribute of a builtin value a
                // computed name means is hardly what the code is for.
                Expr::Call(c)
                    if matches!(c.func.as_ref(), Expr::Name(n)
                        if matches!(n.id.as_str(), "getattr" | "hasattr" | "setattr" | "delattr"))
                        && matches!(&*c.arguments.args, [a, name, ..]
                            if is_param(a) && !matches!(name, Expr::StringLiteral(_))) =>
                {
                    self.out.called = true;
                }
                Expr::Call(c) => {
                    if let Some(a) = self.attr_of_param(c.func.as_ref()) {
                        self.out.methods.push(a.to_owned());
                        if !self.out.deep.iter().any(|x| x == a) {
                            self.out.deep.push(a.to_owned());
                        }
                        if no_dict_takes(a, &c.arguments)
                            && !self.out.foreign.iter().any(|x| x == a)
                        {
                            self.out.foreign.push(a.to_owned());
                        }
                    }
                }
                Expr::Attribute(outer) => {
                    if let Some(a) = self.attr_of_param(outer.value.as_ref())
                        && !self.out.deep.iter().any(|x| x == a)
                    {
                        self.out.deep.push(a.to_owned());
                    }
                    if let Some(a) = self.attr_of_param(expr)
                        && (!a.starts_with("__") || OBJECT_DUNDERS.contains(&a))
                        && !BUILTIN_ATTRS.contains(&a)
                        && !self.out.foreign.iter().any(|x| x == a)
                    {
                        self.out.foreign.push(a.to_owned());
                    }
                }
                _ => {}
            }
            walk_expr(self, expr);
        }
    }
    struct Used<'a>(HashSet<&'a str>);
    impl<'a> Visitor<'a> for Used<'a> {
        fn visit_expr(&mut self, expr: &'a Expr) {
            let through = match expr {
                Expr::Call(c) => Some(&c.func),
                Expr::Attribute(a) => Some(&a.value),
                _ => None,
            };
            if let Some(Expr::Name(n)) = through.map(|e| &**e) {
                self.0.insert(n.id.as_str());
            }
            walk_expr(self, expr);
        }
    }
    let mut used = Used(HashSet::default());
    used.visit_body(&def.body);
    let mut v = V {
        param,
        used: used.0,
        out: ObjectUse::default(),
    };
    v.visit_body(&def.body);
    v.out
}

/// Whether `e` is a call of a function named `last` (by its name or as an
/// attribute), awaited or not.
fn is_call_to(e: &Expr, last: &str) -> bool {
    match e {
        Expr::Await(a) => is_call_to(&a.value, last),
        Expr::Call(c) => match c.func.as_ref() {
            Expr::Name(n) => n.id.as_str() == last,
            Expr::Attribute(a) => a.attr.id.as_str() == last,
            _ => false,
        },
        _ => false,
    }
}

thread_local! {
    /// The last names of the functions each definition calls, by its
    /// address: for the exploration of one function, while the snapshots
    /// do not change (`calls_named`).
    static CALLED: std::cell::RefCell<HashMap<usize, HashSet<String>>> =
        std::cell::RefCell::default();
}

/// Whether `def` calls a function named `last` somewhere (see
/// [`is_call_to`]). Every round asks this for each stub of each function.
fn calls_named(def: &StmtFunctionDef, last: &str) -> bool {
    struct V(HashSet<String>);
    impl Visitor<'_> for V {
        fn visit_expr(&mut self, expr: &Expr) {
            if let Expr::Call(c) = expr {
                match c.func.as_ref() {
                    Expr::Name(n) => self.0.insert(n.id.to_string()),
                    Expr::Attribute(a) => self.0.insert(a.attr.id.to_string()),
                    _ => false,
                };
            }
            walk_expr(self, expr);
        }
    }
    CALLED.with(|c| {
        c.borrow_mut()
            .entry(std::ptr::from_ref(def) as usize)
            .or_insert_with(|| {
                let mut v = V(HashSet::default());
                v.visit_body(&def.body);
                v.0
            })
            .contains(last)
    })
}

/// How `def` uses the result of a call to `callee` (see
/// [`result_used_as_object`]): as an object (an attribute, a call, a `with`
/// block), and as a collection (see [`used_as_collection`]).
fn result_use(def: &StmtFunctionDef, callee: &str) -> (bool, bool) {
    let last = callee.rsplit('.').next().unwrap_or(callee);
    if !calls_named(def, last) {
        return (false, false);
    }
    struct V<'a> {
        last: &'a str,
        names: Vec<String>,
        object: bool,
    }
    impl Visitor<'_> for V<'_> {
        fn visit_stmt(&mut self, stmt: &Stmt) {
            match stmt {
                Stmt::Assign(a) if is_call_to(&a.value, self.last) => {
                    if let [Expr::Name(n)] = a.targets.as_slice() {
                        self.names.push(n.id.to_string());
                    }
                }
                Stmt::AnnAssign(a)
                    if a.value.as_deref().is_some_and(|v| is_call_to(v, self.last)) =>
                {
                    if let Expr::Name(n) = a.target.as_ref() {
                        self.names.push(n.id.to_string());
                    }
                }
                Stmt::With(w)
                    if w.items
                        .iter()
                        .any(|i| is_call_to(&i.context_expr, self.last)) =>
                {
                    self.object = true;
                }
                Stmt::For(s) if s.is_async && is_call_to(&s.iter, self.last) => {
                    self.object = true;
                }
                _ => {}
            }
            walk_stmt(self, stmt);
        }
        fn visit_expr(&mut self, expr: &Expr) {
            match expr {
                Expr::Attribute(a)
                    if is_call_to(&a.value, self.last)
                        && !BUILTIN_ATTRS.contains(&a.attr.id.as_str()) =>
                {
                    self.object = true;
                }
                Expr::Call(c) if is_call_to(&c.func, self.last) => self.object = true,
                _ => {}
            }
            walk_expr(self, expr);
        }
    }
    let mut v = V {
        last,
        names: Vec::new(),
        object: false,
    };
    v.visit_body(&def.body);
    let object = v.object || v.names.iter().any(|n| object_use(def, n).is_object());
    let collection = used_as_collection(def, &|e| is_call_to(e, last))
        || v.names.iter().any(|n| {
            used_as_collection(def, &|e| matches!(e, Expr::Name(x) if x.id.as_str() == n))
        });
    (object, collection)
}

/// Whether `def` loops over, indexes, unpacks, measures or awaits an
/// expression `is_it` accepts: uses a made-up number cannot stand in for.
fn used_as_collection(def: &StmtFunctionDef, is_it: &dyn Fn(&Expr) -> bool) -> bool {
    struct V<'a> {
        is_it: &'a dyn Fn(&Expr) -> bool,
        found: bool,
    }
    const READERS: &[&str] = &[
        "len",
        "iter",
        "next",
        "sorted",
        "list",
        "tuple",
        "set",
        "dict",
        "enumerate",
        "zip",
        "sum",
        "min",
        "max",
        "any",
        "all",
        "reversed",
        "map",
        "filter",
    ];
    impl Visitor<'_> for V<'_> {
        fn visit_stmt(&mut self, stmt: &Stmt) {
            match stmt {
                Stmt::For(s) if !s.is_async && (self.is_it)(&s.iter) => self.found = true,
                Stmt::Assign(a)
                    if (self.is_it)(&a.value)
                        && a.targets
                            .iter()
                            .any(|t| matches!(t, Expr::Tuple(_) | Expr::List(_))) =>
                {
                    self.found = true;
                }
                _ => {}
            }
            walk_stmt(self, stmt);
        }
        fn visit_expr(&mut self, expr: &Expr) {
            let comp = |gens: &[ruff_python_ast::Comprehension]| {
                gens.iter().any(|g| (self.is_it)(&g.iter))
            };
            let hit = match expr {
                Expr::Subscript(s) => (self.is_it)(&s.value),
                Expr::Starred(s) => (self.is_it)(&s.value),
                Expr::Await(a) => (self.is_it)(&a.value),
                Expr::ListComp(c) => comp(&c.generators),
                Expr::SetComp(c) => comp(&c.generators),
                Expr::DictComp(c) => comp(&c.generators),
                Expr::Generator(c) => comp(&c.generators),
                Expr::Call(c) => {
                    matches!(c.func.as_ref(), Expr::Name(n) if READERS.contains(&n.id.as_str()))
                        && !compares_arguments(c)
                        && c.arguments.args.iter().any(|a| (self.is_it)(a))
                }
                Expr::Compare(c) => c.ops.iter().zip(c.operands[1..].iter()).any(|(op, right)| {
                    matches!(
                        op,
                        ruff_python_ast::CmpOp::In | ruff_python_ast::CmpOp::NotIn
                    ) && (self.is_it)(right)
                }),
                _ => false,
            };
            self.found |= hit;
            walk_expr(self, expr);
        }
    }
    let mut v = V {
        is_it,
        found: false,
    };
    v.visit_body(&def.body);
    v.found
}

/// `object_use` of `param.attr`, like `infer_attribute_usage`.
fn attribute_object_use(def: &StmtFunctionDef, param: &str, attr: &str) -> ObjectUse {
    let name = format!("__ripplediff_{param}_{attr}");
    object_use(&rename_attribute(def, param, attr, &name), &name)
}

/// A copy of `def` with reads of `param.attr` written as the plain `name`.
/// The kind that the class annotating parameter `param` of `entry` declares
/// for its attribute `attr` (a plain class of the analyzed code whose body,
/// or a base's, has `attr: str`): `Some(None)` when Explore cannot generate
/// values of that kind.
fn declared_attribute_type(
    envs: &[&dyn SimEnv],
    entry: &str,
    param: &str,
    attr: &str,
    lits: &Literals,
) -> Option<Option<String>> {
    for env in envs {
        let (Some(module), Some((def, _, _))) = (env.module_of(entry), env.function(entry)) else {
            continue;
        };
        let p = &def.parameters;
        let Some(annotation) = p
            .posonlyargs
            .iter()
            .chain(p.args.iter())
            .chain(p.kwonlyargs.iter())
            .find(|pd| pd.parameter.name.id.as_str() == param)
            .and_then(|pd| pd.parameter.annotation.as_deref())
        else {
            continue;
        };
        let Some(class) = dotted(annotation).and_then(|parts| env.enums().resolve(module, &parts))
        else {
            continue;
        };
        let Some(rec) = env.enums().module_record(&class) else {
            continue;
        };
        for c in std::iter::once(class.as_str()).chain(rec.bases.iter().map(String::as_str)) {
            let Some(r) = env.enums().module_record(c) else {
                continue;
            };
            // Plain classes keep their annotations; dataclasses and
            // NamedTuples their fields' (`status: Status`).
            let Some(text) = r.annotations.get(attr).or_else(|| {
                r.fields
                    .iter()
                    .find(|f| f.name == attr)
                    .and_then(|f| f.annotation.as_ref())
            }) else {
                continue;
            };
            let tag = crate::languages::python::nesting::parse_expression(text)
                .and_then(|parsed| annotation_type(*env, &r.module, Some(parsed.expr())));
            return Some(tag.filter(|t| candidates(Some(t), lits, 1, envs).is_some()));
        }
    }
    None
}

fn rename_attribute(def: &StmtFunctionDef, param: &str, attr: &str, name: &str) -> StmtFunctionDef {
    struct Rename<'a> {
        param: &'a str,
        attr: &'a str,
        name: &'a str,
    }
    impl ruff_python_ast::visitor::transformer::Transformer for Rename<'_> {
        fn visit_expr(&self, expr: &mut Expr) {
            if let Expr::Attribute(a) = expr
                && a.attr.id.as_str() == self.attr
                && matches!(a.value.as_ref(), Expr::Name(n) if n.id.as_str() == self.param)
            {
                *expr = Expr::Name(ruff_python_ast::ExprName {
                    id: self.name.into(),
                    ctx: a.ctx,
                    range: a.range,
                    node_index: Default::default(),
                });
                return;
            }
            ruff_python_ast::visitor::transformer::walk_expr(self, expr);
        }
    }
    let mut copy = def.clone();
    let rename = Rename { param, attr, name };
    for stmt in copy.body.iter_mut() {
        ruff_python_ast::visitor::transformer::Transformer::visit_stmt(&rename, stmt);
    }
    copy
}

/// An annotation that names a class Explore has no values for (`Request`,
/// `Optional[AsyncSession]`): whether it may be None, and the class's
/// short name. Containers, unions and generated kinds are not.
fn opaque_class(ty: &str) -> Option<(bool, String)> {
    let (nullable, class) = match ty.strip_prefix("optional:") {
        Some(c) => (true, c),
        None => (false, ty),
    };
    // `Session | AsyncClient`: one of the first class.
    if let Some(json) = class.strip_prefix("union:") {
        let tags: Vec<String> = serde_json::from_str(json).ok()?;
        let (inner, label) = tags.iter().find_map(|t| opaque_class(t))?;
        return Some((nullable || inner || tags.iter().any(|t| t == "None"), label));
    }
    let class = (class
        .strip_prefix("object:")
        .or_else(|| class.strip_prefix("record:")))
    .unwrap_or(class);
    let plain = !class.is_empty()
        && !class.contains([':', '[', ']', '"', ',', ' '])
        && class.split('.').all(|p| {
            p.chars()
                .next()
                .is_some_and(|c| c.is_alphabetic() || c == '_')
        });
    plain.then(|| {
        (
            nullable,
            class.rsplit('.').next().unwrap_or(class).to_owned(),
        )
    })
}

/// Gives the made-up objects of the inputs names of their own where several
/// are named after one class (`a: Foo, b: Foo`): `<Foo>` and `<Foo@2>`. What
/// comes from one of them is then not taken for what comes from another.
fn tell_apart(dims: &mut [(String, &'static str, Vec<Value>)], synthesized: &mut [Synthesized]) {
    let mut used: BTreeMap<String, usize> = BTreeMap::new();
    for (_, label, _, _) in synthesized {
        *label = next_name(label, &mut used);
    }
    for (_, _, values) in dims {
        // Each value of an input takes the place of the others.
        let mut most = used.clone();
        for v in values {
            let mut here = used.clone();
            *v = numbered(v, &mut here);
            for (label, n) in here {
                let m = most.entry(label).or_default();
                *m = n.max(*m);
            }
        }
        used = most;
    }
}

fn next_name(label: &str, used: &mut BTreeMap<String, usize>) -> String {
    use crate::languages::python::value;
    let label = value::unnumbered(label);
    let n = used.entry(label.to_owned()).or_default();
    *n += 1;
    match *n {
        1 => label.to_owned(),
        n => format!("{label}{}{n}", value::NUMBERED),
    }
}

/// `v` with the made-up objects in it named by `next_name`.
fn numbered(v: &Value, used: &mut BTreeMap<String, usize>) -> Value {
    use crate::languages::python::value;
    let mut all = |items: &[(String, Value)]| -> Vec<(String, Value)> {
        items
            .iter()
            .map(|(k, x)| (k.clone(), numbered(x, used)))
            .collect()
    };
    match v {
        Value::Object(o) if value::is_synthesized(&o.class) => {
            let label = value::synthesized_label(&o.class);
            if label.starts_with("module-level ") {
                return v.clone();
            }
            let attrs = all(&o.attrs.borrow());
            value::synthesized_object(&next_name(label, used), attrs)
        }
        Value::New(n) => Value::New(std::rc::Rc::new(value::NewVal {
            class: n.class.clone(),
            args: all(&n.args),
            unfinished: n.unfinished,
        })),
        Value::List(l) if l.kind == value::ListKind::Plain => {
            Value::list(l.borrow().iter().map(|x| numbered(x, used)).collect())
        }
        Value::Tuple(items) => Value::tuple(items.iter().map(|x| numbered(x, used)).collect()),
        Value::Dict(d) if d.kind == value::DictKind::Plain => Value::dict(
            d.borrow()
                .iter()
                .map(|(k, x)| (k.clone(), numbered(x, used)))
                .collect(),
        ),
        v => v.clone(),
    }
}

/// An input whose class the analyzed code does not show: an object that
/// gives external values for its attributes and calls.
fn external_input(label: &str) -> Value {
    crate::languages::python::value::synthesized_object(label, Vec::new())
}

/// The values of a parameter without an annotation that Python itself
/// passes: the object a descriptor is read on (None on the class), what
/// `with` gives `__exit__`. `position` counts from the one after `self`.
fn protocol_values(entry: &str, position: usize, name: &str) -> Option<Vec<Value>> {
    let object = external_input(name);
    match (entry.rsplit('.').next()?, position) {
        ("__get__", 0) => Some(vec![object, Value::None]),
        ("__set__" | "__delete__" | "__set_name__", 0) => Some(vec![object]),
        ("__exit__" | "__aexit__", 0..=2) => Some(vec![Value::None, object]),
        ("__getattr__" | "__getattribute__" | "__setattr__" | "__delattr__", 0) => {
            Some(["name", "value", "_x", ""].map(Value::str).to_vec())
        }
        _ => None,
    }
}

/// Parameters of resolved callees that receive `param` unchanged from
/// `entry` (`helper(config)`, `helper(cfg=config)`), and of those they
/// hand it on to: their functions and parameter names, nearest first.
fn forwarded_to<'e>(
    env: &'e dyn SimEnv,
    entry: &str,
    param: &str,
) -> Vec<(String, &'e StmtFunctionDef, String)> {
    const MOST: usize = 12;
    let mut out = passed_to(env, entry, param);
    let mut at = 0;
    while at < out.len() && out.len() < MOST {
        let (symbol, _, name) = &out[at];
        let next = passed_to(env, symbol, name);
        for (symbol, def, name) in next {
            if symbol != entry && !out.iter().any(|(s, _, n)| *s == symbol && *n == name) {
                out.push((symbol, def, name));
            }
        }
        at += 1;
    }
    out
}

/// The type a function `param` is handed on to declares for it.
fn declared_by_callee(
    env: &dyn SimEnv,
    users: &[(String, &StmtFunctionDef, String)],
) -> Option<String> {
    users.iter().find_map(|(symbol, def, name)| {
        let mut all = def.parameters.iter_non_variadic_params();
        let p = all.find(|p| p.parameter.name.id.as_str() == name)?;
        let module = env.module_of(symbol).unwrap_or_default();
        telling(annotation_type(
            env,
            module,
            p.parameter.annotation.as_deref(),
        ))
    })
}

/// The functions of the analyzed code `function` passes the expression
/// `text` to as an argument (`param`, `cfg.n_cats`), with the symbol and
/// the parameter that receives it.
fn passed_to<'e>(
    env: &'e dyn SimEnv,
    function: &str,
    text: &str,
) -> Vec<(String, &'e StmtFunctionDef, String)> {
    let graph = env.flow();
    let mut out = Vec::new();
    let Some((_, _, module)) = env.function(function) else {
        return out;
    };
    for link in graph.arg_links_of(function) {
        let (Some(site), Some(target)) = (graph.nodes.get(&link.from), graph.nodes.get(&link.to))
        else {
            continue;
        };
        if target.function == function {
            continue;
        }
        let Some(slot) = link.slot.as_deref() else {
            continue;
        };
        let Some((_, span)) = site.args.iter().find(|(name, _)| name == slot) else {
            continue;
        };
        if module.source_at(span).map(str::trim) != Some(text) {
            continue;
        }
        if let Some((def, _, _)) = env.function(&target.function) {
            // `*args` holds it among others.
            let all = &def.parameters;
            let gathers = [&all.vararg, &all.kwarg];
            let one = |p: &&Option<Box<ast::Parameter>>| {
                (p.as_ref()).is_none_or(|p| p.name.id.as_str() != target.label)
            };
            if gathers.iter().all(one) {
                out.push((target.function.to_string(), def, target.label.to_string()));
            }
        }
    }
    out
}

/// A type tag for an attribute of a parameter from how the functions it
/// is passed to use it (`single_scale(net, dl, cfg.n_cats)`, where
/// `n_classes ** 2`): in the entry and in the functions the entry passes
/// the parameter to.
fn attribute_passed_usage(
    envs: &[&dyn SimEnv],
    entry: &str,
    param: &str,
    attr: &str,
) -> Option<String> {
    for env in envs {
        let mut holders: Vec<(String, String)> = vec![(entry.to_owned(), param.to_owned())];
        holders.extend(
            passed_to(*env, entry, param)
                .into_iter()
                .map(|(symbol, _, name)| (symbol, name)),
        );
        for (function, name) in holders {
            for (_, def, target) in passed_to(*env, &function, &format!("{name}.{attr}")) {
                if let Some(tag) = infer_from_usage(def, &target) {
                    return Some(tag);
                }
            }
        }
    }
    None
}

/// Whether a constructor parameter holds an object of a class the analyzed
/// code does not show: `__init__` or, for a parameter stored as
/// `self.attr = param`, a method of the class calls it or reads attributes
/// from it that no builtin type has (`self.logger.debug(...)`).
fn ctor_param_is_object(
    env: &dyn SimEnv,
    class: &str,
    init: &StmtFunctionDef,
    param: &str,
) -> bool {
    ctor_param_is_object_at(env, class, init, param, 0)
}

fn ctor_param_is_object_at(
    env: &dyn SimEnv,
    class: &str,
    init: &StmtFunctionDef,
    param: &str,
    depth: u32,
) -> bool {
    if object_use(init, param).is_object() {
        return true;
    }
    // Handed on unchanged to a constructor the analyzed code shows
    // (`super().__init__(resolver)`, `Logger(target, options)`) that uses
    // it as an object.
    if depth < 3
        && ctor_param_passed_on(env, class, init, param)
            .into_iter()
            .any(|(owner, symbol, name)| {
                env.function(&symbol).is_some_and(|(d, _, _)| {
                    ctor_param_is_object_at(env, &owner, d, &name, depth + 1)
                })
            })
    {
        return true;
    }
    let first = |d: &StmtFunctionDef| {
        let p = &d.parameters;
        p.posonlyargs
            .iter()
            .chain(p.args.iter())
            .next()
            .map(|x| x.parameter.name.id.to_string())
    };
    let Some(me) = first(init) else { return false };
    let attr = init.body.iter().find_map(|stmt| {
        // `self.a = a`, also `self.a: "Automator" = a`.
        let (target, value) = match stmt {
            Stmt::Assign(a) => match a.targets.as_slice() {
                [target] => (target, a.value.as_ref()),
                _ => return None,
            },
            Stmt::AnnAssign(a) => (a.target.as_ref(), a.value.as_deref()?),
            _ => return None,
        };
        match (target, value) {
            (Expr::Attribute(t), Expr::Name(v))
                if v.id.as_str() == param
                    && matches!(t.value.as_ref(), Expr::Name(n) if n.id.as_str() == me) =>
            {
                Some(t.attr.id.to_string())
            }
            _ => None,
        }
    });
    let (Some(attr), Some(rec)) = (attr, env.enums().module_record(class)) else {
        return false;
    };
    rec.methods.keys().any(|name| {
        let Some((symbol, _)) = env.enums().find_method(class, name) else {
            return false;
        };
        let Some((d, _, _)) = env.function(&symbol) else {
            return false;
        };
        first(d).is_some_and(|me| attribute_object_use(d, &me, &attr).is_object())
    })
}

/// What of a constructor is followed to the constructors it calls.
#[derive(Clone)]
enum Given<'a> {
    /// The parameter of this name.
    Name(&'a str),
    /// An item of its `*args`.
    Rest(&'a str, usize),
    /// An entry of its `**kwargs`.
    Key(&'a str, String),
}

/// Calls of a constructor that receive a value unchanged, with the place it
/// has there: its index or its keyword.
struct Handing<'a> {
    given: Given<'a>,
    found: Vec<(&'a Expr, Result<usize, String>)>,
}

impl<'a> Visitor<'a> for Handing<'a> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        // Nested scopes do not run with the constructor.
        if !matches!(stmt, Stmt::FunctionDef(_) | Stmt::ClassDef(_)) {
            walk_stmt(self, stmt);
        }
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        if let Expr::Call(c) = expr {
            let named = |e: &Expr, name: &str| matches!(e, Expr::Name(n) if n.id.as_str() == name);
            for (i, a) in c.arguments.args.iter().enumerate() {
                if let Expr::Starred(star) = a {
                    if let Given::Rest(name, nth) = &self.given
                        && named(&star.value, name)
                    {
                        self.found.push((&c.func, Ok(i + nth)));
                    }
                    // How many arguments a star gives is not known here.
                    break;
                }
                if matches!(&self.given, Given::Name(name) if named(a, name)) {
                    self.found.push((&c.func, Ok(i)));
                }
            }
            for k in c.arguments.keywords.iter() {
                match (&self.given, &k.arg) {
                    (Given::Name(name), Some(key)) if named(&k.value, name) => {
                        self.found.push((&c.func, Err(key.id.to_string())));
                    }
                    (Given::Key(name, key), None) if named(&k.value, name) => {
                        self.found.push((&c.func, Err(key.clone())));
                    }
                    _ => {}
                }
            }
        }
        walk_expr(self, expr);
    }
}

/// Constructors `init` hands `param` to unchanged, as a whole argument:
/// `super().__init__(..., param)`, `Base.__init__(self, param)` or
/// `Other(x, options=param)` for a class the analyzed code shows, also
/// through constructors that only pass on `*args` and `**kwargs`. Each as
/// (class owning that `__init__`, its symbol, the parameter name there).
fn ctor_param_passed_on(
    env: &dyn SimEnv,
    class: &str,
    init: &StmtFunctionDef,
    param: &str,
) -> Vec<(String, String, String)> {
    const MOST: usize = 16;
    // The class that defines this `__init__` (`class` may inherit it).
    let owner = env
        .enums()
        .find_method(class, "__init__")
        .and_then(|(s, _)| s.rsplit_once('.').map(|(o, _)| o.to_owned()))
        .unwrap_or_else(|| class.to_owned());
    let mut out = Vec::new();
    let mut todo = vec![(owner, init, Given::Name(param))];
    let mut at = 0;
    while let Some((owner, init, given)) = todo.get(at).cloned() {
        at += 1;
        let mut calls = Handing {
            given,
            found: Vec::new(),
        };
        for stmt in &init.body {
            calls.visit_stmt(stmt);
        }
        let module = env.enums().module_record(&owner).map(|r| r.module.clone());
        for (func, place) in calls.found {
            // (class whose `__init__` runs, whether `self` is an explicit argument)
            let target = match func {
                Expr::Attribute(a) if a.attr.id.as_str() == "__init__" => match a.value.as_ref() {
                    Expr::Call(s) if matches!(s.func.as_ref(), Expr::Name(n) if n.id.as_str() == "super") => {
                        env.enums()
                            .module_record(&owner)
                            .and_then(|r| r.bases.first().cloned())
                            .map(|b| (b, false))
                    }
                    other => dotted(other).and_then(|parts| {
                        let full = env.enums().resolve(module.as_deref()?, &parts)?;
                        Some((full, true))
                    }),
                },
                other => dotted(other).and_then(|parts| {
                    let full = env.enums().resolve(module.as_deref()?, &parts)?;
                    Some((full, false))
                }),
            };
            let Some((target, explicit_self)) = target else {
                continue;
            };
            if env.enums().module_record(&target).is_none() {
                continue;
            }
            let Some((symbol, _)) = env.enums().find_method(&target, "__init__") else {
                continue;
            };
            let Some((d, _, _)) = env.function(&symbol) else {
                continue;
            };
            let p = &d.parameters;
            let owner = symbol
                .rsplit_once('.')
                .map_or(target.clone(), |(o, _)| o.to_owned());
            let positional = || p.posonlyargs.iter().chain(p.args.iter());
            let (name, further) = match place {
                Ok(i) => {
                    let i = if explicit_self { i } else { i + 1 };
                    let rest = i.checked_sub(positional().count());
                    let further = (p.vararg.as_deref().zip(rest))
                        .map(|(v, nth)| Given::Rest(v.name.id.as_str(), nth));
                    (positional().nth(i), further)
                }
                Err(k) => {
                    let further =
                        (p.kwarg.as_deref()).map(|v| Given::Key(v.name.id.as_str(), k.clone()));
                    let named = |x: &&ruff_python_ast::ParameterWithDefault| {
                        x.parameter.name.id.as_str() == k
                    };
                    (positional().chain(&p.kwonlyargs).find(named), further)
                }
            };
            if let Some(x) = name {
                out.push((owner, symbol, x.parameter.name.id.to_string()));
            } else if let Some(given) = further
                && todo.len() < MOST
            {
                todo.push((owner, d, given));
            }
        }
    }
    out
}

/// The type a constructor parameter stored as `self.attr = param` is used
/// as in the class's methods (the most common answer).
fn ctor_param_usage(
    env: &dyn SimEnv,
    class: &str,
    init: &StmtFunctionDef,
    param: &str,
) -> Option<String> {
    let first = |d: &StmtFunctionDef| {
        let p = &d.parameters;
        p.posonlyargs
            .iter()
            .chain(p.args.iter())
            .next()
            .map(|x| x.parameter.name.id.to_string())
    };
    let me = first(init)?;
    let attr = init.body.iter().find_map(|stmt| match stmt {
        Stmt::Assign(a) => match (a.targets.as_slice(), a.value.as_ref()) {
            ([Expr::Attribute(t)], Expr::Name(v))
                if v.id.as_str() == param
                    && matches!(t.value.as_ref(), Expr::Name(n) if n.id.as_str() == me) =>
            {
                Some(t.attr.id.to_string())
            }
            _ => None,
        },
        _ => None,
    })?;
    let rec = env.enums().module_record(class)?;
    let mut votes: BTreeMap<String, u32> = BTreeMap::new();
    for symbol in rec.symbols_run(class) {
        if symbol.ends_with(".__init__") {
            continue;
        }
        let Some((d, _, _)) = env.function(&symbol) else {
            continue;
        };
        let Some(me) = first(d) else { continue };
        let tag = infer_attribute_usage(d, &me, &attr)
            .or_else(|| members::compared(env, &symbol, &me, Some(&attr)));
        if let Some(t) = tag {
            *votes.entry(t).or_default() += 1;
        }
    }
    votes.into_iter().max_by_key(|(_, n)| *n).map(|(t, _)| t)
}

/// The type an attribute `param.attr` is used as, like `infer_from_usage`.
fn infer_attribute_usage(def: &StmtFunctionDef, param: &str, attr: &str) -> Option<String> {
    // `graph.edges()`, also where `for e in graph.edges` reads it.
    if object_use(def, param).methods.iter().any(|a| a == attr) {
        return None;
    }
    // Rewrite `param.attr` reads as a plain name and reuse the name rules.
    let name = format!("__ripplediff_{param}_{attr}");
    infer_from_usage(&rename_attribute(def, param, attr, &name), &name)
}

/// `min(a, b)` and `max(a, b)`, which compare their arguments; with one
/// argument they iterate it.
fn compares_arguments(c: &ast::ExprCall) -> bool {
    matches!(c.func.as_ref(), Expr::Name(n) if matches!(n.id.as_str(), "min" | "max"))
        && c.arguments.args.len() > 1
}

/// The parts of `a + b + c`.
fn addends<'e>(e: &'e Expr, out: &mut Vec<&'e Expr>) {
    match e {
        Expr::BinOp(b) if b.op == Operator::Add => {
            addends(&b.left, out);
            addends(&b.right, out);
        }
        _ => out.push(e),
    }
}

/// Whether the code shows that the value is a text (`f"{x}"`, `str(x)`,
/// `", ".join(xs)`, `"%s" % x`).
fn is_text(e: &Expr) -> bool {
    match e {
        Expr::StringLiteral(_) | Expr::FString(_) => true,
        Expr::Call(c) => match c.func.as_ref() {
            Expr::Name(n) => matches!(n.id.as_str(), "str" | "repr" | "chr" | "hex" | "bin"),
            Expr::Attribute(a) => matches!(a.attr.as_str(), "join" | "format") && is_text(&a.value),
            _ => false,
        },
        Expr::BinOp(b) => match b.op {
            Operator::Add => is_text(&b.left) || is_text(&b.right),
            Operator::Mod => matches!(b.left.as_ref(), Expr::StringLiteral(_)),
            _ => false,
        },
        _ => false,
    }
}

/// Whether the code shows that the value is a number (`2`, `len(xs)`,
/// `int(x)`, `n - 1`).
fn is_number(e: &Expr) -> bool {
    match e {
        Expr::NumberLiteral(_) => true,
        Expr::UnaryOp(u) => {
            matches!(u.op, ast::UnaryOp::USub | ast::UnaryOp::UAdd) && is_number(&u.operand)
        }
        Expr::Call(c) => {
            matches!(c.func.as_ref(), Expr::Name(n) if matches!(n.id.as_str(), "len" | "int" | "float" | "round" | "abs" | "ord"))
        }
        Expr::BinOp(b) => match b.op {
            Operator::Sub | Operator::Pow | Operator::FloorDiv => {
                is_number(&b.left) || is_number(&b.right)
            }
            Operator::Add | Operator::Mult => is_number(&b.left) && is_number(&b.right),
            _ => false,
        },
        _ => false,
    }
}

/// The `for` clauses of a comprehension.
fn comprehensions(e: &Expr) -> &[ast::Comprehension] {
    match e {
        Expr::ListComp(c) => &c.generators,
        Expr::SetComp(c) => &c.generators,
        Expr::DictComp(c) => &c.generators,
        Expr::Generator(c) => &c.generators,
        _ => &[],
    }
}

/// A type tag for an unannotated parameter from how the function uses it:
/// str methods or comparisons with strings make it a str, `.get()` or
/// string subscripts a dict, `.append()` a list. `None` when unclear.
fn infer_from_usage(def: &StmtFunctionDef, param: &str) -> Option<String> {
    infer_from_usage_at(def, param, 0)
}

fn infer_from_usage_at(def: &StmtFunctionDef, param: &str, depth: u32) -> Option<String> {
    struct Votes<'a> {
        param: &'a str,
        str_: u32,
        bytes_: u32,
        dict: u32,
        list: u32,
        /// Arithmetic with numbers (`p ** 2`, `p - 1`, `range(p)`, `p > 0`).
        num: u32,
        /// Taken only as a whole number (`range(p)`, `text[:p]`).
        whole: bool,
        /// Methods only dates have (`p.strftime(f)`, `p.replace(day=1)`).
        date: u32,
        /// Names its items are bound to (`for x in p`, `[f(x) for x in p]`).
        items: Vec<String>,
        /// Types `isinstance(p, ...)` checks for, as type tags.
        checked: Vec<String>,
        /// Inside the body of a `try` that catches `TypeError`: the code
        /// expects values the statement cannot take (`try: a, b = p`
        /// `except TypeError: ...` takes a number too).
        guarded: u32,
    }
    /// The type tag of a type `isinstance` checks for; `None` for a class
    /// Explore does not generate values of (one of the analyzed code).
    fn checked_type(e: &Expr) -> Option<&'static str> {
        let name = match e {
            Expr::Name(n) => n.id.as_str(),
            Expr::Attribute(a) => a.attr.id.as_str(),
            _ => return None,
        };
        Some(match name {
            "str" => "str",
            "bytes" | "bytearray" => "bytes",
            "int" | "Integral" => "int",
            "float" | "Real" | "Number" => "float",
            "bool" => "bool",
            "dict" | "Mapping" | "MutableMapping" => r#"dict:["str","str"]"#,
            "list" | "tuple" | "set" | "frozenset" | "Sequence" | "MutableSequence"
            | "Iterable" | "Collection" => "list:str",
            _ => return None,
        })
    }
    impl Visitor<'_> for Votes<'_> {
        fn visit_expr(&mut self, expr: &Expr) {
            let is_param = |e: &Expr| matches!(e, Expr::Name(n) if n.id.as_str() == self.param);
            match expr {
                // `isinstance(p, str)`, `isinstance(p, (list, tuple))`:
                // values of each type checked, so that every branch runs.
                Expr::Call(c)
                    if matches!(c.func.as_ref(), Expr::Name(n) if n.id.as_str() == "isinstance")
                        && c.arguments.args.first().is_some_and(&is_param) =>
                {
                    let types: Vec<&Expr> = match c.arguments.args.get(1) {
                        Some(Expr::Tuple(t)) => t.elts.iter().collect(),
                        Some(e) => vec![e],
                        None => Vec::new(),
                    };
                    for t in types.into_iter().filter_map(checked_type) {
                        if !self.checked.iter().any(|x| x == t) {
                            self.checked.push(t.to_owned());
                        }
                    }
                }
                // `Path(p)`, `open(p)`: a path, given as text; `urlsplit(p)`,
                // `urlparse(p)`: a URL.
                Expr::Call(c)
                    if c.arguments.args.first().is_some_and(&is_param)
                        && match c.func.as_ref() {
                            Expr::Name(n) => matches!(
                                n.id.as_str(),
                                "Path"
                                    | "PurePath"
                                    | "PurePosixPath"
                                    | "open"
                                    | "urlsplit"
                                    | "urlparse"
                            ),
                            Expr::Attribute(a) => {
                                matches!(
                                    a.attr.id.as_str(),
                                    "Path" | "PurePath" | "fspath" | "urlsplit" | "urlparse"
                                )
                            }
                            _ => false,
                        } =>
                {
                    self.str_ += 2;
                }
                Expr::Call(c) => {
                    // `range(p)`, `range(0, p)`: an int.
                    if matches!(c.func.as_ref(), Expr::Name(n) if n.id.as_str() == "range")
                        && c.arguments.args.iter().any(&is_param)
                    {
                        self.num += 2;
                        self.whole = true;
                    }
                    // `len(p)`, `sorted(p)`, `list(p)`, `sum(p)`: a container.
                    if matches!(c.func.as_ref(), Expr::Name(n) if matches!(n.id.as_str(), "len" | "sorted" | "list" | "tuple" | "sum" | "min" | "max" | "enumerate" | "reversed" | "set" | "any" | "all"))
                        && !compares_arguments(c)
                        && c.arguments.args.first().is_some_and(&is_param)
                    {
                        self.list += 1;
                    }
                    // `min(p, 10)`, `max(low, p)`: compared, a number unless
                    // the other one is a text.
                    if compares_arguments(c) && c.arguments.args.iter().any(&is_param) {
                        if (c.arguments.args.iter()).any(|a| matches!(a, Expr::StringLiteral(_))) {
                            self.str_ += 1;
                        } else {
                            self.num += 1;
                        }
                    }
                    // `zip(p, q)`, `map(f, p)`, `filter(f, p)`: iterated.
                    if matches!(c.func.as_ref(), Expr::Name(n) if matches!(n.id.as_str(), "zip" | "map" | "filter" | "iter"))
                        && c.arguments.args.iter().skip(usize::from(matches!(c.func.as_ref(), Expr::Name(n) if matches!(n.id.as_str(), "map" | "filter")))).any(&is_param)
                    {
                        self.list += 1;
                    }
                    // `", ".join(p)`: a sequence of texts.
                    if let Expr::Attribute(a) = c.func.as_ref()
                        && a.attr.id.as_str() == "join"
                        && matches!(a.value.as_ref(), Expr::StringLiteral(_))
                        && c.arguments.args.first().is_some_and(&is_param)
                    {
                        self.list += 2;
                    }
                    // `getattr(x, p)`, `os.getenv(p)`, `import_module(p)`,
                    // `ord(p)`: a text.
                    let given = |at: usize| c.arguments.args.get(at).is_some_and(&is_param);
                    let text = match c.func.as_ref() {
                        Expr::Name(n) => match n.id.as_str() {
                            "getattr" | "hasattr" | "setattr" | "delattr" => given(1),
                            "ord" | "__import__" | "import_module" => given(0),
                            _ => false,
                        },
                        Expr::Attribute(a) => match (a.value.as_ref(), a.attr.as_str()) {
                            (Expr::Name(m), "getenv") => m.id == "os" && given(0),
                            (Expr::Name(m), "import_module") => m.id == "importlib" && given(0),
                            _ => false,
                        },
                        _ => false,
                    };
                    self.str_ += 2 * u32::from(text);
                    // `f(**p)`: a mapping.
                    if c.arguments
                        .keywords
                        .iter()
                        .any(|k| k.arg.is_none() && is_param(&k.value))
                    {
                        self.dict += 2;
                    }
                    // `os.path.join(root, p)`, `os.path.exists(p)`,
                    // `re.match(pattern, p)`: a path or a text.
                    if let Expr::Attribute(a) = c.func.as_ref()
                        && c.arguments.args.iter().any(&is_param)
                    {
                        let module = match a.value.as_ref() {
                            Expr::Name(n) => Some(n.id.as_str()),
                            Expr::Attribute(inner) => Some(inner.attr.id.as_str()),
                            _ => None,
                        };
                        let text_call = match module {
                            Some("path" | "osp" | "op") => matches!(
                                a.attr.id.as_str(),
                                "join"
                                    | "exists"
                                    | "isfile"
                                    | "isdir"
                                    | "basename"
                                    | "dirname"
                                    | "splitext"
                                    | "split"
                                    | "abspath"
                                    | "normpath"
                                    | "expanduser"
                                    | "realpath"
                                    | "isabs"
                                    | "relpath"
                            ),
                            Some("re") => {
                                matches!(
                                    a.attr.id.as_str(),
                                    "match" | "search" | "fullmatch" | "findall" | "finditer"
                                ) && c.arguments.args.len() >= 2
                                    && is_param(&c.arguments.args[1])
                            }
                            _ => false,
                        };
                        // `ID_RE.match(p)`, `pattern.sub("", p)`: methods
                        // of a compiled pattern take the text.
                        let pattern_call = match a.attr.id.as_str() {
                            "match" | "search" | "fullmatch" | "findall" | "finditer" => {
                                c.arguments.args.first().is_some_and(&is_param)
                            }
                            "sub" | "subn" => c.arguments.args.get(1).is_some_and(&is_param),
                            _ => false,
                        } && !is_param(&a.value)
                            && module != Some("re");
                        // `when.strftime(p)`, `text.startswith(p)`: what
                        // these methods take is text.
                        let args = &c.arguments.args;
                        let taken = match a.attr.id.as_str() {
                            "strftime" | "startswith" | "endswith" | "removeprefix"
                            | "removesuffix" | "partition" | "rpartition" | "encode" | "decode" => {
                                1
                            }
                            "strptime" => 2,
                            "replace" if args.len() > 1 => 2,
                            _ => 0,
                        };
                        let taken = !is_param(&a.value) && args.iter().take(taken).any(&is_param);
                        if text_call || pattern_call || taken {
                            self.str_ += 2;
                        }
                    }
                    // `p.strip()`, and `p[:20].ljust(20)`: a part of a text
                    // is one, too.
                    let part = |e: &Expr| {
                        matches!(e, Expr::Subscript(s)
                            if is_param(&s.value) && s.slice.is_slice_expr())
                    };
                    if let Expr::Attribute(a) = c.func.as_ref()
                        && (is_param(&a.value) || part(&a.value))
                    {
                        let keywords = &c.arguments.keywords;
                        let of_date = |k: &ast::Keyword| {
                            k.arg.as_ref().is_some_and(|k| {
                                matches!(
                                    k.id.as_str(),
                                    "year"
                                        | "month"
                                        | "day"
                                        | "hour"
                                        | "minute"
                                        | "second"
                                        | "microsecond"
                                        | "tzinfo"
                                )
                            })
                        };
                        match a.attr.id.as_str() {
                            "strftime" | "isoweekday" | "isocalendar" | "toordinal"
                            | "timetuple" | "utctimetuple" | "astimezone" => self.date += 2,
                            "weekday" | "isoformat" | "timestamp" | "date"
                                if c.arguments.args.is_empty() =>
                            {
                                self.date += 1
                            }
                            "replace" if !keywords.is_empty() && keywords.iter().all(of_date) => {
                                self.date += 2
                            }
                            "split" | "rsplit" | "strip" | "lstrip" | "rstrip" | "lower"
                            | "upper" | "startswith" | "endswith" | "find" | "rfind"
                            | "replace" | "partition" | "rpartition" | "isdigit" | "isalpha"
                            | "encode" | "format" | "join" | "splitlines" | "title"
                            | "casefold" | "removeprefix" | "removesuffix" | "zfill" | "ljust"
                            | "rjust" | "center" | "capitalize" | "swapcase" | "isalnum"
                            | "isspace" | "isupper" | "islower" | "isnumeric" | "isdecimal"
                            | "isidentifier" | "expandtabs" => self.str_ += 2,
                            name if no_dict_takes(name, &c.arguments) => {}
                            "get" | "items" | "keys" | "values" | "setdefault" | "update" => {
                                self.dict += 2
                            }
                            "append" | "extend" | "insert" | "sort" => self.list += 2,
                            // Only bytes have `decode` among the builtin types.
                            "decode" | "hex" => self.bytes_ += 5,
                            _ => {}
                        }
                    }
                }
                // `[f(x) for x in p]`: iterated.
                Expr::ListComp(_) | Expr::SetComp(_) | Expr::DictComp(_) | Expr::Generator(_)
                    if comprehensions(expr).iter().any(|g| is_param(&g.iter)) =>
                {
                    self.list += 2;
                    for g in comprehensions(expr).iter().filter(|g| is_param(&g.iter)) {
                        if let Expr::Name(n) = &g.target {
                            self.items.push(n.id.to_string());
                        }
                    }
                }
                // `f(*p)`: a sequence.
                Expr::Starred(s) if is_param(&s.value) => self.list += 1,
                Expr::YieldFrom(y) if is_param(&y.value) => self.list += 1,
                Expr::Subscript(s) if is_param(&s.value) => {
                    match s.slice.as_ref() {
                        Expr::StringLiteral(_) => self.dict += 1,
                        // `p[0]`, `p[1:]`, `p[i]`: a sequence.
                        Expr::NumberLiteral(_) | Expr::Slice(_) | Expr::UnaryOp(_) => {
                            self.list += 1
                        }
                        _ => {}
                    }
                }
                Expr::Slice(s)
                    if [&s.lower, &s.upper, &s.step]
                        .iter()
                        .any(|e| e.as_deref().is_some_and(&is_param)) =>
                {
                    self.num += 2;
                    self.whole = true;
                }
                Expr::Compare(c) => {
                    let operands: Vec<&Expr> = c.operands.iter().collect();
                    if operands.iter().any(|e| is_param(e)) && operands.iter().any(|e| is_text(e)) {
                        self.str_ += 1;
                    }
                    // `p in ("a", "b")`: one of the items.
                    if let [ast::CmpOp::In | ast::CmpOp::NotIn] = c.ops.as_ref()
                        && is_param(operands[0])
                        && let Expr::Tuple(ast::ExprTuple { elts, .. })
                        | Expr::List(ast::ExprList { elts, .. })
                        | Expr::Set(ast::ExprSet { elts, .. }) = operands[1]
                        && !elts.is_empty()
                    {
                        self.str_ += u32::from(elts.iter().all(is_text));
                        self.num += u32::from(elts.iter().all(is_number));
                    }
                    if operands.iter().any(|e| is_param(e))
                        && operands.iter().any(|e| matches!(e, Expr::BytesLiteral(_)))
                    {
                        self.bytes_ += 3;
                    }
                    // `p > 0`, `p <= 10`: a number.
                    if c.operands.len() == 2
                        && matches!(
                            c.ops.first(),
                            Some(
                                ruff_python_ast::CmpOp::Lt
                                    | ruff_python_ast::CmpOp::LtE
                                    | ruff_python_ast::CmpOp::Gt
                                    | ruff_python_ast::CmpOp::GtE
                            )
                        )
                        && operands.iter().any(|e| is_param(e))
                        && operands.iter().any(|e| is_number(e))
                    {
                        self.num += 1;
                    }
                    // `x in p`: p is a container.
                    if c.operands.len() == 2
                        && matches!(
                            c.ops.first(),
                            Some(ruff_python_ast::CmpOp::In | ruff_python_ast::CmpOp::NotIn)
                        )
                        && is_param(&c.operands[1])
                    {
                        self.list += 1;
                    }
                }
                // `p ** 2`, `p - 1`, `10 / p`, `p + 1`: a number (text and
                // sequences take none of these with a number).
                Expr::BinOp(b)
                    if matches!(
                        b.op,
                        Operator::Pow
                            | Operator::Sub
                            | Operator::Div
                            | Operator::FloorDiv
                            | Operator::Mod
                            | Operator::Add
                    ) && ((is_param(&b.left) && is_number(&b.right))
                        || (is_param(&b.right) && is_number(&b.left))) =>
                {
                    self.num += 2;
                }
                Expr::UnaryOp(u)
                    if matches!(u.op, ast::UnaryOp::USub | ast::UnaryOp::UAdd)
                        && is_param(&u.operand) =>
                {
                    self.num += 1;
                }
                // `p + "..."`, `a + "-" + p`: a str.
                Expr::BinOp(b) if b.op == Operator::Add => {
                    let mut parts = Vec::new();
                    addends(expr, &mut parts);
                    if parts.iter().any(|e| is_param(e)) {
                        self.str_ += u32::from(parts.iter().any(|e| is_text(e)));
                    }
                    for e in parts {
                        self.visit_expr(e);
                    }
                    return;
                }
                _ => {}
            }
            walk_expr(self, expr);
        }
        fn visit_stmt(&mut self, stmt: &Stmt) {
            // `for x in p`: iterated.
            if let Stmt::For(f) = stmt
                && matches!(f.iter.as_ref(), Expr::Name(n) if n.id.as_str() == self.param)
            {
                self.list += 2;
                if let Expr::Name(n) = f.target.as_ref() {
                    self.items.push(n.id.to_string());
                }
            }
            // `for i, c in zip(ids, p)`, `for k, c in enumerate(p)`: the
            // name at its position takes its items.
            if let Stmt::For(f) = stmt
                && let Expr::Call(c) = f.iter.as_ref()
                && let Expr::Name(func) = c.func.as_ref()
                && matches!(func.id.as_str(), "zip" | "enumerate")
                && let Expr::Tuple(t) = f.target.as_ref()
            {
                let shift = usize::from(func.id.as_str() == "enumerate");
                for (k, arg) in c.arguments.args.iter().enumerate() {
                    if matches!(arg, Expr::Name(n) if n.id.as_str() == self.param)
                        && let Some(Expr::Name(n)) = t.elts.get(k + shift)
                    {
                        self.items.push(n.id.to_string());
                    }
                }
            }
            if let Stmt::Try(t) = stmt
                && t.handlers.iter().any(catches_type_error)
            {
                self.guarded += 1;
                self.visit_body(&t.body);
                self.guarded -= 1;
                for h in &t.handlers {
                    self.visit_except_handler(h);
                }
                self.visit_body(&t.orelse);
                self.visit_body(&t.finalbody);
                return;
            }
            // `p += 1`, `p += "."`.
            if let Stmt::AugAssign(a) = stmt
                && matches!(a.target.as_ref(), Expr::Name(n) if n.id.as_str() == self.param)
            {
                self.num += 2 * u32::from(is_number(&a.value));
                self.str_ += u32::from(a.op == Operator::Add && is_text(&a.value));
            }
            // `a, b = p`: unpacked.
            if let Stmt::Assign(a) = stmt
                && self.guarded == 0
                && matches!(a.value.as_ref(), Expr::Name(n) if n.id.as_str() == self.param)
                && a.targets
                    .iter()
                    .any(|t| matches!(t, Expr::Tuple(_) | Expr::List(_)))
            {
                self.list += 1;
                for t in &a.targets {
                    if let Expr::Tuple(ast::ExprTuple { elts, .. })
                    | Expr::List(ast::ExprList { elts, .. }) = t
                    {
                        self.items.extend(elts.iter().filter_map(|e| match e {
                            Expr::Name(n) => Some(n.id.to_string()),
                            _ => None,
                        }));
                    }
                }
            }
            walk_stmt(self, stmt);
        }
    }
    let mut v = Votes {
        param,
        str_: 0,
        bytes_: 0,
        dict: 0,
        list: 0,
        num: 0,
        whole: false,
        date: 0,
        items: Vec::new(),
        checked: Vec::new(),
        guarded: 0,
    };
    v.visit_body(&def.body);
    match v.checked.len() {
        0 => {}
        1 => return v.checked.pop(),
        _ => return Some(format!("union:{}", serde_json::to_string(&v.checked).ok()?)),
    }
    let best = v.str_.max(v.dict).max(v.list);
    if v.date > 0 && v.date >= best.max(v.num).max(v.bytes_) {
        return Some("datetime".into());
    }
    // Items used in a way that says their kind (`for c in p: x, y = c`).
    let items = || {
        let item = (depth < 2)
            .then(|| {
                v.items
                    .iter()
                    .find_map(|n| infer_from_usage_at(def, n, depth + 1))
            })
            .flatten()
            .filter(|t| !t.starts_with("union:"));
        Some(format!("list:{}", item.as_deref().unwrap_or("str")))
    };
    if v.num > 0 && v.num > best && v.bytes_ == 0 {
        Some(if v.whole { "int" } else { "number" }.into())
    } else if v.bytes_ > 0 && v.bytes_ >= best {
        // `p.decode()` and `p == b"..."` beat the methods str shares.
        Some("bytes".into())
    } else if best == 0 {
        None
    } else if best == v.str_ && v.str_ > v.dict && v.str_ > v.list {
        Some("str".into())
    } else if best == v.dict && v.dict > v.list {
        Some(r#"dict:["str","str"]"#.into())
    } else if best == v.list {
        items()
    } else {
        None
    }
}

fn case_result(s: &crate::model::SideRun) -> CaseResult {
    CaseResult {
        status: s.status,
        result: s.result.clone(),
        reason: s.reason.clone(),
    }
}

/// Explore `entry`. `fixed_stubs` are stub values to keep (for example from
/// saved scenarios); other boundary calls are explored as dimensions.
pub fn explore(
    before: &dyn SimEnv,
    after: &dyn SimEnv,
    entry: &str,
    fixed_stubs: &BTreeMap<String, Value>,
    max_cases: usize,
) -> Result<Exploration> {
    explore_with_inputs(
        before,
        after,
        entry,
        fixed_stubs,
        max_cases,
        &[],
        None,
        None,
    )
}

/// [`explore`] with the repository's own inputs for the entry's parameters
/// tried first (see [`samples`]).
pub fn explore_with_samples(
    before: &dyn SimEnv,
    after: &dyn SimEnv,
    entry: &str,
    fixed_stubs: &BTreeMap<String, Value>,
    max_cases: usize,
    samples: Option<&BTreeMap<String, Vec<Value>>>,
) -> Result<Exploration> {
    explore_with_inputs(
        before,
        after,
        entry,
        fixed_stubs,
        max_cases,
        &[],
        samples,
        None,
    )
}

/// [`explore`] with inputs to try first. With `changed`, an entry whose run
/// is the same code in both versions is skipped.
#[allow(clippy::too_many_arguments)]
pub(crate) fn explore_with_inputs(
    before: &dyn SimEnv,
    after: &dyn SimEnv,
    entry: &str,
    fixed_stubs: &BTreeMap<String, Value>,
    max_cases: usize,
    preferred: &[Inputs],
    samples: Option<&BTreeMap<String, Vec<Value>>>,
    changed: Option<&super::funcs::ChangedMembers>,
) -> Result<Exploration> {
    // Each case's runs are guarded on their own; this catches a panic in
    // choosing the inputs, so one entry point cannot end the analysis.
    ALIAS_DEPTH.with(|d| d.set(0));
    RECORD_DEPTH.with(|d| d.set(0));
    let explored = super::guard::guarded(|| {
        explore_unguarded(
            before,
            after,
            entry,
            fixed_stubs,
            max_cases,
            preferred,
            samples,
            changed,
        )
    });
    match explored {
        // An input Explore made that cannot be read back.
        Ok(Err(e)) if e.is::<crate::error::InputError>() => Ok(Exploration::skipped(
            entry,
            super::guard::internal_error(&e.to_string()),
        )),
        Ok(exploration) => exploration,
        Err(message) => Ok(Exploration::skipped(
            entry,
            super::guard::internal_error(&message),
        )),
    }
}

#[allow(clippy::too_many_arguments)]
fn explore_unguarded(
    before: &dyn SimEnv,
    after: &dyn SimEnv,
    entry: &str,
    fixed_stubs: &BTreeMap<String, Value>,
    max_cases: usize,
    preferred: &[Inputs],
    samples: Option<&BTreeMap<String, Vec<Value>>>,
    changed: Option<&super::funcs::ChangedMembers>,
) -> Result<Exploration> {
    CALLED.with(|c| c.borrow_mut().clear());
    // New code has no old version: run the new one alone, and say what
    // it raises rather than how it changed.
    if before.function(entry).is_none() && after.function(entry).is_some() {
        let mut exploration = explore_unguarded(
            after,
            after,
            entry,
            fixed_stubs,
            max_cases,
            preferred,
            samples,
            None,
        )?;
        if exploration.skipped.is_none() {
            exploration.new_code = true;
            exploration.notes = new_code_notes(&exploration);
            exploration.suspects = broken::suspects(&exploration, after);
            ran::note(&mut exploration, before, after, changed);
        }
        return Ok(exploration);
    }
    let options = ExploreOptions {
        fixed_stubs,
        max_cases,
        preferred,
        samples,
        made_by: &[],
        changed,
        answer_rest: None,
        trial: false,
        untyped_as_objects: false,
        any_inputs: false,
        stand_ins: false,
        unfinished: false,
        receiver: None,
        keys: None,
        places: None,
        refused: None,
        apart: false,
        towards: None,
        handed: None,
    };
    SPENT.with(|s| s.set(0));
    reach::note_variables("", &BTreeMap::new(), &BTreeMap::new());
    // A method of a base class that only a subclass gives changed code to.
    let heir = changed.and_then(|c| {
        let Some(MethodKind::Instance(class)) = method_kind(after, entry) else {
            return None;
        };
        let class = concrete_receiver(&class, entry, &[after, before]).unwrap_or(class);
        c.subclass_running(&class, entry, [before, after])
    });
    let on_heir = match &heir {
        Some(heir) => {
            let on_heir = explore_rounds(
                before,
                after,
                entry,
                &ExploreOptions {
                    receiver: Some(heir),
                    ..options
                },
            )?;
            // One that cannot be built says nothing.
            (on_heir.same_code || unbuilt(&on_heir) * 2 < on_heir.cases.len()).then_some(on_heir)
        }
        None => None,
    };
    let mut best = match on_heir {
        Some(on_heir) => on_heir,
        None => {
            SPENT.with(|s| s.set(0));
            explore_rounds(before, after, entry, &options)?
        }
    };
    // Callers leave out what a decorator gives.
    let handed = handed::parameters(&best, [before, after]);
    let options = ExploreOptions {
        handed: Some(&handed),
        ..options
    };
    if !handed.is_empty() {
        SPENT.with(|s| s.set(0));
        best = explore_rounds(before, after, entry, &options)?;
    }
    reach::the_change(before, after, &mut best, &options)?;
    reach::past_failures(before, after, &mut best, &options)?;
    call_returned_functions(before, after, &mut best, &options)?;
    name_outside_changes(&mut best);
    doubt_repeated_calls(&mut best);
    note_hidden(&mut best);
    ran::note(&mut best, before, after, changed);
    best.suspects = broken::suspects(&best, after);
    Ok(best)
}

/// What either version lists, that of the first one before.
fn of_both(before: &[String], after: &[String]) -> Vec<String> {
    let new = after.iter().filter(|x| !before.contains(x));
    before.iter().chain(new).cloned().collect()
}

/// A version that asks outside code once more (`print(find())` before
/// `return find()`) differs from the other one in the cases that give the
/// two calls different answers. That they do is made up, unless the answer
/// to the first call is why the second one is made (a retry).
fn doubt_repeated_calls(e: &mut Exploration) {
    use crate::languages::python::eval::family_of;
    let yes = |v: &crate::model::TypedValue| *v == typed(&Value::Bool(true));
    let mut doubted = Vec::new();
    for (i, c) in e.cases.iter().enumerate() {
        if c.confidence.is_none_or(|level| level == Confidence::Low) {
            continue;
        }
        let other_answer = |key: &String| {
            let (answer, family) = (yes(c.stubs.get(key)?), family_of(key));
            (c.stubs.iter())
                .filter(|(k, v)| *k != key && k.starts_with('?') && yes(v) != answer)
                .find(|(k, _)| k.len().abs_diff(key.len()) < 8 && family_of(k) == family)
                .map(|(k, _)| (k, answer))
        };
        let made_up = |key: &String| {
            other_answer(key).is_some_and(|(earlier, answer)| {
                (e.cases.iter()).any(|c| {
                    c.stubs.contains_key(key)
                        && (c.stubs.get(earlier)).is_some_and(|v| yes(v) == answer)
                })
            })
        };
        if c.asked_by_one.iter().any(made_up) {
            doubted.push(i);
        }
    }
    for i in doubted {
        e.cases[i].confidence = Some(Confidence::Low);
        e.cases[i].confidence_reason = Some(
            "the versions make a call outside the repository another number of times, and the case gives these calls different results"
                .to_owned(),
        );
    }
}

/// The cases left unknown only because the versions use outside code
/// differently say so instead. While the rounds of an entry are compared
/// they count as unknown: a round that settles them says more.
fn name_outside_changes(e: &mut Exploration) {
    for c in &mut e.cases {
        // They gave the same, and did something else outside on the way.
        if let Some(what) = c.other_deeds.take() {
            c.outside_changed = true;
            c.difference = Some(what);
            if std::mem::take(&mut c.same_error) {
                e.counts.same_error -= 1;
            } else {
                e.counts.same -= 1;
            }
            e.counts.outside_changed += 1;
            e.counts.external += u32::from(!c.external);
            c.external = true;
            continue;
        }
        if !c.outside_changed {
            continue;
        }
        c.unknown = false;
        c.unknown_reason = None;
        c.external = true;
        e.counts.unknown -= 1;
        e.counts.outside_changed += 1;
        e.counts.external += 1;
    }
}

/// Whether `name` is a call that reads the clock or the machine: it gets
/// made-up values like any other boundary.
fn reads_machine(name: &str) -> bool {
    CLOCK_CALLS.contains(&name) || ENVIRONMENT_CALLS.iter().any(|(n, _)| *n == name)
}

/// The names that held up a run (in the order it came to them), and whether
/// a next round is to give values for them right away. What a function of
/// the analyzed code gives may only be unknown for the question before it
/// (`tail(text)` after `",".join(os.listdir())`): it runs once that is
/// answered, and a made-up result would hide what the change does in it.
fn to_answer(names: &[String]) -> impl Iterator<Item = (&String, bool)> {
    let first = names.iter().position(|n| n.starts_with('?'));
    let asked = first.unwrap_or(names.len());
    (names.iter().enumerate())
        .map(move |(i, n)| (n, i < asked || n.starts_with('?') || reads_machine(n)))
}

/// Whether a round can give a value for what held up a case of an earlier
/// one.
fn can_give(before: &dyn SimEnv, after: &dyn SimEnv, entry: &str, name: &str) -> bool {
    name != entry
        // `__init__` and other dunders shape objects: a stub would leave
        // them half-built. A question about one (`?'x' in k.__dict__`) does not.
        && (name.starts_with('?')
            || !name.rsplit('.').next().is_some_and(|n| n.starts_with("__")))
        // A question about an external value, or a function the change left
        // alone. A call outside the analyzed code gets no made-up value: it
        // stays external, apart from the clock and the machine, read where
        // the first round did not see it (a constructor).
        && (name.starts_with('?') || reads_machine(name) || unchanged(before, after, name))
}

/// Starts the note of [`note_hidden`].
pub const HIDDEN_CHANGE: &str = "a stub gave the result of a function the change reaches, so what the change does there is not seen, in";

/// Says which functions the change reaches a stub stood in for in cases
/// that found no difference: what the change does there is not in them.
fn note_hidden(e: &mut Exploration) {
    const NAMED: usize = 3;
    let quiet = |c: &&ExploreCase| {
        !(c.unknown || c.output_changed || c.branch_changed || c.error_changed)
            && !c.hidden.is_empty()
    };
    let hidden: BTreeSet<&str> = e
        .cases
        .iter()
        .filter(quiet)
        .flat_map(|c| c.hidden.iter().map(String::as_str))
        .collect();
    if hidden.is_empty() {
        return;
    }
    let mut names = Vec::from_iter(hidden.iter().take(NAMED).copied()).join(", ");
    if hidden.len() > NAMED {
        names.push_str(&format!(", {} more", hidden.len() - NAMED));
    }
    let note = format!(
        "{HIDDEN_CHANGE} {} of the cases without a difference ({names})",
        e.cases.iter().filter(quiet).count()
    );
    e.notes.push(note);
}

/// The rule that leaves a case unknown when both versions returned a
/// function whose code changed.
const RETURNED_FUNCTIONS: &str =
    "the returned values hold functions whose behavior cannot be compared";

/// Whether that rule left the case unknown. Its reason goes on with what
/// stands in the way (`(m.make.run changed)`).
fn gives_functions(c: &ExploreCase) -> bool {
    c.unknown_reason
        .as_deref()
        .is_some_and(|r| r.starts_with(RETURNED_FUNCTIONS))
}

/// Cases that are unknown because both versions returned a function of
/// the analyzed code whose code changed (a factory or a decorator and the
/// function it makes): explore that function, each of its cases first
/// running one of these cases and calling what it returned with the
/// function's own generated inputs. The cases that settle take the place
/// of the unknown ones. Two levels: a decorator factory gives a decorator,
/// which gives the wrapper.
fn call_returned_functions(
    before: &dyn SimEnv,
    after: &dyn SimEnv,
    best: &mut Exploration,
    options: &ExploreOptions<'_>,
) -> Result<()> {
    for _ in 0..2 {
        // Unknown cases by the function both versions returned.
        let mut by_function: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (i, c) in best.cases.iter().enumerate() {
            if !gives_functions(c) || c.scenario.is_none() {
                continue;
            }
            let returned = |r: &CaseResult| {
                r.result
                    .as_ref()
                    .filter(|t| t.ty == "function")
                    .and_then(|t| t.symbol.clone())
            };
            if let (Some(b), Some(a)) = (returned(&c.before), returned(&c.after))
                && a == b
                && before.function(&a).is_some()
                && after.function(&a).is_some()
            {
                by_function.entry(a).or_default().push(i);
            }
        }
        if by_function.is_empty() {
            break;
        }
        let mut replaced: BTreeSet<usize> = BTreeSet::new();
        let mut added: Vec<ExploreCase> = Vec::new();
        for (function, idx) in by_function.into_iter().take(MAX_RETURNED_FUNCTIONS) {
            if SPENT.with(|s| s.get()) > MAX_EXPLORE_STEPS || past_deadline() {
                break;
            }
            let makers: Vec<ExploreCase> = idx.iter().map(|&i| best.cases[i].clone()).collect();
            let nested = ExploreOptions {
                fixed_stubs: options.fixed_stubs,
                max_cases: idx
                    .len()
                    .max(MIN_RETURNED_CASES)
                    .min(options.max_cases.max(1)),
                preferred: &[],
                samples: None,
                made_by: &makers,
                changed: None,
                answer_rest: None,
                trial: false,
                untyped_as_objects: false,
                any_inputs: false,
                stand_ins: false,
                unfinished: false,
                receiver: None,
                keys: None,
                places: options.places,
                refused: None,
                apart: false,
                towards: None,
                handed: None,
            };
            let explored = explore_rounds(before, after, &function, &nested)?;
            if explored.skipped.is_some() || explored.cases.is_empty() {
                continue;
            }
            // Calls that settle nothing leave the cases as they were; calls
            // that give functions again go on at the next level.
            if explored
                .cases
                .iter()
                .all(|c| c.unknown && !gives_functions(c))
            {
                continue;
            }
            replaced.extend(idx);
            added.extend(explored.cases);
        }
        if replaced.is_empty() {
            break;
        }
        let mut i = 0;
        best.cases.retain(|_| {
            let keep = !replaced.contains(&i);
            i += 1;
            keep
        });
        best.cases.extend(added);
        best.counts = counts_of(&best.cases);
    }
    Ok(())
}

/// The counts of a set of cases (see `explore_round`).
fn counts_of(cases: &[ExploreCase]) -> ExploreCounts {
    let mut counts = ExploreCounts::default();
    for c in cases {
        counts.external += u32::from(c.external);
        counts.output_changed += u32::from(c.output_changed);
        counts.branch_changed += u32::from(c.branch_changed);
        counts.error_changed += u32::from(c.error_changed);
        counts.same_error += u32::from(c.same_error);
        counts.unknown += u32::from(c.unknown);
        let returned = c.before.status == RunStatus::Value && c.after.status == RunStatus::Value;
        counts.same += u32::from(
            !c.unknown && returned && !c.output_changed && !c.branch_changed && !c.error_changed,
        );
    }
    counts
}

/// Explores `entry` in rounds, again with values for the attributes and the
/// names of modules that other code sets first when most cases fail for
/// want of them (see `places`).
fn explore_rounds(
    before: &dyn SimEnv,
    after: &dyn SimEnv,
    entry: &str,
    options: &ExploreOptions<'_>,
) -> Result<Exploration> {
    let mut best = rounds_with_places(before, after, entry, options)?;
    // Variables of the environment: it is empty, and the code may not do
    // without them.
    let mut stubs = options.fixed_stubs.clone();
    // A few cases tell which one the code asks for next: settings are read
    // one after the other, and the first that is not there ends the run.
    let mut probe: Option<Exploration> = None;
    // The one read last is the one it fails for, as a rule: those before it
    // have a default. If not, they are set too.
    let mut last = true;
    let at_first = {
        let missing = reach::not_set(&best.cases, &stubs, false);
        let missing = missing.into_iter().map(|q| (q, Value::Bool(true)));
        (stubs.clone().into_iter())
            .chain(missing)
            .collect::<BTreeMap<_, _>>()
    };
    for round in 0..reach::VARIABLES {
        let failed = probe.as_ref().unwrap_or(&best);
        let mut missing = reach::not_set(&failed.cases, &stubs, last);
        if failed.skipped.is_some()
            || missing.is_empty()
            || !fails_everywhere(failed)
            || past_deadline()
            || share_used_up()
        {
            break;
        }
        // Those an earlier look at this function came to.
        if round == 0 {
            missing.extend(reach::variables_found(entry));
        }
        stubs.extend(missing.into_iter().map(|q| (q, Value::Bool(true))));
        SPENT.with(|s| s.set(0));
        let a_few = ExploreOptions {
            fixed_stubs: &stubs,
            max_cases: options.max_cases.min(reach::PROBES),
            ..*options
        };
        let ends = |e: &Exploration| -> BTreeSet<Option<String>> {
            e.cases.iter().map(|c| c.after.reason.clone()).collect()
        };
        let next = rounds_with_places(before, after, entry, &a_few)?;
        last = !ends(&next).is_subset(&ends(failed));
        probe = Some(next);
    }
    if probe.is_some_and(|p| p.skipped.is_none()) {
        reach::note_variables(entry, &stubs, options.fixed_stubs);
        // All that were read, then those the first cases read alone: a
        // variable that has a default may do harm when it is set.
        let mut turns = vec![stubs.clone()];
        if turns[0] != at_first {
            turns.push(at_first);
        }
        for stubs in turns {
            if past_deadline() || share_used_up() {
                break;
            }
            SPENT.with(|s| s.set(0));
            let with_them = ExploreOptions {
                fixed_stubs: &stubs,
                ..*options
            };
            let next = rounds_with_places(before, after, entry, &with_them)?;
            let through = places::ran_through(&next);
            if next.skipped.is_none()
                && (through > places::ran_through(&best)
                    || reach::not_set(&next.cases, &stubs, false).is_empty())
            {
                let earlier = std::mem::replace(&mut best, next);
                carry_changed(&mut best, earlier.cases);
            }
            if through > 0.0 {
                break;
            }
        }
    }
    let set: Vec<&str> = (stubs.keys())
        .filter(|k| !options.fixed_stubs.contains_key(*k))
        .filter(|k| best.cases.iter().any(|c| c.stubs.contains_key(*k)))
        .filter_map(|k| environ::asked_in(k))
        .collect();
    if !set.is_empty() {
        let set = set.into_iter().collect::<BTreeSet<_>>();
        best.notes.push(format!(
            "every case failed without variables of the environment; set here: {}",
            set.into_iter().collect::<Vec<_>>().join(", ")
        ));
    }
    Ok(best)
}

/// Whether no case of `e` came to its end in either version.
fn fails_everywhere(e: &Exploration) -> bool {
    !e.cases.is_empty() && places::ran_through(e) == 0.0
}

fn rounds_with_places(
    before: &dyn SimEnv,
    after: &dyn SimEnv,
    entry: &str,
    options: &ExploreOptions<'_>,
) -> Result<Exploration> {
    places::begin();
    let best = rounds_with(before, after, entry, options)?;
    if best.skipped.is_some() || !places::fails_for_want(&best) {
        return Ok(best);
    }
    // Without these values no case shows anything: looked for even when the
    // cases that failed took all of the share.
    match fails_everywhere(&best) && share_used_up() {
        true => beside_share(FOR_PLACES, || {
            with_places(before, after, entry, options, best)
        }),
        false => with_places(before, after, entry, options, best),
    }
}

/// The work values for what other code sets may take when the share of the
/// function is used up.
const FOR_PLACES: u64 = 50_000;

/// `best`, or the cases with values for what its cases need and other code
/// sets, if more of them come to an end.
fn with_places(
    before: &dyn SimEnv,
    after: &dyn SimEnv,
    entry: &str,
    options: &ExploreOptions<'_>,
    mut best: Exploration,
) -> Result<Exploration> {
    let mut given = options.places.cloned().unwrap_or_default();
    let known = given.clone();
    let envs = [after, before];
    let mut wanted = places::wanted(&best, &given, &envs);
    for _ in 0..places::ROUNDS {
        if wanted.is_empty() || past_deadline() || share_used_up() {
            break;
        }
        given.append(&mut wanted);
        places::begin();
        let filled = ExploreOptions {
            places: Some(&given),
            ..*options
        };
        let mut next = rounds_with(before, after, entry, &filled)?;
        if next.skipped.is_some() {
            break;
        }
        let wants_more = places::fails_for_want(&next);
        if wants_more {
            wanted = places::wanted(&next, &given, &envs);
        }
        let (done, before) = (places::ran_through(&next), places::ran_through(&best));
        let ran = |e: &Exploration| e.changed_lines.as_ref().map_or(0, |c| c.ran);
        // Cases that fail later, for another reason, show more than those
        // that stop at what nobody has set.
        let further = ran(&next) > ran(&best) || !wants_more && ran(&next) == ran(&best);
        if done > before || done == before && further {
            let names: Vec<&str> = given.difference(&known).map(String::as_str).collect();
            next.notes.push(format!(
                "most cases failed for want of what other code sets before this function is called; given a value here: {}",
                names.join(", ")
            ));
            let earlier = std::mem::replace(&mut best, next);
            carry_changed(&mut best, earlier.cases);
        }
        if !wants_more {
            break;
        }
    }
    Ok(best)
}

/// Explore `entry` in rounds: the first on generated inputs, the next
/// ones with values for what held up the cases of the best round so far.
fn rounds_with(
    before: &dyn SimEnv,
    after: &dyn SimEnv,
    entry: &str,
    options: &ExploreOptions<'_>,
) -> Result<Exploration> {
    // Calls whose result was unknown become stub dimensions in the next
    // round, as long as the stub cannot hide the change itself.
    let mut extra: BTreeSet<String> = BTreeSet::new();
    let mut found = Vec::new();
    // The cases of the best round held up by a name, with the values they
    // ran on: a round that answers the name runs them again first.
    let mut held: Vec<Held> = Vec::new();
    let began = work();
    objects::give_optional(false);
    // While no case is settled, a round is a trial: it ends with its first
    // cases when all of them stop on values a next round can give.
    let options = &ExploreOptions {
        trial: true,
        ..*options
    };
    let mut best = explore_round(
        before,
        after,
        entry,
        options,
        &extra,
        &[],
        &mut found,
        &mut held,
    )?;
    // Keys of containers the inputs were looked up in without success.
    let mut missed = lookups::last();
    // The cases of the rounds replaced or left behind, for `carry_changed`.
    let mut left: Vec<ExploreCase> = Vec::new();
    // Code that turns away most of the values made up for it (a constructor
    // with `raise TypeError("Expected a Database, got 0")`, `json.loads(1)`)
    // may want objects the code does not show: the same round with objects
    // for the parameters nothing tells the type of.
    let mut made_up = None;
    let retyped = ExploreOptions {
        untyped_as_objects: true,
        ..*options
    };
    let options = if best.skipped.is_none()
        && !options.untyped_as_objects
        && turned_away(&best) * 2 > best.cases.len()
        && !past_deadline()
        && !share_used_up()
    {
        let (mut names, mut next_held) = (Vec::new(), Vec::new());
        let next = explore_round(
            before,
            after,
            entry,
            &retyped,
            &extra,
            &[],
            &mut names,
            &mut next_held,
        )?;
        if next.skipped.is_none()
            && !next.cases.is_empty()
            && turned_away(&next) * best.cases.len() * 2 < turned_away(&best) * next.cases.len()
        {
            left.extend(best.cases.iter().cloned());
            made_up = Some(std::mem::replace(&mut best, next));
            missed = lookups::last();
            (found, held) = (names, next_held);
            &retyped
        } else {
            options
        }
    } else {
        options
    };
    // An object of which neither all nor most could be built, made without
    // a value for a parameter that is `None` then (`Database()`): the same
    // round with a value for it.
    if best.skipped.is_none()
        && objects::takes_more()
        && unbuilt(&best) * 2 > best.cases.len()
        && !past_deadline()
        && !share_used_up()
    {
        objects::give_optional(true);
        let (mut names, mut next_held) = (Vec::new(), Vec::new());
        let next = explore_round(
            before,
            after,
            entry,
            options,
            &extra,
            &[],
            &mut names,
            &mut next_held,
        )?;
        if next.skipped.is_none()
            && !next.cases.is_empty()
            && unbuilt(&next) * best.cases.len() < unbuilt(&best) * next.cases.len()
        {
            left.extend(std::mem::replace(&mut best, next).cases);
            missed = lookups::last();
            (found, held) = (names, next_held);
        } else {
            objects::give_optional(false);
        }
    }
    // A constructor that fails on everything made up for it (`KeyError` for
    // a made-up name of a language): the method itself never ran. The same
    // round with what the constructor could compute, and values from outside
    // for the rest.
    let went_on = ExploreOptions {
        unfinished: true,
        ..*options
    };
    let mut never_ran = None;
    let options = if best.skipped.is_none()
        && !options.unfinished
        && not_built(&best)
        && !past_deadline()
        && !share_used_up()
    {
        let (mut names, mut next_held) = (Vec::new(), Vec::new());
        let next = explore_round(
            before,
            after,
            entry,
            &went_on,
            &extra,
            &[],
            &mut names,
            &mut next_held,
        )?;
        if next.skipped.is_none() && !next.cases.is_empty() && !not_built(&next) {
            never_ran = Some(std::mem::replace(&mut best, next));
            missed = lookups::last();
            (found, held) = (names, next_held);
            &went_on
        } else {
            options
        }
    } else {
        options
    };
    // Inputs that were in none of the containers the code looks them up in
    // (`KeyError` for each made-up name of a handler): the same round with
    // the keys that are there, once more for those looked up after that.
    let mut keys = [missed, BTreeMap::new()];
    let (first_keys, more_keys) = keys.split_at_mut(1);
    let known = ExploreOptions {
        keys: Some(&first_keys[0]),
        ..*options
    };
    let mut try_keys = |options: &ExploreOptions<'_>| -> Result<bool> {
        if best.skipped.is_some()
            || options.keys.is_none_or(BTreeMap::is_empty)
            || past_deadline()
            || share_used_up()
        {
            return Ok(false);
        }
        let (mut names, mut next_held) = (Vec::new(), Vec::new());
        let next = explore_round(
            before,
            after,
            entry,
            options,
            &extra,
            &[],
            &mut names,
            &mut next_held,
        )?;
        if next.skipped.is_some() || next.cases.is_empty() {
            return Ok(false);
        }
        left.extend(std::mem::replace(&mut best, next).cases);
        (found, held) = (names, next_held);
        Ok(true)
    };
    let more;
    let options = if try_keys(&known)? {
        more_keys[0] = lookups::last();
        let again = !more_keys[0].is_empty();
        for (name, keys) in &first_keys[0] {
            more_keys[0]
                .entry(name.clone())
                .or_insert_with(|| keys.clone());
        }
        more = ExploreOptions {
            keys: Some(&more_keys[0]),
            ..*options
        };
        if again && try_keys(&more)? {
            &more
        } else {
            &known
        }
    } else {
        options
    };
    // The names and earlier cases the best round ran with.
    let mut best_ran: Ran = Default::default();
    // What held up the cases of the best round so far, and the names a
    // round already tried.
    let mut candidates = std::mem::take(&mut found);
    let mut tried: BTreeSet<String> = BTreeSet::new();
    // Rounds left behind one after another: after two, or once a quarter
    // of the steps are spent, the time goes to the other functions.
    let mut failed = 0;
    // A round left for one with fewer settled cases that led further.
    let mut top: Option<(Exploration, Ran)> = None;
    // The last round left behind, with the names that held it up: once the
    // best round has nothing left to try, the rounds go on from it.
    let mut behind: Option<LeftBehind> = None;
    // The work of the longest round so far.
    let mut longest = work() - began;
    let (mut rounds, mut trials) = (0, 0);
    while rounds < MAX_STUB_ROUNDS && trials < MAX_TRIAL_ROUNDS {
        let spent = SPENT.with(|s| s.get());
        if best.skipped.is_some()
            || best.counts.unknown == 0
            || spent > MAX_EXPLORE_STEPS / 2
            || (failed > 0 && spent > MAX_EXPLORE_STEPS / 4)
            || failed >= 2
            || past_deadline()
            || share_used_up()
            // The round that answers the open questions settles more than
            // another round of stubs: it keeps its time.
            || (best.open_questions && !share_for_rounds(2, longest))
        {
            break;
        }
        let round_began = work();
        let dims: BTreeSet<String> = best.dimensions.iter().map(|d| d.name.clone()).collect();
        let only_questions = failed == 0 && rounds + trials < QUESTION_ROUNDS;
        let pick = |candidates: &mut Vec<(String, usize)>, tried: &BTreeSet<String>| {
            // The names that hold up the most cases first; those that only
            // follow from others (no case, see `to_answer`) once there are
            // no others, or answers to them did not lead further.
            candidates.sort_by_key(|a| std::cmp::Reverse(a.1));
            let mut open = candidates
                .iter()
                .filter(|(s, _)| {
                    !tried.contains(s)
                        && !dims.contains(s.as_str())
                        && can_give(before, after, entry, s)
                })
                .peekable();
            let first = only_questions && open.peek().is_some_and(|(_, cases)| *cases > 0);
            open.take_while(|(_, cases)| *cases > 0 || !first)
                .take(MAX_UNKNOWN_STUBS)
                .map(|(s, _)| s.clone())
                .collect::<Vec<String>>()
        };
        let mut new = pick(&mut candidates, &tried);
        // Nothing left to try from the best round: a round left behind
        // settled fewer cases but asked new questions on the way down
        // (IvyeaOps' `console_session_list` answers three questions about
        // a session before its cases settle), so the rounds go on from it.
        if new.is_empty()
            && let Some((trial, found_there, held_there)) = behind.take()
        {
            extra = trial;
            candidates = found_there;
            held = held_there;
            new = pick(&mut candidates, &tried);
        }
        // Nothing to try for the first cases: the others may do better.
        if new.is_empty() && best.cut_short {
            let whole = ExploreOptions {
                trial: false,
                ..*options
            };
            let mut next_held = Vec::new();
            let next = explore_round(
                before,
                after,
                entry,
                &whole,
                &extra,
                &held,
                &mut found,
                &mut next_held,
            )?;
            rounds += 1;
            longest = longest.max(work() - round_began);
            best_ran = (extra.clone(), std::mem::replace(&mut held, next_held));
            best = next;
            candidates = std::mem::take(&mut found);
            continue;
        }
        if new.is_empty() {
            break;
        }
        let options = &ExploreOptions {
            trial: best.cases.iter().all(|c| c.unknown),
            ..*options
        };
        let questions = new.iter().all(|s| s.starts_with('?') || reads_machine(s));
        tried.extend(new.iter().cloned());
        let mut trial = extra.clone();
        trial.extend(new);
        let mut next_held = Vec::new();
        let mut ran = (trial.clone(), held.clone());
        let mut next = explore_round(
            before,
            after,
            entry,
            options,
            &trial,
            &held,
            &mut found,
            &mut next_held,
        )?;
        // More settled cases (rounds can differ in their number of cases).
        let settled = |e: &Exploration| e.cases.len() - e.counts.unknown as usize;
        // An answered question or a stubbed call often leads to the next
        // unknown, so a round is kept when it settles no smaller a share
        // of the cases and is held up by names not seen before.
        let share = |e: &Exploration| settled(e) as f64 / e.cases.len().max(1) as f64;
        let fresh = |found: &[(String, usize)], tried: &BTreeSet<String>| -> Vec<(String, usize)> {
            let mut out: Vec<(String, usize)> = found
                .iter()
                .filter(|(n, _)| !tried.contains(n) && !candidates.iter().any(|(c, _)| c == n))
                .cloned()
                .collect();
            out.sort_by_key(|a| std::cmp::Reverse(a.1));
            out
        };
        let mut surfaced = fresh(&found, &tried);
        // Rounds sample other cases, so a round that leads on to new names
        // is kept with a few settled cases fewer: the questions of a path
        // deep in the code come one round after another, and the cases
        // settle once they are all answered. The round with the most
        // settled cases is kept for the end (`top`).
        let better = |next: &Exploration, surfaced: &[(String, usize)]| {
            settled(next) > settled(&best)
                || (questions && share(next) >= share(&best))
                || (!surfaced.is_empty() && share(next) + ROUND_SLACK >= share(&best))
        };
        // An answer can move the questions after it: `"verified" in cols`
        // answered true skips a call, so the next `execute()` has another
        // number. A round held up by questions it raised gets one more
        // round with those answered too before it is left behind.
        if !better(&next, &surfaced) && !past_deadline() && !share_used_up() {
            let follow: Vec<String> = surfaced
                .iter()
                .map(|(n, _)| n)
                .filter(|n| n.starts_with('?'))
                .take(MAX_UNKNOWN_STUBS)
                .cloned()
                .collect();
            if !follow.is_empty() {
                tried.extend(follow.iter().cloned());
                trial.extend(follow);
                left.extend(next.cases);
                found.clear();
                let earlier = std::mem::take(&mut next_held);
                ran = (trial.clone(), earlier.clone());
                next = explore_round(
                    before,
                    after,
                    entry,
                    options,
                    &trial,
                    &earlier,
                    &mut found,
                    &mut next_held,
                )?;
                surfaced = fresh(&found, &tried);
            }
        }
        if better(&next, &surfaced) {
            let replaced = std::mem::replace(&mut best, next);
            let replaced_ran = std::mem::replace(&mut best_ran, ran);
            if settled(&replaced) > settled(&best)
                && top
                    .as_ref()
                    .is_none_or(|(t, _)| settled(&replaced) > settled(t))
            {
                if let Some((t, _)) = top.replace((replaced, replaced_ran)) {
                    left.extend(t.cases);
                }
            } else {
                left.extend(replaced.cases);
            }
            held = next_held;
            extra = trial;
            candidates = std::mem::take(&mut found);
            behind = None;
            failed = 0;
        } else {
            // Left behind: the next names that held up the best round
            // get their turn. A difference it showed still counts.
            left.extend(next.cases);
            behind = Some((trial, std::mem::take(&mut found), next_held));
            failed += 1;
        }
        if best.cut_short {
            trials += 1;
        } else {
            rounds += 1;
        }
        longest = longest.max(work() - round_began);
    }
    if let Some((t, t_ran)) = top {
        let settled = |e: &Exploration| e.cases.len() - e.counts.unknown as usize;
        // Rounds sample different numbers of combinations: the share of
        // unknown cases decides, then the number settled (a last round
        // that settles every case it ran is kept).
        let ((tu, tn), (bu, bn)) = (left_open(&t), left_open(&best));
        if tu * bn < bu * tn || (tu * bn == bu * tn && settled(&t) > settled(&best)) {
            left.extend(std::mem::replace(&mut best, t).cases);
            best_ran = t_ran;
        } else {
            left.extend(t.cases);
        }
    }
    // The questions still open: the cases they hold up answer them
    // themselves, each its own way, and run on to the end. When the time of
    // the function is up, only its first cases do (`MIN_CASES`).
    let options = &ExploreOptions {
        trial: false,
        ..*options
    };
    if best.skipped.is_none() && best.counts.unknown > 0 && best.open_questions && !past_deadline()
    {
        // Steps a round of stubs spent on a loop without an end do not
        // take its turn: it always has a quarter of them.
        let over = SPENT
            .with(|s| s.get())
            .saturating_sub(MAX_EXPLORE_STEPS * 3 / 4);
        SPENT.with(|s| s.set(s.get() - over));
        let last = ExploreOptions {
            answer_rest: Some(&best),
            ..*options
        };
        let next = explore_round(
            before,
            after,
            entry,
            &last,
            &best_ran.0,
            &best_ran.1,
            &mut Vec::new(),
            &mut Vec::new(),
        )?;
        SPENT.with(|s| s.set(s.get() + over));
        let ((nu, nn), (bu, bn)) = (left_open(&next), left_open(&best));
        // On a tie the last round says more: how far the cases go once the
        // questions are answered.
        if nu * bn <= bu * nn {
            left.extend(std::mem::replace(&mut best, next).cases);
        } else {
            left.extend(next.cases);
        }
    }
    // The rounds ended with a trial (their number is limited).
    if best.cut_short {
        if past_deadline() || share_used_up() {
            best.notes.push(format!(
                "only the first {} cases were run: all of them stopped on values that are not known, and this function's share of the exploration was used up",
                best.cases.len()
            ));
        } else {
            best = explore_round(
                before,
                after,
                entry,
                options,
                &best_ran.0,
                &best_ran.1,
                &mut Vec::new(),
                &mut Vec::new(),
            )?;
        }
    }
    // Many cases ended in the constructor of an input: once more with the
    // values it took, in place of those cases.
    let ended_early =
        |e: &Exploration| e.cases.iter().filter(|c| unbuilt::neither_built(c)).count();
    let wasted = ended_early(&best);
    if best.skipped.is_none() && wasted * 4 >= best.cases.len().max(1) && !past_deadline() {
        let refused = unbuilt::refused(&best.cases);
        if !refused.is_empty() {
            let over = SPENT
                .with(|s| s.get())
                .saturating_sub(MAX_EXPLORE_STEPS * 3 / 4);
            SPENT.with(|s| s.set(s.get() - over));
            let again = ExploreOptions {
                answer_rest: Some(&best),
                refused: Some(&refused),
                ..*options
            };
            let next = explore_round(
                before,
                after,
                entry,
                &again,
                &best_ran.0,
                &best_ran.1,
                &mut Vec::new(),
                &mut Vec::new(),
            )?;
            SPENT.with(|s| s.set(s.get() + over));
            let settled = |e: &Exploration| {
                let came = |c: &&ExploreCase| {
                    !unbuilt::neither_built(c) && (!c.unknown || c.outside_changed)
                };
                e.cases.iter().filter(came).count()
            };
            if next.skipped.is_none() && settled(&next) >= settled(&best) {
                left.extend(std::mem::replace(&mut best, next).cases);
            } else {
                left.extend(next.cases);
            }
        }
    }
    // The same with a constructor that fails only once its questions are
    // answered: all over with what it could compute, also when they took
    // the function's share, as it was never run.
    if never_ran.is_none()
        && best.skipped.is_none()
        && !options.unfinished
        && not_built(&best)
        && !past_deadline()
    {
        let spent = SPENT.with(|s| s.replace(0));
        let went_on = ExploreOptions {
            unfinished: true,
            keys: None,
            ..*options
        };
        let mut next = rounds_with(before, after, entry, &went_on)?;
        SPENT.with(|s| s.set(s.get() + spent));
        if next.skipped.is_none() && !nothing_settled(&next) && !not_built(&next) {
            next.notes.push(not_built_note(&best, LEFT_APART, WENT_ON));
            return Ok(next);
        }
    }
    if let Some(mut first) = never_ran {
        if nothing_settled(&best) {
            let then = "the function itself was not run";
            first.notes.push(not_built_note(&first, then, then));
            first.ran.clear();
            return Ok(first);
        }
        best.notes.push(not_built_note(&first, LEFT_APART, WENT_ON));
    }
    // Nothing is settled with objects either: that the code does not take
    // the other values is at least what both versions do.
    if let Some(first) = made_up
        && nothing_settled(&best)
    {
        best = first;
        left.clear();
    }
    best.ran.clear();
    drop_undefined(&mut best);
    drop_wrong_kinds(&mut best);
    drop_unbuilt(&mut best);
    unbuilt::drop_refused(&mut best);
    carry_changed(&mut best, left);
    Ok(best)
}

/// How much a round leaves open, of how many cases: a case that shows how
/// the versions use outside code differently, though not what they give,
/// counts half of one that shows nothing.
fn left_open(e: &Exploration) -> (usize, usize) {
    let unknown = e.cases.iter().filter(|c| c.unknown);
    let open = unknown.map(|c| if c.outside_changed { 1 } else { 2 }).sum();
    (open, e.cases.len().max(1))
}

/// Whether no case says anything: a named difference in the use of outside
/// code, which counts as unknown while rounds are compared, does.
fn nothing_settled(e: &Exploration) -> bool {
    e.cases.iter().all(|c| c.unknown && !c.outside_changed)
}

/// Cases in which the enclosing function did not come to the `def` of a
/// nested entry (`if isinstance(f, A): def apply(...)` with a question
/// answered the other way) say nothing about it: there is no such function
/// to call. They stay when no case came there.
fn drop_undefined(best: &mut Exploration) {
    let undefined = |c: &ExploreCase| {
        c.unknown
            && [&c.before, &c.after].iter().all(|r| {
                r.reason
                    .as_deref()
                    .is_some_and(|why| why.contains(crate::languages::python::eval::NOT_DEFINED))
            })
    };
    if best.cases.iter().all(undefined) {
        return;
    }
    let all = best.cases.len();
    let counts = &mut best.counts;
    best.cases.retain(|c| {
        let gone = undefined(c);
        if gone {
            counts.unknown -= 1;
            counts.external -= u32::from(c.external);
        }
        !gone
    });
    let gone = all - best.cases.len();
    if gone > 0 {
        best.notes.push(format!(
            "{gone} case(s) left out: the function around this one does not define it with the answers they try"
        ));
    }
}

/// Cases with an object the constructor of one version does not make
/// (`Stats(db)` raises now where it left that to its methods before): in
/// that version there is none to call the function with, and what the
/// constructor does differently is its own finding. The same goes for a
/// function defined in another one (a route in `create_app`) that raises in
/// one version before it comes there. They stay when no other case was
/// settled.
fn drop_unbuilt(best: &mut Exploration) {
    if nothing_settled(best) {
        return;
    }
    let mut why = None;
    let counts = &mut best.counts;
    let all = best.cases.len();
    best.cases.retain(|c| {
        let failed = (c.unknown && !c.outside_changed)
            .then(|| {
                let sides = [&c.before, &c.after];
                (sides.into_iter().find_map(build_failure))
                    .or_else(|| sides.into_iter().find_map(enclosing_failure))
            })
            .flatten();
        let gone = failed.is_some();
        if gone {
            counts.unknown -= 1;
            counts.external -= u32::from(c.external);
            why = why.take().or(failed);
        }
        !gone
    });
    if let Some(why) = why {
        let gone = all - best.cases.len();
        best.notes.push(format!(
            "{gone} case(s) left out: one version does not make an object they use, or not the function itself ({why})"
        ));
    }
}

/// The rules that leave a case unknown because a value Explore made up is
/// of a kind the code does not take.
const WRONG_STUB: &str = "a generated stub value of the wrong kind: an attribute was looked up on a number or None that a stubbed call returned";
const WRONG_INPUT: &str = "a generated input of the wrong kind: the code reads an attribute of a dict made up for an input, so it expects another object";
const BOTH_REJECT: &str =
    "both versions fail on a generated value of the wrong kind, each in its own way";

/// Cases that only say that neither version takes a value Explore made up:
/// no caller passes it, and no outside call gives it. They stay when no
/// other case was settled.
fn drop_wrong_kinds(best: &mut Exploration) {
    let wrong = |c: &ExploreCase| {
        c.unknown
            && c.unknown_reason
                .as_deref()
                .is_some_and(|r| [WRONG_STUB, WRONG_INPUT, BOTH_REJECT].contains(&r))
    };
    if nothing_settled(best) {
        return;
    }
    let all = best.cases.len();
    best.cases.retain(|c| !wrong(c));
    let gone = all - best.cases.len();
    if gone > 0 {
        // Such a case is unknown and nothing else.
        best.counts.unknown -= gone as u32;
        best.notes.push(format!(
            "{gone} case(s) left out: they only show that the code does not take a value made up for an input or an outside call"
        ));
    }
}

/// Whether a version ran out of steps.
fn ran_out(c: &ExploreCase) -> bool {
    let out = |r: &CaseResult| {
        r.status == RunStatus::Unknown
            && (r.reason.as_deref()).is_some_and(|why| why.contains("step budget of "))
    };
    out(&c.before) || out(&c.after)
}

/// Whether two cases ran on the same values.
fn same_case(a: &ExploreCase, b: &ExploreCase) -> bool {
    a.inputs == b.inputs && a.then_call == b.then_call && a.fields == b.fields && a.stubs == b.stubs
}

/// The error of a constructor that made no input for the run.
fn build_failure(r: &CaseResult) -> Option<String> {
    let rest = r.reason.as_deref()?.strip_prefix("input '")?;
    let (_, why) = rest.split_once("' cannot be built in this version (")?;
    Some(why.strip_suffix(')').unwrap_or(why).to_owned())
}

/// The error the function around a nested entry ended with before it came
/// to its `def`.
fn enclosing_failure(r: &CaseResult) -> Option<String> {
    let (_, rest) = r
        .reason
        .as_deref()?
        .split_once(crate::languages::python::eval::NOT_DEFINED)?;
    let (_, why) = rest.split_once(" (raised ")?;
    Some(why.strip_suffix(')').unwrap_or(why).to_owned())
}

/// What the object is when its constructor went on after errors.
const WENT_ON: &str = "the object is what the rest of the constructor makes, and the attributes it could not compute are values from outside";

/// The note on constructors that need different arguments (see
/// [`built_apart`]).
fn built_apart_note(why: &str, then: &str) -> String {
    format!("the constructors of the two versions need different arguments ({why}): {then}")
}

/// What the object is when both constructors ran without those.
const LEFT_APART: &str = "both make the object without them, and the attributes that come from them are values from outside, the same in both";

/// Why no case could build its object in one of the versions when that is
/// for the arguments: the constructors of the two versions need different
/// ones.
fn built_apart(e: &Exploration) -> Option<String> {
    let lacks = |r: &CaseResult| {
        build_failure(r).filter(|why| {
            why.starts_with("TypeError: ")
                && why.contains("() missing ")
                && why.contains(" required ")
        })
    };
    let mut why = None;
    for c in &e.cases {
        why = Some(match (lacks(&c.before), lacks(&c.after)) {
            // The same in both: not for a difference between them.
            (Some(old), Some(new)) if old == new => return None,
            (old, new) => old.or(new)?,
        });
    }
    why
}

/// Whether no case ran the function in both versions, as an input of it
/// could not be built.
fn not_built(e: &Exploration) -> bool {
    let failed =
        |c: &ExploreCase| build_failure(&c.before).is_some() || build_failure(&c.after).is_some();
    !e.cases.is_empty() && e.cases.iter().all(failed)
}

/// Why no value made up for an input could build it, of cases that all
/// failed there (see [`not_built`]), and what follows from it: `apart` for
/// constructors that need different arguments, `fails` for others.
fn not_built_note(e: &Exploration, apart: &str, fails: &str) -> String {
    if let Some(why) = built_apart(e) {
        return built_apart_note(&why, apart);
    }
    let why =
        |of: fn(&ExploreCase) -> &CaseResult| e.cases.iter().find_map(|c| build_failure(of(c)));
    let (old, new) = (why(|c| &c.before), why(|c| &c.after));
    let whose = match (&old, &new) {
        (Some(_), None) => "the constructor of the old version",
        (None, Some(_)) => "the constructor of the new version",
        _ => "the constructor",
    };
    format!(
        "{whose} fails on every value made up for it ({}): {fails}",
        old.or(new).as_deref().unwrap_or("an error")
    )
}

/// The cases with an input no version could build, whatever the error.
fn unbuilt(e: &Exploration) -> usize {
    let failed = |r: &CaseResult| {
        r.reason.as_deref().is_some_and(|reason| {
            reason.starts_with("input '") && reason.contains("' cannot be built in this version (")
        })
    };
    e.cases
        .iter()
        .filter(|c| failed(&c.before) || failed(&c.after))
        .count()
}

/// The cases that only show that the code does not take the kind of a value
/// made up for an input: the constructor turned it away with an error about
/// it, or both versions did.
fn turned_away(e: &Exploration) -> usize {
    // Not text for a number: the number is what the code tells of.
    let misfit = |r: &CaseResult| {
        exception_of(r.status, r.reason.as_deref(), r.result.as_ref()).is_some_and(|reason| {
            // Nor a float for an integer.
            let number = ["an integer", "integers", "non-int", "must be int"];
            wrong_kind_reason(reason)
                && [
                    "'int'",
                    "'float'",
                    "'NoneType'",
                    "not int",
                    "not float",
                    "not None",
                ]
                .iter()
                .any(|t| reason.contains(t))
                && !number.iter().any(|t| reason.contains(t))
                || needs_text(reason).is_some()
        })
    };
    let refused = |r: &CaseResult| {
        r.reason.as_deref().is_some_and(|reason| {
            reason.starts_with("input '")
                && reason
                    .split_once("' cannot be built in this version (")
                    .is_some_and(|(_, why)| {
                        why.starts_with("TypeError") || why.starts_with("AttributeError")
                    })
        })
    };
    e.cases
        .iter()
        .filter(|c| {
            refused(&c.before) || refused(&c.after) || misfit(&c.before) && misfit(&c.after)
        })
        .count()
}

/// Cases of an earlier round that showed a difference stay when a later
/// round settles more cases: each ran on its own inputs and stubs, and the
/// later round's sample of combinations may not hold them. Rounds are
/// compared on their own cases, so this is done once at the end; a
/// difference the kept cases already show on the same inputs is not
/// repeated.
fn carry_changed(best: &mut Exploration, earlier: Vec<ExploreCase>) {
    for case in earlier {
        if case.unknown || !(case.output_changed || case.error_changed || case.branch_changed) {
            continue;
        }
        if best.cases.iter().any(|c| {
            c.inputs == case.inputs
                && c.then_call == case.then_call
                && c.fields == case.fields
                && (c.output_changed, c.error_changed, c.branch_changed)
                    == (case.output_changed, case.error_changed, case.branch_changed)
        }) {
            continue;
        }
        let counts = &mut best.counts;
        counts.output_changed += u32::from(case.output_changed);
        counts.branch_changed += u32::from(case.branch_changed);
        counts.error_changed += u32::from(case.error_changed);
        counts.same_error += u32::from(case.same_error);
        counts.external += u32::from(case.external);
        best.cases.push(case);
    }
}

/// Whether the case ends where a loop without an end was interrupted.
fn is_interrupted(c: &ExploreCase) -> bool {
    use crate::languages::python::eval::endless::is_interrupt;
    let raised = c.after.reason.as_deref().unwrap_or_default();
    (raised.starts_with("KeyboardInterrupt") || raised.starts_with("asyncio.CancelledError"))
        && c.stubs.keys().any(|k| is_interrupt(k))
}

/// What new code does on the generated inputs: how often it returns and
/// which exceptions it raises, each with the inputs of its first case.
fn new_code_notes(e: &Exploration) -> Vec<String> {
    let mut raised: BTreeMap<String, (u32, String)> = BTreeMap::new();
    let mut unbuilt = 0;
    let (interrupted, failed): (Vec<_>, Vec<_>) = (e.cases.iter())
        .filter(|c| c.same_error)
        .partition(|c| is_interrupted(c));
    for c in failed {
        let failure = build_failure(&c.after);
        unbuilt += u32::from(failure.is_some());
        let reason = c.after.reason.as_deref().unwrap_or("an exception");
        let error = failure.as_deref().unwrap_or(reason);
        let mut kind = error.split(':').next().unwrap_or(error).trim().to_owned();
        if failure.is_some() {
            kind.push_str(" in the constructor of an input");
        }
        let entry = raised.entry(kind).or_insert_with(|| {
            // The arguments, then the values the case made up for calls and
            // questions: a function without parameters is still shown with
            // what it ran on.
            let mut shown: Vec<String> = c
                .inputs
                .iter()
                .map(|(k, v)| format!("{k}={}", v.repr))
                .collect();
            let stubs: Vec<String> = c
                .stubs
                .iter()
                .map(|(k, v)| format!("{k} -> {}", v.repr))
                .collect();
            if !stubs.is_empty() {
                shown.push(format!("stubs {}", stubs.join(", ")));
            }
            let with = if shown.is_empty() {
                "no arguments".to_owned()
            } else {
                shown.join(", ")
            };
            (0, format!("{reason} with {with}"))
        });
        entry.0 += 1;
    }
    let mut notes = vec![format!(
        "new code, run alone on {} generated case(s): returns a value in {}, raises in {}, unknown in {}{}",
        e.cases.len(),
        e.counts.same,
        e.counts.same_error - unbuilt - interrupted.len() as u32,
        e.counts.unknown,
        match unbuilt {
            0 => String::new(),
            n => format!(", does not run in {n} whose input cannot be built"),
        }
    )];
    if !interrupted.is_empty() {
        notes.push(format!(
            "goes on until something outside stops it in {} case(s)",
            interrupted.len()
        ));
    }
    for (kind, (count, example)) in raised {
        let example: String = example.chars().take(300).collect();
        notes.push(format!(
            "raises {kind} in {count} case(s), for example {example}"
        ));
    }
    notes
}

/// A function defined directly in a module-level function that never calls
/// it by name (a route registered with `@app.get` inside `create_app`, a
/// tool inside `create_mcp_server`): it is explored on its own, with the
/// variables its enclosing function gives it, since running the enclosing
/// function would not run it.
pub fn runs_inside_factory(env: &dyn SimEnv, symbol: &str) -> bool {
    use crate::languages::python::eval::enclosing_function;
    let Some(owner) = enclosing_function(env, symbol) else {
        return false;
    };
    let Some((def, _, _)) = env.function(&owner) else {
        return false;
    };
    if env.is_method(&owner) || enclosing_function(env, &owner).is_some() {
        return false;
    }
    let name = symbol.rsplit('.').next().unwrap_or(symbol);
    let name = name.split('#').next().unwrap_or(name);
    struct Calls<'n>(&'n str, bool);
    impl<'a> Visitor<'a> for Calls<'_> {
        fn visit_expr(&mut self, expr: &'a Expr) {
            if let Expr::Call(c) = expr
                && matches!(c.func.as_ref(), Expr::Name(n) if n.id.as_str() == self.0)
            {
                self.1 = true;
            }
            walk_expr(self, expr);
        }
    }
    let mut calls = Calls(name, false);
    calls.visit_body(&def.body);
    !calls.1 && !returns_function(def, name)
}

/// Whether `def` returns its nested function `name` (`return wrapper`): a
/// factory or decorator, explored through calls of what it returns.
pub fn returns_function(def: &StmtFunctionDef, name: &str) -> bool {
    struct Returns<'n>(&'n str, bool);
    impl<'a> Visitor<'a> for Returns<'_> {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            if let Stmt::Return(r) = stmt
                && matches!(r.value.as_deref(), Some(Expr::Name(n)) if n.id.as_str() == self.0)
            {
                self.1 = true;
            }
            walk_stmt(self, stmt);
        }
    }
    let mut returns = Returns(name, false);
    returns.visit_body(&def.body);
    returns.1
}

/// Whether Explore will likely run `entry`, before it is known which values
/// it is given: not when both versions run the same code.
#[cfg(feature = "cli")]
pub(crate) fn may_run(
    before: &dyn SimEnv,
    after: &dyn SimEnv,
    entry: &str,
    changed: &super::funcs::ChangedMembers,
) -> bool {
    if after.function(entry).is_none() || test_in(after, entry) {
        return false;
    }
    before.function(entry).is_none()
        || matches!(
            super::funcs::same_code(before, after, entry, &BTreeSet::new(), changed),
            super::funcs::SameCode::No
        )
}

/// Whether `symbol` is in tests, examples, docs or benchmarks: its module
/// is, whatever the function is called (`test_connection()` in
/// `app/mail.py` belongs to the product), unless the module imports a test
/// framework. By its name alone when no module of the analyzed code, by the
/// modules of its versions, is known for it.
pub fn in_tests<const N: usize, M: AsRef<str>>(
    modules: [&BTreeMap<String, M>; N],
    symbol: &str,
) -> bool {
    let of = |modules| module_in(modules, symbol).map(|(name, m): (&str, &M)| of_tests(name, m));
    is_test_or_example(symbol) && (modules.into_iter().filter_map(of).max()).unwrap_or(true)
}

/// Whether the functions named like tests in the module `name` with this
/// text are tests.
fn of_tests(name: &str, text: impl AsRef<str>) -> bool {
    const FRAMEWORKS: [&str; 4] = [
        "import pytest",
        "from pytest",
        "import unittest",
        "from unittest",
    ];
    is_test_or_example(name) || FRAMEWORKS.iter().any(|f| text.as_ref().contains(f))
}

/// Whether the function `symbol` of the version `env` is in tests (see
/// [`in_tests`]).
pub(crate) fn test_in(env: &dyn SimEnv, symbol: &str) -> bool {
    is_test_or_example(symbol)
        && env.module_of(symbol).is_none_or(|name| {
            let module = env.parsed_module(name);
            of_tests(name, module.map_or("", |m| m.as_ref()))
        })
}

/// The module of `modules` that `symbol` is, or is defined in.
fn module_in<'m, M>(modules: &'m BTreeMap<String, M>, symbol: &str) -> Option<(&'m str, &'m M)> {
    let ends = symbol.match_indices('.').map(|(i, _)| i);
    let mut ends: Vec<usize> = ends.chain([symbol.len()]).collect();
    ends.reverse();
    let mut found = (ends.into_iter()).filter_map(|end| modules.get_key_value(&symbol[..end]));
    found.next().map(|(name, m)| (name.as_str(), m))
}

/// The names of modules of tests, examples, docs or benchmarks, and of what
/// is in them.
pub fn is_test_or_example(symbol: &str) -> bool {
    let parts: Vec<&str> = symbol.split('.').collect();
    parts.iter().any(|p| {
        matches!(
            *p,
            "tests"
                | "test"
                | "testing"
                | "conftest"
                | "examples"
                | "example"
                | "docs"
                | "benchmarks"
                | "benchmark"
        ) || p.starts_with("test_")
            || p.starts_with("test-")
            || ["_test", "_tests", "-test", "-tests"]
                .iter()
                .any(|end| p.ends_with(end))
    })
}

/// Evaluation steps one exploration may spend over all its cases and
/// rounds (both versions); the remaining cases are not run.
const MAX_EXPLORE_STEPS: u64 = 4_000_000;

thread_local! {
    /// Steps spent by the current exploration.
    static SPENT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Steps the last exploration spent.
pub fn spent_steps() -> u64 {
    SPENT.with(|s| s.get())
}

thread_local! {
    /// When exploration must stop (`--explore-seconds`).
    static DEADLINE: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) };
}

/// Sets (or clears) the time exploration must stop at; a function being
/// explored then keeps the cases it ran.
pub fn set_deadline(deadline: Option<std::time::Instant>) {
    DEADLINE.with(|d| d.set(deadline));
}

/// The exploration time budget is spent.
pub fn past_deadline() -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        false
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        DEADLINE
            .with(|d| d.get())
            .is_some_and(|d| std::time::Instant::now() >= d)
    }
}

thread_local! {
    /// The work (see [`work`]) after which the function being explored
    /// starts no more stub rounds (`set_share`).
    static SHARE_ENDS: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

/// Sets (or clears) how much work the function about to be explored may
/// take before it starts no further stub round, so that one function's
/// rounds leave time for the others. Work and not time: how far a function
/// comes is the same on every machine.
pub fn set_share(share: Option<u64>) {
    SHARE_ENDS.with(|d| d.set(share.map(|s| work() + s)));
}

/// Leaves the function at least `more` work from now on.
fn extend_share(more: u64) {
    SHARE_ENDS.with(|d| d.set(d.get().map(|end| end.max(work() + more))));
}

/// Runs `f` with `most` work of its own, which does not count for the
/// function's share.
fn beside_share<T>(most: u64, f: impl FnOnce() -> T) -> T {
    let (end, began) = (SHARE_ENDS.with(|d| d.get()), work());
    SHARE_ENDS.with(|d| d.set(end.map(|_| began + most)));
    let out = f();
    let spent = work() - began;
    SHARE_ENDS.with(|d| d.set(end.map(|end| end + spent)));
    out
}

/// Whether the function's share allows `n` more rounds that take `one`.
fn share_for_rounds(n: u64, one: u64) -> bool {
    SHARE_ENDS
        .with(|d| d.get())
        .is_none_or(|d| work() + one * n <= d)
}

fn share_used_up() -> bool {
    SHARE_ENDS.with(|d| d.get()).is_some_and(|d| work() >= d)
}

/// Whether a round that ran `cases` leaves the others out: the share of the
/// function is used up.
fn cases_over(cases: usize) -> bool {
    let over = SHARE_ENDS.with(|d| d.get()).map(|d| work().checked_sub(d));
    match over.flatten() {
        Some(TOO_MUCH..) => cases >= FEW_CASES,
        Some(_) => cases >= MIN_CASES,
        None => false,
    }
}

/// Whether the results of both versions cannot be compared, and what they
/// did differently is not known either.
fn incomparable(run: &super::ScenarioRun) -> bool {
    run.result.comparison == Comparison3::NotComparable && run.result.outside_change.is_none()
}

/// Whether a run stopped at a question no stub answers, or gave or left a
/// value that is not known behind one.
fn question_open(run: &super::ScenarioRun) -> bool {
    [&run.before, &run.after].iter().any(|r| {
        (r.status == RunStatus::Unknown || incomparable(run))
            && (r.unknown_calls.iter()).any(|n| n.starts_with('?') || reads_machine(n))
    })
}

/// A value for the clock or the machine (see [`reads_machine`]) in a run
/// that came to it only once its questions were answered.
fn machine_value(name: &str) -> Option<Value> {
    let values = match ENVIRONMENT_CALLS.iter().find(|(n, _)| *n == name) {
        Some((name, ty)) => environment_values(name, ty),
        None => {
            let ty = if name == "datetime.date.today" {
                "date"
            } else {
                "datetime"
            };
            candidates(Some(ty), &Literals::default(), 1, &[])?
        }
    };
    values.into_iter().next()
}

/// Runs `asked` with answers the runs give themselves (see
/// `Interp::answer_rest`) where no stub does. What they read of the clock or
/// the machine goes into `asked` and `machine`.
fn answers_itself(
    asked: &mut ScenarioSpec,
    machine: &mut BTreeMap<String, Value>,
    (before, after): (&dyn SimEnv, &dyn SimEnv),
    seed: u64,
) -> Result<super::ScenarioRun> {
    let seed = json(&Value::Int(seed as i64));
    asked.stubs.insert(super::ANSWER_REST.into(), seed);
    loop {
        let r = super::run_summary(asked, before, after)?;
        SPENT.with(|s| s.set(s.get() + r.before.steps + r.after.steps));
        // The clock, read where no round saw it.
        let reads: Vec<(String, Value)> = [&r.before, &r.after]
            .iter()
            .flat_map(|r| &r.unknown_calls)
            .filter(|n| reads_machine(n) && !asked.stubs.contains_key(*n))
            .filter_map(|n| Some((n.clone(), machine_value(n)?)))
            .collect();
        if reads.is_empty() {
            return Ok(r);
        }
        for (name, v) in reads {
            asked.stubs.insert(name.clone(), json(&v));
            machine.insert(name, v);
        }
    }
}

/// When a question holds up a case of the last round, the runs answer it and
/// those after it themselves, both versions alike, and the answers become
/// stubs of the case (see `ExploreOptions::answer_rest`): the first way of
/// answering that brings both versions to the end, or the first one, which
/// shows what else holds the case up.
fn answer_questions(
    run: &mut super::ScenarioRun,
    current: &mut ScenarioSpec,
    stub_values: &mut BTreeMap<String, TypedValue>,
    stub_raw: &mut BTreeMap<String, Value>,
    (before, after): (&dyn SimEnv, &dyn SimEnv),
    case: u64,
) -> Result<()> {
    if !question_open(run) {
        return Ok(());
    }
    let ended = |r: &crate::model::SideRun| matches!(r.status, RunStatus::Value | RunStatus::Error);
    let mut answers: BTreeMap<String, bool> = BTreeMap::new();
    let mut machine: BTreeMap<String, Value> = BTreeMap::new();
    for turn in 0..ANSWER_TURNS {
        let mut asked = current.clone();
        let seed = case + turn * 1_000;
        let r = answers_itself(&mut asked, &mut machine, (before, after), seed)?;
        let done = ended(&r.before) && ended(&r.after) && !incomparable(&r);
        if done || turn == 0 {
            answers = r
                .before
                .made_answers
                .into_iter()
                .chain(r.after.made_answers)
                .collect();
        }
        if done {
            break;
        }
    }
    if answers.is_empty() && machine.is_empty() {
        return Ok(());
    }
    let answers = answers.into_iter().map(|(k, a)| (k, Value::Bool(a)));
    for (key, v) in answers.chain(machine) {
        current.stubs.insert(key.clone(), json(&v));
        stub_values.insert(key.clone(), typed(&v));
        stub_raw.insert(key, v);
    }
    *run = super::run_summary(current, before, after)?;
    SPENT.with(|s| s.set(s.get() + run.before.steps + run.after.steps));
    Ok(())
}

/// How many ways of answering the open questions a case tries (see
/// `ExploreOptions::answer_rest`).
const ANSWER_TURNS: u64 = 2;
/// Cases of a round that run even when the share of the function is used up,
const MIN_CASES: usize = 8;
/// and those that do when they took this much more than the share.
const FEW_CASES: usize = 4;
const TOO_MUCH: u64 = 300_000;
/// Cases of the round that answers the open questions that all ran out of
/// steps before it leaves the others out.
const FEW_ENDLESS: usize = 2;
/// Rounds of stubbing calls whose result was unknown.
const MAX_STUB_ROUNDS: usize = 6;
/// The first rounds, which leave the functions of the analyzed code to run
/// once the questions before them are answered (see `to_answer`).
const QUESTION_ROUNDS: usize = 4;
/// Rounds that ended with their first cases, on top of those.
const MAX_TRIAL_ROUNDS: usize = 8;
/// The cases after which a round ends when none of them is settled.
const TRIAL_CASES: usize = 8;
/// Returned functions explored per level (see `call_returned_functions`).
const MAX_RETURNED_FUNCTIONS: usize = 3;
/// Fewest cases for a returned function, however few cases made it.
const MIN_RETURNED_CASES: usize = 8;
/// A round stops after this many cases when every one of them ended UNKNOWN
/// for the same reason and every pair of values of two dimensions was in
/// one of them: the rest would almost surely end the same way (see
/// `same_unknown_reason`). Every single value was not enough: a stub
/// round of uwsm's `append_to_cleanup_file` settled a case in five only
/// for some answers together.
const EARLY_STOP_CASES: usize = 8;
/// The share of settled cases a stub round may lose and still be kept when
/// it led to names not seen before (2 of 64 cases).
const ROUND_SLACK: f64 = 1.0 / 32.0;
/// At most this many unknown calls are stubbed per round.
const MAX_UNKNOWN_STUBS: usize = 4;

/// The reason every case ended UNKNOWN for, when there are at least
/// `EARLY_STOP_CASES` cases and it is one reason: the rule that made them
/// unknown, or why one version stopped in each of them (a version that
/// cannot build `self` from any value). Returned functions are called
/// after the rounds (`call_returned_functions`), which settles such cases:
/// every one of them counts.
fn same_unknown_reason(cases: &[ExploreCase]) -> Option<String> {
    /// The rule alone, without the names that differ in this case.
    fn rule(reason: &str) -> &str {
        [
            DIFFERENT_CALLS,
            MADE_UP_RESULTS,
            DIFFERENT_VALUES,
            DIFFERENT_QUESTIONS,
        ]
        .into_iter()
        .find(|r| reason.starts_with(r))
        .unwrap_or(reason)
    }
    if cases.len() < EARLY_STOP_CASES || cases.iter().any(|c| !c.unknown || gives_functions(c)) {
        return None;
    }
    fn one<'a>(
        cases: &'a [ExploreCase],
        get: impl Fn(&'a ExploreCase) -> Option<&'a str>,
    ) -> Option<&'a str> {
        let first = get(cases.first()?)?;
        cases.iter().all(|c| get(c) == Some(first)).then_some(first)
    }
    one(cases, |c| c.unknown_reason.as_deref().map(rule))
        .map(str::to_owned)
        .or_else(|| {
            one(cases, |c| c.before.reason.as_deref()).map(|r| format!("the old version: {r}"))
        })
        .or_else(|| {
            one(cases, |c| c.after.reason.as_deref()).map(|r| format!("the new version: {r}"))
        })
}

/// Why a function whose run executes the same code in both versions is not
/// explored.
pub const SAME_CODE: &str = "the code it runs is the same in both versions";

/// The classes of the objects `v` holds.
fn classes_in(v: &Value, out: &mut BTreeSet<String>) {
    match v {
        Value::Object(o) => {
            if out.insert(o.class.clone()) {
                for (_, v) in o.attrs.borrow().iter() {
                    classes_in(v, out);
                }
            }
        }
        Value::List(l) => l.borrow().iter().for_each(|v| classes_in(v, out)),
        Value::Tuple(t) => t.iter().for_each(|v| classes_in(v, out)),
        Value::Dict(d) => {
            for (k, v) in d.borrow().iter() {
                classes_in(k, out);
                classes_in(v, out);
            }
        }
        Value::Set(items, _) => items.borrow().iter().for_each(|v| classes_in(v, out)),
        Value::New(n) => {
            out.insert(n.class.clone());
            n.args.iter().for_each(|(_, v)| classes_in(v, out));
        }
        Value::Class(c) => {
            out.insert(c.to_string());
        }
        _ => {}
    }
}

/// The function has the same source in both versions (or exists in one).
fn unchanged(before: &dyn SimEnv, after: &dyn SimEnv, symbol: &str) -> bool {
    let text = |e: &dyn SimEnv| {
        e.function(symbol).map(|(d, _, m)| {
            use ruff_text_size::Ranged;
            m.text[d.range()].to_owned()
        })
    };
    match (text(before), text(after)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

/// Values a function returns literally (`return None`, `return 0`).
fn returned_literals(def: &StmtFunctionDef) -> Vec<Value> {
    struct Returns(Vec<Value>);
    impl Visitor<'_> for Returns {
        fn visit_stmt(&mut self, stmt: &Stmt) {
            match stmt {
                Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {}
                Stmt::Return(r) => {
                    let v = match r.value.as_deref() {
                        None => Some(Value::None),
                        Some(e) => literal_default(e),
                    };
                    if let Some(v) = v
                        && !self.0.iter().any(|x| x.same(&v))
                    {
                        self.0.push(v);
                    }
                }
                _ => walk_stmt(self, stmt),
            }
        }
    }
    let mut r = Returns(Vec::new());
    r.visit_body(&def.body);
    r.0
}

/// The element kinds of the tuples a function returns as a display
/// (`return name, len(rows)` gives `[None, Some("int")]`, see
/// [`expr_kind`]): one list per such `return` without a starred item.
fn returned_tuples(def: &StmtFunctionDef) -> Vec<Vec<Option<&'static str>>> {
    struct Returns(Vec<Vec<Option<&'static str>>>);
    impl Visitor<'_> for Returns {
        fn visit_stmt(&mut self, stmt: &Stmt) {
            match stmt {
                Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {}
                Stmt::Return(r) => {
                    if let Some(Expr::Tuple(t)) = r.value.as_deref()
                        && !t.elts.iter().any(|e| matches!(e, Expr::Starred(_)))
                    {
                        self.0.push(t.elts.iter().map(expr_kind).collect());
                    }
                }
                _ => walk_stmt(self, stmt),
            }
        }
    }
    let mut r = Returns(Vec::new());
    r.visit_body(&def.body);
    r.0
}

/// An `except` clause that catches `TypeError`: by name, in a tuple, as
/// `Exception` or `BaseException`, or bare.
fn catches_type_error(h: &ast::ExceptHandler) -> bool {
    let ast::ExceptHandler::ExceptHandler(h) = h;
    let named = |e: &Expr| {
        matches!(e, Expr::Name(n)
            if matches!(n.id.as_str(), "TypeError" | "Exception" | "BaseException"))
    };
    match h.type_.as_deref() {
        None => true,
        Some(Expr::Tuple(t)) => t.elts.iter().any(named),
        Some(e) => named(e),
    }
}

/// The numbers of names `def` unpacks the result of a call to `callee`
/// (matched by its last name) into: `a, b = callee(...)`, also through a
/// name the call is assigned to (`pair = callee(...)`, then `a, b = pair`).
fn unpack_counts(def: &StmtFunctionDef, callee: &str) -> BTreeSet<usize> {
    fn unpacked(targets: &[Expr]) -> Option<usize> {
        let [target] = targets else { return None };
        let elts = match target {
            Expr::Tuple(t) => &t.elts,
            Expr::List(l) => &l.elts,
            _ => return None,
        };
        (!elts.iter().any(|e| matches!(e, Expr::Starred(_)))).then_some(elts.len())
    }
    struct Calls<'a> {
        last: &'a str,
        names: Vec<String>,
        counts: BTreeSet<usize>,
    }
    impl Visitor<'_> for Calls<'_> {
        fn visit_stmt(&mut self, stmt: &Stmt) {
            if let Stmt::Assign(a) = stmt
                && is_call_to(&a.value, self.last)
            {
                match (unpacked(&a.targets), a.targets.as_slice()) {
                    (Some(n), _) => {
                        self.counts.insert(n);
                    }
                    (None, [Expr::Name(n)]) => self.names.push(n.id.to_string()),
                    _ => {}
                }
            }
            walk_stmt(self, stmt);
        }
    }
    struct Names<'a> {
        names: &'a [String],
        counts: BTreeSet<usize>,
    }
    impl Visitor<'_> for Names<'_> {
        fn visit_stmt(&mut self, stmt: &Stmt) {
            if let Stmt::Assign(a) = stmt
                && matches!(a.value.as_ref(), Expr::Name(n) if self.names.iter().any(|x| x == n.id.as_str()))
                && let Some(n) = unpacked(&a.targets)
            {
                self.counts.insert(n);
            }
            walk_stmt(self, stmt);
        }
    }
    let last = callee.rsplit('.').next().unwrap_or(callee);
    if !calls_named(def, last) {
        return BTreeSet::new();
    }
    let mut calls = Calls {
        last: callee.rsplit('.').next().unwrap_or(callee),
        names: Vec::new(),
        counts: BTreeSet::new(),
    };
    calls.visit_body(&def.body);
    if !calls.names.is_empty() {
        let mut names = Names {
            names: &calls.names,
            counts: BTreeSet::new(),
        };
        names.visit_body(&def.body);
        let found = names.counts;
        calls.counts.extend(found);
    }
    calls.counts
}

/// Whether the class named `label` gives its objects the attribute `name`
/// and the change is in it: a property that runs changed code, or a
/// constant with another value.
fn changed_in_class(
    before: &dyn SimEnv,
    after: &dyn SimEnv,
    label: &str,
    name: &str,
    changed: Option<&super::funcs::ChangedMembers>,
) -> bool {
    let (b, a) = (before.enums(), after.enums());
    let getter = |e: &'_ EnumIndex| {
        e.method_of_named(label, name)
            .filter(|(_, k)| matches!(*k, "property" | "cached_property"))
            .map(|(s, _)| s)
    };
    match (getter(b), getter(a)) {
        (Some(x), Some(y)) => {
            x != y || !unchanged(before, after, &x) || changed.is_some_and(|c| c.reaches(&x))
        }
        (None, None) => match (
            class_constant(before, label, name),
            class_constant(after, label, name),
        ) {
            (Some(x), Some(y)) => !x.same(&y),
            _ => false,
        },
        // An attribute in one version, a property in the other.
        _ => b.named_classes(label).next().is_some() && a.named_classes(label).next().is_some(),
    }
}

/// An object that stands for a value from outside the analyzed code in a
/// stub (an item of what `helper()` returns): attributes, calls and
/// operators on it give such values too, so no made-up number raises an
/// error the code never raises.
fn outside_stub(label: &str) -> Value {
    crate::languages::python::value::synthesized_object(label, Vec::new())
}

/// Stub values for a call to `callee` whose result is unpacked into `n`
/// names: tuples of `n` items, of the kinds that the function's own
/// `return a, b` statements of that size give where they say (see
/// [`returned_tuples`]), otherwise objects that stand for values from
/// outside (see [`outside_stub`]).
fn tuple_stubs(
    n: usize,
    shapes: &[Vec<Option<&'static str>>],
    callee: &str,
    lits: &Literals,
    envs: &[&dyn SimEnv],
) -> Vec<Value> {
    let name = callee.rsplit('.').next().unwrap_or(callee);
    let sized: Vec<&Vec<Option<&'static str>>> = shapes.iter().filter(|s| s.len() == n).collect();
    let mut per: Vec<Vec<Value>> = Vec::new();
    for i in 0..n {
        let kinds: BTreeSet<&'static str> = sized
            .iter()
            .filter_map(|s| s[i])
            .filter(|k| *k != "tuple")
            .collect();
        let mut values = if kinds.is_empty() {
            Vec::new()
        } else {
            values_of_kinds(&kinds, lits, envs)
        };
        if kinds.is_empty() || sized.iter().any(|s| s[i].is_none_or(|k| k == "tuple")) {
            values.insert(0, outside_stub(&format!("{name}()[{i}]")));
        }
        values.truncate(3);
        per.push(values);
    }
    let base: Vec<Value> = per.iter().map(|c| c[0].clone()).collect();
    let mut out = vec![Value::tuple(base.clone())];
    for (i, c) in per.iter().enumerate() {
        for v in c.iter().skip(1) {
            let mut items = base.clone();
            items[i] = v.clone();
            push(&mut out, Value::tuple(items));
        }
    }
    out.truncate(MAX_VALUES_PER_STUB);
    out
}

/// The kind of value an expression gives when it is plain: `int(...)`,
/// `len(...)` and int literals are `int`, a comparison is `bool`, an
/// f-string is `str` and so on. `None` when it is not plain (a name, an
/// outside call, `a or b`).
fn expr_kind(e: &Expr) -> Option<&'static str> {
    Some(match e {
        Expr::NoneLiteral(_) => "None",
        Expr::BooleanLiteral(_) | Expr::Compare(_) => "bool",
        Expr::UnaryOp(u) if u.op == ruff_python_ast::UnaryOp::Not => "bool",
        Expr::UnaryOp(u)
            if matches!(
                u.op,
                ruff_python_ast::UnaryOp::USub | ruff_python_ast::UnaryOp::UAdd
            ) && matches!(u.operand.as_ref(), Expr::NumberLiteral(_)) =>
        {
            expr_kind(&u.operand)?
        }
        Expr::NumberLiteral(n) => match n.value {
            ruff_python_ast::Number::Int(_) => "int",
            ruff_python_ast::Number::Float(_) => "float",
            ruff_python_ast::Number::Complex { .. } => return None,
        },
        Expr::StringLiteral(_) | Expr::FString(_) => "str",
        Expr::List(_) | Expr::ListComp(_) => "list",
        Expr::Tuple(_) => "tuple",
        Expr::Dict(_) | Expr::DictComp(_) => "dict",
        Expr::Call(c) => match c.func.as_ref() {
            Expr::Name(n) => match n.id.as_str() {
                "int" | "len" | "hash" | "ord" => "int",
                "float" => "float",
                "str" | "repr" | "chr" | "hex" | "oct" | "bin" => "str",
                "bool" | "isinstance" | "issubclass" | "callable" | "hasattr" | "any" | "all" => {
                    "bool"
                }
                "list" | "sorted" => "list",
                "tuple" => "tuple",
                "dict" => "dict",
                _ => return None,
            },
            // `"…".join(...)`, `"…".format(...)`.
            Expr::Attribute(a)
                if matches!(a.value.as_ref(), Expr::StringLiteral(_))
                    && matches!(a.attr.id.as_str(), "join" | "format") =>
            {
                "str"
            }
            _ => return None,
        },
        _ => return None,
    })
}

/// The kinds of value a function can return, read from its `return`
/// statements (see [`expr_kind`]). `None` when one of them is not plain or
/// the function is a generator: then anything may come back.
fn return_kinds(def: &StmtFunctionDef) -> Option<BTreeSet<&'static str>> {
    /// Whether the end of `body` cannot be reached (it returns or raises).
    fn ends(body: &[Stmt]) -> bool {
        match body.last() {
            Some(Stmt::Return(_) | Stmt::Raise(_)) => true,
            Some(Stmt::If(i)) => {
                ends(&i.body)
                    && i.elif_else_clauses.last().is_some_and(|c| c.test.is_none())
                    && i.elif_else_clauses.iter().all(|c| ends(&c.body))
            }
            Some(Stmt::While(w)) => {
                matches!(w.test.as_ref(), Expr::BooleanLiteral(b) if b.value)
            }
            _ => false,
        }
    }
    struct Kinds {
        kinds: BTreeSet<&'static str>,
        plain: bool,
    }
    impl Visitor<'_> for Kinds {
        fn visit_stmt(&mut self, stmt: &Stmt) {
            match stmt {
                Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {}
                Stmt::Return(r) => match r.value.as_deref().map_or(Some("None"), expr_kind) {
                    Some(k) => {
                        self.kinds.insert(k);
                    }
                    None => self.plain = false,
                },
                _ => walk_stmt(self, stmt),
            }
        }
        fn visit_expr(&mut self, expr: &Expr) {
            match expr {
                Expr::Yield(_) | Expr::YieldFrom(_) => self.plain = false,
                Expr::Lambda(_) => {}
                _ => ruff_python_ast::visitor::walk_expr(self, expr),
            }
        }
    }
    if def.is_async {
        return None;
    }
    let mut k = Kinds {
        kinds: BTreeSet::new(),
        plain: true,
    };
    k.visit_body(&def.body);
    if !ends(&def.body) {
        k.kinds.insert("None");
    }
    k.plain.then_some(k.kinds)
}

/// The kind [`return_kinds`] names for a value.
fn kind_of_value(v: &Value) -> &'static str {
    match v {
        Value::None => "None",
        Value::Bool(_) => "bool",
        Value::Int(_) | Value::BigInt(_) => "int",
        Value::Float(_) => "float",
        Value::Str(_) => "str",
        Value::List(_) => "list",
        Value::Tuple(_) => "tuple",
        Value::Dict(_) => "dict",
        _ => "?",
    }
}

/// Stub values of the kinds a function can return (see [`return_kinds`]).
fn values_of_kinds(
    kinds: &BTreeSet<&'static str>,
    lits: &Literals,
    envs: &[&dyn SimEnv],
) -> Vec<Value> {
    let mut per: Vec<Vec<Value>> = Vec::new();
    for k in kinds {
        per.push(match *k {
            "None" => vec![Value::None],
            "int" | "float" | "bool" | "str" => {
                candidates(Some(k), lits, MAX_VALUES_PER_STUB, envs).unwrap_or_default()
            }
            "list" => vec![Value::list(Vec::new()), Value::list(vec![Value::Int(0)])],
            "tuple" => vec![Value::tuple(Vec::new())],
            "dict" => vec![Value::dict(Vec::new())],
            _ => Vec::new(),
        });
    }
    // Every kind early.
    let mut out = Vec::new();
    for i in 0..MAX_VALUES_PER_STUB {
        for p in &per {
            if let Some(v) = p.get(i) {
                push(&mut out, v.clone());
            }
        }
    }
    out
}

struct ExploreOptions<'a> {
    fixed_stubs: &'a BTreeMap<String, Value>,
    max_cases: usize,
    preferred: &'a [Inputs],
    /// Values the repository passes to the entry (tests, call sites).
    samples: Option<&'a BTreeMap<String, Vec<Value>>>,
    /// The entry is a function another one returns: each case first runs
    /// one of these cases of that function (in turn) and calls what it
    /// returned with the entry's inputs (see `call_returned_functions`).
    made_by: &'a [ExploreCase],
    /// What the change does to classes: given, the entry is explored only
    /// if its run is not the same code in both versions.
    changed: Option<&'a super::funcs::ChangedMembers>,
    /// Have the cases of this round that a question holds up answer it (and
    /// those after it) themselves, and keep the others: the last round.
    answer_rest: Option<&'a Exploration>,
    /// End the round after [`TRIAL_CASES`] cases when all of them stop on
    /// values a next round can give.
    trial: bool,
    /// Whether parameters whose type nothing tells, of the function and of
    /// the constructor of `self`, and attributes of the inputs get objects
    /// from outside the analyzed code (see `turned_away`).
    untyped_as_objects: bool,
    /// Whether inputs are values from outside the analyzed code, which stand
    /// for any value (see `reach`).
    any_inputs: bool,
    /// Whether those of the classes of the analyzed code are, too.
    stand_ins: bool,
    /// Whether the constructor of `self` goes on after what fails in it (see
    /// `not_built`).
    unfinished: bool,
    /// The class of `self`, when not the method's own (see
    /// `ChangedMembers::subclass_running`).
    receiver: Option<&'a str>,
    /// Keys to try first for some inputs (see `lookups`).
    keys: Option<&'a BTreeMap<String, Vec<Value>>>,
    /// Attributes and names of modules to give a value (see `places`).
    places: Option<&'a BTreeSet<String>>,
    /// Values no input could be built with (see `unbuilt`).
    refused: Option<&'a unbuilt::Refused>,
    /// Whether the first few outside calls at one place each have answers of
    /// their own (see `Interp::answer_apart`).
    apart: bool,
    /// The changed statement the cases go to.
    towards: Option<&'a towards::Towards>,
    /// Parameters the decorators of the function give (see `handed`).
    handed: Option<&'a BTreeSet<String>>,
}

fn accepts_new_input(annotation: Option<&str>, value: &Value) -> bool {
    match annotation {
        None | Some("Any" | "object" | "?") => true,
        Some("float") => matches!(value, Value::Int(_) | Value::Float(_)),
        Some(ty) if ty.starts_with("optional:") => {
            matches!(value, Value::None) || accepts_new_input(ty.strip_prefix("optional:"), value)
        }
        Some(ty) if ty.starts_with("union:") => ty
            .strip_prefix("union:")
            .and_then(|json| serde_json::from_str::<Vec<String>>(json).ok())
            .is_some_and(|types| types.iter().any(|ty| accepts_new_input(Some(ty), value))),
        Some("number") => matches!(value, Value::Int(_) | Value::Float(_)),
        Some(ty) => matches!(ty, "int" | "bool" | "str") && ty == value.type_tag(),
    }
}

/// The value of a case, when it is a plain one.
fn primitive(value: &TypedValue) -> Option<Value> {
    match value.ty {
        "NoneType" => Some(Value::None),
        "bool" => match value.repr.as_str() {
            "True" => Some(Value::Bool(true)),
            "False" => Some(Value::Bool(false)),
            _ => None,
        },
        "int" => value.repr.parse().ok().map(Value::Int),
        "float" => value
            .repr
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .map(Value::Float),
        "str" => value.text.as_deref().map(Value::str),
        _ => None,
    }
}

fn input_index(values: &[Value], value: &Value) -> Option<usize> {
    values
        .iter()
        .position(|v| v.type_tag() == value.type_tag() && v.same(value))
}

fn prefer_inputs(
    dims: &mut [Dimension],
    params: &[Parameter],
    preferred: &[Inputs],
) -> Vec<Vec<usize>> {
    let mut vectors = Vec::new();
    for inputs in preferred {
        let supported = inputs.iter().all(|(parameter, value)| {
            let annotation = params
                .iter()
                .find(|(name, _, _)| name == parameter)
                .and_then(|(_, annotation, _)| annotation.as_deref());
            dims.iter()
                .find(|(name, kind, _)| name == parameter && *kind == "input")
                .is_some_and(|(_, _, values)| {
                    input_index(values, value).is_some() || accepts_new_input(annotation, value)
                })
        });
        if !supported {
            continue;
        }
        let mut vector = vec![0; dims.len()];
        let mut present = false;
        for (i, (name, kind, values)) in dims.iter_mut().enumerate() {
            if *kind == "input"
                && let Some(value) = inputs.get(name)
            {
                present = true;
                vector[i] = input_index(values, value).unwrap_or_else(|| {
                    values.push(value.clone());
                    values.len() - 1
                });
            }
        }
        if present && !vectors.contains(&vector) {
            vectors.push(vector);
        }
    }
    vectors
}

/// A case a name held up: the index of the value it ran on in each
/// dimension (by kind and name), and the names.
type Held = (BTreeMap<(&'static str, String), usize>, BTreeSet<String>);

/// The stubs and questions of a round, and its cases that did not settle.
type Ran = (BTreeSet<String>, Vec<Held>);

/// A round left behind: its stubs and questions, the names that held up
/// its cases, and those cases with the values they ran on.
type LeftBehind = (BTreeSet<String>, Vec<(String, usize)>, Vec<Held>);

/// Cases of an earlier round held up by names this round gives values to,
/// run again with each value of those names and the rest as before: the
/// path to a question asked deep in the code (after other answers and
/// inputs that reach it) is rare among the sampled combinations, and a
/// question would otherwise take the place of the cases that reach it.
fn follow_vectors(dims: &[Dimension], earlier: &[Held], limit: usize) -> Vec<Vec<usize>> {
    let mut out: Vec<Vec<usize>> = Vec::new();
    for (at, names) in earlier {
        if out.len() >= limit {
            break;
        }
        let answered: Vec<usize> = dims
            .iter()
            .enumerate()
            .filter(|(_, (name, kind, _))| {
                *kind == "stub" && names.contains(name) && !at.contains_key(&(*kind, name.clone()))
            })
            .map(|(d, _)| d)
            .collect();
        if answered.is_empty() {
            continue;
        }
        let mut base = Vec::with_capacity(dims.len());
        let mut fits = true;
        for (name, kind, values) in dims {
            match at.get(&(*kind, name.clone())) {
                Some(&i) if i < values.len() => base.push(i),
                Some(_) => fits = false,
                None => base.push(0),
            }
        }
        if !fits {
            continue;
        }
        // Each value of the first answered name, the others at their first.
        let mut vectors = vec![base];
        for &d in answered.iter().take(2) {
            let mut grown = Vec::new();
            for v in &vectors {
                for i in 0..dims[d].2.len() {
                    let mut w = v.clone();
                    w[d] = i;
                    grown.push(w);
                }
            }
            vectors = grown;
        }
        for v in vectors {
            if out.len() < limit && !out.contains(&v) {
                out.push(v);
            }
        }
    }
    out
}

/// A record parameter tried field by field: its name, its class, the inputs
/// of its fields, and the one that says whether it is there at all.
type FieldByField = (String, String, RecordDef, Vec<usize>, Option<usize>);

#[allow(clippy::too_many_arguments)]
fn explore_round(
    before: &dyn SimEnv,
    after: &dyn SimEnv,
    entry: &str,
    options: &ExploreOptions<'_>,
    unknown_stubs: &BTreeSet<String>,
    earlier: &[Held],
    found: &mut Vec<(String, usize)>,
    held: &mut Vec<Held>,
) -> Result<Exploration> {
    let &ExploreOptions {
        fixed_stubs,
        max_cases,
        preferred,
        samples,
        made_by,
        changed,
        answer_rest,
        untyped_as_objects,
        any_inputs,
        stand_ins,
        unfinished,
        trial,
        receiver,
        keys,
        places,
        refused,
        apart,
        towards,
        handed,
    } = options;
    let skipped = |reason: String| Exploration::skipped(entry, reason);
    let builds = || !stand_ins && towards.is_none_or(towards::Towards::builds_objects);
    let finite = |ty: Option<&str>| reach::finite(ty, builds);
    // A method gets `self` from its class's constructor.
    let mut self_class: Option<String> = None;
    // A method of an Enum class: its first parameter is a member.
    let mut member_of: Option<Vec<Value>> = None;
    let mut skip_first = false;
    if before.is_method(entry) || after.is_method(entry) {
        match method_kind(after, entry).or_else(|| method_kind(before, entry)) {
            // One that was returned (`return self._load`) has its object.
            Some(MethodKind::Instance(_) | MethodKind::Member(_)) if !made_by.is_empty() => {
                skip_first = true;
            }
            Some(MethodKind::Instance(class)) => {
                self_class = Some(match receiver {
                    Some(heir) => heir.to_owned(),
                    None => concrete_receiver(&class, entry, &[after, before]).unwrap_or(class),
                })
            }
            Some(MethodKind::Member(class)) => {
                let members = members_in_both(&class, entry, [before, after]);
                if members.is_empty() {
                    return Ok(skipped(format!("no member of {class} is in both versions")));
                }
                member_of = Some(members);
            }
            Some(MethodKind::Static) => {}
            // `cls` is bound to the class by the evaluator.
            Some(MethodKind::Class) => skip_first = true,
            None => {
                return Ok(skipped(method_skip_reason(before, after, entry)));
            }
        }
    }
    match (
        before.function(entry).is_some(),
        after.function(entry).is_some(),
    ) {
        (false, false) => return Ok(skipped("not a function that can be simulated".into())),
        (false, true) => {
            return Ok(skipped(
                "added by this change: there is no old version to compare; its callers are explored".into(),
            ));
        }
        (true, false) => {
            return Ok(skipped(
                "removed by this change: there is no new version to compare; its callers are explored".into(),
            ));
        }
        (true, true) => {}
    }
    // Parameters: union of both versions, annotation from the newer one.
    let mut params: Vec<Parameter> = Vec::new();
    // Parameters with no default that only one version takes (a renamed
    // parameter, a table the old version built itself and the new one is
    // given): no input reaches both versions the same way.
    let mut one_sided: Vec<String> = Vec::new();
    for env in [after, before] {
        let module = env.module_of(entry).unwrap_or_default().to_owned();
        if let Some((def, _, _)) = env.function(entry) {
            let p = &def.parameters;
            for pd in p
                .posonlyargs
                .iter()
                .chain(p.args.iter())
                .chain(p.kwonlyargs.iter())
            {
                let name = pd.parameter.name.id.to_string();
                let is_self = (self_class.is_some() || member_of.is_some() || skip_first)
                    && p.posonlyargs
                        .iter()
                        .chain(p.args.iter())
                        .next()
                        .is_some_and(|first| first.parameter.name.id == pd.parameter.name.id);
                if is_self || handed.is_some_and(|h| h.contains(&name)) {
                    continue;
                }
                // A parameter with a default that one version does not take
                // stays at its default: the other version cannot receive it.
                if [after, before]
                    .iter()
                    .any(|e| !function_accepts(*e, entry, &name))
                {
                    if pd.default.is_none() && !one_sided.contains(&name) {
                        one_sided.push(name.clone());
                    }
                    continue;
                }
                if !params.iter().any(|x| x.0 == name) {
                    let default = pd.default.as_deref().and_then(literal_default);
                    params.push((
                        name.clone(),
                        telling(annotation_type(
                            env,
                            &module,
                            pd.parameter.annotation.as_deref(),
                        ))
                        .or_else(|| {
                            let unset = matches!(default, None | Some(Value::None));
                            let class = || members::compared(env, entry, &name, None);
                            unset.then(class).flatten()
                        })
                        .or_else(|| {
                            // Used as an object of a class not shown
                            // here: no builtin type fits.
                            if object_use(def, &name).is_object() {
                                None
                            } else {
                                infer_from_usage(def, &name)
                            }
                        }),
                        default,
                    ));
                }
            }
        }
    }
    if before.function(entry).is_none() && after.function(entry).is_none() {
        return Ok(skipped("not a function in either version".into()));
    }
    if !one_sided.is_empty() {
        let names: Vec<String> = one_sided.iter().map(|n| format!("'{n}'")).collect();
        return Ok(skipped(format!(
            "the parameters changed: {} with no default {} taken by one version only, so no input reaches both versions alike; its callers are explored",
            names.join(", "),
            if names.len() == 1 { "is" } else { "are" }
        )));
    }
    let mut lits = Literals {
        ints: BTreeSet::new(),
        floats: Vec::new(),
        strs: Vec::new(),
        compared: 0,
        special: Vec::new(),
        built: changed.map_or_else(Default::default, |c| c.built.clone()),
        unfinished,
        sided: Vec::new(),
        members: Vec::new(),
        reads: BTreeSet::new(),
        attributes: nested::of_attributes(&[after, before], &[entry.to_owned()]),
    };
    let mut clocks: BTreeSet<String> = BTreeSet::new();
    let mut functions: BTreeSet<String> = BTreeSet::new();
    let mut parses_urls = false;
    let mut makes_paths = false;
    let mut documented_urls: Vec<String> = Vec::new();
    // The literals each version compares with, for the values a change
    // adds to a dispatch or takes from it (`one_sided`).
    let mut compared: [BTreeSet<String>; 2] = Default::default();
    let mut named: [Vec<Value>; 2] = Default::default();
    for (side, env) in [before, after].into_iter().enumerate() {
        for f in closure(env, entry) {
            if let Some((def, _, parsed)) = env.function(&f) {
                lits.visit_body(&def.body);
                let mut own = Literals::default();
                own.visit_body(&def.body);
                compared[side].extend(own.strs.iter().take(own.compared).cloned());
                if let Some(Stmt::Expr(e)) = def.body.first()
                    && let Expr::StringLiteral(doc) = e.value.as_ref()
                {
                    for url in doc_urls(doc.value.to_str()) {
                        if !documented_urls.contains(&url) {
                            documented_urls.push(url);
                        }
                    }
                }
                // Module constants the function reads are boundaries too.
                let module = env.module_of(&f).unwrap_or_default();
                let imported = local_aliases(parsed, module, def);
                let resolve = |parts: &[&str]| members::full_name(env, module, &imported, parts);
                let mut names = Names(Vec::new(), Vec::new());
                names.visit_body(&def.body);
                for parts in names.0 {
                    let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
                    let full = resolve(&parts);
                    if let Some(v) = full.as_deref().and_then(|full| env.enums().constant(full)) {
                        lits.add(&v);
                    }
                    if let Some((m, _)) = full.as_deref().and_then(|f| members::member(env, f))
                        && !named[side].iter().any(|x| x.same(&m))
                    {
                        named[side].push(m);
                    }
                    if let Some(full) = full {
                        if matches!(
                            full.as_str(),
                            "urllib.parse.urlsplit" | "urllib.parse.urlparse"
                        ) {
                            parses_urls = true;
                        }
                        if matches!(
                            full.as_str(),
                            "pathlib.Path"
                                | "pathlib.PurePath"
                                | "pathlib.PosixPath"
                                | "pathlib.PurePosixPath"
                        ) {
                            makes_paths = true;
                        }
                        if CLOCK_CALLS.contains(&full.as_str())
                            || ENVIRONMENT_CALLS.iter().any(|(n, _)| *n == full)
                        {
                            clocks.insert(full);
                        } else if matches!(
                            full.as_str(),
                            "sys.stdout.isatty" | "sys.stderr.isatty" | "sys.stdin.isatty"
                        ) {
                            clocks.insert("io.TextIOWrapper.isatty".into());
                        } else if matches!(full.as_str(), "os.path.abspath" | "posixpath.abspath") {
                            // A relative path joins the working directory.
                            clocks.insert("os.getcwd".into());
                        }
                    }
                }
                for (parts, args, kwargs) in names.1 {
                    let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
                    if let Some(full) = resolve(&parts)
                        && STDLIB_CALLS.contains(&full.as_str())
                        && let Flow::Value(v) = stdlib_construct(&full, &args, &kwargs)
                    {
                        lits.add(&v);
                    }
                }
            }
            functions.insert(f);
        }
    }
    // Compared with in one version only, the added ones first: `section in
    // (..., "indexers")` dispatches on a value the old version turns away.
    let one_sided: Vec<Value> = compared[1]
        .difference(&compared[0])
        .chain(compared[0].difference(&compared[1]))
        .take(MAX_VALUES_PER_STUB - 2)
        .map(|s| Value::str(s))
        .collect();
    let in_both = |m: &&Value| named.iter().all(|side| side.iter().any(|x| x.same(m)));
    let (both, one): (Vec<&Value>, Vec<&Value>) = named.iter().flatten().partition(in_both);
    lits.members = one.into_iter().chain(both).cloned().collect();
    lits.sided = sided::values([before, after], entry, options.changed);
    if parses_urls {
        lits.add_urls(&documented_urls);
    }
    if makes_paths {
        lits.add_paths();
    }
    places::reads(&lits.reads);
    let mut dims: Vec<(String, &'static str, Vec<Value>)> = Vec::new();
    // Record parameters are explored field by field (`order.status`, ...),
    // so that field values combine like separate inputs.
    let mut groups: Vec<FieldByField> = Vec::new();
    // `self` of a method: dataclass fields, or the constructor's parameters.
    // (parameter, class, constructor argument -> dimension index)
    let mut ctor_group: Option<CtorGroup> = None;
    let self_name = [after, before]
        .iter()
        .find_map(|e| {
            let (d, _, _) = e.function(entry)?;
            let p = &d.parameters;
            p.posonlyargs
                .iter()
                .chain(p.args.iter())
                .next()
                .map(|x| x.parameter.name.id.to_string())
        })
        .unwrap_or_else(|| "self".into());
    // The entry's definitions in both versions (for usage analysis).
    let entry_defs: Vec<&StmtFunctionDef> = [after, before]
        .iter()
        .filter_map(|e| e.function(entry).map(|(d, _, _)| d))
        .collect();
    // What they compare with None can be None, whatever the annotation says.
    let nones = Nones::of(entry_defs.iter().copied());
    if let Some(mut members) = member_of {
        members.truncate(MAX_VALUES_PER_INPUT);
        dims.push((self_name, "input", members));
    } else if let Some(class) = &self_class {
        let def = [after, before]
            .iter()
            .find_map(|e| e.enums().module_record(class).cloned());
        match def {
            Some(def)
                if def.kind != RecordKind::Plain && !def.own_init()
                    || models::model_of(class, &[after, before]).is_some() =>
            {
                let Some((def, per)) = record_fields(class, &lits, &[after, before]) else {
                    return Ok(skipped(format!(
                        "fields of {class} have types outside the simulation subset"
                    )));
                };
                let mut idx = Vec::new();
                for (f, values) in def.fields.iter().zip(per) {
                    idx.push(dims.len());
                    dims.push((format!("{self_name}.{}", f.name), "field", values));
                }
                groups.push((self_name, class.clone(), def, idx, None));
            }
            // `__init__` itself gets an object without attributes.
            Some(_)
                if [after, before]
                    .iter()
                    .all(|e| e.enums().starts_blank(class, entry)) =>
            {
                ctor_group = Some((self_name, class.clone(), Vec::new()));
            }
            Some(_) => {
                let mut args = Vec::new();
                let mut unavailable = None;
                let ctor = [after, before].iter().find_map(|e| {
                    let (symbol, _) = e.enums().find_method(class, "__init__")?;
                    let (d, _, _) = e.function(&symbol)?;
                    Some((*e, symbol, d))
                });
                let mut renamed: Vec<objects::OnlyThere> = Vec::new();
                let (mut given, mut shared) = (Vec::new(), 0);
                if let Some((env, ..)) = &ctor {
                    let env = *env;
                    let all = objects::taken(env, class).unwrap_or_default();
                    given.extend(all.into_iter().map(|x| (env, x)));
                    shared = given.len();
                    // What the constructor of the other version cannot do
                    // without (`loop` before the change).
                    for one in objects::only_there(class, env, before) {
                        match one.stands_for {
                            Some(_) => renamed.push(one),
                            None => given.push((before, one.takes)),
                        }
                    }
                }
                if !given.is_empty() {
                    for (at, (env, takes)) in given.into_iter().enumerate() {
                        let (module, d, pd) = (takes.module, takes.def, takes.parameter);
                        lits.visit_body(&d.body);
                        let pname = pd.parameter.name.id.to_string();
                        // A parameter only one version's constructor takes:
                        // with a default it keeps that default, so both
                        // versions build the same object.
                        if pd.default.is_some()
                            && [after, before]
                                .iter()
                                .any(|e| !constructor_accepts(*e, class, &pname))
                        {
                            continue;
                        }
                        let declared = telling(annotation_type(
                            env,
                            &module,
                            pd.parameter.annotation.as_deref(),
                        ));
                        // An object of a class not shown here (a logger, a
                        // client): numbers would only raise made-up errors.
                        let object = declared.is_none()
                            && [after, before].iter().any(|e| {
                                e.enums()
                                    .find_method(class, "__init__")
                                    .and_then(|(symbol, _)| e.function(&symbol))
                                    .is_some_and(|(d, _, _)| {
                                        ctor_param_is_object(*e, class, d, &pname)
                                    })
                            });
                        let untyped = declared.is_none();
                        let ty = declared
                            .or_else(|| infer_from_usage(d, &pname))
                            .or_else(|| ctor_param_usage(env, class, d, &pname));
                        let object = object
                            || (untyped_as_objects
                                && untyped
                                && ty.is_none()
                                && pd.default.is_none());
                        let default = pd.default.as_deref().and_then(literal_default);
                        // A default the code builds (`log_options=
                        // Logger.Options()`) with nothing else to go by, or
                        // for an object: the parameter keeps that default;
                        // generated numbers would only raise made-up errors
                        // in the constructor.
                        if matches!(pd.default.as_deref(), Some(Expr::Call(_)))
                            && (object || ty.is_none())
                            && constructor_parameter_has_default(before, class, &pname)
                        {
                            continue;
                        }
                        let generated = if object || any_inputs && !finite(ty.as_deref()) {
                            Some(vec![external_input(&pname)])
                        } else {
                            let envs: [&dyn SimEnv; 2] = [after, before];
                            let ty = ty.as_deref();
                            named::candidates_named(ty, &pname, &lits, 4, &envs).or_else(|| {
                                // A function or an object from outside the
                                // analyzed code (`on_save: Callable[[str],
                                // None]`, `session: AsyncClient`), as for the
                                // entry's own parameters. One with a default
                                // keeps that.
                                if ty.is_none_or(|t| !t.ends_with("Callable"))
                                    && pd.default.is_some()
                                {
                                    return None;
                                }
                                let (nullable, label) = opaque_class(ty?)?;
                                let label = match label.as_str() {
                                    "Callable" => &pname,
                                    _ => &label,
                                };
                                let mut values = vec![external_input(label)];
                                if nullable {
                                    values.push(Value::None);
                                }
                                Some(values)
                            })
                        };
                        let Some(mut values) = generated else {
                            if pd.default.is_some()
                                && constructor_parameter_has_default(before, class, &pname)
                            {
                                continue;
                            }
                            unavailable = Some(pname);
                            break;
                        };
                        if let Some(dv) = default {
                            values.retain(|v| !v.same(&dv));
                            values.insert(0, dv);
                            values.truncate(4);
                        }
                        let asked = [after, before].iter().any(|e| {
                            let init = e.enums().find_method(class, "__init__");
                            let init = init.and_then(|(s, _)| e.function(&s));
                            init.is_some_and(|(d, ..)| Nones::of_argument(d, &pname, &entry_defs))
                        });
                        if asked {
                            with_none(&mut values, 4);
                        }
                        if at >= shared {
                            // Read by one version alone: one value will do.
                            values.truncate(1);
                        }
                        args.push((pname.clone(), dims.len()));
                        dims.push((format!("{self_name}.{pname}"), "field", values));
                    }
                }
                // `def __init__(self, **config)`: the keys the code reads.
                if let Some((_, symbol, d)) = &ctor
                    && let Some(config) = &d.parameters.kwarg
                    && unavailable.is_none()
                {
                    let envs: [&dyn SimEnv; 2] = [after, before];
                    let options = nested::of_options(&envs, symbol, &config.name.id, &lits);
                    for (key, values) in options {
                        let taken = |e: &&dyn SimEnv| constructor_accepts(*e, class, &key);
                        if args.iter().all(|(n, _)| *n != key) && envs.iter().all(taken) {
                            let values = match any_inputs {
                                true => vec![external_input(&key)],
                                false => values,
                            };
                            args.push((key.clone(), dims.len()));
                            dims.push((format!("{self_name}.{key}"), "field", values));
                        }
                    }
                }
                // A renamed parameter gets the same value under both names.
                for one in &renamed {
                    let of = args
                        .iter()
                        .find(|(n, _)| Some(n) == one.stands_for.as_ref())
                        .map(|(_, at)| *at);
                    let name = one.takes.name().to_owned();
                    args.extend(of.map(|at| (name, at)));
                }
                if unavailable.is_some() || args.is_empty() {
                    if let Some(mut samples) =
                        receiver::field_samples(before, after, class, entry, &lits)
                            .filter(|samples| unavailable.is_some() || samples.len() > 1)
                    {
                        if unavailable.is_none() {
                            samples.insert(
                                0,
                                Value::New(std::rc::Rc::new(
                                    crate::languages::python::value::NewVal {
                                        class: class.clone(),
                                        args: Vec::new(),
                                        unfinished,
                                    },
                                )),
                            );
                        }
                        dims.truncate(dims.len() - args.len());
                        dims.push((self_name, "input", samples));
                    } else if let Some(pname) = unavailable {
                        return Ok(skipped(format!(
                            "constructor parameter '{pname}' of {class} has a type outside the simulation subset"
                        )));
                    } else {
                        ctor_group = Some((self_name, class.clone(), args));
                    }
                } else {
                    ctor_group = Some((self_name, class.clone(), args));
                }
            }
            None => {
                return Ok(skipped(format!(
                    "{class} is not a class that can be simulated"
                )));
            }
        }
    }
    // Parameter, label, attribute dimensions, and for `=None` parameters
    // the dimension choosing between None and the object.
    let mut synthesized: Vec<Synthesized> = Vec::new();
    let own_class = |t: &str| -> Option<String> {
        let t = t.strip_prefix("optional:").unwrap_or(t);
        let class = t.strip_prefix("object:");
        class.or(t.strip_prefix("record:")).map(str::to_owned)
    };
    for (name, ty, default) in &params {
        let place = entry_defs.first().and_then(|d| {
            let p = &d.parameters;
            let at = p
                .posonlyargs
                .iter()
                .chain(&p.args)
                .position(|x| x.parameter.name.id.as_str() == name)?;
            let bare = p.iter().nth(at)?.annotation().is_none();
            at.checked_sub(1).filter(|_| bare && self_class.is_some())
        });
        if let Some(mut values) = place.and_then(|at| protocol_values(entry, at, name)) {
            // The names the code itself compares with come first.
            if matches!(values[0], Value::Str(_)) {
                let mut own: Vec<Value> = lits.strs.iter().take(3).map(|s| Value::str(s)).collect();
                values.retain(|v| !own.iter().any(|x| x.same(v)));
                own.extend(values);
                values = own;
            }
            dims.push((name.clone(), "input", values));
            continue;
        }
        if any_inputs && !finite(ty.as_deref()) {
            let mut values = vec![external_input(name)];
            values.extend(default.clone());
            dims.push((name.clone(), "input", values));
            continue;
        }
        // Reads in the entry, then in callees it passes the parameter to.
        let mut users: Vec<(&StmtFunctionDef, String)> =
            entry_defs.iter().map(|d| (*d, name.clone())).collect();
        let mut declared = None;
        for env in [after, before] {
            let given = forwarded_to(env, entry, name);
            if ty.is_none() && declared.is_none() {
                declared = declared_by_callee(env, &given)
                    .filter(|t| candidates(Some(t.as_str()), &lits, 1, &[after, before]).is_some());
            }
            users.extend(given.into_iter().map(|(_, def, name)| (def, name)));
        }
        // What the code does with it tells more than `text: str`.
        if declared.as_deref().is_some_and(|t| own_class(t).is_none())
            && users.iter().any(|(d, p)| object_use(d, p).is_object())
        {
            declared = None;
        }
        // A class whose objects lack what is read from them: the classes
        // derived from it that have it.
        if let Some(tag) = ty.as_deref().or(declared.as_deref())
            && let Some(class) = own_class(tag)
            && candidates(Some(tag), &lits, 1, &[after, before]).is_some()
        {
            let mut reads: Vec<String> = Vec::new();
            for a in (users.iter()).flat_map(|(d, p)| attribute_reads(d, p).unwrap_or_default()) {
                if !reads.contains(&a) {
                    reads.push(a);
                }
            }
            let derived = objects::derived_with(&class, &reads, &[after, before]);
            let mut per: Vec<Vec<Value>> = Vec::new();
            for c in &derived {
                let plain = after
                    .enums()
                    .module_record(c)
                    .is_some_and(|r| r.kind == RecordKind::Plain);
                if plain {
                    std::sync::Arc::make_mut(&mut lits.built).insert(c.clone());
                }
                let tag = format!("{}:{c}", if plain { "object" } else { "record" });
                let some = candidates(Some(&tag), &lits, MAX_VALUES_PER_INPUT, &[after, before]);
                per.extend(some.filter(|v| !v.is_empty()));
            }
            let mut values = Vec::new();
            for i in 0..MAX_VALUES_PER_INPUT {
                for v in per.iter().filter_map(|v| v.get(i)) {
                    push(&mut values, v.clone());
                }
            }
            if !values.is_empty() {
                values.truncate(MAX_VALUES_PER_INPUT);
                let none = |t: &String| t.starts_with("optional:");
                if matches!(default, Some(Value::None)) || ty.as_ref().is_some_and(none) {
                    values.insert(1, Value::None);
                }
                dims.push((name.clone(), "input", values));
                continue;
            }
            let lacks = |a: &String| !objects::has_attribute(after, &class, a);
            if ty.is_none() && reads.iter().any(lacks) {
                declared = None;
            }
        }
        if default.is_none()
            && let Some(class) = ty.as_deref().and_then(|t| t.strip_prefix("record:"))
            && let Some((def, per)) = record_fields(class, &lits, &[after, before])
        {
            let mut idx = Vec::new();
            for (f, values) in def.fields.iter().zip(per) {
                idx.push(dims.len());
                dims.push((format!("{name}.{}", f.name), "field", values));
            }
            let presence = nones.name(name).then(|| none_or_object(&mut dims, name));
            groups.push((name.clone(), class.to_owned(), def, idx, presence));
            continue;
        }
        let ty = &ty.clone().or(declared).or_else(|| {
            let unset = matches!(default, None | Some(Value::None));
            let class = || members::of_parameter(&[after, before], entry, name, None);
            unset.then(class).flatten()
        });
        // One whose methods are called needs what they read.
        if let Some(class) = ty.as_deref().and_then(|t| {
            let t = t.strip_prefix("optional:").unwrap_or(t);
            t.strip_prefix("object:")
        }) && !lits.built.contains(class)
            && users.iter().any(|(d, p)| {
                attribute_reads(d, p).into_iter().flatten().any(|a| {
                    let method = |e: &&dyn SimEnv| e.enums().find_method(class, &a).is_some();
                    [after, before].iter().any(method)
                })
            })
        {
            std::sync::Arc::make_mut(&mut lits.built).insert(class.to_owned());
        }
        // A parameter used through its attributes (`config.verbose`) and
        // without a modeled type gets objects with exactly those attributes.
        let modeled =
            ty.is_some() && candidates(ty.as_deref(), &lits, 1, &[after, before]).is_some();
        // Called, or read through attributes no builtin type has: an
        // object of a class not shown here, whatever else it is used for.
        // Of a constructor also through what it stores (`self.db = db`).
        let stored = |of: &dyn Fn(&dyn SimEnv, &str, &StmtFunctionDef) -> bool| {
            let class = entry.strip_suffix(".__init__");
            class.is_some_and(|class| {
                let envs = [after, before];
                envs.into_iter()
                    .any(|e| e.function(entry).is_some_and(|(d, ..)| of(e, class, d)))
            })
        };
        let object = ty.is_none()
            && (users.iter().any(|(d, p)| object_use(d, p).is_object())
                || stored(&|e, class, d| ctor_param_is_object(e, class, d, name)));
        let usage_typed =
            ty.is_none() && !object && users.iter().any(|(d, p)| infer_from_usage(d, p).is_some());
        // `opts=None` used as `opts.verbose`: None or an object.
        let nullable = matches!(default, Some(Value::None));
        if (default.is_none() || nullable) && !modeled && !usage_typed {
            let label = ty
                .as_deref()
                .map(|t| t.rsplit(['.', ':']).next().unwrap_or(t).to_owned())
                .unwrap_or_else(|| name.clone());
            // What the class of the parameter gives and the change is in
            // (a property) is read from there: a made-up value for it
            // would hide the change. A property reads attributes itself.
            let mut attrs: Vec<String> = Vec::new();
            let mut at = 0;
            while at < users.len() {
                let (d, p) = users[at].clone();
                at += 1;
                for a in attribute_reads(d, &p).into_iter().flatten() {
                    if attrs.contains(&a) {
                        continue;
                    }
                    if ty.is_some() && changed_in_class(before, after, &label, &a, options.changed)
                    {
                        for env in [after, before] {
                            let getter = env.enums().method_of_named(&label, &a);
                            if let Some((def, _, _)) = getter.and_then(|(s, _)| env.function(&s))
                                && let Some(me) = def.parameters.iter().next()
                                && !users.iter().any(|(d, _)| std::ptr::eq(*d, def))
                            {
                                users.push((def, me.name().id.to_string()));
                            }
                        }
                        continue;
                    }
                    attrs.push(a);
                }
            }
            // Attributes that are called or read through are methods or
            // objects themselves: they get no made-up plain values and
            // stay values from outside the analyzed code.
            let module = after.module_of(entry).or_else(|| before.module_of(entry));
            let dates_of = |attr: &str, tag: Option<&str>| {
                let text = tag.is_none_or(|t| t.strip_prefix("optional:").unwrap_or(t) == "str");
                let read = text.then(|| {
                    let module = module.unwrap_or_default();
                    date_texts::texts(&users, Some(attr), module, &[after, before])
                });
                read.unwrap_or_default()
            };
            let plain = |attr: &String| -> Option<Option<String>> {
                // A kind the parameter's class declares (`email: str` in a
                // pydantic model) is what the attribute holds, whatever it
                // is used for.
                // A declared kind Explore cannot generate (`list[Wallet]`)
                // gets no made-up value: the attribute stays external.
                if let Some(declared) =
                    declared_attribute_type(&[after, before], entry, name, attr, &lits)
                {
                    return declared.map(Some);
                }
                let tag = users
                    .iter()
                    .find_map(|(d, p)| infer_attribute_usage(d, p, attr))
                    .or_else(|| attribute_passed_usage(&[after, before], entry, name, attr))
                    .or_else(|| members::of_parameter(&[after, before], entry, name, Some(attr)))
                    .or_else(|| (!dates_of(attr, None).is_empty()).then(|| "str".to_owned()));
                let deep = users
                    .iter()
                    .any(|(d, p)| object_use(d, p).deep.contains(attr));
                (tag.is_some() || !deep && !untyped_as_objects).then_some(tag)
            };
            let valued: Vec<(String, Option<String>)> = attrs
                .iter()
                .filter_map(|a| plain(a).map(|tag| (a.clone(), tag)))
                .collect();
            if (object || !attrs.is_empty()) && (object || attrs.len() <= MAX_SYNTHESIZED_ATTRS) {
                let mut idx = Vec::new();
                for (attr, tag) in valued.iter().take(MAX_SYNTHESIZED_ATTRS) {
                    let envs: [&dyn SimEnv; 2] = [after, before];
                    let tag = tag.as_deref();
                    let mut values = candidates(tag, &lits, MAX_VALUES_PER_STUB, &envs)
                        .filter(|v| !v.is_empty());
                    if let Some(shape) = lits.attributes.get(attr) {
                        let most = MAX_VALUES_PER_STUB;
                        values =
                            nested::in_front(values, shape, tag, tag, attr, &lits, &envs, most)
                                .map(|v| v.into_iter().take(most).collect());
                    }
                    let values = values.unwrap_or_else(|| vec![Value::None]);
                    let mut values = date_texts::in_front(values, dates_of(attr, tag));
                    values.truncate(MAX_VALUES_PER_STUB);
                    idx.push((attr.clone(), dims.len()));
                    dims.push((format!("{name}.{attr}"), "field", values));
                }
                let presence =
                    (nullable || nones.name(name)).then(|| none_or_object(&mut dims, name));
                synthesized.push((name.clone(), label, idx, presence));
                continue;
            }
        }
        // Values the repository's own tests and callers pass come first
        // (after the default): real inputs, also for types Explore cannot
        // generate.
        let seen: &[Value] = samples.and_then(|m| m.get(name)).map_or(&[], Vec::as_slice);
        // Without an annotation, the default's type (`region="eu"`) or the
        // type every sample shares says what to generate.
        let ty = ty.clone().or_else(|| {
            let scalar = |v: &Value| match v {
                Value::Str(_) => Some("str"),
                Value::Bool(_) => Some("bool"),
                Value::Int(_) => Some("int"),
                Value::Float(_) => Some("float"),
                _ => None,
            };
            if let Some(d) = default.as_ref().filter(|d| !matches!(d, Value::None)) {
                return scalar(d).map(str::to_owned);
            }
            let first = seen.first().and_then(scalar);
            if let Some(first) = first
                && seen.iter().all(|v| scalar(v) == Some(first))
            {
                return Some(first.to_owned());
            }
            // How a callee that receives it unchanged uses it.
            if seen.is_empty() {
                let class = entry.strip_suffix(".__init__");
                return users
                    .iter()
                    .find_map(|(d, p)| infer_from_usage(d, p))
                    .or_else(|| {
                        let (d, ..) = after.function(entry)?;
                        ctor_param_usage(after, class?, d, name)
                    });
            }
            None
        });
        if untyped_as_objects && ty.is_none() && default.is_none() && seen.is_empty() {
            dims.push((name.clone(), "input", vec![external_input(name)]));
            continue;
        }
        let mut generated = named::candidates_named(
            ty.as_deref(),
            name,
            &lits,
            MAX_VALUES_PER_INPUT,
            &[after, before],
        );
        if named::may_be_text(ty.as_deref())
            && users.iter().any(|(d, p)| named::names_encoding(d, p))
        {
            generated = generated.map(|v| named::encodings_first(v, MAX_VALUES_PER_INPUT));
        }
        // A dict read by key (`d["name"]`, `d.get("age")`): dicts with
        // exactly those keys, then each one left out.
        if (ty.as_deref()).is_none_or(|t| {
            let t = t.strip_prefix("optional:").unwrap_or(t);
            t.starts_with("dict:") || t.starts_with("list:")
        }) {
            let envs: [&dyn SimEnv; 2] = [after, before];
            let shape = nested::of_parameter(&envs, entry, name);
            let declared = entry_defs.first().and_then(|d| {
                let p = d.parameters.iter().find(|p| p.name().as_str() == name)?;
                let env = [after, before]
                    .into_iter()
                    .find(|e| e.function(entry).is_some())?;
                telling(annotation_type(env, env.module_of(entry)?, p.annotation()))
            });
            let ty = ty.as_deref();
            let declared = declared.as_deref();
            let most = match params.len() {
                1 | 2 => nested::VALUES_ALONE,
                _ => nested::VALUES,
            };
            generated = nested::in_front(generated, &shape, ty, declared, name, &lits, &envs, most);
        }
        // `body: bytes` read as JSON.
        if let Some(all) = &mut generated
            && !all.is_empty()
            && all.iter().all(|v| matches!(v, Value::Bytes(_)))
        {
            let texts = json_texts::texts(&users, &lits, &[after, before]);
            for t in texts.iter().rev() {
                all.insert(0, json_texts::encoded(t));
            }
            all.truncate(MAX_VALUES_PER_INPUT);
        }
        // `text: str` read as JSON or as a date.
        if let Some(all) = &mut generated
            && all.iter().any(|v| matches!(v, Value::Str(_)))
        {
            let mut texts = json_texts::texts(&users, &lits, &[after, before]);
            // Without the keys: a text from outside.
            if !texts.is_empty() && texts.len() <= 2 {
                texts.insert(0, external_input(name));
            }
            // `when: str` read as a date: any other text is refused.
            let module = after.module_of(entry).or_else(|| before.module_of(entry));
            let module = module.unwrap_or_default();
            let dates = date_texts::texts(&users, None, module, &[after, before]);
            if !dates.is_empty() {
                date_texts::few_others(all);
            }
            texts.extend(dates);
            // Matched with regular expressions.
            let matched = regex_texts::texts(&users, module, &[after, before]);
            texts.extend(matched.made);
            all.retain(
                |v| !matches!(v, Value::Str(s) if matched.patterns.iter().any(|p| **p == **s)),
            );
            for t in texts.into_iter().rev() {
                all.retain(|v| !v.same(&t));
                all.insert(0, t);
            }
            all.truncate(MAX_VALUES_PER_INPUT);
        }
        if generated.is_none() && seen.is_empty() {
            // An object of a class Explore cannot build (`request: Request`,
            // `db: AsyncSession`, `path: Path`, `x: ndarray`): a value from
            // outside the analyzed code. Reads and calls on it give further
            // outside values, so a function that passes it on still runs.
            if let Some((nullable, label)) = ty.as_deref().and_then(opaque_class) {
                let mut values = vec![external_input(&label)];
                if nullable || matches!(default, Some(Value::None)) {
                    values.push(Value::None);
                }
                dims.push((name.clone(), "input", values));
                continue;
            }
            return Ok(skipped(format!(
                "parameter '{name}' has type {} outside the simulation subset",
                ty.as_deref().map_or("?", |t| t.trim_start_matches("enum:"))
            )));
        }
        // Literals the parameter itself is compared with, here or in a
        // callee it is passed to (`strength == "paraphrase"`), of the kinds
        // generated for it.
        let mut own: Vec<Value> = Vec::new();
        // Of those, the ones a single version compares with: a branch the
        // change adds or takes away (`name == "get_post_comments"`).
        let mut one_sided: Vec<Value> = Vec::new();
        if let Some(generated) = &generated {
            // The functions with their modules, for the constants they read,
            // and the version each comes from (after, before).
            let entry_module = after.module_of(entry).or_else(|| before.module_of(entry));
            let mut owners: Vec<Owner> = Vec::new();
            for (side, env) in [after, before].into_iter().enumerate() {
                if let Some((d, _, _)) = env.function(entry) {
                    let module = entry_module.map(str::to_owned);
                    owners.push((d, name.clone(), module, side, entry.to_owned()));
                }
            }
            for (side, env) in [after, before].into_iter().enumerate() {
                for (sym, d, p) in passed_to(env, entry, name) {
                    owners.push((d, p, env.module_of(&sym).map(str::to_owned), side, sym));
                }
            }
            // What each version's code compares with, with its own constants.
            let mut sided: [Vec<Value>; 2] = Default::default();
            for ((d, p, module, side, _), (env_side, env)) in owners
                .iter()
                .flat_map(|o| [after, before].into_iter().enumerate().map(move |e| (o, e)))
            {
                // A constant of either version: the items the change adds
                // are the ones to try.
                let constant = |n: &str| -> Option<Value> {
                    let m = module.as_deref()?;
                    let parts: Vec<&str> = n.split('.').collect();
                    let full = env.enums().resolve(m, &parts)?;
                    members::plain_value(env, &full)
                };
                for v in compared_with(d, p, &constant) {
                    if !generated.iter().any(|g| g.type_name() == v.type_name()) {
                        continue;
                    }
                    if *side == env_side && !sided[env_side].iter().any(|x| x.same(&v)) {
                        sided[env_side].push(v.clone());
                    }
                    if !own.iter().any(|x| x.same(&v)) {
                        own.push(v);
                    }
                }
            }
            if entry_defs.len() == 2 {
                let in_side = |s: usize, v: &Value| sided[s].iter().any(|x| x.same(v));
                one_sided = own
                    .iter()
                    .filter(|v| in_side(0, v) != in_side(1, v))
                    .cloned()
                    .collect();
            }
            let bare = |d: &&StmtFunctionDef| {
                let mut all = d.parameters.iter();
                all.any(|p| p.name().as_str() == name && p.annotation().is_none())
            };
            if entry_defs.iter().any(bare) {
                let envs: [&dyn SimEnv; 2] = [after, before];
                let beside = members::beside_others(&envs, entry, name, &lits.members);
                one_sided.extend(beside.into_iter().take(MAX_VALUES_PER_STUB));
            }
            // The keys of the containers it is looked up in: those whose
            // entries the change touches, then a few others.
            let mut keys: [Vec<tables::Entry>; 2] = Default::default();
            for (d, p, _, side, symbol) in &owners {
                let env = [after, before][*side];
                for (key, text) in tables::looked_up(env, symbol, d, p) {
                    if generated.iter().any(|g| g.type_name() == key.type_name())
                        && !keys[*side].iter().any(|(k, _)| k.same(&key))
                    {
                        keys[*side].push((key, text));
                    }
                }
            }
            let of = |s: usize, k: &Value| keys[s].iter().find(|(x, _)| x.same(k)).map(|e| e.1);
            let (mut changed_keys, mut others) = (0, 0);
            for (k, _) in keys.iter().flatten() {
                let (count, most, to) = if entry_defs.len() == 2 && of(0, k) != of(1, k) {
                    (&mut changed_keys, MAX_CHANGED_KEYS, &mut one_sided)
                } else {
                    (&mut others, MAX_OTHER_KEYS, &mut own)
                };
                if *count < most && !to.iter().any(|x| x.same(k)) {
                    to.push(k.clone());
                    *count += 1;
                }
            }
        }
        // A dimension keeps only its first values: the literals that tell
        // the versions apart come before those the callers pass.
        let mut values: Vec<Value> = Vec::new();
        for v in default
            .iter()
            .chain(one_sided.iter())
            .chain(seen.iter())
            .chain(own.iter())
            .chain(generated.iter().flatten())
        {
            if !values.iter().any(|x| x.same(v)) {
                values.push(v.clone());
            }
        }
        values.truncate(MAX_VALUES_PER_INPUT);
        dims.push((name.clone(), "input", values));
    }
    for (name, kind, values) in &mut dims {
        let asked = match *kind {
            "input" => nones.name(name),
            "field" => (name.split_once('.')).is_some_and(|(of, a)| nones.attribute(of, a)),
            _ => false,
        };
        if asked && ctor_group.as_ref().is_none_or(|g| !is_field_of(name, &g.0)) {
            with_none(values, MAX_VALUES_PER_INPUT);
        }
    }
    // `**options`, whose keys the code reads by name: none of them, all,
    // and all but one.
    let gathers = |env: &dyn SimEnv| {
        let (def, ..) = env.function(entry)?;
        Some(def.parameters.kwarg.as_ref()?.name.id.to_string())
    };
    if let Some(name) = gathers(after).filter(|n| gathers(before).as_ref() == Some(n)) {
        let envs: [&dyn SimEnv; 2] = [after, before];
        // Those that are parameters go there.
        let named = |d: &&StmtFunctionDef| {
            let all = d.parameters.iter_non_variadic_params();
            all.map(|p| p.name().id.to_string()).collect::<Vec<_>>()
        };
        let taken: Vec<String> = entry_defs.iter().flat_map(named).collect();
        let shape = nested::of_parameter(&envs, entry, &name).without(&taken);
        let mut values = if any_inputs {
            let entry = |k: &String| (Value::str(k), external_input(&format!("{name}[{k:?}]")));
            let all: Vec<_> = shape.key_names().map(entry).collect();
            let without = |i: usize| {
                let mut some = all.clone();
                some.remove(i);
                Value::dict(some)
            };
            let mut values = vec![Value::dict(all.clone())];
            values.extend((0..all.len().min(3)).map(without));
            values
        } else {
            let most = MAX_VALUES_PER_INPUT;
            nested::in_front(None, &shape, None, None, &name, &lits, &envs, most)
                .unwrap_or_default()
        };
        if shape.key_names().next().is_some() && matches!(values.first(), Some(Value::Dict(_))) {
            let none = Value::dict(Vec::new());
            values.retain(|v| !v.same(&none));
            values.insert(usize::from(any_inputs), none);
            dims.push((name, "input", values));
        }
    }
    if let Some((name, values)) = gathered::values([after, before], entry, &lits, any_inputs) {
        dims.push((name, "input", values));
    }
    for (name, kind, values) in &mut dims {
        let more = keys.filter(|_| matches!(*kind, "input" | "field"));
        if let Some(more) = more.and_then(|k| k.get(name)) {
            values.retain(|v| !more.iter().any(|k| k.same(v)));
            // None of the made-up ones is a key: two of them are enough.
            values.truncate(2);
            values.splice(0..0, more.iter().cloned());
        }
    }
    // The same code gives the same results on any input: nothing to compare.
    if let Some(changed) = changed
        && unknown_stubs.is_empty()
        && earlier.is_empty()
    {
        let mut classes: BTreeSet<String> = self_class.iter().cloned().collect();
        classes.extend(groups.iter().map(|g| g.1.clone()));
        for v in dims.iter().flat_map(|d| &d.2) {
            classes_in(v, &mut classes);
        }
        let reason = match super::funcs::same_code(before, after, entry, &classes, changed) {
            super::funcs::SameCode::No => None,
            super::funcs::SameCode::Yes => Some(SAME_CODE.to_owned()),
            super::funcs::SameCode::Given => Some(format!(
                "{SAME_CODE}: the change gets to it only in the values it is given"
            )),
            super::funcs::SameCode::Unless(what) => {
                Some(format!("{SAME_CODE}, unless it is given {what}"))
            }
        };
        if let Some(reason) = reason {
            let mut same = skipped(reason);
            same.same_code = true;
            return Ok(same);
        }
    }
    let fns: Vec<String> = functions.into_iter().collect();
    let mut stubs: BTreeSet<String> = boundaries(before, &fns, fixed_stubs);
    stubs.extend(boundaries(after, &fns, fixed_stubs));
    // A shared stub must never mask a project implementation that differs
    // between snapshots, including a call that became internal on one side.
    stubs.retain(|s| {
        (before.function(s).is_none() && after.function(s).is_none()) || unchanged(before, after, s)
    });
    // A call outside the analyzed code gets a made-up value only when the
    // type it returns is known: the run carries another result as a value
    // from outside, which stands for any value, and asks about it where the
    // code depends on what it is.
    let analyzed = |s: &str| {
        crate::languages::python::library::module_of(s).is_none()
            && (before.function(s).is_some() || after.function(s).is_some())
    };
    stubs.retain(|s| fixed_stubs.contains_key(s) || analyzed(s) || stdlib_return(s).is_some());
    // The kinds of value a function of the analyzed code returns, in
    // either version (they are the same function: stubs are only for
    // unchanged ones).
    let kinds_of = |s: &str| -> Option<BTreeSet<&'static str>> {
        let mut all = BTreeSet::new();
        let mut any = false;
        for e in [after, before] {
            if let Some((d, _, _)) = e.function(s) {
                all.extend(return_kinds(d)?);
                any = true;
            }
        }
        (any && !all.is_empty()).then_some(all)
    };
    // How the explored functions use the result of a call to `s`: the
    // number of names they unpack it into when they agree, and whether they
    // use it as an object or a collection.
    let unpacked_into = |s: &str| -> Option<usize> {
        let mut counts = BTreeSet::new();
        for e in [after, before] {
            for f in &fns {
                if let Some((d, _, _)) = e.function(f) {
                    counts.extend(unpack_counts(d, s));
                }
            }
        }
        if counts.len() == 1 {
            counts.into_iter().next()
        } else {
            None
        }
    };
    let used_as = |s: &str| -> (bool, bool) {
        let (mut object, mut collection) = (false, false);
        for e in [after, before] {
            for f in &fns {
                if let Some((d, _, _)) = e.function(f) {
                    let (o, c) = result_use(d, s);
                    object |= o;
                    collection |= c;
                }
            }
        }
        (object, collection)
    };
    // Stub values for a call to `s` shaped as the code uses its result:
    // tuples of the size it is unpacked into, or of the size of the tuples
    // the function returns where an empty tuple stood for them. A value
    // that cannot be unpacked so would only raise an error the code never
    // raises.
    let shaped = |s: &str, values: Vec<Value>| -> Vec<Value> {
        let mut shapes = Vec::new();
        for e in [after, before] {
            if let Some((d, _, _)) = e.function(s) {
                shapes.extend(returned_tuples(d));
            }
        }
        let sizes: BTreeSet<usize> = shapes.iter().map(Vec::len).collect();
        let empty_tuple = values
            .iter()
            .any(|v| matches!(v, Value::Tuple(t) if t.is_empty()));
        let size = unpacked_into(s).or_else(|| {
            if empty_tuple && sizes.len() == 1 {
                sizes.iter().next().copied()
            } else {
                None
            }
        });
        let Some(n) = size else { return values };
        let mut out: Vec<Value> = values
            .into_iter()
            .filter(|v| match v {
                Value::Tuple(t) => t.len() == n,
                Value::List(l) => l.borrow().len() == n,
                _ => false,
            })
            .collect();
        for v in tuple_stubs(n, &shapes, s, &lits, &[after, before]) {
            push(&mut out, v);
        }
        out.truncate(MAX_VALUES_PER_STUB);
        out
    };
    // What a file holds, where the code parses it: texts that can be parsed.
    let in_files: std::cell::OnceCell<Vec<Value>> = Default::default();
    let of_file = |s: &str, values: Vec<Value>| -> Vec<Value> {
        if !json_texts::reads_file(s) {
            return values;
        }
        let texts = in_files.get_or_init(|| {
            let envs: [&dyn SimEnv; 2] = [after, before];
            let defs = envs.iter().flat_map(|e| fns.iter().map(|f| e.function(f)));
            let defs: Vec<&StmtFunctionDef> = defs.flatten().map(|(d, _, _)| d).collect();
            json_texts::of_files(&defs, &lits, &envs)
        });
        if texts.is_empty() {
            return values;
        }
        let bytes = s.ends_with("bytes");
        let mut out: Vec<Value> = match bytes {
            true => texts.iter().map(json_texts::encoded).collect(),
            false => texts.clone(),
        };
        // One text that is none.
        out.truncate(MAX_VALUES_PER_STUB - 1);
        out.extend(values.into_iter().next());
        out
    };
    // Calls whose result was unknown in an earlier round: the values they
    // return literally, then values for their return annotation.
    let mut real_call: HashSet<usize> = HashSet::default();
    // The clock and the machine, read by code the closure does not show
    // (the constructor of `self`).
    clocks.extend(unknown_stubs.iter().filter(|s| reads_machine(s)).cloned());
    for s in unknown_stubs.iter().filter(|s| !reads_machine(s)) {
        // A question about a value from outside the analyzed code: both
        // answers.
        if s.starts_with('?') && !fixed_stubs.contains_key(s) {
            stubs.remove(s);
            // The first answer is the one most cases keep: a value that
            // is there, true and has items leads further into the code.
            // A variable set because the code does not do without it has a
            // text, and not one of those that switch something as a rule.
            let set = |name| fixed_stubs.contains_key(&environ::question(name));
            let first = !s.ends_with(" is None") && !environ::compared_in(s).is_some_and(set);
            let mut values = vec![Value::Bool(first), Value::Bool(!first)];
            if environ::text_of(s).is_some_and(set) {
                values.truncate(1);
            }
            // A family of `x == 'a'` questions (see the evaluator's
            // `decide_in`) also takes a value: `x` is that value, so each
            // question compares with it. The values one version alone
            // compares with tell the versions apart.
            if s.ends_with(" == *") {
                values.extend(one_sided.iter().cloned());
            }
            dims.push((s.clone(), "stub", values));
            continue;
        }
        let mut values = match fixed_stubs.get(s) {
            Some(v) => vec![v.clone()],
            None => {
                let mut values = Vec::new();
                for e in [after, before] {
                    if let Some((d, _, _)) = e.function(s) {
                        for v in returned_literals(d) {
                            push(&mut values, v);
                        }
                    }
                }
                let ret = [after, before]
                    .iter()
                    .find_map(|e| {
                        let (d, _, _) = e.function(s)?;
                        let module = e.module_of(s).unwrap_or_default();
                        annotation_type(*e, module, d.returns.as_deref())
                    })
                    .or_else(|| stdlib_return(s).map(str::to_owned));
                if let Some(more) = ret
                    .as_deref()
                    .and_then(|r| held_candidates(r, &lits, MAX_VALUES_PER_STUB, &[after, before]))
                {
                    for v in more {
                        push(&mut values, v);
                    }
                }
                // No annotation: values of the kinds its `return`
                // statements give (an `int(...)` is never stubbed with a
                // float or a string), after the literals it returns.
                if ret.is_none()
                    && let Some(kinds) = kinds_of(s)
                {
                    values.retain(|v| kinds.contains(kind_of_value(v)));
                    for v in values_of_kinds(&kinds, &lits, &[after, before]) {
                        push(&mut values, v);
                    }
                }
                // Nothing to go on: what the code does with the result
                // (a list it measures or loops over, an object it reads
                // attributes of), otherwise None, then numbers and strings
                // the code compares against, as for an unannotated
                // parameter.
                if values.is_empty() && unpacked_into(s).is_none() {
                    let name = s.rsplit('.').next().unwrap_or(s);
                    match used_as(s) {
                        (_, true) => {
                            values.push(Value::list(Vec::new()));
                            values.push(Value::list(vec![outside_stub(&format!("{name}()[0]"))]));
                        }
                        (true, false) => values.push(outside_stub(&format!("{name}()"))),
                        (false, false) => {
                            values.push(Value::None);
                            for v in
                                candidates(None, &lits, MAX_VALUES_PER_STUB - 1, &[after, before])
                                    .unwrap_or_default()
                            {
                                push(&mut values, v);
                            }
                        }
                    }
                }
                of_file(s, shaped(s, values))
            }
        };
        values.truncate(MAX_VALUES_PER_STUB);
        if !values.is_empty() {
            stubs.remove(s);
            // The last index runs the real call, so the cases it settles
            // stay in the sample next to the stubbed ones.
            values.push(Value::None);
            real_call.insert(dims.len());
            dims.push((s.clone(), "stub", values));
        }
    }
    // The clock is a boundary too: `date.today()` gets date values.
    for c in &clocks {
        stubs.remove(c);
        let mut values = match fixed_stubs.get(c) {
            Some(v) => vec![v.clone()],
            None => match ENVIRONMENT_CALLS.iter().find(|(n, _)| n == c) {
                Some((name, ty)) => environment_values(name, ty),
                None => {
                    let ty = if c == "datetime.date.today" {
                        "date"
                    } else {
                        "datetime"
                    };
                    candidates(Some(ty), &lits, MAX_VALUES_PER_STUB, &[after, before])
                        .unwrap_or_default()
                }
            },
        };
        // The command line is also left as a value from outside: with the
        // values above, most programs only complain about their arguments.
        if c == "sys.argv" && !fixed_stubs.contains_key(c) {
            values.push(Value::None);
            real_call.insert(dims.len());
        }
        dims.push((c.clone(), "stub", values));
    }
    for s in stubs {
        let values = match fixed_stubs.get(&s) {
            Some(v) => vec![v.clone()],
            None => {
                let ret = [after, before].iter().find_map(|e| {
                    let (d, _, _) = e.function(&s)?;
                    let module = e.module_of(&s).unwrap_or_default();
                    Some(annotation_type(*e, module, d.returns.as_deref()))
                });
                let ret = ret
                    .flatten()
                    .or_else(|| stdlib_return(&s).map(str::to_owned));
                let values = match kinds_of(&s).filter(|_| ret.is_none()) {
                    Some(kinds) => values_of_kinds(&kinds, &lits, &[after, before]),
                    None => {
                        let envs = [after, before];
                        match ret.as_deref() {
                            Some(r) => held_candidates(r, &lits, MAX_VALUES_PER_STUB, &envs),
                            None => candidates(None, &lits, MAX_VALUES_PER_STUB, &envs),
                        }
                        .unwrap_or_else(|| vec![Value::Float(0.0), Value::Float(1.0)])
                    }
                };
                of_file(&s, shaped(&s, values))
            }
        };
        dims.push((s, "stub", values));
    }
    for place in places.into_iter().flatten() {
        let envs = [after, before];
        let values = match place.strip_suffix(SET_BEFORE) {
            Some(place) => places::state_values(place, &lits, &envs),
            None => places::values(place, &lits, &envs),
        };
        if !values.is_empty() && !fixed_stubs.contains_key(place) {
            dims.push((place.clone(), "stub", values));
        }
    }
    for (question, answer) in fixed_stubs {
        if reach::is_given(question) || environ::asked_in(question).is_some() {
            dims.push((question.clone(), "stub", vec![answer.clone()]));
        }
    }
    // A returned function: which case of the function that returns it
    // makes it is a dimension too, so that the cases cover those inputs.
    if !made_by.is_empty() {
        dims.push((
            "(made by)".into(),
            "maker",
            (0..made_by.len()).map(|i| Value::Int(i as i64)).collect(),
        ));
    }
    if let Some(refused) = refused {
        unbuilt::leave_out(&mut dims, refused, &|d| real_call.contains(&d));
    }
    tell_apart(&mut dims, &mut synthesized);
    // Reserve at most a quarter of the existing budget for caller replay.
    let preferred = &preferred[..preferred.len().min(max_cases / 4)];
    let mut preferred_vectors = prefer_inputs(&mut dims, &params, preferred);
    // A parameter whose default value changed: the usual call leaves it out,
    // and no value given for it can show the change.
    let mut defaults: BTreeSet<String> = params
        .iter()
        .filter(|(name, _, _)| default_changed(before, after, entry, name))
        .map(|(name, _, _)| name.clone())
        .collect();
    if let Some((own, class, args)) = &ctor_group
        && let [Some(a), Some(b)] =
            [before, after].map(|e| Some(e.enums().find_method(class, "__init__")?.0))
        && a == b
    {
        let changed = args
            .iter()
            .filter(|(name, _)| default_changed(before, after, &a, name));
        defaults.extend(changed.map(|(name, _)| format!("{own}.{name}")));
    }
    for v in follow_vectors(&dims, earlier, max_cases / 4) {
        if !preferred_vectors.contains(&v) {
            preferred_vectors.push(v);
        }
    }
    let sizes: Vec<usize> = dims.iter().map(|d| d.2.len()).collect();
    let total = sizes
        .iter()
        .fold(1u64, |acc, &s| acc.saturating_mul(s.max(1) as u64));
    let mut counts = ExploreCounts::default();
    let mut cases = Vec::new();
    let ordinary = combinations(&sizes, max_cases.max(1));
    // Cases that leave the changed defaults out, first; their values count
    // for nothing there.
    let mut without: Vec<Vec<usize>> = Vec::new();
    if !defaults.is_empty() {
        let of_defaults: Vec<bool> = dims
            .iter()
            .map(|(name, _, _)| {
                defaults.contains(name)
                    || name
                        .split_once('.')
                        .is_some_and(|(param, _)| defaults.contains(param))
            })
            .collect();
        for v in preferred_vectors.iter().chain(&ordinary) {
            let v: Vec<usize> = v
                .iter()
                .zip(&of_defaults)
                .map(|(i, left_out)| if *left_out { 0 } else { *i })
                .collect();
            if without.len() < max_cases.div_ceil(4) && !without.contains(&v) {
                without.push(v);
            }
        }
    }
    let leaving_out = without.len();
    let total = total.saturating_add(leaving_out as u64);
    let vectors = without.into_iter().chain(
        preferred_vectors.iter().cloned().chain(
            ordinary
                .into_iter()
                .filter(|idx| !preferred_vectors.contains(idx)),
        ),
    );
    // The conditions each version decides for an input with no value given
    // for outside code (see `known_split`), by input.
    type Outcome = (RunStatus, Option<String>, Option<String>);
    type Conditions = Vec<(String, bool)>;
    type Decided = (
        Conditions,
        Conditions,
        Outcome,
        Outcome,
        (Conditions, Conditions),
    );
    let mut decided_alone: HashMap<String, Decided> = HashMap::default();
    // The values, and pairs of values of two dimensions, the cases so far
    // were run with, and how many there are. Only counted when the cases
    // are all UNKNOWN for one reason: a function that asks hundreds of
    // questions has hundreds of thousands of pairs in every case.
    let mut tried: HashSet<(usize, usize, usize, usize)> = HashSet::default();
    let mut to_count: Vec<Vec<usize>> = Vec::new();
    let pairs: usize = (0..sizes.len())
        .flat_map(|a| (a..sizes.len()).map(move |b| (a, b)))
        .map(|(a, b)| {
            if a == b {
                sizes[a]
            } else {
                sizes[a] * sizes[b]
            }
        })
        .sum();
    let mut notes = Vec::new();
    if leaving_out > 0 {
        let names: Vec<String> = defaults.iter().map(|n| format!("'{n}'")).collect();
        notes.push(format!(
            "the default value of {} changed: the first {leaving_out} case(s) leave {} out",
            names.join(", "),
            if names.len() == 1 { "it" } else { "them" }
        ));
    }
    let (mut open_questions, mut cut_short) = (false, false);
    let mut ran: Vec<RanCase> = Vec::new();
    // The cases this round answered itself, and those it had no time for.
    let (mut answered, mut left_out) = (Vec::new(), 0);
    // Whether the cases it answered all run out of steps: so would the rest
    // (a loop that nothing outside ends).
    let endless = |answered: &[usize], cases: &[ExploreCase]| {
        let out = |i: &usize| cases.get(*i).is_some_and(ran_out);
        answered.len() >= FEW_ENDLESS && answered.iter().all(out)
    };
    let mut looked_up = lookups::LookedUp::default();
    let mut vectors: Vec<(usize, Vec<usize>)> =
        vectors.take(max_cases.max(1)).enumerate().collect();
    if towards.is_some() {
        vectors = towards::inputs_to_try(vectors, &sizes);
    }
    let mut turn = 0;
    while let Some((k, idx)) = {
        let i = towards.map_or(Some(turn), towards::Towards::next_inputs);
        i.and_then(|i| vectors.get(i)).cloned()
    } {
        turn += 1;
        if let Some(last) = answer_rest {
            // Runs that answer their questions go further, and take longer
            // than the rounds before said: once the time is up, the cases
            // still held up are not run.
            let known = last.ran.iter().position(|r| r.combination == k);
            if let Some(i) = known
                && !last.ran[i].open
                && (refused.is_none() || !unbuilt::neither_built(&last.cases[i]))
            {
                let (case, how) = (last.cases[i].clone(), last.ran[i]);
                if cases.iter().any(|c| same_case(c, &case)) {
                    continue;
                }
                counts.external += u32::from(case.external);
                counts.output_changed += u32::from(case.output_changed);
                counts.branch_changed += u32::from(case.branch_changed);
                counts.error_changed += u32::from(case.error_changed);
                counts.same_error += u32::from(case.same_error);
                counts.unknown += u32::from(case.unknown);
                counts.same += u32::from(how.same);
                cases.push(case);
                ran.push(how);
                to_count.push(idx);
                continue;
            }
            if cases_over(answered.len()) || endless(&answered, &cases) {
                left_out += u32::from(known.is_some() || last.cut_short);
                continue;
            }
            answered.push(cases.len());
        } else if cases_over(cases.len()) {
            notes.push(format!(
                "Explore stopped after {} cases: this function's share of the exploration was used up",
                cases.len()
            ));
            break;
        }
        let mut inputs = BTreeMap::new();
        let mut stub_values = BTreeMap::new();
        // The generated values themselves, for the wrong-kind check.
        let mut stub_raw: BTreeMap<String, Value> = BTreeMap::new();
        let mut field_values = BTreeMap::new();
        let mut spec_inputs = BTreeMap::new();
        let mut spec_stubs = BTreeMap::new();
        let mut scalar_stubs: Vec<String> = Vec::new();
        // Inputs and fields given a dict (shaped like the code reads it).
        let mut dict_inputs = false;
        let mut maker = None;
        for (d, ((name, kind, values), &i)) in dims.iter().zip(&idx).enumerate() {
            if *kind == "maker" {
                maker = made_by
                    .get(i)
                    .and_then(|m| m.scenario.as_deref().map(|s| (m, s)));
                continue;
            }
            if i + 1 == values.len() && real_call.contains(&d) {
                continue;
            }
            let v = values[i].clone();
            dict_inputs |= matches!(*kind, "field" | "input") && matches!(v, Value::Dict(_));
            if *kind == "field" {
                field_values.insert(name.clone(), typed(&v));
            } else if *kind == "input" {
                inputs.insert(name.clone(), typed(&v));
                spec_inputs.insert(name.clone(), json(&v));
            } else {
                // A made-up number or None for a call: it may be of the
                // wrong kind (see the retry below).
                if !fixed_stubs.contains_key(name)
                    && !name.starts_with('?')
                    && !clocks.contains(name)
                    && matches!(
                        v,
                        Value::Int(_) | Value::Float(_) | Value::Bool(_) | Value::None
                    )
                {
                    scalar_stubs.push(name.clone());
                }
                stub_values.insert(name.clone(), typed(&v));
                spec_stubs.insert(name.clone(), json(&v));
                stub_raw.insert(name.clone(), v);
            }
        }
        if let Some((param, class, args)) = &ctor_group {
            let v = Value::New(std::rc::Rc::new(crate::languages::python::value::NewVal {
                class: class.clone(),
                args: args
                    .iter()
                    .filter(|(_, d)| k >= leaving_out || !defaults.contains(&dims[*d].0))
                    .map(|(n, d)| (n.clone(), dims[*d].2[idx[*d]].clone()))
                    .collect(),
                unfinished,
            }));
            inputs.insert(param.clone(), typed(&v));
            spec_inputs.insert(param.clone(), json(&v));
        }
        for (param, label, attr_dims, presence) in &synthesized {
            let attrs = attr_dims
                .iter()
                .map(|(a, d)| (a.clone(), dims[*d].2[idx[*d]].clone()))
                .collect();
            let v = match presence {
                Some(d) if matches!(dims[*d].2[idx[*d]], Value::None) => Value::None,
                _ => crate::languages::python::value::synthesized_object(label, attrs),
            };
            inputs.insert(param.clone(), typed(&v));
            spec_inputs.insert(param.clone(), json(&v));
        }
        for (param, class, def, field_dims, presence) in &groups {
            let values: Vec<Value> = field_dims
                .iter()
                .map(|&d| dims[d].2[idx[d]].clone())
                .collect();
            let call = made_by_call(class, def, &[after, before]).then_some(unfinished);
            let v = match presence {
                Some(d) if matches!(dims[*d].2[idx[*d]], Value::None) => Value::None,
                _ => make_record(class, def, values, call),
            };
            inputs.insert(param.clone(), typed(&v));
            spec_inputs.insert(param.clone(), json(&v));
        }
        for name in defaults.iter().filter(|_| k < leaving_out) {
            inputs.remove(name);
            spec_inputs.remove(name);
            field_values.retain(|f, _| f != name && !is_field_of(f, name));
        }
        let mut spec_stubs = spec_stubs;
        if apart {
            spec_stubs.insert(super::ASK_APART.into(), json(&Value::Bool(true)));
        }
        spec_stubs.insert(super::INTERRUPT_LOOPS.into(), json(&Value::Bool(true)));
        // A function another one returns: run one of that function's
        // cases and call what it returned with these inputs.
        let spec = match maker {
            Some((_, made)) => {
                let mut then_call: Vec<super::ThenCall> = made
                    .then_call
                    .iter()
                    .map(|inputs| super::ThenCall {
                        inputs: inputs.clone(),
                    })
                    .collect();
                then_call.push(super::ThenCall {
                    inputs: spec_inputs,
                });
                // The maker's stubs settle the way to the returned function.
                let mut stubs = spec_stubs;
                stubs.extend(made.stubs.iter().map(|(k, v)| (k.clone(), v.clone())));
                ScenarioSpec {
                    scenario_version: SCENARIO_VERSION.into(),
                    id: format!("explore-{k}"),
                    entry: made.entry.clone(),
                    inputs: made.inputs.clone(),
                    inputs_before: BTreeMap::new(),
                    inputs_after: BTreeMap::new(),
                    stubs,
                    stubs_before: BTreeMap::new(),
                    stubs_after: BTreeMap::new(),
                    limits: ScenarioLimits::default(),
                    then_call,
                }
            }
            None => ScenarioSpec {
                scenario_version: SCENARIO_VERSION.into(),
                id: format!("explore-{k}"),
                entry: entry.to_owned(),
                inputs: spec_inputs,
                inputs_before: BTreeMap::new(),
                inputs_after: BTreeMap::new(),
                stubs: spec_stubs,
                stubs_before: BTreeMap::new(),
                stubs_after: BTreeMap::new(),
                limits: ScenarioLimits::default(),
                then_call: Vec::new(),
            },
        };
        if SPENT.with(|s| s.get()) > MAX_EXPLORE_STEPS || past_deadline() {
            break;
        }
        let mut run = super::run_summary(&spec, before, after)?;
        SPENT.with(|s| s.set(s.get() + run.before.steps + run.after.steps));
        // A made-up number or None that the code then used as an object
        // (`.x()` on what a stubbed call returned): the error says nothing
        // about the code. Run again with those calls left as values from
        // outside the analyzed code (or, for a function of the analyzed
        // code, its real call).
        let mut current = spec;
        // A keyword the constructor of one version does not take (a
        // parameter the change added, passed by a call site Explore copied
        // the input from): both versions get the object built without it,
        // the one that has it with its default, so that they run on the
        // same input.
        for _ in 0..8 {
            let Some((param, key)) = [&run.before, &run.after]
                .iter()
                .find_map(|r| unexpected_keyword(r))
            else {
                break;
            };
            let own = match current.then_call.last_mut() {
                Some(call) => &mut call.inputs,
                None => &mut current.inputs,
            };
            let Some(spec) = own.get_mut(&param) else {
                break;
            };
            let removed = spec
                .get_mut("args")
                .and_then(serde_json::Value::as_object_mut)
                .and_then(|args| args.remove(&key));
            let (Some(_), Ok(v)) = (removed, super::json_value(spec, "input")) else {
                break;
            };
            field_values.remove(&format!("{param}.{key}"));
            inputs.insert(param, typed(&v));
            run = super::run_summary(&current, before, after)?;
            SPENT.with(|s| s.set(s.get() + run.before.steps + run.after.steps));
        }
        if let Some(towards) = towards {
            towards.find(
                &mut run,
                &mut current,
                &mut stub_values,
                &mut stub_raw,
                (before, after),
                turn as u64,
            )?;
        }
        let mut open = question_open(&run);
        if answer_rest.is_some() {
            answer_questions(
                &mut run,
                &mut current,
                &mut stub_values,
                &mut stub_raw,
                (before, after),
                k as u64,
            )?;
        }
        if !scalar_stubs.is_empty()
            && (wrong_kind_error(&run.before) || wrong_kind_error(&run.after))
        {
            for name in &scalar_stubs {
                current.stubs.remove(name);
                stub_values.remove(name);
                stub_raw.remove(name);
            }
            run = super::run_summary(&current, before, after)?;
            SPENT.with(|s| s.set(s.get() + run.before.steps + run.after.steps));
        }
        // A wrong-kind error that a used stub's value may still explain
        // (a made-up text, a clock reading, a stubbed helper's dict of
        // numbers): run once more without those stubs. An error that stays
        // came from the inputs and is an error of the code for them.
        for _ in 0..3 {
            let mut suspects = wrong_kind_suspects(&run, &stub_raw, fixed_stubs);
            suspects.retain(|n| current.stubs.contains_key(n));
            if suspects.is_empty() {
                break;
            }
            for name in &suspects {
                current.stubs.remove(name);
                stub_values.remove(name);
                stub_raw.remove(name);
            }
            run = super::run_summary(&current, before, after)?;
            SPENT.with(|s| s.set(s.get() + run.before.steps + run.after.steps));
        }
        // Without those stubs the runs may ask something new.
        open |= question_open(&run);
        open_questions |= open;
        if answer_rest.is_some() || towards.is_some() {
            answer_questions(
                &mut run,
                &mut current,
                &mut stub_values,
                &mut stub_raw,
                (before, after),
                k as u64,
            )?;
        }
        looked_up.note(&dims, &idx, [&run.before, &run.after]);
        places::note([&run.before, &run.after]);
        // Counted once per case: the names that hold up the most cases
        // are tried first.
        let mut names: BTreeMap<&String, bool> = BTreeMap::new();
        for r in [&run.before, &run.after] {
            for (name, now) in to_answer(&r.unknown_calls) {
                *names.entry(name).or_default() |= now;
            }
        }
        if !names.is_empty() {
            held.push((
                dims.iter()
                    .zip(&idx)
                    .map(|((name, kind, _), &i)| ((*kind, name.clone()), i))
                    .collect(),
                names.keys().map(|n| (*n).clone()).collect(),
            ));
        }
        for (s, now) in names {
            let more = usize::from(now);
            match found.iter_mut().find(|(n, _)| n == s) {
                Some((_, count)) => *count += more,
                None => found.push((s.clone(), more)),
            }
        }
        let returned =
            run.before.status == RunStatus::Value && run.after.status == RunStatus::Value;
        // Generated stub values for different external calls on each side
        // (`zlib.decompress` before, `gzip.decompress` after) are drawn
        // independently, so a difference between the runs says nothing; so
        // is a stub one side alone uses, where the other computes the value
        // (`asyncio.iscoroutinefunction` before, `inspect.iscoroutinefunction`
        // after). Values the user supplied are deliberate assumptions and
        // count.
        let callees = |r: &crate::model::SideRun| -> BTreeSet<String> {
            r.stub_calls
                .iter()
                .filter(|c| !fixed_stubs.contains_key(&c.callee))
                .map(|c| c.callee.clone())
                .collect()
        };
        // An input neither version can build, with the same exception in
        // both: the same observed outcome (the call raises before the entry).
        let build_error = |r: &crate::model::SideRun| -> Option<String> {
            if r.status != RunStatus::Unknown {
                return None;
            }
            let reason = r.reason.as_deref()?;
            let rest = reason.strip_prefix("input '")?;
            let (_, rest) = rest.split_once("' cannot be built in this version (")?;
            Some(rest.split(':').next().unwrap_or(rest).to_owned())
        };
        let same_build_error = matches!(
            (build_error(&run.before), build_error(&run.after)),
            (Some(a), Some(b)) if a == b
        );
        let (used_before, used_after) = (callees(&run.before), callees(&run.after));
        let unpaired_stubs = used_before != used_after;
        // Explore answers each question about an outside value on its own,
        // so the answers to two questions about one value may not fit
        // together (`x == ''` and `bool(x)` both true). Where the versions
        // ask different questions about the same value (or a value read
        // from it), a difference between them may come from such a pair;
        // where they ask the same ones, both runs share the same
        // assumptions.
        let asked = |r: &crate::model::SideRun| -> BTreeMap<String, BTreeSet<String>> {
            let mut by: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
            for (key, about) in &r.questions {
                if fixed_stubs.contains_key(key) {
                    continue;
                }
                for a in about {
                    by.entry(a.clone()).or_default().insert(key.clone());
                }
            }
            by
        };
        let (asked_before, asked_after) = (asked(&run.before), asked(&run.after));
        // Plain questions (`x == 200`, `x is None`, `bool(x)`) say what the
        // value is. Where the answers both versions used fit one value,
        // the versions may ask different ones (`x == 200` before, `x in
        // (200, 204)` after): both runs then hold for that value.
        let (settled, contradicting) =
            settled_values(&run.before, &run.after, &asked_before, &asked_after);
        // Only values both versions ask about: a settled value only one
        // version asks about can still be a dependency the other replaced.
        let asked_in = |by: &BTreeMap<String, BTreeSet<String>>, value: &str| {
            by.keys().any(|v| related_values(v, value))
        };
        let shared: BTreeSet<&String> = settled
            .iter()
            .filter(|v| asked_in(&asked_before, v) && asked_in(&asked_after, v))
            .collect();
        let unsettled = |by: &BTreeMap<String, BTreeSet<String>>| {
            let mut by = by.clone();
            by.retain(|value, _| !shared.contains(value));
            by
        };
        let (asked_before, asked_after) = (unsettled(&asked_before), unsettled(&asked_after));
        // Answers no value can give in both versions (`x == 'dev'` in one,
        // `x == 'prod'` in the other, both true): no input is like that,
        // so the combination is no case.
        if contradicting || run.before.impossible || run.after.impossible {
            continue;
        }
        let keys = |r: &crate::model::SideRun| -> BTreeSet<String> {
            r.questions.iter().map(|(k, _)| k.clone()).collect()
        };
        let asked_by_one: Vec<String> = keys(&run.before)
            .symmetric_difference(&keys(&run.after))
            .cloned()
            .collect();
        // A run answers a question about an outside value the other way
        // when the stub's answer cannot fit the answers it already used
        // about that value (`x == 'auto'` true, then `x == 'multinomial'`
        // must be false): the case is the one with the answers the runs
        // used. A question neither run asked is no part of it.
        let mut used_answers: BTreeMap<&String, bool> = BTreeMap::new();
        for f in run.before.facts.iter().chain(&run.after.facts) {
            used_answers.entry(&f.key).or_insert(f.answer);
        }
        let asked_keys: BTreeSet<&String> = run
            .before
            .questions
            .iter()
            .chain(&run.after.questions)
            .map(|(k, _)| k)
            .chain(&run.settled_by)
            .collect();
        let question_keys: Vec<String> = stub_values
            .keys()
            .filter(|k| k.starts_with('?') && !fixed_stubs.contains_key(*k))
            .cloned()
            .collect();
        for key in question_keys {
            match used_answers.get(&key) {
                Some(&answer) => {
                    stub_values.insert(key, typed(&Value::Bool(answer)));
                }
                None if !asked_keys.contains(&key) => {
                    stub_values.remove(&key);
                }
                None => {}
            }
        }
        // The same case as one already counted (the answers fit only one
        // way): counted once.
        if cases.iter().any(|c: &ExploreCase| {
            c.inputs == inputs && c.fields == field_values && c.stubs == stub_values
        }) {
            continue;
        }
        // Each version relying on answers the other never asks for: one
        // outside dependency took the place of another (`search` before,
        // `finditer` after), and how their answers relate is not known.
        // A question only one version asks (a new check) still counts.
        let keys = |by: &BTreeMap<String, BTreeSet<String>>| -> BTreeSet<String> {
            by.values().flatten().cloned().collect()
        };
        let (keys_before, keys_after) = (keys(&asked_before), keys(&asked_after));
        let replaced = !keys_before.is_subset(&keys_after) && !keys_after.is_subset(&keys_before);
        // The same question about values of another origin in each version
        // (`d.get()#1` is `d.get("pid")` before and `d.get("url")` after):
        // its one answer stands for two different values.
        let origins = |r: &crate::model::SideRun| -> BTreeMap<String, BTreeSet<String>> {
            let mut by: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
            for (key, about) in &r.questions {
                by.entry(key.clone())
                    .or_default()
                    .extend(about.iter().cloned());
            }
            by
        };
        let (origins_before, origins_after) = (origins(&run.before), origins(&run.after));
        let renamed = origins_before.iter().any(|(key, about)| {
            !fixed_stubs.contains_key(key)
                && origins_after.get(key).is_some_and(|other| other != about)
        });
        let unpaired_questions =
            replaced || renamed || questions_differ(&asked_before, &asked_after);
        // A side that finished past an unknown value it did not use, where
        // the other side raises: that value may have raised too. Not so
        // for calls of outside code that both made before their paths
        // parted: an exception there would end both.
        let assumed = |r: &crate::model::SideRun| {
            r.diagnostics.iter().any(|d| {
                d.contains("an exception there is not modeled")
                    && !(run.shared_calls && d.starts_with("a call outside the analyzed code"))
            })
        };
        let unsure_error = (run.before.status == RunStatus::Error)
            != (run.after.status == RunStatus::Error)
            && [&run.before, &run.after]
                .iter()
                .any(|r| r.status != RunStatus::Error && assumed(r));
        // A made-up stub value of the wrong kind: a method looked up on a
        // number or None that a stubbed call returned (`QgsPointXY(...)`
        // stubbed with 0, then `.x()`), or such a value iterated, indexed,
        // called or used as an index (`text[:m.end()]` with `end` stubbed
        // with 0.0). The error says nothing about the code.
        // The wrong kind must be one a used stub's value has (or holds):
        // `'int' object has no attribute 'begin'` with only `time.monotonic`
        // stubbed with a float came from a generated input, and is an
        // error of the code for that input.
        let wrong_stub = |r: &crate::model::SideRun, used: &BTreeSet<String>| {
            wrong_kind_error(r)
                && used
                    .iter()
                    .any(|name| match side_exception(r).and_then(wrong_kind_type) {
                        Some(ty) => stub_raw.get(name).is_none_or(|v| holds_type(v, ty, 0)),
                        None => true,
                    })
        };
        let stub_guess =
            wrong_stub(&run.before, &used_before) || wrong_stub(&run.after, &used_after);
        // A dict given to an input that the code also reads as an object
        // (`style["font_size"]`, then `style.font_config` in a callee):
        // the code expects another kind of object, so the error says
        // nothing about the code (WeasyPrint's `split_first_line`).
        let dict_as_object = |r: &crate::model::SideRun| {
            dict_inputs
                && side_exception(r).is_some_and(|e| {
                    e.starts_with("AttributeError: 'dict' object has no attribute")
                })
        };
        let input_guess = dict_as_object(&run.before) || dict_as_object(&run.after);
        // Both versions fail on a generated value of the wrong kind, each
        // in its own way (`'int' object is not subscriptable` before,
        // `'int' object has no attribute 'messages'` after): neither takes
        // such a value, so how they fail says nothing about the change.
        let both_reject = wrong_kind_error(&run.before) && wrong_kind_error(&run.after);
        // Where both versions do the same with these values (return the
        // same value or raise the same exception, through the same
        // branches), assumptions that may not fit both runs made no
        // difference: whatever the outside values really are, inputs like
        // these behave the same. A difference still needs both runs to
        // stand on the same assumptions.
        let agree = !run.comparisons.iter().any(|c| {
            (c.kind == NodeKind::Condition && c.comparison == Comparison3::Different)
                || c.status_changed
        }) && ((returned && run.result.comparison == Comparison3::Same)
            || (run.before.status == RunStatus::Error
                && run.after.status == RunStatus::Error
                && run
                    .before
                    .reason
                    .as_deref()
                    .map(|r| r.split(':').next().unwrap_or(r))
                    == run
                        .after
                        .reason
                        .as_deref()
                        .map(|r| r.split(':').next().unwrap_or(r))));
        // The versions take another branch at a condition both decided
        // before taking any value given for outside code, after the same
        // decisions until then (`kind not in KINDS` true before, false
        // after): the paths differ whatever the outside code does, so
        // stubs and questions the versions do not share do not hide it.
        let splits = |b: &[(String, bool)], a: &[(String, bool)]| {
            b.iter()
                .zip(a)
                .find(|(x, y)| x != y)
                .is_some_and(|(x, y)| x.0 == y.0)
        };
        // When one version's outcome follows from the input alone and the
        // other's does not, the paths also part where the other decides,
        // from the input alone, a condition the first does not: a branch
        // added before the `raise` the old version reaches
        // (Qwen-MM-Plugins' `backend == "serply"`), or another condition at
        // the same point.
        let parts = |b: &[(String, bool)], a: &[(String, bool)], certain: (bool, bool)| {
            certain.0 != certain.1
                && match b.iter().zip(a).find(|(x, y)| x != y) {
                    Some((x, y)) => x.0 != y.0,
                    None => (b.len() < a.len() && certain.0) || (a.len() < b.len() && certain.1),
                }
        };
        let outcome = |r: &crate::model::SideRun| -> Outcome {
            (
                r.status,
                r.reason.clone(),
                r.result.as_ref().map(|v| v.repr.clone()),
            )
        };
        // Whether each version's outcome follows from the input alone.
        let mut certain = (run.before.assumes_nothing, run.after.assumes_nothing);
        let mut known_split = splits(&run.before.known_conditions, &run.after.known_conditions);
        // The same for the conditions of the entry alone, without those the
        // constructors of its inputs decided.
        let own = |r: &crate::model::SideRun| -> Vec<(String, bool)> {
            r.known_conditions[r.built_conditions..].to_vec()
        };
        let (own_before, own_after) = (own(&run.before), own(&run.after));
        let mut own_split = splits(&own_before, &own_after);
        // A value given for outside code early on (a clock read first):
        // the conditions come from a run of the same input with none, where
        // a condition that needs one stops the run instead. A version that
        // ends the same way there ends so whatever the outside code does.
        if (unpaired_stubs || unpaired_questions || unsure_error) && !agree {
            let key = serde_json::to_string(&current.inputs).unwrap_or_default();
            if !decided_alone.contains_key(&key) {
                let mut alone = current.clone();
                for stubs in [
                    &mut alone.stubs,
                    &mut alone.stubs_before,
                    &mut alone.stubs_after,
                ] {
                    stubs.retain(|name, _| fixed_stubs.contains_key(name));
                }
                let r = super::run_summary(&alone, before, after)?;
                SPENT.with(|s| s.set(s.get() + r.before.steps + r.after.steps));
                let ends = (outcome(&r.before), outcome(&r.after));
                let own_ends = (own(&r.before), own(&r.after));
                decided_alone.insert(
                    key.clone(),
                    (
                        r.before.known_conditions,
                        r.after.known_conditions,
                        ends.0,
                        ends.1,
                        own_ends,
                    ),
                );
            }
            if let Some((b, a, end_b, end_a, (own_b, own_a))) = decided_alone.get(&key) {
                let settled = |end: &Outcome, r: &crate::model::SideRun| {
                    matches!(end.0, RunStatus::Value | RunStatus::Error) && *end == outcome(r)
                };
                certain.0 |= settled(end_b, &run.before);
                certain.1 |= settled(end_a, &run.after);
                known_split = known_split || splits(b, a) || parts(b, a, certain);
                own_split = own_split || splits(own_b, own_a) || parts(own_b, own_a, certain);
            }
            known_split = known_split
                || parts(
                    &run.before.known_conditions,
                    &run.after.known_conditions,
                    certain,
                );
            own_split = own_split || parts(&own_before, &own_after, certain);
        }
        let known_split = known_split || own_split;
        // Paths that part at a condition the input alone decides, where
        // the version that raises took no value from outside: the other
        // went another way whatever the unknown value it passed did, so
        // that value no longer leaves the error change in doubt.
        let raising_certain = if run.before.status == RunStatus::Error {
            certain.0
        } else {
            certain.1
        };
        // A `raise` of the analyzed code that the inputs alone lead to (a
        // new check of an argument), or an error of what it computes from
        // them (`range()` with a step of zero, a key a dict lacks): the
        // other version goes past it, and an exception outside code may
        // raise there is another one. Not one that says that the input is
        // of a wrong kind, which outside code would not take either.
        let checks = [&run.before, &run.after]
            .into_iter()
            .filter(|r| r.status == RunStatus::Error)
            .all(|r| r.own_raise || computed_error(r));
        // A name that no line gave a value: the same answers lead the other
        // version past that line, and outside code raises no such error.
        let unbound = [&run.before, &run.after].into_iter().any(|r| {
            side_exception(r)
                .is_some_and(|e| e.starts_with("UnboundLocalError") || e.starts_with("NameError"))
        });
        let unsure_error =
            unsure_error && !unbound && !((known_split || checks) && raising_certain);
        let split_past_assumptions =
            known_split && (unpaired_stubs || unpaired_questions) && !agree;
        let unpaired_stubs = unpaired_stubs && !agree && !known_split;
        let unpaired_questions = unpaired_questions && !agree && !known_split;
        let input_guess = input_guess && !agree;
        let both_reject = both_reject && !agree;
        let incomplete = !same_build_error
            && (unpaired_stubs
                || unpaired_questions
                || stub_guess
                || input_guess
                || both_reject
                || unsure_error
                || matches!(run.before.status, RunStatus::Unknown | RunStatus::Absent)
                || matches!(run.after.status, RunStatus::Unknown | RunStatus::Absent));
        let unknown =
            incomplete || (returned && run.result.comparison == Comparison3::NotComparable);
        // A run that stops at an unknown value has no path to compare: what
        // happens after that point is not known.
        // One the constructor alone takes is not a branch of the entry,
        // unless it leaves the outcomes without a comparison.
        let branch_changed = !incomplete
            && (own_split
                || split_past_assumptions
                || run.comparisons.iter().any(|c| {
                    (c.kind == NodeKind::Condition && c.comparison == Comparison3::Different)
                        || c.status_changed
                }));
        // Past such a split, outcomes that both rest on values made up for
        // different outside calls say nothing about each other; one that
        // rests on none is certain, and the other is compared with it.
        let outcomes_compare = !split_past_assumptions || certain.0 || certain.1;
        // One type of exception, raised on purpose in both: a status it
        // holds decides, then what the runs left behind.
        let other_exception =
            !incomplete && outcomes_compare && run.result.exception_values.is_some();
        let output_changed = !incomplete
            && outcomes_compare
            && !other_exception
            && (returned || run.result.raised_alike)
            && run.result.comparison == Comparison3::Different;
        // The exception type, not its message, decides an error change; a
        // version where the function is absent or unknown is not compared.
        let exc_type = |r: &Option<String>| {
            r.as_deref()
                .map(|s| s.split(':').next().unwrap_or(s).to_owned())
        };
        let error_changed = !incomplete
            && outcomes_compare
            && match (run.before.status, run.after.status) {
                (RunStatus::Error, RunStatus::Error) => {
                    other_exception
                        || run.result.raised_apart.unwrap_or_else(|| {
                            exc_type(&run.before.reason) != exc_type(&run.after.reason)
                        })
                }
                (RunStatus::Error, _) | (_, RunStatus::Error) => true,
                _ => false,
            };
        let same_error = same_build_error
            || (run.before.status == RunStatus::Error
                && run.after.status == RunStatus::Error
                && !error_changed
                && !output_changed
                && outcomes_compare
                && !incomplete);
        // The outcome was reached past code outside the repository.
        let external = !unknown
            && (stub_values.keys().any(|k| k.starts_with('?'))
                || [&run.before, &run.after].iter().any(|r| {
                    r.diagnostics.iter().any(|d| {
                        d.starts_with("a call outside the analyzed code")
                            || d.starts_with("calls outside the analyzed code")
                    }) || r
                        .result
                        .as_ref()
                        .is_some_and(|v| v.repr.contains("<external "))
                }));
        counts.external += u32::from(external);
        counts.output_changed += u32::from(output_changed);
        counts.branch_changed += u32::from(branch_changed);
        counts.error_changed += u32::from(error_changed);
        counts.same_error += u32::from(same_error);
        counts.unknown += u32::from(unknown);
        let same = !incomplete
            && returned
            && run.result.comparison == Comparison3::Same
            && !branch_changed;
        counts.same += u32::from(same);
        // The rule that made the case unknown, when neither side's own
        // reason says it.
        let side_unknown =
            |r: &crate::model::SideRun| matches!(r.status, RunStatus::Unknown | RunStatus::Absent);
        let module = after.module_of(entry).or_else(|| before.module_of(entry));
        // Both versions ran to the end, and what they use of the code
        // outside the repository surely differs.
        // A stub may stand for a function of the analyzed code that the run
        // could not follow: what it does is not known.
        let own = |f: &&String| before.function(f).is_some() || after.function(f).is_some();
        let outside_change = (unknown
            && !(stub_guess || input_guess || both_reject)
            && !side_unknown(&run.before)
            && !side_unknown(&run.after))
        .then(|| {
            if unpaired_stubs {
                (!used_before
                    .symmetric_difference(&used_after)
                    .any(|f| own(&f)))
                .then(|| outside_sides("calls", &used_before, &used_after))
                .flatten()
            } else if unpaired_questions && (replaced || !renamed) {
                outside_sides("decides on", &keys_before, &keys_after)
            } else if unpaired_questions {
                origins_before.iter().find_map(|(key, about)| {
                    let other = origins_after.get(key).filter(|other| *other != about)?;
                    let (b, a) = (
                        about.difference(other).next()?,
                        other.difference(about).next()?,
                    );
                    super::outside::differ(b, a).then(|| super::outside::difference(b, a))
                })
            } else if unsure_error {
                run.lone_call.clone()
            } else {
                run.result.outside_change.clone()
            }
        })
        .flatten()
        .map(|text| match module {
            Some(module) => super::outside::within(&text, module),
            None => text,
        });
        let unknown_reason = (unknown && !side_unknown(&run.before) && !side_unknown(&run.after))
            .then(|| {
                if stub_guess {
                    WRONG_STUB
                } else if input_guess {
                    WRONG_INPUT
                } else if both_reject {
                    BOTH_REJECT
                } else if unpaired_stubs {
                    let of_code = |used: &BTreeSet<String>| used.iter().filter(own).cloned().collect();
                    let made_up: [BTreeSet<String>; 2] = [&used_before, &used_after].map(of_code);
                    if made_up[0] != made_up[1] {
                        let differ = only_in_one(&made_up[0], &made_up[1]);
                        return format!("{MADE_UP_RESULTS} ({differ})");
                    }
                    return format!("{DIFFERENT_CALLS} ({})", only_in_one(&used_before, &used_after));
                } else if unpaired_questions && (replaced || renamed) {
                    let differ = if replaced {
                        only_in_one(&keys_before, &keys_after)
                    } else {
                        renamed_question(&origins_before, &origins_after)
                    };
                    return format!("{DIFFERENT_VALUES} ({differ})");
                } else if unpaired_questions {
                    return format!(
                        "{DIFFERENT_QUESTIONS} ({})",
                        only_in_one(&keys_before, &keys_after)
                    );
                } else if unsure_error {
                    "only one version raises, and the other went past an unknown value that may have raised too"
                } else {
                    run.result
                        .not_comparable
                        .as_deref()
                        .unwrap_or("the returned values cannot be compared")
                }
                .to_owned()
            });
        let (before_result, after_result) = (case_result(&run.before), case_result(&run.after));
        // An output change with equal returned values is in what the
        // function left in its arguments (`self` after `__init__`).
        let difference = (output_changed && before_result.result == after_result.result)
            .then(|| {
                let left: Vec<&str> = run
                    .assumptions
                    .iter()
                    .filter(|a| a.starts_with("the function leaves "))
                    .map(String::as_str)
                    .collect();
                if left.is_empty() {
                    "the returned values differ in what they hold, not in how they print".to_owned()
                } else {
                    left.join("; ")
                }
            })
            .or_else(|| {
                (output_changed && dicts_differ_in_order(&before_result, &after_result)).then(
                    || "only the order of the dict's keys differs: the dicts are equal with ==, iteration and printing differ".to_owned(),
                )
            })
            .or_else(|| {
                output_changed
                    .then(|| printed_alike_difference(&before_result, &after_result))
                    .flatten()
            });
        current.stubs.remove(super::ASK_APART);
        current.stubs.remove(super::INTERRUPT_LOOPS);
        for stub in run.before.interrupted.union(&run.after.interrupted) {
            let yes = Value::Bool(true);
            current.stubs.insert(stub.clone(), json(&yes));
            stub_values.insert(stub.clone(), typed(&yes));
        }
        let scenario = Some(Box::new(CaseScenario {
            entry: current.entry.clone(),
            inputs: current.inputs.clone(),
            stubs: current.stubs.clone(),
            then_call: current.then_call.iter().map(|c| c.inputs.clone()).collect(),
        }));
        // A case of a returned function is a case of the function that
        // returned it: its inputs, then these ones for the call.
        let (inputs, then_call, field_values, stub_values) = match maker {
            Some((m, _)) => {
                let mut then_call = m.then_call.clone();
                then_call.push(inputs);
                let mut stubs = stub_values;
                stubs.extend(m.stubs.iter().map(|(k, v)| (k.clone(), v.clone())));
                (m.inputs.clone(), then_call, m.fields.clone(), stubs)
            }
            None => (inputs, Vec::new(), field_values, stub_values),
        };
        let difference = outside_change
            .clone()
            .or_else(|| (other_exception.then(|| run.result.exception_values.clone())).flatten())
            .or(difference);
        let mut case = ExploreCase {
            inputs,
            then_call,
            scenario,
            fields: field_values,
            stubs: stub_values,
            before: before_result,
            after: after_result,
            output_changed,
            branch_changed,
            error_changed,
            same_error,
            unknown,
            unknown_reason,
            external,
            outside_changed: outside_change.is_some(),
            difference,
            other_deeds: (same || same_error && run.result.raised_alike)
                .then(|| run.result.other_deeds.clone())
                .flatten()
                .map(|text| match module {
                    Some(module) => super::outside::within(&text, module),
                    None => text,
                }),
            hidden: options.changed.map_or_else(Vec::new, |changed| {
                used_before
                    .union(&used_after)
                    .filter(|f| changed.reaches(f))
                    .cloned()
                    .collect()
            }),
            changed_ran: [
                run.before.changed_ran.clone(),
                run.after.changed_ran.clone(),
            ],
            raised_at: run.after.raised_at.clone(),
            may_raise: of_both(&run.before.may_raise, &run.after.may_raise),
            not_set: of_both(&run.before.not_set, &run.after.not_set),
            followed: run.before.followed || run.after.followed,
            asked_by_one,
            confidence: None,
            confidence_reason: None,
        };
        if let Some((level, why)) = confidence(&case, &run) {
            case.confidence = Some(level);
            case.confidence_reason = Some(why.to_owned());
        }
        // One of the round before, met again with other combinations.
        if refused.is_some() && cases.iter().any(|c| same_case(c, &case)) {
            counts.external -= u32::from(external);
            counts.output_changed -= u32::from(output_changed);
            counts.branch_changed -= u32::from(branch_changed);
            counts.error_changed -= u32::from(error_changed);
            counts.same_error -= u32::from(same_error);
            counts.unknown -= u32::from(unknown);
            counts.same -= u32::from(same);
            continue;
        }
        cases.push(case);
        ran.push(RanCase {
            combination: k,
            open,
            same,
        });
        let in_each = idx.len() * (idx.len() + 1) / 2;
        to_count.push(idx);
        let more = k + 1 < max_cases.max(1) && ((k + 1) as u64) < total;
        if trial
            && more
            && cases.len() == TRIAL_CASES
            && counts.unknown as usize == TRIAL_CASES
            && found
                .iter()
                .any(|(s, _)| !unknown_stubs.contains(s) && can_give(before, after, entry, s))
        {
            cut_short = true;
            break;
        }
        // Made-up results that keep a loop going (the next page of a list):
        // the other cases would only spend the steps of the rounds to come.
        if more
            && !unknown_stubs.is_empty()
            && cases.len() == TRIAL_CASES
            && cases.iter().all(ran_out)
        {
            notes.push(format!(
                "Explore stopped after {TRIAL_CASES} cases: all of them ran out of steps"
            ));
            break;
        }
        if more
            && cases.len().saturating_mul(in_each) >= pairs
            && let Some(reason) = same_unknown_reason(&cases)
            && {
                for idx in to_count.drain(..) {
                    for a in 0..idx.len() {
                        for b in a..idx.len() {
                            tried.insert((a, idx[a], b, idx[b]));
                        }
                    }
                }
                tried.len() >= pairs
            }
        {
            let how = if cases.iter().all(|c| c.outside_changed) {
                "in all of them the versions use outside code differently".to_owned()
            } else {
                format!("all of them ended UNKNOWN for the same reason ({reason})")
            };
            notes.push(format!(
                "Explore stopped after {} cases: every pair of input values was in one of them and {how}",
                cases.len()
            ));
            break;
        }
    }
    looked_up.keep(&dims, &params);
    if left_out > 0 {
        let why = if endless(&answered, &cases) {
            "with their questions about outside values answered, the others all ran out of steps"
        } else {
            "this function's share of the exploration was used up before the questions they ask about outside values were answered"
        };
        notes.push(format!("{left_out} case(s) left out: {why}"));
    }
    Ok(Exploration {
        entry: entry.to_owned(),
        skipped: None,
        same_code: false,
        new_code: false,
        open_questions,
        cut_short,
        ran,
        notes,
        changed_lines: None,
        suspects: Vec::new(),
        dimensions: dims
            .into_iter()
            .enumerate()
            .map(|(d, (name, kind, values))| ExploreDimension {
                name,
                kind,
                values: values
                    .iter()
                    .enumerate()
                    .map(|(i, v)| {
                        if i + 1 == values.len() && real_call.contains(&d) {
                            let mut t = typed(&Value::None);
                            t.ty = "call";
                            t.repr = "real call".into();
                            t
                        } else {
                            typed(v)
                        }
                    })
                    .collect(),
            })
            .collect(),
        combinations: total,
        counts,
        cases,
    })
}

/// The input and the keyword its constructor rejected in this version
/// (`input 'style' cannot be built in this version (TypeError: __init__()
/// got an unexpected keyword argument 'font_config')`).
fn unexpected_keyword(r: &crate::model::SideRun) -> Option<(String, String)> {
    if r.status != RunStatus::Unknown {
        return None;
    }
    let rest = r.reason.as_deref()?.strip_prefix("input '")?;
    let (param, rest) = rest.split_once("' cannot be built in this version (TypeError: ")?;
    let (_, key) = rest.split_once("unexpected keyword argument '")?;
    let (key, _) = key.split_once('\'')?;
    Some((param.to_owned(), key.to_owned()))
}

/// Whether two returned dicts hold the same items in another order.
fn dicts_differ_in_order(b: &CaseResult, a: &CaseResult) -> bool {
    let items = |r: &CaseResult| -> Option<Vec<String>> {
        let json = r.result.as_ref()?.json.as_deref()?;
        let v: serde_json::Value = serde_json::from_str(json).ok()?;
        let mut items: Vec<String> = v
            .get("dict")?
            .as_array()?
            .iter()
            .map(serde_json::Value::to_string)
            .collect();
        items.sort();
        Some(items)
    };
    b.result != a.result && matches!((items(b), items(a)), (Some(x), Some(y)) if x == y)
}

/// Two returned values that print alike but hold different values (a
/// dict from outside with other items written into it, `<external
/// json.load(...)>`): the first parts that differ, with each version's
/// value.
fn printed_alike_difference(b: &CaseResult, a: &CaseResult) -> Option<String> {
    use serde_json::Value as J;
    fn walk(path: &str, x: Option<&J>, y: Option<&J>, depth: usize, out: &mut Vec<String>) {
        if x == y {
            return;
        }
        let show = |v: Option<&J>| {
            v.map_or("(not set)".to_owned(), |v| {
                let t = v.to_string();
                match t.char_indices().nth(60) {
                    Some((i, _)) => format!("{}...", &t[..i]),
                    None => t,
                }
            })
        };
        match (x, y) {
            (Some(J::Object(p)), Some(J::Object(q))) if depth < 6 => {
                let keys: BTreeSet<&String> = p.keys().chain(q.keys()).collect();
                for k in keys {
                    // The scenario form of an object: its fields are its parts.
                    let sub = if matches!(k.as_str(), "fields" | "dict") {
                        path.to_owned()
                    } else if k.starts_with('[') || path.is_empty() {
                        format!("{path}{k}")
                    } else {
                        format!("{path}.{k}")
                    };
                    walk(&sub, p.get(k), q.get(k), depth + 1, out);
                }
            }
            (Some(J::Array(p)), Some(J::Array(q))) if depth < 6 && p.len() == q.len() => {
                for (i, (u, v)) in p.iter().zip(q).enumerate() {
                    walk(&format!("{path}[{i}]"), Some(u), Some(v), depth + 1, out);
                }
            }
            _ => out.push(format!(
                "{} {} vs {}",
                if path.is_empty() { "the value" } else { path },
                show(x),
                show(y)
            )),
        }
    }
    let (x, y) = (b.result.as_ref()?, a.result.as_ref()?);
    if x.repr != y.repr {
        return None;
    }
    let parse = |t: &crate::model::TypedValue| -> Option<J> {
        serde_json::from_str(t.json.as_deref()?).ok()
    };
    let (p, q) = (parse(x)?, parse(y)?);
    let mut parts = Vec::new();
    walk("", Some(&p), Some(&q), 0, &mut parts);
    if parts.is_empty() {
        return None;
    }
    // What both versions set says more than a new attribute.
    parts.sort_by_key(|p| p.contains("(not set)"));
    let more = parts.len().saturating_sub(3);
    parts.truncate(3);
    if more > 0 {
        parts.push(format!("{more} more"));
    }
    Some(format!(
        "the returned values print alike and differ in {}",
        parts.join(", ")
    ))
}

/// How far the changed output or error of a case can be trusted. The rule
/// comes from 120 findings of the pilot checked by hand (docs/PILOT.md):
/// errors of a value of the wrong kind were real in 40% of them, error
/// changes past code outside the repository in about half, output changes
/// that did not rely on such code and findings without made-up inputs in
/// all of them.
fn confidence(
    case: &ExploreCase,
    run: &crate::model::ScenarioRun,
) -> Option<(Confidence, &'static str)> {
    if case.unknown || !(case.output_changed || case.error_changed) {
        return None;
    }
    let made_up = |r: &crate::model::SideRun| {
        wrong_kind_error(r)
            || side_exception(r).is_some_and(|e| {
                e.starts_with("TypeError: string indices must be integers")
                    || (e.starts_with("TypeError: ")
                        && e.ends_with("indices must be integers or slices, not str"))
            })
    };
    Some(if made_up(&run.before) || made_up(&run.after) {
        (
            Confidence::Low,
            "an error of a value of the wrong kind, which a made-up input or stub value can cause",
        )
    } else if run.by_set_order {
        (
            Confidence::Medium,
            "the versions differ in one order of a set and agree in another; the order changes from one run of Python to the next",
        )
    } else if (case.stubs.iter()).any(|(k, v)| {
        reach::makes_raise(k) && *v == crate::model::TypedValue::of(&Value::Bool(true))
    }) {
        (
            Confidence::Medium,
            "the versions differ where a call, or the body of a `with`, is made to raise an exception; whether it can is not known",
        )
    } else if case.error_changed && run.result.exception_values.is_some() {
        (
            if case.external {
                Confidence::Medium
            } else {
                Confidence::High
            },
            "a statement of each version raises this exception, with another value in it",
        )
    } else if case.error_changed && !case.output_changed && case.external {
        (
            Confidence::Low,
            "only the error changed, past code outside the repository whose values are made up",
        )
    } else if (case.inputs.values()).any(|v| v.repr.contains(GOES_ON)) {
        (
            Confidence::Medium,
            "the constructor of an input raises an exception on every value made up for it, so whether such an object can be there is not known",
        )
    } else if case.inputs.is_empty() && case.then_call.iter().all(BTreeMap::is_empty) {
        (Confidence::High, "no input is made up")
    } else if case.output_changed && !case.external && case.stubs.is_empty() {
        (
            Confidence::High,
            "what the function returns or leaves in its arguments, module-level names or class attributes changed for these inputs, with no value made up for code outside the repository",
        )
    } else if case.output_changed && !case.external {
        (
            Confidence::High,
            "what the function returns or leaves in its arguments, module-level names or class attributes changed for these inputs, with made-up results of calls outside the repository but no question about those results",
        )
    } else if case.external && case.output_changed && case.stubs.is_empty() {
        (
            Confidence::Medium,
            "the changed result is made from values of code outside the repository, which the run does not have",
        )
    } else if case.external {
        (
            Confidence::Medium,
            "the change relies on made-up values for code outside the repository",
        )
    } else {
        (
            Confidence::Medium,
            "the error changed for made-up inputs, which real callers may not pass",
        )
    })
}

/// An error of what the code computes, or of how it calls its own
/// functions, whatever kind of values it was given. A text given where the
/// format asks for a number (`"{:02X}".format("a")`) is of a wrong kind.
fn computed_error(r: &crate::model::SideRun) -> bool {
    let Some(reason) = side_exception(r) else {
        return false;
    };
    let kind = reason.split(':').next().unwrap_or(reason);
    match kind {
        "ValueError" if reason.contains("Unknown format code") => false,
        "ValueError" | "KeyError" | "IndexError" | "ZeroDivisionError" | "OverflowError"
        | "UnboundLocalError" | "NameError" => true,
        "TypeError" => {
            reason.contains("() missing ")
                || reason.contains("() takes ")
                || reason.contains("() got an unexpected keyword argument")
                || reason.contains("() got multiple values for argument")
        }
        _ => false,
    }
}

/// An AttributeError for a method a number, a bool, None, a str or a
/// container lacks: what a made-up stub value of the wrong kind gives.
fn wrong_kind_error(r: &crate::model::SideRun) -> bool {
    side_exception(r).is_some_and(wrong_kind_reason)
}

fn wrong_kind_reason(reason: &str) -> bool {
    {
        let scalar = ["'int'", "'float'", "'bool'", "'NoneType'"];
        let builtin = ["'str'", "'list'", "'dict'", "'tuple'", "'set'"];
        builtin
            .iter()
            .any(|t| {
                reason.starts_with(&format!("AttributeError: {t} object has no attribute"))
                    || reason.starts_with(&format!(
                        "TypeError: {t} object does not support the context manager protocol"
                    ))
                    || reason.starts_with(&format!(
                        "TypeError: {t} object does not support the asynchronous context manager protocol"
                    ))
            })
            || scalar.iter().any(|t| {
                reason.starts_with(&format!("AttributeError: {t} object has no attribute"))
                    || [
                        "is not iterable",
                        "is not subscriptable",
                        "is not callable",
                        "cannot be interpreted as an integer",
                        "does not support the context manager protocol",
                        "does not support the asynchronous context manager protocol",
                    ]
                    .iter()
                    .any(|tail| reason.starts_with(&format!("TypeError: {t} object {tail}")))
            })
            || reason.starts_with("TypeError: slice indices must be integers")
            || ["float", "NoneType"].iter().any(|t| {
                reason.starts_with("TypeError: ")
                    && reason.ends_with(&format!("indices must be integers or slices, not {t}"))
            })
            // A number or None unpacked or measured (`a, b = helper()`,
            // `len(rows)`), or a stub tuple of another size unpacked.
            || ["int", "float", "bool", "NoneType"].iter().any(|t| {
                reason.starts_with(&format!("TypeError: cannot unpack non-iterable {t} object"))
                    || reason.starts_with(&format!("TypeError: object of type '{t}' has no len()"))
            })
            || reason.starts_with("ValueError: not enough values to unpack")
            || reason.starts_with("ValueError: too many values to unpack")
            // Text, a container or None in arithmetic with a number
            // (`'str' ** 'int'`, `None + 1`).
            || reason.starts_with("TypeError: unsupported operand type(s) for ")
            || reason.starts_with("TypeError: can only concatenate ")
            || reason.starts_with("TypeError: can't multiply sequence by non-int")
            || reason.starts_with("TypeError: bad operand type for unary ")
            || needs_text(reason).is_some()
            // A made-up value where a class is needed (`issubclass(cls, X)`).
            || reason.starts_with("TypeError: issubclass() arg 1 must be a class")
            || reason.starts_with("TypeError: isinstance() arg 2 must be a type")
            || reason.starts_with("TypeError: issubclass() arg 2 must be a class")
    }
}

/// The type of a value that a function of Python turned away for text (or
/// for the kinds it takes beside text), empty where the error does not name
/// it: `json.loads(1)`, `eval(1)`, `"a".replace(1, "b")`. Only the texts
/// Python itself gives: a check of the analyzed code is a result.
fn needs_text(reason: &str) -> Option<&str> {
    const NAMED: &[&str] = &[
        "the JSON object must be str, bytes or bytearray, not ",
        "int() argument must be a string, a bytes-like object or a real number, not ",
        "float() argument must be a string or a real number, not ",
        "argument should be a bytes-like object or ASCII string, not ",
        "a bytes-like object is required, not ",
        "join() argument must be str, bytes, or os.PathLike object, not ",
        "stat: path should be string, bytes, os.PathLike or integer, not ",
        "attribute name must be string, not ",
        "startswith first arg must be str or a tuple of str, not ",
        "endswith first arg must be str or a tuple of str, not ",
        "fromhex() argument must be str, not ",
        "removeprefix() argument must be str, not ",
        "removesuffix() argument must be str, not ",
        "isoformat() argument 1 must be a unicode character, not ",
        "must be str or None, not ",
        "must be str, not ",
        "str expected, not ",
        "%d format: a real number is required, not ",
        "ord() expected string of length 1, but ",
    ];
    const UNNAMED: &[&str] = &[
        "eval() arg 1 must be a string, bytes or code object",
        "fromisoformat: argument must be str",
        "strip arg must be None or str",
        "can only join an iterable",
    ];
    // `replace() argument 1 must be str, not int`.
    const NUMBERED: &[&str] = &[
        "strptime", "strftime", "replace", "find", "rfind", "index", "rindex", "count", "encode",
        "decode",
    ];
    if let Some(ty) = kind_in_text(reason) {
        return Some(ty);
    }
    let rest = reason.strip_prefix("TypeError: ")?;
    if UNNAMED.contains(&rest) {
        return Some("");
    }
    let numbered = || {
        let (name, rest) = rest.split_once("() argument ")?;
        let (_, ty) = rest.split_once(" must be str, not ")?;
        NUMBERED.contains(&name).then_some(ty)
    };
    let ty = NAMED.iter().find_map(|t| rest.strip_prefix(t));
    let ty = ty.or_else(numbered)?;
    let ty = ty.strip_suffix(" found").unwrap_or(ty).trim_matches('\'');
    Some(if ty == "None" { "NoneType" } else { ty })
}

/// The type of a value code that needs text turned away: `re.match(p, 1)`,
/// `", ".join([1])`, `open(1.0)`, `1 in "text"`, `x in 1`.
fn kind_in_text(reason: &str) -> Option<&str> {
    let rest = reason.strip_prefix("TypeError: ")?;
    if let Some(ty) = rest.strip_prefix("expected string or bytes-like object, got '") {
        return ty.strip_suffix('\'');
    }
    if let Some(ty) = rest.strip_prefix("argument of type '") {
        return ty.strip_suffix("' is not iterable");
    }
    if let Some((_, ty)) = rest.split_once("expected str instance, ") {
        return ty.strip_suffix(" found");
    }
    if let Some((_, ty)) = rest.split_once(" a bytes-like object, ") {
        return ty.strip_suffix(" found");
    }
    match rest {
        "cannot use a string pattern on a bytes-like object" => return Some("bytes"),
        "cannot use a bytes pattern on a string-like object" => return Some("str"),
        _ => {}
    }
    rest.strip_prefix("expected str, bytes or os.PathLike object, not ")
        .or_else(|| rest.strip_prefix("'in <string>' requires string as left operand, not "))
}

/// The exception a side ended with: its error, or what a generator it
/// returned raised after its items (`<generator object f> yielding 1, then
/// raising TypeError: ...`), which is the same error read later.
fn side_exception(r: &crate::model::SideRun) -> Option<&str> {
    exception_of(r.status, r.reason.as_deref(), r.result.as_ref())
}

fn exception_of<'a>(
    status: RunStatus,
    reason: Option<&'a str>,
    result: Option<&'a TypedValue>,
) -> Option<&'a str> {
    match status {
        RunStatus::Error => reason,
        RunStatus::Value => {
            let res = result.filter(|v| v.ty == "generator")?;
            res.repr.rsplit_once("raising ").map(|(_, e)| e)
        }
        _ => None,
    }
}

/// The used stubs (not fixed ones, not answers to questions) whose values
/// hold the type a side's wrong-kind error names, or all of them when the
/// error names none.
fn wrong_kind_suspects(
    run: &crate::model::ScenarioRun,
    stub_raw: &BTreeMap<String, Value>,
    fixed_stubs: &BTreeMap<String, Value>,
) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for r in [&run.before, &run.after] {
        if !wrong_kind_error(r) {
            continue;
        }
        let ty = side_exception(r).and_then(wrong_kind_type);
        for c in &r.stub_calls {
            if fixed_stubs.contains_key(&c.callee) || c.callee.starts_with('?') {
                continue;
            }
            if ty.is_none_or(|ty| stub_raw.get(&c.callee).is_none_or(|v| holds_type(v, ty, 0))) {
                out.insert(c.callee.clone());
            }
        }
    }
    out
}

/// The Python type a wrong-kind error names (`'int'` in `AttributeError:
/// 'int' object has no attribute 'x'`, `float` in `list indices must be
/// integers or slices, not float`); `None` when it names none.
fn wrong_kind_type(reason: &str) -> Option<&str> {
    if let Some((_, ty)) = reason.rsplit_once("indices must be integers or slices, not ") {
        return Some(ty);
    }
    if let Some(rest) = reason.strip_prefix("TypeError: cannot unpack non-iterable ") {
        return rest.strip_suffix(" object");
    }
    if let Some(rest) = reason.strip_prefix("TypeError: object of type '") {
        return rest.split_once('\'').map(|(ty, _)| ty);
    }
    if reason.starts_with("ValueError: not enough values to unpack")
        || reason.starts_with("ValueError: too many values to unpack")
    {
        return Some("tuple|list");
    }
    if let Some(ty) = needs_text(reason).filter(|t| !t.is_empty()) {
        return Some(ty);
    }
    // `unsupported operand type(s) for **: 'str' and 'int'`: either side.
    if let Some(rest) = reason.strip_prefix("TypeError: unsupported operand type(s) for ") {
        let mut quoted = rest.split('\'').skip(1).step_by(2);
        return match (quoted.next(), quoted.next()) {
            (Some(a), Some(b)) if a != b => {
                [a, b].into_iter().find(|t| *t != "int" && *t != "float")
            }
            (Some(a), _) => Some(a),
            _ => None,
        };
    }
    let rest = reason
        .strip_prefix("AttributeError: '")
        .or_else(|| reason.strip_prefix("TypeError: '"))?;
    rest.split_once('\'').map(|(ty, _)| ty)
}

/// Whether `v` is, or holds among its items, a value of the Python type
/// `ty`. What a value from outside gives is from outside too: only its
/// made-up attributes count. Other objects may hold anything.
fn holds_type(v: &Value, ty: &str, depth: usize) -> bool {
    if ty.split('|').any(|t| v.type_name() == t) {
        return true;
    }
    if depth > 8 {
        return false;
    }
    let deeper = |x: &Value| holds_type(x, ty, depth + 1);
    match v {
        Value::List(l) => l.borrow().iter().any(deeper),
        Value::Tuple(items) => items.iter().any(deeper),
        Value::Set(items, _) => items.borrow().iter().any(deeper),
        Value::Dict(d) => d.borrow().iter().any(|(k, x)| deeper(k) || deeper(x)),
        Value::Object(o) if crate::languages::python::value::is_placeholder(&o.class) => {
            o.attrs.borrow().iter().any(|(_, x)| deeper(x))
        }
        Value::Object(_) | Value::New(_) => true,
        _ => false,
    }
}

fn constructor_parameter_has_default(env: &dyn SimEnv, class: &str, name: &str) -> bool {
    let Some(taken) = objects::taken(env, class) else {
        return env.enums().find_method(class, "__init__").is_none();
    };
    (taken.iter().find(|x| x.name() == name)).is_none_or(|x| x.parameter.default.is_some())
}

/// Whether `entry` in `env` takes a keyword `name` (or any keyword through
/// `**kwargs`). Not a function there: assumed to take it.
fn function_accepts(env: &dyn SimEnv, entry: &str, name: &str) -> bool {
    let Some((def, _, _)) = env.function(entry) else {
        return true;
    };
    let p = &def.parameters;
    p.kwarg.is_some()
        || p.posonlyargs
            .iter()
            .chain(p.args.iter())
            .chain(p.kwonlyargs.iter())
            .any(|param| param.parameter.name.id.as_str() == name)
}

/// Whether the class's constructor in `env` takes a keyword `name` (or
/// any keyword through `**kwargs`). No constructor of the analyzed code:
/// assumed to take it.
pub(super) fn constructor_accepts(env: &dyn SimEnv, class: &str, name: &str) -> bool {
    objects::accepts(env, class, name)
}

/// Whether the class's constructor in `env` cannot be called without the
/// parameter `name`.
pub(super) fn constructor_requires(env: &dyn SimEnv, class: &str, name: &str) -> bool {
    let taken = objects::taken(env, class).unwrap_or_default();
    (taken.iter()).any(|x| x.name() == name && x.parameter.default.is_none())
}

/// `self` built by a constructor: parameter, class, argument dimensions.
type CtorGroup = (String, String, Vec<(String, usize)>);

/// How a method can be explored.
pub enum MethodKind {
    /// Needs an instance of this class.
    Instance(String),
    /// Needs a member of this Enum class.
    Member(String),
    /// A static method: called like a function.
    Static,
    /// A classmethod: its first parameter is the class.
    Class,
}

/// The members of the Enum class `class`, or of the classes made from it
/// when it has none (`class Base(Enum)` with methods alone), that both
/// versions have and that use `entry`.
fn members_in_both(class: &str, entry: &str, envs: [&dyn SimEnv; 2]) -> Vec<Value> {
    let [before, after] = envs;
    let index = after.enums();
    let name = entry.rsplit('.').next().unwrap_or(entry);
    let name = name.split('#').next().unwrap_or(name);
    let uses = |c: &str| {
        index.enum_line(c).contains(&class)
            && index.find_method(c, name).is_none_or(|(symbol, _)| {
                symbol
                    .rsplit_once('.')
                    .is_some_and(|(owner, _)| owner == class)
            })
    };
    std::iter::once(class)
        .chain(
            index
                .classes
                .keys()
                .map(String::as_str)
                .filter(|c| *c != class && uses(c)),
        )
        .map(|c| {
            let mut both = index.members(c);
            both.retain(|m| match m {
                Value::Enum(m) => before.enums().member(&m.class, &m.name).is_some(),
                _ => false,
            });
            both
        })
        .find(|members| !members.is_empty())
        .unwrap_or_default()
}

/// The kind of a method whose class the evaluator models; `None` for
/// methods of classes it cannot model. A property is run as the method it
/// is.
pub fn method_kind(env: &dyn SimEnv, symbol: &str) -> Option<MethodKind> {
    let (owner, name) = symbol.rsplit_once('.')?;
    let of_enum = env.enums().classes.contains_key(owner);
    let def = match of_enum {
        true => env.enums().body_of(owner)?,
        false => env.enums().module_record(owner)?,
    };
    if def.opaque.is_some() && !of_enum {
        return None;
    }
    let instance = |owner: &str| match of_enum {
        true => MethodKind::Member(owner.to_owned()),
        false => MethodKind::Instance(owner.to_owned()),
    };
    let mut accessors = (def.property_setters.values()).chain(def.property_deleters.values());
    if accessors.any(|s| s == name) {
        return Some(instance(owner));
    }
    let own = attribute_of(symbol);
    // `f#2`: the class's when it is the last `def f` of the body.
    if name.contains('#') && def.repeated.get(&own).is_none_or(|last| last != name) {
        return None;
    }
    let name = own.as_str();
    match def.methods.get(name)?.as_str() {
        // What makes the members, with values no input has.
        _ if of_enum && matches!(name, "__new__" | "__init__" | "_generate_next_value_") => None,
        // Called with the class, like a class method.
        "staticmethod" if name == "__new__" => Some(MethodKind::Class),
        "" | "decorated" | "property" | "cached_property" => Some(instance(owner)),
        "staticmethod" => Some(MethodKind::Static),
        "classmethod" => Some(MethodKind::Class),
        _ => None,
    }
}

pub(crate) fn method_skip_reason(before: &dyn SimEnv, after: &dyn SimEnv, symbol: &str) -> String {
    let opaque = symbol.rsplit_once('.').and_then(|(class, _)| {
        [after, before]
            .into_iter()
            .find_map(|env| env.enums().module_record(class)?.opaque.as_deref())
    });
    match opaque {
        Some(why) => format!("the method's class is outside the simulation subset ({why})"),
        None if symbol.contains('#') => {
            "the class defines this name more than once: explored through the code that uses it"
                .into()
        }
        None => "this method's class or kind is outside the simulation subset".into(),
    }
}

/// For a method of an abstract class, the nearest concrete subclass that
/// inherits that method in every version: CPython cannot build the class
/// itself, and the method runs the same on the subclass.
fn concrete_receiver(class: &str, entry: &str, snaps: &[&dyn SimEnv]) -> Option<String> {
    if snaps
        .iter()
        .all(|e| e.enums().abstract_left(class).is_empty())
    {
        return None;
    }
    let method = entry.rsplit('.').next()?;
    let first = snaps.first()?.enums();
    first
        .records
        .iter()
        .filter_map(|(name, r)| {
            let pos = r.bases.iter().position(|b| b == class)?;
            snaps
                .iter()
                .all(|e| {
                    let en = e.enums();
                    en.module_record(name).is_some_and(|d| d.opaque.is_none())
                        && en.abstract_left(name).is_empty()
                        && en
                            .find_method(name, method)
                            .is_some_and(|(sym, _)| sym == entry)
                })
                .then(|| (pos, name.clone()))
        })
        .min()
        .map(|(_, n)| n)
}

/// Whether two outside values are one value or one is read from the other
/// (`r` and `r.headers['a']`): answers about them may contradict each
/// other. Other attributes of the same object (`r.ok`, `r.status_code`)
/// are separate values.
fn related_values(a: &str, b: &str) -> bool {
    let within = |outer: &str, inner: &str| {
        inner
            .strip_prefix(outer)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('.') || rest.starts_with('['))
    };
    within(a, b) || within(b, a)
}

/// The outside values whose questions in both runs are all plain (see
/// [`crate::model::QuestionFact`]) and answered so that one value fits
/// them, with no question about a value read from them that is not; and
/// whether the answers about some value contradict each other.
fn settled_values(
    before: &crate::model::SideRun,
    after: &crate::model::SideRun,
    asked_before: &BTreeMap<String, BTreeSet<String>>,
    asked_after: &BTreeMap<String, BTreeSet<String>>,
) -> (BTreeSet<String>, bool) {
    let mut by_value: BTreeMap<&str, Vec<&crate::model::QuestionFact>> = BTreeMap::new();
    for f in before.facts.iter().chain(&after.facts) {
        by_value.entry(f.about.as_str()).or_default().push(f);
    }
    let mut fits = BTreeSet::new();
    let mut contradicting = false;
    for (value, facts) in &by_value {
        match crate::model::facts_fit(facts) {
            Some(true) => {
                fits.insert(value.to_string());
            }
            Some(false) => contradicting = true,
            None => {}
        }
    }
    let plain = |value: &str, keys: &BTreeSet<String>| {
        keys.iter().all(|k| {
            by_value
                .get(value)
                .is_some_and(|facts| facts.iter().any(|f| f.key == *k))
        })
    };
    let all: BTreeSet<&String> = asked_before.keys().chain(asked_after.keys()).collect();
    let settled = all
        .iter()
        .filter(|value| {
            all.iter().filter(|v| related_values(v, value)).all(|v| {
                fits.contains(v.as_str())
                    && [asked_before, asked_after]
                        .iter()
                        .all(|by| by.get(*v).is_none_or(|keys| plain(v, keys)))
            })
        })
        .map(|v| (*v).clone())
        .collect();
    (settled, contradicting)
}

const DIFFERENT_CALLS: &str = "the versions call different functions outside the analyzed code, so generated stub values do not fit both";
const MADE_UP_RESULTS: &str = "the versions call different functions that the run could not follow to their end, so the results it made up for them do not fit both";
const DIFFERENT_VALUES: &str =
    "the versions ask about different values from outside the analyzed code";
const DIFFERENT_QUESTIONS: &str =
    "the versions ask different questions about a value from outside the analyzed code";

/// What only one version uses, for a reason: the first name of each side.
fn only_in_one(before: &BTreeSet<String>, after: &BTreeSet<String>) -> String {
    let first = |of: &BTreeSet<String>, other: &BTreeSet<String>| {
        of.difference(other)
            .next()
            .map(|n| shortened(n.trim_start_matches('?')))
    };
    match (first(before, after), first(after, before)) {
        (Some(b), Some(a)) => format!("{b} before the change, {a} after"),
        (Some(b), None) => format!("{b} only before the change"),
        (None, Some(a)) => format!("{a} only after the change"),
        (None, None) => "in another order".into(),
    }
}

/// What only one version uses of outside code, for a reader.
fn outside_sides(how: &str, before: &BTreeSet<String>, after: &BTreeSet<String>) -> Option<String> {
    let first = |of: &BTreeSet<String>, other: &BTreeSet<String>| {
        let name = of.difference(other).next()?;
        Some(name.trim_start_matches('?').to_owned())
    };
    use super::outside::{fit, sides};
    Some(match (first(before, after), first(after, before)) {
        (Some(b), Some(a)) => sides(how, &b, &a),
        (Some(b), None) => format!("{how} {} only before the change", fit(&b)),
        (None, Some(a)) => format!("{how} {} only after the change", fit(&a)),
        (None, None) => return None,
    })
}

/// A question both versions ask, about values of another origin in each.
fn renamed_question(
    before: &BTreeMap<String, BTreeSet<String>>,
    after: &BTreeMap<String, BTreeSet<String>>,
) -> String {
    before
        .iter()
        .find_map(|(key, about)| {
            let other = after.get(key).filter(|other| *other != about)?;
            let key = shortened(key.trim_start_matches('?'));
            // Named alike: a module-level value the versions compute from
            // other code.
            Some(
                match (
                    about.difference(other).next(),
                    other.difference(about).next(),
                ) {
                    (Some(b), Some(a)) => {
                        format!(
                            "{key}: {} before the change, {} after",
                            shortened(b),
                            shortened(a)
                        )
                    }
                    (Some(x), None) | (None, Some(x)) => format!("{key}: {}", shortened(x)),
                    (None, None) => key,
                },
            )
        })
        .unwrap_or_else(|| "values of another origin".into())
}

fn shortened(name: &str) -> String {
    const MOST: usize = 120;
    if name.chars().count() <= MOST {
        return name.to_owned();
    }
    let start: String = name.chars().take(MOST).collect();
    format!("{start}...")
}

/// Whether the two versions asked different questions about one outside
/// value or values read from it (see [`related_values`]), where both
/// asked about it.
fn questions_differ(
    before: &BTreeMap<String, BTreeSet<String>>,
    after: &BTreeMap<String, BTreeSet<String>>,
) -> bool {
    let about = |side: &BTreeMap<String, BTreeSet<String>>, value: &str| -> BTreeSet<String> {
        side.iter()
            .filter(|(v, _)| related_values(v, value))
            .flat_map(|(_, keys)| keys.iter().cloned())
            .collect()
    };
    before.keys().chain(after.keys()).any(|value| {
        let (b, a) = (about(before, value), about(after, value));
        !b.is_empty() && !a.is_empty() && b != a
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_share_is_counted_in_work() {
        set_share(Some(10));
        assert!(!share_used_up());
        assert!(share_for_rounds(2, 5));
        assert!(!share_for_rounds(2, 6));
        extend_share(5);
        assert!(share_for_rounds(1, 10), "what is left stays");
        set_share(Some(0));
        assert!(share_used_up());
        extend_share(5);
        assert!(!share_used_up());
        set_share(None);
        extend_share(5);
        assert!(share_for_rounds(1, 1_000_000), "no limit");
    }

    #[test]
    fn inputs_iterated_or_unpacked_are_containers() {
        let kind = |body: &str| {
            let src = format!("def f(p, g):\n{body}\n");
            let parsed = ruff_python_parser::parse_module(&src).unwrap();
            let Stmt::FunctionDef(def) = &parsed.syntax().body[0] else {
                unreachable!()
            };
            infer_from_usage(def, "p")
        };
        assert_eq!(
            kind("    return [x + 1 for x in p]").as_deref(),
            Some("list:number")
        );
        for body in [
            "    return {k: 1 for k in p if k}",
            "    return ', '.join(p)",
            "    return list(zip(p, g))",
            "    return sum(map(abs, p))",
            "    a, b = p\n    return a + b",
            "    return g(*p)",
        ] {
            assert_eq!(kind(body).as_deref(), Some("list:str"), "{body}");
        }
        assert_eq!(
            kind("    return g(**p)").as_deref(),
            Some(r#"dict:["str","str"]"#)
        );
        assert_eq!(kind("    return g(p)"), None);
        // Unpacked where a `TypeError` is caught: a number is expected too
        // (Sniffles' `unpack_phase`), so the kind is left open.
        for body in [
            "    try:\n        a, b = p\n    except TypeError:\n        a, b = p, '.'\n    return a, b",
            "    try:\n        a, b = p\n    except (ValueError, TypeError):\n        return None\n    return a",
        ] {
            assert_eq!(kind(body), None, "{body}");
        }
        assert_eq!(
            kind("    try:\n        a, b = p\n    except ValueError:\n        return None\n    return a")
                .as_deref(),
            Some("list:str")
        );
        // Arithmetic with numbers, comparisons with numbers; `range` and the
        // bounds of a slice take whole ones only.
        for (body, ty) in [
            ("    return g(minlength=p ** 2)", "number"),
            ("    if p > 0:\n        return p - 1", "number"),
            ("    return [g(i) for i in range(p)]", "int"),
            ("    return g[p:]", "int"),
            ("    return g[0:p - 1] if p > 1 else g[:p]", "int"),
        ] {
            assert_eq!(kind(body).as_deref(), Some(ty), "{body}");
        }
        // What the parts of a text are used for.
        assert_eq!(kind("    return p[:20].ljust(20)").as_deref(), Some("str"));
        // Items unpacked: a list of sequences.
        assert_eq!(
            kind("    for c in p:\n        x, y = c\n        g(x, y)").as_deref(),
            Some("list:list:str")
        );
        assert_eq!(
            kind("    for i, c in zip(g, p):\n        x, y = c\n        g(x + 2)").as_deref(),
            Some("list:list:number")
        );
        let lits = Literals::default();
        let numbers = candidates(Some("number"), &lits, 8, &[]).unwrap();
        assert!(
            numbers
                .iter()
                .all(|v| matches!(v, Value::Int(_) | Value::Float(_)))
        );
    }

    #[test]
    fn errors_of_python_itself_tell_that_text_was_needed() {
        for (reason, ty) in [
            ("TypeError: str expected, not int", Some("int")),
            (
                "TypeError: the JSON object must be str, bytes or bytearray, not float",
                Some("float"),
            ),
            (
                "TypeError: replace() argument 1 must be str, not int",
                Some("int"),
            ),
            (
                "TypeError: eval() arg 1 must be a string, bytes or code object",
                Some(""),
            ),
            ("TypeError: name must be str, not int", None),
            ("ValueError: str expected, not int", None),
            ("TypeError", None),
        ] {
            assert_eq!(needs_text(reason), ty, "{reason}");
            assert_eq!(wrong_kind_reason(reason), ty.is_some(), "{reason}");
        }
    }

    #[test]
    fn the_rejected_keyword_of_an_input_is_read_from_the_reason() {
        let mut side = crate::model::SideRun {
            none_place: None,
            changed_ran: Default::default(),
            raised_at: None,
            on_way: Default::default(),
            may_raise: Default::default(),
            interrupted: Default::default(),
            not_set: Default::default(),
            followed: false,
            status: RunStatus::Unknown,
            result: None,
            reason: None,
            bindings: Vec::new(),
            cells: Vec::new(),
            stub_calls: Vec::new(),
            diagnostics: Vec::new(),
            unknown_calls: Vec::new(),
            steps: 0,
            questions: Vec::new(),
            made_answers: Vec::new(),
            lookups: Vec::new(),
            facts: Vec::new(),
            known_conditions: Vec::new(),
            built_conditions: 0,
            assumes_nothing: false,
            own_raise: false,
            impossible: false,
        };
        side.reason = Some(
            "input 'self' cannot be built in this version (TypeError: __init__() got an unexpected keyword argument 'font_config')"
                .into(),
        );
        assert_eq!(
            unexpected_keyword(&side),
            Some(("self".to_owned(), "font_config".to_owned()))
        );
        side.reason = Some(
            "input 'self' cannot be built in this version (TypeError: __init__() missing 1 required positional argument: 'size')"
                .into(),
        );
        assert_eq!(unexpected_keyword(&side), None);
        side.status = RunStatus::Error;
        assert_eq!(unexpected_keyword(&side), None);
    }

    #[test]
    fn a_generator_that_raises_a_wrong_kind_error_counts_as_one() {
        use crate::languages::python::value::GenEnd;
        let side = |end: GenEnd| crate::model::SideRun {
            none_place: None,
            changed_ran: Default::default(),
            raised_at: None,
            on_way: Default::default(),
            may_raise: Default::default(),
            interrupted: Default::default(),
            not_set: Default::default(),
            followed: false,
            status: RunStatus::Value,
            result: Some(crate::model::TypedValue::of(&Value::generator(
                "tracks",
                Vec::new(),
                end,
            ))),
            reason: None,
            bindings: Vec::new(),
            cells: Vec::new(),
            stub_calls: Vec::new(),
            diagnostics: Vec::new(),
            unknown_calls: Vec::new(),
            steps: 0,
            questions: Vec::new(),
            made_answers: Vec::new(),
            lookups: Vec::new(),
            facts: Vec::new(),
            known_conditions: Vec::new(),
            built_conditions: 0,
            assumes_nothing: false,
            own_raise: false,
            impossible: false,
        };
        let raising = side(GenEnd::Raise(
            "TypeError".into(),
            "'float' object is not iterable".into(),
        ));
        assert!(wrong_kind_error(&raising));
        assert_eq!(
            side_exception(&raising).and_then(wrong_kind_type),
            Some("float")
        );
        assert!(!wrong_kind_error(&side(GenEnd::Done)));
        assert!(!wrong_kind_error(&side(GenEnd::Raise(
            "ValueError".into(),
            "bad".into()
        ))));
    }

    #[test]
    fn combinations_are_complete_when_small_and_cover_every_value_when_large() {
        assert_eq!(combinations(&[2, 3], 10).len(), 6);
        let c = combinations(&[10, 10, 10], 40);
        assert_eq!(c.len(), 40);
        for d in 0..3 {
            for v in 0..10 {
                assert!(
                    c.iter().any(|idx| idx[d] == v),
                    "value {v} of dimension {d} not covered"
                );
            }
        }
        assert_eq!(combinations(&[10, 10, 10], 40), c, "deterministic");
    }

    #[test]
    fn combinations_cover_every_pair_in_the_click_help_grid() {
        // Command.get_short_help_str has 13 axes and a grid of 12,582,912 inputs.
        let sizes = [4, 4, 4, 4, 4, 4, 4, 2, 2, 2, 4, 6, 4];
        let rows = combinations(&sizes, DEFAULT_MAX_CASES);
        assert_eq!(rows.len(), DEFAULT_MAX_CASES);
        assert_eq!(rows, combinations(&sizes, DEFAULT_MAX_CASES));
        for left in 0..sizes.len() {
            for right in left + 1..sizes.len() {
                for a in 0..sizes[left] {
                    for b in 0..sizes[right] {
                        assert!(
                            rows.iter().any(|row| row[left] == a && row[right] == b),
                            "no case covers axis {left}={a} with axis {right}={b}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn changed_cases_of_an_earlier_round_are_kept() {
        let value = |repr: &str| CaseResult {
            status: RunStatus::Value,
            result: Some(TypedValue {
                ty: "int",
                repr: repr.into(),
                text: None,
                symbol: None,
                json: None,
            }),
            reason: None,
        };
        let case = |n: &str, changed: bool| ExploreCase {
            inputs: BTreeMap::from([(
                "n".into(),
                TypedValue {
                    ty: "int",
                    repr: n.into(),
                    text: None,
                    symbol: None,
                    json: None,
                },
            )]),
            then_call: Vec::new(),
            scenario: None,
            fields: BTreeMap::new(),
            stubs: BTreeMap::new(),
            before: value("1"),
            after: value(if changed { "2" } else { "1" }),
            output_changed: changed,
            branch_changed: false,
            error_changed: false,
            same_error: false,
            unknown: false,
            unknown_reason: None,
            external: false,
            outside_changed: false,
            other_deeds: None,
            hidden: Vec::new(),
            changed_ran: Default::default(),
            raised_at: None,
            may_raise: Default::default(),
            not_set: Default::default(),
            followed: false,
            asked_by_one: Vec::new(),
            difference: None,
            confidence: None,
            confidence_reason: None,
        };
        let exploration = |cases: Vec<ExploreCase>| {
            let mut e = Exploration::skipped("m.f", String::new());
            e.skipped = None;
            e.counts.output_changed = cases.iter().filter(|c| c.output_changed).count() as u32;
            e.counts.same = cases.iter().filter(|c| !c.output_changed).count() as u32;
            e.cases = cases;
            e
        };
        // "3" shows the same difference in the kept round; "4" does not.
        let earlier = vec![
            case("1", true),
            case("2", false),
            case("3", true),
            case("4", true),
        ];
        let mut best = exploration(vec![case("3", true), case("4", false)]);
        carry_changed(&mut best, earlier);
        let inputs: Vec<&str> = best
            .cases
            .iter()
            .map(|c| c.inputs["n"].repr.as_str())
            .collect();
        assert_eq!(inputs, ["3", "4", "1", "4"]);
        assert_eq!(best.counts.output_changed, 3);
        assert_eq!(best.counts.same, 1);
    }

    #[test]
    fn every_type_tag_gets_candidates_of_that_type() {
        let lits = Literals {
            ints: BTreeSet::from([3]),
            floats: vec![2.5],
            strs: vec!["on".into(), "off".into()],
            compared: 2,
            special: Vec::new(),
            built: Default::default(),
            unfinished: false,
            sided: Vec::new(),
            ..Literals::default()
        };
        let check = |tag: &str, ty: &str| {
            let values = candidates(Some(tag), &lits, 6, &[]).unwrap_or_else(|| panic!("{tag}"));
            assert!(!values.is_empty(), "{tag}");
            assert!(
                values.iter().any(|v| v.type_name() == ty),
                "{tag}: {values:?} has no {ty}"
            );
        };
        check("int", "int");
        check("float", "float");
        check("bool", "bool");
        check("str", "str");
        check("Decimal", "Decimal");
        check("date", "date");
        check("datetime", "datetime");
        check("timedelta", "timedelta");
        check("list:int", "list");
        check("tuples:str", "tuple");
        check(r#"tuple:["int","str"]"#, "tuple");
        check(r#"dict:["str","int"]"#, "dict");
        check(r#"union:["int","str"]"#, "str");
        check(r#"union:["int","str"]"#, "int");
        check(r#"literal:["a","b"]"#, "str");
        check("optional:int", "NoneType");
        check("Any", "int");
        // Unannotated: numbers and only the strings the code compares against.
        let untyped = candidates(None, &lits, 10, &[]).unwrap();
        assert!(untyped.iter().any(|v| v.same(&Value::str("on"))));
        assert!(candidates(Some("SomeClass"), &lits, 4, &[]).is_none());
    }

    #[test]
    fn test_and_example_functions_are_recognized() {
        assert!(is_test_or_example("tests.test_api.test_get"));
        assert!(is_test_or_example("pkg.conftest.fixture"));
        assert!(is_test_or_example("examples.demo.main"));
        assert!(is_test_or_example("pkg.module_test.helper"));
        assert!(!is_test_or_example("pkg.testimony.parse"));
        assert!(!is_test_or_example("requests.api.get"));
    }

    #[test]
    fn functions_of_product_modules_named_like_tests_are_no_tests() {
        let modules = |names: &[(&str, &'static str)]| -> BTreeMap<String, &str> {
            names.iter().map(|(n, t)| ((*n).to_owned(), *t)).collect()
        };
        let (base, head) = (
            modules(&[("app.mail", "import smtplib"), ("tests.test_mail", "")]),
            modules(&[("app", ""), ("app.jobs", ""), ("all", "import pytest")]),
        );
        let check = |symbol: &str| in_tests([&base, &head], symbol);
        assert!(!check("app.mail.test_connection"));
        assert!(!check("app.jobs.Trainer.test"));
        assert!(check("tests.test_mail.helper"));
        // The module holds its tests, too.
        assert!(check("all.test_total"));
        assert!(!check("all.total"));
        // Of no known module: by its name alone.
        assert!(check("other.test_mail.helper"));
    }

    #[test]
    fn boundary_literals_produce_neighbors() {
        let lits = Literals {
            ints: BTreeSet::from([10]),
            floats: vec![500.0],
            strs: vec!["admin".into()],
            compared: 1,
            special: Vec::new(),
            built: Default::default(),
            unfinished: false,
            sided: Vec::new(),
            ..Literals::default()
        };
        let ints = candidates(Some("int"), &lits, 10, &[]).unwrap();
        for v in [9, 10, 11, 500, 501] {
            assert!(
                ints.iter().any(|x| x.same(&Value::Int(v))),
                "{v} missing from {ints:?}"
            );
        }
        let strs = candidates(Some("str"), &lits, 10, &[]).unwrap();
        assert_eq!(
            strs,
            vec![
                Value::str("admin"),
                Value::str(""),
                Value::str("Ab c"),
                Value::str(" x1 "),
                Value::str("42")
            ]
        );
        let opt = candidates(Some("optional:bool"), &lits, 10, &[]).unwrap();
        assert_eq!(
            opt,
            vec![Value::Bool(false), Value::None, Value::Bool(true)]
        );
        let lit = candidates(Some(r#"literal:["a",2]"#), &lits, 10, &[]).unwrap();
        assert_eq!(lit, vec![Value::str("a"), Value::Int(2)]);
        let lists = candidates(Some("list:int"), &lits, 10, &[]).unwrap();
        assert_eq!(
            lists.iter().map(|v| v.to_string()).collect::<Vec<_>>(),
            ["[]", "[10]", "[10, 9]", "[9, 10, 11]"]
        );
        let dicts = candidates(Some(r#"dict:["str","bool"]"#), &lits, 10, &[]).unwrap();
        assert_eq!(
            dicts.iter().map(|v| v.to_string()).collect::<Vec<_>>(),
            ["{}", "{'admin': False}", "{'admin': True, '': False}"]
        );
        assert!(candidates(Some("list"), &lits, 10, &[]).is_none());
    }

    #[test]
    fn a_round_that_names_differences_leaves_less_open() {
        let result = || CaseResult {
            status: RunStatus::Value,
            result: None,
            reason: None,
        };
        let case = |unknown: bool, outside_changed: bool| ExploreCase {
            inputs: BTreeMap::new(),
            then_call: Vec::new(),
            scenario: None,
            fields: BTreeMap::new(),
            stubs: BTreeMap::new(),
            before: result(),
            after: result(),
            output_changed: false,
            branch_changed: false,
            error_changed: false,
            same_error: false,
            unknown,
            unknown_reason: None,
            external: false,
            outside_changed,
            other_deeds: None,
            hidden: Vec::new(),
            changed_ran: Default::default(),
            raised_at: None,
            may_raise: Default::default(),
            not_set: Default::default(),
            followed: false,
            asked_by_one: Vec::new(),
            difference: None,
            confidence: None,
            confidence_reason: None,
        };
        let round = |cases: Vec<ExploreCase>| {
            let mut e = Exploration::skipped("m.f", String::new());
            e.cases = cases;
            e
        };
        let silent = round(vec![case(true, false), case(true, false)]);
        let named = round(vec![case(true, true), case(true, true)]);
        let known = round(vec![case(false, false), case(false, false)]);
        assert_eq!(left_open(&silent), (4, 2));
        assert_eq!(left_open(&named), (2, 2));
        assert_eq!(left_open(&known), (0, 2));
        assert!(nothing_settled(&silent) && !nothing_settled(&named));
    }

    #[test]
    fn parameters_whose_items_become_attributes_are_objects() {
        let object = |body: &str| {
            let src = format!("def f(self, p):\n{body}\n");
            let parsed = ruff_python_parser::parse_module(&src).unwrap();
            let Stmt::FunctionDef(def) = &parsed.syntax().body[0] else {
                unreachable!()
            };
            object_use(def, "p").is_object()
        };
        for body in [
            "    self.__dict__ = p",
            "    self.__dict__.update(p)",
            "    vars(self).update(p)",
            "    for k, v in p.items():\n        setattr(self, k, v)",
        ] {
            assert!(object(body), "{body}");
        }
        for body in [
            "    self.values = p",
            "    self.values.update(p)",
            "    for k, v in p.items():\n        self.add(k, v)",
            "    for k, v in p.items():\n        setattr(self, v, k)",
        ] {
            assert!(!object(body), "{body}");
        }
    }
}
