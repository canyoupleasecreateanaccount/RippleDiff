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

use ruff_python_ast::visitor::{Visitor, walk_except_handler, walk_expr, walk_pattern, walk_stmt};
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
    /// Those of all these that are not only given to functions from outside,
    /// which are taken to leave what they are given as it is.
    pub touched: BTreeSet<String>,
    /// What the result may refer to: parameters, or what an attribute of
    /// one holds (see [`part`]).
    pub returns: BTreeSet<String>,
    /// All it gives is surely from outside.
    pub outside_result: bool,
    /// What it stores where: by parameter or [`part`], what that may refer
    /// to when the function ends.
    kept: BTreeMap<String, Kept>,
    /// Those of all these changed deeper than the object itself: what was
    /// stored into them before may have changed too.
    deep: BTreeSet<String>,
}

/// What a place of an analyzed function got: parameters, or [`part`]s.
#[derive(Clone, Debug, Default)]
struct Kept {
    /// The place itself may refer to these.
    direct: BTreeSet<String>,
    /// Something it holds may.
    inside: BTreeSet<String>,
}

impl MutationDetail {
    /// Whose code changes `param`.
    fn by(&self, param: &str) -> By {
        match (self.written.contains(param), self.touched.contains(param)) {
            (true, _) => By::Own,
            (_, true) => By::Method,
            _ => By::Outside,
        }
    }

    fn all(&self) -> BTreeSet<String> {
        let mut out = self.whole.clone();
        out.extend(self.attrs.keys().cloned());
        out.extend(self.held.keys().cloned());
        out
    }
}

/// Whose code changes a parameter.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum By {
    /// A function from outside that gets it.
    Outside,
    /// A method called on it, or a function not known: outside code when
    /// the object is from outside.
    Method,
    Own,
}

/// What is known of the values a function is given, by parameter, or by
/// parameter and attribute (see [`part`]): the class of the analyzed code
/// the object there has, or [`OUTSIDE`].
pub type Kinds = BTreeMap<String, String>;

/// Marks a value from outside in [`Kinds`].
pub const OUTSIDE: &str = "\u{0}outside";

/// Marks a list, dict or set in [`Kinds`].
pub const CONTAINER: &str = "\u{0}container";

/// Marks what a variable of the function that is not one of its parameters
/// refers to, followed by its name.
const VARIABLE: &str = "\u{0}variable:";

/// The name of what the attribute `attr` of the parameter `param` holds.
pub fn part(param: &str, attr: &str) -> String {
    format!("{param}\u{1}{attr}")
}

/// The parameter and the attribute of a [`part`].
fn parted(name: &str) -> Option<(&str, &str)> {
    name.split_once('\u{1}')
}

/// The entries of `kinds` about `from`, for a parameter `to`.
fn kinds_as(kinds: &Kinds, from: &str, to: &str) -> Kinds {
    let of = |k: &str| match parted(k) {
        Some((p, attr)) if p == from => Some(part(to, attr)),
        None if k == from => Some(to.to_owned()),
        _ => None,
    };
    kinds
        .iter()
        .filter_map(|(k, v)| Some((of(k)?, v.clone())))
        .collect()
}

/// How a callee changes one of its parameters when it does not change it
/// in any way: the attributes it sets, and the attributes whose objects
/// it changes.
struct ParamChange {
    attrs: BTreeSet<String>,
    held: BTreeSet<String>,
    by: By,
    /// See [`MutationDetail::stored`].
    stored: BTreeSet<String>,
    /// Those of `held` changed deeper, see [`MutationDetail::deep`].
    deep: BTreeSet<String>,
}

/// Marks a change to state outside the function's parameters that the
/// evaluator reads as known (module constants).
pub const EXTERNAL: &str = "\u{0}module";

/// Marks an assignment to an attribute of a class of the analyzed code
/// (`Pool.instance = p`), followed by `Class.name`.
pub const CLASS_ATTR: &str = "\u{0}class:";

/// Marks a change to the object an attribute of a class holds
/// (`Pool.members.append(p)`), followed by `Class.name`.
pub const CLASS_HELD: &str = "\u{0}held:";

/// Marks an assignment to a module-level name (`global x; x = 1`), followed
/// by `module.name`.
pub const GLOBAL_NAME: &str = "\u{0}global:";

/// Marks an assignment to an attribute of a module or class from outside
/// the analyzed code (`sys.excepthook = hook`), followed by its full name.
pub const OUTSIDE_NAME: &str = "\u{0}outside:";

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
        "inspect.getmro",
        "inspect.isabstract",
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
        && !full.ends_with(".evolve")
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
    // The body runs once, around the block of the `with`.
    "contextmanager",
    "asynccontextmanager",
];

/// Methods of the builtin containers that keep what they are given in the
/// container, and change nothing else.
const FILLING: &[&str] = &[
    "append",
    "appendleft",
    "add",
    "extend",
    "extendleft",
    "insert",
    "setdefault",
    "update",
];

/// Methods of the builtin containers that change only the container.
const EMPTYING: &[&str] = &[
    "clear", "pop", "popleft", "popitem", "remove", "discard", "reverse",
];

/// Calls that give a new container.
const CONTAINERS: &[&str] = &[
    "list",
    "dict",
    "set",
    "defaultdict",
    "OrderedDict",
    "Counter",
    "deque",
];

/// Builtins whose result refers to nothing they are given.
const PLAIN_RESULTS: &[&str] = &[
    "len",
    "str",
    "repr",
    "int",
    "float",
    "bool",
    "isinstance",
    "issubclass",
    "callable",
    "hasattr",
    "hash",
    "id",
    "ord",
    "chr",
    "hex",
    "oct",
    "bin",
    "ascii",
    "format",
    "print",
];

/// Functions of the standard library that change what they are given.
fn changes_given(full: &str) -> bool {
    const PREFIXES: &[&str] = &["heapq.", "bisect.insort", "operator.i", "copy.", "ctypes."];
    const NAMES: &[&str] = &[
        "random.shuffle",
        "operator.setitem",
        "operator.delitem",
        "operator.concat",
        "functools.update_wrapper",
        "functools.wraps",
        "functools.reduce",
        "struct.pack_into",
        "collections.deque",
        "next",
    ];
    NAMES.contains(&full) || PREFIXES.iter().any(|p| full.starts_with(p))
}

type DoneKey = (String, Kinds);
type AfterKey = (String, Option<TextRange>, Kinds);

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
    done: Mutex<HashMap<DoneKey, Option<MutationDetail>>>,
    after: Mutex<HashMap<AfterKey, Option<MutationDetail>>>,
    top_done: Mutex<HashMap<String, Option<MutationDetail>>>,
    top_after: Mutex<HashMap<AfterKey, Option<MutationDetail>>>,
}

impl SharedMutations {
    fn done(&self, key: &DoneKey) -> Option<Option<MutationDetail>> {
        self.done
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(key)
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
    done: HashMap<DoneKey, Option<MutationDetail>>,
    after: HashMap<AfterKey, Option<MutationDetail>>,
    /// Results a cut (a recursion, a deep chain) went into: they depend on
    /// where the analysis started, and stay with this analysis.
    cut_done: HashSet<DoneKey>,
    /// Cuts so far, and uses of results with one: a result is shared when
    /// this does not grow while it is found.
    cuts: u64,
}

impl MutationCache {
    /// The parameters `symbol` may change.
    pub fn mutated(&mut self, env: &dyn SimEnv, symbol: &str) -> Mutated {
        // A run's own cache holds the answers to its questions only (the
        // analyses behind them start from nothing).
        let key = (symbol.to_owned(), Kinds::new());
        if let Some(m) = self.done.get(&key) {
            return m.clone().map(|d| d.all());
        }
        if let Some(s) = env.mutations() {
            let found = s.done(&key).or_else(|| {
                (s.top_done.lock().unwrap_or_else(|p| p.into_inner()))
                    .get(symbol)
                    .cloned()
            });
            if let Some(m) = found {
                self.done.insert(key, m.clone());
                return m.map(|d| d.all());
            }
        }
        // From nothing this run cached (see `SharedMutations`).
        let mut fresh = MutationCache::default();
        let result = fresh.analyze_detail(env, symbol, &Kinds::new(), &mut Vec::new());
        if fresh.cuts > 0
            && let Some(s) = env.mutations()
        {
            s.top_done
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(symbol.to_owned(), result.clone());
        }
        self.done.insert(key, result.clone());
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
        self.mutated_after_detail(env, symbol, Some(stop), Kinds::new())
            .map(|d| d.all())
    }

