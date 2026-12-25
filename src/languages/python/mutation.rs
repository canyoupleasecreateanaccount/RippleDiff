//! Which parameters a function may change in place.
//!
//! A conservative, flow-insensitive analysis of the function's syntax: a
//! parameter may be changed when the function assigns to an attribute or
//! item reachable from it (directly or through an alias), calls a method on
//! it that is not known to be read-only, augments it in place, references it
//! from a nested function, or passes it to a call that may change it. Calls
//! into functions of the analyzed code, constructors and methods of `self`
//! are analyzed recursively; any other call is assumed to change what it
//! receives. The evaluator uses this to keep a caller's objects known when a
//! callee stops early without being able to change them.

use crate::fast::{HashMap, HashSet};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{self as ast, Expr, ExprContext, Stmt, StmtFunctionDef};
use ruff_text_size::{Ranged, TextRange};

use super::enums::dotted;
use super::eval::SimEnv;

/// Parameters a function may change; `None` when any may be changed. The
/// set holds [`EXTERNAL`] when the function may change a module constant.
pub type Mutated = Option<BTreeSet<String>>;

/// What a function may change, split by how: parameters changed in any
/// way (and module state), and parameters only given new attribute values
/// with a plain `param.attr = value`.
#[derive(Clone, Debug, Default)]
pub struct MutationDetail {
    pub whole: BTreeSet<String>,
    pub attrs: BTreeMap<String, BTreeSet<String>>,
    /// Parameters whose attributes keep their values but the objects held
    /// in them may change (`self.items.append(x)`, `self.d[k] = v`,
    /// `helper(self.cache)`).
    pub held: BTreeMap<String, BTreeSet<String>>,
    /// Those of all these that code of the analyzed repository may change
    /// itself. The others are only given to outside code, or have methods
    /// called that are outside when the object is: a value from outside is
    /// taken not to change by that.
    pub written: BTreeSet<String>,
    /// The attributes among `held` something is stored into by a statement
    /// (`self.items[k] = v`), which changes an object from outside too.
    pub stored: BTreeMap<String, BTreeSet<String>>,
}

impl MutationDetail {
    fn all(&self) -> BTreeSet<String> {
        let mut out = self.whole.clone();
        out.extend(self.attrs.keys().cloned());
        out.extend(self.held.keys().cloned());
        out
    }
}

/// How a callee changes one of its parameters when it does not change it
/// in any way: the attributes it sets, and the attributes whose objects
/// it changes.
struct ParamChange {
    attrs: BTreeSet<String>,
    held: BTreeSet<String>,
    /// See [`MutationDetail::written`].
    written: bool,
    /// See [`MutationDetail::stored`].
    stored: BTreeSet<String>,
}

/// Marks a change to state outside the function's parameters that the
/// evaluator reads as known (module constants).
pub const EXTERNAL: &str = "\u{0}module";

/// Marks an assignment to an attribute of a class of the analyzed code
/// (`Pool.instance = p`), followed by `Class.name`.
pub const CLASS_ATTR: &str = "\u{0}class:";

/// Marks an assignment to a module-level name (`global x; x = 1`), followed
/// by `module.name`.
pub const GLOBAL_NAME: &str = "\u{0}global:";

/// Builtins that never change their arguments.
const PURE_BUILTINS: &[&str] = &[
    "len",
    "str",
    "repr",
    "int",
    "float",
    "bool",
    "isinstance",
    "issubclass",
    "type",
    "id",
    "hash",
    "sorted",
    "min",
    "max",
    "sum",
    "any",
    "all",
    "abs",
    "round",
    "list",
    "tuple",
    "dict",
    "set",
    "frozenset",
    "enumerate",
    "zip",
    "reversed",
    "print",
    "format",
    "getattr",
    "hasattr",
    "callable",
    "range",
    "divmod",
    "ord",
    "chr",
    "hex",
    "oct",
    "bin",
    "iter",
    "next",
    "ascii",
    "bytes",
    "pow",
    "slice",
    "vars",
    "dir",
];

/// Methods that only read their receiver (on str, list, dict, tuple and the
/// usual read accessors of other objects).
const PURE_METHODS: &[&str] = &[
    "get",
    "keys",
    "values",
    "items",
    "copy",
    "count",
    "index",
    "find",
    "rfind",
    "rindex",
    "startswith",
    "endswith",
    "lower",
    "upper",
    "casefold",
    "title",
    "capitalize",
    "swapcase",
    "strip",
    "lstrip",
    "rstrip",
    "split",
    "rsplit",
    "splitlines",
    "join",
    "replace",
    "format",
    "format_map",
    "isdigit",
    "isalpha",
    "isalnum",
    "isspace",
    "islower",
    "isupper",
    "istitle",
    "isdecimal",
    "isnumeric",
    "isidentifier",
    "isprintable",
    "isascii",
    "partition",
    "rpartition",
    "encode",
    "decode",
    "center",
    "ljust",
    "rjust",
    "zfill",
    "expandtabs",
    "removeprefix",
    "removesuffix",
    "translate",
    "issubset",
    "issuperset",
    "isdisjoint",
    "union",
    "intersection",
    "difference",
    "symmetric_difference",
    "isoformat",
    "strftime",
    "date",
    "time",
    "weekday",
    "isoweekday",
    "toordinal",
    "total_seconds",
    "quantize",
    "normalize",
    "is_zero",
    "bit_length",
    "bit_count",
    "is_integer",
    "hex",
    "to_bytes",
];

/// Logger methods that write a message and change nothing the simulation reads.
pub(super) const LOG_MESSAGES: &[&str] = &[
    "debug",
    "info",
    "warning",
    "warn",
    "error",
    "exception",
    "critical",
    "fatal",
    "log",
];

/// Names conventionally bound to a logger.
pub(super) fn is_logger_name(name: &str) -> bool {
    matches!(
        name.trim_start_matches('_').to_ascii_lowercase().as_str(),
        "log" | "logger"
    )
}

/// Standard-library functions (full names) that never change their
/// arguments.
fn readonly_stdlib(full: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "math.",
        "cmath.",
        "os.path.",
        "posixpath.",
        "ntpath.",
        "textwrap.",
        "unicodedata.",
        "keyword.",
        "string.",
        "re.",
    ];
    const NAMES: &[&str] = &[
        "os.getenv",
        "os.fspath",
        "os.getcwd",
        "os.environ.get",
        "time.time",
        "time.monotonic",
        "time.perf_counter",
        "inspect.isclass",
        "inspect.isfunction",
        "inspect.ismethod",
        "inspect.iscoroutinefunction",
        "inspect.isgeneratorfunction",
        "inspect.signature",
        "inspect.getmro",
        "operator.itemgetter",
        "operator.attrgetter",
        "functools.partial",
        "typing.cast",
        "warnings.warn",
    ];
    // copy, json, itertools, ... computed by the evaluator. functools.reduce
    // calls its function argument: not read-only.
    (super::eval::PURE_STDLIB_CALLS.contains(&full)
        && full != "functools.reduce"
        && !full.starts_with("itertools.")
        && full != "dataclasses.replace")
        || super::eval::NOOP_CALLS.contains(&full)
        || NAMES.contains(&full)
        || PREFIXES
            .iter()
            .any(|p| full.starts_with(p) && !full.ends_with(".sub") && !full.ends_with(".subn"))
}

/// Decorators that keep the function as written (the analysis reads its body).
const KEEP_DECORATORS: &[&str] = &[
    "property",
    "staticmethod",
    "classmethod",
    "setter",
    "getter",
    "wraps",
    "lru_cache",
    "cache",
    "cached_property",
    "abstractmethod",
    "override",
    "final",
];

type AfterKey = (String, Option<TextRange>);

/// What the runs on one snapshot found (see `MutationCache`): results no
/// cut of a recursion or of a deep chain went into, which depend on the
/// code alone. Each run of the evaluator starts a cache of its own; this
/// spares the next ones the same analysis.
///
/// The questions a run asks itself (`MutationCache::mutated`,
/// `mutated_after_detail`) are answered from nothing a run cached, so
/// their answers depend on the code alone too, cut or not, and are kept
/// here as well (`top_done`, `top_after`): code with recursion had them
/// analyzed again for every case Explore ran.
#[derive(Default)]
pub struct SharedMutations {
    done: Mutex<HashMap<String, Option<MutationDetail>>>,
    after: Mutex<HashMap<AfterKey, Option<MutationDetail>>>,
    top_done: Mutex<HashMap<String, Option<MutationDetail>>>,
    top_after: Mutex<HashMap<AfterKey, Option<MutationDetail>>>,
}

impl SharedMutations {
    fn done(&self, symbol: &str) -> Option<Option<MutationDetail>> {
        self.done
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(symbol)
            .cloned()
    }

    fn after(&self, key: &AfterKey) -> Option<Option<MutationDetail>> {
        self.after
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(key)
            .cloned()
    }
}

#[derive(Default)]
pub struct MutationCache {
    done: HashMap<String, Option<MutationDetail>>,
    after: HashMap<AfterKey, Option<MutationDetail>>,
    /// Results a cut (a recursion, a deep chain) went into: they depend on
    /// where the analysis started, and stay with this analysis.
    cut_done: HashSet<String>,
    /// Cuts so far, and uses of results with one: a result is shared when
    /// this does not grow while it is found.
    cuts: u64,
}

impl MutationCache {
    /// The parameters `symbol` may change.
    pub fn mutated(&mut self, env: &dyn SimEnv, symbol: &str) -> Mutated {
        // A run's own cache holds the answers to its questions only (the
        // analyses behind them start from nothing).
        if let Some(m) = self.done.get(symbol) {
            return m.clone().map(|d| d.all());
        }
        if let Some(s) = env.mutations() {
            let found = [&s.done, &s.top_done].into_iter().find_map(|m| {
                m.lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .get(symbol)
                    .cloned()
            });
            if let Some(m) = found {
                self.done.insert(symbol.to_owned(), m.clone());
                return m.map(|d| d.all());
            }
        }
        // From nothing this run cached (see `SharedMutations`).
        let mut fresh = MutationCache::default();
        let result = fresh.analyze_detail(env, symbol, &mut Vec::new());
        if fresh.cuts > 0
            && let Some(s) = env.mutations()
        {
            s.top_done
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(symbol.to_owned(), result.clone());
        }
        self.done.insert(symbol.to_owned(), result.clone());
        result.map(|d| d.all())
    }

    /// Whether `symbol` may change any parameter or module state; `None`
    /// when that is not known.
    pub fn mutated_any(&mut self, env: &dyn SimEnv, symbol: &str) -> Option<bool> {
        self.mutated(env, symbol).map(|m| !m.is_empty())
    }

    /// The parameters `symbol` may change from `stop` on, a statement of
    /// its body where a run stopped (what ran before is already known).
    pub fn mutated_after(&mut self, env: &dyn SimEnv, symbol: &str, stop: TextRange) -> Mutated {
        self.mutated_after_detail(env, symbol, Some(stop))
            .map(|d| d.all())
    }

    /// `mutated_after` (or `mutated` without a stop), split into whole
    /// changes and attribute stores.
    pub fn mutated_after_detail(
        &mut self,
        env: &dyn SimEnv,
        symbol: &str,
        stop: Option<TextRange>,
    ) -> Option<MutationDetail> {
        let key = (symbol.to_owned(), stop);
        if let Some(m) = self.after.get(&key) {
            return m.clone();
        }
        if let Some(m) = env.mutations().and_then(|s| {
            s.after(&key).or_else(|| {
                s.top_after
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .get(&key)
                    .cloned()
            })
        }) {
            self.after.insert(key, m.clone());
            return m;
        }
        let (def, _, _) = env.function(symbol)?;
        let module = env.module_of(symbol).unwrap_or_default().to_owned();
        let mut stack = vec![symbol.to_owned()];
        // From nothing this run cached (see `SharedMutations`).
        let mut fresh = MutationCache::default();
        let result = Analysis::run(&mut fresh, env, symbol, &module, def, &mut stack, stop);
        if let Some(s) = env.mutations() {
            let shared = if fresh.cuts == 0 {
                &s.after
            } else {
                &s.top_after
            };
            shared
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(key.clone(), result.clone());
        }
        self.after.insert(key, result.clone());
        result
    }