    /// `mutated_after` (or `mutated` without a stop), split into whole
    /// changes and attribute stores. `kinds` tells what it was given, as
    /// its attributes are at the stop.
    pub fn mutated_after_detail(
        &mut self,
        env: &dyn SimEnv,
        symbol: &str,
        stop: Option<TextRange>,
        kinds: Kinds,
    ) -> Option<MutationDetail> {
        let key = (symbol.to_owned(), stop, kinds);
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
        let mut stack = vec![symbol.to_owned()];
        // From nothing this run cached (see `SharedMutations`).
        let mut fresh = MutationCache::default();
        let kinds = key.2.clone();
        let result = Analysis::run(&mut fresh, env, symbol, def, &mut stack, stop, kinds);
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

    fn analyze_detail(
        &mut self,
        env: &dyn SimEnv,
        symbol: &str,
        kinds: &Kinds,
        stack: &mut Vec<String>,
    ) -> Option<MutationDetail> {
        let key = (symbol.to_owned(), kinds.clone());
        if let Some(m) = self.done.get(&key) {
            if self.cut_done.contains(&key) {
                self.cuts += 1;
            }
            return m.clone();
        }
        // Recursion or a deep chain: anything may change.
        if stack.iter().any(|s| s == symbol) || stack.len() > 24 {
            self.cuts += 1;
            return None;
        }
        if let Some(m) = env.mutations().and_then(|s| s.done(&key)) {
            self.done.insert(key, m.clone());
            return m;
        }
        let (def, _, _) = env.function(symbol)?;
        stack.push(symbol.to_owned());
        let cuts = self.cuts;
        let result = Analysis::run(self, env, symbol, def, stack, None, kinds.clone());
        stack.pop();
        if self.cuts == cuts {
            if let Some(s) = env.mutations() {
                s.done
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .insert(key.clone(), result.clone());
            }
        } else {
            self.cut_done.insert(key.clone());
        }
        self.done.insert(key, result.clone());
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
    /// Whether it is a class method.
    on_class: bool,
    first: Option<String>,
    /// Local name -> parameters whose objects it may refer to, or a
    /// [`part`] of one.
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
    /// See [`MutationDetail::touched`].
    touched: BTreeSet<String>,
    /// See [`MutationDetail::returns`].
    returns: BTreeSet<String>,
    /// Whose code does with the parameters what is being read.
    by: By,
    kinds: Kinds,
    /// Entries of `kinds` about attributes that were made use of.
    used: BTreeSet<String>,
    /// The attributes of parameters stored anywhere in the function.
    stores: BTreeMap<String, BTreeSet<String>>,
    /// Changes to what an attribute held when a variable got it.
    by_alias: BTreeMap<(String, String), By>,
    /// Variables that hold only new containers the function makes.
    fresh: BTreeSet<String>,
    /// Variables that got a value surely from outside, and those that got
    /// another one.
    from_outside: BTreeSet<String>,
    others: BTreeSet<String>,
    /// Whether it gives a value surely from outside, and another one.
    gives: (bool, bool),
    /// What the function stored where, see [`MutationDetail::kept`]; also
    /// by [`VARIABLE`].
    kept: BTreeMap<String, Kept>,
    /// The changes followed so far, by whose code makes them: following one
    /// again finds nothing new until more is kept.
    followed: BTreeMap<By, HashSet<(String, bool, bool)>>,
    /// See [`MutationDetail::deep`].
    deep: BTreeSet<String>,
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
        def: &StmtFunctionDef,
        stack: &'c mut Vec<String>,
        stop: Option<TextRange>,
        kinds: Kinds,
    ) -> Option<MutationDetail> {
        let mut kinds = kinds;
        loop {
            match Self::read(cache, env, symbol, def, stack, stop, kinds.clone()) {
                // Attributes the function gives new values: what they held
                // when it was called tells nothing.
                Err(stale) => kinds.retain(|k, _| !stale.contains(k)),
                Ok(found) => return found,
            }
        }
    }

    /// `Err`: the entries of `kinds` that do not hold all the time.
    fn read(
        cache: &mut MutationCache,
        env: &dyn SimEnv,
        symbol: &str,
        def: &StmtFunctionDef,
        stack: &mut Vec<String>,
        stop: Option<TextRange>,
        kinds: Kinds,
    ) -> Result<Option<MutationDetail>, BTreeSet<String>> {
        let module = env.module_of(symbol).unwrap_or_default();
        for d in &def.decorator_list {
            let keep = dotted(&d.expression)
                .is_some_and(|p| p.last().is_some_and(|last| KEEP_DECORATORS.contains(last)))
                || matches!(&d.expression, Expr::Call(c) if dotted(&c.func).is_some_and(|p| p.last().is_some_and(|l| KEEP_DECORATORS.contains(l))));
            if !keep {
                return Ok(None);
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
                fn visit_pattern(&mut self, p: &ast::Pattern) {
                    self.0.extend(captured(p));
                    walk_pattern(self, p);
                }
                fn visit_except_handler(&mut self, h: &ast::ExceptHandler) {
                    let ast::ExceptHandler::ExceptHandler(e) = h;
                    self.0.extend(e.name.iter().map(|n| n.id.to_string()));
                    walk_except_handler(self, h);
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
            on_class: (owner.as_ref())
                .and_then(|o| env.enums().record_def(o)?.methods.get(def.name.id.as_str()))
                .is_some_and(|k| k == "classmethod"),
            owner,
            first: positional.first().cloned(),
            locals,
            aliases,
            mutated: BTreeSet::new(),
            attr_changes: BTreeMap::new(),
            held_changes: BTreeMap::new(),
            stored: BTreeMap::new(),
            written: BTreeSet::new(),
            touched: BTreeSet::new(),
            returns: BTreeSet::new(),
            by: By::Own,
            kinds,
            used: BTreeSet::new(),
            stores: BTreeMap::new(),
            by_alias: BTreeMap::new(),
            fresh: fresh_containers(def),
            from_outside: BTreeSet::new(),
            others: BTreeSet::new(),
            gives: (false, false),
            kept: BTreeMap::new(),
            followed: BTreeMap::new(),
            deep: BTreeSet::new(),
            globals: BTreeSet::new(),
            stable,
            all: false,
            stack,
            stop,
            active: true,
            forced: false,
        };
        // Again until nothing is new, so aliases made later in a loop reach
        // earlier uses.
        let mut known = 0;
        for pass in 0.. {
            a.visit_body(&def.body);
            if a.all || pass > 8 {
                return Ok(None);
            }
            let now = a.known();
            if pass > 0 && now == known {
                break;
            }
            known = now;
        }
        let stored = |stores: &BTreeMap<String, BTreeSet<String>>, p: &str, attr: &str| {
            stores.get(p).is_some_and(|s| s.contains(attr))
        };
        let stale: BTreeSet<String> = (a.used.iter())
            .filter(|u| {
                parted(u).is_some_and(|(p, attr)| {
                    let open = a.mutated.contains(p) && a.touched.contains(p);
                    open || stored(&a.stores, p, attr)
                })
            })
            .cloned()
            .collect();
        if !stale.is_empty() {
            return Err(stale);
        }
        // `c = self.items; self.items = []; c.append(1)` changes a list that
        // `self.items` does not hold any more.
        for ((p, attr), by) in std::mem::take(&mut a.by_alias) {
            if stored(&a.stores, &p, &attr) {
                a.by = by;
                a.note(&p);
                a.mutated.insert(p);
            }
        }
        let kept = a.kept_places();
        let returns = a.beyond(&a.returns);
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
        Ok(Some(MutationDetail {
            whole: a.mutated,
            attrs,
            held,
            written: a.written,
            stored: a.stored,
            touched: a.touched,
            returns,
            outside_result: a.gives == (true, false),
            kept,
            deep: a.deep,
        }))
    }

    /// How much is known of what the names of the function may refer to:
    /// this only grows.
    fn known(&self) -> usize {
        let names = self.aliases.values().map(|s| s.len() + 1).sum::<usize>();
        let kept = self.kept.values().map(|k| k.direct.len() + k.inside.len());
        names + kept.sum::<usize>() + self.others.len()
    }

    /// What `refs` refer to beyond the variables of the function.
    fn beyond(&self, refs: &BTreeSet<String>) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let mut seen = BTreeSet::new();
        let mut todo: Vec<&String> = refs.iter().collect();
        while let Some(r) = todo.pop() {
            if !r.starts_with(VARIABLE) {
                out.insert(r.clone());
            } else if seen.insert(r)
                && let Some(kept) = self.kept.get(r)
            {
                todo.extend(kept.direct.iter().chain(&kept.inside));
            }
        }
        out
    }

    /// See [`MutationDetail::kept`].
    fn kept_places(&self) -> BTreeMap<String, Kept> {
        let places = self.kept.iter().filter(|(p, _)| !p.starts_with(VARIABLE));
        let places = places.map(|(place, kept)| {
            let (variables, direct): (BTreeSet<_>, BTreeSet<_>) =
                (kept.direct.iter().cloned()).partition(|r| r.starts_with(VARIABLE));
            let mut inside = self.beyond(&variables);
            inside.extend(self.beyond(&kept.inside));
            (place.clone(), Kept { direct, inside })
        });
        places
            .filter(|(_, k)| !k.direct.is_empty() || !k.inside.is_empty())
            .collect()
    }

    /// What an expression's value may refer to: parameters, or a [`part`]
    /// of one.
    fn refs(&mut self, e: &Expr) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        self.collect_refs(e, &mut out);
        out
    }

    fn collect_refs(&mut self, e: &Expr, out: &mut BTreeSet<String>) {
        match e {
            Expr::Name(n) => {
                let name = n.id.as_str();
                if let Some(ps) = self.aliases.get(name) {
                    out.extend(ps.iter().cloned());
                }
                if self.locals.contains(name) && !self.stable.contains(name) {
                    out.insert(format!("{VARIABLE}{name}"));
                }
                return;
            }
            Expr::Attribute(_) | Expr::Subscript(_) => {
                if let Some((p, attr)) = self.held_root(e) {
                    out.insert(part(&p, &attr));
                    return;
                }
                if let Some(held) = self.held_by_class(e) {
                    out.insert(held);
                    return;
                }
            }
            // New values.
            Expr::Compare(_) | Expr::FString(_) => return,
            Expr::UnaryOp(u) if u.op == ast::UnaryOp::Not => return,
            Expr::Call(c) => {
                if matches!(c.func.as_ref(), Expr::Name(n) if PLAIN_RESULTS.contains(&n.id.as_str()))
                    && self.is_pure_builtin(&c.func)
                {
                    return;
                }
                if let Some(found) = self.result_refs(c) {
                    out.extend(found);
                    return;
                }
            }
            _ => {}
        }
        struct Children<'x>(Vec<&'x Expr>);
        impl<'x> Visitor<'x> for Children<'x> {
            fn visit_expr(&mut self, e: &'x Expr) {
                self.0.push(e);
            }
        }
        let mut children = Children(Vec::new());
        walk_expr(&mut children, e);
        for c in children.0 {
            self.collect_refs(c, out);
        }
    }