    fn analyze(&mut self, env: &dyn SimEnv, symbol: &str, stack: &mut Vec<String>) -> Mutated {
        self.analyze_detail(env, symbol, stack).map(|d| d.all())
    }

    fn analyze_detail(
        &mut self,
        env: &dyn SimEnv,
        symbol: &str,
        stack: &mut Vec<String>,
    ) -> Option<MutationDetail> {
        if let Some(m) = self.done.get(symbol) {
            if self.cut_done.contains(symbol) {
                self.cuts += 1;
            }
            return m.clone();
        }
        // Recursion or a deep chain: anything may change.
        if stack.iter().any(|s| s == symbol) || stack.len() > 24 {
            self.cuts += 1;
            return None;
        }
        if let Some(m) = env.mutations().and_then(|s| s.done(symbol)) {
            self.done.insert(symbol.to_owned(), m.clone());
            return m;
        }
        let (def, _, _) = env.function(symbol)?;
        let module = env.module_of(symbol).unwrap_or_default().to_owned();
        stack.push(symbol.to_owned());
        let cuts = self.cuts;
        let result = Analysis::run(self, env, symbol, &module, def, stack, None);
        stack.pop();
        if self.cuts == cuts {
            if let Some(s) = env.mutations() {
                s.done
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .insert(symbol.to_owned(), result.clone());
            }
        } else {
            self.cut_done.insert(symbol.to_owned());
        }
        self.done.insert(symbol.to_owned(), result.clone());
        result
    }
}

/// Positional and keyword parameter names of a def, and its * and ** names.
fn signature(def: &StmtFunctionDef) -> (Vec<String>, Vec<String>, Option<String>, Option<String>) {
    let p = &def.parameters;
    let positional = p
        .posonlyargs
        .iter()
        .chain(p.args.iter())
        .map(|a| a.parameter.name.id.to_string())
        .collect();
    let kwonly = p
        .kwonlyargs
        .iter()
        .map(|a| a.parameter.name.id.to_string())
        .collect();
    (
        positional,
        kwonly,
        p.vararg.as_ref().map(|a| a.name.id.to_string()),
        p.kwarg.as_ref().map(|a| a.name.id.to_string()),
    )
}

struct Analysis<'a, 'c> {
    cache: &'c mut MutationCache,
    env: &'a dyn SimEnv,
    module: String,
    /// The class of `self` when the function is a method.
    owner: Option<String>,
    first: Option<String>,
    /// Local name -> parameters whose objects it may refer to.
    aliases: BTreeMap<String, BTreeSet<String>>,
    /// Names bound in the function (parameters included).
    locals: BTreeSet<String>,
    mutated: BTreeSet<String>,
    /// Parameter -> attributes given new values with `param.attr = value`.
    attr_changes: BTreeMap<String, BTreeSet<String>>,
    held_changes: BTreeMap<String, BTreeSet<String>>,
    /// See [`MutationDetail::stored`].
    stored: BTreeMap<String, BTreeSet<String>>,
    /// See [`MutationDetail::written`].
    written: BTreeSet<String>,
    /// Reading what outside code does with the parameters.
    given: bool,
    /// Names declared `global`.
    globals: BTreeSet<String>,
    /// Parameters never rebound in the body.
    stable: BTreeSet<String>,
    all: bool,
    stack: &'c mut Vec<String>,
    /// Where the run stopped: only what can run from there on counts.
    stop: Option<TextRange>,
    /// Whether the statement being read can run after the stop.
    active: bool,
    /// Inside a loop, `try` or `with` around the stop: all of it can.
    forced: bool,
}