    /// What the result of a call of a function of the analyzed code may
    /// refer to. `None`: not known.
    fn result_refs(&mut self, c: &ast::ExprCall) -> Option<BTreeSet<String>> {
        let (symbol, offset) = self.target(&c.func)?;
        // A constructor gives an object that may hold what it is given.
        if self.class_named(&c.func).is_some() {
            return None;
        }
        let kinds = self.kinds_for(c, &symbol, offset);
        let d = self
            .cache
            .analyze_detail(self.env, &symbol, &kinds, self.stack)?;
        Some(self.refs_of_callee(c, &symbol, offset, &d.returns))
    }

    /// What `refs` of the function `symbol`, called with `c`, refer to
    /// here.
    fn refs_of_callee(
        &mut self,
        c: &ast::ExprCall,
        symbol: &str,
        offset: usize,
        refs: &BTreeSet<String>,
    ) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for r in refs {
            if r.starts_with('\u{0}') {
                out.insert(r.clone());
                continue;
            }
            let (param, attr) = parted(r).map_or((r.as_str(), None), |(p, a)| (p, Some(a)));
            let Some(given) = self.given_to(c, symbol, offset, param) else {
                // `super().m()`: this function's own object.
                let own = self.first.as_ref().and_then(|f| self.aliases.get(f));
                let own = own.cloned().unwrap_or_default();
                out.extend(
                    own.into_iter()
                        .map(|p| match (attr, self.stable.contains(&p)) {
                            (Some(attr), true) => part(&p, attr),
                            _ => p,
                        }),
                );
                continue;
            };
            for given in given {
                match (attr, self.stable_name(given)) {
                    (Some(attr), Some(p)) => {
                        out.insert(part(&p, attr));
                    }
                    _ => out.extend(self.refs(given)),
                }
            }
        }
        out
    }

    /// What the call `c` may give the parameter `param` of `symbol`, all
    /// it gives when that is not known; without a value it has its
    /// default. `None`: the object this function is a method of.
    fn given_to<'e>(
        &self,
        c: &'e ast::ExprCall,
        symbol: &str,
        offset: usize,
        param: &str,
    ) -> Option<Vec<&'e Expr>> {
        let args = &c.arguments;
        let all = || {
            args.args
                .iter()
                .chain(args.keywords.iter().map(|k| &k.value))
                .collect()
        };
        let Some((def, _, _)) = self.env.function(symbol) else {
            return Some(all());
        };
        let (positional, kwonly, _, _) = signature(def);
        let at = positional.iter().position(|p| p == param);
        if at.is_some_and(|i| i < offset) {
            return match c.func.as_ref() {
                // A new object may hold all its constructor got.
                _ if self.class_named(&c.func).is_some() => Some(all()),
                Expr::Attribute(a) if is_super(&a.value) => None,
                Expr::Attribute(a) => Some(vec![&a.value]),
                _ => Some(all()),
            };
        }
        if at.is_none() && !kwonly.iter().any(|p| p == param)
            || args.args.iter().any(Expr::is_starred_expr)
            || args.keywords.iter().any(|k| k.arg.is_none())
        {
            return Some(all());
        }
        let by_place = at.and_then(|i| args.args.get(i - offset));
        let given = by_place.or_else(|| args.find_keyword(param).map(|k| &k.value));
        Some(given.into_iter().collect())
    }

    /// What is known of the values the call `c` gives `symbol`, whose first
    /// `offset` parameters it gives by itself.
    fn kinds_for(&mut self, c: &ast::ExprCall, symbol: &str, offset: usize) -> Kinds {
        if self.kinds.is_empty() {
            return Kinds::new();
        }
        let Some((def, _, _)) = self.env.function(symbol) else {
            return Kinds::new();
        };
        let (positional, kwonly, _, _) = signature(def);
        let mut given: Vec<(String, String)> = Vec::new();
        let mut values: Vec<(&Expr, &String)> = Vec::new();
        if let (1, Some(first), Expr::Attribute(a)) = (offset, positional.first(), c.func.as_ref())
            && self.class_named(&c.func).is_none()
        {
            match is_super(&a.value) {
                true => {
                    let own = self.first.iter().filter(|n| self.stable.contains(*n));
                    given.extend(own.map(|own| (own.clone(), first.clone())));
                }
                false => values.push((&a.value, first)),
            }
        }
        for (i, e) in c.arguments.args.iter().enumerate() {
            if e.is_starred_expr() {
                break;
            }
            values.extend(positional.get(i + offset).map(|to| (e, to)));
        }
        for k in &c.arguments.keywords {
            let name = k.arg.as_ref().map(|n| n.id.as_str());
            let to = positional
                .iter()
                .chain(&kwonly)
                .find(|p| Some(p.as_str()) == name);
            values.extend(to.map(|to| (&k.value, to)));
        }
        for (e, to) in values {
            let from = self.stable_name(e).or_else(|| match e {
                Expr::Attribute(a) if a.value.is_name_expr() => {
                    self.held_root(e).map(|(p, attr)| part(&p, &attr))
                }
                _ => None,
            });
            given.extend(from.map(|from| (from, to.clone())));
        }
        let mut out = Kinds::new();
        let on_class = self.is_classmethod(symbol);
        for (from, to) in given {
            // `cls` is the class: what its instances hold tells nothing.
            if on_class && positional.first() == Some(&to) {
                out.extend(self.kinds.get(&from).map(|k| (to.clone(), k.clone())));
                self.used.extend(parted(&from).map(|_| from.clone()));
                continue;
            }
            let known = match parted(&from) {
                Some(_) => self
                    .kinds
                    .get(&from)
                    .map(|k| Kinds::from([(to.clone(), k.clone())])),
                None => Some(kinds_as(&self.kinds, &from, &to)),
            };
            for (k, v) in known.into_iter().flatten() {
                // What it uses of them it does not tell.
                let own = match parted(&k) {
                    Some((_, attr)) => part(parted(&from).map_or(from.as_str(), |(p, _)| p), attr),
                    None => from.clone(),
                };
                if parted(&own).is_some() {
                    self.used.insert(own);
                }
                out.insert(k, v);
            }
        }
        out
    }

    /// What the root name of `a.b[c].d` may refer to, or a [`part`].
    fn root_refs(&mut self, e: &Expr) -> BTreeSet<String> {
        self.places(e).into_iter().map(|(place, _)| place).collect()
    }

    /// What the object `e` gives may be: a parameter, a [`part`] or a
    /// variable, and whether it is all of that, not something in it.
    fn places(&mut self, e: &Expr) -> Vec<(String, bool)> {
        if let Some((p, attr)) = self.held_root(e) {
            let all = matches!(e, Expr::Attribute(a) if self.stable_name(&a.value).is_some());
            return vec![(part(&p, &attr), all)];
        }
        if let Some(held) = self.held_by_class(e) {
            let all = matches!(e, Expr::Attribute(a) if self.class_named(&a.value).is_some());
            return vec![(held, all)];
        }
        let mut cur = e;
        loop {
            match cur {
                Expr::Attribute(a) => cur = &a.value,
                Expr::Subscript(s) => cur = &s.value,
                Expr::Starred(s) => cur = &s.value,
                _ => break,
            }
        }
        let own = match cur {
            Expr::Name(n) if self.stable.contains(n.id.as_str()) => n.id.to_string(),
            Expr::Name(n) => format!("{VARIABLE}{}", n.id),
            _ => String::new(),
        };
        let all = std::ptr::eq(cur, e);
        let refs = self.refs(cur).into_iter();
        refs.map(|r| (all && r == own, r))
            .map(|(all, r)| (r, all))
            .collect()
    }

    /// `Pool.members`, or something in it: the object an attribute of a
    /// class of the analyzed code holds.
    fn held_by_class(&self, e: &Expr) -> Option<String> {
        let mut cur = e;
        loop {
            match cur {
                Expr::Attribute(a) => match self.class_named(&a.value) {
                    Some(class) if self.class_named(cur).is_none() => {
                        return Some(format!("{CLASS_HELD}{class}.{}", a.attr.id));
                    }
                    _ => cur = &a.value,
                },
                Expr::Subscript(s) => cur = &s.value,
                Expr::Starred(s) => cur = &s.value,
                _ => return None,
            }
        }
    }

    /// Stores `refs` into the object `e` gives (`self.items.append(x)`).
    fn stores_into(&mut self, e: &Expr, refs: &BTreeSet<String>) {
        if refs.is_empty() {
            return;
        }
        let mut todo: Vec<String> = self.root_refs(e).into_iter().collect();
        let mut seen = BTreeSet::new();
        while let Some(place) = todo.pop() {
            if !seen.insert(place.clone()) {
                continue;
            }
            let others = refs.iter().filter(|r| **r != place).cloned();
            self.keep(place.clone(), |kept| {
                kept.inside.extend(others);
                todo.extend(kept.direct.iter().cloned());
            });
        }
    }

    /// Notes what the function `symbol` stores where, for the call `c`.
    fn stores_of_callee(&mut self, c: &ast::ExprCall, symbol: &str, offset: usize, kinds: &Kinds) {
        let Some(d) = self
            .cache
            .analyze_detail(self.env, symbol, kinds, self.stack)
        else {
            return;
        };
        for (place, kept) in &d.kept {
            // What a new object holds: see `refs` of the call.
            let (param, attr) = parted(place).map_or((place.as_str(), None), |(p, a)| (p, Some(a)));
            let new = self.class_named(&c.func).is_some()
                && (self.env.function(symbol)).is_some_and(|(def, _, _)| {
                    signature(def).0.first().is_some_and(|p| p == param)
                });
            if new {
                continue;
            }
            let direct = self.refs_of_callee(c, symbol, offset, &kept.direct);
            let mut inside = self.refs_of_callee(c, symbol, offset, &kept.inside);
            let of = BTreeSet::from([place.clone()]);
            let exact = attr.is_some()
                && (self.given_to(c, symbol, offset, param))
                    .is_none_or(|g| g.iter().all(|e| self.stable_name(e).is_some()));
            for place in self.refs_of_callee(c, symbol, offset, &of) {
                self.keep(place, |kept| {
                    match exact {
                        true => kept.direct.extend(direct.iter().cloned()),
                        false => inside.extend(direct.iter().cloned()),
                    }
                    kept.inside.extend(inside.iter().cloned());
                });
            }
        }
    }

    /// Whether the method `symbol` gets the class it is called on.
    fn is_classmethod(&self, symbol: &str) -> bool {
        symbol.rsplit_once('.').is_some_and(|(owner, name)| {
            let methods = self.env.enums().record_def(owner).map(|r| &r.methods);
            methods
                .and_then(|m| m.get(&super::privates::mangled(owner, name)))
                .is_some_and(|k| k == "classmethod")
        })
    }

    /// Whether the value of `e` is surely from outside: read or called on a
    /// value from outside.
    fn is_outside_value(&mut self, e: &Expr) -> bool {
        if let Some((p, attr)) = self.held_root(e) {
            let of = part(&p, &attr);
            // Something stored into it may be of the analyzed code.
            let outside =
                self.kinds.get(&of).is_some_and(|k| k == OUTSIDE) && !self.kept.contains_key(&of);
            if outside {
                self.used.insert(of);
            }
            return outside;
        }
        match e {
            Expr::Name(n) => {
                let name = n.id.as_str();
                self.stable.contains(name) && self.kinds.get(name).is_some_and(|k| k == OUTSIDE)
                    || self.from_outside.contains(name) && !self.others.contains(name)
            }
            Expr::Attribute(a) => self.is_outside_value(&a.value),
            Expr::Subscript(s) => self.is_outside_value(&s.value),
            Expr::Await(a) => self.is_outside_value(&a.value),
            Expr::Call(c) => {
                if let Some((symbol, offset)) = self.target(&c.func) {
                    let kinds = self.kinds_for(c, &symbol, offset);
                    let d = (self.cache).analyze_detail(self.env, &symbol, &kinds, self.stack);
                    return self.class_named(&c.func).is_none()
                        && d.is_some_and(|d| d.outside_result);
                }
                match c.func.as_ref() {
                    Expr::Attribute(a) => self.is_outside_value(&a.value),
                    _ => false,
                }
            }
            _ => false,
        }
    }

    /// Notes what the function gives back.
    fn gives_back(&mut self, v: &Expr) {
        let r = self.refs(v);
        self.returns.extend(r);
        match self.is_outside_value(v) {
            true => self.gives.0 = true,
            false => self.gives.1 |= !v.is_none_literal_expr(),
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

    /// Parameters changed in any way by code that can run after the stop,
    /// or what an attribute of one holds (a [`part`]).
    fn mark(&mut self, ps: impl IntoIterator<Item = String>) {
        self.change(ps.into_iter().map(|p| (p, false)).collect(), false);
    }

    /// Changes, by code that can run after the stop, of these places: of
    /// all in it, or (`true`) only of the object itself. `now`: attributes
    /// are read by the code that makes the change, not before.
    fn change(&mut self, places: Vec<(String, bool)>, now: bool) {
        if !self.active {
            return;
        }
        let mut todo: Vec<(String, bool, bool)> =
            places.into_iter().map(|(p, all)| (p, all, now)).collect();
        let mut seen = std::mem::take(self.followed.entry(self.by).or_default());
        while let Some(at) = todo.pop() {
            if !seen.insert(at.clone()) {
                continue;
            }
            let (place, itself, now) = at;
            if let Some((param, attr)) = parted(&place) {
                if !now {
                    let key = (param.to_owned(), attr.to_owned());
                    let by = self.by_alias.entry(key).or_insert(self.by);
                    *by = (*by).max(self.by);
                }
                self.note(param);
                let held = self.held_changes.entry(param.to_owned()).or_default();
                held.insert(attr.to_owned());
                todo.extend(self.held_in(param).map(|r| (r, false, false)));
            } else if !place.starts_with(VARIABLE) {
                self.note(&place);
                self.mutated.insert(place.clone());
                if !itself {
                    let parts = self.kept.keys();
                    let parts = parts.filter(|k| parted(k).is_some_and(|(p, _)| p == place));
                    let parts: Vec<String> = parts.cloned().collect();
                    todo.extend(
                        parts
                            .iter()
                            .flat_map(|k| self.held_in(k))
                            .map(|r| (r, false, false)),
                    );
                }
            }
            // What the function stored there changes too: `self.last = x;
            // self.last.n = 1`.
            if let Some(kept) = self.kept.get(&place) {
                todo.extend(kept.direct.iter().map(|r| (r.clone(), itself, false)));
                if !itself {
                    todo.extend(kept.inside.iter().map(|r| (r.clone(), false, false)));
                }
            }
            if !itself {
                self.deep.insert(place);
            }
        }
        self.followed.insert(self.by, seen);
    }

    /// Keeps in `place` more of what `add` puts there.
    fn keep(&mut self, place: String, add: impl FnOnce(&mut Kept)) {
        let kept = self.kept.entry(place).or_default();
        let had = kept.direct.len() + kept.inside.len();
        add(kept);
        if kept.direct.len() + kept.inside.len() > had {
            self.followed.clear();
        }
    }

    /// All the function stored in `place`.
    fn held_in(&self, place: &str) -> impl Iterator<Item = String> + use<> {
        let kept = self.kept.get(place).cloned().unwrap_or_default();
        kept.direct.into_iter().chain(kept.inside)
    }

    /// Notes whose code changes `param`.
    fn note(&mut self, param: &str) {
        if self.by >= By::Method {
            self.touched.insert(param.to_owned());
        }
        if self.by == By::Own {
            self.written.insert(param.to_owned());
        }
    }

    /// Reads with `read` what the code `by` does with parameters.
    fn done_by<T>(&mut self, by: By, read: impl FnOnce(&mut Self) -> T) -> T {
        let was = std::mem::replace(&mut self.by, by);
        let out = read(self);
        self.by = was;
        out
    }

    /// The code that gets the arguments of a call of `func`, which is not
    /// a function of the analyzed code found by name.
    fn callee_by(&mut self, func: &Expr) -> By {
        if let Expr::Attribute(a) = func
            && self.is_outside_value(&a.value)
        {
            return By::Outside;
        }
        match self.outside_function(func) {
            Some(full) if changes_given(&full) => By::Method,
            Some(_) => By::Outside,
            None => By::Own,
        }
    }

    /// The full name of `func` when a call of it surely runs outside code:
    /// it is imported from a module that is not part of the analyzed code.
    fn outside_function(&self, func: &Expr) -> Option<String> {
        let parts = dotted(func)?;
        if self.aliases.contains_key(parts[0]) || self.locals.contains(parts[0]) {
            return None;
        }
        let enums = self.env.enums();
        let full = enums.resolve(&self.module, &parts)?;
        let mut place = full.as_str();
        loop {
            if enums.modules.contains(place)
                || enums.record_def(place).is_some()
                || self.env.function(place).is_some()
            {
                return None;
            }
            match place.rsplit_once('.') {
                Some((owner, _)) => place = owner,
                None => return (place != self.module).then(|| full.clone()),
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
            self.change(vec![(part(&p, &attr), false)], true);
        } else {
            self.mark(refs);
        }
    }

    /// The object `e` gives changes itself, or something in it when `deep`.
    fn changes(&mut self, e: &Expr, deep: bool) {
        let now = self.held_root(e).is_some();
        let places = self.places(e).into_iter();
        let places = places.map(|(p, all)| (p, all && !deep)).collect();
        self.change(places, now);
        if self.root_is_constant(e) || self.roots_in_type(e) {
            self.mark_external();
        }
    }

    /// `type(x).a`: an attribute of a class not known by name.
    fn roots_in_type(&self, e: &Expr) -> bool {
        let mut cur = e;
        loop {
            match cur {
                Expr::Attribute(a) if a.attr.id.as_str() == "__class__" => return true,
                Expr::Attribute(a) => cur = &a.value,
                Expr::Subscript(s) => cur = &s.value,
                Expr::Starred(s) => cur = &s.value,
                Expr::Call(c) => {
                    return matches!(c.func.as_ref(), Expr::Name(n) if n.id.as_str() == "type");
                }
                _ => return false,
            }
        }
    }

    fn bind(&mut self, target: &Expr, refs: &BTreeSet<String>) {
        match target {
            Expr::Name(n) => {
                if self.globals.contains(n.id.as_str()) {
                    self.mark([format!("{GLOBAL_NAME}{}.{}", self.module, n.id)]);
                }
                // A container the function makes holds them.
                if self.fresh_name(target).is_some() {
                    self.stores_into(target, refs);
                } else if !refs.is_empty() {
                    let own = format!("{VARIABLE}{}", n.id);
                    let others = refs.iter().filter(|r| **r != own).cloned();
                    self.aliases
                        .entry(n.id.to_string())
                        .or_default()
                        .extend(others);
                }
            }
            Expr::Tuple(t) => t.elts.iter().for_each(|e| self.bind(e, refs)),
            Expr::List(t) => t.elts.iter().for_each(|e| self.bind(e, refs)),
            Expr::Starred(s) => self.bind(&s.value, refs),
            // `param.attr = value`: only that attribute changes.
            Expr::Attribute(at) if matches!(&*at.value, Expr::Name(n) if self.stable.contains(n.id.as_str())) => {
                if let Expr::Name(n) = &*at.value {
                    let (name, attr) = (n.id.to_string(), at.attr.id.to_string());
                    self.done_by(By::Own, |s| {
                        s.mark_attrs(&name, BTreeSet::from([attr.clone()]));
                    });
                    self.stores_as(part(&name, &attr), refs);
                }
            }
            // `Pool.instance = p`: an attribute of a class.
            Expr::Attribute(at) if self.class_named(&at.value).is_some() => {
                if let Some(class) = self.class_named(&at.value) {
                    self.mark([format!("{CLASS_ATTR}{class}.{}", at.attr.id)]);
                    self.stores_as(format!("{CLASS_HELD}{class}.{}", at.attr.id), refs);
                }
            }
            // Storing into something reachable from a parameter changes it.
            Expr::Attribute(_) | Expr::Subscript(_) => {
                if target.is_attribute_expr()
                    && let Some(full) = self.outside_function(target)
                {
                    self.mark([format!("{OUTSIDE_NAME}{full}")]);
                }
                if self.active
                    && let Some((p, attr)) = self.held_root(target)
                {
                    self.stored.entry(p).or_default().insert(attr);
                }
                if let Expr::Attribute(ast::ExprAttribute { value, .. })
                | Expr::Subscript(ast::ExprSubscript { value, .. }) = target
                {
                    self.changes(value, false);
                    self.stores_into(value, refs);
                }
            }
            _ => {}
        }
    }

    /// `place` may refer to `refs` from now on.
    fn stores_as(&mut self, place: String, refs: &BTreeSet<String>) {
        if !refs.is_empty() {
            let others = refs
                .iter()
                .filter(|r| **r != place)
                .cloned()
                .collect::<Vec<_>>();
            self.keep(place, |kept| kept.direct.extend(others));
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
    fn class_writes(&mut self, symbol: &str, kinds: &Kinds, on: Option<&str>) {
        let Some(d) = self
            .cache
            .analyze_detail(self.env, symbol, kinds, self.stack)
        else {
            return;
        };
        let marked = |w: &&String| {
            [CLASS_ATTR, CLASS_HELD, GLOBAL_NAME, OUTSIDE_NAME]
                .iter()
                .any(|kind| w.starts_with(kind))
        };
        let mut found: Vec<(String, By)> = (d.whole.iter().filter(marked))
            .map(|w| (w.clone(), d.by(w)))
            .collect();
        if let Some(class) = on
            && let Some((def, _, _)) = self.env.function(symbol)
            && let Some(first) = signature(def).0.first()
        {
            for a in d.attrs.get(first).into_iter().flatten() {
                found.push((format!("{CLASS_ATTR}{class}.{a}"), d.by(first)));
            }
            for a in d.held.get(first).into_iter().flatten() {
                found.push((format!("{CLASS_HELD}{class}.{a}"), d.by(first)));
            }
        }
        for (w, by) in found {
            self.done_by(by, |s| s.mark([w]));
        }
    }

    /// How the callee changes what it receives at `position`/`keyword`:
    /// `None` not at all, `Some(attrs)` only those attributes of it, and
    /// `Err` in any other way (or not known), with whose code does so.
    fn param_change(
        &mut self,
        symbol: &str,
        kinds: &Kinds,
        offset: usize,
        position: Option<usize>,
        keyword: Option<&str>,
    ) -> Result<Option<ParamChange>, By> {
        let Some((def, _, _)) = self.env.function(symbol) else {
            return Err(By::Own);
        };
        let (positional, kwonly, vararg, kwarg) = signature(def);
        let (param, extra) = match (position, keyword) {
            (Some(i), _) => (positional.get(i + offset).cloned(), vararg),
            (None, Some(k)) => (
                (positional.iter().chain(kwonly.iter()))
                    .find(|p| p.as_str() == k)
                    .cloned(),
                kwarg,
            ),
            _ => (None, None),
        };
        // One of `*args` or `**kwargs`: the tuple or dict is another object.
        let direct = param.is_some();
        let Some(param) = param.or(extra) else {
            return Err(By::Own);
        };
        let Some(d) = self
            .cache
            .analyze_detail(self.env, symbol, kinds, self.stack)
        else {
            return Err(By::Own);
        };
        let by = d.by(&param);
        if d.whole.contains(&param) {
            return Err(by);
        }
        let (attrs, held) = (d.attrs.get(&param), d.held.get(&param));
        if attrs.is_none() && held.is_none() {
            return Ok(None);
        }
        if !direct {
            return Err(by);
        }
        Ok(Some(ParamChange {
            attrs: attrs.cloned().unwrap_or_default(),
            held: held.cloned().unwrap_or_default(),
            by,
            stored: d.stored.get(&param).cloned().unwrap_or_default(),
            deep: (d.deep.iter())
                .filter_map(|p| parted(p).filter(|(p, _)| *p == param))
                .map(|(_, attr)| attr.to_owned())
                .collect(),
        }))
    }

    /// Record how a callee changes a stable parameter of this function.
    fn mark_change(&mut self, param: &str, change: ParamChange) {
        if self.active && !change.stored.is_empty() {
            let stored = self.stored.entry(param.to_owned()).or_default();
            stored.extend(change.stored);
        }
        self.done_by(change.by, |s| {
            s.mark_attrs(param, change.attrs);
            let held = change.held.iter();
            let held = held
                .map(|a| (part(param, a), !change.deep.contains(a)))
                .collect();
            s.change(held, true);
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
        if !attrs.is_empty() {
            let stores = self.stores.entry(param.to_owned()).or_default();
            stores.extend(attrs.iter().cloned());
        }
        if self.active && !attrs.is_empty() {
            self.note(param);
            self.attr_changes
                .entry(param.to_owned())
                .or_default()
                .extend(attrs);
        }
    }

    /// Whether a callee of the snapshot may change module state.
    fn callee_external(&mut self, symbol: &str, kinds: &Kinds) -> bool {
        match self
            .cache
            .analyze_detail(self.env, symbol, kinds, self.stack)
        {
            Some(m) => m.whole.contains(EXTERNAL),
            None => true,
        }
    }

    /// The function a call reaches, with how many leading parameters the
    /// call binds implicitly (`self`), when it is code of the snapshot.
    fn target(&mut self, func: &Expr) -> Option<(String, usize)> {
        let method = |(sym, kind): (String, &str)| match kind {
            "" | "decorated" | "classmethod" => Some((sym, 1)),
            "staticmethod" => Some((sym, 0)),
            _ => None,
        };
        // A method of an object whose class is known, which may be one that
        // derives from the class the function is in.
        if let Expr::Attribute(a) = func {
            let of = self
                .stable_name(&a.value)
                .or_else(|| match a.value.as_ref() {
                    Expr::Attribute(at) if at.value.is_name_expr() => {
                        self.held_root(&a.value).map(|(p, attr)| part(&p, &attr))
                    }
                    _ => None,
                });
            if let Some(of) = of
                && let Some(kind) = self.kinds.get(&of)
            {
                if parted(&of).is_some() {
                    self.used.insert(of.clone());
                }
                if kind.starts_with('\u{0}') {
                    return None;
                }
                return method(self.env.enums().find_method(kind, a.attr.id.as_str())?);
            }
        }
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
            // It may be an object of a class derived from this one.
            let enums = self.env.enums();
            let name = a.attr.id.as_str();
            let own = |d: &String| {
                enums
                    .record_def(d)
                    .is_some_and(|r| r.methods.contains_key(name))
            };
            if enums.derived_from(owner).iter().any(own) {
                return None;
            }
            return method(self.env.enums().find_method(owner, a.attr.id.as_str())?);
        }
        // super().method(...): the base class's method, with `self`.
        if let Expr::Attribute(a) = func
            && let Expr::Call(c) = a.value.as_ref()
            && matches!(c.func.as_ref(), Expr::Name(n) if n.id.as_str() == "super")
            && let Some(owner) = &self.owner
        {
            let base = self.env.enums().record_def(owner)?.bases.first()?.clone();
            return method(self.env.enums().find_method(&base, a.attr.id.as_str())?);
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

    /// The variable `e` names, when it holds only new containers.
    fn fresh_name(&self, e: &Expr) -> Option<String> {
        match e {
            Expr::Name(n) if self.fresh.contains(n.id.as_str()) => Some(n.id.to_string()),
            _ => None,
        }
    }

    /// Whether `e` is surely a list, dict or set.
    fn is_container(&mut self, e: &Expr) -> bool {
        if self.fresh_name(e).is_some() {
            return true;
        }
        let of = self.stable_name(e).or_else(|| match e {
            Expr::Attribute(a) => self
                .stable_name(&a.value)
                .map(|p| part(&p, a.attr.id.as_str())),
            _ => None,
        });
        let known = of.filter(|of| self.kinds.get(of).is_some_and(|k| k == CONTAINER));
        self.used
            .extend(known.iter().filter(|of| parted(of).is_some()).cloned());
        known.is_some()
    }

    fn call(&mut self, c: &ast::ExprCall) {
        if self.is_readonly_external(&c.func) {
            return;
        }
        let args: Vec<&Expr> = (c.arguments.args.iter())
            .chain(c.arguments.keywords.iter().map(|k| &k.value))
            .collect();
        // `found.append(x)`: only the container changes, and keeps `x`.
        if let Expr::Attribute(a) = c.func.as_ref()
            && self.is_container(&a.value)
        {
            let method = a.attr.id.as_str();
            let fills = FILLING.contains(&method);
            if fills || EMPTYING.contains(&method) {
                self.done_by(By::Own, |s| s.changes(&a.value, false));
            }
            if fills {
                for arg in &args {
                    let refs = self.refs(arg);
                    self.stores_into(&a.value, &refs);
                    if self.root_is_constant(arg) {
                        self.mark_external();
                    }
                }
            }
            if fills || EMPTYING.contains(&method) {
                return;
            }
        }
        let target = self.target(&c.func);
        let kinds = match &target {
            Some((sym, offset)) => self.kinds_for(c, sym, *offset),
            None => Kinds::new(),
        };
        // Calling a local function or lambda that refers to parameters.
        if let Expr::Name(n) = c.func.as_ref()
            && let Some(r) = self.aliases.get(n.id.as_str())
        {
            let r = r.clone();
            // `param(...)`: outside code when the parameter is.
            let by = match self.stable.contains(n.id.as_str()) {
                true if self.is_outside_value(&c.func) => By::Outside,
                true => By::Method,
                false => By::Own,
            };
            self.done_by(by, |s| s.mark(r));
        }
        if let Some((sym, offset)) = &target {
            self.stores_of_callee(c, sym, *offset, &kinds);
            // `self.count()` of a class method sets attributes of the class.
            if let Expr::Attribute(a) = c.func.as_ref()
                && *offset == 1
                && self.is_classmethod(sym)
                && self.class_named(&a.value).is_none()
            {
                self.changes_class_of(&a.value, sym, &kinds);
            }
        }
        if let Expr::Attribute(a) = c.func.as_ref() {
            let change = match &target {
                Some((sym, 1)) => Some(self.param_change(sym, &kinds, 0, Some(0), None)),
                _ => None,
            };
            if is_super(&a.value) {
                // super().method(...) may change `self`.
                let first = self.first.clone();
                match (first.filter(|f| self.stable.contains(f)), change) {
                    (_, Some(Ok(None))) => {}
                    (Some(p), Some(Ok(Some(change)))) => self.mark_change(&p, change),
                    (_, change) => {
                        let by = change.and_then(Result::err).unwrap_or(By::Own);
                        let r = (self.first.as_ref())
                            .and_then(|f| self.aliases.get(f))
                            .cloned();
                        self.done_by(by, |s| s.mark(r.unwrap_or_default()));
                    }
                }
            } else {
                // A method call on something reachable from a parameter.
                let recv = self.root_refs(&a.value);
                if !recv.is_empty() {
                    match (self.stable_name(&a.value), change) {
                        (_, Some(Ok(None))) => {}
                        // self.method(): how does it change `self`?
                        (Some(p), Some(Ok(Some(change)))) => self.mark_change(&p, change),
                        (_, Some(change)) => {
                            let by = match change {
                                Ok(change) => change.map_or(By::Own, |c| c.by),
                                Err(by) => by,
                            };
                            self.done_by(by, |s| s.changes(&a.value, true));
                        }
                        (_, None) if target.is_some() => self.changes(&a.value, true),
                        (_, None) if PURE_METHODS.contains(&a.attr.id.as_str()) => {}
                        // `self.items.append(x)`: the object `self.items`
                        // holds. The method of an object from outside is
                        // outside code.
                        (_, None) => {
                            let by = match self.is_outside_value(&a.value) {
                                true => By::Outside,
                                false => By::Method,
                            };
                            self.done_by(by, |s| s.changes(&a.value, true));
                        }
                    }
                }
            }
        }
        let pure = self.is_pure_builtin(&c.func) || self.only_keeps(&c.func);
        let by = match &target {
            Some(_) => By::Own,
            None => self.callee_by(&c.func),
        };
        if let Some((sym, _)) = &target {
            if self.callee_external(sym, &kinds) {
                self.mark_external();
            }
            // `Pool.get()` of a class method: its `cls` is `Pool`.
            let on = match c.func.as_ref() {
                Expr::Attribute(a) => self.class_named(&a.value),
                _ => None,
            };
            self.class_writes(sym, &kinds, on.as_deref());
        }
        // `Pool(...)` runs its `__new__` first.
        if let Some(class) = self.class_named(&c.func)
            && let Some((new, _)) = self.env.enums().find_method(&class, "__new__")
        {
            if self.callee_external(&new, &Kinds::new()) {
                self.mark_external();
            }
            self.class_writes(&new, &Kinds::new(), Some(&class));
        }
        // A method call on a module constant, or a constant passed on.
        if let Expr::Attribute(a) = c.func.as_ref()
            && !PURE_METHODS.contains(&a.attr.id.as_str())
            && self.root_is_constant(&a.value)
        {
            self.mark_external();
        }
        if !pure && by != By::Outside && args.iter().any(|a| self.root_is_constant(a)) {
            self.mark_external();
        }
        if pure {
            return;
        }
        for (i, arg) in c.arguments.args.iter().enumerate() {
            self.gives(arg, &target, &kinds, by, Some(i), None);
        }
        for k in c.arguments.keywords.iter() {
            let name = k.arg.as_ref().map(|n| n.id.to_string());
            self.gives(&k.value, &target, &kinds, by, None, name.as_deref());
        }
    }

    /// What a call does with the argument `arg`; `by` is whose code gets it
    /// when the function called is not known.
    fn gives(
        &mut self,
        arg: &Expr,
        target: &Option<(String, usize)>,
        kinds: &Kinds,
        by: By,
        position: Option<usize>,
        keyword: Option<&str>,
    ) {
        let r = self.refs(arg);
        if r.is_empty() {
            return;
        }
        let by = match target {
            Some((sym, offset)) if !arg.is_starred_expr() => {
                let change = self.param_change(sym, kinds, *offset, position, keyword);
                match (self.stable_name(arg), change) {
                    (_, Ok(None)) => return,
                    (Some(p), Ok(Some(change))) => return self.mark_change(&p, change),
                    (None, Ok(Some(change))) => change.by,
                    (_, Err(by)) => by,
                }
            }
            _ => by,
        };
        self.done_by(by, |s| s.changes_arg(arg, r));
    }

    /// The class method `symbol`, called on the object `e` gives, may set
    /// attributes of its class.
    fn changes_class_of(&mut self, e: &Expr, symbol: &str, kinds: &Kinds) {
        let of = match is_super(e) {
            true => self.first.clone(),
            false => self.stable_name(e),
        };
        // In a class method, `cls` is the class already.
        if self.on_class && of.is_some() && of == self.first {
            return;
        }
        let sets = (self
            .cache
            .analyze_detail(self.env, symbol, kinds, self.stack))
        .is_none_or(|d| {
            (self.env.function(symbol)).is_none_or(|(def, _, _)| {
                signature(def)
                    .0
                    .first()
                    .is_none_or(|first| d.attrs.contains_key(first))
            })
        });
        if !sets {
            return;
        }
        match of
            .and_then(|of| self.kinds.get(&of))
            .filter(|k| !k.starts_with('\u{0}'))
        {
            Some(class) => {
                let class = class.clone();
                self.class_writes(symbol, kinds, Some(&class));
            }
            None => self.mark_external(),
        }
    }

    /// A nested function or lambda that refers to a parameter may change it.
    fn nested(&mut self, body: impl FnOnce(&mut NestedRefs<'_>)) {
        let mut v = NestedRefs {
            aliases: &self.aliases,
            stable: &self.stable,
            locals: &self.locals,
            found: BTreeSet::new(),
        };
        body(&mut v);
        let found = v.found;
        self.mark(found);
    }
}

/// The name the pattern `p` itself binds.
fn captured(p: &ast::Pattern) -> Option<String> {
    let name = match p {
        ast::Pattern::MatchAs(m) => m.name.as_ref(),
        ast::Pattern::MatchStar(m) => m.name.as_ref(),
        ast::Pattern::MatchMapping(m) => m.rest.as_ref(),
        _ => None,
    };
    name.map(|n| n.id.to_string())
}

/// All names the pattern `p` binds.
fn captures(p: &ast::Pattern) -> BTreeSet<String> {
    struct Names(BTreeSet<String>);
    impl Visitor<'_> for Names {
        fn visit_pattern(&mut self, p: &ast::Pattern) {
            self.0.extend(captured(p));
            walk_pattern(self, p);
        }
    }
    let mut names = Names(BTreeSet::new());
    names.visit_pattern(p);
    names.0
}

/// `super()`.
fn is_super(e: &Expr) -> bool {
    matches!(e, Expr::Call(c) if matches!(c.func.as_ref(), Expr::Name(n) if n.id.as_str() == "super"))
}

/// The variables of `def` that only ever hold containers it makes.
fn fresh_containers(def: &StmtFunctionDef) -> BTreeSet<String> {
    #[derive(Default)]
    struct Bound {
        made: BTreeSet<String>,
        other: BTreeSet<String>,
    }
    fn makes(e: &Expr) -> bool {
        match e {
            Expr::List(_) | Expr::Dict(_) | Expr::Set(_) => true,
            Expr::ListComp(_) | Expr::DictComp(_) | Expr::SetComp(_) => true,
            Expr::Call(c) => {
                dotted(&c.func).is_some_and(|p| p.last().is_some_and(|n| CONTAINERS.contains(n)))
            }
            _ => false,
        }
    }
    impl Visitor<'_> for Bound {
        fn visit_stmt(&mut self, s: &Stmt) {
            let pair = match s {
                Stmt::Assign(a) => match a.targets.as_slice() {
                    [Expr::Name(n)] => Some((n, a.value.as_ref())),
                    _ => None,
                },
                Stmt::AnnAssign(a) => match (a.target.as_ref(), &a.value) {
                    (Expr::Name(n), Some(v)) => Some((n, v.as_ref())),
                    // `xs: list` binds nothing.
                    (Expr::Name(_), None) => return,
                    _ => None,
                },
                // `xs += ys` extends it.
                Stmt::AugAssign(a) if a.op == ast::Operator::Add && a.target.is_name_expr() => {
                    return self.visit_expr(&a.value);
                }
                Stmt::Global(g) => {
                    self.other.extend(g.names.iter().map(|n| n.id.to_string()));
                    None
                }
                Stmt::Nonlocal(g) => {
                    self.other.extend(g.names.iter().map(|n| n.id.to_string()));
                    None
                }
                Stmt::Import(_) | Stmt::ImportFrom(_) => {
                    let names = match s {
                        Stmt::Import(i) => &i.names,
                        Stmt::ImportFrom(i) => &i.names,
                        _ => return,
                    };
                    self.other.extend(
                        names
                            .iter()
                            .map(|a| a.asname.as_ref().unwrap_or(&a.name).id.as_str().to_owned()),
                    );
                    None
                }
                Stmt::FunctionDef(f) => {
                    self.other.insert(f.name.id.to_string());
                    None
                }
                Stmt::ClassDef(c) => {
                    self.other.insert(c.name.id.to_string());
                    None
                }
                _ => None,
            };
            match pair {
                Some((n, v)) if makes(v) => {
                    self.made.insert(n.id.to_string());
                    self.visit_expr(v);
                }
                _ => walk_stmt(self, s),
            }
        }

        fn visit_pattern(&mut self, p: &ast::Pattern) {
            self.other.extend(captured(p));
            walk_pattern(self, p);
        }

        fn visit_except_handler(&mut self, h: &ast::ExceptHandler) {
            let ast::ExceptHandler::ExceptHandler(e) = h;
            self.other.extend(e.name.iter().map(|n| n.id.to_string()));
            walk_except_handler(self, h);
        }

        fn visit_expr(&mut self, e: &Expr) {
            if let Expr::Name(n) = e
                && n.ctx != ExprContext::Load
            {
                self.other.insert(n.id.to_string());
            }
            walk_expr(self, e);
        }
    }
    let mut bound = Bound::default();
    bound.visit_body(&def.body);
    let (positional, kwonly, vararg, kwarg) = signature(def);
    let params = (positional.into_iter().chain(kwonly).chain(vararg)).chain(kwarg);
    bound.other.extend(params);
    &bound.made - &bound.other
}

struct NestedRefs<'x> {
    aliases: &'x BTreeMap<String, BTreeSet<String>>,
    /// See [`Analysis::stable`].
    stable: &'x BTreeSet<String>,
    locals: &'x BTreeSet<String>,
    found: BTreeSet<String>,
}

impl Visitor<'_> for NestedRefs<'_> {
    fn visit_expr(&mut self, e: &Expr) {
        // `self.items`: what the attribute holds.
        if let Expr::Attribute(a) = e
            && a.ctx == ExprContext::Load
            && let Expr::Name(n) = a.value.as_ref()
            && self.stable.contains(n.id.as_str())
        {
            self.found.insert(part(n.id.as_str(), a.attr.id.as_str()));
            return;
        }
        if let Expr::Name(n) = e {
            let name = n.id.as_str();
            self.found
                .extend(self.aliases.get(name).into_iter().flatten().cloned());
            if self.locals.contains(name) && !self.stable.contains(name) {
                self.found.insert(format!("{VARIABLE}{name}"));
            }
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
    /// Notes whether the variables `target` binds get a value surely from
    /// outside (`None`: another one).
    fn binds_from(&mut self, target: &Expr, value: Option<&Expr>) {
        let outside = value.is_some_and(|v| self.is_outside_value(v));
        let mut todo = vec![target];
        while let Some(t) = todo.pop() {
            match t {
                Expr::Name(n) => {
                    let of = match outside {
                        true => &mut self.from_outside,
                        false => &mut self.others,
                    };
                    of.insert(n.id.to_string());
                }
                Expr::Tuple(t) => todo.extend(&t.elts),
                Expr::List(t) => todo.extend(&t.elts),
                // A list of some of the items.
                Expr::Starred(s) => match s.value.as_ref() {
                    Expr::Name(n) => {
                        self.others.insert(n.id.to_string());
                    }
                    other => todo.push(other),
                },
                _ => {}
            }
        }
    }

    fn statement(&mut self, stmt: &Stmt) {
        match stmt {
            // A nested function is a value that refers to parameters: calling
            // it or passing it on may change them.
            Stmt::FunctionDef(f) => {
                let mut v = NestedRefs {
                    aliases: &self.aliases,
                    stable: &self.stable,
                    locals: &self.locals,
                    found: BTreeSet::new(),
                };
                v.visit_body(&f.body);
                let found = v.found;
                self.aliases
                    .entry(f.name.id.to_string())
                    .or_default()
                    .extend(found);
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
                    self.binds_from(t, Some(&a.value));
                    self.bind(t, &r);
                }
            }
            Stmt::AnnAssign(a) => {
                if let Some(v) = &a.value {
                    let r = self.refs(v);
                    self.binds_from(&a.target, Some(v));
                    self.bind(&a.target, &r);
                }
            }
            Stmt::Return(r) => {
                if let Some(v) = &r.value {
                    self.gives_back(v);
                }
            }
            Stmt::AugAssign(a) => {
                // `xs += ...` extends a list in place; `o.n += 1` stores.
                let v = self.refs(&a.value);
                match a.target.as_ref() {
                    Expr::Attribute(_) => {
                        self.bind(&a.target, &BTreeSet::new());
                        // The list the attribute holds is extended in place.
                        self.changes(&a.target, false);
                    }
                    _ => self.changes(&a.target, false),
                }
                self.stores_into(&a.target, &v);
                if let Expr::Name(_) = a.target.as_ref() {
                    self.binds_from(&a.target, None);
                    self.bind(&a.target, &v);
                }
            }
            Stmt::Match(m) => {
                let r = self.refs(&m.subject);
                for name in m.cases.iter().flat_map(|c| captures(&c.pattern)) {
                    self.others.insert(name.clone());
                    self.aliases
                        .entry(name)
                        .or_default()
                        .extend(r.iter().cloned());
                }
            }
            Stmt::For(f) => {
                let r = self.refs(&f.iter);
                self.binds_from(&f.target, Some(&f.iter));
                self.bind(&f.target, &r);
            }
            Stmt::With(w) => {
                for item in &w.items {
                    // `with self.tx():` of a function of the analyzed code
                    // with one `yield`: `call` reads what it does.
                    let manager = match &item.context_expr {
                        Expr::Call(c) => self.target(&c.func).is_some_and(|(sym, _)| {
                            (self.env.function(&sym))
                                .is_some_and(|(def, _, _)| super::eval::is_generator(&def.body))
                        }),
                        _ => false,
                    };
                    // __enter__/__exit__ may change the manager.
                    if !manager {
                        let r = self.root_refs(&item.context_expr);
                        let by = match self.is_outside_value(&item.context_expr) {
                            true => By::Outside,
                            false => By::Method,
                        };
                        self.done_by(by, |s| s.mark(r));
                    }
                    if let Some(t) = &item.optional_vars {
                        let all = self.refs(&item.context_expr);
                        self.binds_from(t, Some(&item.context_expr));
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
                self.binds_from(&n.target, Some(&n.value));
                self.bind(&n.target, &r);
            }
            Expr::Yield(y) => {
                if let Some(v) = &y.value {
                    self.gives_back(v);
                }
            }
            Expr::YieldFrom(y) => self.gives_back(&y.value),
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
                    self.binds_from(&g.target, Some(&g.iter));
                    self.bind(&g.target, &r);
                }
            }
            Expr::Attribute(a) if a.ctx == ExprContext::Del => match self.stable_name(&a.value) {
                Some(p) => self.mark_attrs(&p, BTreeSet::from([a.attr.id.to_string()])),
                None => self.changes(&a.value, false),
            },
            Expr::Subscript(s) if s.ctx == ExprContext::Del => self.changes(&s.value, false),
            _ => {}
        }
        walk_expr(self, e);
    }
}