impl<'a, 'c> Analysis<'a, 'c> {
    fn run(
        cache: &'c mut MutationCache,
        env: &'a dyn SimEnv,
        symbol: &str,
        module: &str,
        def: &StmtFunctionDef,
        stack: &'c mut Vec<String>,
        stop: Option<TextRange>,
    ) -> Option<MutationDetail> {
        for d in &def.decorator_list {
            let keep = dotted(&d.expression)
                .is_some_and(|p| p.last().is_some_and(|last| KEEP_DECORATORS.contains(last)))
                || matches!(&d.expression, Expr::Call(c) if dotted(&c.func).is_some_and(|p| p.last().is_some_and(|l| KEEP_DECORATORS.contains(l))));
            if !keep {
                return None;
            }
        }
        let (positional, kwonly, vararg, kwarg) = signature(def);
        let owner = symbol
            .rsplit_once('.')
            .map(|(o, _)| o.to_owned())
            .filter(|o| env.enums().record_def(o).is_some() && env.is_method(symbol));
        let mut aliases = BTreeMap::new();
        for name in positional
            .iter()
            .chain(kwonly.iter())
            .chain(vararg.iter())
            .chain(kwarg.iter())
        {
            aliases.insert(name.clone(), BTreeSet::from([name.clone()]));
        }
        let params: BTreeSet<String> = aliases.keys().cloned().collect();
        let mut locals = BTreeSet::new();
        {
            struct Stores<'x>(&'x mut BTreeSet<String>);
            impl Visitor<'_> for Stores<'_> {
                fn visit_expr(&mut self, e: &Expr) {
                    if let Expr::Name(n) = e
                        && n.ctx == ExprContext::Store
                    {
                        self.0.insert(n.id.to_string());
                    }
                    walk_expr(self, e);
                }
                fn visit_stmt(&mut self, s: &Stmt) {
                    match s {
                        Stmt::FunctionDef(f) => {
                            self.0.insert(f.name.id.to_string());
                        }
                        Stmt::ClassDef(c) => {
                            self.0.insert(c.name.id.to_string());
                        }
                        Stmt::Import(i) => {
                            for a in &i.names {
                                let n = a.asname.as_ref().unwrap_or(&a.name).id.to_string();
                                self.0
                                    .insert(n.split('.').next().unwrap_or_default().to_owned());
                            }
                        }
                        Stmt::ImportFrom(i) => {
                            for a in &i.names {
                                self.0
                                    .insert(a.asname.as_ref().unwrap_or(&a.name).id.to_string());
                            }
                        }
                        _ => walk_stmt(self, s),
                    }
                }
            }
            Stores(&mut locals).visit_body(&def.body);
        }
        let stable = params.difference(&locals).cloned().collect();
        locals.extend(params);
        let mut a = Analysis {
            cache,
            env,
            module: module.to_owned(),
            owner,
            first: positional.first().cloned(),
            locals,
            aliases,
            mutated: BTreeSet::new(),
            attr_changes: BTreeMap::new(),
            held_changes: BTreeMap::new(),
            stored: BTreeMap::new(),
            written: BTreeSet::new(),
            given: false,
            globals: BTreeSet::new(),
            stable,
            all: false,
            stack,
            stop,
            active: true,
            forced: false,
        };
        // Twice, so aliases made later in a loop reach earlier uses.
        for _ in 0..2 {
            a.visit_body(&def.body);
            if a.all {
                return None;
            }
        }
        let attrs = a
            .attr_changes
            .into_iter()
            .filter(|(p, _)| !a.mutated.contains(p))
            .collect();
        let held = a
            .held_changes
            .into_iter()
            .filter(|(p, _)| !a.mutated.contains(p))
            .collect();
        Some(MutationDetail {
            whole: a.mutated,
            attrs,
            held,
            written: a.written,
            stored: a.stored,
        })
    }

    /// Parameters an expression's value may refer to.
    fn refs(&self, e: &Expr) -> BTreeSet<String> {
        struct Names<'x>(&'x BTreeMap<String, BTreeSet<String>>, BTreeSet<String>);
        impl Visitor<'_> for Names<'_> {
            fn visit_expr(&mut self, e: &Expr) {
                if let Expr::Name(n) = e
                    && let Some(ps) = self.0.get(n.id.as_str())
                {
                    self.1.extend(ps.iter().cloned());
                }
                walk_expr(self, e);
            }
        }
        let mut v = Names(&self.aliases, BTreeSet::new());
        v.visit_expr(e);
        v.1
    }

    /// The parameters behind the root name of `a.b[c].d`.
    fn root_refs(&self, e: &Expr) -> BTreeSet<String> {
        let mut cur = e;
        loop {
            match cur {
                Expr::Attribute(a) => cur = &a.value,
                Expr::Subscript(s) => cur = &s.value,
                Expr::Starred(s) => cur = &s.value,
                Expr::Name(n) => {
                    return self.aliases.get(n.id.as_str()).cloned().unwrap_or_default();
                }
                _ => return self.refs(cur),
            }
        }
    }

    /// Whether the root name of `a.b[c]` is a module constant (state the
    /// evaluator reads as known).
    fn root_is_constant(&self, e: &Expr) -> bool {
        let mut cur = e;
        loop {
            match cur {
                Expr::Attribute(a) => cur = &a.value,
                Expr::Subscript(s) => cur = &s.value,
                Expr::Starred(s) => cur = &s.value,
                Expr::Name(n) => {
                    let name = n.id.as_str();
                    if self.globals.contains(name) {
                        return true;
                    }
                    return !self.locals.contains(name)
                        && self
                            .env
                            .enums()
                            .resolve(&self.module, &[name])
                            .is_some_and(|full| {
                                let e = self.env.enums();
                                e.constant(&full).is_some()
                                    || e.module_objects.get(&full).is_some_and(|o| {
                                        o.class == "object" || e.record_def(&o.class).is_some()
                                    })
                                    || e.global_initials.contains_key(&full)
                                    || e.module_exprs.contains_key(&full)
                                    // `token._root_node = x`: a module global.
                                    || e.modules.contains(&full)
                            });
                }
                _ => return false,
            }
        }
    }

    /// Parameters changed by code that can run after the stop.
    fn mark(&mut self, ps: impl IntoIterator<Item = String>) {
        if self.active {
            let ps: Vec<String> = ps.into_iter().collect();
            if !self.given {
                self.written.extend(ps.iter().cloned());
            }
            self.mutated.extend(ps);
        }
    }

    /// Reads with `read` what is done with parameters, by outside code only
    /// when `given`.
    fn as_given<T>(&mut self, given: bool, read: impl FnOnce(&mut Self) -> T) -> T {
        let was = std::mem::replace(&mut self.given, given);
        let out = read(self);
        self.given = was;
        out
    }

    /// Whether a call of `func` surely runs outside code: a name imported
    /// from a module that is not part of the analyzed code.
    fn is_outside(&self, func: &Expr) -> bool {
        let Some(parts) = dotted(func) else {
            return false;
        };
        if self.aliases.contains_key(parts[0]) || self.locals.contains(parts[0]) {
            return false;
        }
        let enums = self.env.enums();
        let Some(full) = enums.resolve(&self.module, &parts) else {
            return false;
        };
        let mut place = full.as_str();
        loop {
            if enums.modules.contains(place)
                || enums.record_def(place).is_some()
                || self.env.function(place).is_some()
            {
                return false;
            }
            match place.rsplit_once('.') {
                Some((owner, _)) => place = owner,
                None => return place != self.module,
            }
        }
    }

    /// Whether `func` is a class of the analyzed code whose constructor is
    /// the generated one of a dataclass, which only keeps its arguments.
    fn only_keeps(&self, func: &Expr) -> bool {
        let enums = self.env.enums();
        self.class_named(func).is_some_and(|class| {
            enums
                .record_def(&class)
                .is_some_and(|d| d.kind != super::enums::RecordKind::Plain && d.opaque.is_none())
                && ["__init__", "__new__", "__post_init__"]
                    .iter()
                    .all(|m| enums.find_method(&class, m).is_none())
        })
    }

    fn mark_external(&mut self) {
        if self.active {
            self.mutated.insert(EXTERNAL.to_owned());
        }
    }

    /// The stable parameter and attribute at the root of `p.attr[k].x`:
    /// a change there changes the object `p.attr` holds, not `p`'s own
    /// attributes.
    fn held_root(&self, e: &Expr) -> Option<(String, String)> {
        let mut cur = e;
        loop {
            match cur {
                Expr::Attribute(a) => match a.value.as_ref() {
                    Expr::Name(n) if self.stable.contains(n.id.as_str()) => {
                        return Some((n.id.to_string(), a.attr.id.to_string()));
                    }
                    other => cur = other,
                },
                Expr::Subscript(s) => cur = &s.value,
                Expr::Starred(s) => cur = &s.value,
                _ => return None,
            }
        }
    }

    /// An argument the callee may change: the object an attribute of a
    /// parameter holds (`helper(self.cache)`), or every parameter it
    /// refers to.
    fn changes_arg(&mut self, arg: &Expr, refs: BTreeSet<String>) {
        if matches!(arg, Expr::Attribute(_) | Expr::Subscript(_))
            && let Some((p, attr)) = self.held_root(arg)
        {
            self.mark_held(&p, [attr]);
        } else {
            self.mark(refs);
        }
    }

    /// Record a change to the object a stable parameter's attribute holds.
    fn mark_held(&mut self, param: &str, attrs: impl IntoIterator<Item = String>) {
        if self.active {
            if !self.given {
                self.written.insert(param.to_owned());
            }
            self.held_changes
                .entry(param.to_owned())
                .or_default()
                .extend(attrs);
        }
    }

    /// Changes to what `e` refers to: its parameters, or module state.
    fn changes(&mut self, e: &Expr) {
        if let Some((p, attr)) = self.held_root(e) {
            self.mark_held(&p, [attr]);
            return;
        }
        let r = self.root_refs(e);
        self.mark(r);
        if self.root_is_constant(e) {
            self.mark_external();
        }
    }

    fn bind(&mut self, target: &Expr, refs: &BTreeSet<String>) {
        match target {
            Expr::Name(n) => {
                if self.globals.contains(n.id.as_str()) {
                    self.mark([format!("{GLOBAL_NAME}{}.{}", self.module, n.id)]);
                }
                if !refs.is_empty() {
                    self.aliases
                        .entry(n.id.to_string())
                        .or_default()
                        .extend(refs.iter().cloned());
                }
            }
            Expr::Tuple(t) => t.elts.iter().for_each(|e| self.bind(e, refs)),
            Expr::List(t) => t.elts.iter().for_each(|e| self.bind(e, refs)),
            Expr::Starred(s) => self.bind(&s.value, refs),
            // `param.attr = value`: only that attribute changes.
            Expr::Attribute(at) if matches!(&*at.value, Expr::Name(n) if self.stable.contains(n.id.as_str())) => {
                if self.active
                    && let Expr::Name(n) = &*at.value
                {
                    self.written.insert(n.id.to_string());
                    self.attr_changes
                        .entry(n.id.to_string())
                        .or_default()
                        .insert(at.attr.id.to_string());
                }
            }
            // `Pool.instance = p`: an attribute of a class.
            Expr::Attribute(at) if self.class_named(&at.value).is_some() => {
                if let Some(class) = self.class_named(&at.value) {
                    self.mark([format!("{CLASS_ATTR}{class}.{}", at.attr.id)]);
                }
            }
            // Storing into something reachable from a parameter changes it.
            Expr::Attribute(_) | Expr::Subscript(_) => {
                if self.active
                    && let Some((p, attr)) = self.held_root(target)
                {
                    self.stored.entry(p).or_default().insert(attr);
                }
                self.changes(target);
            }
            _ => {}
        }
    }

    /// The class of the analyzed code a name refers to.
    fn class_named(&self, e: &Expr) -> Option<String> {
        let parts = dotted(e)?;
        if self.locals.contains(parts[0]) || self.aliases.contains_key(parts[0]) {
            return None;
        }
        let full = self.env.enums().resolve(&self.module, &parts)?;
        self.env.enums().record_def(&full).is_some().then_some(full)
    }

    /// Class attributes and module-level names the callee `symbol` may
    /// assign, by name or on the class `on` it is called with as its first
    /// parameter.
    fn class_writes(&mut self, symbol: &str, on: Option<&str>) {
        let Some(d) = self.cache.analyze_detail(self.env, symbol, self.stack) else {
            return;
        };
        let mut found: Vec<String> = d
            .whole
            .iter()
            .filter(|w| w.starts_with(CLASS_ATTR) || w.starts_with(GLOBAL_NAME))
            .cloned()
            .collect();
        if let Some(class) = on
            && let Some((def, _, _)) = self.env.function(symbol)
            && let Some(first) = signature(def).0.first()
        {
            for a in d.attrs.get(first).into_iter().flatten() {
                found.push(format!("{CLASS_ATTR}{class}.{a}"));
            }
        }
        self.mark(found);
    }

    /// Whether the call `callee` changes its argument at `position` / `keyword`.
    fn callee_mutates(
        &mut self,
        symbol: &str,
        offset: usize,
        position: Option<usize>,
        keyword: Option<&str>,
    ) -> bool {
        let Some((def, _, _)) = self.env.function(symbol) else {
            return true;
        };
        let (positional, kwonly, vararg, kwarg) = signature(def);
        let param = match (position, keyword) {
            (Some(i), _) => positional.get(i + offset).cloned().or(vararg),
            (None, Some(k)) => positional
                .iter()
                .chain(kwonly.iter())
                .find(|p| p.as_str() == k)
                .cloned()
                .or(kwarg),
            _ => return true,
        };
        let Some(param) = param else { return true };
        match self.cache.analyze(self.env, symbol, self.stack) {
            Some(m) => m.contains(&param),
            None => true,
        }
    }

    /// How the callee changes what it receives at `position`/`keyword`:
    /// `None` not at all, `Some(attrs)` only those attributes of it, and
    /// `Err` in any other way (or not known), with whether the analyzed code
    /// does so itself.
    fn param_change(
        &mut self,
        symbol: &str,
        offset: usize,
        position: Option<usize>,
        keyword: Option<&str>,
    ) -> Result<Option<ParamChange>, bool> {
        let Some((def, _, _)) = self.env.function(symbol) else {
            return Err(true);
        };
        let (positional, kwonly, _, _) = signature(def);
        let param = match (position, keyword) {
            (Some(i), _) => positional.get(i + offset).cloned(),
            (None, Some(k)) => positional
                .iter()
                .chain(kwonly.iter())
                .find(|p| p.as_str() == k)
                .cloned(),
            _ => None,
        };
        let Some(param) = param else {
            return if self.callee_mutates(symbol, offset, position, keyword) {
                Err(true)
            } else {
                Ok(None)
            };
        };
        let Some(d) = self.cache.analyze_detail(self.env, symbol, self.stack) else {
            return Err(true);
        };
        let written = d.written.contains(&param);
        if d.whole.contains(&param) {
            return Err(written);
        }
        let (attrs, held) = (d.attrs.get(&param), d.held.get(&param));
        if attrs.is_none() && held.is_none() {
            return Ok(None);
        }
        Ok(Some(ParamChange {
            attrs: attrs.cloned().unwrap_or_default(),
            held: held.cloned().unwrap_or_default(),
            written,
            stored: d.stored.get(&param).cloned().unwrap_or_default(),
        }))
    }

    /// Record how a callee changes a stable parameter of this function.
    fn mark_change(&mut self, param: &str, change: ParamChange) {
        if self.active && !change.stored.is_empty() {
            let stored = self.stored.entry(param.to_owned()).or_default();
            stored.extend(change.stored);
        }
        self.as_given(!change.written, |s| {
            s.mark_attrs(param, change.attrs);
            s.mark_held(param, change.held);
        });
    }

    /// The stable parameter an expression names directly (`state`).
    fn stable_name(&self, e: &Expr) -> Option<String> {
        match e {
            Expr::Name(n) if self.stable.contains(n.id.as_str()) => Some(n.id.to_string()),
            _ => None,
        }
    }

    /// Record attribute changes of a stable parameter (from the stop on).
    fn mark_attrs(&mut self, param: &str, attrs: BTreeSet<String>) {
        if self.active && !attrs.is_empty() {
            if !self.given {
                self.written.insert(param.to_owned());
            }
            self.attr_changes
                .entry(param.to_owned())
                .or_default()
                .extend(attrs);
        }
    }

    /// Whether a callee of the snapshot may change module state.
    fn callee_external(&mut self, symbol: &str) -> bool {
        match self.cache.analyze(self.env, symbol, self.stack) {
            Some(m) => m.contains(EXTERNAL),
            None => true,
        }
    }

    /// The function a call reaches, with how many leading parameters the
    /// call binds implicitly (`self`), when it is code of the snapshot.
    fn target(&self, func: &Expr) -> Option<(String, usize)> {
        // self.method(...)
        if let Expr::Attribute(a) = func
            && let Expr::Name(n) = a.value.as_ref()
            && Some(n.id.as_str()) == self.first.as_deref()
            && let Some(owner) = &self.owner
            && self
                .aliases
                .get(n.id.as_str())
                .is_some_and(|r| r.len() == 1)
        {
            let (sym, kind) = self.env.enums().find_method(owner, a.attr.id.as_str())?;
            return match kind {
                "" | "decorated" => Some((sym, 1)),
                "staticmethod" => Some((sym, 0)),
                "classmethod" => Some((sym, 1)),
                _ => None,
            };
        }
        // super().method(...): the base class's method, with `self`.
        if let Expr::Attribute(a) = func
            && let Expr::Call(c) = a.value.as_ref()
            && matches!(c.func.as_ref(), Expr::Name(n) if n.id.as_str() == "super")
            && let Some(owner) = &self.owner
        {
            let base = self.env.enums().record_def(owner)?.bases.first()?.clone();
            let (sym, kind) = self.env.enums().find_method(&base, a.attr.id.as_str())?;
            return match kind {
                "" | "decorated" | "classmethod" => Some((sym, 1)),
                "staticmethod" => Some((sym, 0)),
                _ => None,
            };
        }
        let parts = dotted(func)?;
        if self.aliases.contains_key(parts[0]) {
            return None;
        }
        let full = self.env.enums().resolve(&self.module, &parts)?;
        if self.env.function(&full).is_some() && !self.env.is_method(&full) {
            return Some((full, 0));
        }
        // Class.method(...): static, class or explicitly bound methods.
        if self.env.function(&full).is_some()
            && let Some((owner, name)) = full.rsplit_once('.')
            && let Some(kind) = self
                .env
                .enums()
                .record_def(owner)
                .and_then(|r| r.methods.get(name))
        {
            return match kind.as_str() {
                "classmethod" => Some((full, 1)),
                "" | "staticmethod" => Some((full, 0)),
                _ => None,
            };
        }
        // A class of the snapshot: its constructor.
        if self.env.enums().record_def(&full).is_some() {
            let (init, _) = self.env.enums().find_method(&full, "__init__")?;
            return Some((init, 1));
        }
        None
    }

    fn is_pure_builtin(&self, func: &Expr) -> bool {
        matches!(func, Expr::Name(n)
            if (PURE_BUILTINS.contains(&n.id.as_str())
                || super::eval::is_builtin_exception(n.id.as_str()))
                && !self.aliases.contains_key(n.id.as_str())
                && self.env.enums().resolve(&self.module, &[n.id.as_str()]).is_none())
    }

    /// A call into the standard library known to leave its arguments and
    /// receiver as they are: pure functions the evaluator computes, calls
    /// whose only effect is outside the simulation (warnings, logging) and
    /// logger messages.
    fn is_readonly_external(&self, func: &Expr) -> bool {
        if let Some(parts) = dotted(func)
            && !self.aliases.contains_key(parts[0])
            && !self.locals.contains(parts[0])
            && let Some(full) = self.env.enums().resolve(&self.module, &parts)
            && self.env.function(&full).is_none()
            && self.env.enums().record_def(&full).is_none()
            && readonly_stdlib(&full)
        {
            return true;
        }
        // logger.debug(...), self.logger.info(...), logging.getLogger(n).warning(...)
        let Expr::Attribute(a) = func else {
            return false;
        };
        if !LOG_MESSAGES.contains(&a.attr.id.as_str()) {
            return false;
        }
        match a.value.as_ref() {
            Expr::Name(n) => {
                let name = n.id.as_str();
                if self.aliases.contains_key(name) {
                    return false;
                }
                let module_logger = self
                    .env
                    .enums()
                    .resolve(&self.module, &[name])
                    .and_then(|full| {
                        self.env
                            .enums()
                            .module_objects
                            .get(&full)
                            .map(|o| o.class == "logging.Logger")
                    })
                    .unwrap_or(false);
                module_logger || (is_logger_name(name) && !self.locals.contains(name))
            }
            Expr::Attribute(inner) => {
                matches!(inner.value.as_ref(), Expr::Name(n) if Some(n.id.as_str()) == self.first.as_deref() || n.id.as_str() == "cls")
                    && is_logger_name(inner.attr.id.as_str())
            }
            Expr::Call(inner) => dotted(&inner.func)
                .and_then(|p| self.env.enums().resolve(&self.module, &p))
                .is_some_and(|f| f == "logging.getLogger"),
            _ => false,
        }
    }

    fn call(&mut self, c: &ast::ExprCall) {
        if self.is_readonly_external(&c.func) {
            return;
        }
        // Calling a local function or lambda that refers to parameters.
        if let Expr::Name(n) = c.func.as_ref()
            && let Some(r) = self.aliases.get(n.id.as_str())
        {
            let r = r.clone();
            // `param(...)`: outside code when the parameter is.
            let given = self.stable.contains(n.id.as_str());
            self.as_given(given, |s| s.mark(r));
        }
        // super().method(...) may change `self`.
        if let Expr::Attribute(a) = c.func.as_ref()
            && matches!(a.value.as_ref(), Expr::Call(sc) if matches!(sc.func.as_ref(), Expr::Name(n) if n.id.as_str() == "super"))
            && let Some(first) = self.first.clone()
        {
            let changes = match self.target(&c.func) {
                Some((sym, 1)) => self.callee_mutates(&sym, 0, Some(0), None),
                _ => true,
            };
            if changes {
                let r = self.aliases.get(&first).cloned().unwrap_or_default();
                self.mark(r);
            }
        }
        // A method call on something reachable from a parameter.
        if let Expr::Attribute(a) = c.func.as_ref() {
            let recv = self.root_refs(&a.value);
            if !recv.is_empty() && !PURE_METHODS.contains(&a.attr.id.as_str()) {
                match self.target(&c.func) {
                    Some((sym, 1)) => {
                        // self.method(): does it change `self`, and how?
                        match (
                            self.stable_name(&a.value),
                            self.param_change(&sym, 0, Some(0), None),
                        ) {
                            (_, Ok(None)) => {}
                            (Some(p), Ok(Some(change))) => self.mark_change(&p, change),
                            _ => self.changes(&a.value),
                        }
                    }
                    // `self.items.append(x)`: the object `self.items` holds.
                    // The method of an object from outside is outside code.
                    None => self.as_given(true, |s| s.changes(&a.value)),
                    _ => self.changes(&a.value),
                }
            }
        }
        let target = self.target(&c.func);
        let pure = self.is_pure_builtin(&c.func) || self.only_keeps(&c.func);
        let outside = target.is_none() && self.is_outside(&c.func);
        if let Some((sym, _)) = &target {
            let sym = sym.clone();
            if self.callee_external(&sym) {
                self.mark_external();
            }
            // `Pool.get()` of a class method: its `cls` is `Pool`.
            let on = match c.func.as_ref() {
                Expr::Attribute(a) => self.class_named(&a.value),
                _ => None,
            };
            self.class_writes(&sym, on.as_deref());
        }
        // `Pool(...)` runs its `__new__` first.
        if let Some(class) = self.class_named(&c.func)
            && let Some((new, _)) = self.env.enums().find_method(&class, "__new__")
        {
            if self.callee_external(&new) {
                self.mark_external();
            }
            self.class_writes(&new, Some(&class));
        }
        // A method call on a module constant, or a constant passed on.
        if let Expr::Attribute(a) = c.func.as_ref()
            && !PURE_METHODS.contains(&a.attr.id.as_str())
            && self.root_is_constant(&a.value)
        {
            self.mark_external();
        }
        if !pure
            && c.arguments
                .args
                .iter()
                .chain(c.arguments.keywords.iter().map(|k| &k.value))
                .any(|a| self.root_is_constant(a))
        {
            self.mark_external();
        }
        for (i, arg) in c.arguments.args.iter().enumerate() {
            let r = self.refs(arg);
            if r.is_empty() || pure {
                continue;
            }
            let mut given = outside;
            let changes = match (&target, arg) {
                (_, Expr::Starred(_)) => true,
                (Some((sym, offset)), _) => {
                    let (sym, offset) = (sym.clone(), *offset);
                    match (
                        self.stable_name(arg),
                        self.param_change(&sym, offset, Some(i), None),
                    ) {
                        (_, Ok(None)) => false,
                        (Some(p), Ok(Some(change))) => {
                            self.mark_change(&p, change);
                            false
                        }
                        (_, Err(written)) => {
                            given = !written;
                            true
                        }
                        _ => true,
                    }
                }
                (None, _) => true,
            };
            if changes {
                self.as_given(given, |s| s.changes_arg(arg, r));
            }
        }
        for k in c.arguments.keywords.iter() {
            let r = self.refs(&k.value);
            if r.is_empty() || pure {
                continue;
            }
            let mut given = outside;
            let changes = match (&target, &k.arg) {
                (Some((sym, offset)), Some(name)) => {
                    let (sym, offset, name) = (sym.clone(), *offset, name.to_string());
                    match (
                        self.stable_name(&k.value),
                        self.param_change(&sym, offset, None, Some(&name)),
                    ) {
                        (_, Ok(None)) => false,
                        (Some(p), Ok(Some(change))) => {
                            self.mark_change(&p, change);
                            false
                        }
                        (_, Err(written)) => {
                            given = !written;
                            true
                        }
                        _ => true,
                    }
                }
                _ => true,
            };
            if changes {
                self.as_given(given, |s| s.changes_arg(&k.value, r));
            }
        }
    }

    /// A nested function or lambda that refers to a parameter may change it.
    fn nested(&mut self, body: impl FnOnce(&mut NestedRefs<'_>)) {
        let mut v = NestedRefs {
            aliases: &self.aliases,
            found: BTreeSet::new(),
        };
        body(&mut v);
        self.mark(v.found);
    }
}

struct NestedRefs<'x> {
    aliases: &'x BTreeMap<String, BTreeSet<String>>,
    found: BTreeSet<String>,
}

impl Visitor<'_> for NestedRefs<'_> {
    fn visit_expr(&mut self, e: &Expr) {
        if let Expr::Name(n) = e
            && let Some(ps) = self.aliases.get(n.id.as_str())
        {
            self.found.extend(ps.iter().cloned());
        }
        walk_expr(self, e);
    }
}

impl Visitor<'_> for Analysis<'_, '_> {
    fn visit_stmt(&mut self, stmt: &Stmt) {
        let (active, forced) = (self.active, self.forced);
        if let Some(stop) = self.stop {
            let encloses = matches!(
                stmt,
                Stmt::For(_) | Stmt::While(_) | Stmt::Try(_) | Stmt::With(_)
            ) && stmt.range().contains_range(stop);
            self.forced |= encloses;
            self.active = self.forced || stmt.range().start() >= stop.start();
        }
        self.statement(stmt);
        (self.active, self.forced) = (active, forced);
    }

    fn visit_expr(&mut self, e: &Expr) {
        self.expression(e);
    }
}

impl Analysis<'_, '_> {
    fn statement(&mut self, stmt: &Stmt) {
        match stmt {
            // A nested function is a value that refers to parameters: calling
            // it or passing it on may change them.
            Stmt::FunctionDef(f) => {
                let mut v = NestedRefs {
                    aliases: &self.aliases,
                    found: BTreeSet::new(),
                };
                v.visit_body(&f.body);
                let found = v.found;
                if !found.is_empty() {
                    self.aliases
                        .entry(f.name.id.to_string())
                        .or_default()
                        .extend(found);
                }
                return;
            }
            Stmt::ClassDef(c) => {
                self.nested(|v| v.visit_body(&c.body));
                return;
            }
            Stmt::Global(g) => {
                self.globals
                    .extend(g.names.iter().map(|n| n.id.to_string()));
                return;
            }
            Stmt::Nonlocal(_) => {
                self.all = true;
                return;
            }
            Stmt::Assign(a) => {
                let r = self.refs(&a.value);
                for t in &a.targets {
                    self.bind(t, &r);
                }
            }
            Stmt::AnnAssign(a) => {
                if let Some(v) = &a.value {
                    let r = self.refs(v);
                    self.bind(&a.target, &r);
                }
            }
            Stmt::AugAssign(a) => {
                // `xs += ...` extends a list in place; `o.n += 1` stores.
                match a.target.as_ref() {
                    Expr::Attribute(_) => self.bind(&a.target, &BTreeSet::new()),
                    _ => self.changes(&a.target),
                }
                let v = self.refs(&a.value);
                if let Expr::Name(_) = a.target.as_ref() {
                    self.bind(&a.target, &v);
                }
            }
            Stmt::Delete(d) => {
                for t in &d.targets {
                    if !matches!(t, Expr::Name(_)) {
                        self.changes(t);
                    }
                }
            }
            Stmt::For(f) => {
                let r = self.refs(&f.iter);
                self.bind(&f.target, &r);
            }
            Stmt::With(w) => {
                for item in &w.items {
                    // __enter__/__exit__ may change the manager.
                    let r = self.root_refs(&item.context_expr);
                    self.mark(r.iter().cloned());
                    if let Some(t) = &item.optional_vars {
                        let all = self.refs(&item.context_expr);
                        self.bind(t, &all);
                    }
                }
            }
            _ => {}
        }
        walk_stmt(self, stmt);
    }

    fn expression(&mut self, e: &Expr) {
        match e {
            // A lambda is a value: its references flow with it (see `refs`).
            Expr::Lambda(_) => return,
            Expr::Call(c) => self.call(c),
            Expr::Named(n) => {
                let r = self.refs(&n.value);
                self.bind(&n.target, &r);
            }
            Expr::ListComp(_) | Expr::SetComp(_) | Expr::DictComp(_) | Expr::Generator(_) => {
                let generators: &[ast::Comprehension] = match e {
                    Expr::ListComp(c) => &c.generators,
                    Expr::SetComp(c) => &c.generators,
                    Expr::DictComp(c) => &c.generators,
                    Expr::Generator(c) => &c.generators,
                    _ => unreachable!(),
                };
                for g in generators {
                    let r = self.refs(&g.iter);
                    self.bind(&g.target, &r);
                }
            }
            Expr::Attribute(a) if a.ctx == ExprContext::Del => {
                let r = self.root_refs(e);
                self.mark(r);
            }
            _ => {}
        }
        walk_expr(self, e);
    }
}
