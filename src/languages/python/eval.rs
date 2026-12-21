//! Bounded evaluator for the simulation subset (ADR 0002, SDD §9).
//!
//! Walks the snapshot's Ruff AST; never runs target code with a host
//! runtime. Supported: local assignments (`=`, `+=`, annotated), arithmetic,
//! chained comparisons, `not`, `and`/`or`, conditional expressions,
//! `if/elif/else`, `return`, `raise` of a named exception, calls to
//! functions in the snapshot (positional, keyword, literal defaults),
//! the builtins in [`SIMULATED_CALLS`], str values, Enum members and module
//! constants (resolved through imports, see `enums`), lists, tuples, dicts,
//! `for`/`while` loops and comprehensions, `is` and `in`, and stubs for any
//! callee symbol.
//!
//! Unknown values do not stop evaluation: independent values stay valid,
//! and a value that depends on an unknown is unknown. A control decision
//! on an unknown value (an `if` test, a short-circuit, a conditional
//! expression) or an unsupported statement stops the current function,
//! whose result becomes unknown; the function is marked blocked, so its
//! unvisited nodes are UNKNOWN rather than NOT_EXECUTED.
//!
//! Every observed value is recorded under the flow node id of ADR 0003.

use crate::languages::python::watch::Tracked;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::RwLock;

use ruff_python_ast::{self as ast, AnyNodeRef, Expr, Number, Operator, Stmt, UnaryOp};
use ruff_text_size::{Ranged, TextRange};

mod asyncprim;
mod iobuf;
mod matching;
mod pathlib;
mod re_calls;
mod signature;
mod stdlib;
pub use re_calls::RE_CALLS;
pub use stdlib::{COLLECTION_CALLS, PURE_STDLIB_CALLS};

use super::ParsedModule;
use super::enums::{EnumIndex, dotted};
use super::paths::find_path;
use super::value::{self, BinOp, CmpOp, Flow, Value, as_str};
use super::watch;
use crate::analysis::value::FlowGraph;
use crate::model::NodeKind;

/// What the evaluator needs from a snapshot: a full analysis
/// (`PythonSnapshot`) or a slice bundle embedded in a report (`SimBundle`).
pub trait SimEnv {
    /// Id prefix of the snapshot (ADR 0003): `b` or `h`.
    fn prefix(&self) -> &'static str;
    fn function(
        &self,
        symbol: &str,
    ) -> Option<(&ast::StmtFunctionDef, AnyNodeRef<'_>, &ParsedModule)>;
    fn is_method(&self, symbol: &str) -> bool;
    fn call_targets(&self, callsite: &str) -> Option<&Vec<String>>;
    fn flow(&self) -> &FlowGraph;
    fn enums(&self) -> &EnumIndex;
    /// Module that defines a function symbol.
    fn module_of(&self, symbol: &str) -> Option<&str>;
    /// A parsed module by dotted name.
    fn parsed_module(&self, name: &str) -> Option<&ParsedModule>;
    /// What runs on this snapshot found out about the code alone, kept for
    /// the next runs.
    fn mutations(&self) -> Option<&super::mutation::SharedMutations> {
        None
    }
    fn module_bindings(&self) -> Option<&ModuleBindings> {
        None
    }
    fn lookups(&self) -> Option<&SharedLookups> {
        None
    }
}

/// What runs on one snapshot look up about its code alone, kept for the
/// next runs: the paths of nodes (`Interp::path`) and the names re-exports
/// lead to (`Interp::resolve_dotted`). Each run found them again, a third
/// of the time Explore took on some repositories.
#[derive(Default)]
pub struct SharedLookups {
    paths: RwLock<HashMap<(String, u32, u32, u8), String>>,
    names: RwLock<HashMap<String, String>>,
}

/// Names each module binds (`module_bindings`), by module path, for the
/// runs on one snapshot.
pub type ModuleBindings =
    std::sync::Mutex<HashMap<String, Option<std::sync::Arc<std::collections::HashSet<String>>>>>;

/// Builtins and methods the evaluator computes itself (never stubbed by
/// exploration or suggested as stubs in the report).
pub const SIMULATED_CALLS: &[&str] = &[
    "<builtin>.min",
    "<builtin>.max",
    "<builtin>.abs",
    "<builtin>.len",
    "<builtin>.str",
    "<builtin>.int",
    "<builtin>.float",
    "<builtin>.bool",
    "<builtin>.round",
    "<builtin>.isinstance",
    "<builtin>.type",
    "<builtin>.getattr",
    "<builtin>.next",
    "<builtin>.iter",
    "<builtin>.set",
    "<builtin>.frozenset",
    "<builtin>.issubclass",
    "<builtin>.setattr",
    "<builtin>.hasattr",
    "<builtin>.callable",
    "<builtin>.repr",
    "<builtin>.slice",
    "<builtin>.filter",
    "<builtin>.map",
    "<builtin>.reversed",
    "<builtin>.print",
    "<builtin>.format",
    "<builtin>.divmod",
    "<builtin>.sum",
    "<builtin>.any",
    "<builtin>.all",
    "<builtin>.sorted",
    "<builtin>.list",
    "<builtin>.tuple",
    "<builtin>.dict",
    "<builtin>.range",
    "<builtin>.enumerate",
    "<builtin>.zip",
    "<builtin>.hex",
    "<builtin>.pow",
    "<builtin>.oct",
    "<builtin>.bin",
    "<builtin>.chr",
    "<builtin>.ord",
    "<builtin>.str.lower",
    "<builtin>.str.upper",
    "<builtin>.str.strip",
    "<builtin>.str.lstrip",
    "<builtin>.str.rstrip",
    "<builtin>.str.startswith",
    "<builtin>.str.endswith",
    "<builtin>.str.split",
    "<builtin>.str.replace",
    "<builtin>.str.join",
    "<builtin>.str.find",
    "<builtin>.str.rfind",
    "<builtin>.str.index",
    "<builtin>.str.rindex",
    "<builtin>.str.count",
    "<builtin>.str.partition",
    "<builtin>.str.rpartition",
    "<builtin>.str.isdigit",
    "<builtin>.str.isalpha",
    "<builtin>.str.isalnum",
    "<builtin>.str.isspace",
    "<builtin>.str.islower",
    "<builtin>.str.isupper",
    "<builtin>.str.isdecimal",
    "<builtin>.str.isnumeric",
    "<builtin>.str.capitalize",
    "<builtin>.str.title",
    "<builtin>.str.swapcase",
    "<builtin>.str.removeprefix",
    "<builtin>.str.removesuffix",
    "<builtin>.str.zfill",
    "<builtin>.str.ljust",
    "<builtin>.str.rjust",
    "<builtin>.str.center",
    "<builtin>.str.rsplit",
    "<builtin>.str.splitlines",
    "<builtin>.list.append",
    "<builtin>.list.extend",
    "<builtin>.list.insert",
    "<builtin>.list.pop",
    "<builtin>.list.index",
    "<builtin>.list.count",
    "<builtin>.list.copy",
    "<builtin>.dict.get",
    "<builtin>.dict.keys",
    "<builtin>.dict.values",
    "<builtin>.dict.items",
    "<builtin>.dict.pop",
    "<builtin>.dict.setdefault",
    "<builtin>.dict.update",
    "<builtin>.dict.copy",
];

/// `None` is an unknown value.
pub type Val = Option<Value>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provenance {
    Input,
    Default,
    Stub,
    Computed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CellStatus {
    Value,
    Unknown,
    Error,
}

#[derive(Clone, Debug)]
pub struct Cell {
    pub id: String,
    pub function: String,
    pub kind: NodeKind,
    pub label: String,
    pub status: CellStatus,
    pub value: Val,
    pub reason: Option<String>,
    pub provenance: Provenance,
    /// 1-based: the n-th time this node produced a value in the run.
    pub occurrence: u32,
}

#[derive(Clone, Debug)]
pub struct StubCall {
    pub callsite: String,
    pub callee: String,
    pub args: Vec<Val>,
}

pub enum Abort {
    Raise { exc: String, msg: String },
    Budget(String),
}

pub struct Limits {
    pub max_steps: u64,
    pub max_depth: usize,
}

pub struct RunResult {
    pub result: Result<Val, Abort>,
    pub result_reason: Option<String>,
    pub cells: Vec<Cell>,
    pub stub_calls: Vec<StubCall>,
    /// The number of cells recorded when the run first took a value it
    /// was given for something outside the analyzed code (a stub's value
    /// or a question's answer); `None` when it took none. The cells
    /// before it hold only what the inputs and the code decide.
    pub assumed_at: Option<usize>,
    /// Function symbol -> blocked in at least one invocation.
    pub entered: BTreeMap<String, bool>,
    pub notes: std::collections::BTreeSet<String>,
    /// Functions whose call produced an unknown result: a stub for one of
    /// them lets the run go on.
    pub unknown_calls: Vec<String>,
    /// Questions answered from the stubs (`?bool(resp.ok)`), each with the
    /// values from outside it is about.
    pub questions: Vec<(String, Vec<String>)>,
    /// What those questions mean, where it is plain (see
    /// [`crate::model::QuestionFact`]).
    pub facts: Vec<crate::model::QuestionFact>,
    /// The values from outside the analyzed code in the order the run got
    /// them (results of outside calls, attributes and items read from
    /// them); `None` when there were more than the run keeps.
    pub external_log: Option<Vec<Value>>,
    /// Evaluation steps the run took.
    pub steps: u64,
    /// `repr()` of the result when it holds objects whose repr the
    /// evaluator computes (a custom `__repr__`, an exception class).
    pub result_repr: Option<String>,
    /// The objects built for `{"new": ...}` inputs, by parameter, and a
    /// copy of each as the run started (`None`: its state was not known
    /// then): what the entry leaves in them (`self` after a method) is
    /// compared too.
    pub built: Vec<(String, Value, Option<Value>)>,
}

type R<T> = Result<T, Abort>;

/// How a block ended.
enum Ctl {
    Normal,
    Return(Val),
    Blocked(String),
    Break,
    Continue,
}

/// What a comprehension produces.
enum CompKind<'e> {
    List(&'e Expr),
    /// Items for a consumer whose result does not depend on their order
    /// (a set comprehension, `sorted(...)`, `min(...)`): sets may be iterated.
    Unordered(&'e Expr),
    Dict(&'e Expr, &'e Expr),
    /// `any(...)` (false) or `all(...)` (true) over a generator: lazy.
    AnyAll(&'e Expr, bool),
    /// `next(...)` over a generator: its first item, read lazily.
    First(&'e Expr),
}

/// How a comprehension ended.
enum CompEnd {
    Done,
    /// any/all decided early.
    Decided(bool),
    Unknown(String),
}

struct Frame<'a> {
    symbol: String,
    root: AnyNodeRef<'a>,
    module: &'a ParsedModule,
    module_name: String,
    /// Names assigned anywhere in the function (Python makes them local).
    locals: std::collections::HashSet<String>,
    /// Names bound by `import` statements inside the function.
    imports: HashMap<String, String>,
    /// The exception an `except` block is handling (for a bare `raise`).
    handling: Option<(String, String)>,
    env: HashMap<String, Val>,
    blocked: Option<String>,
    /// The statement being run (the innermost one when the frame stops).
    current_stmt: Option<TextRange>,
    /// Names the function declares `global`: they live in the module.
    globals: std::collections::HashSet<String>,
    /// Variables shared with nested functions (closure cells), by name.
    cells: HashMap<String, usize>,
    /// A generator function's yielded items so far.
    yields: Option<Vec<Value>>,
    /// The laziness check of the generator this frame runs ahead of time.
    watch: Option<u64>,
    /// The `with` statement this `@contextmanager` generator serves.
    cm: Option<usize>,
}

/// The `with` statement of a `@contextmanager` generator being run: its
/// body runs where the generator yields.
struct CmHook<'s> {
    /// The frame of the code with the `with` statement, moved here while
    /// the generator runs.
    frame: Frame<'s>,
    /// The items of the `with` statement after this one, then its body.
    rest: &'s [ast::WithItem],
    body: &'s [Stmt],
    target: Option<&'s Expr>,
    depth: usize,
    /// How the body ended, once it ran.
    outcome: Option<R<Ctl>>,
    /// The value the generator yielded.
    yielded: Option<Val>,
}

/// Nested items (see [`value::measure`]) the trace of one run records;
/// numbers, short strings and other scalars are not counted.
pub const TRACE_ITEMS: usize = 100_000;
/// Most nested items of one recorded value.
pub const TRACE_VALUE_ITEMS: usize = 20_000;
/// Most nested items of a result.
pub const RESULT_ITEMS: usize = 100_000;

/// Values the trace records without counting them.
fn trace_free(v: &Value) -> bool {
    match v {
        Value::None
        | Value::Bool(_)
        | Value::Int(_)
        | Value::Float(_)
        | Value::Enum(_)
        | Value::Range(..)
        | Value::Class(_)
        | Value::Module(_)
        | Value::Decimal(_)
        | Value::Date(_)
        | Value::DateTime(_)
        | Value::TimeDelta(_) => true,
        Value::Str(s) => s.len() <= 64,
        _ => false,
    }
}

pub struct Interp<'s> {
    snap: &'s dyn SimEnv,
    /// Inputs to call what the entry returns with, one call after another
    /// (see [`Interp::then_call`]).
    then_calls: Vec<Vec<(String, Value)>>,
    stubs: &'s HashMap<String, Value>,
    limits: Limits,
    steps: u64,
    /// What is left of [`TRACE_ITEMS`].
    trace_left: usize,
    /// Keep a copy of every recorded value (see [`Interp::statuses_only`]).
    trace_values: bool,
    cells: Vec<Cell>,
    stub_calls: Vec<StubCall>,
    /// See [`RunResult::assumed_at`].
    assumed_at: Option<usize>,
    entered: BTreeMap<String, bool>,
    occurrences: HashMap<String, u32>,
    /// Why the most recent unknown value is unknown.
    reason: Option<String>,
    path_cache: HashMap<(String, u32, u32, u8), String>,
    /// Assumptions the run relied on (for example untranslated gettext).
    notes: std::collections::BTreeSet<String>,
    /// The next `invoke` calls the `def` itself (not its decorated form).
    raw_next: bool,
    /// The entry a scenario calls next: decorators outside the analyzed
    /// code that it cannot apply are left out for it.
    entry_next: Option<String>,
    /// Closure variables for the next `invoke`.
    pending_capture: Option<Vec<(String, Val)>>,
    /// Call depth of the function being evaluated (for dunder calls).
    depth_now: usize,
    /// Functions whose call produced an unknown result (stub candidates).
    unknown_calls: Vec<String>,
    /// How often each origin outside the analyzed code was called.
    external_calls: HashMap<String, u32>,
    /// Values from outside the analyzed code that are `pathlib` paths, by
    /// their class: see [`PathInfo`].
    paths: HashMap<String, PathInfo>,
    /// Callees outside the analyzed code that returned an external value.
    external_origins: Vec<String>,
    /// Names from outside the analyzed code read in this run: one value per name.
    external_names: HashMap<String, Value>,
    /// See [`RunResult::external_log`].
    external_log: Vec<Value>,
    /// What objects of the analyzed code inherit from a base class outside
    /// it, by object and attribute: every read gives the same value. The
    /// object is kept so that its address stays its own.
    inherited: HashMap<(usize, String), (std::rc::Rc<value::Object>, Value)>,
    /// The objects that decorators made of functions (`@lazy def name`,
    /// where `lazy` is a class), by function: Python decorates once, so
    /// the object keeps its state for the whole run.
    decorated_objects: HashMap<String, Value>,
    /// Short names of the classes with a base class outside the analyzed
    /// code (built on first use).
    outside_based: Option<std::collections::HashSet<String>>,
    external_log_full: bool,
    /// The objects `id()` was asked about, in order: the number of each.
    ids: Vec<Value>,
    /// Questions about external values no stub answered (`?bool(x.ok)`).
    questions: Vec<String>,
    /// The questions asked of each family (see `external_compare`): a
    /// family becomes a question of its own once two of its members are
    /// asked.
    family_members: HashMap<String, Vec<String>>,
    /// See [`RunResult::questions`].
    answered: Vec<(String, Vec<String>)>,
    /// See [`RunResult::facts`].
    facts: Vec<crate::model::QuestionFact>,
    /// Values from outside that an answer made equal to a plain value
    /// (`x == 200` answered yes), by question label: later questions about
    /// them follow from it, so one run never holds answers that cannot fit.
    known_equal: HashMap<String, crate::model::Lit>,
    /// The function that just returned stopped at an unknown construct.
    frame_blocked: bool,
    /// One entry per call being evaluated: whether its result is consumed
    /// whole right away (`list(gen())`), so a generator it creates may run
    /// now without reordering side effects.
    consume_stack: Vec<bool>,
    /// The argument of a whole-consuming call, about to be evaluated.
    consumed_whole: Option<TextRange>,
    /// The last call's result came from a stub.
    last_call_stubbed: bool,
    /// Where the last invoked function stopped, when it did.
    frame_stop: Option<TextRange>,
    /// The exception the analyzed code raised last (type, message) and,
    /// when it is known, the exception object a handler binds.
    user_raise: Option<(String, String, Option<Value>)>,
    /// Which parameters each function may change in place.
    mutation: super::mutation::MutationCache,
    /// The last invoked function returned an unknown result without being
    /// able to change state its caller reads.
    contained_unknown: bool,
    /// Calls of functions that returned an unknown result and may have
    /// changed state their caller reads (a count).
    uncontained_invokes: u64,
    /// `with` statements of `@contextmanager` generators being run.
    cm_hooks: Vec<Option<CmHook<'s>>>,
    /// Managers made by calling a `@contextmanager` function outside a
    /// `with` statement: the function and its arguments, taken when a
    /// `with` enters the manager.
    deferred_cms: Vec<Option<DeferredCm>>,
    /// The hook the next generator call runs with.
    cm_pending: Option<usize>,
    /// The last stopped `__init__` may only have set attributes of its
    /// object from the stop on (they were made unknown).
    init_kept: bool,
    /// Module-level state of this run: names rebound with `global` and
    /// module-level objects, by full symbol.
    module_state: HashMap<String, Val>,
    /// Objects defaults made by calling a class (`highlighter=
    /// ReprHighlighter()`), by `function(parameter)`: made once, as the
    /// `def` does.
    call_defaults: HashMap<String, Val>,
    /// Why a module name computed from its expression is unknown.
    module_reasons: HashMap<String, String>,
    /// Module names whose expression is being computed (cycle guard).
    module_init: std::collections::HashSet<String>,
    /// Above 0 while code that runs at import time is computed (a
    /// module-level `cfg = load_config()`, a class-level name, a default
    /// made by a call): its cells and the functions it enters belong to
    /// the import, not to the run's own branches.
    importing: u32,
    /// Set while the iterable of a `for` that is a display with `*xs`
    /// (`for d in (here, *here.parents)`) is computed: a value from
    /// outside spreads there as iteration follows it.
    loop_spread: bool,
    /// Names each module binds at its top level (None: it may bind names
    /// dynamically), by module path.
    module_names: HashMap<String, Option<std::sync::Arc<std::collections::HashSet<String>>>>,
    /// Closure cells of this run.
    cell_store: Vec<Val>,
    /// Whether each cell was ever assigned (an unknown value is still bound).
    cell_bound: Vec<bool>,
    /// The next `async def` call runs its body (it is being awaited).
    run_coroutine: bool,
    /// The first reason in the run that a value is unknown which is not a
    /// consequence of an earlier unknown value.
    first_cause: Option<String>,
    /// A nested function whose enclosing call is being run to get its
    /// closure (see `enclosing_scope`), and the closure once its `def` ran.
    capture_def: Option<String>,
    captured_def: Option<Vec<(String, Val)>>,
    /// A generator expression passed to a consumer the simulation does not
    /// know: it is read ahead, and a raise while reading ahead makes the
    /// value unknown, since the consumer may stop before that item.
    read_ahead: Option<TextRange>,
}

/// A `@contextmanager` function and the arguments it was called with.
type DeferredCm = (String, Vec<Val>, Vec<(String, Val)>);

/// The class of a manager made by calling a `@contextmanager` function.
const DEFERRED_CM: &str = "contextlib._GeneratorContextManager";

fn literal(expr: &Expr) -> Option<Value> {
    match expr {
        Expr::NumberLiteral(n) => match &n.value {
            Number::Int(i) => i.as_i64().map(Value::Int),
            Number::Float(f) => Some(Value::Float(*f)),
            Number::Complex { .. } => None,
        },
        Expr::BooleanLiteral(b) => Some(Value::Bool(b.value)),
        Expr::NoneLiteral(_) => Some(Value::None),
        Expr::StringLiteral(s) => Some(Value::str(s.value.to_str())),
        Expr::BytesLiteral(b) => Some(Value::Bytes(b.value.bytes().collect())),
        Expr::UnaryOp(u) if u.op == UnaryOp::USub => match literal(&u.operand)? {
            Value::Int(i) => i.checked_neg().map(Value::Int),
            Value::Float(f) => Some(Value::Float(-f)),
            _ => None,
        },
        _ => None,
    }
}

/// A parameter default that can be reproduced without running module code.
pub fn literal_default(expr: &Expr) -> Option<Value> {
    literal(expr)
}

impl<'s> Interp<'s> {
    /// For an entry defined directly in a module-level function, run that
    /// function until the entry's `def` (parameters at their literal
    /// defaults, or values from outside) and give the closure it made.
    /// `None` when the entry is not such a function.
    fn enclosing_scope(&mut self, entry: &str) -> Option<Result<Vec<(String, Val)>, String>> {
        let (owner, name) = entry.rsplit_once('.')?;
        let (def, _, _) = self.snap.function(owner)?;
        if self.snap.is_method(owner) || self.snap.is_method(entry) {
            return None;
        }
        // Only one level: the owner itself is not nested.
        if owner
            .rsplit_once('.')
            .is_some_and(|(o, _)| self.snap.function(o).is_some())
        {
            return None;
        }
        let p = &def.parameters;
        let mut params = Vec::new();
        for pd in p
            .posonlyargs
            .iter()
            .chain(p.args.iter())
            .chain(p.kwonlyargs.iter())
        {
            let pname = pd.parameter.name.id.to_string();
            let v = match pd.default.as_deref().and_then(literal) {
                Some(v) => v,
                None => match self.default_instance(owner, pd.parameter.annotation.as_deref()) {
                    Some(v) => v,
                    None => value::synthesized_object(&pname, Vec::new()),
                },
            };
            params.push((pname, Some(v), Provenance::Default, None));
        }
        let saved = (self.reason.take(), self.first_cause.take());
        self.capture_def = Some(entry.to_owned());
        // The function itself, not what its decorators made of it.
        self.raw_next = true;
        self.run_coroutine = def.is_async;
        let ran = self.invoke(owner, Binding::Named(params), 0);
        self.run_coroutine = false;
        self.capture_def = None;
        (self.reason, self.first_cause) = saved;
        if let Some(captured) = self.captured_def.take() {
            return Some(Ok(captured));
        }
        let why = match ran {
            Err(Abort::Raise { exc, msg }) => format!("raised {exc}: {msg}"),
            Err(Abort::Budget(m)) => m,
            _ => "did not run it".into(),
        };
        Some(Err(format!(
            "{entry} is defined inside {owner}, which stopped before defining {name} ({why})"
        )))
    }

    /// Call `f`, a value the entry returned, with inputs by parameter name:
    /// parameters that can only be passed by position, and all of them
    /// when `*args` is given, go by position; `**kwargs` given as a dict
    /// spreads into keywords; the rest go by keyword, so that a missing or
    /// unexpected input raises the TypeError the call would.
    fn call_returned(&mut self, f: &Value, inputs: Vec<(String, Value)>) -> R<Val> {
        let mut inputs: Vec<(String, Value)> = inputs;
        for (name, v) in inputs.iter_mut() {
            if let Value::New(n) = v {
                let kwargs = n
                    .args
                    .iter()
                    .map(|(k, x)| (k.clone(), Some(x.clone())))
                    .collect();
                match self.construct(&n.class, Vec::new(), kwargs, 0)? {
                    Some(obj) => *v = obj,
                    None => {
                        return Ok(self.unknown(format!(
                            "input '{name}' of the returned function cannot be built"
                        )));
                    }
                }
            }
        }
        let mut take = |name: &str| -> Option<Value> {
            let i = inputs.iter().position(|(n, _)| n == name)?;
            Some(inputs.remove(i).1)
        };
        let def = match f {
            Value::Func(func)
                if func.lambda.is_none() && !func.symbol.starts_with("<builtin>.") =>
            {
                self.snap.function(&func.symbol).map(|(d, _, _)| (d, func))
            }
            _ => None,
        };
        let mut args: Vec<Val> = Vec::new();
        let mut kwargs: Vec<(String, Val)> = Vec::new();
        if let Some((def, func)) = def {
            let p = &def.parameters;
            // `self` of a bound method and arguments `functools.partial`
            // bound come first.
            let skip = usize::from(func.bound.is_some()) + func.partial.len();
            let positional: Vec<&ast::ParameterWithDefault> = p
                .posonlyargs
                .iter()
                .chain(p.args.iter())
                .skip(skip)
                .collect();
            let posonly = p.posonlyargs.len().saturating_sub(skip);
            let spread = p.vararg.as_ref().and_then(|a| take(a.name.id.as_str()));
            for (i, pd) in positional.iter().enumerate() {
                let name = pd.parameter.name.id.as_str();
                if i < posonly || spread.is_some() {
                    match take(name).or_else(|| pd.default.as_deref().and_then(literal)) {
                        Some(v) => args.push(Some(v)),
                        None => break,
                    }
                } else if let Some(v) = take(name) {
                    kwargs.push((name.to_owned(), Some(v)));
                }
            }
            match spread {
                Some(Value::List(l)) => args.extend(l.borrow().iter().cloned().map(Some)),
                Some(Value::Tuple(t)) => args.extend(t.iter().cloned().map(Some)),
                Some(_) => {
                    return Ok(self.unknown(
                        "an input for *args of the returned function must be a list or tuple",
                    ));
                }
                None => {}
            }
            if let Some(kw) = &p.kwarg
                && let Some(Value::Dict(d)) = take(kw.name.id.as_str())
            {
                for (k, v) in d.borrow().iter() {
                    match k {
                        Value::Str(k) => kwargs.push((k.to_string(), Some(v.clone()))),
                        _ => {
                            return Ok(self.unknown("keys of an input for **kwargs must be str"));
                        }
                    }
                }
            }
        }
        kwargs.extend(inputs.into_iter().map(|(n, v)| (n, Some(v))));
        self.call_value(f, args, kwargs, 0)
    }

    /// An object of the analyzed class a parameter of `function` is
    /// annotated with, made by calling the class with no arguments
    /// (`build_tools(ctx: AdvisorContext)` gets `AdvisorContext()`), when
    /// that runs to the end.
    fn default_instance(&mut self, function: &str, annotation: Option<&Expr>) -> Option<Value> {
        let parts = dotted(annotation?)?;
        let module = self.snap.module_of(function)?.to_owned();
        let full = self.snap.enums().resolve(&module, &parts)?;
        let record = self.snap.enums().record_def(&full)?;
        if record.exception_base.is_some() || self.enum_class(&Value::Class(full.as_str().into())) {
            return None;
        }
        let saved = (self.reason.take(), self.first_cause.take());
        let made = self.call_value(
            &Value::Class(full.as_str().into()),
            Vec::new(),
            Vec::new(),
            1,
        );
        (self.reason, self.first_cause) = saved;
        match made {
            Ok(Some(v @ Value::Object(_))) if !value::holds_unknown_attr(&v) => Some(v),
            _ => None,
        }
    }

    /// `zip(..., strict=True)` over known sequences: the ValueError Python
    /// raises in the first round where one of them has run out.
    fn zip_strict(&mut self, args: &[Value]) -> Option<Abort> {
        let mut lens = Vec::new();
        for a in args {
            lens.push(self.iterate(a).ok()?.len());
        }
        let m = *lens.iter().min()?;
        let plural = |i: usize| {
            if i == 1 {
                " 1".to_owned()
            } else {
                format!("s 1-{i}")
            }
        };
        let msg = match lens.iter().position(|&n| n == m)? {
            0 => {
                let i = lens.iter().position(|&n| n > m)?;
                format!(
                    "zip() argument {} is longer than argument{}",
                    i + 1,
                    plural(i)
                )
            }
            i => format!(
                "zip() argument {} is shorter than argument{}",
                i + 1,
                plural(i)
            ),
        };
        Some(Abort::Raise {
            exc: "ValueError".into(),
            msg,
        })
    }

    /// A function whose body only raises, passes or is `...` (after a
    /// docstring): an interface a subclass from elsewhere fills in
    /// (`raise NotImplementedError`). Run on a value that is not known to
    /// be an instance of its class, it gives an error real callers never
    /// see.
    fn placeholder_function(&self, symbol: &str) -> bool {
        let Some((def, _, _)) = self.snap.function(symbol) else {
            return false;
        };
        let body: Vec<&Stmt> = def
            .body
            .iter()
            .filter(|st| {
                !matches!(st, Stmt::Expr(e) if matches!(e.value.as_ref(), Expr::StringLiteral(_)))
            })
            .collect();
        !body.is_empty()
            && body.iter().all(|st| match st {
                Stmt::Raise(_) | Stmt::Pass(_) => true,
                Stmt::Expr(e) => matches!(e.value.as_ref(), Expr::EllipsisLiteral(_)),
                _ => false,
            })
    }

    /// The method `name` resolves to on the analyzed class(es) whose name
    /// is `label`, when they all agree (`None` for no such class).
    fn synthesized_method(&self, label: &str, name: &str) -> Option<String> {
        let enums = self.snap.enums();
        let mut found: Option<String> = None;
        for class in enums
            .records
            .keys()
            .filter(|c| c.rsplit('.').next() == Some(label))
        {
            let symbol = enums.find_method(class, name)?.0;
            if found.as_ref().is_some_and(|f| *f != symbol) {
                return None;
            }
            found = Some(symbol);
        }
        found
    }

    /// The class of the analyzed code that an attribute of an input Explore
    /// made up stands for, by the annotations along its label
    /// (`ReiseRequest.origin_station`, with `origin_station:
    /// StationSelection | None` in the body of the one class named
    /// `ReiseRequest`): `None` unless each step declares exactly one class.
    fn declared_class(&self, label: &str) -> Option<String> {
        let enums = self.snap.enums();
        let plain = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || c == '_');
        let mut parts = label.split('.');
        let first = parts.next().filter(|s| plain(s))?;
        let mut named = enums
            .records
            .keys()
            .filter(|c| c.rsplit('.').next() == Some(first));
        let mut class = named.next()?.clone();
        if named.next().is_some() {
            return None;
        }
        let mut steps = 0;
        for attr in parts {
            if !plain(attr) {
                return None;
            }
            class = self.declared_attr_class(&class, attr)?;
            steps += 1;
        }
        (steps > 0).then_some(class)
    }

    /// The one class of the analyzed code that `class` (or a base) declares
    /// for its attribute `attr` (`X`, `X | None`, `Optional[X]`).
    fn declared_attr_class(&self, class: &str, attr: &str) -> Option<String> {
        let enums = self.snap.enums();
        let rec = enums.record_def(class)?;
        for c in std::iter::once(class).chain(rec.bases.iter().map(String::as_str)) {
            let Some(r) = enums.record_def(c) else {
                continue;
            };
            let Some(text) = r.annotations.get(attr).or_else(|| {
                r.fields
                    .iter()
                    .find(|f| f.name == attr)
                    .and_then(|f| f.annotation.as_ref())
            }) else {
                continue;
            };
            let parsed = super::nesting::parse_expression(text)?;
            let mut found = Vec::new();
            fn walk(enums: &EnumIndex, module: &str, e: &Expr, found: &mut Vec<String>) -> bool {
                match e {
                    Expr::NoneLiteral(_) => true,
                    Expr::BinOp(b) if b.op == Operator::BitOr => {
                        walk(enums, module, &b.left, found) && walk(enums, module, &b.right, found)
                    }
                    Expr::Subscript(s) => {
                        let Some(name) = dotted(&s.value).and_then(|p| enums.resolve(module, &p))
                        else {
                            return false;
                        };
                        if name != "typing.Optional" && name != "typing.Union" {
                            return false;
                        }
                        match &*s.slice {
                            Expr::Tuple(t) => t.elts.iter().all(|x| walk(enums, module, x, found)),
                            x => walk(enums, module, x, found),
                        }
                    }
                    Expr::Name(_) | Expr::Attribute(_) => {
                        match dotted(e).and_then(|p| enums.resolve(module, &p)) {
                            Some(full) if enums.records.contains_key(&full) => {
                                if !found.contains(&full) {
                                    found.push(full);
                                }
                                true
                            }
                            _ => false,
                        }
                    }
                    _ => false,
                }
            }
            if !walk(enums, &r.module, parsed.expr(), &mut found) || found.len() != 1 {
                return None;
            }
            return found.pop();
        }
        None
    }

    /// Bind a local name, also in its closure cell when nested functions
    /// share it.
    fn bind_local(&mut self, f: &mut Frame<'s>, name: &str, v: Val) {
        if let Some(&id) = f.cells.get(name) {
            if let Some(slot) = self.cell_store.get_mut(id) {
                *slot = v.clone();
            }
            if let Some(b) = self.cell_bound.get_mut(id) {
                *b = true;
            }
        }
        f.env.insert(name.to_owned(), v);
    }

    /// Names the function imported in its own body (`from x import Y`)
    /// that a nested function reads: bound to their values, so that the
    /// closure's cell holds them as Python's does (django-extensions'
    /// `run_jupyterlab` read `LabApp` as an unbound free variable). Reading
    /// them here records no unknown reason: the nested function may never
    /// run.
    fn bind_imported(
        &mut self,
        f: &mut Frame<'s>,
        free: &std::collections::HashSet<String>,
        depth: usize,
    ) {
        let mut names: Vec<&String> = free
            .iter()
            .filter(|n| {
                f.imports.contains_key(n.as_str())
                    && f.locals.contains(n.as_str())
                    && !f.env.contains_key(n.as_str())
                    && !f.cells.contains_key(n.as_str())
            })
            .collect();
        names.sort();
        for name in names {
            let expr = Expr::Name(ast::ExprName {
                node_index: ast::AtomicNodeIndex::default(),
                range: TextRange::default(),
                id: ast::name::Name::new(name),
                ctx: ast::ExprContext::Load,
            });
            let reason = self.reason.clone();
            let v = self.eval(f, &expr, depth);
            self.reason = reason;
            if let Ok(v) = v {
                f.env.insert(name.clone(), v);
            }
        }
    }

    /// Make the outer variables in `free` closure cells of `f` and pass
    /// their ids to the nested function being created.
    fn share_cells(
        &mut self,
        f: &mut Frame<'s>,
        free: &std::collections::HashSet<String>,
        captured: &mut Vec<(String, Val)>,
    ) {
        for name in free {
            let defined = f.cells.contains_key(name)
                || f.env.contains_key(name)
                || (f.locals.contains(name) && !f.globals.contains(name));
            if !defined {
                continue;
            }
            let id = match f.cells.get(name) {
                Some(id) => *id,
                None => {
                    let id = self.cell_store.len();
                    self.cell_store.push(f.env.get(name).cloned().flatten());
                    self.cell_bound.push(f.env.contains_key(name));
                    f.cells.insert(name.clone(), id);
                    id
                }
            };
            captured.push((format!("{CELL_KEY}{name}"), Some(Value::Int(id as i64))));
        }
    }

    /// A module-level value that is not a constant: a name rebound with
    /// `global` (from its initial value) or a module-level object (built
    /// once per run). `None` when the symbol is neither.
    fn module_value(&mut self, full: &str, depth: usize) -> R<Option<Val>> {
        self.importing += 1;
        let r = self.module_value_at_import(full, depth);
        self.importing -= 1;
        r
    }

    fn module_value_at_import(&mut self, full: &str, depth: usize) -> R<Option<Val>> {
        if let Some(v) = self.module_state.get(full).cloned() {
            if v.is_none()
                && let Some(r) = self.module_reasons.get(full).cloned()
            {
                self.set_reason(r);
            }
            return Ok(Some(v));
        }
        // The simulation runs with an empty environment (docs/SIMULATION.md).
        if full == "os.environ" {
            let v = Some(Value::dict(Vec::new()));
            self.module_state.insert(full.to_owned(), v.clone());
            return Ok(Some(v));
        }
        if let Some(l) = self.snap.enums().global_initials.get(full) {
            let v = Some(Value::from_json_lit(l));
            self.module_state.insert(full.to_owned(), v.clone());
            return Ok(Some(v));
        }
        if let Some(c) = self.snap.enums().constant(full) {
            return Ok(Some(Some(c)));
        }
        let Some(obj) = self.snap.enums().module_objects.get(full).cloned() else {
            return self.module_expr_value(full, depth);
        };
        let v = if obj.class == "object" && obj.args.is_empty() && obj.kwargs.is_empty() {
            Some(value::plain_object("object"))
        } else if let Some(class) = opaque_stdlib_class(&obj.class) {
            Some(value::plain_object(class))
        } else {
            let args: Vec<Val> = obj
                .args
                .iter()
                .map(|l| Some(Value::from_json_lit(l)))
                .collect();
            let kwargs: Vec<(String, Val)> = obj
                .kwargs
                .iter()
                .map(|(k, l)| (k.clone(), Some(Value::from_json_lit(l))))
                .collect();
            let saved = self.reason.clone();
            let built = if RE_CALLS.contains(&obj.class.as_str()) {
                // `WORD = re.compile(r"\w+")`.
                let args = args.into_iter().flatten().collect();
                let kwargs = kwargs
                    .into_iter()
                    .map(|(k, v)| (k, v.unwrap_or(Value::None)))
                    .collect();
                self.re_call(&obj.class, args, kwargs, depth + 1)
            } else if let Some(r) = self.io_buffer_call(Some(&obj.class), &None, &args, &kwargs) {
                r
            } else if self.snap.enums().record_def(&obj.class).is_some() {
                self.construct(&obj.class, args, kwargs, depth + 1)
            } else if self.snap.function(&obj.class).is_some() && !self.snap.is_method(&obj.class) {
                // A factory of the snapshot (`MIN_MODE = make_sentinel(...)`).
                self.invoke(&obj.class, Binding::Call { args, kwargs }, depth + 1)
            } else {
                Ok(None)
            };
            let built = match built {
                Ok(v) => v,
                // CPython would fail at import time; the run cannot model it.
                Err(Abort::Raise { .. }) => None,
                Err(e) => return Err(e),
            };
            // Not computable: an object known only by its identity (`is`,
            // defaults, dict keys); anything else about it is unknown.
            match built {
                Some(v) => Some(v),
                None => {
                    self.reason = saved;
                    Some(value::synthesized_object(
                        &format!("module-level {full}"),
                        Vec::new(),
                    ))
                }
            }
        };
        let v = match self.run_import_updates(full, v, depth)? {
            Some(v) => Some(v),
            None => {
                let short = full.rsplit('.').next().unwrap_or(full);
                let why = self
                    .reason
                    .take()
                    .unwrap_or_else(|| "its value is unknown".into());
                let r = format!("module-level {short}: {why}");
                self.module_reasons.insert(full.to_owned(), r.clone());
                self.set_reason(r);
                None
            }
        };
        self.mark_stored(full, &v);
        self.module_state.insert(full.to_owned(), v.clone());
        Ok(Some(v))
    }

    /// Attributes stored on module-level object `full` at import time
    /// (`settings.KEY = ...`) are unknown: that code is not run.
    fn mark_stored(&self, full: &str, v: &Val) {
        if let (Some(attrs), Some(Value::Object(o))) =
            (self.snap.enums().module_stored.get(full), v)
        {
            let short = full.rsplit('.').next().unwrap_or(full);
            for attr in attrs {
                o.set_unknown(
                    attr,
                    format!("module-level '{short}.{attr}' is assigned at import time, which is not modeled"),
                );
            }
        }
    }

    /// The value of a dotted symbol of the analyzed code or the standard
    /// library (`mod.CONST`, `mod.func`, `Class.attr`, a submodule);
    /// `qualified` when it was written with a dot. None when it names
    /// nothing the run knows.
    fn symbol_value(&mut self, full: &str, qualified: bool, depth: usize) -> R<Option<Val>> {
        // Assigned during this run (`global`, `module.attr = ...`).
        if self.module_state.contains_key(full) {
            return self.module_value(full, depth);
        }
        if let Some(v) = self.snap.enums().member_by_symbol(full) {
            return Ok(Some(Some(v)));
        }
        if let Some(v) = self
            .snap
            .enums()
            .constant(full)
            .or_else(|| stdlib_constant(full))
        {
            return Ok(Some(Some(v)));
        }
        // `operator.add` as a value (also functions it does not
        // compute: calling them is unknown, identity holds).
        if (full.starts_with("operator.") && full.matches('.').count() == 1)
            || PURE_STDLIB_CALLS.contains(&full)
        {
            return Ok(Some(Some(builtin_func(full))));
        }
        if COLLECTION_CALLS.contains(&full) {
            return Ok(Some(Some(Value::Class(full.into()))));
        }
        // `mod.Class`, `mod.function` through a module alias.
        if qualified
            && (self.snap.enums().records.contains_key(full)
                || self.snap.enums().classes.contains_key(full))
        {
            return Ok(Some(Some(Value::Class(full.into()))));
        }
        if qualified && self.snap.function(full).is_some() && !self.snap.is_method(full) {
            return Ok(Some(Some(Value::Func(std::rc::Rc::new(value::FuncVal {
                symbol: full.to_owned(),
                captured: Vec::new(),
                bound: None,
                raw: false,
                lambda: None,
                partial: Vec::new(),
                partial_kwargs: Vec::new(),
                attrs: Default::default(),
            })))));
        }
        if let Some(v) = self.module_value(full, depth)? {
            return Ok(Some(v));
        }
        // The command line: a stub Explore varies, one list for the run.
        if full == "sys.argv" {
            if let Some(v) = self.module_state.get(full) {
                return Ok(Some(v.clone()));
            }
            return Ok(Some(match self.stubs.get(full) {
                Some(v) => {
                    self.stub_used(StubCall {
                        callsite: full.to_owned(),
                        callee: full.to_owned(),
                        args: Vec::new(),
                    });
                    let v = Some(v.deep_copy());
                    self.module_state.insert(full.to_owned(), v.clone());
                    v
                }
                None => {
                    self.unknown("sys.argv is the command line; stub sys.argv to supply a value")
                }
            }));
        }
        if qualified
            && is_stdlib_path(self.snap, full)
            && ((foreign_stdlib_class(full) && !is_special_stdlib(full))
                || numbers_level(full).is_some())
        {
            return Ok(Some(Some(Value::Class(full.into()))));
        }
        // A standard-library name without a model (`sys.stdout`,
        // `sys.version_info`): not known, but a value of its own.
        if qualified && is_stdlib_path(self.snap, full) {
            return Ok(Some(self.external_name(full)));
        }
        if let Some((class, name)) = full.rsplit_once('.')
            && self.snap.enums().records.contains_key(class)
            && let Some(v) = self.snap.enums().class_attr(class, name)
        {
            return Ok(Some(Some(v)));
        }
        if let Some((class, name)) = full.rsplit_once('.')
            && self.snap.enums().records.contains_key(class)
            && let Some(v) = self.class_expr_value(class, name, false, depth)?
        {
            return Ok(Some(v));
        }
        if let Some((class, name)) = full.rsplit_once('.')
            && self.snap.enums().classes.contains_key(class)
        {
            let short = class.rsplit('.').next().unwrap_or(class);
            return Err(Abort::Raise {
                exc: "AttributeError".into(),
                msg: format!("type object '{short}' has no attribute '{name}'"),
            });
        }
        if qualified && self.snap.enums().modules.contains(full) {
            return Ok(Some(Some(Value::Module(full.into()))));
        }
        Ok(None)
    }

    /// A module name assigned once (`URL_RE = re.compile(...)`, `TABLE =
    /// build_table()`), computed from its expression the first time a run
    /// reads it, as the import would have, and kept for the rest of the run.
    fn module_expr_value(&mut self, full: &str, depth: usize) -> R<Option<Val>> {
        let snap = self.snap;
        let Some(&[start, end]) = snap.enums().module_exprs.get(full) else {
            return Ok(None);
        };
        let Some((module_name, short)) = full.rsplit_once('.') else {
            return Ok(None);
        };
        let Some(module) = snap.parsed_module(module_name) else {
            return Ok(None);
        };
        let range = TextRange::new(start.into(), end.into());
        let Some(expr) = assigned_value(super::effective_body(&module.ast.body), range) else {
            return Ok(None);
        };
        self.import_time_value(full, module_name, short, module, expr, depth)
    }

    /// A class-level name assigned from an expression (`_parse =
    /// re.compile(...)`), found in `class` or the nearest base that binds
    /// it, computed in its module's scope the first time a run reads it and
    /// kept. `None` when the class has no such name. Read through an
    /// instance, a function would be bound to it: that is not modeled.
    fn class_expr_value(
        &mut self,
        class: &str,
        name: &str,
        instance: bool,
        depth: usize,
    ) -> R<Option<Val>> {
        self.importing += 1;
        let r = self.class_expr_value_at_import(class, name, instance, depth);
        self.importing -= 1;
        r
    }

    fn class_expr_value_at_import(
        &mut self,
        class: &str,
        name: &str,
        instance: bool,
        depth: usize,
    ) -> R<Option<Val>> {
        let snap = self.snap;
        let Some((owner, [start, end])) = snap.enums().class_expr(class, name) else {
            return Ok(None);
        };
        let Some(rec) = snap.enums().records.get(&owner) else {
            return Ok(None);
        };
        let key = format!("{owner}.{name}");
        let v = if let Some(v) = self.module_state.get(&key).cloned() {
            if v.is_none()
                && let Some(r) = self.module_reasons.get(&key).cloned()
            {
                self.set_reason(r);
            }
            v
        } else {
            let Some(module) = snap.parsed_module(&rec.module) else {
                return Ok(None);
            };
            let range = TextRange::new(start.into(), end.into());
            let Some(expr) = assigned_value(super::effective_body(&module.ast.body), range) else {
                return Ok(None);
            };
            match self.import_time_value(&key, &rec.module, name, module, expr, depth)? {
                Some(Some(held @ Value::Object(_))) => {
                    if self.set_name(&held, &owner, name, depth)? {
                        Some(held)
                    } else {
                        let why = format!(
                            "class attribute {name}: __set_name__ did not finish ({})",
                            self.reason.clone().unwrap_or_default()
                        );
                        self.module_reasons.insert(key.clone(), why.clone());
                        self.module_state.insert(key, None);
                        self.unknown(why)
                    }
                }
                Some(v) => v,
                None => return Ok(None),
            }
        };
        if instance && matches!(v, Some(Value::Func(_))) {
            return Ok(Some(self.unknown(format!(
                "class attribute .{name} of {} is a function computed at import time, which is outside the simulation subset",
                class.rsplit('.').next().unwrap_or(class)
            ))));
        }
        Ok(Some(v))
    }

    /// Evaluates `expr` of `module` as its import would, once per run, and
    /// keeps the value under `full`.
    fn import_time_value(
        &mut self,
        full: &str,
        module_name: &str,
        short: &str,
        module: &'s ParsedModule,
        expr: &'s Expr,
        depth: usize,
    ) -> R<Option<Val>> {
        if depth >= self.limits.max_depth || !self.module_init.insert(full.to_owned()) {
            return Ok(None);
        }
        let mut frame = Frame {
            symbol: module_name.to_owned(),
            root: AnyNodeRef::from(&module.ast),
            module,
            module_name: module_name.to_owned(),
            locals: Default::default(),
            imports: HashMap::new(),
            handling: None,
            env: HashMap::new(),
            blocked: None,
            current_stmt: None,
            globals: Default::default(),
            cells: HashMap::new(),
            yields: None,
            watch: None,
            cm: None,
        };
        let saved = self.reason.take();
        let r = self.eval(&mut frame, expr, depth + 1);
        self.module_init.remove(full);
        let v = match r {
            Ok(v) => v,
            // CPython would fail at import time; the run cannot model it.
            Err(Abort::Raise { exc, .. }) => {
                self.set_reason(format!("computing it raised {exc} at import time"));
                None
            }
            Err(e) => return Err(e),
        };
        let v = self.run_import_updates(full, v, depth)?;
        if v.is_none() {
            let why = self
                .reason
                .take()
                .unwrap_or_else(|| "its value is unknown".into());
            let r = format!("module-level {short}: {why}");
            self.module_reasons.insert(full.to_owned(), r.clone());
            self.set_reason(r);
        } else {
            self.reason = saved;
        }
        self.mark_stored(full, &v);
        self.module_state.insert(full.to_owned(), v.clone());
        Ok(Some(v))
    }

    /// Runs the top-level statements of the module of `full` that change
    /// it after binding it (`SPECS.update({...})`, `limiter.cleanup()`),
    /// in order, on its value `v` just computed, as the import does. None,
    /// with the reason set, when one of them cannot be run.
    fn run_import_updates(&mut self, full: &str, v: Val, depth: usize) -> R<Val> {
        let snap = self.snap;
        let Some(ranges) = snap.enums().module_updates.get(full) else {
            return Ok(v);
        };
        if v.is_none() {
            return Ok(v);
        }
        let Some((module_name, _)) = full.rsplit_once('.') else {
            return Ok(v);
        };
        let Some(module) = snap.parsed_module(module_name) else {
            self.set_reason("its module is not in the slice".into());
            return Ok(None);
        };
        if depth >= self.limits.max_depth || !self.module_init.insert(full.to_owned()) {
            self.set_reason("it is changed at import time while it is computed".into());
            return Ok(None);
        }
        let body = super::effective_body(&module.ast.body);
        // The statements read the name: they see the value computed.
        self.module_state.insert(full.to_owned(), v.clone());
        let mut frame = Frame {
            symbol: module_name.to_owned(),
            root: AnyNodeRef::from(&module.ast),
            module,
            module_name: module_name.to_owned(),
            locals: Default::default(),
            imports: HashMap::new(),
            handling: None,
            env: HashMap::new(),
            blocked: None,
            current_stmt: None,
            globals: Default::default(),
            cells: HashMap::new(),
            yields: None,
            watch: None,
            cm: None,
        };
        let saved = self.reason.take();
        let mut failed = None;
        for &[start, end] in ranges {
            let range = TextRange::new(start.into(), end.into());
            let Some(stmt) = body.iter().find(|s| s.range() == range) else {
                failed = Some("a statement that changes it at import time was not found".into());
                break;
            };
            match self.block(&mut frame, std::slice::from_ref(*stmt), depth + 1) {
                Ok(Ctl::Normal) => {}
                Ok(Ctl::Blocked(why)) => {
                    failed = Some(format!("changing it at import time: {why}"));
                    break;
                }
                Ok(_) => {
                    failed = Some("changing it at import time left the statement".into());
                    break;
                }
                // CPython would fail at import time; the run cannot model it.
                Err(Abort::Raise { exc, .. }) => {
                    failed = Some(format!("changing it raised {exc} at import time"));
                    break;
                }
                Err(e) => {
                    self.module_init.remove(full);
                    self.module_state.remove(full);
                    return Err(e);
                }
            }
        }
        self.module_init.remove(full);
        self.module_state.remove(full);
        match failed {
            Some(why) => {
                self.set_reason(why);
                Ok(None)
            }
            None => {
                self.reason = saved;
                Ok(v)
            }
        }
    }

    /// The body of a `default_factory` lambda with no parameters at
    /// `start..end` of `module`, evaluated in the module's scope, as each
    /// object's `__init__` calls it.
    fn lambda_default(&mut self, module_name: &str, start: u32, end: u32, depth: usize) -> R<Val> {
        let snap = self.snap;
        let Some(module) = snap.parsed_module(module_name) else {
            return Ok(None);
        };
        let range = TextRange::new(start.into(), end.into());
        let Some(lambda) = find_lambda(AnyNodeRef::from(&module.ast), range) else {
            return Ok(None);
        };
        if depth >= self.limits.max_depth {
            return Err(Abort::Raise {
                exc: "RecursionError".into(),
                msg: "maximum recursion depth exceeded".into(),
            });
        }
        let mut frame = Frame {
            symbol: module_name.to_owned(),
            root: AnyNodeRef::from(&module.ast),
            module,
            module_name: module_name.to_owned(),
            locals: Default::default(),
            imports: HashMap::new(),
            handling: None,
            env: HashMap::new(),
            blocked: None,
            current_stmt: None,
            globals: Default::default(),
            cells: HashMap::new(),
            yields: None,
            watch: None,
            cm: None,
        };
        self.eval(&mut frame, &lambda.body, depth + 1)
    }

    /// A module-level object as a parameter default (`default=MISSING`):
    /// the same object on every call.
    /// A default that names something imported from a package outside the
    /// analyzed code (`auth=USE_CLIENT_DEFAULT` from httpx): that name's
    /// value from outside, the one the function's body would read.
    fn outside_default(&mut self, f: &Frame<'s>, d: &Expr) -> Option<Value> {
        let parts = dotted(d)?;
        let full = self.snap.enums().resolve(&f.module_name, &parts)?;
        if !self.outside_code(&full) {
            return None;
        }
        self.external_name(&full)
    }

    /// A default that calls a class of the analyzed code with literal
    /// arguments (`highlighter=ReprHighlighter()`): the object made once
    /// when the `def` runs, shared by the calls of the run that use it.
    fn call_default(
        &mut self,
        f: &Frame<'s>,
        d: &Expr,
        symbol: &str,
        name: &str,
        depth: usize,
    ) -> Option<Value> {
        let Expr::Call(c) = d else {
            return None;
        };
        let key = format!("{symbol}({name})");
        if let Some(v) = self.call_defaults.get(&key) {
            return v.clone();
        }
        let parts = dotted(&c.func)?;
        let class = self.snap.enums().resolve(&f.module_name, &parts)?;
        self.snap.enums().records.get(&class)?;
        let args: Vec<Val> = c
            .arguments
            .args
            .iter()
            .map(|a| literal(a).map(Some))
            .collect::<Option<_>>()?;
        let kwargs: Vec<(String, Val)> = c
            .arguments
            .keywords
            .iter()
            .map(|k| Some((k.arg.as_ref()?.id.to_string(), Some(literal(&k.value)?))))
            .collect::<Option<_>>()?;
        self.importing += 1;
        let made = self.call_value(
            &Value::Class(class.as_str().into()),
            args,
            kwargs,
            depth + 1,
        );
        self.importing -= 1;
        let made = match made {
            Ok(Some(v)) => Some(v),
            _ => None,
        };
        self.call_defaults.insert(key, made.clone());
        made
    }

    /// A default naming a function or a class (`key=len`, `factory=dict`,
    /// `parser=parse_line`, `lock=threading.Lock`): what the name holds when
    /// the `def` runs, read from the module as a name expression would.
    fn ref_default(&self, f: &Frame<'s>, d: &Expr) -> Option<Value> {
        let parts = dotted(d)?;
        // A method's default is computed in the class body, which may bind
        // the name itself.
        if self.snap.is_method(&f.symbol) {
            let (class, _) = f.symbol.rsplit_once('.')?;
            let r = self.snap.enums().record_def(class)?;
            let first = *parts.first()?;
            if r.methods.contains_key(first)
                || r.class_attrs.contains_key(first)
                || r.class_exprs.contains_key(first)
                || r.fields.iter().any(|fd| fd.name == first)
            {
                return None;
            }
        }
        if let [name] = parts.as_slice() {
            return self.name_value(f, name);
        }
        let full = self.snap.enums().resolve(&f.module_name, &parts)?;
        if self.snap.function(&full).is_some() && !self.snap.is_method(&full) {
            return Some(Value::Func(std::rc::Rc::new(value::FuncVal {
                symbol: full,
                captured: Vec::new(),
                bound: None,
                raw: false,
                lambda: None,
                partial: Vec::new(),
                partial_kwargs: Vec::new(),
                attrs: Default::default(),
            })));
        }
        if self.snap.enums().records.contains_key(&full)
            || self.snap.enums().classes.contains_key(&full)
            || COLLECTION_CALLS.contains(&full.as_str())
            || (is_stdlib_path(self.snap, &full)
                && foreign_stdlib_class(&full)
                && !is_special_stdlib(&full))
        {
            return Some(Value::Class(full.as_str().into()));
        }
        (OPERATOR_CALLS.contains(&full.as_str()) || PURE_STDLIB_CALLS.contains(&full.as_str()))
            .then(|| builtin_func(&full))
    }

    /// Any other default of a function or method defined at module level
    /// (`config={}`, `block=1 << 18`, `errors=[ConnectionError]`,
    /// `path=Path(__file__).parent / "cfg.yaml"`): computed in the module's
    /// scope, as the `def` does at import time, once per run, so the calls
    /// that use it share one object (a list one call appends to is longer
    /// for the next). `Err` with why when it cannot be computed, `Ok(None)`
    /// when the default is not one of these: a nested function's default
    /// may read its maker's names, and a method's may read names its class
    /// body binds.
    fn expr_default(
        &mut self,
        f: &Frame<'s>,
        d: &Expr,
        symbol: &str,
        name: &str,
        depth: usize,
    ) -> R<Result<Option<Value>, String>> {
        self.importing += 1;
        let r = self.expr_default_at_import(f, d, symbol, name, depth);
        self.importing -= 1;
        r
    }

    fn expr_default_at_import(
        &mut self,
        f: &Frame<'s>,
        d: &Expr,
        symbol: &str,
        name: &str,
        depth: usize,
    ) -> R<Result<Option<Value>, String>> {
        let snap = self.snap;
        let Some(rest) = symbol
            .strip_prefix(f.module_name.as_str())
            .and_then(|r| r.strip_prefix('.'))
        else {
            return Ok(Ok(None));
        };
        match rest.split_once('.') {
            None => {}
            Some((class, method)) if !method.contains('.') && snap.is_method(symbol) => {
                let Some(r) = snap
                    .enums()
                    .record_def(&format!("{}.{class}", f.module_name))
                else {
                    return Ok(Ok(None));
                };
                let in_body = |n: &str| {
                    r.methods.contains_key(n)
                        || r.class_attrs.contains_key(n)
                        || r.class_exprs.contains_key(n)
                        || r.fields.iter().any(|fd| fd.name == n)
                };
                if ruff_python_ast::helpers::any_over_expr(
                    d,
                    |e: &Expr| matches!(e, Expr::Name(n) if in_body(n.id.as_str())),
                ) {
                    return Ok(Ok(None));
                }
            }
            Some(_) => return Ok(Ok(None)),
        }
        let key = format!("{symbol}({name})=");
        if let Some(v) = self.call_defaults.get(&key) {
            return Ok(match v {
                Some(v) => Ok(Some(v.clone())),
                None => Err(self.module_reasons.get(&key).cloned().unwrap_or_default()),
            });
        }
        let Some(module) = snap.parsed_module(&f.module_name) else {
            return Ok(Ok(None));
        };
        if depth >= self.limits.max_depth || !self.module_init.insert(key.clone()) {
            return Ok(Err("it is being computed".into()));
        }
        let mut frame = Frame {
            symbol: f.module_name.clone(),
            root: AnyNodeRef::from(&module.ast),
            module,
            module_name: f.module_name.clone(),
            locals: Default::default(),
            imports: HashMap::new(),
            handling: None,
            env: HashMap::new(),
            blocked: None,
            current_stmt: None,
            globals: Default::default(),
            cells: HashMap::new(),
            yields: None,
            watch: None,
            cm: None,
        };
        let saved = self.reason.take();
        let r = self.eval(&mut frame, d, depth + 1);
        self.module_init.remove(&key);
        let v = match r {
            Ok(v) => v,
            // CPython would fail when the `def` runs.
            Err(Abort::Raise { exc, .. }) => {
                self.set_reason(format!("computing it raised {exc}"));
                None
            }
            Err(e) => return Err(e),
        };
        let why = if v.is_none() {
            self.reason
                .take()
                .unwrap_or_else(|| "its value is unknown".into())
        } else {
            String::new()
        };
        self.reason = saved;
        self.call_defaults.insert(key.clone(), v.clone());
        Ok(match v {
            Some(v) => Ok(Some(v)),
            None => {
                self.module_reasons.insert(key, why.clone());
                Err(why)
            }
        })
    }

    fn module_object_default(&mut self, f: &Frame<'s>, d: &Expr, depth: usize) -> Option<Value> {
        let parts = dotted(d)?;
        let full = self.snap.enums().resolve(&f.module_name, &parts)?;
        self.snap.enums().module_objects.get(&full)?;
        match self.module_value(&full, depth) {
            Ok(Some(v)) => v,
            _ => None,
        }
    }

    /// An Enum class of the analyzed code.
    fn enum_class(&self, v: &Value) -> bool {
        matches!(v, Value::Class(c) if self.snap.enums().classes.contains_key(&**c))
    }

    /// Items of an iterable; an Enum class yields its canonical members.
    /// The items of an iterable. A value from outside the analyzed code is
    /// followed with no item or with one (an external value itself): a
    /// question decides which.
    fn iterate(&mut self, v: &Value) -> Result<Vec<Value>, Flow> {
        match v {
            Value::Class(c) if self.enum_class(v) => Ok(self.snap.enums().members(c)),
            Value::Object(o) if value::is_external(&o.class) => {
                let label = value::question_label(o);
                let about = [value::placeholder_label(&o.class).to_owned()];
                match self.decide(&about, &format!("{label} has items")) {
                    Some(false) => Ok(Vec::new()),
                    Some(true) => match self.external_item(o, "*") {
                        Some(item) => Ok(vec![item]),
                        None => Err(Flow::Unknown(self.reason.clone().unwrap_or_default())),
                    },
                    None => Err(Flow::Unknown(unanswered(&format!("{label} has items")))),
                }
            }
            // An object of the analyzed code: what its `__iter__` returns,
            // run to the end through `__next__` when that is an object.
            Value::Object(_) if has_method(self.snap, v, "__iter__") => {
                let it = self.dunder_value(v, "__iter__")?;
                match &it {
                    Value::Object(_) if has_method(self.snap, &it, "__next__") => {
                        let mut items = Vec::new();
                        loop {
                            match self.call_dunder(&it, "__next__", Vec::new()) {
                                Err(Abort::Raise { exc, .. }) if exc == "StopIteration" => {
                                    return Ok(items);
                                }
                                r => items.push(self.dunder_result(r)?),
                            }
                            if items.len() > value::MAX_ITEMS {
                                return Err(value::too_long());
                            }
                        }
                    }
                    Value::Object(_) => Err(value::raise(
                        "TypeError",
                        &format!("iter() returned non-iterator of type '{}'", it.type_name()),
                    )),
                    _ => self.iterate(&it),
                }
            }
            Value::Object(_) if has_method(self.snap, v, "__getitem__") => Err(Flow::Unknown(
                "iterating an object through its __getitem__ is outside the simulation subset"
                    .into(),
            )),
            _ => value::iterate(v),
        }
    }

    /// What a dunder method of an object of the analyzed code returned, as
    /// a `Flow` error when it raised, stopped or returned an unknown value.
    fn dunder_value(&mut self, v: &Value, name: &str) -> Result<Value, Flow> {
        let r = self.call_dunder(v, name, Vec::new());
        self.dunder_result(r)
    }

    fn dunder_result(&mut self, r: R<Val>) -> Result<Value, Flow> {
        match r {
            Ok(Some(x)) => Ok(x),
            Ok(None) => Err(Flow::Unknown(self.reason.clone().unwrap_or_default())),
            Err(Abort::Raise { exc, msg }) => Err(Flow::Raise { exc, msg }),
            Err(Abort::Budget(m)) => Err(Flow::Unknown(m)),
        }
    }

    pub fn new(snap: &'s dyn SimEnv, stubs: &'s HashMap<String, Value>, limits: Limits) -> Self {
        Interp {
            snap,
            then_calls: Vec::new(),
            stubs,
            limits,
            steps: 0,
            trace_left: TRACE_ITEMS,
            trace_values: true,
            cells: Vec::new(),
            stub_calls: Vec::new(),
            assumed_at: None,
            entered: BTreeMap::new(),
            occurrences: HashMap::new(),
            reason: None,
            path_cache: HashMap::new(),
            notes: std::collections::BTreeSet::new(),
            raw_next: false,
            entry_next: None,
            pending_capture: None,
            depth_now: 0,
            unknown_calls: Vec::new(),
            external_calls: HashMap::new(),
            paths: HashMap::new(),
            external_origins: Vec::new(),
            external_names: HashMap::new(),
            external_log: Vec::new(),
            inherited: HashMap::new(),
            decorated_objects: HashMap::new(),
            outside_based: None,
            external_log_full: false,
            ids: Vec::new(),
            questions: Vec::new(),
            family_members: HashMap::new(),
            answered: Vec::new(),
            facts: Vec::new(),
            known_equal: HashMap::new(),
            frame_blocked: false,
            consume_stack: Vec::new(),
            consumed_whole: None,
            last_call_stubbed: false,
            frame_stop: None,
            user_raise: None,
            mutation: Default::default(),
            contained_unknown: false,
            uncontained_invokes: 0,
            cm_hooks: Vec::new(),
            deferred_cms: Vec::new(),
            cm_pending: None,
            init_kept: false,
            module_state: HashMap::new(),
            call_defaults: HashMap::new(),
            module_reasons: HashMap::new(),
            module_init: Default::default(),
            importing: 0,
            loop_spread: false,
            module_names: HashMap::new(),
            cell_store: Vec::new(),
            cell_bound: Vec::new(),
            run_coroutine: false,
            first_cause: None,
            capture_def: None,
            captured_def: None,
            read_ahead: None,
        }
    }

    /// Record which cells got a value, but keep only scalars (conditions
    /// among them): enough to tell which path a run took, without a copy
    /// of every container at every step.
    pub fn statuses_only(mut self) -> Self {
        self.trace_values = false;
        self
    }

    /// Call what the entry returns with these inputs (by parameter name),
    /// then what that returns with the next ones: the run's result is what
    /// the last call gives (`make_filter(x)(y)`).
    pub fn then_call(mut self, calls: Vec<Vec<(String, Value)>>) -> Self {
        self.then_calls = calls;
        self
    }

    /// Run `entry` with already-bound parameter values (name -> value, provenance).
    pub fn run(
        mut self,
        entry: &str,
        params: Vec<(String, Val, Provenance, Option<String>)>,
    ) -> RunResult {
        watch::reset();
        value::begin_run();
        // `{"new": ...}` inputs: build the object with its constructor.
        let mut ready = Vec::new();
        let mut built = Vec::new();
        let mut failed = None;
        for (name, v, prov, reason) in params {
            if let Some(Value::New(n)) = &v {
                let kwargs = n
                    .args
                    .iter()
                    .map(|(k, x)| (k.clone(), Some(x.clone())))
                    .collect();
                match self.construct(&n.class, Vec::new(), kwargs, 0) {
                    Ok(obj) => {
                        if let Some(o @ Value::Object(_)) = &obj {
                            let start = o.snapshot(TRACE_VALUE_ITEMS);
                            built.push((name.clone(), o.clone(), start));
                        }
                        ready.push((name, obj, prov, reason));
                    }
                    // The input does not exist in this version (a changed
                    // constructor, an abstract class): the entry never runs,
                    // so nothing about it is observed.
                    Err(Abort::Raise { exc, msg }) => {
                        self.unknown(format!(
                            "input '{name}' cannot be built in this version ({exc}: {msg})"
                        ));
                        failed = Some(Ok(None));
                        break;
                    }
                    Err(e) => {
                        failed = Some(Err(e));
                        break;
                    }
                }
            } else {
                ready.push((name, v, prov, reason));
            }
        }
        let result = match failed {
            Some(r) => r,
            None => match self.enclosing_scope(entry) {
                // A nested function (a route registered inside `create_app`)
                // runs with the variables its enclosing function gave it.
                Some(Ok(captured)) => {
                    self.raw_next = true;
                    self.pending_capture = Some(captured);
                    self.invoke(entry, Binding::Named(ready), 0)
                }
                Some(Err(why)) => Ok(self.unknown(why)),
                None => {
                    self.entry_next = Some(entry.to_owned());
                    let ran = self.invoke(entry, Binding::Named(ready), 0);
                    self.entry_next = None;
                    ran
                }
            },
        };
        // An `async def` entry's result is what awaiting it gives.
        let mut result = match result {
            Ok(Some(Value::Coro(c))) => self.await_coroutine(&c, 0),
            other => other,
        };
        for inputs in std::mem::take(&mut self.then_calls) {
            result = match result {
                Ok(Some(f)) => match self.call_returned(&f, inputs) {
                    Ok(Some(Value::Coro(c))) => self.await_coroutine(&c, 0),
                    other => other,
                },
                other => other,
            };
        }
        // A run that ends although it computed an unknown value it did not
        // use: an exception Python may raise there is not modeled.
        if let (Some(first), Ok(Some(_)) | Err(Abort::Raise { .. })) = (&self.first_cause, &result)
        {
            self.notes.insert(format!(
                "an unknown value the result does not depend on was computed ({first}); an exception there is not modeled"
            ));
        }
        // A callee that stopped with the caller's objects: name the first
        // value in the run that was not known, too.
        let result = match result {
            Err(Abort::Budget(m)) if m.contains(" stopped before finishing (") => {
                match &self.first_cause {
                    Some(first) if !m.contains(first.as_str()) => {
                        Err(Abort::Budget(format!("{m} (first unknown value: {first})")))
                    }
                    _ => Err(Abort::Budget(m)),
                }
            }
            other => other,
        };
        // The walks over values stopped: what the run computed after that
        // is not its result.
        let result = match value::stopped() {
            Some(stop) => Err(Abort::Budget(stop.reason())),
            None => result,
        };
        // A result too large or too deeply nested to show and compare.
        let result = match result {
            Ok(Some(v)) => match value::measure(&v, RESULT_ITEMS) {
                Ok(_) => Ok(Some(v)),
                Err(value::Stop::Depth) => Err(Abort::Budget(value::TOO_DEEP.to_owned())),
                Err(value::Stop::Items | value::Stop::Lookups) => Err(Abort::Budget(format!(
                    "results with more than {RESULT_ITEMS} nested items are outside the subset"
                ))),
            },
            other => other,
        };
        // A reason such as "unknown predicate" only says where the run
        // stopped; name the first value in the run that was not known.
        let result_reason = match &result {
            Ok(None) => self.reason.clone().map(|r| match &self.first_cause {
                Some(first) if is_derived_reason(&r) && *first != r => {
                    format!("{r} (first unknown value: {first})")
                }
                _ => r,
            }),
            _ => None,
        };
        let result_repr = match &result {
            Ok(Some(v)) if self.needs_deep_repr(v, 0) => {
                let saved = self.limits.max_steps;
                self.limits.max_steps = self.steps.saturating_add(100_000);
                let r = self.str_of(v, true).ok().flatten();
                self.limits.max_steps = saved;
                r
            }
            _ => None,
        };
        // A run that did not finish after calls outside the analyzed code
        // returned external values: values for those calls may settle it,
        // so exploration can try them as stubs.
        if !matches!(result, Ok(Some(_)) | Err(Abort::Raise { .. })) {
            for c in std::mem::take(&mut self.external_origins) {
                if !self.unknown_calls.contains(&c) {
                    self.unknown_calls.push(c);
                }
            }
        }
        // Unanswered questions come first: an answer settles more than a
        // made-up value for a whole call.
        let mut asked = std::mem::take(&mut self.questions);
        asked.append(&mut self.unknown_calls);
        self.unknown_calls = asked;
        // Walking values is work too: Explore's budget counts it as steps.
        let (walked, stop) = value::end_run();
        let (result, result_repr) = match stop {
            Some(stop) => (Err(Abort::Budget(stop.reason())), None),
            None => (result, result_repr),
        };
        // State a callee that stopped may have changed: the run stops
        // where it read it, and a result that holds it is not known.
        let poisoned = watch::poison_hit().or_else(|| match &result {
            Ok(Some(v)) => value::poisoned_in(v),
            _ => None,
        });
        let (result, result_repr) = match poisoned {
            Some(why) => (
                Err(Abort::Budget(match &self.first_cause {
                    Some(first) if !why.contains(first.as_str()) => {
                        format!("{why} (first unknown value: {first})")
                    }
                    _ => why,
                })),
                None,
            ),
            None => (result, result_repr),
        };
        // Outside values whose state is not known: the order of outside
        // accesses is then not known to be the same as the other run's.
        if self
            .external_log
            .iter()
            .any(|v| value::poisoned_in(v).is_some())
        {
            self.external_log_full = true;
        }
        RunResult {
            result,
            result_repr,
            result_reason,
            cells: self.cells,
            stub_calls: self.stub_calls,
            assumed_at: self.assumed_at,
            entered: self.entered,
            notes: self.notes,
            unknown_calls: self.unknown_calls,
            questions: self.answered,
            facts: self.facts,
            external_log: (!self.external_log_full).then_some(self.external_log),
            steps: self.steps + walked / 32,
            built,
        }
    }

    /// A copy of `x` for the trace, or why it is not recorded. The trace
    /// keeps every value of every step: without a bound, a loop over a
    /// growing value makes it quadratic, and a value that shares
    /// structure cannot be shown at all.
    fn traced(&mut self, x: &Value) -> Result<Option<Value>, String> {
        if trace_free(x) {
            return Ok(Some(x.clone()));
        }
        if !self.trace_values {
            return Ok(None);
        }
        // Copying it would read it (see `value::poison_all`).
        if let Some(why) = value::poisoned_in(x) {
            return Err(format!("not recorded: its state is not known ({why})"));
        }
        let cap = TRACE_VALUE_ITEMS.min(self.trace_left);
        match value::measure(x, cap) {
            Ok(n) => {
                self.trace_left -= n;
                Ok(Some(value::unmetered(|| x.deep_copy())))
            }
            Err(value::Stop::Depth) => Err(format!("not recorded: {}", value::TOO_DEEP)),
            Err(value::Stop::Items) if cap < TRACE_VALUE_ITEMS => {
                self.trace_left = 0;
                Err(format!(
                    "not recorded: the trace of this run already holds {TRACE_ITEMS} nested items"
                ))
            }
            Err(value::Stop::Items | value::Stop::Lookups) => {
                // Measuring is work too: values this large fill the trace
                // even though they are not kept.
                self.trace_left -= cap / 16;
                Err(format!(
                    "not recorded: more than {TRACE_VALUE_ITEMS} nested items"
                ))
            }
        }
    }

    fn unknown(&mut self, reason: impl Into<String>) -> Val {
        self.set_reason(reason.into());
        None
    }

    /// Reading attribute `name` that holds a value the run does not know,
    /// for reason `why`, which is the first cause when nothing came before.
    fn unknown_attr(&mut self, name: &str, why: &str) -> Val {
        if self.first_cause.is_none() && !is_derived_reason(why) {
            self.first_cause = Some(why.to_owned());
        }
        self.unknown(format!("attribute .{name} is unknown ({why})"))
    }

    /// Why the last value is unknown; the first such reason of a run that
    /// is not derived from another unknown value is its first cause.
    fn set_reason(&mut self, reason: String) {
        if self.first_cause.is_none() && !is_derived_reason(&reason) {
            self.first_cause = Some(reason.clone());
        }
        self.reason = Some(reason);
    }

    /// A value from outside the analyzed code that came from `origin`
    /// (unknown when the chain of origins grew too long).
    fn external(&mut self, origin: &str) -> Val {
        if origin.len() > value::MAX_EXTERNAL_LABEL {
            return self.unknown(format!(
                "a long chain of values from outside the analyzed code ({}...)",
                origin.chars().take(60).collect::<String>()
            ));
        }
        Some(value::external_object(origin))
    }

    /// Whether a dotted name belongs to code outside the analyzed
    /// repository and outside the standard library (a third-party package).
    fn outside_code(&self, full: &str) -> bool {
        let root = full.split('.').next().unwrap_or(full);
        !root.is_empty()
            && !super::stdlib_names::STDLIB_MODULES.contains(&root)
            && !self.snap.enums().has_module(root)
            && !self.snap.enums().modules.iter().any(|m| {
                m.strip_prefix(root)
                    .is_some_and(|rest| rest.starts_with('.'))
            })
    }

    /// A name from outside the analyzed code (`peewee`, `redis.Redis`,
    /// `sys.stdout`): one external value per name in a run.
    fn external_name(&mut self, full: &str) -> Val {
        if let Some(code) = status_code(full) {
            return Some(Value::Int(code));
        }
        if let Some(v) = self.external_names.get(full) {
            return Some(v.clone());
        }
        let v = self.external(full)?;
        self.external_names.insert(full.to_owned(), v.clone());
        Some(v)
    }

    /// A module name whose import-time binding depends on the environment
    /// (see `EnumIndex::module_external`): an external value named by it,
    /// which keeps the digest of its binding code for comparison.
    fn environment_name(&mut self, full: &str, digest: &str) -> Val {
        if let Some(v) = self.external_names.get(full) {
            return Some(v.clone());
        }
        let v = self.external(full)?;
        value::set_opaque_args(&v, vec![Value::str(digest)]);
        self.external_names.insert(full.to_owned(), v.clone());
        Some(v)
    }

    /// The result of calling `origin`, which is outside the analyzed code:
    /// an external value numbered by how often `origin` was called in this
    /// run, so two calls give two values and both versions number alike.
    fn external_call(&mut self, origin: &str, args: &[Val], kwargs: &[(String, Val)]) -> Val {
        self.external_call_as(origin, origin, None, args, kwargs)
    }

    /// The path `v` stands for, when it is a `pathlib` path.
    fn path_info(&self, v: &Value) -> Option<&PathInfo> {
        match v {
            Value::Object(o) if value::is_external(&o.class) => self.paths.get(&o.class),
            _ => None,
        }
    }

    /// The text of the path `v`, when it is a path whose text is known.
    fn path_text(&self, v: &Value) -> Option<String> {
        self.path_info(v).and_then(|p| p.text.clone())
    }

    /// Records that the external value `v` is a path.
    fn note_path(&mut self, v: &Val, text: Option<String>, pure: bool) {
        if let Some(Value::Object(o)) = v
            && value::is_external(&o.class)
        {
            self.paths.insert(o.class.clone(), PathInfo { text, pure });
        }
    }

    /// A method of a path whose result only depends on the texts of the
    /// path and of its arguments (`p.with_suffix(".md")`, `p.as_posix()`).
    fn path_method(
        &mut self,
        o: &value::Object,
        method: &str,
        args: &[Val],
        kwargs: &[(String, Val)],
    ) -> Option<R<Val>> {
        let info = self.paths.get(&o.class)?.clone();
        let text = info.text.clone()?;
        if !kwargs.is_empty() {
            return None;
        }
        let vals: Vec<&Value> = args.iter().map(Option::as_ref).collect::<Option<_>>()?;
        let known = |v: &Value| self.path_text(v);
        let texts = pathlib::segments(vals.iter().copied(), &known)?;
        let call = pathlib::method(&text, method, &texts, info.class_name())?;
        Some(match call {
            pathlib::Call::Text(t) => Ok(Some(Value::str(&t))),
            pathlib::Call::Bool(b) => Ok(Some(Value::Bool(b))),
            pathlib::Call::Raise(exc, msg) => Err(Abort::Raise {
                exc: exc.into(),
                msg,
            }),
            pathlib::Call::Path(p) => {
                let r = self.external_on(o, &format!(".{method}"), args, kwargs);
                self.note_path(&r, Some(p), info.pure);
                Ok(r)
            }
        })
    }

    /// Attribute `attr` of a path that only depends on its text (`name`,
    /// `suffix`, `parent`...). `None` for another attribute.
    fn path_attribute(&mut self, o: &value::Object, attr: &str) -> Option<Val> {
        let info = self.paths.get(&o.class)?.clone();
        let read = match info.text.as_deref() {
            Some(t) => pathlib::attribute(t, attr)?,
            // The parent of a path whose text is not known is a path too.
            None if attr == "parent" => pathlib::Read::Path(String::new()),
            None => return None,
        };
        Some(match read {
            pathlib::Read::Text(t) => Some(Value::str(&t)),
            pathlib::Read::Parts(parts) => {
                let items: Vec<Value> = parts.iter().map(|p| Value::str(p)).collect();
                if attr == "parts" {
                    Some(Value::tuple(items))
                } else {
                    Some(Value::list(items))
                }
            }
            pathlib::Read::Path(p) => {
                let child = o.grow(attr)?;
                let child = Some(child);
                self.note_path(&child, info.text.is_some().then_some(p), info.pure);
                if let Some(c) = &child {
                    self.external_seen(c);
                }
                child
            }
        })
    }

    /// A call of an external value or of one of its methods (`suffix` is
    /// empty or `.method`).
    fn external_on(
        &mut self,
        o: &value::Object,
        suffix: &str,
        args: &[Val],
        kwargs: &[(String, Val)],
    ) -> Val {
        let shown = format!("{}{suffix}", value::placeholder_label(&o.class));
        // `anyio.to_thread.run_sync(func, *args)` through the module.
        if let Some(r) = thread_call(&shown, args, kwargs) {
            return Some(r);
        }
        let name = format!("{}{suffix}", value::question_label(o));
        // What the code wrote into the object (`d[k] = v; d.get(k)`) is
        // kept with the result: its text does not show it.
        let inherited = match (value::opaque_args(o), value::writes(o)) {
            (kept, None) => kept,
            (None, Some(w)) => Some(w),
            (Some(kept), Some(w)) => Some(Value::tuple(vec![kept, w])),
        };
        let result = self.external_call_as(&shown, &name, inherited, args, kwargs);
        self.note_path_call(o, suffix, &result);
        result
    }

    /// Records the path a path's method makes whose text is not computed
    /// here (`p.resolve()`).
    fn note_path_call(&mut self, o: &value::Object, suffix: &str, result: &Val) {
        let label = value::placeholder_label(&o.class);
        if suffix.is_empty() || pathlib::FROM_SYSTEM.contains(&format!("{label}{suffix}").as_str())
        {
            // Recorded by `external_call_as`.
            return;
        }
        let Some(info) = self.paths.get(&o.class).cloned() else {
            return;
        };
        let method = suffix.strip_prefix('.').unwrap_or("");
        if pathlib::SYSTEM_PATH_METHODS.contains(&method)
            || matches!(
                method,
                "joinpath" | "with_name" | "with_stem" | "with_suffix" | "relative_to"
            )
        {
            // Unless `path_method` computed it already.
            if let Some(Value::Object(r)) = result
                && !self.paths.contains_key(&r.class)
            {
                self.note_path(result, None, info.pure);
            }
        }
    }

    /// Records the path a call of a path class makes (`shown` is
    /// `pathlib.Path`...), or that the working or home directory gives.
    fn note_path_class_call(
        &mut self,
        shown: &str,
        args: &[Val],
        kwargs: &[(String, Val)],
        result: &Val,
    ) {
        if pathlib::CONSTRUCTORS.contains(&shown) {
            // `Path(5)` raises in CPython: only texts and paths.
            let fits = |a: &Val| match a {
                Some(Value::Str(_)) => true,
                Some(Value::Object(x)) => value::is_external(&x.class),
                _ => false,
            };
            if !kwargs.is_empty() || !args.iter().all(fits) {
                return;
            }
            let vals: Option<Vec<&Value>> = args.iter().map(Option::as_ref).collect();
            let known = |v: &Value| self.path_text(v);
            let text = vals
                .and_then(|v| pathlib::segments(v, &known))
                .map(|s| pathlib::from_segments(&s));
            self.note_path(result, text, shown.contains("Pure"));
        } else if pathlib::FROM_SYSTEM.contains(&shown) {
            self.note_path(result, None, false);
        }
    }

    /// `shown` is the origin with the arguments of earlier calls, `name`
    /// the same without them: calls are counted and questions are asked
    /// under `name`. `inherited` are the kept arguments of the value that
    /// is called.
    fn external_call_as(
        &mut self,
        shown: &str,
        name: &str,
        inherited: Option<Value>,
        args: &[Val],
        kwargs: &[(String, Val)],
    ) -> Val {
        let n = self.external_calls.entry(name.to_owned()).or_insert(0);
        *n += 1;
        let n = *n;
        self.external_note();
        if args
            .iter()
            .chain(kwargs.iter().map(|(_, v)| v))
            .flatten()
            .any(is_mutable_arg)
        {
            self.notes.insert(
                "calls outside the analyzed code are assumed not to change the objects passed to them".into(),
            );
        }
        // The arguments are part of where the value came from: the same
        // call with other arguments gives another value.
        let show = |v: &Val| match v {
            Some(v) => v.to_string(),
            None => value::UNKNOWN_ARGUMENT.to_owned(),
        };
        let mut parts: Vec<String> = args.iter().map(show).collect();
        parts.extend(kwargs.iter().map(|(k, v)| format!("{k}={}", show(v))));
        let mut text = parts.join(", ");
        if text.len() > 48 {
            let hash = fnv(&text);
            let unknown = if text.contains(value::UNKNOWN_ARGUMENT) {
                value::UNKNOWN_ARGUMENT
            } else {
                ""
            };
            text = format!("{unknown}...{:08x}", hash as u32);
        }
        let origin = format!("{shown}({text})#{n}");
        self.external(&origin)?;
        let result = value::external_named(&origin, &format!("{name}()#{n}"));
        // The text of a function or of an object of the analyzed code does
        // not say what it does: such arguments are kept, and two versions'
        // results are the same only when the arguments behave the same.
        let known = || args.iter().chain(kwargs.iter().map(|(_, v)| v)).flatten();
        if inherited.is_some() || known().any(|v| !value::described_by_text(v)) {
            let mut kept: Vec<Value> = inherited.into_iter().collect();
            kept.extend(known().cloned());
            value::set_opaque_args(&result, kept);
        }
        self.external_seen(&result);
        let result = Some(result);
        if shown.starts_with("pathlib.") {
            self.note_path_class_call(shown, args, kwargs, &result);
        }
        result
    }

    /// The text of values from outside the analyzed code: `str(x)`,
    /// `repr(x)` or an f-string that formats them (`how` is `str` or
    /// `repr`; `pieces` are the known text around them and the values,
    /// a conversion or format spec written before its value). Its content
    /// is not known, but it is the same whenever it is made the same way
    /// from the same values, so it is an external value named by how it was
    /// made, and two versions that make it alike make the same text.
    /// `int()`, `float()`, `len()`, `abs()` and `round()` of an external
    /// value are named the same way (`how` is the builtin).
    fn external_text(&mut self, how: &str, pieces: Vec<Value>) -> Val {
        self.external_text_as(how, how, pieces)
    }

    /// `external_text` shown as `shown(...)` and named in questions as
    /// `named(...)`.
    fn external_text_as(&mut self, shown: &str, how: &str, pieces: Vec<Value>) -> Val {
        // Shown with the arguments of the calls the values came from, and
        // named in questions without them.
        fn join(pieces: &[Value], show: &dyn Fn(&Value) -> String) -> String {
            let text = pieces.iter().map(show).collect::<Vec<_>>().join(", ");
            if text.len() > 120 {
                format!("...{:08x}", fnv(&text) as u32)
            } else {
                text
            }
        }
        fn named(v: &Value) -> String {
            match v {
                Value::Object(o) if value::is_external(&o.class) => value::question_label(o),
                Value::Tuple(items) => items.iter().map(named).collect::<Vec<_>>().join(" "),
                other => other.to_string(),
            }
        }
        let origin = format!("{shown}({})", join(&pieces, &ToString::to_string));
        self.external(&origin)?;
        let result = value::external_named(&origin, &format!("{how}({})", join(&pieces, &named)));
        if pieces.iter().any(|v| !value::described_by_text(v)) {
            value::set_opaque_args(&result, pieces);
        }
        self.external_seen(&result);
        Some(result)
    }

    /// `l <sym> r` where a side is a value from outside the analyzed code:
    /// an external value named by the operator and its operands, like the
    /// text of external values (`external_text`).
    fn external_operator(&mut self, sym: &str, l: Value, r: Value) -> Val {
        fn short(text: String) -> String {
            if text.len() > 120 {
                format!("...{:08x}", fnv(&text) as u32)
            } else {
                text
            }
        }
        fn named(v: &Value) -> String {
            match v {
                Value::Object(o) if value::is_external(&o.class) => value::question_label(o),
                Value::Tuple(items) => {
                    format!(
                        "({})",
                        items.iter().map(named).collect::<Vec<_>>().join(", ")
                    )
                }
                other => other.to_string(),
            }
        }
        let origin = short(format!("({l} {sym} {r})"));
        self.external(&origin)?;
        let result = value::external_named(
            &origin,
            &short(format!("({} {sym} {})", named(&l), named(&r))),
        );
        if !value::described_by_text(&l) || !value::described_by_text(&r) {
            value::set_opaque_args(&result, vec![l, r]);
        }
        self.external_seen(&result);
        Some(result)
    }

    /// An input Explore made up for a class that is not one of the
    /// analyzed code (`<input>.UUID`), nor a module-level object.
    fn made_up_outside(&self, o: &value::Object) -> bool {
        let short = value::placeholder_label(&o.class);
        let enums = self.snap.enums();
        let named = |k: &String| k.rsplit('.').next() == Some(short);
        value::is_synthesized(&o.class)
            && !short.starts_with("module-level ")
            && !short.contains(['.', ' '])
            && !enums.records.keys().any(named)
            && !enums.classes.keys().any(named)
    }

    /// `sep.join(items)` where the items are str or values from outside the
    /// analyzed code, at least one from outside, or `items` is itself such
    /// a value: the text of those values (`external_text`). `None` when
    /// something else is joined.
    fn joined_outside(&mut self, sep: &str, items: &Value) -> Option<Val> {
        let outside = |v: &Value| matches!(v, Value::Object(o) if value::is_external(&o.class));
        if outside(items) {
            return Some(self.external_text("join", vec![Value::str(sep), items.clone()]));
        }
        let items = items.seq_items()?;
        if !items.iter().any(outside) || !items.iter().all(|v| outside(v) || as_str(v).is_some()) {
            return None;
        }
        Some(self.external_text("join", vec![Value::str(sep), Value::tuple(items)]))
    }

    /// `value[key]` of an external value: an external value of its own,
    /// the same one for the same key until the item is assigned.
    /// `o[key]` of an external value `o`.
    fn external_subscript(&mut self, o: &value::Object, key: &Value) -> Val {
        match external_key_text(key) {
            Some(text) => self.external_item(o, &text),
            // Under a key from outside (`data[name]`, both from outside): an
            // item named by the key, while the code wrote no item that key
            // could be equal to.
            None if let Value::Object(k) = key
                && value::is_external(&k.class)
                && !value::assigned_attrs(o)
                    .iter()
                    .any(|(n, _)| n.starts_with('[')) =>
            {
                let label = value::placeholder_label(&k.class);
                let text = if label.len() > 60 {
                    format!("<...#{:08x}>", fnv(label) as u32)
                } else {
                    format!("<{label}>")
                };
                self.external_item(o, &text)
            }
            None => {
                self.unknown("an item of a value from outside the analyzed code under this key")
            }
        }
    }

    fn external_item(&mut self, o: &value::Object, key: &str) -> Val {
        let name = format!("[{key}]");
        if let Some(v) = o.get(&name) {
            // An item the code wrote (`o[key] = v`): a dict gives it back
            // as written; another outside object may convert or copy it
            // (`frame["col"] = [1, 2]` reads back as a `pandas.Series`).
            if !value::is_grown(o, &name, &v) && !value::is_outside_dict(o) {
                return self.unknown(
                    "reading back an item written into a value from outside the analyzed code: what that object gives back is not known",
                );
            }
            self.external_seen(&v);
            return Some(v);
        }
        match o.grow_item(key) {
            Some(v) => {
                self.external_seen(&v);
                Some(v)
            }
            None => self.unknown("a long chain of values from outside the analyzed code"),
        }
    }

    /// `id(v)`: the same number for the same object and different numbers
    /// for different objects while the run lasts (the objects are kept),
    /// numbered in the order the run first asks. Only where `is` is known:
    /// not for a value from outside the analyzed code, nor for an int, a
    /// float, a str or a tuple, which the interpreter may share.
    fn identity(&mut self, v: &Value) -> Val {
        const KEPT: usize = 10_000;
        let is = |a: &Value| matches!(value::identical(a, v), Flow::Value(Value::Bool(true)));
        if let Some(i) = self.ids.iter().position(is) {
            return Some(Value::Int(object_id(i)));
        }
        let decided = matches!(value::identical(v, v), Flow::Value(Value::Bool(true)))
            && !matches!(v, Value::Tuple(_));
        if !decided || self.ids.len() >= KEPT {
            return self.unknown(
                "id() of this value is not known: the interpreter may share it, or it comes from outside the analyzed code",
            );
        }
        self.ids.push(v.clone());
        self.notes.insert(
            "id() gives each object a number in the order the run first asks for it, the same in both versions when they ask in the same order".into(),
        );
        Some(Value::Int(object_id(self.ids.len() - 1)))
    }

    /// Notes that the run got `v` from outside the analyzed code at this
    /// point. What an outside object gives depends on what was done to it
    /// before (`q.put(x)` and then `q.get()`), so two versions' external
    /// values stand for the same thing only when both got the same ones in
    /// the same order.
    fn external_seen(&mut self, v: &Value) {
        const KEPT: usize = 2_000;
        if !matches!(v, Value::Object(o) if value::is_external(&o.class)) {
            return;
        }
        if self.external_log.len() < KEPT {
            self.external_log.push(v.clone());
        } else {
            self.external_log_full = true;
        }
    }

    /// The nearest base class of `class` that is outside the analyzed code
    /// (`class Panel(flask_admin.BaseView)`).
    fn outside_base(&self, class: &str) -> Option<String> {
        let enums = self.snap.enums();
        let mut todo = vec![class];
        let mut seen = 0;
        while let Some(c) = todo.pop() {
            seen += 1;
            if seen > 64 {
                return None;
            }
            let Some(def) = enums.record_def(c) else {
                continue;
            };
            for b in &def.bases {
                if enums.record_def(b).is_none() {
                    return Some(b.clone());
                }
                todo.push(b);
            }
        }
        None
    }

    /// Every base class of `class` that is outside the analyzed code.
    fn outside_bases(&self, class: &str) -> Vec<String> {
        let enums = self.snap.enums();
        let mut found = Vec::new();
        let mut todo = vec![class];
        let mut seen = 0;
        while let Some(c) = todo.pop() {
            seen += 1;
            if seen > 64 {
                break;
            }
            let Some(def) = enums.record_def(c) else {
                continue;
            };
            for b in &def.bases {
                if enums.record_def(b).is_none() {
                    found.push(b.clone());
                } else {
                    todo.push(b);
                }
            }
        }
        found
    }

    /// What `o` inherits under `attr` from its base class outside the
    /// analyzed code: an external value, the same one on every read. It
    /// keeps the object as where it came from, so two versions' values are
    /// the same only when the object's class and data are.
    fn inherited_outside(&mut self, o: &std::rc::Rc<value::Object>, attr: &str) -> Option<Value> {
        let base = self.outside_base(&o.class)?;
        self.external_of_object(
            o,
            attr,
            format!(
                "an attribute or method inherited from {base}, a base class outside the analyzed code, was used"
            ),
        )
    }

    /// The external value that reading `attr` on `o` gives when code
    /// outside the analyzed code decides it (an inherited attribute, a
    /// class attribute that holds an outside value, which may be a
    /// descriptor): the same one on every read, and it carries the object.
    fn external_of_object(
        &mut self,
        o: &std::rc::Rc<value::Object>,
        attr: &str,
        note: String,
    ) -> Option<Value> {
        let key = (std::rc::Rc::as_ptr(o) as usize, attr.to_owned());
        if let Some((_, v)) = self.inherited.get(&key) {
            let v = v.clone();
            self.external_seen(&v);
            return Some(v);
        }
        let v = self.external(&format!("{} object.{attr}", o.class))?;
        value::set_opaque_args(&v, vec![Value::Object(o.clone())]);
        self.notes.insert(note);
        self.inherited.insert(key, (o.clone(), v.clone()));
        self.external_seen(&v);
        Some(v)
    }

    /// What reading a class attribute that holds `held` gives: Python's
    /// descriptor protocol (`__get__`) for objects of the analyzed code.
    /// `obj` is the object the attribute is read on, `None` for a read on
    /// the class itself. `Ok(None)`: `held` is not a descriptor, and the
    /// read gives it as it is.
    fn descriptor_get(
        &mut self,
        held: &Value,
        obj: Option<&Value>,
        class: &str,
        attr: &str,
        depth: usize,
    ) -> R<Option<Val>> {
        let Value::Object(d) = held else {
            return Ok(None);
        };
        if value::is_placeholder(&d.class) {
            // A value from outside the analyzed code may be a descriptor:
            // what it gives for an object depends on that object.
            return Ok(match obj {
                Some(Value::Object(o)) if !value::is_placeholder(&o.class) => {
                    Some(self.external_of_object(
                        o,
                        attr,
                        "a class attribute that holds a value from outside the analyzed code was read on an object: it may be a descriptor".into(),
                    ))
                }
                _ => None,
            });
        }
        let get = self
            .snap
            .enums()
            .find_method(&d.class, "__get__")
            .map(|(s, _)| s);
        let Some(get) = get else {
            if self.outside_base(&d.class).is_some() {
                return Ok(Some(self.unknown(format!(
                    "class attribute .{attr} holds an object whose base class is outside the analyzed code: it may be a descriptor"
                ))));
            }
            return Ok(None);
        };
        let args = vec![
            Some(held.clone()),
            Some(obj.cloned().unwrap_or(Value::None)),
            Some(Value::Class(class.into())),
        ];
        let kwargs = Vec::new();
        self.invoke(&get, Binding::Call { args, kwargs }, depth + 1)
            .map(Some)
    }

    /// A method whose decorators made an object of it (`@lazy def
    /// name(self)`, where `lazy` is a class): what reading it gives.
    /// `Ok(None)` when the decorators give a function or cannot be applied.
    fn decorated_descriptor(
        &mut self,
        symbol: &str,
        obj: Option<&Value>,
        class: &str,
        attr: &str,
        depth: usize,
    ) -> R<Option<Val>> {
        let saved = self.reason.clone();
        let Ok(held @ Value::Object(_)) = self.decorated(symbol, depth)? else {
            self.reason = saved;
            return Ok(None);
        };
        Ok(Some(
            match self.descriptor_get(&held, obj, class, attr, depth)? {
                Some(v) => v,
                None => Some(held),
            },
        ))
    }

    /// The class attribute `name` of `class` when it is written as a call
    /// (`size = Header("size")`): such a value may be a descriptor.
    fn class_call_attr(&mut self, class: &str, name: &str, depth: usize) -> R<Option<Value>> {
        let snap = self.snap;
        let Some((owner, [start, end])) = snap.enums().class_expr(class, name) else {
            return Ok(None);
        };
        let is_call = snap
            .enums()
            .records
            .get(&owner)
            .and_then(|rec| snap.parsed_module(&rec.module))
            .and_then(|module| {
                let range = TextRange::new(start.into(), end.into());
                assigned_value(super::effective_body(&module.ast.body), range)
            })
            .is_some_and(|expr| matches!(expr, Expr::Call(_)));
        if !is_call {
            return Ok(None);
        }
        let saved = self.reason.clone();
        let v = self.class_expr_value(class, name, false, depth)?;
        self.reason = saved;
        Ok(v.flatten())
    }

    /// A call of `base.__init__`, which is outside the analyzed code, on
    /// `o`: nothing of it is known but its arguments, which the object
    /// keeps.
    fn outside_init(
        &mut self,
        o: &value::Object,
        base: &str,
        args: Vec<Val>,
        kwargs: Vec<(String, Val)>,
    ) -> Val {
        let mut known = Vec::new();
        for a in args {
            known.push(a?);
        }
        for (k, v) in kwargs {
            known.push(Value::tuple(vec![Value::str(&k), v?]));
        }
        value::note_outside_init(o, base, known);
        self.external_note();
        self.notes.insert(
            "calls outside the analyzed code are assumed not to change the objects passed to them"
                .into(),
        );
        Some(Value::None)
    }

    /// `Model(name=..., n=...)` of a pydantic `BaseModel` subclass of the
    /// analyzed code whose classes define no validator but
    /// `@model_validator(mode="after")` ones, no `model_config`, `Config`,
    /// alias or hook. When every field given a value gets one pydantic
    /// keeps unchanged (exactly `str`, `int`, `float`, `bool`, `None` where
    /// optional, a `Literal` choice, a member of a declared `Enum`, an
    /// instance of a declared model, any value for `Any`) that meets its
    /// `Field` bounds (`ge`, `gt`, `le`, `lt`, `min_length`, `max_length`),
    /// and every required field is given, those fields and the constant
    /// defaults of the others (a fresh `[]` or `{}` for `default_factory=
    /// list` or `dict`) are set, and the after-validators to call on the
    /// object are returned. Otherwise the call may convert a value or raise
    /// a validation error, and nothing is set: reading a field stays
    /// unknown.
    fn pydantic_fields(
        &mut self,
        obj: &value::Object,
        class: &str,
        kwargs: &[(String, Val)],
    ) -> Option<Vec<String>> {
        const BASES: &[&str] = &["pydantic.BaseModel", "pydantic.main.BaseModel"];
        let enums = self.snap.enums();
        let outside = self.outside_bases(class);
        if outside.is_empty() || !outside.iter().all(|b| BASES.contains(&b.as_str())) {
            return None;
        }
        // Methods decorated `@model_validator(mode="after")`, base first,
        // which pydantic calls on the object once its fields are set.
        let mut after: Vec<String> = Vec::new();
        // The classes of the analyzed code from `class` up, then their
        // bodies from the base down, so a subclass's field wins.
        let mut chain = Vec::new();
        let mut todo = vec![class.to_owned()];
        while let Some(c) = todo.pop() {
            if chain.len() > 16 {
                return None;
            }
            let Some(def) = enums.record_def(&c) else {
                continue;
            };
            // Fields from several bases follow the MRO, not modeled here.
            if def.bases.len() > 1 {
                return None;
            }
            todo.extend(def.bases.iter().cloned());
            chain.push((c, def.module.clone()));
        }
        // (annotation, default) by field name, with each one's module.
        let mut fields: Vec<(String, &Expr, Option<&Expr>, String)> = Vec::new();
        for (c, module) in chain.iter().rev() {
            let m = self.snap.parsed_module(module)?;
            let short = c.rsplit('.').next().unwrap_or(c);
            let body = super::effective_body(&m.ast.body)
                .into_iter()
                .find_map(|s| match s {
                    Stmt::ClassDef(cd) if cd.name.as_str() == short => Some(&cd.body),
                    _ => None,
                })?;
            for st in body {
                match st {
                    Stmt::FunctionDef(fd) => {
                        let hook = matches!(
                            fd.name.as_str(),
                            "__init__"
                                | "__new__"
                                | "__setattr__"
                                | "__getattr__"
                                | "__getattribute__"
                                | "model_post_init"
                                | "__get_pydantic_core_schema__"
                                | "__pydantic_init_subclass__"
                        );
                        let after_validator = match fd.decorator_list.as_slice() {
                            [d] => match &d.expression {
                                Expr::Call(c) => {
                                    dotted(&c.func).is_some_and(|p| {
                                        enums.resolve(module, &p).is_some_and(|f| {
                                            f.starts_with("pydantic.")
                                                && f.ends_with(".model_validator")
                                        })
                                    }) && c.arguments.args.is_empty()
                                        && matches!(c.arguments.keywords.as_slice(), [k]
                                            if k.arg.as_ref().is_some_and(|a| a.as_str() == "mode")
                                                && matches!(&k.value, Expr::StringLiteral(m) if m.value.to_str() == "after"))
                                }
                                _ => false,
                            },
                            _ => false,
                        };
                        if after_validator {
                            after.retain(|n| n != fd.name.as_str());
                            after.push(fd.name.to_string());
                            continue;
                        }
                        let validates = fd.decorator_list.iter().any(|d| {
                            let e = match &d.expression {
                                Expr::Call(c) => c.func.as_ref(),
                                e => e,
                            };
                            dotted(e)
                                .and_then(|p| p.last().copied())
                                .is_some_and(|n| n.contains("validator") || n == "model_serializer")
                        });
                        if hook || validates {
                            return None;
                        }
                    }
                    Stmt::ClassDef(cd) if cd.name.as_str() == "Config" => return None,
                    Stmt::Assign(a)
                        if a.targets.iter().any(
                            |t| matches!(t, Expr::Name(n) if n.id.as_str() == "model_config"),
                        ) =>
                    {
                        return None;
                    }
                    Stmt::AnnAssign(a) => {
                        let Expr::Name(n) = a.target.as_ref() else {
                            continue;
                        };
                        let name = n.id.as_str();
                        if name == "model_config" {
                            return None;
                        }
                        let classvar = match a.annotation.as_ref() {
                            Expr::Subscript(s) => {
                                dotted(&s.value).is_some_and(|p| p.last() == Some(&"ClassVar"))
                            }
                            e => dotted(e).is_some_and(|p| p.last() == Some(&"ClassVar")),
                        };
                        // Underscored names are private attributes.
                        if classvar || name.starts_with('_') {
                            continue;
                        }
                        // An alias changes the keyword a field takes.
                        if let Some(Expr::Call(c)) = a.value.as_deref()
                            && c.arguments.keywords.iter().any(|k| {
                                k.arg.as_ref().is_some_and(|k| {
                                    matches!(
                                        k.as_str(),
                                        "alias" | "validation_alias" | "alias_priority"
                                    )
                                })
                            })
                        {
                            return None;
                        }
                        fields.retain(|f| f.0 != name);
                        fields.push((
                            name.to_owned(),
                            a.annotation.as_ref(),
                            a.value.as_deref(),
                            module.clone(),
                        ));
                    }
                    _ => {}
                }
            }
        }
        // Every keyword must name a field: others are ignored or rejected
        // depending on the configuration.
        if kwargs
            .iter()
            .any(|(k, _)| !fields.iter().any(|f| &f.0 == k))
        {
            return None;
        }
        // A literal, a module constant or an Enum member, as a bound or a
        // default.
        let bound = |module: &str, e: &Expr| -> Option<Value> {
            literal(e).or_else(|| {
                let parts = dotted(e)?;
                let full = enums.resolve(module, &parts)?;
                enums
                    .constant(&full)
                    .or_else(|| enums.member_by_symbol(&full))
                    .or_else(|| stdlib_constant(&full))
            })
        };
        // What a field's right-hand side says: whether it is required, its
        // default when that is a constant, and the constraints a given
        // value must meet (`None` when it sets something not modeled).
        struct Spec {
            required: bool,
            default: Option<Value>,
            checks: Option<Vec<(String, Value)>>,
        }
        let spec = |module: &str, d: Option<&Expr>| -> Spec {
            let Some(d) = d else {
                return Spec {
                    required: true,
                    default: None,
                    checks: Some(Vec::new()),
                };
            };
            let field = match d {
                Expr::Call(c)
                    if dotted(&c.func).and_then(|p| p.last().copied()) == Some("Field") =>
                {
                    c
                }
                Expr::Call(_) => {
                    return Spec {
                        required: false,
                        default: None,
                        checks: None,
                    };
                }
                e => {
                    return Spec {
                        required: false,
                        default: bound(module, e),
                        checks: Some(Vec::new()),
                    };
                }
            };
            let mut required = true;
            let mut default = None;
            let mut checks = Some(Vec::new());
            match field.arguments.args.first() {
                Some(Expr::EllipsisLiteral(_)) | None => {}
                Some(e) => {
                    required = false;
                    default = bound(module, e);
                }
            }
            if field.arguments.args.len() > 1 {
                checks = None;
            }
            for k in field.arguments.keywords.iter() {
                let Some(arg) = k.arg.as_ref() else {
                    checks = None;
                    continue;
                };
                match arg.as_str() {
                    "default" => {
                        required = false;
                        default = bound(module, &k.value);
                    }
                    // A fresh empty container for each object.
                    "default_factory" => {
                        required = false;
                        default = match &k.value {
                            Expr::Name(n) if enums.resolve(module, &[n.id.as_str()]).is_none() => {
                                match n.id.as_str() {
                                    "list" => Some(Value::list(Vec::new())),
                                    "dict" => Some(Value::dict(Vec::new())),
                                    _ => None,
                                }
                            }
                            _ => None,
                        };
                    }
                    "description" | "title" | "examples" | "json_schema_extra" | "deprecated"
                    | "repr" | "exclude" => {}
                    "ge" | "gt" | "le" | "lt" | "min_length" | "max_length" => {
                        match (bound(module, &k.value), checks.as_mut()) {
                            (Some(b @ (Value::Int(_) | Value::Float(_))), Some(cs)) => {
                                cs.push((arg.to_string(), b))
                            }
                            _ => checks = None,
                        }
                    }
                    _ => checks = None,
                }
            }
            Spec {
                required,
                default,
                checks,
            }
        };
        // Whether pydantic keeps `v` as it is for `ann`.
        fn kept(me: &Interp<'_>, module: &str, ann: &Expr, v: &Value) -> bool {
            match ann {
                Expr::NoneLiteral(_) => matches!(v, Value::None),
                Expr::BinOp(b) if b.op == Operator::BitOr => {
                    kept(me, module, &b.left, v) || kept(me, module, &b.right, v)
                }
                Expr::Subscript(s) => {
                    let Some(parts) = dotted(&s.value) else {
                        return false;
                    };
                    let typing = me.snap.enums().resolve(module, &parts).and_then(|f| {
                        f.strip_prefix("typing.")
                            .or_else(|| f.strip_prefix("typing_extensions."))
                            .map(str::to_owned)
                    });
                    let items: Vec<&Expr> = match s.slice.as_ref() {
                        Expr::Tuple(t) => t.elts.iter().collect(),
                        e => vec![e],
                    };
                    match typing.as_deref() {
                        Some("Optional") => {
                            matches!(v, Value::None) || kept(me, module, items[0], v)
                        }
                        Some("Union") => items.iter().any(|e| kept(me, module, e, v)),
                        // The same kind and value: `Literal[1]` takes no `True`.
                        Some("Literal") => items.iter().any(|e| {
                            literal(e).is_some_and(|l| {
                                std::mem::discriminant(&l) == std::mem::discriminant(v)
                                    && matches!(
                                        value::compare(CmpOp::Eq, &l, v),
                                        Flow::Value(Value::Bool(true))
                                    )
                            })
                        }),
                        _ => false,
                    }
                }
                Expr::Name(_) | Expr::Attribute(_) => {
                    let Some(parts) = dotted(ann) else {
                        return false;
                    };
                    let resolved = || me.snap.enums().resolve(module, &parts);
                    match (parts.as_slice(), v) {
                        // Outside text is a `str` (its length is not known,
                        // so a length bound is not met).
                        (["str"], v) if value::is_external_text(v) => true,
                        // Another value from outside is taken to be of the
                        // field's plain type (a JSON value, a database
                        // column), as the run notes.
                        (["str" | "int" | "float" | "bool"], Value::Object(o))
                            if value::is_external(&o.class) && !value::is_external_text(v) =>
                        {
                            true
                        }
                        (["str"], Value::Str(_))
                        | (["int"], Value::Int(_) | Value::BigInt(_))
                        | (["float"], Value::Float(_))
                        | (["bool"], Value::Bool(_)) => true,
                        ([.., "Any"], _) => resolved()
                            .is_some_and(|f| f == "typing.Any" || f == "typing_extensions.Any"),
                        (_, Value::Enum(m)) => resolved().is_some_and(|f| f == m.class),
                        // A model instance is not validated again.
                        (_, Value::Object(o)) if !value::is_placeholder(&o.class) => {
                            resolved().is_some_and(|f| f == o.class)
                                && me.outside_bases(&o.class).iter().all(|b| {
                                    matches!(
                                        b.as_str(),
                                        "pydantic.BaseModel" | "pydantic.main.BaseModel"
                                    )
                                })
                                && !me.outside_bases(&o.class).is_empty()
                        }
                        _ => false,
                    }
                }
                _ => false,
            }
        }
        // Whether `v` meets a constraint; `None` is not checked.
        let meets = |v: &Value, (c, b): &(String, Value)| -> bool {
            let (op, x) = match (c.as_str(), v) {
                (_, Value::None) => return true,
                ("ge", Value::Int(_) | Value::BigInt(_) | Value::Float(_)) => {
                    (CmpOp::GtE, v.clone())
                }
                ("gt", Value::Int(_) | Value::BigInt(_) | Value::Float(_)) => {
                    (CmpOp::Gt, v.clone())
                }
                ("le", Value::Int(_) | Value::BigInt(_) | Value::Float(_)) => {
                    (CmpOp::LtE, v.clone())
                }
                ("lt", Value::Int(_) | Value::BigInt(_) | Value::Float(_)) => {
                    (CmpOp::Lt, v.clone())
                }
                ("min_length" | "max_length", Value::Str(_)) => match value::length(v) {
                    Flow::Value(n) => (
                        if c == "min_length" {
                            CmpOp::GtE
                        } else {
                            CmpOp::LtE
                        },
                        n,
                    ),
                    _ => return false,
                },
                _ => return false,
            };
            matches!(value::compare(op, &x, b), Flow::Value(Value::Bool(true)))
        };
        // A value that pydantic would convert, or that fails validation, or
        // a required field not given: the call may raise, so nothing is set.
        let mut set = Vec::new();
        let mut assumed = false;
        for (name, ann, default, module) in &fields {
            let s = spec(module, *default);
            match kwargs.iter().find(|(k, _)| k == name) {
                Some((_, Some(v))) => {
                    let Some(checks) = &s.checks else {
                        return None;
                    };
                    if !kept(self, module, ann, v) || !checks.iter().all(|c| meets(v, c)) {
                        return None;
                    }
                    assumed |= matches!(v, Value::Object(o)
                        if value::is_external(&o.class) && !value::is_external_text(v));
                    set.push((name.clone(), v.clone()));
                }
                Some((_, None)) => return None,
                None if s.required => return None,
                // pydantic does not check defaults.
                None => {
                    if let Some(d) = s.default {
                        set.push((name.clone(), d));
                    }
                }
            }
        }
        if assumed {
            self.notes.insert(
                "values from outside the analyzed code given to pydantic fields of a plain type are assumed to be of that type".into(),
            );
        }
        for (name, v) in set {
            obj.set(&name, v);
        }
        Some(
            after
                .iter()
                .filter_map(|n| enums.find_method(class, n).map(|(s, _)| s))
                .collect(),
        )
    }

    /// Whether an exception says that an object lacks an attribute or an
    /// operation while its class has a base class outside the analyzed
    /// code, which may provide it.
    fn about_outside_base(&mut self, exc: &str, msg: &str) -> bool {
        // An abstract class that cannot be instantiated is the
        // evaluator's own, checked answer.
        if !matches!(exc, "AttributeError" | "TypeError")
            || msg.starts_with("Can't instantiate abstract class")
        {
            return false;
        }
        if self.outside_based.is_none() {
            let enums = self.snap.enums();
            let names = enums
                .records
                .keys()
                .filter(|c| self.outside_base(c).is_some())
                .map(|c| c.rsplit('.').next().unwrap_or(c).to_owned())
                .collect();
            self.outside_based = Some(names);
        }
        let names = self.outside_based.as_ref().expect("built above");
        !names.is_empty()
            && msg
                .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                .any(|word| names.contains(word))
    }

    /// See [`Interp::about_outside_base`]: the outcome is unknown.
    fn outside_base_misuse(&mut self, msg: &str) -> String {
        let reason = format!(
            "this use of an object whose class has a base class outside the analyzed code is not known ({msg})"
        );
        self.unknown(reason.clone());
        reason
    }

    /// A yes/no question about a value from outside the analyzed code
    /// (`bool(resp.ok)`, `cfg.log is None`). A scenario or exploration
    /// answers it with a stub named `?question`; unanswered, it is listed
    /// so that exploration can try both answers.
    fn decide(&mut self, about: &[String], question: &str) -> Option<bool> {
        let key = format!("?{question}");
        match self.stubs.get(&key) {
            Some(v) => {
                let answer = v.truthy();
                self.answered_about(about, key);
                Some(answer)
            }
            None => {
                // A later call at the same place (`get()#2` after
                // `get()#1`) gets the answer given for an earlier one: the
                // outside call gives the same each time. Only for the
                // first few calls, so that a loop asking each time ends.
                if let Some((used, answer)) = self.earlier_answer(&key) {
                    self.answered_about(about, used);
                    return Some(answer);
                }
                if !self.questions.contains(&key) {
                    self.questions.push(key);
                }
                None
            }
        }
    }

    /// [`Interp::decide`] for a question of a family (see
    /// `external_compare`): a stub for the question itself answers it,
    /// then one for the whole family (or for the same family about an
    /// earlier call). Unanswered, the question is listed, and the family
    /// too once two of its questions were asked. A family of `x == 'a'`
    /// questions (`plain` is the question's value) can also be answered
    /// with a value: `x` is that value, so the question is whether it
    /// equals the question's.
    fn decide_in(
        &mut self,
        about: &[String],
        question: &str,
        family: Option<&str>,
        plain: Option<&crate::model::Lit>,
    ) -> Option<bool> {
        let Some(family) = family else {
            return self.decide(about, question);
        };
        let members = self.family_members.entry(family.to_owned()).or_default();
        if !members.iter().any(|m| m == question) && members.len() < 2 {
            members.push(question.to_owned());
        }
        let several = members.len() > 1;
        let key = format!("?{question}");
        if self.stubs.contains_key(&key) || self.earlier_answer(&key).is_some() {
            return self.decide(about, question);
        }
        let family_key = format!("?{family}");
        let answer = match self.stubs.get(&family_key) {
            Some(v) => Some((family_key.clone(), v.clone())),
            None => self.earlier_stub(&family_key),
        };
        if let Some((k, v)) = answer {
            let answer = match (&v, plain) {
                (Value::Bool(b), _) => *b,
                (v, Some(p)) => lit_of(v).and_then(|v| v.equals(p)).unwrap_or(false),
                (v, None) => v.truthy(),
            };
            self.answered_about(about, k);
            return Some(answer);
        }
        let answer = self.decide(about, question);
        // One question alone is no family: listing it would take a place
        // of the questions Explore tries next.
        if answer.is_none() && several && !self.questions.contains(&family_key) {
            self.questions.push(family_key);
        }
        answer
    }

    /// The answer to the same question about an earlier call at the same
    /// place (the same text but for the `#n` call counts), and its key.
    fn earlier_answer(&self, key: &str) -> Option<(String, bool)> {
        self.earlier_stub(key).map(|(k, v)| (k, v.truthy()))
    }

    /// [`Interp::earlier_answer`] as the stub's value.
    fn earlier_stub(&self, key: &str) -> Option<(String, Value)> {
        const MAX_FOLLOWED: u32 = 8;
        // The text with each `#n` call count blanked, and the counts.
        fn family(key: &str) -> (String, Vec<u32>) {
            let mut out = String::with_capacity(key.len());
            let mut counts = Vec::new();
            let mut chars = key.chars().peekable();
            while let Some(c) = chars.next() {
                out.push(c);
                if c == '#' {
                    let mut n = String::new();
                    while let Some(d) = chars.peek().filter(|d| d.is_ascii_digit()) {
                        n.push(*d);
                        chars.next();
                    }
                    counts.push(n.parse().unwrap_or(0));
                }
            }
            (out, counts)
        }
        let (mine, counts) = family(key);
        if counts.is_empty() || counts.iter().any(|&n| n > MAX_FOLLOWED) {
            return None;
        }
        self.stubs
            .iter()
            .filter(|(k, _)| k.starts_with('?') && k.as_str() != key)
            .filter(|(k, _)| {
                let (theirs, their_counts) = family(k);
                theirs == mine && their_counts.iter().zip(&counts).all(|(a, b)| a <= b)
            })
            .min_by(|a, b| a.0.cmp(b.0))
            .map(|(k, v)| (k.clone(), v.clone()))
    }

    /// Note that the run relied on the answer to `key`, a question about
    /// the values `about`.
    fn answered_about(&mut self, about: &[String], key: String) {
        self.assumed();
        if !self.answered.iter().any(|(k, _)| *k == key) {
            self.answered.push((key, about.to_vec()));
        }
    }

    /// A stub's value taken in place of an outside call.
    fn stub_used(&mut self, call: StubCall) {
        self.assumed();
        self.stub_calls.push(call);
    }

    /// The run takes a value given for something outside the analyzed
    /// code (see [`RunResult::assumed_at`]).
    fn assumed(&mut self) {
        if self.assumed_at.is_none() {
            self.assumed_at = Some(self.cells.len());
        }
    }

    /// Record what an answered question meant (see [`RunResult::facts`]).
    fn note_fact(&mut self, key: String, about: &[String], fact: crate::model::Fact, answer: bool) {
        let [about] = about else { return };
        if self.facts.iter().any(|f| f.key == key && f.about == *about) {
            return;
        }
        self.facts.push(crate::model::QuestionFact {
            key,
            about: about.clone(),
            fact,
            answer,
        });
    }

    /// The answer a run uses for a plain question about `about`: the
    /// stub's, unless it cannot fit the answers the run already used about
    /// the same value (`bool(x)` false, then `x == 'dev'`), where the
    /// other answer follows from them.
    fn fitting_answer(&self, about: &[String], fact: &crate::model::Fact, answer: bool) -> bool {
        let [about] = about else { return answer };
        let earlier: Vec<&crate::model::QuestionFact> =
            self.facts.iter().filter(|f| f.about == *about).collect();
        if earlier.is_empty() {
            return answer;
        }
        let with = |a: bool| {
            let new = crate::model::QuestionFact {
                key: String::new(),
                about: about.clone(),
                fact: fact.clone(),
                answer: a,
            };
            let mut all = earlier.clone();
            all.push(&new);
            crate::model::facts_fit(&all)
        };
        if with(answer) == Some(false) && with(!answer) == Some(true) {
            !answer
        } else {
            answer
        }
    }

    /// `x in (a, b)` with `x` from outside: `x == a`, then `x == b`, as
    /// Python compares, so the questions are the ones `x == a` asks.
    fn external_member(&mut self, x: &Value, items: &[Value]) -> Flow {
        for item in items {
            if let (Value::Object(a), Value::Object(b)) = (x, item)
                && std::rc::Rc::ptr_eq(a, b)
            {
                return Flow::Value(Value::Bool(true));
            }
            match self.external_compare(ast::CmpOp::Eq, x, item) {
                Flow::Value(v) if v.truthy() => return Flow::Value(Value::Bool(true)),
                Flow::Value(_) => {}
                other => return other,
            }
        }
        Flow::Value(Value::Bool(false))
    }

    /// Where key `k` is in dict `d`. A key from outside the analyzed code
    /// is found by one `==` question per key, in order (the same object is
    /// itself), as `x in (a, b)` is: a dict compares keys with `==` once
    /// their hashes match, and values equal to a str or a number hash as it
    /// does.
    fn dict_find(&mut self, d: &value::DictObj, k: &Value) -> Result<Option<usize>, Flow> {
        let outside = |v: &Value| matches!(v, Value::Object(o) if value::is_external(&o.class));
        if !outside(k) && !d.borrow().iter().any(|(key, _)| outside(key)) {
            return value::dict_find(&d.borrow(), k);
        }
        let keys: Vec<Value> = d.borrow().iter().map(|(key, _)| key.clone()).collect();
        for (i, key) in keys.iter().enumerate() {
            if let (Value::Object(a), Value::Object(b)) = (k, key)
                && std::rc::Rc::ptr_eq(a, b)
            {
                return Ok(Some(i));
            }
            // Two plain keys compare as the dict compares them.
            if !outside(k) && !outside(key) {
                if value::dict_find(&[(key.clone(), Value::None)], k)?.is_some() {
                    return Ok(Some(i));
                }
                continue;
            }
            let (l, r) = if outside(k) { (k, key) } else { (key, k) };
            match self.external_compare(ast::CmpOp::Eq, l, r) {
                Flow::Value(v) if v.truthy() => return Ok(Some(i)),
                Flow::Value(_) => {}
                other => return Err(other),
            }
        }
        Ok(None)
    }

    /// `{"a": 1, "b": 2}[x]` with `x` from outside the analyzed code, or a
    /// plain key in a dict that holds such keys: one `==` question per key.
    fn outside_key_item(&mut self, obj: &Value, key: &Value) -> Option<R<Val>> {
        let Value::Dict(d) = obj else { return None };
        let outside = |v: &Value| matches!(v, Value::Object(o) if value::is_external(&o.class));
        if !matches!(d.kind, value::DictKind::Plain | value::DictKind::Ordered)
            || !(outside(key) || d.borrow().iter().any(|(k, _)| outside(k)))
        {
            return None;
        }
        Some(match self.dict_find(d, key) {
            Ok(Some(i)) => Ok(Some(d.borrow()[i].1.clone())),
            Ok(None) => Err(Abort::Raise {
                exc: "KeyError".into(),
                msg: key.to_string(),
            }),
            Err(flow) => self.flow(flow),
        })
    }

    /// `d[k] = v`: a key from outside the analyzed code, or a key put next
    /// to one, is found as [`Interp::dict_find`] finds it (by questions).
    fn dict_store(&mut self, d: &std::rc::Rc<value::DictObj>, k: Value, v: Value) -> R<()> {
        let found = match self.dict_find(d, &k) {
            Ok(found) => found,
            Err(e) => {
                self.must(e)?;
                return Ok(());
            }
        };
        let mut items = d.borrow_mut();
        match found {
            Some(i) => items[i].1 = v,
            None if items.len() >= value::MAX_ITEMS => {
                drop(items);
                self.must(value::too_long())?;
            }
            None => items.push((k, v)),
        }
        Ok(())
    }

    /// A comparison with a path (`p == q`, `p is None`): two paths whose
    /// texts are known compare by their parts; a path is never equal to,
    /// nor the same object as, a plain value. `None` when it is a question.
    fn path_compare(&self, op: ast::CmpOp, l: &Value, r: &Value) -> Option<Flow> {
        let (lp, rp) = (self.path_info(l), self.path_info(r));
        let negate = matches!(op, ast::CmpOp::NotEq | ast::CmpOp::IsNot);
        let equality = matches!(
            op,
            ast::CmpOp::Eq | ast::CmpOp::NotEq | ast::CmpOp::Is | ast::CmpOp::IsNot
        );
        match (lp, rp) {
            (Some(a), Some(b)) => {
                let (Some(x), Some(y)) = (&a.text, &b.text) else {
                    return None;
                };
                // Two path objects: `is` holds only for the same one.
                if matches!(op, ast::CmpOp::Is | ast::CmpOp::IsNot) {
                    return Some(Flow::Value(Value::Bool(negate)));
                }
                let parts = |t: &str| match pathlib::attribute(t, "parts") {
                    Some(pathlib::Read::Parts(p)) => p,
                    _ => Vec::new(),
                };
                let order = parts(x).cmp(&parts(y));
                let answer = match op {
                    ast::CmpOp::Eq => order.is_eq(),
                    ast::CmpOp::NotEq => order.is_ne(),
                    ast::CmpOp::Lt => order.is_lt(),
                    ast::CmpOp::LtE => order.is_le(),
                    ast::CmpOp::Gt => order.is_gt(),
                    ast::CmpOp::GtE => order.is_ge(),
                    _ => return None,
                };
                Some(Flow::Value(Value::Bool(answer)))
            }
            (Some(_), None) | (None, Some(_)) => {
                let other = if lp.is_some() { r } else { l };
                let plain = matches!(
                    other,
                    Value::None
                        | Value::Bool(_)
                        | Value::Int(_)
                        | Value::BigInt(_)
                        | Value::Float(_)
                        | Value::Str(_)
                        | Value::Tuple(_)
                        | Value::List(_)
                        | Value::Dict(_)
                        | Value::Set(..)
                );
                (equality && plain).then(|| Flow::Value(Value::Bool(negate)))
            }
            (None, None) => None,
        }
    }

    /// A comparison with a value from outside the analyzed code: the same
    /// object is itself; otherwise a question, when the other side is a
    /// plain value that can be written down.
    fn external_compare(&mut self, op: ast::CmpOp, l: &Value, r: &Value) -> Flow {
        let label = |v: &Value| match v {
            Value::Object(o) if value::is_external(&o.class) || value::is_synthesized(&o.class) => {
                Some(value::question_label(o))
            }
            _ => None,
        };
        let text = |v: &Value| -> Option<String> {
            if let Some(l) = label(v) {
                return Some(l);
            }
            match v {
                Value::None | Value::Bool(_) | Value::Int(_) | Value::Float(_) => {
                    Some(v.to_string())
                }
                Value::Str(s) if s.len() <= 40 => Some(v.to_string()),
                Value::Enum(m) => Some(m.symbol()),
                Value::Tuple(items) if items.len() <= 6 => {
                    let simple = items.iter().all(|x| {
                        matches!(x, Value::None | Value::Bool(_) | Value::Int(_))
                            || matches!(x, Value::Str(s) if s.len() <= 20)
                    });
                    simple.then(|| v.to_string())
                }
                // A longer text: its start and a hash of all of it.
                Value::Str(s) => {
                    let start: String = s.chars().take(30).collect();
                    let mut h = std::collections::hash_map::DefaultHasher::new();
                    std::hash::Hash::hash(&**s, &mut h);
                    let h = std::hash::Hasher::finish(&h) as u32;
                    Some(format!("{}...#{h:08x}", Value::str(&start)))
                }
                // A small container of plain values, written out.
                Value::List(_) | Value::Set(..) | Value::Dict(_) => {
                    let t = v.to_string();
                    (t.len() <= 80 && !t.contains('<')).then_some(t)
                }
                _ => None,
            }
        };
        // `x is self`: whether the value from outside is an object of the
        // analyzed code (one it was given, as a framework hands a route
        // back in its scope) is a question about that object's class.
        let identity = |v: &Value| -> Option<String> {
            match v {
                Value::Object(o) if !value::is_placeholder(&o.class) => {
                    Some(format!("<{} object>", o.class))
                }
                _ => None,
            }
        };
        let text = |v: &Value| -> Option<String> {
            text(v).or_else(|| {
                matches!(op, ast::CmpOp::Is | ast::CmpOp::IsNot)
                    .then(|| identity(v))
                    .flatten()
            })
        };
        if let (Value::Object(a), Value::Object(b)) = (l, r)
            && std::rc::Rc::ptr_eq(a, b)
        {
            return match op {
                ast::CmpOp::Is | ast::CmpOp::Eq => Flow::Value(Value::Bool(true)),
                ast::CmpOp::IsNot | ast::CmpOp::NotEq => Flow::Value(Value::Bool(false)),
                _ => Flow::Unknown(
                    "ordering a value from outside the analyzed code against itself".into(),
                ),
            };
        }
        if let Some(answer) = self.path_compare(op, l, r) {
            return answer;
        }
        let (Some(a), Some(b)) = (text(l), text(r)) else {
            return Flow::Unknown(
                "comparing a value from outside the analyzed code with this value is not known"
                    .into(),
            );
        };
        // `!=`, `is not` and `not in` are the negation of one question.
        let (word, negate) = match op {
            ast::CmpOp::Eq => ("==", false),
            ast::CmpOp::NotEq => ("==", true),
            ast::CmpOp::Is => ("is", false),
            ast::CmpOp::IsNot => ("is", true),
            ast::CmpOp::In => ("in", false),
            ast::CmpOp::NotIn => ("in", true),
            ast::CmpOp::Lt => ("<", false),
            ast::CmpOp::LtE => ("<=", false),
            ast::CmpOp::Gt => (">", false),
            ast::CmpOp::GtE => (">=", false),
        };
        // The values a question is about, with the arguments of their calls.
        let origin = |v: &Value| match v {
            Value::Object(o) if value::is_placeholder(&o.class) => {
                Some(value::placeholder_label(&o.class).to_owned())
            }
            _ => None,
        };
        let about: Vec<String> = [origin(l), origin(r)].into_iter().flatten().collect();
        // Outside text is a str: never None, and never equal to a number,
        // a bool or a tuple.
        if let Some(other) = match (value::is_external_text(l), value::is_external_text(r)) {
            (true, false) => Some(r),
            (false, true) => Some(l),
            _ => None,
        } {
            let unequal = match word {
                "is" => matches!(other, Value::None),
                "==" => matches!(
                    other,
                    Value::None
                        | Value::Bool(_)
                        | Value::Int(_)
                        | Value::Float(_)
                        | Value::Tuple(_)
                ),
                _ => false,
            };
            if unequal {
                return Flow::Value(Value::Bool(negate));
            }
        }
        // Known to be None: equal to nothing else.
        if let (Some(x), None) | (None, Some(x)) = (label(l), label(r))
            && self
                .stubs
                .get(&format!("?{x} is None"))
                .is_some_and(Value::truthy)
            && matches!(word, "==" | "is")
        {
            let key = format!("?{x} is None");
            self.answered_about(&about, key.clone());
            self.note_fact(
                key,
                &about,
                crate::model::Fact::Eq(crate::model::Lit::None),
                true,
            );
            self.known_equal.insert(x, crate::model::Lit::None);
            let other = if label(l).is_some() { r } else { l };
            return Flow::Value(Value::Bool(matches!(other, Value::None) != negate));
        }
        let question = format!("{a} {word} {b}");
        // `x == lit` and `x is None`: what the answer means.
        let plain = match (label(l), label(r)) {
            (Some(x), None) => lit_of(r).map(|v| (x, v)),
            (None, Some(x)) => lit_of(l).map(|v| (x, v)),
            _ => None,
        }
        .filter(|(_, v)| word == "==" || (word == "is" && *v == crate::model::Lit::None));
        if let Some((x, v)) = &plain {
            // Equal to a plain value already: the answer follows.
            if let Some(known) = self.known_equal.get(x)
                && let Some(answer) = known.equals(v)
            {
                let key = format!("?{question}");
                self.answered_about(&about, key.clone());
                self.note_fact(key, &about, crate::model::Fact::Eq(v.clone()), answer);
                return Flow::Value(Value::Bool(answer != negate));
            }
        }
        // The family the question belongs to, where questions differ only
        // in a plain value: `'K' in cfg` for each key a loop checks,
        // `action == 'x'` for each case of a dispatch. One answer for all
        // of them ("every key is there", "none is"; "equal to the first
        // value compared") reaches past the next question.
        let family = match (word, label(l), label(r)) {
            ("in", None, Some(_)) if matches!(l, Value::Str(_) | Value::Int(_)) => {
                Some(format!("* in {b}"))
            }
            ("==", Some(_), None) if plain.is_some() => Some(format!("{a} == *")),
            ("==", None, Some(_)) if plain.is_some() => Some(format!("{b} == *")),
            _ => None,
        };
        let plain_value = plain.as_ref().map(|(_, v)| v.clone());
        match self.decide_in(&about, &question, family.as_deref(), plain_value.as_ref()) {
            Some(answer) => {
                let mut answer = answer;
                if let Some((x, v)) = plain {
                    let fact = crate::model::Fact::Eq(v.clone());
                    answer = self.fitting_answer(&about, &fact, answer);
                    self.note_fact(format!("?{question}"), &about, fact, answer);
                    if answer {
                        self.known_equal.insert(x, v);
                    }
                }
                Flow::Value(Value::Bool(answer != negate))
            }
            None => Flow::Unknown(unanswered(&question)),
        }
    }

    /// A call outside the analyzed code is assumed to return.
    fn external_note(&mut self) {
        self.notes.insert(
            "a call outside the analyzed code was made; an exception there is not modeled".into(),
        );
    }

    fn step(&mut self) -> R<()> {
        self.steps += 1;
        if self.steps > self.limits.max_steps {
            return Err(Abort::Budget(format!(
                "step budget of {} exceeded",
                self.limits.max_steps
            )));
        }
        // A walk over a value gave up: its result is not used.
        if let Some(stop) = value::stopped() {
            return Err(Abort::Budget(stop.reason()));
        }
        // The run read state that is not known (see `value::poison_all`).
        if let Some(why) = watch::poison_hit() {
            return Err(Abort::Budget(why));
        }
        Ok(())
    }

    fn path(&mut self, f: &Frame<'s>, range: TextRange, tag: u8) -> String {
        let key = (
            f.symbol.clone(),
            u32::from(range.start()),
            u32::from(range.end()),
            tag,
        );
        if let Some(p) = self.path_cache.get(&key) {
            return p.clone();
        }
        let shared = self.snap.lookups();
        if let Some(p) = shared.and_then(|s| {
            s.paths
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .get(&key)
                .cloned()
        }) {
            self.path_cache.insert(key, p.clone());
            return p;
        }
        let p = match tag {
            b'c' => find_path(f.root, range, &|n| matches!(n, AnyNodeRef::ExprCall(_))),
            b'r' => find_path(f.root, range, &|n| matches!(n, AnyNodeRef::StmtReturn(_))),
            b'a' => find_path(f.root, range, &|n| {
                matches!(n, AnyNodeRef::StmtAugAssign(_))
            }),
            _ => find_path(f.root, range, &|_| true),
        }
        .unwrap_or_else(|| "?".into());
        if let Some(s) = shared {
            s.paths
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .insert(key.clone(), p.clone());
        }
        self.path_cache.insert(key, p.clone());
        p
    }

    fn id(&mut self, f: &Frame<'s>, tag: &str, range: TextRange, pred: u8) -> String {
        let path = self.path(f, range, pred);
        format!("{}:{tag}:{}@{path}", self.snap_prefix(), f.symbol)
    }

    fn snap_prefix(&self) -> &'static str {
        // Ids are scoped to the snapshot they were computed in (ADR 0003).
        self.snap.prefix()
    }

    #[allow(clippy::too_many_arguments)]
    fn record(
        &mut self,
        f: &Frame<'s>,
        id: String,
        kind: NodeKind,
        label: String,
        v: &R<Val>,
        provenance: Provenance,
    ) {
        // A module-level expression's own cells belong to no function,
        // and what the import runs is not the run's own branches.
        if matches!(f.root, AnyNodeRef::ModModule(_)) || self.importing > 0 {
            return;
        }
        let n = self.occurrences.entry(id.clone()).or_insert(0);
        *n += 1;
        let occurrence = *n;
        let (status, value, reason) = match v {
            Ok(Some(x)) => match self.traced(x) {
                Ok(copy) => (CellStatus::Value, copy, None),
                Err(why) => (CellStatus::Unknown, None, Some(why)),
            },
            Ok(None) => (CellStatus::Unknown, None, self.reason.clone()),
            Err(Abort::Raise { exc, msg }) => {
                (CellStatus::Error, None, Some(format!("{exc}: {msg}")))
            }
            Err(Abort::Budget(r)) => (CellStatus::Unknown, None, Some(r.clone())),
        };
        self.cells.push(Cell {
            id,
            function: f.symbol.clone(),
            kind,
            label,
            status,
            value,
            reason,
            provenance,
            occurrence,
        });
    }

    /// Invoke `symbol`; a nested call whose result is unknown, with no
    /// deeper unknown call to blame, is recorded as a place a stub can fill.
    fn invoke(&mut self, symbol: &str, binding: Binding, depth: usize) -> R<Val> {
        let before = self.unknown_calls.len();
        // With an unknown argument (or `self`), deeper unknown calls are
        // consequences: this call is the place to stub.
        let unknown_arg = match &binding {
            Binding::Named(ps) => ps.iter().any(|p| p.1.is_none()),
            Binding::Call { args, kwargs } => {
                args.iter().any(Option::is_none) || kwargs.iter().any(|(_, v)| v.is_none())
            }
        };
        // `self` of `__init__` is the object being built: when `__init__`
        // stops, the constructor's result is unknown, so only the other
        // arguments matter.
        let skip = usize::from(symbol.ends_with(".__init__"));
        // Parameters that receive a mutable object (`None`: a parameter
        // that cannot be named, such as an extra positional argument).
        let mutable_params: Vec<(Option<String>, Value)> = {
            let names = self.snap.function(symbol).map(|(def, _, _)| {
                let p = &def.parameters;
                let positional: Vec<String> = p
                    .posonlyargs
                    .iter()
                    .chain(p.args.iter())
                    .map(|a| a.parameter.name.id.to_string())
                    .collect();
                let keyword: Vec<String> = positional
                    .iter()
                    .cloned()
                    .chain(p.kwonlyargs.iter().map(|a| a.parameter.name.id.to_string()))
                    .collect();
                (
                    positional,
                    keyword,
                    p.vararg.as_ref().map(|a| a.name.id.to_string()),
                    p.kwarg.as_ref().map(|a| a.name.id.to_string()),
                )
            });
            match &binding {
                Binding::Named(ps) => ps
                    .iter()
                    .filter_map(|p| {
                        p.1.as_ref()
                            .filter(|v| is_mutable(v))
                            .map(|v| (Some(p.0.clone()), v.clone()))
                    })
                    .collect(),
                Binding::Call { args, kwargs } => {
                    let mut out = Vec::new();
                    for (i, a) in args.iter().enumerate().skip(skip) {
                        if let Some(a) = a.as_ref().filter(|a| is_mutable(a)) {
                            // An extra positional argument goes into `*args`
                            // (a tuple), so only a direct parameter counts.
                            let direct = names.as_ref().and_then(|(pos, _, _, _)| pos.get(i));
                            let name = names.as_ref().and_then(|(pos, _, var, _)| {
                                pos.get(i).cloned().or_else(|| var.clone())
                            });
                            let v = if direct.is_some() {
                                a.clone()
                            } else {
                                Value::None
                            };
                            out.push((name, v));
                        }
                    }
                    for (k, v) in kwargs {
                        if let Some(v) = v.as_ref().filter(|v| is_mutable(v)) {
                            let direct = names
                                .as_ref()
                                .and_then(|(_, kw, _, _)| kw.iter().find(|n| *n == k));
                            let name = names.as_ref().and_then(|(_, kw, _, kwarg)| {
                                kw.iter()
                                    .find(|n| *n == k)
                                    .cloned()
                                    .or_else(|| kwarg.clone())
                            });
                            let v = if direct.is_some() {
                                v.clone()
                            } else {
                                Value::None
                            };
                            out.push((name, v));
                        }
                    }
                    out
                }
            }
        };
        // The object an `__init__` builds, with the name of its `self`.
        let init_self = match (&binding, skip) {
            (Binding::Call { args, .. }, 1) => match args.first() {
                Some(Some(Value::Object(o))) => self
                    .snap
                    .function(symbol)
                    .and_then(|(def, _, _)| {
                        let p = &def.parameters;
                        p.posonlyargs.iter().chain(p.args.iter()).next()
                    })
                    .map(|a| (a.parameter.name.id.to_string(), o.clone())),
                _ => None,
            },
            _ => None,
        };
        self.init_kept = false;
        self.frame_blocked = false;
        self.frame_stop = None;
        let r = self.invoke_body(symbol, binding, depth);
        let blocked = std::mem::take(&mut self.frame_blocked);
        let stop = self.frame_stop.take();
        // Whether a stopped callee could have changed state the caller reads,
        // from where it stopped on (what it did before is known).
        let (changes_args, changes_module) = if blocked && matches!(r, Ok(None)) {
            match self.mutation.mutated_after_detail(self.snap, symbol, stop) {
                None => (true, true),
                Some(changed) => {
                    // Parameters only given new attribute values: when the
                    // argument is a plain object, those attributes become
                    // unknown and the rest of it stays known.
                    let mut lazy: Vec<(std::rc::Rc<value::Object>, &BTreeSet<String>)> = Vec::new();
                    // Objects it may have changed in any way.
                    let mut changed_whole: Vec<Value> = Vec::new();
                    for (name, v) in &mutable_params {
                        // An object only this call held (`f(argv[1:])`):
                        // nothing can read its state afterwards.
                        if unreachable_after(v, &mutable_params, &self.stub_calls) {
                            continue;
                        }
                        let Some(name) = name else {
                            changed_whole.push(v.clone());
                            continue;
                        };
                        let (attrs, held) = (changed.attrs.get(name), changed.held.get(name));
                        if changed.whole.contains(name) {
                            changed_whole.push(v.clone());
                        } else if attrs.is_some() || held.is_some() {
                            match v {
                                Value::Object(o)
                                    if o.kind == value::ObjectKind::Plain
                                        && !self.snap.enums().is_custom(&o.class)
                                        && attrs.into_iter().flatten().all(|a| {
                                            self.snap.enums().property_setter(&o.class, a).is_none()
                                        })
                                        // Objects held in attributes it
                                        // stores itself (not a property's).
                                        && held.into_iter().flatten().all(|a| {
                                            self.snap.enums().find_method(&o.class, a).is_none()
                                        }) =>
                                {
                                    if let Some(attrs) = attrs {
                                        lazy.push((o.clone(), attrs));
                                    }
                                    // `self.items.append(x)`: the list
                                    // `self.items` holds may change, and
                                    // `self` keeps its other attributes.
                                    let stored = o.attrs.quiet();
                                    for a in held.into_iter().flatten() {
                                        if let Some((_, x)) = stored.iter().find(|(k, _)| k == a)
                                            && is_mutable(x)
                                        {
                                            changed_whole.push(x.clone());
                                        }
                                    }
                                }
                                _ => changed_whole.push(v.clone()),
                            }
                        }
                    }
                    // A stopped `__init__` keeps its object when, from the
                    // stop on, it may only give it new attribute values.
                    let mut kept = false;
                    if let Some((name, o)) = &init_self
                        && !changed.whole.contains(name)
                        && o.kind == value::ObjectKind::Plain
                        && !self.snap.enums().is_custom(&o.class)
                        && changed
                            .held
                            .get(name)
                            .into_iter()
                            .flatten()
                            .all(|a| self.snap.enums().find_method(&o.class, a).is_none())
                    {
                        let attrs = changed.attrs.get(name);
                        if attrs.is_none_or(|attrs| {
                            attrs
                                .iter()
                                .all(|a| self.snap.enums().property_setter(&o.class, a).is_none())
                        }) {
                            kept = true;
                            if let Some(attrs) = attrs {
                                lazy.push((o.clone(), attrs));
                            }
                            // The objects its attributes held at the stop
                            // that it may still change.
                            let stored = o.attrs.quiet();
                            for a in changed.held.get(name).into_iter().flatten() {
                                if let Some((_, x)) = stored.iter().find(|(k, _)| k == a)
                                    && is_mutable(x)
                                {
                                    changed_whole.push(x.clone());
                                }
                            }
                        }
                    }
                    let changes_module = changed.whole.contains(super::mutation::EXTERNAL);
                    // The state of those objects, and of all they reach,
                    // is unknown from here on: the caller goes on, and
                    // stops only where it reads them (which also keeps it
                    // from reading them through other names).
                    let whole = !changed_whole.is_empty()
                        && (depth == 0
                            || changes_module
                            || !value::poison_all(
                                &changed_whole,
                                &format!(
                                    "{symbol} stopped before finishing ({}) after receiving a mutable object, so that object's state is unknown",
                                    self.reason.clone().unwrap_or_default()
                                ),
                            ));
                    if !whole {
                        self.init_kept = kept;
                        let why = format!(
                            "{symbol} stopped before finishing ({}) and may have set it",
                            self.reason.clone().unwrap_or_default()
                        );
                        for (o, attrs) in lazy {
                            for a in attrs {
                                o.set_unknown(a, why.clone());
                            }
                        }
                    }
                    (whole, changes_module)
                }
            }
        } else {
            (false, false)
        };
        // An unknown result whose side effects are all known: the caller
        // may go on after a statement call.
        self.contained_unknown = matches!(r, Ok(None)) && !changes_args && !changes_module;
        if matches!(r, Ok(None)) && !self.contained_unknown {
            self.uncontained_invokes += 1;
        }
        // A function of the analyzed code that stopped on its own, not
        // because of a deeper unknown call: a stub for the whole call can
        // fill it (a stub returns a value and changes nothing).
        let stub_place = depth > 0
            && matches!(r, Ok(None))
            && (unknown_arg || self.unknown_calls.len() == before)
            && self.snap.function(symbol).is_some()
            // `__init__` and other dunders shape objects: never stubbed.
            && !symbol.rsplit('.').next().is_some_and(|n| n.starts_with("__"));
        if stub_place {
            self.unknown_calls.truncate(before);
            if !self.unknown_calls.iter().any(|s| s == symbol) {
                self.unknown_calls.push(symbol.to_owned());
            }
        }
        if depth > 0 && !mutable_params.is_empty() && changes_args {
            // It may have changed the objects it received only partly: the
            // caller cannot go on with them.
            return Err(Abort::Budget(format!(
                "{symbol} stopped before finishing ({}) after receiving a mutable object, so that object's state is unknown",
                self.reason.clone().unwrap_or_default()
            )));
        }
        r
    }

    /// `install.is_idempotent`: an attribute code set on a function, on
    /// the value itself or on what the decorators of a module-level
    /// function return. `None` when no code set it, `Some(None)` when
    /// that is not known.
    fn func_attr(&mut self, fv: &value::FuncVal, name: &str, depth: usize) -> R<Option<Val>> {
        if fv.attrs_unknown() {
            return Ok(Some(self.unknown(FUNC_ATTRS_WHY)));
        }
        if let Some(v) = fv.attr(name) {
            return Ok(Some(Some(v)));
        }
        if !self.decorators_replace(fv) {
            return Ok(None);
        }
        Ok(match self.decorated(&fv.symbol, depth)? {
            Ok(Value::Func(d)) if d.attrs_unknown() => Some(self.unknown(FUNC_ATTRS_WHY)),
            Ok(Value::Func(d)) => d.attr(name).map(Some),
            _ => None,
        })
    }

    /// A function value that stands for what its decorators made of the
    /// `def` (not the undecorated function a decorator holds).
    fn decorators_replace(&self, fv: &value::FuncVal) -> bool {
        !fv.raw
            && fv.bound.is_none()
            && fv.captured.is_empty()
            && fv.lambda.is_none()
            && fv.partial.is_empty()
            && self.snap.function(&fv.symbol).is_some_and(|(def, _, _)| {
                def.decorator_list
                    .iter()
                    .any(|d| !is_method_kind_decorator(&d.expression))
            })
    }

    /// What the decorators of a module-level `def` made of it, or the text
    /// of the first decorator the simulation cannot apply.
    fn decorated(&mut self, symbol: &str, depth: usize) -> R<Result<Value, String>> {
        if let Some(v) = self.decorated_objects.get(symbol) {
            return Ok(Ok(v.clone()));
        }
        let Some((def, _, module)) = self.snap.function(symbol) else {
            return Ok(Err(symbol.to_owned()));
        };
        let module_name = self.snap.module_of(symbol).unwrap_or_default().to_owned();
        let mut value = Value::Func(std::rc::Rc::new(value::FuncVal {
            symbol: symbol.to_owned(),
            captured: Vec::new(),
            bound: None,
            raw: true,
            lambda: None,
            partial: Vec::new(),
            partial_kwargs: Vec::new(),
            attrs: Default::default(),
        }));
        let saved = self.reason.take();
        for d in def.decorator_list.iter().rev() {
            if is_method_kind_decorator(&d.expression) {
                continue;
            }
            let first = self.first_cause.clone();
            let (calls, logged) = (self.unknown_calls.len(), self.external_log.len());
            match self.decorate_static(&module_name, &d.expression, value.clone(), depth)? {
                Some(v) => value = v,
                // A decorator that registers the function and gives it
                // back: the function is the same one, whatever else the
                // decorator did.
                None if self.hands_back(&module_name, &d.expression)
                    && matches!(value, Value::Func(_)) =>
                {
                    if let Value::Func(fv) = &value {
                        fv.set_attr(value::FUNC_ATTRS_UNKNOWN, Value::None);
                    }
                    let why = self.reason.take();
                    // What the decorator did happened at import time and
                    // is no part of this run.
                    self.first_cause = first;
                    self.unknown_calls.truncate(calls);
                    self.external_log.truncate(logged);
                    self.notes.insert(format!(
                        "decorator @{} gives back the function it is given; what else it does was not followed{}",
                        &module.text[d.expression.range()],
                        why.map(|w| format!(" ({w})")).unwrap_or_default()
                    ));
                }
                // `self.reason` holds why the decorator gave no value.
                None => return Ok(Err(module.text[d.expression.range()].to_owned())),
            }
        }
        if self.reason.is_none() {
            self.reason = saved;
        }
        if let Value::Object(d) = &value
            && !value::is_placeholder(&d.class)
        {
            // A class attribute is told its name when the class is made.
            if self.snap.is_method(symbol)
                && let Some((owner, name)) = symbol.rsplit_once('.')
                && !self.set_name(&value, owner, name, depth)?
            {
                return Ok(Err(module.text[def.name.range()].to_owned()));
            }
            self.decorated_objects
                .insert(symbol.to_owned(), value.clone());
        }
        Ok(Ok(value))
    }

    /// Whether the decorator `expr` is a function of the analyzed code
    /// that always gives back the function it is given (`@register`), or
    /// a call of one that returns such a function (`@register("name")`).
    /// Why the method `symbol` may not be the one its class holds: a class
    /// decorator may replace methods (`for k, v in vars(cls).items():
    /// setattr(cls, k, wrap(v))`). A decorator of the analyzed code that
    /// only gives the class back (registering it, reading its name) leaves
    /// them alone.
    fn replaced_method(&self, symbol: &str) -> Option<String> {
        if !self.snap.is_method(symbol) {
            return None;
        }
        let (class, _) = symbol.rsplit_once('.')?;
        let def = self.snap.enums().record_def(class)?;
        def.class_decorators.iter().find_map(|(name, called)| {
            let alone = name == "enum.unique"
                || self.snap.function(name).is_some_and(|(d, _, _)| {
                    if *called {
                        returns_class_keeper(d)
                    } else {
                        keeps_class(d)
                    }
                });
            (!alone).then(|| {
                format!(
                    "class decorator @{name} of {class} may replace its methods, which is not followed"
                )
            })
        })
    }

    /// Whether the decorator of `symbol` written `text` is not a function
    /// or class of the analyzed code (`@click.pass_context`, `@app.route`,
    /// `@cli.command()` of a group made by code from elsewhere).
    fn outside_decorator(&self, symbol: &str, text: &str) -> bool {
        let Some((def, _, module)) = self.snap.function(symbol) else {
            return false;
        };
        // Over a generator function such a decorator changes how it is
        // called (`@asyncio.coroutine`, `@types.coroutine`, a test fixture):
        // the generator object the function gives as written is not what
        // its callers get.
        if is_generator(&def.body) {
            return false;
        }
        let Some(d) = def
            .decorator_list
            .iter()
            .find(|d| &module.text[d.expression.range()] == text)
        else {
            return false;
        };
        let head = match &d.expression {
            Expr::Call(c) => c.func.as_ref(),
            other => other,
        };
        let Some(parts) = dotted(head) else {
            return false;
        };
        let module_name = self.snap.module_of(symbol).unwrap_or_default();
        !self
            .snap
            .enums()
            .resolve(module_name, &parts)
            .is_some_and(|full| {
                self.snap.function(&full).is_some() || self.snap.enums().record_def(&full).is_some()
            })
    }

    fn hands_back(&self, module: &str, expr: &Expr) -> bool {
        let (head, call) = match expr {
            Expr::Call(c) => (c.func.as_ref(), true),
            other => (other, false),
        };
        let Some(full) = dotted(head).and_then(|p| self.snap.enums().resolve(module, &p)) else {
            return false;
        };
        if self.snap.is_method(&full) {
            return false;
        }
        let Some((def, _, _)) = self.snap.function(&full) else {
            return false;
        };
        if call {
            returns_identity_decorator(def)
        } else {
            returns_first_parameter(def)
        }
    }

    /// `__qualname__` of the function `symbol`: its path inside its
    /// module, with `<locals>` after each enclosing function.
    pub(super) fn qualname(&self, symbol: &str) -> Option<String> {
        let module = self.snap.module_of(symbol)?;
        let rest = symbol.strip_prefix(module)?.strip_prefix('.')?;
        let parts: Vec<&str> = rest.split('.').collect();
        let mut prefix = module.to_owned();
        let mut out = String::new();
        for (i, part) in parts.iter().enumerate() {
            prefix.push('.');
            prefix.push_str(part);
            if !out.is_empty() {
                out.push('.');
            }
            out.push_str(part);
            if i + 1 < parts.len() {
                if self.snap.function(&prefix).is_some() {
                    out.push_str(".<locals>");
                } else if self.snap.enums().record_def(&prefix).is_none() {
                    return None;
                }
            }
        }
        Some(out)
    }

    /// `__qualname__` of a function or class value, when it is known.
    pub(super) fn qualname_of(&self, v: &Value) -> Option<Value> {
        match v {
            Value::Func(fv) if fv.attrs_unknown() => None,
            Value::Func(fv) => fv.attr("__qualname__").or_else(|| {
                (fv.partial.is_empty() && fv.partial_kwargs.is_empty())
                    .then(|| self.qualname(&fv.symbol))
                    .flatten()
                    .map(|q| Value::str(&q))
            }),
            Value::Class(c) => {
                let def = self.snap.enums().record_def(c)?;
                let rest = c.strip_prefix(def.module.as_str())?.strip_prefix('.')?;
                (!rest.contains('.')).then(|| Value::str(rest))
            }
            _ => None,
        }
    }

    /// `__doc__` of a function value, when it is known: a docstring of one
    /// line or `None`. Python 3.13 strips the indentation of the other
    /// lines, so a longer one depends on the version.
    pub(super) fn doc_of(&self, v: &Value) -> Option<Value> {
        let Value::Func(fv) = v else {
            return None;
        };
        if fv.attrs_unknown() {
            return None;
        }
        if let Some(d) = fv.attr("__doc__") {
            return Some(d);
        }
        if fv.attr("__wrapped__").is_some()
            || !fv.partial.is_empty()
            || !fv.partial_kwargs.is_empty()
        {
            return None;
        }
        if fv.lambda.is_some() {
            return Some(Value::None);
        }
        let (def, _, _) = self.snap.function(&fv.symbol)?;
        match def.body.first() {
            Some(Stmt::Expr(e)) => match &*e.value {
                Expr::StringLiteral(s) => {
                    let text = s.value.to_str();
                    (!text.contains('\n')).then(|| Value::str(text))
                }
                _ => Some(Value::None),
            },
            _ => Some(Value::None),
        }
    }

    /// `obj.__dict__` looked up by `key`: `Some(Some(v))` is the object's
    /// own attribute, `Some(None)` says it has none, `None` that this is
    /// not known (the reason is set).
    fn own_attr(&mut self, owner: &Value, key: &Value) -> Option<Option<Value>> {
        match (owner, key) {
            (Value::Object(o), Value::Str(name))
                if o.kind == value::ObjectKind::Plain
                    && !value::is_placeholder(&o.class)
                    && !o.unresolved
                    && !self
                        .snap
                        .enums()
                        .record_def(&o.class)
                        .is_some_and(|d| d.slots) =>
            {
                if let Some(v) = o.get(name) {
                    return Some(Some(v));
                }
                if let Some(why) = o.unknown_reason(name) {
                    self.unknown_attr(name, &why);
                    return None;
                }
                if self.outside_base(&o.class).is_some() {
                    self.unknown(format!(
                        "whether the object has an attribute '{name}' depends on a base class outside the analyzed code"
                    ));
                    return None;
                }
                Some(None)
            }
            _ => {
                self.unknown(format!(
                    "attribute .__dict__ of a {} is outside the simulation subset",
                    owner.type_name()
                ));
                None
            }
        }
    }

    /// `__set_name__(owner, name)` of an object a class body binds, as
    /// Python calls it when it makes the class. `false`: the call did not
    /// finish, and `self.reason` says why.
    fn set_name(&mut self, held: &Value, owner: &str, name: &str, depth: usize) -> R<bool> {
        let Value::Object(d) = held else {
            return Ok(true);
        };
        let Some((symbol, _)) = self.snap.enums().find_method(&d.class, "__set_name__") else {
            return Ok(true);
        };
        let args = vec![
            Some(held.clone()),
            Some(Value::Class(owner.into())),
            Some(Value::str(name)),
        ];
        let kwargs = Vec::new();
        Ok(self
            .invoke(&symbol, Binding::Call { args, kwargs }, depth + 1)?
            .is_some())
    }

    /// The class attribute `name` when it holds a data descriptor of the
    /// analyzed code (its class defines `__set__`): it is read before the
    /// object's own attributes.
    fn data_descriptor(&mut self, class: &str, name: &str, depth: usize) -> R<Option<Value>> {
        if self.snap.enums().class_expr(class, name).is_none() {
            return Ok(None);
        }
        let held = self.class_call_attr(class, name, depth)?;
        Ok(held.filter(|h| match h {
            Value::Object(d) => {
                !value::is_placeholder(&d.class)
                    && self.snap.enums().find_method(&d.class, "__set__").is_some()
            }
            _ => false,
        }))
    }

    fn invoke_body(&mut self, symbol: &str, binding: Binding, depth: usize) -> R<Val> {
        if depth >= self.limits.max_depth {
            return Err(Abort::Raise {
                exc: "RecursionError".into(),
                msg: "maximum recursion depth exceeded".into(),
            });
        }
        if let Some(why) = self.replaced_method(symbol) {
            return Ok(self.unknown(why));
        }
        let raw = std::mem::take(&mut self.raw_next);
        let entry = depth == 0 && self.entry_next.take().is_some_and(|e| e == symbol);
        let captured = self.pending_capture.take();
        let Some((def, root, module)) = self.snap.function(symbol) else {
            return Ok(self.unknown(format!("no source for {symbol}")));
        };
        if captured.is_none()
            && let Some((owner, _)) = symbol.rsplit_once('.')
            && self.snap.function(owner).is_some()
            && !self.snap.is_method(symbol)
        {
            // A nested function needs the variables of its enclosing call.
            return Ok(self.unknown(format!(
                "{symbol} is a nested function called without its enclosing scope"
            )));
        }
        if !raw && depth == 0 && captured.is_none() && self.is_contextmanager_fn(symbol) {
            return self.contextmanager_entry(symbol, binding, root, module);
        }
        // `cm(...)` of a `@contextmanager` function outside a `with`
        // statement: the manager, whose generator runs when a `with`
        // enters it.
        if !raw && captured.is_none() && !def.is_async && self.is_contextmanager_fn(symbol) {
            let (args, kwargs) = match binding {
                Binding::Call { args, kwargs } => (args, kwargs),
                Binding::Named(values) => match named_call(def, values) {
                    Some(call) => call,
                    None => {
                        return Ok(self.unknown(format!(
                            "the inputs of {symbol} cannot be passed to its manager (a *args or **kwargs value that is not known)"
                        )));
                    }
                },
            };
            let index = self.deferred_cms.len();
            self.deferred_cms
                .push(Some((symbol.to_owned(), args, kwargs)));
            let func = Value::Func(std::rc::Rc::new(value::FuncVal {
                symbol: symbol.to_owned(),
                captured: Vec::new(),
                bound: None,
                raw: true,
                lambda: None,
                partial: Vec::new(),
                partial_kwargs: Vec::new(),
                attrs: Default::default(),
            }));
            return Ok(Some(Value::Object(std::rc::Rc::new(value::Object {
                class: DEFERRED_CM.into(),
                kind: value::ObjectKind::Plain,
                frozen: false,
                eq: false,
                order: false,
                fields: Vec::new(),
                attrs: Tracked::new(vec![
                    ("(func)".into(), func),
                    ("(cm)".into(), Value::Int(index as i64)),
                ]),
                unresolved: false,
                unknown: Default::default(),
                custom: true,
            }))));
        }
        if !raw
            && def
                .decorator_list
                .iter()
                .any(|d| !is_method_kind_decorator(&d.expression))
        {
            // Call what the decorators made of the function.
            let marks = (
                self.first_cause.clone(),
                self.unknown_calls.len(),
                self.external_log.len(),
            );
            let value = match self.decorated(symbol, depth)? {
                Ok(v) => v,
                Err(text) => {
                    let why = match self.reason.take() {
                        Some(r) => format!("decorator @{text} could not be applied ({r})"),
                        None => format!("decorator @{text} is outside the simulation subset"),
                    };
                    // The function a scenario calls, behind a decorator from
                    // outside the analyzed code (`@click.pass_context`,
                    // `@app.route(...)`): both versions run it as written,
                    // what the decorator adds around it left out.
                    if entry && self.outside_decorator(symbol, &text) {
                        // Applying it happened at import time, no part of
                        // this run.
                        let (first, calls, logged) = marks;
                        self.first_cause = first;
                        self.unknown_calls.truncate(calls);
                        self.external_log.truncate(logged);
                        self.notes.insert(format!(
                            "{why}: {symbol} ran as written, without what the decorator adds around it"
                        ));
                        self.raw_next = true;
                        return self.invoke_body(symbol, binding, depth);
                    }
                    return Ok(self.unknown(why));
                }
            };
            // The decorators gave back the function itself: it runs with
            // the binding as it is.
            let itself = matches!(&value, Value::Func(fv)
                if fv.raw
                    && fv.symbol == symbol
                    && fv.bound.is_none()
                    && fv.captured.is_empty()
                    && fv.lambda.is_none()
                    && fv.partial.is_empty()
                    && fv.partial_kwargs.is_empty());
            if itself {
                self.raw_next = true;
                return self.invoke_body(symbol, binding, depth);
            }
            let (mut args, mut kwargs) = match binding {
                Binding::Call { args, kwargs } => (args, kwargs),
                Binding::Named(values) => match named_call(def, values) {
                    Some(call) => call,
                    None => {
                        return Ok(self.unknown(format!(
                            "the inputs of {symbol} cannot be passed through its decorators (a *args or **kwargs value that is not known)"
                        )));
                    }
                },
            };
            // The decorators made an object of a method (`@lazy def
            // name(self)`): Python reads it through the descriptor
            // protocol, and calls what the read gives.
            if matches!(value, Value::Object(_))
                && self.snap.is_method(symbol)
                && !def
                    .decorator_list
                    .iter()
                    .any(|d| is_method_kind_decorator(&d.expression))
            {
                let first = def
                    .parameters
                    .posonlyargs
                    .iter()
                    .chain(def.parameters.args.iter())
                    .next()
                    .map(|p| p.parameter.name.id.as_str());
                let receiver = if !args.is_empty() {
                    Some(args.remove(0))
                } else {
                    first
                        .and_then(|name| kwargs.iter().position(|(k, _)| k == name))
                        .map(|i| kwargs.remove(i).1)
                };
                if let Some(receiver) = receiver {
                    let Some(receiver) = receiver else {
                        return Ok(
                            self.unknown("the object a decorated method is read on is not known")
                        );
                    };
                    let (owner, attr) = symbol.rsplit_once('.').unwrap_or(("", symbol));
                    let class = match &receiver {
                        Value::Object(o) => o.class.to_string(),
                        _ => owner.to_owned(),
                    };
                    let got =
                        match self.descriptor_get(&value, Some(&receiver), &class, attr, depth)? {
                            Some(v) => v,
                            None => Some(value.clone()),
                        };
                    let Some(got) = got else {
                        return Ok(None);
                    };
                    if depth == 0 && args.is_empty() && kwargs.is_empty() {
                        // The entry of a run: reading the attribute is all
                        // that is certain.
                        let callable = match &got {
                            Value::Func(_) | Value::Class(_) => true,
                            Value::Object(o) => {
                                value::is_placeholder(&o.class)
                                    || self
                                        .snap
                                        .enums()
                                        .find_method(&o.class, "__call__")
                                        .is_some()
                            }
                            _ => false,
                        };
                        if callable {
                            return Ok(self.unknown(format!(
                                "the decorators of {symbol} make an object that gives a callable when read: whether it is then called is not known"
                            )));
                        }
                        return Ok(Some(got));
                    }
                    return self.call_value(&got, args, kwargs, depth);
                }
            }
            return self.call_value(&value, args, kwargs, depth);
        }
        // Calling an `async def` makes a coroutine; its body runs when it
        // is awaited (the entry function is run as an event loop would).
        if def.is_async && depth > 0 && !std::mem::take(&mut self.run_coroutine) {
            let (args, kwargs) = match binding {
                Binding::Call { args, kwargs } => (args, kwargs),
                Binding::Named(values) => (
                    Vec::new(),
                    values.into_iter().map(|(k, v, _, _)| (k, v)).collect(),
                ),
            };
            return Ok(Some(Value::Coro(std::rc::Rc::new(value::CoroVal {
                symbol: symbol.to_owned(),
                args,
                kwargs,
                captured,
                raw,
                awaited: std::cell::Cell::new(false),
            }))));
        }
        let mut frame = Frame {
            symbol: symbol.to_owned(),
            root,
            module,
            module_name: self.snap.module_of(symbol).unwrap_or_default().to_owned(),
            locals: local_names(def),
            imports: HashMap::new(),
            handling: None,
            env: HashMap::new(),
            blocked: None,
            current_stmt: None,
            globals: declared_globals(&def.body),
            cells: HashMap::new(),
            yields: None,
            watch: None,
            cm: None,
        };
        if self.importing == 0 {
            self.entered.entry(symbol.to_owned()).or_insert(false);
        }
        let p = &def.parameters;
        let positional: Vec<&ast::ParameterWithDefault> =
            p.posonlyargs.iter().chain(p.args.iter()).collect();
        let keyword_only: Vec<&ast::ParameterWithDefault> = p.kwonlyargs.iter().collect();
        let vararg = p.vararg.as_ref().map(|v| v.name.id.to_string());
        let kwarg = p.kwarg.as_ref().map(|v| v.name.id.to_string());
        let mut bound: Vec<(String, Val, Provenance, Option<String>)> = Vec::new();
        let short = symbol.rsplit('.').next().unwrap_or(symbol).to_owned();
        let type_error = |msg: String| Abort::Raise {
            exc: "TypeError".into(),
            msg,
        };
        match binding {
            Binding::Named(values) => {
                bound = values;
                // A classmethod run as an entry: `cls` is its class.
                if let Some((owner, name)) = symbol.rsplit_once('.')
                    && self
                        .snap
                        .enums()
                        .record_def(owner)
                        .and_then(|r| r.methods.get(name))
                        .is_some_and(|k| k == "classmethod")
                    && let Some(first) = positional.first()
                    && !bound
                        .iter()
                        .any(|b| b.0 == first.parameter.name.id.as_str())
                {
                    bound.insert(
                        0,
                        (
                            first.parameter.name.id.to_string(),
                            Some(Value::Class(owner.into())),
                            Provenance::Default,
                            None,
                        ),
                    );
                }
                // A scenario may leave *args and **kwargs out: they are empty.
                if let Some(v) = &vararg
                    && !bound.iter().any(|b| &b.0 == v)
                {
                    bound.push((
                        v.clone(),
                        Some(Value::tuple(Vec::new())),
                        Provenance::Default,
                        None,
                    ));
                }
                if let Some(k) = &kwarg
                    && !bound.iter().any(|b| &b.0 == k)
                {
                    bound.push((
                        k.clone(),
                        Some(Value::dict(Vec::new())),
                        Provenance::Default,
                        None,
                    ));
                }
            }
            Binding::Call { args, kwargs } => {
                let mut extra = Vec::new();
                for (i, v) in args.into_iter().enumerate() {
                    match positional.get(i) {
                        Some(pd) => bound.push((
                            pd.parameter.name.id.to_string(),
                            v,
                            Provenance::Computed,
                            None,
                        )),
                        None if vararg.is_some() => extra.push(v),
                        None => {
                            return Err(type_error(format!(
                                "{short}() takes {} positional arguments but more were given",
                                positional.len()
                            )));
                        }
                    }
                }
                if let Some(v) = &vararg {
                    let items: Option<Vec<Value>> = extra.into_iter().collect();
                    bound.push((
                        v.clone(),
                        items.map(Value::tuple),
                        Provenance::Computed,
                        None,
                    ));
                }
                let mut rest: Vec<(Value, Value)> = Vec::new();
                let mut rest_known = true;
                for (name, v) in kwargs {
                    let posonly = p
                        .posonlyargs
                        .iter()
                        .any(|pd| pd.parameter.name.id.as_str() == name);
                    let named = !posonly
                        && (positional
                            .iter()
                            .any(|pd| pd.parameter.name.id.as_str() == name)
                            || keyword_only
                                .iter()
                                .any(|pd| pd.parameter.name.id.as_str() == name));
                    if named {
                        if bound.iter().any(|b| b.0 == name) {
                            return Err(type_error(format!(
                                "{short}() got multiple values for argument '{name}'"
                            )));
                        }
                        bound.push((name, v, Provenance::Computed, None));
                    } else if kwarg.is_some() {
                        match v {
                            Some(v) => rest.push((Value::str(&name), v)),
                            None => rest_known = false,
                        }
                    } else if posonly {
                        return Err(type_error(format!(
                            "{short}() got some positional-only arguments passed as keyword arguments: '{name}'"
                        )));
                    } else {
                        return Err(type_error(format!(
                            "{short}() got an unexpected keyword argument '{name}'"
                        )));
                    }
                }
                if let Some(k) = &kwarg {
                    bound.push((
                        k.clone(),
                        rest_known.then(|| Value::dict(rest)),
                        Provenance::Computed,
                        None,
                    ));
                }
                for pd in positional.iter().chain(keyword_only.iter()) {
                    let name = pd.parameter.name.id.to_string();
                    if bound.iter().any(|b| b.0 == name) {
                        continue;
                    }
                    let evaluated = captured.iter().flatten().find_map(|(k, v)| {
                        (k.strip_prefix(DEFAULT_KEY) == Some(name.as_str()))
                            .then(|| v.clone())
                            .flatten()
                    });
                    match pd.default.as_deref() {
                        Some(_) if evaluated.is_some() => {
                            bound.push((name, evaluated, Provenance::Default, None))
                        }
                        Some(d) => {
                            let known = self
                                .default_value(&frame, d)
                                .or_else(|| self.module_object_default(&frame, d, depth))
                                .or_else(|| self.outside_default(&frame, d))
                                .or_else(|| self.call_default(&frame, d, symbol, &name, depth))
                                .or_else(|| self.ref_default(&frame, d));
                            let computed = match known {
                                Some(v) => Ok(Some(v)),
                                None => self.expr_default(&frame, d, symbol, &name, depth)?,
                            };
                            match computed {
                                Ok(Some(v)) => {
                                    bound.push((name, Some(v), Provenance::Default, None))
                                }
                                Ok(None) => bound.push((
                                    name.clone(),
                                    None,
                                    Provenance::Default,
                                    Some(format!(
                                        "the default of '{name}' is not a literal or a constant"
                                    )),
                                )),
                                Err(why) => bound.push((
                                    name.clone(),
                                    None,
                                    Provenance::Default,
                                    Some(format!(
                                        "the default of '{name}' could not be computed ({why})"
                                    )),
                                )),
                            }
                        }
                        None => {
                            let kind = if keyword_only
                                .iter()
                                .any(|k| k.parameter.name.id == pd.parameter.name.id)
                            {
                                "keyword-only argument"
                            } else {
                                "positional argument"
                            };
                            return Err(type_error(format!(
                                "{short}() missing 1 required {kind}: '{name}'"
                            )));
                        }
                    }
                }
            }
        }
        for (name, v, prov, reason) in bound {
            let id = format!("{}:param:{symbol}@args.{name}", self.snap_prefix());
            if let Some(r) = &reason {
                self.set_reason(r.clone());
            } else if v.is_none() {
                self.set_reason(format!("no value for parameter '{name}'"));
            }
            self.record(
                &frame,
                id,
                NodeKind::Parameter,
                name.clone(),
                &Ok(v.clone()),
                prov,
            );
            frame.env.insert(name, v);
        }
        let own = local_names(def);
        let nonlocal = declared_nonlocals(&def.body);
        for (name, v) in captured.into_iter().flatten() {
            if let (Some(var), Some(Value::Int(id))) = (name.strip_prefix(CELL_KEY), &v) {
                // A parameter or local of its own shadows the outer variable.
                if !own.contains(var) || nonlocal.contains(var) {
                    frame.cells.insert(var.to_owned(), *id as usize);
                }
                continue;
            }
            if !name.starts_with(DEFAULT_KEY) {
                frame.env.entry(name).or_insert(v);
            }
        }
        if is_generator(&def.body) {
            return self.run_generator(symbol, frame, def, depth);
        }
        let outer_depth = std::mem::replace(&mut self.depth_now, depth);
        let ctl = self.block(&mut frame, &def.body, depth);
        self.depth_now = outer_depth;
        let out = match ctl {
            Err(e) => Err(e),
            Ok(Ctl::Return(v)) => Ok(v),
            Ok(Ctl::Normal | Ctl::Break | Ctl::Continue) => Ok(Some(Value::None)),
            Ok(Ctl::Blocked(reason)) => {
                frame.blocked = Some(reason.clone());
                Ok(self.unknown(reason))
            }
        };
        self.frame_blocked = frame.blocked.is_some();
        self.frame_stop = frame.blocked.as_ref().and(frame.current_stmt);
        if frame.blocked.is_some() && self.importing == 0 {
            self.entered.insert(symbol.to_owned(), true);
        }
        out
    }

    /// `await coro`: run the coroutine's function once.
    /// `await v`.
    fn await_value(&mut self, v: &Value, depth: usize) -> R<Val> {
        match v {
            Value::Coro(c) => self.await_coroutine(c, depth),
            Value::Object(o) if o.class == asyncprim::AWAITABLE => {
                if let Some(call) = asyncprim::take_call(o) {
                    let (func, args, kwargs) = call?;
                    return self.call_value(&func, args, kwargs, depth + 1);
                }
                match asyncprim::await_pending(o) {
                    Ok(v) => Ok(v),
                    Err(why) => Ok(self.unknown(why)),
                }
            }
            Value::Object(o) if value::is_placeholder(&o.class) => {
                let origin = format!("(await {})", value::placeholder_label(&o.class));
                let name = format!("(await {})", value::question_label(o));
                Ok(self
                    .external(&origin)
                    .map(|_| value::external_named(&origin, &name)))
            }
            Value::Object(_) => {
                Ok(self
                    .unknown("awaiting an object with __await__ is outside the simulation subset"))
            }
            other => Err(Abort::Raise {
                exc: "TypeError".into(),
                msg: format!(
                    "object {} can't be used in 'await' expression",
                    other.type_name()
                ),
            }),
        }
    }

    /// `await asyncio.wait_for(...)`, `asyncio.shield(...)` or
    /// `asyncio.gather(...)` (see `Expr::Await`); `None` when the call has
    /// a form this does not follow (keywords other than `timeout`, or
    /// `return_exceptions=True`).
    fn await_combinator(
        &mut self,
        f: &mut Frame<'s>,
        name: &str,
        c: &ast::ExprCall,
        depth: usize,
    ) -> R<Option<Val>> {
        let args = &c.arguments;
        let plain = |e: &Expr| !matches!(e, Expr::Starred(_));
        match name {
            "asyncio.gather" => {
                let ok_kw = args.keywords.iter().all(|k| {
                    k.arg
                        .as_ref()
                        .is_some_and(|a| a.as_str() == "return_exceptions")
                        && matches!(&k.value, Expr::BooleanLiteral(b) if !b.value)
                });
                if !ok_kw || !args.args.iter().all(plain) {
                    return Ok(None);
                }
                let mut items = Vec::new();
                for arg in args.args.iter() {
                    let Some(v) = self.eval(f, arg, depth)? else {
                        return Ok(Some(None));
                    };
                    items.push(v);
                }
                self.notes
                    .insert("asyncio.gather() awaits its awaitables one after another".into());
                let mut out = Vec::new();
                for v in &items {
                    let Some(r) = self.await_value(v, depth)? else {
                        return Ok(Some(None));
                    };
                    out.push(r);
                }
                Ok(Some(Some(Value::list(out))))
            }
            _ => {
                let timeout_kw = args.keywords.iter().all(|k| {
                    name == "asyncio.wait_for"
                        && k.arg.as_ref().is_some_and(|a| a.as_str() == "timeout")
                });
                let max = if name == "asyncio.wait_for" { 2 } else { 1 };
                if !timeout_kw
                    || args.args.is_empty()
                    || args.args.len() > max
                    || !args.args.iter().all(plain)
                {
                    return Ok(None);
                }
                let Some(v) = self.eval(f, &args.args[0], depth)? else {
                    return Ok(Some(None));
                };
                for arg in args.args[1..]
                    .iter()
                    .chain(args.keywords.iter().map(|k| &k.value))
                {
                    self.eval(f, arg, depth)?;
                }
                if name == "asyncio.wait_for" {
                    self.notes
                        .insert("asyncio.wait_for() does not time out in the simulation".into());
                }
                Ok(Some(self.await_value(&v, depth)?))
            }
        }
    }

    fn await_coroutine(&mut self, c: &value::CoroVal, depth: usize) -> R<Val> {
        if c.awaited.replace(true) {
            return Err(Abort::Raise {
                exc: "RuntimeError".into(),
                msg: "cannot reuse already awaited coroutine".into(),
            });
        }
        self.pending_capture = c.captured.clone();
        self.run_coroutine = true;
        self.raw_next = c.raw;
        let r = self.invoke(
            &c.symbol,
            Binding::Call {
                args: c.args.clone(),
                kwargs: c.kwargs.clone(),
            },
            depth + 1,
        );
        self.run_coroutine = false;
        self.raw_next = false;
        r
    }

    /// A generator function's call: its body runs now, collecting what it
    /// yields, and the generator then replays the items. Until it is
    /// exhausted, a change to state it read cuts its remaining items, and
    /// attributes it changed read as unknown (`watch`), so the result is
    /// Python's lazy one or unknown.
    fn run_generator(
        &mut self,
        symbol: &str,
        mut frame: Frame<'s>,
        def: &'s ast::StmtFunctionDef,
        depth: usize,
    ) -> R<Val> {
        // The generator of a `@contextmanager` in a `with` statement: the
        // statement's body runs where it yields.
        if let Some(hook) = self.cm_pending.take() {
            frame.cm = Some(hook);
            let outer_depth = std::mem::replace(&mut self.depth_now, depth);
            let ctl = self.block(&mut frame, &def.body, depth);
            self.depth_now = outer_depth;
            return match ctl? {
                Ctl::Blocked(r) => Ok(self.unknown(r)),
                _ => Ok(Some(Value::None)),
            };
        }
        // Read whole at once by its caller (`list(gen())`): running it now
        // keeps the order of side effects.
        let whole = self.consume_stack.last_mut().is_some_and(std::mem::take);
        // Otherwise it runs now and is checked against Python's lazy order
        // until it is exhausted (`watch`); a generator that shares closure
        // cells with other code is not checked.
        let checked = match self.mutation.mutated_any(self.snap, symbol) {
            _ if whole => false,
            _ if frame.cells.is_empty() => true,
            Some(false) => false,
            _ => {
                return Ok(self.unknown(format!(
                    "{symbol} is a generator that may change state; Python runs it lazily, which is not modeled"
                )));
            }
        };
        if checked {
            frame.watch = Some(watch::start(symbol));
        }
        frame.yields = Some(Vec::new());
        // Its own step allowance: an endless generator ends as unknown.
        let saved_max = self.limits.max_steps;
        let cap = self.steps.saturating_add(GENERATOR_STEPS).min(saved_max);
        self.limits.max_steps = cap;
        let outer_depth = std::mem::replace(&mut self.depth_now, depth);
        let ctl = self.block(&mut frame, &def.body, depth);
        self.depth_now = outer_depth;
        self.limits.max_steps = saved_max;
        let items = frame.yields.take().unwrap_or_default();
        let end = match ctl {
            Ok(Ctl::Return(_) | Ctl::Normal | Ctl::Break | Ctl::Continue) => value::GenEnd::Done,
            Ok(Ctl::Blocked(reason)) => value::GenEnd::Unknown(reason),
            // PEP 479: a StopIteration leaving a generator body becomes a
            // RuntimeError (Python 3.7+).
            Err(Abort::Raise { exc, .. }) if exc == "StopIteration" => value::GenEnd::Raise(
                "RuntimeError".into(),
                "generator raised StopIteration".into(),
            ),
            Err(Abort::Raise { exc, msg }) => value::GenEnd::Raise(exc, msg),
            Err(Abort::Budget(r)) if cap < saved_max => value::GenEnd::Unknown(format!(
                "the generator did not finish within its steps ({r})"
            )),
            Err(e) => {
                if let Some(id) = frame.watch {
                    watch::stop(id);
                }
                return Err(e);
            }
        };
        let name = symbol.rsplit('.').next().unwrap_or(symbol);
        let generator = Value::generator(name, items, end);
        if let Some(id) = frame.watch
            && let Value::Gen(g) = &generator
        {
            if let Some(why) = watch::stop(id) {
                return Ok(self.unknown(format!(
                    "{symbol} is a generator Python runs lazily, and running it ahead of time may differ: {why}"
                )));
            }
            watch::attach(id, std::rc::Rc::downgrade(g));
            g.borrow_mut().watch = Some(id);
        }
        Ok(Some(generator))
    }

    /// `with a, b: body` runs as `with a: with b: body`, as Python does: a
    /// `@contextmanager` item runs the items after it and the body where
    /// its generator yields.
    fn with_items(
        &mut self,
        f: &mut Frame<'s>,
        items: &'s [ast::WithItem],
        body: &'s [Stmt],
        depth: usize,
    ) -> R<Ctl> {
        let Some((item, rest)) = items.split_first() else {
            return self.block(f, body, depth);
        };
        if let Some(ctl) = self.with_contextmanager(f, item, rest, body, depth, false)? {
            return Ok(ctl);
        }
        // Context managers defined in the analyzed code.
        let mut managers = Vec::new();
        for item in std::slice::from_ref(item) {
            let stubbed_before = self.stub_calls.len();
            let cm = self.eval(f, &item.context_expr, depth)?;
            // A stub value Explore made up for a call that
            // returns a context manager (`with path.open() as
            // fh`): the manager is unknown, not a number.
            let cm = cm.filter(|cm| {
                !(matches!(item.context_expr, Expr::Call(_))
                    && self.stub_calls.len() > stubbed_before
                    && opaque_enter(cm).is_none()
                    && !(has_method(self.snap, cm, "__enter__")
                        && has_method(self.snap, cm, "__exit__")))
            });
            // A manager a `@contextmanager` function made
            // earlier: its generator runs now.
            if let Some(Value::Object(o)) = &cm
                && o.class == DEFERRED_CM
            {
                let held = match o.get("(cm)") {
                    Some(Value::Int(i)) => usize::try_from(i)
                        .ok()
                        .and_then(|i| self.deferred_cms.get_mut(i))
                        .and_then(Option::take),
                    _ => None,
                };
                // Entering it again fails, as `__enter__` deletes
                // what it was made with.
                let Some((symbol, args, kwargs)) = held else {
                    return Err(Abort::Raise {
                        exc: "AttributeError".into(),
                        msg: "'_GeneratorContextManager' object has no attribute 'args'".into(),
                    });
                };
                let target = item.optional_vars.as_deref();
                return self.run_contextmanager(
                    f, target, &symbol, args, kwargs, rest, body, depth, false,
                );
            }
            // A manager from outside the analyzed code: what
            // it gives the `as` target is an external value.
            if let Some(Value::Object(o)) = &cm
                && value::is_placeholder(&o.class)
            {
                self.notes.insert(
                    "an unknown context manager is assumed not to suppress exceptions".into(),
                );
                let entered = self.external_on(o, ".__enter__", &[], &[]);
                if let Some(target) = &item.optional_vars
                    && let Some(ctl) = self.assign(f, target, entered, depth)?
                {
                    return Ok(ctl);
                }
                continue;
            }
            let Some(cm) = cm else {
                // An unknown manager: its `as` target is unknown
                // and exceptions are assumed to pass through.
                self.notes.insert(
                    "an unknown context manager is assumed not to suppress exceptions".into(),
                );
                if let Some(target) = &item.optional_vars
                    && let Some(ctl) = self.assign(f, target, None, depth)?
                {
                    return Ok(ctl);
                }
                continue;
            };
            if let Some(entered) = opaque_enter(&cm) {
                if let Some(target) = &item.optional_vars
                    && let Some(ctl) = self.assign(f, target, entered, depth)?
                {
                    return Ok(ctl);
                }
                managers.push(cm);
                continue;
            }
            if !(has_method(self.snap, &cm, "__enter__") && has_method(self.snap, &cm, "__exit__"))
            {
                return Ok(Ctl::Blocked(format!(
                    "with on a {} is outside the simulation subset",
                    cm.type_name()
                )));
            }
            let entered = self.call_dunder(&cm, "__enter__", Vec::new())?;
            if let Some(target) = &item.optional_vars
                && let Some(ctl) = self.assign(f, target, entered, depth)?
            {
                return Ok(ctl);
            }
            managers.push(cm);
        }
        let outcome = if rest.is_empty() {
            self.block(f, body, depth)
        } else {
            self.with_items(f, rest, body, depth)
        };
        let exc_info = match &outcome {
            Err(Abort::Raise { exc, msg }) => {
                let ty = if is_known_exception(exc) || self.snap.enums().records.contains_key(exc) {
                    Some(Value::Class(exc.as_str().into()))
                } else {
                    None
                };
                Some((ty, self.exception_value(exc, msg)))
            }
            _ => None,
        };
        let mut exc_info = exc_info;
        let mut outcome = outcome;
        for cm in managers.iter().rev() {
            let args = if let Some((ty, obj)) = &exc_info {
                // The traceback is not modeled.
                vec![ty.clone(), obj.clone(), None]
            } else {
                vec![Some(Value::None), Some(Value::None), Some(Value::None)]
            };
            let suppress = self.call_dunder(cm, "__exit__", args)?;
            if exc_info.is_some() {
                match suppress {
                    // A true result swallows the exception.
                    Some(v) if v.truthy() => {
                        exc_info = None;
                        outcome = Ok(Ctl::Normal);
                    }
                    Some(_) => {}
                    None => {
                        return Ok(Ctl::Blocked(
                            "whether __exit__ suppresses the exception is unknown".into(),
                        ));
                    }
                }
            }
        }
        outcome
    }

    /// `with cm(...) as x:` where `cm` is a generator function of the
    /// analyzed code decorated with `contextlib.contextmanager`: the
    /// generator runs up to its `yield`, the body runs there, and an
    /// exception from the body is raised at the `yield`, as Python does.
    /// `None` when the manager is not such a call.
    /// `async with` on an `@asynccontextmanager` function of the analyzed
    /// code, asyncio primitives and `nullcontext`; a manager from outside
    /// the analyzed code or an unknown one gives the `as` target an external
    /// or unknown value, as `with` does. Other asynchronous managers are
    /// outside the subset.
    fn async_with(&mut self, f: &mut Frame<'s>, s: &'s ast::StmtWith, depth: usize) -> R<Ctl> {
        if let [item] = s.items.as_slice()
            && let Some(ctl) = self.with_contextmanager(f, item, &[], &s.body, depth, true)?
        {
            return Ok(ctl);
        }
        let mut held = Vec::new();
        let mut blocked = None;
        for item in &s.items {
            let stubbed_before = self.stub_calls.len();
            let cm = self.eval(f, &item.context_expr, depth)?;
            // A stub value Explore made up for a call that returns the
            // manager is not the manager: it is unknown.
            let cm = cm.filter(|cm| {
                !(matches!(item.context_expr, Expr::Call(_))
                    && self.stub_calls.len() > stubbed_before
                    && !matches!(cm, Value::Object(o) if asyncprim::is_primitive(&o.class)
                        || o.class == "contextlib.nullcontext"))
            });
            let entered = match &cm {
                // `async with httpx.AsyncClient() as client`: an external
                // value; an unknown manager gives an unknown one. Either is
                // assumed not to suppress exceptions.
                Some(Value::Object(o)) if value::is_placeholder(&o.class) => {
                    self.notes.insert(
                        "an unknown context manager is assumed not to suppress exceptions".into(),
                    );
                    self.external_on(o, ".__aenter__", &[], &[])
                }
                None => {
                    self.notes.insert(
                        "an unknown context manager is assumed not to suppress exceptions".into(),
                    );
                    None
                }
                Some(cm) => match cm {
                    Value::Object(o) if asyncprim::is_primitive(&o.class) => {
                        match asyncprim::enter(o) {
                            Ok(v) => {
                                held.push(o.clone());
                                Some(v)
                            }
                            Err(why) => {
                                blocked = Some(why.to_string());
                                break;
                            }
                        }
                    }
                    Value::Object(o) if o.class == "contextlib.nullcontext" => {
                        o.get("enter_result")
                    }
                    other => {
                        blocked = Some(format!(
                            "async with on a {} is outside the simulation subset",
                            other.type_name()
                        ));
                        break;
                    }
                },
            };
            if let Some(target) = &item.optional_vars
                && let Some(ctl) = self.assign(f, target, entered, depth)?
            {
                for o in held.iter().rev() {
                    asyncprim::exit(o);
                }
                return Ok(ctl);
            }
        }
        if let Some(why) = blocked {
            for o in held.iter().rev() {
                asyncprim::exit(o);
            }
            return Ok(Ctl::Blocked(why));
        }
        let outcome = self.block(f, &s.body, depth);
        for o in held.iter().rev() {
            asyncprim::exit(o);
        }
        outcome
    }

    /// `obj.name` for a `functools.cached_property`: the getter runs once
    /// and its value is stored on the instance, which later reads find.
    fn cached_property(
        &mut self,
        o: &value::Object,
        name: &str,
        symbol: &str,
        obj: &Value,
        depth: usize,
    ) -> R<Val> {
        // The getter as written, without the decorator.
        self.raw_next = true;
        let v = self.invoke(
            symbol,
            Binding::Call {
                args: vec![Some(obj.clone())],
                kwargs: Vec::new(),
            },
            depth + 1,
        );
        self.raw_next = false;
        let v = v?;
        if let Some(v) = &v {
            o.set(name, v.clone());
        }
        Ok(v)
    }

    /// A generator function whose only decorator is
    /// `contextlib.contextmanager`, or an asynchronous one whose only
    /// decorator is `contextlib.asynccontextmanager`.
    fn is_contextmanager_fn(&self, symbol: &str) -> bool {
        self.snap.function(symbol).is_some_and(|(def, _, _)| {
            let [d] = def.decorator_list.as_slice() else {
                return false;
            };
            let wanted = if def.is_async {
                "contextlib.asynccontextmanager"
            } else {
                "contextlib.contextmanager"
            };
            is_generator(&def.body)
                && dotted(&d.expression).is_some_and(|p| {
                    let module_name = self.snap.module_of(symbol).unwrap_or_default();
                    self.snap
                        .enums()
                        .resolve(module_name, &p)
                        .is_some_and(|full| full == wanted)
                })
        })
    }

    /// A `@contextmanager` function run as an entry: as
    /// `with entry(...) as value: pass`, giving `value`, or the exception
    /// entering or leaving raised.
    fn contextmanager_entry(
        &mut self,
        symbol: &str,
        binding: Binding,
        root: AnyNodeRef<'s>,
        module: &'s ParsedModule,
    ) -> R<Val> {
        let frame = Frame {
            symbol: format!("{symbol}.<with>"),
            root,
            module,
            module_name: self.snap.module_of(symbol).unwrap_or_default().to_owned(),
            locals: Default::default(),
            imports: HashMap::new(),
            handling: None,
            env: HashMap::new(),
            blocked: None,
            current_stmt: None,
            globals: Default::default(),
            cells: HashMap::new(),
            yields: None,
            watch: None,
            cm: None,
        };
        let index = self.cm_hooks.len();
        self.cm_hooks.push(Some(CmHook {
            frame,
            rest: &[],
            body: &[],
            target: None,
            depth: 0,
            outcome: None,
            yielded: None,
        }));
        self.notes.insert(
            "a @contextmanager entry runs as `with entry(...) as value: pass` and gives value"
                .into(),
        );
        self.cm_pending = Some(index);
        self.raw_next = true;
        // An `@asynccontextmanager` runs as `async with`: now.
        self.run_coroutine = self
            .snap
            .function(symbol)
            .is_some_and(|(def, _, _)| def.is_async);
        let r = self.invoke(symbol, binding, 1);
        self.run_coroutine = false;
        self.cm_pending = None;
        self.raw_next = false;
        let Some(hook) = self.cm_hooks.pop().flatten() else {
            return Err(Abort::Budget("a @contextmanager hook was lost".into()));
        };
        match (r, hook.yielded) {
            (Err(e), _) => Err(e),
            // It never yielded, or stopped somewhere.
            (Ok(None), _) => Ok(None),
            (Ok(Some(_)), None) => Err(Abort::Raise {
                exc: "RuntimeError".into(),
                msg: "generator didn't yield".into(),
            }),
            (Ok(Some(_)), Some(v)) => Ok(v),
        }
    }

    /// `is_async`: an `async with` and an `@asynccontextmanager` function.
    fn with_contextmanager(
        &mut self,
        f: &mut Frame<'s>,
        item: &'s ast::WithItem,
        rest: &'s [ast::WithItem],
        body: &'s [Stmt],
        depth: usize,
        is_async: bool,
    ) -> R<Option<Ctl>> {
        let Expr::Call(call) = &item.context_expr else {
            return Ok(None);
        };
        if call
            .arguments
            .args
            .iter()
            .any(|a| matches!(a, Expr::Starred(_)))
            || call.arguments.keywords.iter().any(|k| k.arg.is_none())
        {
            return Ok(None);
        }
        let is_cm = |me: &Self, symbol: &str| {
            me.is_contextmanager_fn(symbol)
                && me
                    .snap
                    .function(symbol)
                    .is_some_and(|(def, _, _)| def.is_async == is_async)
        };
        // The generator function, and `self` for a method.
        let (symbol, receiver) = match call.func.as_ref() {
            Expr::Name(n) if !shadowed(f, n.id.as_str()) => {
                match self.resolve_in(f, &[n.id.as_str()]) {
                    Some(sym) if is_cm(self, &sym) => (sym, None),
                    _ => return Ok(None),
                }
            }
            Expr::Attribute(a) => {
                if let Some(sym) = dotted(&call.func)
                    .filter(|p| !shadowed(f, p[0]))
                    .and_then(|p| self.resolve_in(f, &p))
                    .filter(|sym| is_cm(self, sym) && !self.snap.is_method(sym))
                {
                    (sym, None)
                } else {
                    let found = match self.eval(f, &a.value, depth)? {
                        Some(Value::Object(o))
                            if o.unknown_reason(a.attr.id.as_str()).is_none() =>
                        {
                            self.snap
                                .enums()
                                .find_method(&o.class, a.attr.id.as_str())
                                .filter(|(sym, kind)| *kind == "decorated" && is_cm(self, sym))
                                .map(|(sym, _)| (sym, Value::Object(o.clone())))
                        }
                        _ => None,
                    };
                    match found {
                        Some((sym, o)) => (sym, Some(o)),
                        None => return Ok(None),
                    }
                }
            }
            _ => return Ok(None),
        };
        let mut args: Vec<Val> = receiver.map(Some).into_iter().collect();
        for a in &call.arguments.args {
            args.push(self.eval(f, a, depth)?);
        }
        let mut kwargs = Vec::new();
        for k in &call.arguments.keywords {
            let name = k.arg.as_ref().map(|n| n.id.to_string()).unwrap_or_default();
            kwargs.push((name, self.eval(f, &k.value, depth)?));
        }
        let target = item.optional_vars.as_deref();
        self.run_contextmanager(
            f, target, &symbol, args, kwargs, rest, body, depth, is_async,
        )
        .map(Some)
    }

    /// Run the generator of a `@contextmanager` function with `args` up to
    /// its `yield`, then `target`, the `rest` of the `with` items and the
    /// `body` there, then the generator to its end.
    #[allow(clippy::too_many_arguments)]
    fn run_contextmanager(
        &mut self,
        f: &mut Frame<'s>,
        target: Option<&'s Expr>,
        symbol: &str,
        args: Vec<Val>,
        kwargs: Vec<(String, Val)>,
        rest: &'s [ast::WithItem],
        body: &'s [Stmt],
        depth: usize,
        is_async: bool,
    ) -> R<Ctl> {
        // The caller's frame waits in the hook while the generator runs.
        let placeholder = Frame {
            symbol: f.symbol.clone(),
            root: f.root,
            module: f.module,
            module_name: f.module_name.clone(),
            locals: Default::default(),
            imports: HashMap::new(),
            handling: None,
            env: HashMap::new(),
            blocked: None,
            current_stmt: None,
            globals: Default::default(),
            cells: HashMap::new(),
            yields: None,
            watch: None,
            cm: None,
        };
        let caller = std::mem::replace(f, placeholder);
        let index = self.cm_hooks.len();
        self.cm_hooks.push(Some(CmHook {
            frame: caller,
            rest,
            body,
            target,
            depth,
            outcome: None,
            yielded: None,
        }));
        self.cm_pending = Some(index);
        self.raw_next = true;
        // `async with` awaits the manager: the generator runs now.
        self.run_coroutine = is_async;
        let r = self.invoke(symbol, Binding::Call { args, kwargs }, depth + 1);
        self.run_coroutine = false;
        self.cm_pending = None;
        self.raw_next = false;
        let hook = self.cm_hooks.pop().flatten();
        let Some(hook) = hook else {
            return Err(Abort::Budget("a @contextmanager hook was lost".into()));
        };
        *f = hook.frame;
        let Some(outcome) = hook.outcome else {
            // It never yielded.
            return match r {
                Err(e) => Err(e),
                Ok(None) => {
                    Ok(Ctl::Blocked(self.reason.clone().unwrap_or_else(|| {
                        "the context manager is unknown".into()
                    })))
                }
                Ok(Some(_)) => Err(Abort::Raise {
                    exc: "RuntimeError".into(),
                    msg: "generator didn't yield".into(),
                }),
            };
        };
        match (r, outcome) {
            (_, Err(Abort::Budget(m))) | (Err(Abort::Budget(m)), _) => Err(Abort::Budget(m)),
            (_, Ok(Ctl::Blocked(r))) => Ok(Ctl::Blocked(r)),
            // The generator raised (the body's exception again, or its own).
            (Err(e), _) => Err(e),
            (Ok(None), _) => {
                Ok(Ctl::Blocked(self.reason.clone().unwrap_or_else(|| {
                    "the context manager is unknown".into()
                })))
            }
            // It finished after the body's exception: the exception is
            // suppressed.
            (Ok(Some(_)), Err(Abort::Raise { .. })) => Ok(Ctl::Normal),
            (Ok(Some(_)), Ok(ctl)) => Ok(ctl),
        }
    }

    fn block(&mut self, f: &mut Frame<'s>, body: &'s [Stmt], depth: usize) -> R<Ctl> {
        match self.block_inner(f, body, depth) {
            Err(Abort::Raise { msg, .. }) if msg.contains(value::EXTERNAL_TYPE) => {
                Ok(Ctl::Blocked(self.external_misuse(&msg)))
            }
            Err(Abort::Raise { exc, msg }) if self.about_outside_base(&exc, &msg) => {
                Ok(Ctl::Blocked(self.outside_base_misuse(&msg)))
            }
            other => other,
        }
    }

    /// An exception that only says an external value lacks an operation:
    /// its real class may have it, so the outcome is unknown.
    fn external_misuse(&mut self, msg: &str) -> String {
        let stubs = if self.external_origins.is_empty() {
            String::new()
        } else {
            format!(
                "; boundary call to {} has no stub",
                self.external_origins.join(", ")
            )
        };
        let reason = format!(
            "this use of a value from outside the analyzed code is not known ({}){stubs}",
            msg.replace(value::EXTERNAL_TYPE, "external value")
        );
        self.unknown(reason.clone());
        reason
    }

    fn block_inner(&mut self, f: &mut Frame<'s>, body: &'s [Stmt], depth: usize) -> R<Ctl> {
        for stmt in body {
            self.step()?;
            if let Some(reason) = f.blocked.clone() {
                return Ok(Ctl::Blocked(reason));
            }
            f.current_stmt = Some(stmt.range());
            match stmt {
                Stmt::Pass(_) => {}
                Stmt::FunctionDef(d) => {
                    let name = d.name.id.to_string();
                    // Variables it reads become cells shared with this frame
                    // (Python closures see later assignments).
                    let free = free_names_stmts(&d.body);
                    self.bind_imported(f, &free, depth);
                    let mut captured: Vec<(String, Val)> =
                        f.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
                    self.share_cells(f, &free, &mut captured);
                    // Defaults are evaluated when the `def` runs
                    // (`def getter(val, x=x)` binds the loop's current x).
                    let p = &d.parameters;
                    for pd in p
                        .posonlyargs
                        .iter()
                        .chain(p.args.iter())
                        .chain(p.kwonlyargs.iter())
                    {
                        if let Some(expr) = pd.default.as_deref()
                            && literal(expr).is_none()
                            && let Some(v) = self.eval(f, expr, depth)?
                        {
                            captured
                                .push((format!("{DEFAULT_KEY}{}", pd.parameter.name.id), Some(v)));
                        }
                    }
                    let mut value = Some(Value::Func(std::rc::Rc::new(value::FuncVal {
                        symbol: format!("{}.{name}", f.symbol),
                        captured,
                        bound: None,
                        raw: true,
                        lambda: None,
                        partial: Vec::new(),
                        partial_kwargs: Vec::new(),
                        attrs: Default::default(),
                    })));
                    // The nested entry being prepared: its closure, before
                    // the decorators register it.
                    if let (Some(want), Some(Value::Func(func))) = (&self.capture_def, &value)
                        && *want == func.symbol
                    {
                        self.captured_def = Some(func.captured.clone());
                        return Ok(Ctl::Blocked(format!("{want} is defined")));
                    }
                    for dec in d.decorator_list.iter().rev() {
                        let Some(v) = value.clone() else { break };
                        value = self.decorate_in_frame(f, &dec.expression, v, depth)?;
                    }
                    self.bind_local(f, &name, value);
                }
                Stmt::Expr(s) => {
                    // A call whose result is unknown may not have finished
                    // its side effects: stop rather than continue with state
                    // that may be stale, unless the call was to a function
                    // that cannot change such state.
                    self.contained_unknown = false;
                    let v = self.eval(f, &s.value, depth)?;
                    let contained = std::mem::take(&mut self.contained_unknown)
                        && matches!(s.value.as_ref(), Expr::Call(c) if !has_call_in_args(c));
                    if v.is_none() && has_call(&s.value) && !contained {
                        let why = self
                            .reason
                            .clone()
                            .unwrap_or_else(|| "a call has an unknown result".into());
                        return Ok(Ctl::Blocked(why));
                    }
                }
                Stmt::Assign(s) => {
                    let id = self.id(f, "expr", s.value.range(), b'e');
                    let v = self.eval(f, &s.value, depth);
                    let label = s
                        .targets
                        .iter()
                        .map(|t| f.module.text[t.range()].to_owned())
                        .collect::<Vec<_>>()
                        .join(" = ");
                    self.record(f, id, NodeKind::Expression, label, &v, Provenance::Computed);
                    let v = v?;
                    for target in &s.targets {
                        if let Some(ctl) = self.assign(f, target, v.clone(), depth)? {
                            return Ok(ctl);
                        }
                    }
                }
                // `x: int` declares a name and assigns nothing.
                Stmt::AnnAssign(s) if s.value.is_none() => {}
                // `self.x: int = v`, `d[k]: T = v`: an ordinary assignment.
                Stmt::AnnAssign(s) if !matches!(s.target.as_ref(), Expr::Name(_)) => {
                    let value = s.value.as_deref().unwrap_or(&s.annotation);
                    let id = self.id(f, "expr", value.range(), b'e');
                    let v = self.eval(f, value, depth);
                    let label = f.module.text[s.target.range()].to_owned();
                    self.record(f, id, NodeKind::Expression, label, &v, Provenance::Computed);
                    let v = v?;
                    if let Some(ctl) = self.assign(f, &s.target, v, depth)? {
                        return Ok(ctl);
                    }
                }
                Stmt::AnnAssign(s) => {
                    let (Some(value), Expr::Name(target)) = (&s.value, s.target.as_ref()) else {
                        unreachable!()
                    };
                    let id = self.id(f, "expr", value.range(), b'e');
                    let v = self.eval(f, value, depth);
                    self.record(
                        f,
                        id,
                        NodeKind::Expression,
                        target.id.to_string(),
                        &v,
                        Provenance::Computed,
                    );
                    let v = v?;
                    self.bind_local(f, target.id.as_str(), v);
                }
                Stmt::AugAssign(s) if matches!(s.target.as_ref(), Expr::Subscript(_)) => {
                    let Expr::Subscript(sub) = s.target.as_ref() else {
                        unreachable!()
                    };
                    let id = self.id(f, "expr", stmt.range(), b'a');
                    let obj = self.eval(f, &sub.value, depth)?;
                    let key = self.eval(f, &sub.slice, depth)?;
                    let (Some(obj), Some(key)) = (obj, key) else {
                        return Ok(Ctl::Blocked(
                            "item update on an unknown container or key".into(),
                        ));
                    };
                    let old = match &obj {
                        Value::Object(o) if value::has_outside_items(&o.class) => {
                            self.external_subscript(o, &key)
                        }
                        _ => match self.outside_key_item(&obj, &key) {
                            Some(r) => r?,
                            None => match self.collection_index(&obj, &key, depth) {
                                Some(r) => r?,
                                None => self.flow(value::index(&obj, &key))?,
                            },
                        },
                    };
                    let rhs = self.eval(f, &s.value, depth);
                    let v = rhs.and_then(|r| self.binop(s.op, old, r));
                    let label = f.module.text[s.target.range()].to_owned();
                    self.record(f, id, NodeKind::Expression, label, &v, Provenance::Computed);
                    let Some(v) = v? else {
                        return Ok(Ctl::Blocked("item update with an unknown value".into()));
                    };
                    if let Some(ctl) = self.store_item(&obj, key, v)? {
                        return Ok(ctl);
                    }
                }
                Stmt::AugAssign(s) if matches!(s.target.as_ref(), Expr::Attribute(_)) => {
                    let Expr::Attribute(at) = s.target.as_ref() else {
                        unreachable!()
                    };
                    let id = self.id(f, "expr", stmt.range(), b'a');
                    let Some(Value::Object(o)) = self.eval(f, &at.value, depth)? else {
                        return Ok(Ctl::Blocked("augmented assignment to an attribute of an unknown or non-object value".into()));
                    };
                    if let Some(why) = o.unknown_reason(at.attr.id.as_str()) {
                        self.unknown(why.clone());
                        return Ok(Ctl::Blocked(why));
                    }
                    // Read as `o.x` reads it: a class attribute, a property
                    // or what `__getattr__` gives when the object has none.
                    let old = match o.get(at.attr.id.as_str()) {
                        Some(v) => v,
                        None => match self.get_attribute(
                            &Value::Object(o.clone()),
                            at.attr.id.as_str(),
                            depth,
                        )? {
                            Some(Some(v)) => v,
                            Some(None) => {
                                return Ok(Ctl::Blocked(self.reason.clone().unwrap_or_else(
                                    || "attribute update with an unknown value".into(),
                                )));
                            }
                            None if self.outside_base(&o.class).is_some() => {
                                return Ok(Ctl::Blocked(self.outside_base_misuse(&format!(
                                    "augmented assignment to .{}",
                                    at.attr.id
                                ))));
                            }
                            None => {
                                return Err(Abort::Raise {
                                    exc: "AttributeError".into(),
                                    msg: format!(
                                        "'{}' object has no attribute '{}'",
                                        o.class_name(),
                                        at.attr.id
                                    ),
                                });
                            }
                        },
                    };
                    let rhs = self.eval(f, &s.value, depth);
                    let v = rhs.and_then(|r| self.binop(s.op, Some(old), r));
                    let label = f.module.text[s.target.range()].to_owned();
                    self.record(f, id, NodeKind::Expression, label, &v, Provenance::Computed);
                    let Some(v) = v? else {
                        return Ok(Ctl::Blocked(
                            "attribute update with an unknown value".into(),
                        ));
                    };
                    if !self.set_attr(&o, at.attr.id.as_str(), v, depth)? {
                        return Ok(Ctl::Blocked(
                            self.reason
                                .clone()
                                .unwrap_or_else(|| "a property setter stopped".into()),
                        ));
                    }
                }
                Stmt::AugAssign(s) => {
                    let Expr::Name(target) = s.target.as_ref() else {
                        return Ok(Ctl::Blocked(
                            "augmented assignment to this target is outside the subset".into(),
                        ));
                    };
                    let id = self.id(f, "expr", stmt.range(), b'a');
                    let global = f.globals.contains(target.id.as_str())
                        || f.cells.contains_key(target.id.as_str());
                    let old = match f.env.get(target.id.as_str()) {
                        _ if global => self.eval(f, &s.target, depth)?,
                        Some(v) => v.clone(),
                        None => {
                            return Ok(Ctl::Blocked(format!(
                                "name '{}' is not a local",
                                target.id
                            )));
                        }
                    };
                    let rhs = self.eval(f, &s.value, depth);
                    // `items += other` extends a list in place (aliases see it).
                    let v = match (&old, &rhs, s.op) {
                        // `dq += xs` extends a deque in place (keeping maxlen).
                        (Some(o @ Value::List(l)), Ok(Some(r)), Operator::Add)
                            if l.kind != value::ListKind::Plain =>
                        {
                            let r = r.clone();
                            let o = o.clone();
                            self.collection_method(&o, "extend", &[Some(r)], &[], depth)
                                .unwrap_or(Ok(None))
                                .map(|x| x.map(|_| o))
                        }
                        // `c += d` on Counters and `d |= x` on dicts change
                        // the target in place.
                        (Some(o @ Value::Dict(_)), Ok(Some(r)), op) => {
                            let (o, r) = (o.clone(), r.clone());
                            match self.collection_inplace(op, &o, &r) {
                                Some(res) => res,
                                None => self.binop(op, Some(o), Some(r)),
                            }
                        }
                        (Some(Value::List(l)), Ok(Some(r)), Operator::Add) => {
                            match self.iterate(r) {
                                Ok(more) => {
                                    if l.borrow().len() + more.len() > value::MAX_ITEMS {
                                        Ok(self.unknown("list grew beyond the item limit"))
                                    } else {
                                        l.borrow_mut().extend(more);
                                        Ok(old.clone())
                                    }
                                }
                                Err(e) => self.flow(e),
                            }
                        }
                        _ => rhs.and_then(|r| self.binop(s.op, old, r)),
                    };
                    // CPython names the augmented operator: `+=`, not `+`.
                    let v = match v {
                        Err(Abort::Raise { exc, msg }) if exc == "TypeError" => {
                            let plain = format!(
                                "unsupported operand type(s) for {}:",
                                stdlib::op_symbol(s.op)
                            );
                            let msg = match msg.strip_prefix(&plain) {
                                Some(rest) => format!(
                                    "unsupported operand type(s) for {}=:{rest}",
                                    match s.op {
                                        Operator::Pow => "**",
                                        op => stdlib::op_symbol(op),
                                    }
                                ),
                                None => msg,
                            };
                            Err(Abort::Raise { exc, msg })
                        }
                        other => other,
                    };
                    self.record(
                        f,
                        id,
                        NodeKind::Expression,
                        target.id.to_string(),
                        &v,
                        Provenance::Computed,
                    );
                    let v = v?;
                    if global {
                        if let Some(ctl) = self.assign(f, &s.target, v, depth)? {
                            return Ok(ctl);
                        }
                    } else {
                        f.env.insert(target.id.to_string(), v);
                    }
                }
                // Declarations: `global` names are read and written in the
                // module state of the run.
                Stmt::Global(_) | Stmt::Nonlocal(_) => {}
                Stmt::For(s) => {
                    if s.is_async {
                        return Ok(Ctl::Blocked(
                            "async for is outside the simulation subset".into(),
                        ));
                    }
                    self.loop_spread = match &*s.iter {
                        Expr::Tuple(ast::ExprTuple { elts, .. })
                        | Expr::List(ast::ExprList { elts, .. }) => {
                            elts.iter().any(Expr::is_starred_expr)
                        }
                        _ => false,
                    };
                    let iterable = self.eval(f, &s.iter, depth);
                    self.loop_spread = false;
                    let Some(iterable) = iterable? else {
                        return Ok(Ctl::Blocked(
                            "unknown iterable: the loop cannot be followed".into(),
                        ));
                    };
                    // A generator gives its items, then raises or stops
                    // after the body ran on them.
                    let (items, mut after) = match &iterable {
                        // Taken one at a time below: the generator's
                        // position follows the loop.
                        Value::Gen(g) => {
                            let g = g.borrow();
                            (g.rest().to_vec(), g.end.clone())
                        }
                        _ => match self.iterate(&iterable) {
                            Ok(items) => (items, value::GenEnd::Done),
                            Err(flow) => {
                                self.flow(flow)?;
                                return Ok(Ctl::Blocked(self.reason.clone().unwrap_or_default()));
                            }
                        },
                    };
                    // A list is iterated by position, as Python does: items
                    // the body appends are visited, removed ones are not.
                    // A dict or set whose size the body changes raises.
                    let live = match &iterable {
                        Value::List(l) => Some(l.clone()),
                        _ => None,
                    };
                    let size = |v: &Value| match v {
                        Value::Dict(d) => Some((d.borrow().len(), "dictionary")),
                        Value::Set(x, _) => Some((x.borrow().len(), "Set")),
                        _ => None,
                    };
                    let start_size = size(&iterable);
                    let keys = |v: &Value| match v {
                        Value::Dict(d) => d.borrow().iter().map(|(k, _)| k.clone()).collect(),
                        Value::Set(x, _) => x.borrow().clone(),
                        _ => Vec::new(),
                    };
                    let start_keys = keys(&iterable);
                    // An iterator that makes its items on demand is asked for
                    // each one (an infinite one ends with `break` or the
                    // step budget).
                    // A generator is asked for each item too: one run ahead
                    // of time can lose its remaining items while the body
                    // runs (`watch`).
                    let lazy = match &iterable {
                        Value::Gen(g) => Some(g.clone()),
                        _ => None,
                    };
                    let mut items = items.into_iter();
                    let mut pos = 0usize;
                    let mut broke = false;
                    loop {
                        let item = match (&live, &lazy) {
                            (Some(l), _) => l.borrow().get(pos).cloned(),
                            (None, Some(g)) => {
                                let pulled = g.borrow_mut().pull();
                                match pulled {
                                    Ok(Some(v)) => Some(v),
                                    Ok(None) | Err(Flow::Value(_)) => {
                                        after = value::GenEnd::Done;
                                        None
                                    }
                                    Err(Flow::Raise { exc, msg }) => {
                                        after = value::GenEnd::Raise(exc, msg);
                                        None
                                    }
                                    Err(Flow::Unknown(r)) => {
                                        after = value::GenEnd::Unknown(r);
                                        None
                                    }
                                }
                            }
                            (None, None) => items.next(),
                        };
                        pos += 1;
                        if let Some((n, kind)) = start_size
                            && pos > 1
                            && size(&iterable).is_some_and(|(m, _)| m != n)
                        {
                            return Err(Abort::Raise {
                                exc: "RuntimeError".into(),
                                msg: format!("{kind} changed size during iteration"),
                            });
                        }
                        // Same size, other keys: where Python's iterator
                        // goes on depends on its hash table.
                        if start_size.is_some() && pos > 1 && {
                            let now = keys(&iterable);
                            now.len() != start_keys.len()
                                || now.iter().zip(&start_keys).any(|(a, b)| !a.same(b))
                        } {
                            return Ok(Ctl::Blocked(
                                "the keys of the iterated dict or set changed during the loop"
                                    .into(),
                            ));
                        }
                        if let Value::Gen(g) = &iterable
                            && lazy.is_none()
                        {
                            let mut g = g.borrow_mut();
                            if item.is_some() {
                                g.pos += 1;
                            } else {
                                g.past_end();
                            }
                        }
                        let Some(item) = item else { break };
                        self.step()?;
                        if let Some(ctl) = self.assign(f, &s.target, Some(item), depth)? {
                            return Ok(ctl);
                        }
                        match self.block(f, &s.body, depth)? {
                            Ctl::Normal | Ctl::Continue => {}
                            Ctl::Break => {
                                broke = true;
                                break;
                            }
                            other => return Ok(other),
                        }
                    }
                    if !broke {
                        match after {
                            value::GenEnd::Done => {}
                            value::GenEnd::Raise(exc, msg) => {
                                return Err(Abort::Raise { exc, msg });
                            }
                            value::GenEnd::Unknown(r) => return Ok(Ctl::Blocked(r)),
                        }
                        match self.block(f, &s.orelse, depth)? {
                            Ctl::Normal => {}
                            other => return Ok(other),
                        }
                    }
                }
                Stmt::While(s) => {
                    let mut broke = false;
                    loop {
                        self.step()?;
                        let id = self.id(f, "cond", s.test.range(), b'e');
                        let v = self.eval(f, &s.test, depth);
                        let v = match v {
                            Ok(x) => self.truth_value(x),
                            e => e,
                        };
                        let rec = match &v {
                            Ok(x) => Ok(x.as_ref().map(|x| Value::Bool(x.truthy()))),
                            Err(Abort::Raise { exc, msg }) => Err(Abort::Raise {
                                exc: exc.clone(),
                                msg: msg.clone(),
                            }),
                            Err(Abort::Budget(r)) => Err(Abort::Budget(r.clone())),
                        };
                        self.record(
                            f,
                            id,
                            NodeKind::Condition,
                            "while".into(),
                            &rec,
                            Provenance::Computed,
                        );
                        match v? {
                            Some(x) if x.truthy() => {}
                            Some(_) => break,
                            None => {
                                return Ok(Ctl::Blocked(
                                    "unknown loop condition: the loop cannot be followed".into(),
                                ));
                            }
                        }
                        match self.block(f, &s.body, depth)? {
                            Ctl::Normal | Ctl::Continue => {}
                            Ctl::Break => {
                                broke = true;
                                break;
                            }
                            other => return Ok(other),
                        }
                    }
                    if !broke {
                        match self.block(f, &s.orelse, depth)? {
                            Ctl::Normal => {}
                            other => return Ok(other),
                        }
                    }
                }
                Stmt::Assert(s) => {
                    let v = self.eval(f, &s.test, depth)?;
                    match self.truth_value(v)? {
                        Some(b) if b.truthy() => {}
                        Some(_) => {
                            let (msg, args) = match s.msg.as_deref() {
                                Some(m) => match self.eval(f, m, depth)? {
                                    Some(v) => (value::to_str(&v), Some(vec![v])),
                                    None => (None, None),
                                },
                                None => (Some(String::new()), Some(Vec::new())),
                            };
                            let obj = args.map(|a| value::exception_with_args("AssertionError", a));
                            let msg = msg.unwrap_or_default();
                            self.user_raise = Some(("AssertionError".into(), msg.clone(), obj));
                            return Err(Abort::Raise {
                                exc: "AssertionError".into(),
                                msg,
                            });
                        }
                        None => {
                            return Ok(Ctl::Blocked(
                                "unknown assertion: the outcome cannot be chosen".into(),
                            ));
                        }
                    }
                }
                Stmt::Delete(s) => {
                    for target in &s.targets {
                        match target {
                            Expr::Name(n) => {
                                if f.env.remove(n.id.as_str()).is_none() {
                                    return Ok(Ctl::Blocked(format!(
                                        "del of '{}' that is not a known local",
                                        n.id
                                    )));
                                }
                            }
                            Expr::Subscript(sub) => {
                                let obj = self.eval(f, &sub.value, depth)?;
                                let key = self.eval(f, &sub.slice, depth)?;
                                match (obj, key) {
                                    (Some(Value::Dict(d)), Some(k)) => {
                                        let found = match value::dict_find(&d.borrow(), &k) {
                                            Ok(found) => found,
                                            Err(e) => {
                                                self.flow(e)?;
                                                return Ok(Ctl::Blocked(
                                                    self.reason.clone().unwrap_or_default(),
                                                ));
                                            }
                                        };
                                        match found {
                                            Some(i) => {
                                                d.borrow_mut().remove(i);
                                            }
                                            None => {
                                                return Err(Abort::Raise {
                                                    exc: "KeyError".into(),
                                                    msg: k.to_string(),
                                                });
                                            }
                                        }
                                    }
                                    (Some(Value::List(l)), Some(Value::Int(i))) => {
                                        let len = l.borrow().len() as i64;
                                        let j = if i < 0 { i + len } else { i };
                                        if !(0..len).contains(&j) {
                                            return Err(Abort::Raise {
                                                exc: "IndexError".into(),
                                                msg: "list assignment index out of range".into(),
                                            });
                                        }
                                        l.borrow_mut().remove(j as usize);
                                    }
                                    (None, _) | (_, None) => {
                                        return Ok(Ctl::Blocked(
                                            self.reason
                                                .clone()
                                                .unwrap_or_else(|| "del of an unknown item".into()),
                                        ));
                                    }
                                    _ => {
                                        return Ok(Ctl::Blocked(
                                            "del of this item is outside the simulation subset"
                                                .into(),
                                        ));
                                    }
                                }
                            }
                            _ => {
                                return Ok(Ctl::Blocked(
                                    "del of this target is outside the simulation subset".into(),
                                ));
                            }
                        }
                    }
                }
                Stmt::With(s) if s.is_async => match self.async_with(f, s, depth)? {
                    Ctl::Normal => {}
                    other => return Ok(other),
                },
                Stmt::With(s) => match self.with_items(f, &s.items, &s.body, depth)? {
                    Ctl::Normal => {}
                    other => return Ok(other),
                },
                Stmt::Break(_) => return Ok(Ctl::Break),
                Stmt::Continue(_) => return Ok(Ctl::Continue),
                Stmt::Return(s) => {
                    let id = self.id(f, "ret", stmt.range(), b'r');
                    let v = match &s.value {
                        Some(e) => self.eval(f, e, depth),
                        None => Ok(Some(Value::None)),
                    };
                    self.record(
                        f,
                        id,
                        NodeKind::Return,
                        "return".into(),
                        &v,
                        Provenance::Computed,
                    );
                    return Ok(Ctl::Return(v?));
                }
                Stmt::If(s) => {
                    let mut clauses: Vec<(Option<&Expr>, &[Stmt])> =
                        vec![(Some(s.test.as_ref()), s.body.as_slice())];
                    clauses.extend(
                        s.elif_else_clauses
                            .iter()
                            .map(|c| (c.test.as_ref(), c.body.as_slice())),
                    );
                    for (test, body) in clauses {
                        let taken = match test {
                            Some(t) => {
                                let id = self.id(f, "cond", t.range(), b'e');
                                let v = self.eval(f, t, depth);
                                let v = match v {
                                    Ok(x) => self.truth_value(x),
                                    e => e,
                                };
                                let truth = v
                                    .as_ref()
                                    .ok()
                                    .map(|x| x.as_ref().map(|x| Value::Bool(x.truthy())));
                                let rec = match &v {
                                    Ok(_) => Ok(truth.flatten()),
                                    Err(Abort::Raise { exc, msg }) => Err(Abort::Raise {
                                        exc: exc.clone(),
                                        msg: msg.clone(),
                                    }),
                                    Err(Abort::Budget(r)) => Err(Abort::Budget(r.clone())),
                                };
                                self.record(
                                    f,
                                    id,
                                    NodeKind::Condition,
                                    "if".into(),
                                    &rec,
                                    Provenance::Computed,
                                );
                                match v? {
                                    Some(x) => x.truthy(),
                                    None => {
                                        return Ok(Ctl::Blocked(
                                            "unknown predicate: branch cannot be chosen".into(),
                                        ));
                                    }
                                }
                            }
                            None => true,
                        };
                        if taken {
                            match self.block(f, body, depth)? {
                                Ctl::Normal => break,
                                other => return Ok(other),
                            }
                        }
                    }
                }
                Stmt::Import(_) | Stmt::ImportFrom(_) => {
                    let package = f.module.path.ends_with("__init__.py");
                    for (local, target) in
                        super::enums::import_aliases(&f.module_name, package, stmt)
                    {
                        f.imports.insert(local, target);
                    }
                }
                Stmt::Try(s) => {
                    if s.is_star {
                        return Ok(Ctl::Blocked(
                            "except* is outside the simulation subset".into(),
                        ));
                    }
                    let outcome: R<Ctl> = match self.block(f, &s.body, depth) {
                        Ok(Ctl::Normal) => self.block(f, &s.orelse, depth),
                        Ok(other) => Ok(other),
                        Err(Abort::Raise { exc, msg }) => {
                            let mut handled = None;
                            for h in &s.handlers {
                                let ast::ExceptHandler::ExceptHandler(h) = h;
                                // `except ValueError, e:`: Python 2 code, which
                                // binds the exception to `e`; Python 3.14 (PEP
                                // 758) would catch either class instead, and
                                // older versions do not parse it.
                                if let Some(Expr::Tuple(t)) = h.type_.as_deref()
                                    && !t.parenthesized
                                    && h.name.is_none()
                                    && let [_, Expr::Name(last)] = t.elts.as_slice()
                                    && last.id.starts_with(|c: char| c.is_ascii_lowercase())
                                {
                                    return Ok(Ctl::Blocked(format!(
                                        "`except {}:` binds the exception as Python 2 code does, which is outside the simulation subset",
                                        &f.module.text[t.range()]
                                    )));
                                }
                                let names: Vec<String> = match h.type_.as_deref() {
                                    None => Vec::new(),
                                    Some(Expr::Tuple(t)) => t
                                        .elts
                                        .iter()
                                        .map(|e| f.module.text[e.range()].to_owned())
                                        .collect(),
                                    Some(e) => vec![f.module.text[e.range()].to_owned()],
                                };
                                let matched = if h.type_.is_none() {
                                    Some(true)
                                } else {
                                    let mut m = Some(false);
                                    for n in &names {
                                        match self.handler_matches(f, &exc, n) {
                                            Some(true) => {
                                                m = Some(true);
                                                break;
                                            }
                                            Some(false) => {}
                                            None => m = None,
                                        }
                                    }
                                    m
                                };
                                match matched {
                                    Some(true) => {
                                        handled = Some(h);
                                        break;
                                    }
                                    Some(false) => {}
                                    None => {
                                        return Ok(Ctl::Blocked(format!(
                                            "cannot tell whether {exc} is caught by except {}",
                                            names.join(", ")
                                        )));
                                    }
                                }
                            }
                            match handled {
                                Some(h) => {
                                    if let Some(name) = &h.name {
                                        // The exception object when it is known
                                        // (see `exception_value`); else unknown.
                                        let v = self.exception_value(&exc, &msg);
                                        self.bind_local(f, name.id.as_str(), v);
                                    }
                                    let saved = f.handling.replace((exc, msg));
                                    let r = self.block(f, &h.body, depth);
                                    f.handling = saved;
                                    // Python deletes the `as` name when the
                                    // handler ends.
                                    if let Some(name) = &h.name {
                                        f.env.remove(name.id.as_str());
                                    }
                                    r
                                }
                                None => Err(Abort::Raise { exc, msg }),
                            }
                        }
                        Err(budget) => return Err(budget),
                    };
                    if s.finalbody.is_empty() {
                        match outcome? {
                            Ctl::Normal => {}
                            other => return Ok(other),
                        }
                    } else {
                        match self.block(f, &s.finalbody, depth)? {
                            Ctl::Normal => match outcome? {
                                Ctl::Normal => {}
                                other => return Ok(other),
                            },
                            // return/break in finally overrides the try outcome.
                            other => return Ok(other),
                        }
                    }
                }
                Stmt::Raise(r) if r.exc.is_none() && f.handling.is_some() => {
                    let (exc, msg) = f.handling.clone().unwrap_or_default();
                    return Err(Abort::Raise { exc, msg });
                }
                Stmt::Raise(r) => {
                    // A value that is not an exception class or object
                    // (`raise NotImplemented`, meant as NotImplementedError;
                    // `raise "text"` from Python 2): CPython raises TypeError.
                    let builtin = |e: &Expr, names: &[&str]| matches!(e, Expr::Name(n) if names.contains(&n.id.as_str()) && !shadowed(f, n.id.as_str()));
                    let not_exception = match r.exc.as_deref() {
                        Some(Expr::Call(c)) if builtin(&c.func, &["NotImplemented"]) => {
                            Some("'NotImplementedType' object is not callable")
                        }
                        Some(e) if builtin(e, &["NotImplemented", "Ellipsis"]) => {
                            Some("exceptions must derive from BaseException")
                        }
                        Some(
                            Expr::NoneLiteral(_)
                            | Expr::BooleanLiteral(_)
                            | Expr::NumberLiteral(_)
                            | Expr::StringLiteral(_)
                            | Expr::BytesLiteral(_)
                            | Expr::FString(_)
                            | Expr::EllipsisLiteral(_),
                        ) => Some("exceptions must derive from BaseException"),
                        _ => None,
                    };
                    if let Some(msg) = not_exception {
                        self.user_raise = Some(("TypeError".into(), msg.into(), None));
                        return Err(Abort::Raise {
                            exc: "TypeError".into(),
                            msg: msg.into(),
                        });
                    }
                    let mut msg_known = true;
                    let mut obj = None;
                    // A class held in a variable (`raise error_type(...)`,
                    // `raise cls`) is named by that class, not the variable.
                    // (`raise e` with a caught exception object is below.)
                    let holder = match r.exc.as_deref() {
                        Some(Expr::Call(c)) => Some((c.func.as_ref(), true)),
                        Some(e @ Expr::Name(_)) => Some((e, false)),
                        _ => None,
                    };
                    let held = match holder {
                        Some((h @ Expr::Name(n), called))
                            if shadowed(f, n.id.as_str())
                                && (called
                                    || !matches!(
                                        f.env.get(n.id.as_str()),
                                        Some(Some(Value::Object(_)))
                                    )) =>
                        {
                            match self.eval(f, h, depth)? {
                                Some(Value::Class(c)) => Some(c.to_string()),
                                // A class from outside imported in the
                                // function (`from fastapi import
                                // HTTPException` in a factory): named as
                                // written, as when the module imports it.
                                Some(Value::Object(o))
                                    if called && value::is_external(&o.class) =>
                                {
                                    Some(n.id.to_string())
                                }
                                _ => {
                                    return Ok(Ctl::Blocked(format!(
                                        "the exception class held in '{}' is not known",
                                        n.id
                                    )));
                                }
                            }
                        }
                        _ => None,
                    };
                    let mut raised = match r.exc.as_deref() {
                        Some(Expr::Call(c)) => self.raised_object(f, c, depth)?,
                        _ => None,
                    };
                    // `raise self._error(...)`: a function of the analyzed
                    // code that returns the exception object to raise.
                    if raised.is_none()
                        && held.is_none()
                        && let Some(Expr::Call(c)) = r.exc.as_deref()
                    {
                        match self.raised_by_function(f, c, depth)? {
                            Some(Ok(found)) => raised = Some(found),
                            Some(Err(reason)) => return Ok(Ctl::Blocked(reason)),
                            None => {}
                        }
                    }
                    let (exc, msg) = match r.exc.as_deref() {
                        Some(Expr::Call(_)) if raised.is_some() => {
                            let Some((name, o)) = raised else {
                                unreachable!()
                            };
                            let msg = self.str_of(&o, false)?;
                            msg_known = msg.is_some();
                            obj = msg_known.then_some(o);
                            (name, msg.unwrap_or_default())
                        }
                        Some(Expr::Call(c)) => {
                            // A class of the analyzed code is named by its symbol,
                            // so handlers in other modules can match it.
                            let text = f.module.text[c.func.range()].to_owned();
                            let name = held.clone().unwrap_or_else(|| {
                                dotted(&c.func)
                                    .filter(|p| !shadowed(f, p[0]))
                                    .and_then(|p| self.resolve_in(f, &p))
                                    .filter(|full| self.snap.enums().records.contains_key(full))
                                    .unwrap_or(text)
                            });
                            // `HTTPException(404, detail=...)` (FastAPI,
                            // Starlette) reads as `404: detail`, as its
                            // str() does.
                            let http = name
                                .rsplit('.')
                                .next()
                                .is_some_and(|n| n.ends_with("HTTPException"));
                            let msg = match c.arguments.args.first() {
                                _ if http => {
                                    msg_known = false;
                                    self.http_exception_text(f, c, depth)?
                                }
                                Some(Expr::StringLiteral(s)) => s.value.to_str().to_owned(),
                                // The message only shows in reasons and str(e).
                                Some(e) => match self.eval(f, e, depth)? {
                                    Some(Value::Str(s)) => s.to_string(),
                                    // repr(e) would differ for a non-str argument.
                                    Some(v) => {
                                        msg_known = false;
                                        match value::to_str(&v) {
                                            Some(t) if !is_placeholder_value(&v) => t,
                                            _ => self.message_shown(f, e),
                                        }
                                    }
                                    None => {
                                        msg_known = false;
                                        self.message_shown(f, e)
                                    }
                                },
                                None => String::new(),
                            };
                            // Several arguments: str(e) is the args tuple.
                            if c.arguments.args.len() > 1 || !c.arguments.keywords.is_empty() {
                                msg_known = false;
                            }
                            (name, msg)
                        }
                        // `raise e` with a caught builtin exception.
                        Some(Expr::Name(n)) if matches!(f.env.get(n.id.as_str()), Some(Some(Value::Object(o))) if self.snap.enums().record_def(&o.class).is_some_and(|r| r.exception_base.is_some())) =>
                        {
                            let Some(Some(o)) = f.env.get(n.id.as_str()).cloned() else {
                                unreachable!()
                            };
                            let msg = self.str_of(&o, false)?;
                            msg_known = msg.is_some();
                            let Value::Object(rc) = &o else {
                                unreachable!()
                            };
                            let name = rc.class.clone();
                            obj = msg_known.then_some(o);
                            (name, msg.unwrap_or_default())
                        }
                        Some(e @ Expr::Name(n)) if matches!(f.env.get(n.id.as_str()), Some(Some(Value::Object(o))) if o.class.starts_with(value::EXCEPTION_PREFIX)) =>
                        {
                            let Some(Some(Value::Object(o))) = f.env.get(n.id.as_str()).cloned()
                            else {
                                unreachable!()
                            };
                            let _ = e;
                            let msg = value::to_str(&Value::Object(o.clone())).unwrap_or_default();
                            obj = Some(Value::Object(o.clone()));
                            (
                                o.class
                                    .trim_start_matches(value::EXCEPTION_PREFIX)
                                    .to_owned(),
                                msg,
                            )
                        }
                        Some(e) => (
                            held.unwrap_or_else(|| f.module.text[e.range()].to_owned()),
                            String::new(),
                        ),
                        None => (
                            "RuntimeError".into(),
                            "re-raise outside an exception handler".into(),
                        ),
                    };
                    self.user_raise = msg_known.then(|| (exc.clone(), msg.clone(), obj));
                    return Err(Abort::Raise { exc, msg });
                }
                Stmt::Match(m) => match self.match_stmt(f, m, depth)? {
                    Ctl::Normal => {}
                    other => return Ok(other),
                },
                other => {
                    let kind = format!("{other:?}");
                    let kind = kind.split(['(', ' ', '{']).next().unwrap_or("?").to_owned();
                    return Ok(Ctl::Blocked(format!(
                        "statement {kind} is outside the simulation subset"
                    )));
                }
            }
        }
        Ok(Ctl::Normal)
    }

    fn binop(&mut self, op: Operator, l: Val, r: Val) -> R<Val> {
        let (Some(l), Some(r)) = (l, r) else {
            return Ok(None);
        };
        // Text joined with the text of external values.
        let text = |v: &Value| matches!(v, Value::Str(_)) || value::is_external_text(v);
        if op == Operator::Add
            && (value::is_external_text(&l) || value::is_external_text(&r))
            && text(&l)
            && text(&r)
        {
            return Ok(self.external_text("str", vec![l, r]));
        }
        // An operator on a value from outside the analyzed code and plain
        // values (`Path(p) / "data"`, `arr * 2`): not known, but the same
        // operator on the same values gives the same value.
        let outside = |v: &Value| matches!(v, Value::Object(o) if value::is_external(&o.class));
        // `path / "x"` and `"x" / path`: a path, whose text is known when
        // both sides' are.
        if op == Operator::Div
            && let Some(info) = self.path_info(&l).or_else(|| self.path_info(&r)).cloned()
            && (matches!(l, Value::Str(_)) || outside(&l))
            && (matches!(r, Value::Str(_)) || outside(&r))
        {
            let text = |v: &Value| match v {
                Value::Str(s) => Some(s.to_string()),
                other => self.path_text(other),
            };
            let joined = match (text(&l), text(&r)) {
                (Some(a), Some(b)) => Some(pathlib::join(&a, &b)),
                _ => None,
            };
            let result = self.external_operator("/", l, r);
            self.note_path(&result, joined, info.pure);
            return Ok(result);
        }
        if (outside(&l) || outside(&r))
            && plain_operand(&l)
            && plain_operand(&r)
            && let Some(sym) = operator_symbol(op)
        {
            return Ok(self.external_operator(sym, l, r));
        }
        if let Some(res) = self.collection_binop(op, &l, &r) {
            return res;
        }
        // `int | None`, also chained (`A | B | C`).
        if op == Operator::BitOr
            && let Some(u) = value::type_union(&l, &r)
        {
            return Ok(Some(u));
        }
        let op = match op {
            Operator::Add => BinOp::Add,
            Operator::Sub => BinOp::Sub,
            Operator::Mult => BinOp::Mul,
            Operator::Div => BinOp::Div,
            Operator::FloorDiv => BinOp::FloorDiv,
            Operator::Mod => BinOp::Mod,
            Operator::Pow => BinOp::Pow,
            Operator::BitAnd
            | Operator::BitOr
            | Operator::BitXor
            | Operator::LShift
            | Operator::RShift
                if !matches!(l, Value::Object(_)) && !matches!(r, Value::Object(_)) =>
            {
                let sym = match op {
                    Operator::BitAnd => "&",
                    Operator::BitOr => "|",
                    Operator::BitXor => "^",
                    Operator::LShift => "<<",
                    _ => ">>",
                };
                return self.flow(value::bitop(sym, &l, &r));
            }
            other => {
                return Ok(self.unknown(format!(
                    "operator {other:?} is outside the simulation subset"
                )));
            }
        };
        if let Some(r) = self.object_binop(op, &l, &r)? {
            return Ok(r);
        }
        self.flow(value::binop(op, &l, &r))
    }

    fn flow(&mut self, flow: Flow) -> R<Val> {
        match flow {
            Flow::Value(v) => Ok(Some(v)),
            Flow::Raise { exc, msg } => Err(Abort::Raise { exc, msg }),
            Flow::Unknown(reason) => Ok(self.unknown(reason)),
        }
    }

    /// The outcome of a change to a container. When it is not known (a
    /// key that is an object with its own `__hash__`), the container is
    /// not what Python has from here on, so the run ends UNKNOWN.
    pub(super) fn must(&mut self, flow: Flow) -> R<Value> {
        match flow {
            Flow::Value(v) => Ok(v),
            Flow::Raise { exc, msg } => Err(Abort::Raise { exc, msg }),
            Flow::Unknown(reason) => {
                self.unknown(reason.clone());
                Err(Abort::Budget(reason))
            }
        }
    }

    fn eval(&mut self, f: &mut Frame<'s>, expr: &Expr, depth: usize) -> R<Val> {
        match self.eval_inner(f, expr, depth) {
            Err(Abort::Raise { msg, .. }) if msg.contains(value::EXTERNAL_TYPE) => {
                self.external_misuse(&msg);
                Ok(None)
            }
            Err(Abort::Raise { exc, msg }) if self.about_outside_base(&exc, &msg) => {
                self.outside_base_misuse(&msg);
                Ok(None)
            }
            other => other,
        }
    }

    fn eval_inner(&mut self, f: &mut Frame<'s>, expr: &Expr, depth: usize) -> R<Val> {
        self.step()?;
        if let Some(v) = literal(expr) {
            return Ok(Some(v));
        }
        match expr {
            Expr::Name(n) if f.cells.contains_key(n.id.as_str()) => {
                let id = f.cells[n.id.as_str()];
                if self.cell_bound.get(id) == Some(&false) {
                    // Never assigned: the enclosing function's own read is
                    // an UnboundLocalError, a nested function's a NameError.
                    return Err(if f.locals.contains(n.id.as_str()) {
                        Abort::Raise {
                            exc: "UnboundLocalError".into(),
                            msg: format!(
                                "cannot access local variable '{}' where it is not associated with a value",
                                n.id
                            ),
                        }
                    } else {
                        Abort::Raise {
                            exc: "NameError".into(),
                            msg: format!(
                                "cannot access free variable '{}' where it is not associated with a value in enclosing scope",
                                n.id
                            ),
                        }
                    });
                }
                let v = self.cell_store.get(id).cloned().flatten();
                if v.is_none() {
                    self.reason
                        .get_or_insert_with(|| format!("'{}' is unknown", n.id));
                }
                Ok(v)
            }
            Expr::Name(n) if f.globals.contains(n.id.as_str()) => {
                let Some(full) = self.snap.enums().resolve(&f.module_name, &[n.id.as_str()]) else {
                    if let Some((full, digest)) = self.bound_elsewhere(f, n.id.as_str()) {
                        return Ok(self.environment_name(&full, &digest));
                    }
                    return Ok(
                        self.unknown(format!("global '{}' is not defined at module level", n.id))
                    );
                };
                match self.module_value(&full, depth)? {
                    Some(v) => Ok(v),
                    None if let Some((full, digest)) = self.bound_elsewhere(f, n.id.as_str()) => {
                        Ok(self.environment_name(&full, &digest))
                    }
                    None => Ok(self.unknown(format!("global '{}' has no known value", n.id))),
                }
            }
            Expr::Name(n) => match f.env.get(n.id.as_str()) {
                Some(v) => {
                    if v.is_none() {
                        self.reason
                            .get_or_insert_with(|| format!("'{}' is unknown", n.id));
                    }
                    Ok(v.clone())
                }
                // Python decides at compile time which names are local: one
                // read before any assignment on this path raises.
                None if f.locals.contains(n.id.as_str())
                    && !f.imports.contains_key(n.id.as_str()) =>
                {
                    Err(Abort::Raise {
                        exc: "UnboundLocalError".into(),
                        msg: format!(
                            "cannot access local variable '{}' where it is not associated with a value",
                            n.id
                        ),
                    })
                }
                None if let Some(full) =
                    self.resolve_in(f, &[n.id.as_str()])
                    && self.module_state.contains_key(&full) =>
                {
                    Ok(self.module_value(&full, depth)?.flatten())
                }
                None => match self.resolve_in(f, &[n.id.as_str()])
                    .and_then(|full| {
                        self.snap
                            .enums()
                            .constant(&full)
                            .or_else(|| stdlib_constant(&full))
                    }) {
                    Some(v) => Ok(Some(v)),
                    None if let Some(full) =
                        self.resolve_in(f, &[n.id.as_str()])
                        && let Some(v) = self.module_value(&full, depth)? =>
                    {
                        Ok(v)
                    }
                    // The module's own name, and its file under the checkout
                    // root `/checkout` (the same place in both versions).
                    None if n.id.as_str() == "__name__" && !f.module_name.is_empty() => {
                        Ok(Some(Value::str(&f.module_name)))
                    }
                    // The package the module belongs to: itself for a
                    // package's `__init__`, else its parent ("" at the top).
                    None if n.id.as_str() == "__package__"
                        && let Some(m) = self.snap.parsed_module(&f.module_name) =>
                    {
                        let package = if m.path.ends_with("__init__.py") {
                            f.module_name.as_str()
                        } else {
                            f.module_name.rsplit_once('.').map_or("", |(p, _)| p)
                        };
                        Ok(Some(Value::str(package)))
                    }
                    None if n.id.as_str() == "__file__"
                        && let Some(m) = self.snap.parsed_module(&f.module_name) =>
                    {
                        Ok(Some(Value::str(&format!(
                            "/checkout/{}",
                            m.path.trim_start_matches("./")
                        ))))
                    }
                    // The module's docstring (`ArgumentParser(description=__doc__)`).
                    None if n.id.as_str() == "__doc__"
                        && let Some(m) = self.snap.parsed_module(&f.module_name) =>
                    {
                        Ok(Some(match m.ast.body.first() {
                            Some(Stmt::Expr(e)) => match e.value.as_ref() {
                                Expr::StringLiteral(s) => Value::str(s.value.to_str()),
                                _ => Value::None,
                            },
                            _ => Value::None,
                        }))
                    }
                    None if self.name_value(f, n.id.as_str()).is_some() => {
                        Ok(self.name_value(f, n.id.as_str()))
                    }
                    // `from pkg import tokens`, `import pkg.util as util`.
                    None if let Some(full) =
                        self.resolve_in(f, &[n.id.as_str()])
                        && self.snap.enums().modules.contains(&full) =>
                    {
                        Ok(Some(Value::Module(full.into())))
                    }
                    None if self.undefined_global(f, n.id.as_str()) => Err(Abort::Raise {
                        exc: "NameError".into(),
                        msg: format!("name '{}' is not defined", n.id),
                    }),
                    // A standard-library class as a value: `file_types =
                    // (StringIO, TextIOBase)` for a later isinstance().
                    None if let Some(full) =
                        self.resolve_in(f, &[n.id.as_str()])
                        && is_stdlib_path(self.snap, &full)
                        && ((foreign_stdlib_class(&full) && !is_special_stdlib(&full))
                            || numbers_level(&full).is_some()) =>
                    {
                        Ok(Some(Value::Class(full.as_str().into())))
                    }
                    // A standard-library module itself (`if fcntl is None:`
                    // after a guarded import): a module, as on Linux.
                    None if let Some(full) = self.resolve_in(f, &[n.id.as_str()])
                        && is_stdlib_path(self.snap, &full)
                        && is_stdlib_module(&full) =>
                    {
                        Ok(Some(Value::Module(full.into())))
                    }
                    // Another standard-library name as a value: what matters
                    // is the call or attribute that uses it, which names itself.
                    None if let Some(full) = self.resolve_in(f, &[n.id.as_str()])
                        && is_stdlib_path(self.snap, &full) =>
                    {
                        self.set_reason(format!(
                            "{full} of the standard library is not a value in the simulation"
                        ));
                        Ok(None)
                    }
                    // Built and changed at import time by code that is
                    // not run: one value from outside the run, the same in
                    // both versions when that code is the same.
                    None if let Some(full) = self.resolve_in(f, &[n.id.as_str()])
                        && let Some(digest) =
                            self.snap.enums().module_changed_digest.get(&full).cloned() =>
                    {
                        Ok(self.environment_name(&full, &digest))
                    }
                    None if self.resolve_in(f, &[n.id.as_str()])
                        .is_some_and(|full| self.snap.enums().module_changed.contains(&full)) =>
                    {
                        Ok(self.unknown(format!(
                            "module-level '{}' may be changed at import time (a decorator, an attribute store or a method call), which is not modeled",
                            n.id
                        )))
                    }
                    // A name imported from a package outside the analyzed
                    // code: not known, but a value of its own.
                    None if let Some(full) = self.resolve_in(f, &[n.id.as_str()])
                        && self.outside_code(&full) =>
                    {
                        Ok(self.external_name(&full))
                    }
                    // `try: from redis import Redis` with a fallback
                    // assignment in the handler: which one applies depends
                    // on what is installed, so the name is external and
                    // `Redis is None` is a question.
                    // So is a standard-library module imported under a
                    // version check there (`if sys.version_info >= (3, 11):
                    // import tomllib`).
                    None if let Some(full) = imported_in_try(&f.module.ast.body, n.id.as_str())
                        && (self.outside_code(&full) || is_stdlib_module(&full)) =>
                    {
                        Ok(self.external_name(&full))
                    }
                    // Bound at import time to literals or values from
                    // outside, depending on the environment.
                    None if let Some((full, digest)) = [
                        self.resolve_in(f, &[n.id.as_str()]),
                        Some(format!("{}.{}", f.module_name, n.id)),
                    ]
                    .into_iter()
                    .flatten()
                    .find_map(|full| {
                        let digest = self.snap.enums().module_external.get(&full)?.clone();
                        Some((full, digest))
                    }) =>
                    {
                        Ok(self.environment_name(&full, &digest))
                    }
                    // Bound by code this run does not cover (another
                    // binding at import time, `global` in a function).
                    None if let Some((full, digest)) = self.bound_elsewhere(f, n.id.as_str()) => {
                        Ok(self.environment_name(&full, &digest))
                    }
                    // `from colorama import *`: a name bound nowhere in the
                    // module comes from the one module outside it.
                    None if let Some(full) = self.star_name(f, n.id.as_str()) => {
                        Ok(stdlib_constant(&full).or_else(|| self.external_name(&full)))
                    }
                    None => Ok(self.unknown(format!(
                        "name '{}' is not a local of {} or a module constant",
                        n.id, f.symbol
                    ))),
                },
            },
            Expr::BinOp(b) => {
                let l = self.eval(f, &b.left, depth)?;
                let r = self.eval(f, &b.right, depth)?;
                self.binop(b.op, l, r)
            }
            Expr::UnaryOp(u) => {
                let v = self.eval(f, &u.operand, depth)?;
                let Some(v) = v else { return Ok(None) };
                match u.op {
                    UnaryOp::Not => {
                        Ok(self.truth_value(Some(v))?.map(|b| Value::Bool(!b.truthy())))
                    }
                    UnaryOp::USub | UnaryOp::UAdd | UnaryOp::Invert
                        if matches!(v, Value::Object(_)) =>
                    {
                        let (dunder, sym) = match u.op {
                            UnaryOp::USub => ("__neg__", "-"),
                            UnaryOp::UAdd => ("__pos__", "+"),
                            _ => ("__invert__", "~"),
                        };
                        if has_method(self.snap, &v, dunder) {
                            self.call_dunder(&v, dunder, Vec::new())
                        } else if value::is_placeholder(match &v {
                            Value::Object(o) => &o.class,
                            _ => "",
                        }) {
                            Ok(self.unknown(format!(
                                "unary {sym} of a synthesized input is not known"
                            )))
                        } else {
                            Err(Abort::Raise {
                                exc: "TypeError".into(),
                                msg: format!(
                                    "bad operand type for unary {sym}: '{}'",
                                    match &v {
                                        Value::Object(o) => o.class_name().to_owned(),
                                        _ => String::new(),
                                    }
                                ),
                            })
                        }
                    }
                    UnaryOp::USub => self.flow(value::negate(&v)),
                    UnaryOp::UAdd => match v {
                        Value::Int(_) | Value::Bool(_) | Value::Float(_) | Value::BigInt(_) => {
                            self.flow(value::binop(BinOp::Add, &Value::Int(0), &v))
                        }
                        // +Decimal applies the context (rounds to 28 digits).
                        Value::Decimal(d) => self.flow(value::dec_flow(d.plus())),
                        Value::TimeDelta(_) => Ok(Some(v)),
                        other => self.flow(value::raise(
                            "TypeError",
                            &format!("bad operand type for unary +: '{}'", other.type_name()),
                        )),
                    },
                    UnaryOp::Invert => match &v {
                        Value::Int(_) | Value::Bool(_) | Value::BigInt(_) => {
                            // ~x == -x - 1
                            self.flow(value::bitop("^", &v, &Value::Int(-1)))
                        }
                        other => self.flow(value::raise(
                            "TypeError",
                            &format!("bad operand type for unary ~: '{}'", other.type_name()),
                        )),
                    },
                }
            }
            Expr::BoolOp(b) => {
                // Python returns the deciding operand and evaluates no further.
                let mut last = Some(Value::None);
                for (i, e) in b.values.iter().enumerate() {
                    last = self.eval(f, e, depth)?;
                    let Some(v) = last.clone() else {
                        if i + 1 < b.values.len() {
                            f.blocked =
                                Some("unknown operand: short-circuit cannot be decided".into());
                        }
                        return Ok(None);
                    };
                    let Some(tv) = self.truth_value(Some(v))? else {
                        if i + 1 < b.values.len() {
                            f.blocked =
                                Some("unknown truth value: short-circuit cannot be decided".into());
                        }
                        return Ok(None);
                    };
                    let stop = match b.op {
                        ast::BoolOp::And => !tv.truthy(),
                        ast::BoolOp::Or => tv.truthy(),
                    };
                    if stop {
                        break;
                    }
                }
                Ok(last)
            }
            // `sys.version_info >= (3, 8)` in a function: decided for
            // Python 3 as at module level (docs/SIMULATION.md).
            Expr::Compare(c)
                if c.operands.iter().any(mentions_version_info)
                    && !shadowed(f, "sys")
                    && let Some(b) = super::version_truth(expr, &f.module.ast.body, 0) =>
            {
                Ok(Some(Value::Bool(b)))
            }
            // `name in obj.__dict__`: whether the object has its own
            // attribute of that name.
            Expr::Compare(c)
                if matches!(&c.ops[..], [ast::CmpOp::In | ast::CmpOp::NotIn])
                    && matches!(&c.operands[1], Expr::Attribute(d) if d.attr.id.as_str() == "__dict__") =>
            {
                let Expr::Attribute(d) = &c.operands[1] else {
                    unreachable!()
                };
                let key = self.eval(f, &c.operands[0], depth)?;
                let owner = self.eval(f, &d.value, depth)?;
                let (Some(key), Some(owner)) = (key, owner) else {
                    return Ok(None);
                };
                Ok(self.own_attr(&owner, &key).map(|found| {
                    Value::Bool(found.is_some() == matches!(c.ops[0], ast::CmpOp::In))
                }))
            }
            Expr::Compare(c) => {
                let mut left = self.eval(f, &c.operands[0], depth)?;
                let mut result = Some(Value::Bool(true));
                for (i, (op, right_expr)) in c.ops.iter().zip(c.operands[1..].iter()).enumerate() {
                    let last = i + 2 >= c.operands.len();
                    let membership = matches!(op, ast::CmpOp::In | ast::CmpOp::NotIn);
                    // A display with a starred item (`x in (*kinds, None)`)
                    // is built like any other container.
                    let elements = match right_expr {
                        Expr::Tuple(x) if membership => Some(&x.elts),
                        Expr::List(x) if membership => Some(&x.elts),
                        Expr::Set(x) if membership => Some(&x.elts),
                        _ => None,
                    }
                    .filter(|elts| !elts.iter().any(|e| matches!(e, Expr::Starred(_))));
                    let (right, outcome) = if let Some(elts) = elements {
                        let mut items = Vec::new();
                        for e in elts.iter() {
                            items.push(self.eval(f, e, depth)?);
                        }
                        if !last {
                            return Ok(self.unknown("a container in a comparison chain is outside the simulation subset"));
                        }
                        let found = match &left {
                            Some(l)
                                if matches!(l, Value::Object(o) if value::is_external(&o.class))
                                    && items.iter().all(Option::is_some) =>
                            {
                                let items: Vec<Value> = items.iter().flatten().cloned().collect();
                                self.external_member(l, &items)
                            }
                            Some(l) => member_of(l, &items),
                            None => Flow::Unknown(String::new()),
                        };
                        (None, found)
                    } else {
                        let right = self.eval(f, right_expr, depth)?;
                        // `==` of an object whose base class is outside the
                        // analyzed code, which may define `__eq__`: known
                        // only for the object itself.
                        if matches!(op, ast::CmpOp::Eq | ast::CmpOp::NotEq)
                            && let (Some(l), Some(r)) = (&left, &right)
                            && [l, r].iter().any(|v| {
                                matches!(v, Value::Object(o)
                                    if !value::is_placeholder(&o.class)
                                        && self.snap.enums().find_method(&o.class, "__eq__").is_none()
                                        && self.outside_base(&o.class).is_some())
                            })
                            && !matches!(value::identical(l, r), Flow::Value(Value::Bool(true)))
                        {
                            return Ok(self.unknown(
                                "comparing an object whose base class is outside the analyzed code: that class may define __eq__",
                            ));
                        }
                        let custom = match (&left, &right) {
                            (Some(l), Some(r))
                                if (is_custom_object(l) || is_custom_object(r))
                                    && !matches!(
                                        op,
                                        ast::CmpOp::In
                                            | ast::CmpOp::NotIn
                                            | ast::CmpOp::Is
                                            | ast::CmpOp::IsNot
                                    ) =>
                            {
                                Some(self.object_compare(op, l, r)?)
                            }
                            (Some(l), Some(r)) => self.enum_order(op, l, r, depth)?,
                            _ => None,
                        };
                        let outcome = match (&left, &right) {
                            _ if custom.is_some() => match custom.clone().flatten() {
                                Some(v) => Flow::Value(v),
                                None => Flow::Unknown(self.reason.clone().unwrap_or_else(|| "custom comparison result is unknown".into())),
                            },
                            // `x in VALID` with a tuple, list or set of the
                            // analyzed code: one `==` question per item.
                            (Some(l), Some(r))
                                if membership
                                    && matches!(l, Value::Object(o) if value::is_external(&o.class))
                                    && let Some(items) = match r {
                                        Value::List(_) | Value::Tuple(_) => r.seq_items(),
                                        Value::Set(items, _) => Some(items.borrow().clone()),
                                        Value::Dict(d) => Some(d.borrow().iter().map(|(k, _)| k.clone()).collect()),
                                        _ => None,
                                    } =>
                            {
                                self.external_member(l, &items)
                            }
                            // `"name" in columns` with a set or list that
                            // holds values from outside the analyzed code:
                            // one `==` question per such item.
                            (Some(l), Some(r))
                                if membership
                                    && !matches!(l, Value::Object(o) if value::is_placeholder(&o.class))
                                    && let Some(items) = match r {
                                        Value::List(_) | Value::Tuple(_) => r.seq_items(),
                                        Value::Set(items, _) => Some(items.borrow().clone()),
                                        Value::Dict(d) => Some(d.borrow().iter().map(|(k, _)| k.clone()).collect()),
                                        _ => None,
                                    }
                                    && items.iter().any(|x| matches!(x, Value::Object(o) if value::is_external(&o.class))) =>
                            {
                                let mut found = Flow::Value(Value::Bool(false));
                                for item in &items {
                                    let eq = if matches!(item, Value::Object(o) if value::is_external(&o.class)) {
                                        self.external_compare(ast::CmpOp::Eq, item, l)
                                    } else {
                                        value::compare(CmpOp::Eq, l, item)
                                    };
                                    match eq {
                                        Flow::Value(v) if v.truthy() => {
                                            found = Flow::Value(Value::Bool(true));
                                            break;
                                        }
                                        Flow::Value(_) => {}
                                        other => {
                                            found = other;
                                            break;
                                        }
                                    }
                                }
                                found
                            }
                            (Some(l), Some(r))
                                if matches!(l, Value::Object(o) if value::is_external(&o.class))
                                    || matches!(r, Value::Object(o) if value::is_external(&o.class)) =>
                            {
                                self.external_compare(*op, l, r)
                            }
                            // An input Explore made up for a class it could
                            // not build (`adj > 0` with `adj: np.ndarray`):
                            // that class decides, so the answer is a
                            // question about the input, as for a value from
                            // outside. Its identity is known.
                            (Some(l), Some(r))
                                if !matches!(op, ast::CmpOp::Is | ast::CmpOp::IsNot)
                                    && (is_made_up_input(l) || is_made_up_input(r)) =>
                            {
                                self.external_compare(*op, l, r)
                            }
                            (Some(l), Some(r)) => match op {
                                ast::CmpOp::Lt => value::compare(CmpOp::Lt, l, r),
                                ast::CmpOp::LtE => value::compare(CmpOp::LtE, l, r),
                                ast::CmpOp::Gt => value::compare(CmpOp::Gt, l, r),
                                ast::CmpOp::GtE => value::compare(CmpOp::GtE, l, r),
                                ast::CmpOp::Eq => value::compare(CmpOp::Eq, l, r),
                                ast::CmpOp::NotEq => value::compare(CmpOp::NotEq, l, r),
                                ast::CmpOp::Is | ast::CmpOp::IsNot => value::identical(l, r),
                                ast::CmpOp::In | ast::CmpOp::NotIn if has_method(self.snap, r, "__contains__") => {
                                    match self.call_dunder(r, "__contains__", vec![Some(l.clone())])? {
                                        Some(v) => Flow::Value(Value::Bool(v.truthy())),
                                        None => Flow::Unknown(self.reason.clone().unwrap_or_default()),
                                    }
                                }
                                ast::CmpOp::In | ast::CmpOp::NotIn if self.enum_class(r) => {
                                    match l {
                                        Value::Enum(m) => Flow::Value(Value::Bool(self.iterate(r).is_ok_and(|ms| ms.iter().any(|x| matches!(x, Value::Enum(y) if y.symbol() == m.symbol()))))),
                                        _ => Flow::Unknown("membership of a non-member value in an Enum class is outside the simulation subset".into()),
                                    }
                                }
                                ast::CmpOp::In | ast::CmpOp::NotIn
                                    if matches!(r, Value::List(_) | Value::Tuple(_))
                                        && (is_custom_object(l) || r.seq_items().is_some_and(|xs| xs.iter().any(is_custom_object))) =>
                                {
                                    let items = r.seq_items().unwrap_or_default();
                                    let mut found = Some(false);
                                    for item in items.iter() {
                                        match self.equal_items(l, item)? {
                                            Some(true) => {
                                                found = Some(true);
                                                break;
                                            }
                                            Some(false) => {}
                                            None => {
                                                found = None;
                                                break;
                                            }
                                        }
                                    }
                                    match found {
                                        Some(b) => Flow::Value(Value::Bool(b)),
                                        None => Flow::Unknown(self.reason.clone().unwrap_or_else(|| "custom comparison result is unknown".into())),
                                    }
                                }
                                ast::CmpOp::In | ast::CmpOp::NotIn => value::contains(l, r),
                            },
                            _ => Flow::Unknown(String::new()),
                        };
                        (right, outcome)
                    };
                    let negated = matches!(op, ast::CmpOp::IsNot | ast::CmpOp::NotIn);
                    result = match outcome {
                        Flow::Unknown(r) if r.is_empty() => None,
                        other => self
                            .flow(other)?
                            .map(|v| if negated { Value::Bool(!v.truthy()) } else { v }),
                    };
                    match &result {
                        Some(r) if !r.truthy() => break,
                        Some(_) => {}
                        None => {
                            if !last {
                                f.blocked =
                                    Some("unknown comparison in a chain cannot be decided".into());
                            }
                            return Ok(None);
                        }
                    }
                    left = right;
                }
                Ok(result)
            }
            Expr::Attribute(a) => {
                if let Some(parts) = dotted(expr)
                    && !shadowed(f, parts[0])
                    && let Some(full) = self.resolve_in(f, &parts)
                    && let Some(v) = self.symbol_value(&full, parts.len() > 1, depth)?
                {
                    return Ok(v);
                }
                let obj = self.eval(f, &a.value, depth)?;
                let Some(obj) = obj else { return Ok(None) };
                if let Value::Module(m) = &obj {
                    let attr = a.attr.id.as_str();
                    if attr == "__name__" {
                        return Ok(Some(Value::str(m)));
                    }
                    let full = format!("{m}.{attr}");
                    if let Some(v) = self.symbol_value(&full, true, depth)? {
                        return Ok(v);
                    }
                    return Ok(self.unknown(format!(
                        "attribute .{attr} of module {m} is outside the simulation subset"
                    )));
                }
                if let Value::Func(fv) = &obj {
                    if let Some(v) = self.func_attr(fv, a.attr.id.as_str(), depth)? {
                        return Ok(v);
                    }
                    return match a.attr.id.as_str() {
                        "__name__" => Ok(Some(Value::str(
                            fv.symbol.rsplit('.').next().unwrap_or(&fv.symbol),
                        ))),
                        "__qualname__" => Ok(match self.qualname_of(&obj) {
                            Some(q) => Some(q),
                            None => self.unknown(
                                "__qualname__ of this function is outside the simulation subset",
                            ),
                        }),
                        "__doc__" => Ok(match self.doc_of(&obj) {
                            Some(d) => Some(d),
                            None => self.unknown(
                                "__doc__ of this function is outside the simulation subset",
                            ),
                        }),
                        other => Ok(self.unknown(format!(
                            "attribute .{other} of a function is outside the simulation subset"
                        ))),
                    };
                }
                if let Value::Class(c) = &obj {
                    let attr = a.attr.id.as_str();
                    if attr == "__name__" {
                        return Ok(Some(Value::str(c.rsplit('.').next().unwrap_or(c))));
                    }
                    // `str.lower` as a value: an unbound builtin method.
                    if &**c == "str"
                        && SIMULATED_CALLS.contains(&format!("<builtin>.str.{attr}").as_str())
                    {
                        return Ok(Some(builtin_func(&format!("str.{attr}"))));
                    }
                    if let Some(v) = self.snap.enums().class_attr(c, attr) {
                        return Ok(Some(v));
                    }
                    if let Some(v) = self.class_expr_value(c, attr, false, depth)? {
                        if let Some(held) = &v
                            && let Some(got) = self.descriptor_get(held, None, c, attr, depth)?
                        {
                            return Ok(got);
                        }
                        return Ok(v);
                    }
                    if let Some((symbol, kind)) = self
                        .snap
                        .enums()
                        .find_method(c, attr)
                        .map(|(s, k)| (s, k.to_owned()))
                    {
                        if kind == "decorated"
                            && let Some(v) =
                                self.decorated_descriptor(&symbol, None, c, attr, depth)?
                        {
                            return Ok(v);
                        }
                        return Ok(Some(Value::Func(std::rc::Rc::new(value::FuncVal {
                            symbol,
                            captured: Vec::new(),
                            bound: (kind == "classmethod").then(|| obj.clone()),
                            raw: false,
                            lambda: None,
                            partial: Vec::new(),
                            partial_kwargs: Vec::new(),
                            attrs: Default::default(),
                        }))));
                    }
                    if let Some(m) = self.snap.enums().member(c, attr) {
                        return Ok(Some(m));
                    }
                    return Ok(self.unknown(format!(
                        "attribute .{attr} of class {c} is outside the simulation subset"
                    )));
                }
                if let Value::Object(o) = &obj
                    && a.attr.id.as_str() != "__class__"
                {
                    let attr = a.attr.id.as_str();
                    if let Some(v) = o.get(attr) {
                        if value::is_placeholder(&o.class) {
                            self.external_seen(&v);
                        } else if let Some(held) = self.data_descriptor(&o.class, attr, depth)?
                            && let Some(got) =
                                self.descriptor_get(&held, Some(&obj), &o.class, attr, depth)?
                        {
                            return Ok(got);
                        }
                        return Ok(Some(v));
                    }
                    if let Some(why) = o.unknown_reason(attr) {
                        return Ok(self.unknown_attr(attr, &why));
                    }
                    if let Some(got) = stdlib::url_result_attr(o, attr) {
                        return Ok(match got? {
                            Ok(v) => Some(v),
                            Err(why) => self.unknown(why),
                        });
                    }
                    if let Some(base) = self.outside_init_shadows(o, attr) {
                        return Ok(self.unknown(outside_init_set(attr, &base)));
                    }
                    let found = self
                        .snap
                        .enums()
                        .find_method(&o.class, attr)
                        .map(|(s, k)| (s, k.to_owned()));
                    if let Some((symbol, kind)) = found {
                        if kind == "property" {
                            return self.invoke(
                                &symbol,
                                Binding::Call {
                                    args: vec![Some(obj.clone())],
                                    kwargs: Vec::new(),
                                },
                                depth + 1,
                            );
                        }
                        if kind == "cached_property" {
                            return self.cached_property(o, attr, &symbol, &obj, depth);
                        }
                        if kind == "decorated"
                            && let Some(v) = self.decorated_descriptor(
                                &symbol,
                                Some(&obj),
                                &o.class,
                                attr,
                                depth,
                            )?
                        {
                            return Ok(v);
                        }
                        let bound = if kind == "classmethod" {
                            Value::Class(o.class.as_str().into())
                        } else {
                            obj.clone()
                        };
                        return Ok(Some(Value::Func(std::rc::Rc::new(value::FuncVal {
                            symbol,
                            captured: Vec::new(),
                            bound: (kind != "staticmethod").then_some(bound),
                            raw: false,
                            lambda: None,
                            partial: Vec::new(),
                            partial_kwargs: Vec::new(),
                            attrs: Default::default(),
                        }))));
                    }
                    if let Some(v) = self.snap.enums().class_attr(&o.class, attr) {
                        return Ok(Some(v));
                    }
                    if let Some(v) = self.class_expr_value(&o.class, attr, true, depth)? {
                        if let Some(held) = &v
                            && let Some(got) =
                                self.descriptor_get(held, Some(&obj), &o.class, attr, depth)?
                        {
                            return Ok(got);
                        }
                        return Ok(v);
                    }
                    // An object synthesized by exploration has only the
                    // attributes the explored function reads.
                    // An object whose class is not known (an input built
                    // by exploration, a value from outside the analyzed
                    // code): another attribute is an external value too.
                    if value::is_placeholder(&o.class) {
                        if attr.starts_with("__") && attr.ends_with("__") {
                            return Ok(self.unknown(format!(
                                "attribute .{attr} of a value from outside the analyzed code is not known"
                            )));
                        }
                        // Text made from an outside value is a `str`: what
                        // `str` lacks raises, as in CPython.
                        if value::is_external_text(&obj)
                            && super::builtin_attrs::instance_attrs("str")
                                .is_some_and(|a| a.binary_search(&attr).is_err())
                        {
                            return Err(Abort::Raise {
                                exc: "AttributeError".into(),
                                msg: format!("'str' object has no attribute '{attr}'"),
                            });
                        }
                        if let Some(code) = status_code(&format!(
                            "{}.{attr}",
                            value::placeholder_label(&o.class)
                        )) {
                            return Ok(Some(Value::Int(code)));
                        }
                        if let Some(v) = self.path_attribute(o, attr) {
                            return Ok(v);
                        }
                        return Ok(match o.grow(attr) {
                            Some(v) => {
                                self.external_seen(&v);
                                Some(v)
                            }
                            None => self.unknown(format!(
                                "attribute .{attr} of {} is not known",
                                value::placeholder_label(&o.class)
                            )),
                        });
                    }
                    if attr == "__class__" {
                        return Ok(Some(Value::Class(o.class.as_str().into())));
                    }
                    if self.snap.enums().class_binds(&o.class, attr) {
                        return Ok(self.unknown(format!(
                            "class attribute .{attr} of {} is not a known constant",
                            o.class_name()
                        )));
                    }
                    // `__dict__`, `__module__`, `__doc__`...: every instance
                    // has them; they are not modeled.
                    if attr.starts_with("__") && attr.ends_with("__") {
                        return Ok(self.unknown(format!(
                            "attribute .{attr} of an object is outside the simulation subset"
                        )));
                    }
                    // Builtin exceptions have attributes of their class
                    // (`errno`, `filename`, `code`, `value`, ...).
                    if o.class.starts_with(value::EXCEPTION_PREFIX) {
                        return Ok(self.unknown(format!(
                            "attribute .{attr} of a builtin {} is outside the simulation subset",
                            o.class_name()
                        )));
                    }
                    // `threading.local()` is an empty attribute bag; other
                    // standard-library objects have attributes not modeled.
                    if o.class == "_thread._local" {
                        return Err(Abort::Raise {
                            exc: "AttributeError".into(),
                            msg: format!("'_thread._local' object has no attribute '{attr}'"),
                        });
                    }
                    // `writer(log.debug)`: a logging method held in a value
                    // logs nothing the run follows, as when called.
                    if o.class == "logging.Logger" && LOGGER_NOOPS.contains(&attr) {
                        return Ok(Some(builtin_func(&format!("logging.Logger.{attr}"))));
                    }
                    if is_opaque_stdlib_object(&o.class) {
                        return Ok(self.unknown(format!(
                            "attribute .{attr} of a {} is outside the simulation subset",
                            o.class
                        )));
                    }
                    if let Some(got) = self.getattr_hook(o, attr) {
                        return got;
                    }
                    // Not in the analyzed code: a base class outside it
                    // may provide the attribute.
                    if self.outside_base(&o.class).is_some() {
                        return Ok(self.inherited_outside(o, attr));
                    }
                    return Err(Abort::Raise {
                        exc: "AttributeError".into(),
                        msg: format!("'{}' object has no attribute '{attr}'", o.class_name()),
                    });
                }
                let int = |v: i64| Ok(Some(Value::Int(v)));
                if let Value::Slice(s) = &obj {
                    match a.attr.id.as_str() {
                        "start" => return Ok(Some(s[0].clone())),
                        "stop" => return Ok(Some(s[1].clone())),
                        "step" => return Ok(Some(s[2].clone())),
                        _ => {}
                    }
                }
                if let Some(v) = re_calls::re_attribute(&obj, a.attr.id.as_str()) {
                    return Ok(Some(v));
                }
                if matches!(obj, Value::Pattern(_) | Value::Match(_))
                    && matches!(a.attr.id.as_str(), "lastindex" | "lastgroup" | "regs")
                {
                    return Ok(self.unknown(format!(
                        "re.Match.{} is outside the simulation subset",
                        a.attr.id
                    )));
                }
                match (&obj, a.attr.id.as_str()) {
                    (Value::Enum(m), "__class__") => {
                        Ok(Some(Value::Class(m.class.as_str().into())))
                    }
                    (Value::Object(o), "__class__") => {
                        Ok(Some(Value::Class(o.class.as_str().into())))
                    }
                    (Value::Date(d), "year") => int(d.year as i64),
                    (Value::Date(d), "month") => int(d.month as i64),
                    (Value::Date(d), "day") => int(d.day as i64),
                    (Value::DateTime(d), "year") => int(d.date.year as i64),
                    (Value::DateTime(d), "month") => int(d.date.month as i64),
                    (Value::DateTime(d), "day") => int(d.date.day as i64),
                    (Value::DateTime(d), "hour") => int(d.hour as i64),
                    (Value::DateTime(d), "minute") => int(d.minute as i64),
                    (Value::DateTime(d), "second") => int(d.second as i64),
                    (Value::DateTime(d), "microsecond") => int(d.micro as i64),
                    (Value::TimeDelta(d), "days") => int(d.days),
                    (Value::TimeDelta(d), "seconds") => int(d.seconds),
                    (Value::TimeDelta(d), "microseconds") => int(d.micro),
                    (Value::Enum(m), "name") => Ok(Some(Value::str(&m.name))),
                    (Value::Enum(m), "value") => match &m.value {
                        Some(v) => Ok(Some(v.clone())),
                        None => {
                            Ok(self.unknown(format!("value of {} is not a literal", m.symbol())))
                        }
                    },
                    // An attribute a builtin type does not have at all
                    // (`.key` of an int): CPython's AttributeError.
                    (
                        Value::None
                        | Value::Bool(_)
                        | Value::Int(_)
                        | Value::Float(_)
                        | Value::Str(_)
                        | Value::List(_)
                        | Value::Tuple(_)
                        | Value::Dict(_)
                        | Value::Set(..),
                        attr,
                    ) if matches!(
                        obj.type_name(),
                        "NoneType" | "bool" | "int" | "float" | "str" | "list" | "tuple"
                            | "dict" | "set" | "frozenset"
                    ) && super::builtin_attrs::instance_attrs(obj.type_name())
                        .is_some_and(|attrs| attrs.binary_search(&attr).is_err()) =>
                    {
                        Err(Abort::Raise {
                            exc: "AttributeError".into(),
                            msg: format!(
                                "'{}' object has no attribute '{attr}'",
                                obj.type_name()
                            ),
                        })
                    }
                    (_, attr) => Ok(self.unknown(format!(
                        "attribute .{attr} of a {} is outside the simulation subset",
                        obj.type_name()
                    ))),
                }
            }
            Expr::If(i) => {
                let t = self.eval(f, &i.test, depth)?;
                let t = self.truth_value(t)?;
                match t {
                    Some(t) if t.truthy() => self.eval(f, &i.body, depth),
                    Some(_) => self.eval(f, &i.orelse, depth),
                    None => {
                        f.blocked = Some("unknown test in a conditional expression".into());
                        Ok(None)
                    }
                }
            }
            // `obj.__dict__.get(name[, default])`: the object's own
            // attribute, past any descriptor of its class.
            Expr::Call(call)
                if call.arguments.keywords.is_empty()
                    && matches!(call.arguments.args.len(), 1 | 2)
                    && !call
                        .arguments
                        .args
                        .iter()
                        .any(|a| matches!(a, Expr::Starred(_)))
                    && matches!(&*call.func, Expr::Attribute(m)
                        if m.attr.id.as_str() == "get"
                            && matches!(&*m.value, Expr::Attribute(d) if d.attr.id.as_str() == "__dict__")) =>
            {
                let Expr::Attribute(m) = &*call.func else {
                    unreachable!()
                };
                let Expr::Attribute(d) = &*m.value else {
                    unreachable!()
                };
                let owner = self.eval(f, &d.value, depth)?;
                let key = self.eval(f, &call.arguments.args[0], depth)?;
                let default = match call.arguments.args.get(1) {
                    Some(e) => self.eval(f, e, depth)?,
                    None => Some(Value::None),
                };
                let (Some(owner), Some(key)) = (owner, key) else {
                    return Ok(None);
                };
                Ok(match self.own_attr(&owner, &key) {
                    Some(Some(v)) => Some(v),
                    Some(None) => default,
                    None => None,
                })
            }
            Expr::Call(call) => self.call(f, expr, call, depth),
            Expr::List(l) => {
                let Some(items) = self.display_items(f, &l.elts, depth)? else {
                    return Ok(None);
                };
                Ok(Some(Value::list(items)))
            }
            Expr::Tuple(l) => {
                let Some(items) = self.display_items(f, &l.elts, depth)? else {
                    return Ok(None);
                };
                Ok(Some(Value::tuple(items)))
            }
            Expr::Dict(d) => {
                let out = Value::dict(Vec::new());
                let Value::Dict(cell) = &out else {
                    unreachable!()
                };
                for item in &d.items {
                    let Some(k) = &item.key else {
                        // `{**other, ...}`: the pairs of a dict, in order.
                        let Some(m) = self.eval(f, &item.value, depth)? else {
                            return Ok(None);
                        };
                        let Value::Dict(src) = &m else {
                            if matches!(m, Value::Object(_)) {
                                return Ok(self.unknown("**unpacking of an object in a dict is outside the simulation subset"));
                            }
                            return Err(Abort::Raise {
                                exc: "TypeError".into(),
                                msg: format!("'{}' object is not a mapping", m.type_name()),
                            });
                        };
                        let pairs = src.borrow().clone();
                        for (k, v) in pairs {
                            self.dict_store(cell, k, v)?;
                        }
                        continue;
                    };
                    let Some(k) = self.eval(f, k, depth)? else {
                        return Ok(None);
                    };
                    let Some(v) = self.eval(f, &item.value, depth)? else {
                        return Ok(None);
                    };
                    self.dict_store(cell, k, v)?;
                }
                Ok(Some(out))
            }
            Expr::Subscript(s) => {
                // `Color["RED"]`: a member by name.
                if let Some(parts) = dotted(&s.value)
                    && !shadowed(f, parts[0])
                    && let Some(class) = self.resolve_in(f, &parts)
                    && self.snap.enums().classes.contains_key(&class)
                {
                    let Some(key) = self.eval(f, &s.slice, depth)? else {
                        return Ok(None);
                    };
                    let found = as_str(&key).and_then(|k| self.snap.enums().member(&class, k));
                    return match found {
                        Some(m) => Ok(Some(m)),
                        None => Err(Abort::Raise {
                            exc: "KeyError".into(),
                            msg: key.to_string(),
                        }),
                    };
                }
                // `obj.__dict__[name]`: the object's own attribute, past
                // any descriptor of its class.
                if let Expr::Attribute(a) = &*s.value
                    && a.attr.id.as_str() == "__dict__"
                {
                    let Some(owner) = self.eval(f, &a.value, depth)? else {
                        return Ok(None);
                    };
                    let Some(key) = self.eval(f, &s.slice, depth)? else {
                        return Ok(None);
                    };
                    return match self.own_attr(&owner, &key) {
                        Some(Some(v)) => Ok(Some(v)),
                        Some(None) => Err(Abort::Raise {
                            exc: "KeyError".into(),
                            msg: key.to_string(),
                        }),
                        None => Ok(None),
                    };
                }
                let Some(obj) = self.eval(f, &s.value, depth)? else {
                    return Ok(None);
                };
                // A function its decorators replaced (`@triton.jit` makes a
                // kernel that `kernel[grid]` indexes): what they made of it.
                let obj = match &obj {
                    Value::Func(fv) if self.decorators_replace(fv) => {
                        match self.decorated(&fv.symbol.clone(), depth)? {
                            Ok(v) => v,
                            Err(text) => {
                                let why = match self.reason.take() {
                                    Some(r) => format!("decorator @{text} could not be applied ({r})"),
                                    None => format!("decorator @{text} is outside the simulation subset"),
                                };
                                return Ok(self.unknown(why));
                            }
                        }
                    }
                    _ => obj,
                };
                // `Box[int]`, `list[str]`: a generic alias (`Generic[T]` and
                // builtin collections define `__class_getitem__`), which the
                // evaluator does not model.
                if let Value::Class(c) = &obj {
                    let short = c.rsplit('.').next().unwrap_or(c);
                    return Ok(self.unknown(format!(
                        "the generic alias {short}[...] is outside the simulation subset"
                    )));
                }
                // `a[:, 0]`, `a[..., None]` of a value from outside the
                // analyzed code (numpy and torch indexing): an item named
                // by the index.
                if let Value::Object(o) = &obj
                    && value::has_outside_items(&o.class)
                    && let Expr::Tuple(t) = s.slice.as_ref()
                    && is_numpy_index(t)
                {
                    return Ok(match self.numpy_index_text(f, t, depth)? {
                        None => None,
                        Some(None) => self.unknown(
                            "an item of a value from outside the analyzed code under this key",
                        ),
                        Some(Some(text)) => self.external_item(o, &text),
                    });
                }
                if let Expr::Slice(sl) = s.slice.as_ref() {
                    let mut bound = |e: &Option<Box<Expr>>| -> R<Val> {
                        match e {
                            Some(e) => self.eval(f, e, depth),
                            None => Ok(Some(Value::None)),
                        }
                    };
                    let (lo, hi, st) = (bound(&sl.lower)?, bound(&sl.upper)?, bound(&sl.step)?);
                    let (Some(lo), Some(hi), Some(st)) = (lo, hi, st) else {
                        return Ok(None);
                    };
                    // A bound from outside the analyzed code may be an int
                    // (`t[:m.end()]`): its value is not known, and no
                    // `TypeError` is made up about the placeholder.
                    if [&lo, &hi, &st]
                        .iter()
                        .any(|b| matches!(b, Value::Object(o) if value::is_placeholder(&o.class)))
                    {
                        return Ok(self.unknown("a slice bound from outside the analyzed code"));
                    }
                    if let Value::Object(o) = &obj
                        && value::has_outside_items(&o.class)
                    {
                        let part = |v: &Value| match v {
                            Value::None => Some(String::new()),
                            Value::Int(i) => Some(i.to_string()),
                            _ => None,
                        };
                        return Ok(match (part(&lo), part(&hi), &st) {
                            (Some(a), Some(b), Value::None) => {
                                let item = self.external_item(o, &format!("{a}:{b}"));
                                // A slice of outside text is text too.
                                match item {
                                    Some(v) if value::is_external_text(&obj) => {
                                        self.external_text("str", vec![v])
                                    }
                                    other => other,
                                }
                            }
                            _ => self.unknown(
                                "this slice of a value from outside the analyzed code",
                            ),
                        });
                    }
                    // An object whose class defines `__getitem__` gets the
                    // `slice` itself.
                    if matches!(obj, Value::Object(_)) && has_method(self.snap, &obj, "__getitem__")
                    {
                        let key = Value::Slice(std::rc::Rc::new([lo, hi, st]));
                        return self.call_dunder(&obj, "__getitem__", vec![Some(key)]);
                    }
                    if let Value::List(l) = &obj
                        && l.kind != value::ListKind::Plain
                    {
                        return Err(Abort::Raise {
                            exc: "TypeError".into(),
                            msg: "sequence index must be integer, not 'slice'".into(),
                        });
                    }
                    return self.flow(value::slice(&obj, &lo, &hi, &st));
                }
                let Some(key) = self.eval(f, &s.slice, depth)? else {
                    return Ok(None);
                };
                if let Value::Object(o) = &obj
                    && value::has_outside_items(&o.class)
                {
                    return Ok(self.external_subscript(o, &key));
                }
                if has_method(self.snap, &obj, "__getitem__") {
                    return self.call_dunder(&obj, "__getitem__", vec![Some(key)]);
                }
                if let Some(r) = self.outside_key_item(&obj, &key) {
                    return r;
                }
                if let Value::Match(m) = &obj {
                    return self.match_method(m, "__getitem__", vec![key], Vec::new());
                }
                if let Some(r) = self.collection_index(&obj, &key, depth) {
                    return r;
                }
                self.flow(value::index(&obj, &key))
            }
            Expr::Set(x) => {
                let Some(items) = self.display_items(f, &x.elts, depth)? else {
                    return Ok(None);
                };
                self.flow(value::make_set(items, false))
            }
            Expr::SetComp(c) => {
                let mut acc = Vec::new();
                match self.comprehension(
                    f,
                    &c.generators,
                    0,
                    &CompKind::Unordered(&c.elt),
                    &mut acc,
                    depth,
                )? {
                    CompEnd::Unknown(r) => Ok(self.unknown(r)),
                    _ => self.flow(value::make_set(
                        acc.into_iter().map(|(_, v)| v).collect(),
                        false,
                    )),
                }
            }
            Expr::ListComp(c) => {
                let mut acc = Vec::new();
                match self.comprehension(
                    f,
                    &c.generators,
                    0,
                    &CompKind::List(&c.elt),
                    &mut acc,
                    depth,
                )? {
                    CompEnd::Unknown(r) => Ok(self.unknown(r)),
                    _ => Ok(Some(Value::list(acc.into_iter().map(|(_, v)| v).collect()))),
                }
            }
            Expr::DictComp(c) => {
                let mut acc = Vec::new();
                let Some(key) = c.key.as_deref() else {
                    return Ok(self.unknown(
                        "dict unpacking in a comprehension is outside the simulation subset",
                    ));
                };
                match self.comprehension(
                    f,
                    &c.generators,
                    0,
                    &CompKind::Dict(key, &c.value),
                    &mut acc,
                    depth,
                )? {
                    CompEnd::Unknown(r) => Ok(self.unknown(r)),
                    _ => {
                        let out = Value::dict(Vec::new());
                        let Value::Dict(cell) = &out else {
                            unreachable!()
                        };
                        for (k, v) in acc {
                            self.dict_store(cell, k, v)?;
                        }
                        Ok(Some(out))
                    }
                }
            }
            Expr::Lambda(l) => {
                let mut free = std::collections::HashSet::new();
                collect_loads(&l.body, &mut free);
                if let Some(p) = l.parameters.as_deref() {
                    for a in p
                        .posonlyargs
                        .iter()
                        .chain(p.args.iter())
                        .chain(p.kwonlyargs.iter())
                    {
                        free.remove(a.parameter.name.id.as_str());
                    }
                    for a in p.vararg.iter().chain(p.kwarg.iter()) {
                        free.remove(a.name.id.as_str());
                    }
                }
                self.bind_imported(f, &free, depth);
                let mut captured: Vec<(String, Val)> =
                    f.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
                self.share_cells(f, &free, &mut captured);
                // Defaults are evaluated when the lambda is created
                // (`lambda x, i=i: x + i` in a loop binds the current i).
                if let Some(p) = l.parameters.as_deref() {
                    for pd in p
                        .posonlyargs
                        .iter()
                        .chain(p.args.iter())
                        .chain(p.kwonlyargs.iter())
                    {
                        if let Some(expr) = pd.default.as_deref()
                            && literal(expr).is_none()
                            && let Some(v) = self.eval(f, expr, depth)?
                        {
                            captured
                                .push((format!("{DEFAULT_KEY}{}", pd.parameter.name.id), Some(v)));
                        }
                    }
                }
                Ok(Some(Value::Func(std::rc::Rc::new(value::FuncVal {
                    symbol: format!("{}.<lambda>", f.symbol),
                    captured,
                    bound: None,
                    raw: true,
                    lambda: Some((
                        f.symbol.clone(),
                        u32::from(l.range.start()),
                        u32::from(l.range.end()),
                    )),
                    partial: Vec::new(),
                    partial_kwargs: Vec::new(),
                    attrs: Default::default(),
                }))))
            }
            Expr::Named(n) => {
                let v = self.eval(f, &n.value, depth)?;
                if let Some(ctl) = self.assign(f, &n.target, v.clone(), depth)? {
                    if let Ctl::Blocked(r) = ctl {
                        f.blocked = Some(r);
                    }
                    return Ok(None);
                }
                Ok(v)
            }
            Expr::Await(a) => {
                // `await asyncio.wait_for(c, t)`, `await asyncio.shield(c)`:
                // the awaitable's result (time is not modeled, so it never
                // times out); `await asyncio.gather(c1, c2)`: their results
                // in order, awaited one after another.
                if let Expr::Call(c) = a.value.as_ref()
                    && let Some(name) = dotted(&c.func)
                        .filter(|p| !shadowed(f, p[0]))
                        .and_then(|p| self.resolve_in(f, &p))
                    && matches!(
                        name.as_str(),
                        "asyncio.wait_for" | "asyncio.shield" | "asyncio.gather"
                    )
                    && !self.stubs.contains_key(&name)
                    && let Some(r) = self.await_combinator(f, &name, c, depth)?
                {
                    return Ok(r);
                }
                // `await asyncio.sleep(...)`: time is not modeled; it gives None.
                if let Expr::Call(c) = a.value.as_ref()
                    && dotted(&c.func)
                        .filter(|p| !shadowed(f, p[0]))
                        .and_then(|p| self.resolve_in(f, &p))
                        .as_deref()
                        == Some("asyncio.sleep")
                {
                    for arg in c.arguments.args.iter() {
                        self.eval(f, arg, depth)?;
                    }
                    self.notes
                        .insert("asyncio.sleep() does not wait; it gives None".into());
                    return Ok(Some(Value::None));
                }
                self.last_call_stubbed = false;
                let Some(v) = self.eval(f, &a.value, depth)? else {
                    return Ok(None);
                };
                // A stub of an awaited call stands for the awaited result.
                if matches!(a.value.as_ref(), Expr::Call(_))
                    && std::mem::take(&mut self.last_call_stubbed)
                    && !matches!(v, Value::Coro(_))
                {
                    return Ok(Some(v));
                }
                self.await_value(&v, depth)
            }
            // A generator expression held as a value: evaluated now.
            Expr::Generator(g) => {
                let ahead = self.read_ahead.take() == Some(g.range());
                let items = match self.generator_items(f, g, depth, false) {
                    Err(Abort::Raise { exc, .. }) if ahead => {
                        return Ok(self.unknown(format!(
                            "a generator expression raised {exc} while read ahead for a consumer that may stop before that item"
                        )));
                    }
                    other => other?,
                };
                match items {
                    Some(items) => Ok(Some(Value::generator(
                        "<genexpr>",
                        items,
                        value::GenEnd::Done,
                    ))),
                    None => Ok(None),
                }
            }
            Expr::Yield(y) if f.cm.is_some() => {
                let i = f.cm.unwrap_or_default();
                let v = match &y.value {
                    Some(e) => self.eval(f, e, depth)?,
                    None => Some(Value::None),
                };
                let Some(Some(mut hook)) = self.cm_hooks.get_mut(i).map(Option::take) else {
                    return Ok(None);
                };
                if hook.outcome.is_some() {
                    self.cm_hooks[i] = Some(hook);
                    f.blocked = Some("a @contextmanager generator that yields twice".into());
                    return Ok(None);
                }
                hook.yielded = Some(v.clone());
                let mut out = match hook.target {
                    Some(t) => match self.assign(&mut hook.frame, t, v, hook.depth) {
                        Ok(Some(ctl)) => Ok(ctl),
                        Ok(None) => Ok(Ctl::Normal),
                        Err(e) => Err(e),
                    },
                    None => Ok(Ctl::Normal),
                };
                if matches!(out, Ok(Ctl::Normal)) {
                    out = if hook.rest.is_empty() {
                        self.block(&mut hook.frame, hook.body, hook.depth)
                    } else {
                        self.with_items(&mut hook.frame, hook.rest, hook.body, hook.depth)
                    };
                }
                // What the generator sees at its `yield`.
                let seen = match &out {
                    Ok(Ctl::Blocked(r)) => {
                        f.blocked = Some(r.clone());
                        Ok(None)
                    }
                    Ok(_) => Ok(Some(Value::None)),
                    Err(Abort::Raise { exc, msg }) => Err(Abort::Raise {
                        exc: exc.clone(),
                        msg: msg.clone(),
                    }),
                    Err(Abort::Budget(r)) => Err(Abort::Budget(r.clone())),
                };
                hook.outcome = Some(out);
                self.cm_hooks[i] = Some(hook);
                seen
            }
            Expr::Yield(y) if f.yields.is_some() => {
                let v = match &y.value {
                    Some(e) => self.eval(f, e, depth)?,
                    None => Some(Value::None),
                };
                let Some(v) = v else {
                    f.blocked = Some(
                        self.reason
                            .clone()
                            .unwrap_or_else(|| "an unknown value was yielded".into()),
                    );
                    return Ok(None);
                };
                if f.yields
                    .as_ref()
                    .is_some_and(|y| y.len() >= value::MAX_ITEMS)
                {
                    f.blocked = Some("the generator yielded more items than the limit".into());
                    return Ok(None);
                }
                if let Some(id) = f.watch {
                    watch::yielded(id, value::container_serials(&v));
                }
                if let Some(ys) = f.yields.as_mut() {
                    ys.push(v);
                }
                // What `send()` would pass in: plain iteration sends None.
                Ok(Some(Value::None))
            }
            Expr::YieldFrom(y) if f.yields.is_some() => {
                let Some(it) = self.eval(f, &y.value, depth)? else {
                    f.blocked = Some(
                        self.reason
                            .clone()
                            .unwrap_or_else(|| "yield from an unknown iterable".into()),
                    );
                    return Ok(None);
                };
                match self.iterate(&it) {
                    Ok(items) => {
                        if let Some(id) = f.watch {
                            for item in &items {
                                watch::yielded(id, value::container_serials(item));
                            }
                        }
                        let ys = f.yields.get_or_insert_with(Vec::new);
                        if ys.len() + items.len() > value::MAX_ITEMS {
                            f.blocked =
                                Some("the generator yielded more items than the limit".into());
                            return Ok(None);
                        }
                        ys.extend(items);
                        Ok(Some(Value::None))
                    }
                    Err(Flow::Raise { exc, msg }) => Err(Abort::Raise { exc, msg }),
                    Err(e) => {
                        let r = match e {
                            Flow::Unknown(r) => r,
                            _ => "yield from an unknown iterable".into(),
                        };
                        f.blocked = Some(r.clone());
                        Ok(self.unknown(r))
                    }
                }
            }

            Expr::FString(fs) => self.fstring(f, fs, depth),
            Expr::BytesLiteral(b) => Ok(Some(Value::Bytes(b.value.bytes().collect()))),
            // A slice inside a key (`obj[1:2, 0]`): a `slice` object.
            Expr::Slice(sl) => {
                let mut parts = [Value::None, Value::None, Value::None];
                for (part, e) in parts.iter_mut().zip([&sl.lower, &sl.upper, &sl.step]) {
                    if let Some(e) = e {
                        let Some(v) = self.eval(f, e, depth)? else {
                            return Ok(None);
                        };
                        *part = v;
                    }
                }
                Ok(Some(Value::Slice(std::rc::Rc::new(parts))))
            }
            other => {
                let kind = format!("{other:?}");
                let kind = kind.split(['(', ' ', '{']).next().unwrap_or("?").to_owned();
                Ok(self.unknown(format!(
                    "expression {kind} is outside the simulation subset"
                )))
            }
        }
    }

    /// Bind `v` to an assignment target. `Some(ctl)` stops the block.
    fn assign(&mut self, f: &mut Frame<'s>, target: &Expr, v: Val, depth: usize) -> R<Option<Ctl>> {
        match target {
            Expr::Name(n) if f.cells.contains_key(n.id.as_str()) => {
                let id = f.cells[n.id.as_str()];
                if let Some(slot) = self.cell_store.get_mut(id) {
                    *slot = v;
                }
                if let Some(b) = self.cell_bound.get_mut(id) {
                    *b = true;
                }
                Ok(None)
            }
            Expr::Name(n) if f.globals.contains(n.id.as_str()) => {
                match self.snap.enums().resolve(&f.module_name, &[n.id.as_str()]) {
                    Some(full) => {
                        watch::global_write();
                        self.module_state.insert(full, v);
                        Ok(None)
                    }
                    None => Ok(Some(Ctl::Blocked(format!(
                        "global '{}' is not defined at module level",
                        n.id
                    )))),
                }
            }
            Expr::Name(n) => {
                f.env.insert(n.id.to_string(), v);
                Ok(None)
            }
            Expr::Tuple(_) | Expr::List(_) => {
                let elts = match target {
                    Expr::Tuple(x) => &x.elts,
                    Expr::List(x) => &x.elts,
                    _ => unreachable!(),
                };
                let starred: Vec<usize> = elts
                    .iter()
                    .enumerate()
                    .filter(|(_, e)| matches!(e, Expr::Starred(_)))
                    .map(|(i, _)| i)
                    .collect();
                if let [star] = starred.as_slice() {
                    // `a, *rest, z = items`: the starred name takes a list.
                    let star = *star;
                    let Some(v) = v else {
                        for e in elts.iter() {
                            let t = match e {
                                Expr::Starred(s) => s.value.as_ref(),
                                other => other,
                            };
                            if let Some(ctl) = self.assign(f, t, None, depth)? {
                                return Ok(Some(ctl));
                            }
                        }
                        return Ok(None);
                    };
                    let items = match self.iterate(&v) {
                        Ok(items) => items,
                        Err(e) => {
                            self.flow(e)?;
                            return Ok(Some(Ctl::Blocked(self.reason.clone().unwrap_or_default())));
                        }
                    };
                    let fixed = elts.len() - 1;
                    if items.len() < fixed {
                        return Err(Abort::Raise {
                            exc: "ValueError".into(),
                            msg: format!(
                                "not enough values to unpack (expected at least {fixed}, got {})",
                                items.len()
                            ),
                        });
                    }
                    let tail = elts.len() - star - 1;
                    for (i, e) in elts.iter().enumerate() {
                        let (t, item) = match e {
                            Expr::Starred(s) => (
                                s.value.as_ref(),
                                Value::list(items[star..items.len() - tail].to_vec()),
                            ),
                            other if i < star => (other, items[i].clone()),
                            other => (other, items[items.len() - (elts.len() - i)].clone()),
                        };
                        if let Some(ctl) = self.assign(f, t, Some(item), depth)? {
                            return Ok(Some(ctl));
                        }
                    }
                    return Ok(None);
                }
                if !starred.is_empty() {
                    return Ok(Some(Ctl::Blocked(
                        "more than one starred target is a syntax error".into(),
                    )));
                }
                let items = match &v {
                    // `a, b = outside()`: the two items of the result.
                    Some(Value::Object(o)) if value::is_external(&o.class) => {
                        let mut items = Vec::new();
                        for i in 0..elts.len() {
                            match self.external_item(o, &i.to_string()) {
                                Some(item) => items.push(item),
                                None => {
                                    return Ok(Some(Ctl::Blocked(
                                        self.reason.clone().unwrap_or_default(),
                                    )));
                                }
                            }
                        }
                        Some(items)
                    }
                    Some(v) => Some(match self.iterate(v) {
                        Ok(items) => items,
                        Err(e) => {
                            self.flow(e)?;
                            return Ok(Some(Ctl::Blocked(self.reason.clone().unwrap_or_default())));
                        }
                    }),
                    None => None,
                };
                if let Some(items) = &items
                    && items.len() != elts.len()
                {
                    let msg = if items.len() > elts.len() {
                        format!("too many values to unpack (expected {})", elts.len())
                    } else {
                        format!(
                            "not enough values to unpack (expected {}, got {})",
                            elts.len(),
                            items.len()
                        )
                    };
                    return Err(Abort::Raise {
                        exc: "ValueError".into(),
                        msg,
                    });
                }
                for (i, e) in elts.iter().enumerate() {
                    let item = items.as_ref().map(|x| x[i].clone());
                    if let Some(ctl) = self.assign(f, e, item, depth)? {
                        return Ok(Some(ctl));
                    }
                }
                Ok(None)
            }
            // `xs[a:b] = items` on a list (step 1).
            Expr::Subscript(s) if matches!(s.slice.as_ref(), Expr::Slice(sl) if sl.step.is_none()) =>
            {
                let Expr::Slice(sl) = s.slice.as_ref() else {
                    unreachable!()
                };
                let obj = self.eval(f, &s.value, depth)?;
                let bound = |e: &Option<Box<Expr>>,
                             this: &mut Self,
                             f: &mut Frame<'s>|
                 -> R<Option<Option<Value>>> {
                    match e {
                        None => Ok(Some(None)),
                        Some(e) => Ok(this.eval(f, e, depth)?.map(Some)),
                    }
                };
                let lower = bound(&sl.lower, self, f)?;
                let upper = bound(&sl.upper, self, f)?;
                // `a[1:3] = v` on a value from outside the analyzed code:
                // an item named by the slice, as `a[1:3]` reads it.
                if let (Some(Value::Object(o)), Some(lower), Some(upper), Some(v)) =
                    (&obj, &lower, &upper, &v)
                    && value::has_outside_items(&o.class)
                {
                    let part = |b: &Option<Value>| match b {
                        None | Some(Value::None) => Some(String::new()),
                        Some(Value::Int(i)) => Some(i.to_string()),
                        _ => None,
                    };
                    let text = part(lower)
                        .zip(part(upper))
                        .map(|(a, b)| format!("{a}:{b}"));
                    return Ok(self.store_outside_item(o, text, v.clone()));
                }
                let (Some(Value::List(l)), Some(lower), Some(upper), Some(v)) =
                    (obj, lower, upper, v)
                else {
                    return Ok(Some(Ctl::Blocked(
                        "slice assignment with an unknown or non-list container, bound or value"
                            .into(),
                    )));
                };
                let items = match self.iterate(&v) {
                    Ok(items) => items,
                    Err(_) => {
                        return Err(Abort::Raise {
                            exc: "TypeError".into(),
                            msg: "must assign iterable to extended slice".into(),
                        });
                    }
                };
                let n = l.borrow().len() as i64;
                let clamp = |b: Option<Value>, default: i64| -> Option<i64> {
                    match b {
                        None | Some(Value::None) => Some(default),
                        Some(v) => value::slice_int(&v)
                            .map(|i| if i < 0 { (i + n).max(0) } else { i.min(n) }),
                    }
                };
                let (Some(a), Some(b)) = (clamp(lower, 0), clamp(upper, n)) else {
                    return Err(Abort::Raise {
                        exc: "TypeError".into(),
                        msg: "slice indices must be integers or None or have an __index__ method"
                            .into(),
                    });
                };
                let b = b.max(a);
                l.borrow_mut().splice(a as usize..b as usize, items);
                Ok(None)
            }
            // `obj.__dict__[name] = value` stores the attribute past any
            // descriptor or `__setattr__` (a lazily computed attribute).
            Expr::Subscript(s) if matches!(&*s.value, Expr::Attribute(a) if a.attr.id.as_str() == "__dict__") =>
            {
                let Expr::Attribute(a) = &*s.value else {
                    unreachable!()
                };
                let obj = self.eval(f, &a.value, depth)?;
                let key = self.eval(f, &s.slice, depth)?;
                match (obj, key, v) {
                    (Some(Value::Object(o)), Some(Value::Str(name)), Some(v))
                        if o.kind == value::ObjectKind::Plain
                            && !value::is_placeholder(&o.class)
                            && !o.unresolved =>
                    {
                        o.set(&name, v);
                        Ok(None)
                    }
                    (Some(_), Some(_), Some(_)) => {
                        let why = "item assignment to .__dict__ of this value is outside the simulation subset";
                        self.unknown(why);
                        Ok(Some(Ctl::Blocked(why.into())))
                    }
                    _ => Ok(Some(Ctl::Blocked(
                        "item assignment with an unknown container, key or value".into(),
                    ))),
                }
            }
            Expr::Subscript(s) => {
                let obj = self.eval(f, &s.value, depth)?;
                // `a[:, -1, :] = v` of a value from outside the analyzed
                // code: an item named by the index, as `a[:, -1, :]` reads it.
                if let (Some(Value::Object(o)), Some(v)) = (&obj, &v)
                    && value::has_outside_items(&o.class)
                    && let Expr::Tuple(t) = s.slice.as_ref()
                    && is_numpy_index(t)
                {
                    return Ok(match self.numpy_index_text(f, t, depth)? {
                        None => Some(Ctl::Blocked(
                            "item assignment with an unknown container, key or value".into(),
                        )),
                        Some(text) => self.store_outside_item(o, text, v.clone()),
                    });
                }
                let key = self.eval(f, &s.slice, depth)?;
                match (obj, key, v) {
                    (Some(obj), Some(key), Some(v)) => self.store_item(&obj, key, v),
                    _ => Ok(Some(Ctl::Blocked(
                        "item assignment with an unknown container, key or value".into(),
                    ))),
                }
            }
            Expr::Attribute(a) => {
                let obj = self.eval(f, &a.value, depth)?;
                match (obj, v) {
                    // `token._root_node = self`: a global of that module,
                    // for the rest of the run.
                    (Some(Value::Module(m)), v) => {
                        let full = format!("{m}.{}", a.attr.id);
                        if v.is_none() {
                            let why = self
                                .reason
                                .clone()
                                .unwrap_or_else(|| "an unknown value was assigned to it".into());
                            self.module_reasons.insert(full.clone(), why);
                        }
                        watch::global_write();
                        self.module_state.insert(full, v);
                        Ok(None)
                    }
                    (Some(Value::Object(o)), Some(v)) => {
                        if self.set_attr(&o, a.attr.id.as_str(), v, depth)? {
                            Ok(None)
                        } else {
                            Ok(Some(Ctl::Blocked(
                                self.reason
                                    .clone()
                                    .unwrap_or_else(|| "a property setter stopped".into()),
                            )))
                        }
                    }
                    // `func.flag = value` (decorators mark functions).
                    (Some(Value::Func(fv)), Some(v)) => {
                        fv.set_attr(a.attr.id.as_str(), v);
                        Ok(None)
                    }
                    (Some(other), Some(_)) if has_dict(&other) => {
                        let why = format!(
                            "setting an attribute of a {} is outside the simulation subset",
                            other.type_name()
                        );
                        self.unknown(why.clone());
                        Ok(Some(Ctl::Blocked(why)))
                    }
                    (Some(other), Some(_)) if !matches!(other, Value::Object(_)) => {
                        Err(Abort::Raise {
                            exc: "AttributeError".into(),
                            msg: format!(
                                "'{}' object has no attribute '{}' and no __dict__ for setting new attributes",
                                other.type_name(),
                                a.attr.id
                            ),
                        })
                    }
                    // A known object takes an unknown value: the attribute
                    // is unknown from here on, the run goes on.
                    (Some(Value::Object(o)), None)
                        if o.kind == value::ObjectKind::Plain
                            && !self.snap.enums().is_custom(&o.class)
                            && self
                                .snap
                                .enums()
                                .property_setter(&o.class, a.attr.id.as_str())
                                .is_none() =>
                    {
                        let why = self
                            .reason
                            .clone()
                            .unwrap_or_else(|| "a value that is not known".into());
                        o.set_unknown(a.attr.id.as_str(), why);
                        Ok(None)
                    }
                    _ => Ok(Some(Ctl::Blocked(
                        "attribute assignment with an unknown object or value".into(),
                    ))),
                }
            }
            _ => Ok(Some(Ctl::Blocked(format!(
                "assignment to {} is outside the simulation subset",
                f.module.text[target.range()].to_owned()
            )))),
        }
    }

    /// A parameter default that can be known without running module code:
    /// a literal, a tuple of literals, or a module constant / Enum member.
    fn default_value(&self, f: &Frame<'s>, d: &Expr) -> Option<Value> {
        if let Some(v) = literal(d) {
            return Some(v);
        }
        match d {
            Expr::Tuple(t) => t
                .elts
                .iter()
                .map(|e| self.default_value(f, e))
                .collect::<Option<Vec<_>>>()
                .map(Value::tuple),
            // A method's default is computed in the class body: a constant
            // of the class itself (`prefix=default_prefix`) comes first.
            Expr::Name(n)
                if let Some((class, _)) = f.symbol.rsplit_once('.')
                    && let Some(v) = self
                        .snap
                        .enums()
                        .record_def(class)
                        .and_then(|r| r.class_attrs.get(n.id.as_str()))
                        .map(super::enums::Lit::value) =>
            {
                Some(v)
            }
            Expr::Name(_) | Expr::Attribute(_) => {
                let parts = dotted(d)?;
                let full = self.snap.enums().resolve(&f.module_name, &parts)?;
                self.snap
                    .enums()
                    .constant(&full)
                    .or_else(|| self.snap.enums().member_by_symbol(&full))
                    .or_else(|| stdlib_constant(&full))
            }
            // `frozenset()` and `tuple()`: empty and immutable, so the one
            // value made when the `def` runs is what each call gets.
            Expr::Call(c)
                if c.arguments.args.is_empty()
                    && c.arguments.keywords.is_empty()
                    && let Expr::Name(n) = c.func.as_ref()
                    && !shadowed(f, n.id.as_str())
                    && self
                        .snap
                        .enums()
                        .resolve(&f.module_name, &[n.id.as_str()])
                        .is_none() =>
            {
                match n.id.as_str() {
                    "frozenset" => {
                        Some(Value::Set(std::rc::Rc::new(Tracked::new(Vec::new())), true))
                    }
                    "tuple" => Some(Value::tuple(Vec::new())),
                    _ => None,
                }
            }
            // An operator on constants (`referer=BASE + "/"`), computed
            // once when the `def` runs, as here.
            Expr::BinOp(b) => {
                let op = match b.op {
                    Operator::Add => value::BinOp::Add,
                    Operator::Sub => value::BinOp::Sub,
                    Operator::Mult => value::BinOp::Mul,
                    Operator::Div => value::BinOp::Div,
                    Operator::FloorDiv => value::BinOp::FloorDiv,
                    Operator::Mod => value::BinOp::Mod,
                    Operator::Pow => value::BinOp::Pow,
                    _ => return None,
                };
                let l = self.default_value(f, &b.left)?;
                let r = self.default_value(f, &b.right)?;
                match value::binop(op, &l, &r) {
                    Flow::Value(v) => Some(v),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// Call a dunder method of an object value.
    fn call_dunder(&mut self, obj: &Value, name: &str, args: Vec<Val>) -> R<Val> {
        if name == "__exit__"
            && let Value::Object(o) = obj
            && o.class == "contextlib.suppress"
        {
            let raised = match args.first() {
                Some(Some(Value::Class(c))) => c.to_string(),
                Some(Some(Value::None)) => return Ok(Some(Value::Bool(false))),
                _ => return Ok(None),
            };
            let Some(Value::Tuple(excs)) = o.get("excs") else {
                return Ok(None);
            };
            let mut unknown = false;
            for e in excs.iter() {
                let Value::Class(h) = e else { continue };
                match self.exception_class_matches(&raised, h) {
                    Some(true) => return Ok(Some(Value::Bool(true))),
                    Some(false) => {}
                    None => unknown = true,
                }
            }
            return Ok((!unknown).then_some(Value::Bool(false)));
        }
        // Standard-library managers never suppress exceptions.
        if name == "__exit__" && opaque_enter(obj).is_some() {
            if let Value::Object(o) = obj
                && matches!(o.class.as_str(), "io.StringIO" | "io.BytesIO")
            {
                o.set("closed", Value::Bool(true));
            }
            return Ok(Some(Value::Bool(false)));
        }
        let class = match obj {
            Value::Object(o) => o.class.clone(),
            Value::Enum(m) => m.class.clone(),
            _ => return Ok(None),
        };
        let Some((symbol, _)) = self.snap.enums().find_method(&class, name) else {
            return Ok(None);
        };
        let mut all = vec![Some(obj.clone())];
        all.extend(args);
        let depth = self.depth_now;
        self.invoke(
            &symbol,
            Binding::Call {
                args: all,
                kwargs: Vec::new(),
            },
            depth + 1,
        )
    }

    /// The base class outside the analyzed code whose constructor was given
    /// `name` as a keyword, when the class body of the analyzed code also
    /// has `name` (a field default, a class attribute, a method): what the
    /// constructor stored hides it, and is not known. Other names read as
    /// attributes the base gives.
    fn outside_init_shadows(&self, o: &value::Object, name: &str) -> Option<String> {
        let base = value::outside_init_keyword(o, name)?;
        let enums = self.snap.enums();
        let bases = enums
            .record_def(&o.class)
            .map(|r| r.bases.clone())
            .unwrap_or_default();
        let in_body = enums.class_attr(&o.class, name).is_some()
            || enums.class_binds(&o.class, name)
            || std::iter::once(o.class.as_str())
                .chain(bases.iter().map(String::as_str))
                .any(|c| {
                    enums.record_def(c).is_some_and(|r| {
                        r.class_exprs.contains_key(name) || r.methods.contains_key(name)
                    })
                });
        in_body.then_some(base)
    }

    /// `__getattr__(self, name)` of the class of an object of the analyzed
    /// code, which CPython calls when the usual lookup finds nothing; `None`
    /// when the class defines none.
    fn getattr_hook(&mut self, o: &std::rc::Rc<value::Object>, name: &str) -> Option<R<Val>> {
        if value::is_placeholder(&o.class) {
            return None;
        }
        let (symbol, kind) = self
            .snap
            .enums()
            .find_method(&o.class, "__getattr__")
            .map(|(s, k)| (s, k.to_owned()))?;
        if !kind.is_empty() {
            return Some(Ok(self.unknown(format!(
                "a {kind} __getattr__ is outside the simulation subset"
            ))));
        }
        if let Some(base) = self.outside_base(&o.class) {
            return Some(Ok(self.unknown(format!(
                "attribute .{name} of {} comes from {base}, a base class outside the analyzed code, or from its __getattr__",
                o.class_name()
            ))));
        }
        let depth = self.depth_now;
        Some(self.invoke(
            &symbol,
            Binding::Call {
                args: vec![Some(Value::Object(o.clone())), Some(Value::str(name))],
                kwargs: Vec::new(),
            },
            depth + 1,
        ))
    }

    /// The truth of a value, calling `__bool__` or `__len__` of objects.
    fn truth_value(&mut self, v: Val) -> R<Val> {
        let Some(v) = v else { return Ok(None) };
        // A path is always true.
        if self.path_info(&v).is_some() {
            return Ok(Some(Value::Bool(true)));
        }
        if let Value::Object(o) = &v
            && value::is_external(&o.class)
        {
            let label = value::question_label(o);
            let about = [value::placeholder_label(&o.class).to_owned()];
            if self
                .stubs
                .get(&format!("?{label} is None"))
                .is_some_and(Value::truthy)
            {
                let key = format!("?{label} is None");
                self.answered_about(&about, key.clone());
                self.note_fact(
                    key,
                    &about,
                    crate::model::Fact::Eq(crate::model::Lit::None),
                    true,
                );
                self.known_equal.insert(label, crate::model::Lit::None);
                return Ok(Some(Value::Bool(false)));
            }
            let key = format!("?bool({label})");
            // Equal to a plain value already: its truth follows.
            if let Some(answer) = self
                .known_equal
                .get(&label)
                .and_then(crate::model::Lit::truthy)
            {
                self.answered_about(&about, key.clone());
                self.note_fact(key, &about, crate::model::Fact::Truthy, answer);
                return Ok(Some(Value::Bool(answer)));
            }
            return Ok(match self.decide(&about, &format!("bool({label})")) {
                Some(answer) => {
                    let answer = self.fitting_answer(&about, &crate::model::Fact::Truthy, answer);
                    self.note_fact(key, &about, crate::model::Fact::Truthy, answer);
                    Some(Value::Bool(answer))
                }
                None => self.unknown(unanswered(&format!("bool({label})"))),
            });
        }
        if has_method(self.snap, &v, "__bool__") {
            return Ok(self
                .call_dunder(&v, "__bool__", Vec::new())?
                .map(|b| Value::Bool(b.truthy())));
        }
        if has_method(self.snap, &v, "__len__") {
            return Ok(self
                .call_dunder(&v, "__len__", Vec::new())?
                .map(|n| Value::Bool(n.truthy())));
        }
        // A base class outside the analyzed code may define `__bool__` or
        // `__len__`: a question, as for a value from outside.
        if let Value::Object(o) = &v
            && self.outside_base(&o.class).is_some()
        {
            let question = format!("bool({} object)", o.class);
            return Ok(
                match self.decide(&[format!("{} object", o.class)], &question) {
                    Some(answer) => Some(Value::Bool(answer)),
                    None => self.unknown(unanswered(&question)),
                },
            );
        }
        Ok(Some(v))
    }

    /// `str(obj)` / `repr(obj)` through `__str__` and `__repr__`.
    /// `fmt.format(*args, **kwargs)`: auto-numbered, indexed and named
    /// fields with `!r`/`!s` and format specs; attribute or item access in
    /// a field and nested specs are outside the subset.
    fn str_format(&mut self, fmt: &str, args: &[Value], kwargs: &[(String, Value)]) -> R<Val> {
        let chars: Vec<char> = fmt.chars().collect();
        let mut out = String::new();
        let mut i = 0;
        let mut auto = 0usize;
        let mut manual = false;
        let err = |m: &str| {
            Err(Abort::Raise {
                exc: "ValueError".into(),
                msg: m.into(),
            })
        };
        while i < chars.len() {
            match chars[i] {
                '{' if chars.get(i + 1) == Some(&'{') => {
                    out.push('{');
                    i += 2;
                }
                '}' if chars.get(i + 1) == Some(&'}') => {
                    out.push('}');
                    i += 2;
                }
                '}' => return err("Single '}' encountered in format string"),
                '{' => {
                    // The closing brace at depth zero (specs may nest one level).
                    let mut level = 0;
                    let mut end = None;
                    for (k, c) in chars[i + 1..].iter().enumerate() {
                        match c {
                            '{' => level += 1,
                            '}' if level == 0 => {
                                end = Some(k);
                                break;
                            }
                            '}' => level -= 1,
                            _ => {}
                        }
                    }
                    let Some(end) = end else {
                        return err("Single '{' encountered in format string");
                    };
                    let mut field: String = chars[i + 1..i + 1 + end].iter().collect();
                    i += end + 2;
                    if field.contains('{') {
                        // `{0:{1}}`, `{x:>{w}}`: nested fields name an argument.
                        let Some((head, spec)) = field.split_once(':') else {
                            return err("unexpected '{' in field name");
                        };
                        let mut new_spec = String::new();
                        let mut rest = spec;
                        while let Some(open) = rest.find('{') {
                            new_spec.push_str(&rest[..open]);
                            let Some(close) = rest[open..].find('}') else {
                                return err("unmatched '{' in format spec");
                            };
                            let name = &rest[open + 1..open + close];
                            let v = if let Ok(k) = name.parse::<usize>() {
                                args.get(k)
                            } else if name.is_empty() {
                                return Ok(self.unknown("automatic numbering in nested format specs is outside the simulation subset"));
                            } else {
                                kwargs.iter().find(|(n, _)| n == name).map(|(_, v)| v)
                            };
                            let Some(v) = v.cloned() else {
                                return Ok(self.unknown("a missing nested format field"));
                            };
                            match self.str_of(&v, false)? {
                                Some(t) => new_spec.push_str(&t),
                                None => return Ok(None),
                            }
                            rest = &rest[open + close + 1..];
                        }
                        new_spec.push_str(rest);
                        field = format!("{head}:{new_spec}");
                    }
                    let (head, spec) = match field.split_once(':') {
                        Some((h, s)) => (h, s),
                        None => (field.as_str(), ""),
                    };
                    let (name, conv) = match head.split_once('!') {
                        Some((n, c)) => (n, Some(c)),
                        None => (head, None),
                    };
                    // `{0[key]}`, `{0.attr}`: accessors after the field name.
                    let (name, accessors) = match name.find(['.', '[']) {
                        Some(at) => (&name[..at], &name[at..]),
                        None => (name, ""),
                    };
                    let v = if name.is_empty() {
                        if manual {
                            return err(
                                "cannot switch from manual field specification to automatic field numbering",
                            );
                        }
                        auto += 1;
                        args.get(auto - 1)
                    } else if let Ok(k) = name.parse::<usize>() {
                        if auto > 0 {
                            return err(
                                "cannot switch from automatic field numbering to manual field specification",
                            );
                        }
                        manual = true;
                        args.get(k)
                    } else {
                        match kwargs.iter().find(|(k, _)| k == name) {
                            Some((_, v)) => Some(v),
                            None => {
                                return Err(Abort::Raise {
                                    exc: "KeyError".into(),
                                    msg: format!("'{name}'"),
                                });
                            }
                        }
                    };
                    let Some(mut v) = v.cloned() else {
                        return Err(Abort::Raise {
                            exc: "IndexError".into(),
                            msg: "Replacement index out of range for positional args tuple".into(),
                        });
                    };
                    let mut rest = accessors;
                    while !rest.is_empty() {
                        if let Some(r) = rest.strip_prefix('[') {
                            let Some(end) = r.find(']') else {
                                return err("Missing ']' in format string");
                            };
                            let key = &r[..end];
                            let key = match key.parse::<i64>() {
                                Ok(i) if key.bytes().all(|b| b.is_ascii_digit()) => Value::Int(i),
                                _ => Value::str(key),
                            };
                            if matches!(v, Value::Object(_)) {
                                return Ok(self.unknown("item access on an object in a format field is outside the simulation subset"));
                            }
                            v = match self.flow(value::index(&v, &key))? {
                                Some(x) => x,
                                None => return Ok(None),
                            };
                            rest = &r[end + 1..];
                        } else if let Some(r) = rest.strip_prefix('.') {
                            let end = r.find(['.', '[']).unwrap_or(r.len());
                            let attr = &r[..end];
                            v = match &v {
                                Value::Object(o) if !value::is_synthesized(&o.class) && o.get(attr).is_some() => {
                                    o.get(attr).unwrap_or(Value::None)
                                }
                                _ => return Ok(self.unknown("attribute access in a format field is outside the simulation subset")),
                            };
                            rest = &r[end..];
                        } else {
                            return err("Only '.' or '[' may follow ']' in format field specifier");
                        }
                    }
                    let v = match conv {
                        None => v,
                        Some("r") => match self.str_of(&v, true)? {
                            Some(s) => Value::str(&s),
                            None => return Ok(None),
                        },
                        Some("s") => match self.str_of(&v, false)? {
                            Some(s) => Value::str(&s),
                            None => return Ok(None),
                        },
                        Some(_) => {
                            return Ok(
                                self.unknown("format conversion is outside the simulation subset")
                            );
                        }
                    };
                    let text = if spec.is_empty() {
                        self.str_of(&v, false)?
                    } else if matches!(v, Value::Object(_)) {
                        return Ok(self.unknown(
                            "format specs for objects are outside the simulation subset",
                        ));
                    } else {
                        match self.flow(value::format_value(&v, spec))? {
                            Some(Value::Str(s)) => Some(s.to_string()),
                            _ => None,
                        }
                    };
                    let Some(text) = text else { return Ok(None) };
                    out.push_str(&text);
                }
                c => {
                    out.push(c);
                    i += 1;
                }
            }
        }
        Ok(Some(Value::str(&out)))
    }

    /// An instance of an exception class of the analyzed code without its
    /// own `__str__`/`__repr__` formats like the builtin: from `args`.
    fn exception_view(&self, v: &Value) -> Option<Value> {
        let Value::Object(o) = v else { return None };
        let record = self.snap.enums().record_def(&o.class)?;
        record.exception_base.as_ref()?;
        let short = o.class.rsplit('.').next().unwrap_or(&o.class);
        Some(value::exception_with_args(
            short,
            match o.get("args")? {
                Value::Tuple(args) => args.to_vec(),
                _ => return None,
            },
        ))
    }

    /// The exception object a handler binds for a raised (type, message),
    /// when it is known (see `user_raise` and `trusted_message`).
    fn exception_value(&self, exc: &str, msg: &str) -> Option<Value> {
        let short = exc.rsplit('.').next().unwrap_or(exc);
        match &self.user_raise {
            Some((e, m, obj)) if e == exc && m == msg => obj.clone().or_else(|| {
                (is_known_exception(short) && short != "KeyError")
                    .then(|| value::exception_object(short, msg))
            }),
            // KeyError's message is the key's repr.
            _ if short == "KeyError" => super::nesting::parse_expression(msg)
                .and_then(|e| literal_default(e.expr()))
                .map(|key| value::exception_with_args(short, vec![key])),
            _ if matches!(short, "UnicodeEncodeError" | "UnicodeDecodeError") => {
                super::bytes::take_error(short, msg)
            }
            _ if trusted_message(short, msg) => Some(value::exception_object(short, msg)),
            // The type is known; the message (its `args`) is not verified.
            _ if is_known_exception(short) => {
                let v = value::exception_with_args(short, Vec::new());
                if let Value::Object(o) = &v {
                    o.set_unknown(
                        "args",
                        format!(
                            "the arguments of this {short} raised by the evaluator are not verified"
                        ),
                    );
                }
                Some(v)
            }
            _ => None,
        }
    }

    /// The text of an exception message whose value is not known: an
    /// f-string with values from outside the analyzed code keeps its text,
    /// with the plain local names it holds filled in and every other field
    /// written as in the source (`bad id -1 from {resp.url}`); any other
    /// expression is written as in the source, in braces.
    fn message_shown(&self, f: &Frame<'s>, e: &Expr) -> String {
        let Expr::FString(fs) = e else {
            return format!("{{{}}}", &f.module.text[e.range()]);
        };
        let mut out = String::new();
        for part in fs.value.iter() {
            let elements = match part {
                ast::FStringPartRef::Literal(l) => {
                    out.push_str(l.value.as_ref());
                    continue;
                }
                ast::FStringPartRef::FString(x) => &x.elements,
            };
            for el in elements {
                match el {
                    ast::InterpolatedStringElement::Literal(l) => out.push_str(&l.value),
                    ast::InterpolatedStringElement::Interpolation(i) => {
                        let plain = match i.expression.as_ref() {
                            Expr::Name(n)
                                if i.conversion == ast::ConversionFlag::None
                                    && i.format_spec.is_none()
                                    && i.debug_text.is_none() =>
                            {
                                match f.env.get(n.id.as_str()) {
                                    Some(Some(
                                        v @ (Value::Str(_)
                                        | Value::Int(_)
                                        | Value::BigInt(_)
                                        | Value::Float(_)
                                        | Value::Bool(_)
                                        | Value::None),
                                    )) => value::to_str(v),
                                    _ => None,
                                }
                            }
                            _ => None,
                        };
                        match plain {
                            Some(t) => out.push_str(&t),
                            None => out.push_str(&f.module.text[i.range()]),
                        }
                    }
                }
            }
        }
        out
    }

    /// The message of `HTTPException(status_code, detail)` as its str()
    /// gives it (`404: Not Found`): the status code (also read from a
    /// `status.HTTP_404_NOT_FOUND` name) and the detail, or the code's
    /// standard phrase without one. Each argument is evaluated once, as
    /// the call would.
    fn http_exception_text(
        &mut self,
        f: &mut Frame<'s>,
        c: &ast::ExprCall,
        depth: usize,
    ) -> R<String> {
        let arg = |i: usize, kw: &str| -> Option<&Expr> {
            c.arguments.args.get(i).or_else(|| {
                c.arguments
                    .keywords
                    .iter()
                    .find(|k| k.arg.as_ref().is_some_and(|a| a.as_str() == kw))
                    .map(|k| &k.value)
            })
        };
        let Some(code) = arg(0, "status_code") else {
            return Ok(String::new());
        };
        let named = match code {
            Expr::Attribute(a) => Some(a.attr.id.as_str()),
            Expr::Name(n) => Some(n.id.as_str()),
            _ => None,
        }
        .and_then(|n| n.strip_prefix("HTTP_"))
        .and_then(|rest| rest.get(..3))
        .and_then(|digits| digits.parse::<u16>().ok());
        let status = match named {
            Some(n) => n.to_string(),
            None => match self.eval(f, code, depth)? {
                Some(v @ (Value::Int(_) | Value::Str(_))) => value::to_str(&v).unwrap_or_default(),
                _ => self.message_shown(f, code),
            },
        };
        let detail = match arg(1, "detail") {
            Some(e) => match self.eval(f, e, depth)? {
                Some(Value::Str(s)) => s.to_string(),
                Some(v) if !is_placeholder_value(&v) => {
                    value::to_str(&v).unwrap_or_else(|| self.message_shown(f, e))
                }
                _ => self.message_shown(f, e),
            },
            None => status
                .parse::<u16>()
                .ok()
                .and_then(http_phrase)
                .unwrap_or_default()
                .to_owned(),
        };
        Ok(format!("{status}: {detail}"))
    }

    /// `raise C(...)` where `C` is an exception class of the analyzed code or
    /// a builtin exception with known arguments: the raised object.
    /// `raise helper(...)` where `helper` is a function of the analyzed code
    /// (not a class): the call runs and the exception object it returns is
    /// raised. `None` when the callee is not such a function; `Err` with a
    /// reason when what it returns is not a known exception.
    fn raised_by_function(
        &mut self,
        f: &mut Frame<'s>,
        c: &ast::ExprCall,
        depth: usize,
    ) -> R<Option<Result<(String, Value), String>>> {
        if !matches!(c.func.as_ref(), Expr::Name(_) | Expr::Attribute(_)) {
            return Ok(None);
        }
        let saved = self.reason.clone();
        if !matches!(self.eval(f, &c.func, depth)?, Some(Value::Func(_))) {
            self.reason = saved;
            return Ok(None);
        }
        let text = &f.module.text[c.func.range()];
        let unknown = || format!("the exception that {text}() returns is not known");
        let Some(v) = self.eval(f, &Expr::Call(c.clone()), depth)? else {
            return Ok(Some(Err(unknown())));
        };
        let Value::Object(o) = &v else {
            return Ok(Some(Err(unknown())));
        };
        if let Some(name) = o.class.strip_prefix(value::EXCEPTION_PREFIX) {
            return Ok(Some(Ok((name.to_owned(), v.clone()))));
        }
        if self
            .snap
            .enums()
            .record_def(&o.class)
            .is_some_and(|r| r.exception_base.is_some())
        {
            return Ok(Some(Ok((o.class.clone(), v.clone()))));
        }
        Ok(Some(Err(unknown())))
    }

    fn raised_object(
        &mut self,
        f: &mut Frame<'s>,
        c: &ast::ExprCall,
        depth: usize,
    ) -> R<Option<(String, Value)>> {
        let Some(path) = dotted(&c.func).filter(|p| !shadowed(f, p[0])) else {
            return Ok(None);
        };
        if let Some(full) = self.resolve_in(f, &path).filter(|full| {
            self.snap
                .enums()
                .record_def(full)
                .is_some_and(|r| r.exception_base.is_some())
        }) {
            let saved = self.reason.clone();
            return match self.eval(f, &Expr::Call(c.clone()), depth)? {
                Some(o @ Value::Object(_)) => Ok(Some((full, o))),
                _ => {
                    self.reason = saved;
                    Ok(None)
                }
            };
        }
        let [name] = path.as_slice() else {
            return Ok(None);
        };
        if !is_known_exception(name) || !c.arguments.keywords.is_empty() {
            return Ok(None);
        }
        // One argument is handled by the message path, except KeyError,
        // whose str() is the repr of its key.
        if c.arguments.args.len() < 2 && (*name != "KeyError" || c.arguments.args.is_empty()) {
            return Ok(None);
        }
        let mut args = Vec::new();
        for a in c.arguments.args.iter() {
            if matches!(a, Expr::Starred(_)) {
                return Ok(None);
            }
            match self.eval(f, a, depth)? {
                Some(v) => args.push(v),
                None => return Ok(None),
            }
        }
        Ok(Some((
            name.to_string(),
            value::exception_with_args(name, args),
        )))
    }

    /// The value holds an object whose repr only the evaluator knows.
    fn needs_deep_repr(&self, v: &Value, depth: usize) -> bool {
        self.needs_deep_repr_at(v, depth, &mut Vec::new())
    }

    /// `path`: the containers around `v`. One that holds itself is not
    /// searched again (it would be, once per level, down to the depth
    /// limit).
    fn needs_deep_repr_at(&self, v: &Value, depth: usize, path: &mut Vec<usize>) -> bool {
        if depth > 32 || !value::visit(1) {
            return false;
        }
        let key = match v {
            Value::Object(o) => value::address(o),
            Value::List(l) => value::address(l),
            Value::Dict(d) => value::address(d),
            Value::Tuple(items) => value::address(items),
            Value::Class(_) => return self.enum_class(v),
            _ => return false,
        };
        if path.contains(&key) {
            return false;
        }
        path.push(key);
        let found = match v {
            Value::Object(o) if o.class.starts_with(value::EXCEPTION_PREFIX) => false,
            Value::Object(o) => {
                has_method(self.snap, v, "__repr__")
                    || self.exception_view(v).is_some()
                    || o.attrs.borrow().iter().any(|(_, x)| {
                        !o.fields.is_empty() && self.needs_deep_repr_at(x, depth + 1, path)
                    })
            }
            Value::List(l) => l
                .borrow()
                .iter()
                .any(|x| self.needs_deep_repr_at(x, depth + 1, path)),
            Value::Tuple(items) => items
                .iter()
                .any(|x| self.needs_deep_repr_at(x, depth + 1, path)),
            Value::Dict(d) => d.borrow().iter().any(|(k, x)| {
                self.needs_deep_repr_at(k, depth + 1, path)
                    || self.needs_deep_repr_at(x, depth + 1, path)
            }),
            _ => false,
        };
        path.pop();
        found
    }

    /// `repr()` of a container whose items need the evaluator.
    fn deep_repr(&mut self, v: &Value, depth: usize) -> R<Option<String>> {
        let items = |this: &mut Self, xs: &[Value]| -> R<Option<Vec<String>>> {
            let mut out = Vec::new();
            for x in xs {
                match this.deep_repr(x, depth + 1)? {
                    Some(s) => out.push(s),
                    None => return Ok(None),
                }
            }
            Ok(Some(out))
        };
        if depth > 32 || !self.needs_deep_repr(v, depth) {
            return Ok(Some(v.to_string()));
        }
        match v {
            Value::List(l) => {
                let xs = l.borrow().clone();
                Ok(items(self, &xs)?.map(|xs| format!("[{}]", xs.join(", "))))
            }
            Value::Tuple(t) if t.len() == 1 => {
                Ok(items(self, &t[..])?.map(|xs| format!("({},)", xs[0])))
            }
            Value::Tuple(t) => Ok(items(self, &t[..])?.map(|xs| format!("({})", xs.join(", ")))),
            Value::Dict(d) => {
                let pairs = d.borrow().clone();
                let mut out = Vec::new();
                for (k, x) in pairs.iter() {
                    let (Some(k), Some(x)) =
                        (self.deep_repr(k, depth + 1)?, self.deep_repr(x, depth + 1)?)
                    else {
                        return Ok(None);
                    };
                    out.push(format!("{k}: {x}"));
                }
                Ok(Some(format!("{{{}}}", out.join(", "))))
            }
            Value::Object(o)
                if !has_method(self.snap, v, "__repr__") && self.exception_view(v).is_none() =>
            {
                // Generated repr of a dataclass/NamedTuple with such fields.
                let attrs = o.attrs.borrow().clone();
                let mut out = Vec::new();
                for name in &o.fields {
                    let Some((_, x)) = attrs.iter().find(|(k, _)| k == name) else {
                        return Ok(Some(v.to_string()));
                    };
                    let Some(x) = self.deep_repr(x, depth + 1)? else {
                        return Ok(None);
                    };
                    out.push(format!("{name}={x}"));
                }
                Ok(Some(format!("{}({})", o.class_name(), out.join(", "))))
            }
            _ => self.str_of(v, true),
        }
    }

    fn str_of(&mut self, v: &Value, repr: bool) -> R<Option<String>> {
        // The text of an exception without its own `__str__`/`__repr__`
        // comes from its args alone.
        let from_args = !has_method(self.snap, v, "__repr__")
            && (repr || !has_method(self.snap, v, "__str__"))
            && self.exception_view(v).is_some();
        if !from_args && value::holds_unknown_attr(v) {
            self.unknown("the text of an object with an unknown attribute is not known");
            return Ok(None);
        }
        if let Some(info) = self.path_info(v)
            && let Some(text) = &info.text
        {
            return Ok(Some(if repr {
                format!("{}({})", info.class_name(), Value::str(text))
            } else {
                text.clone()
            }));
        }
        // CPython shows functions, generators and coroutines with their
        // address, which is not reproducible.
        if value::text_from_external(v) {
            self.unknown("the text of a value from outside the analyzed code is not known here");
            return Ok(None);
        }
        if value::shows_address(v, 0) {
            self.unknown(
                "the repr of a function or generator shows its address, which is not reproducible",
            );
            return Ok(None);
        }
        if let Value::Class(c) = v
            && self.enum_class(v)
        {
            return Ok(Some(format!(
                "<enum '{}'>",
                c.rsplit('.').next().unwrap_or(c)
            )));
        }
        if repr
            && !has_method(self.snap, v, "__repr__")
            && self.exception_view(v).is_none()
            && self.needs_deep_repr(v, 0)
        {
            return self.deep_repr(v, 0);
        }
        let method = if !repr && has_method(self.snap, v, "__str__") {
            Some("__str__")
        } else if has_method(self.snap, v, "__repr__") {
            Some("__repr__")
        } else {
            None
        };
        match method {
            Some(m) => match self.call_dunder(v, m, Vec::new())? {
                Some(Value::Str(s)) => Ok(Some(s.to_string())),
                Some(other) => Err(Abort::Raise {
                    exc: "TypeError".into(),
                    msg: format!("{m} returned non-string (type {})", other.type_name()),
                }),
                None => Ok(None),
            },
            None if self.exception_view(v).is_some() => {
                let view = self.exception_view(v).unwrap_or(Value::None);
                Ok(if repr {
                    Some(view.to_string())
                } else {
                    value::to_str(&view)
                })
            }
            None if repr => Ok(Some(v.to_string())),
            None => match value::to_str(v) {
                Some(s) => Ok(Some(s)),
                None => {
                    self.set_reason(format!("str() of {v} is outside the simulation subset"));
                    Ok(None)
                }
            },
        }
    }

    /// Rich comparison with objects that define comparison methods,
    /// including reflected methods, `NotImplemented`, the default `__ne__`
    /// and `functools.total_ordering`.
    fn object_compare(&mut self, op: &ast::CmpOp, l: &Value, r: &Value) -> R<Val> {
        let (name, reflected) = match op {
            ast::CmpOp::Lt => ("__lt__", "__gt__"),
            ast::CmpOp::LtE => ("__le__", "__ge__"),
            ast::CmpOp::Gt => ("__gt__", "__lt__"),
            ast::CmpOp::GtE => ("__ge__", "__le__"),
            ast::CmpOp::Eq => ("__eq__", "__eq__"),
            ast::CmpOp::NotEq => ("__ne__", "__ne__"),
            _ => return Ok(None),
        };
        let not_implemented = |v: &Value| matches!(v, Value::Class(c) if &**c == "NotImplemented");
        let first = self.rich_call(l, name, r)?;
        match first {
            Some(None) => return Ok(None),
            Some(Some(v)) if !not_implemented(&v) => return Ok(Some(v)),
            _ => {}
        }
        let second = self.rich_call(r, reflected, l)?;
        match second {
            Some(None) => return Ok(None),
            Some(Some(v)) if !not_implemented(&v) => return Ok(Some(v)),
            _ => {}
        }
        let same = matches!(value::identical(l, r), Flow::Value(Value::Bool(true)));
        match op {
            ast::CmpOp::Eq => Ok(Some(Value::Bool(same))),
            ast::CmpOp::NotEq => Ok(Some(Value::Bool(!same))),
            _ => Err(Abort::Raise {
                exc: "TypeError".into(),
                msg: format!(
                    "'{}' not supported between instances of '{}' and '{}'",
                    match op {
                        ast::CmpOp::Lt => "<",
                        ast::CmpOp::LtE => "<=",
                        ast::CmpOp::Gt => ">",
                        _ => ">=",
                    },
                    l.type_name(),
                    r.type_name()
                ),
            }),
        }
    }

    /// One rich comparison method of `a` (derived where Python derives it):
    /// `None` when `a` has no such method.
    fn rich_call(&mut self, a: &Value, name: &str, b: &Value) -> R<Option<Val>> {
        if has_method(self.snap, a, name) {
            return Ok(Some(self.call_dunder(a, name, vec![Some(b.clone())])?));
        }
        // object.__ne__ inverts __eq__.
        if name == "__ne__" && has_method(self.snap, a, "__eq__") {
            let eq = self.call_dunder(a, "__eq__", vec![Some(b.clone())])?;
            return Ok(Some(eq.map(|v| match v {
                Value::Class(c) if &*c == "NotImplemented" => Value::Class(c),
                other => Value::Bool(!other.truthy()),
            })));
        }
        let Value::Object(o) = a else { return Ok(None) };
        let total = self
            .snap
            .enums()
            .record_def(&o.class)
            .is_some_and(|r| r.total_ordering);
        if !total
            || !has_method(self.snap, a, "__lt__")
            || !matches!(name, "__gt__" | "__le__" | "__ge__")
        {
            return Ok(None);
        }
        let Some(lt) = self.call_dunder(a, "__lt__", vec![Some(b.clone())])? else {
            return Ok(Some(None));
        };
        if matches!(&lt, Value::Class(c) if &**c == "NotImplemented") {
            return Ok(Some(Some(lt)));
        }
        let eq = match self.object_compare(&ast::CmpOp::Eq, a, b)? {
            Some(v) => v.truthy(),
            None => return Ok(Some(None)),
        };
        Ok(Some(Some(Value::Bool(match name {
            "__gt__" => !lt.truthy() && !eq,
            "__le__" => lt.truthy() || eq,
            _ => !lt.truthy(),
        }))))
    }

    /// Arithmetic with objects that define `__add__`, `__radd__`, ...
    fn object_binop(&mut self, op: BinOp, l: &Value, r: &Value) -> R<Option<Val>> {
        if !matches!(l, Value::Object(_)) && !matches!(r, Value::Object(_)) {
            return Ok(None);
        }
        let (name, rname) = match op {
            BinOp::Add => ("__add__", "__radd__"),
            BinOp::Sub => ("__sub__", "__rsub__"),
            BinOp::Mul => ("__mul__", "__rmul__"),
            BinOp::Div => ("__truediv__", "__rtruediv__"),
            BinOp::FloorDiv => ("__floordiv__", "__rfloordiv__"),
            BinOp::Mod => ("__mod__", "__rmod__"),
            BinOp::Pow => ("__pow__", "__rpow__"),
        };
        let not_implemented = |v: &Value| matches!(v, Value::Class(c) if &**c == "NotImplemented");
        let class = |v: &Value| match v {
            Value::Object(o) => Some(o.class.clone()),
            _ => None,
        };
        let (lc, rc) = (class(l), class(r));
        // Python skips the reflected method for operands of the same class,
        // and tries it first when the right operand's class derives from the
        // left one's.
        let same = lc.is_some() && lc == rc;
        let right_first = matches!((&lc, &rc), (Some(a), Some(b)) if a != b
            && self.snap.enums().record_def(b).is_some_and(|d| d.bases.iter().any(|x| x == a)));
        let mut order: Vec<(&Value, &str, &Value)> = vec![(l, name, r)];
        if !same {
            if right_first {
                order.insert(0, (r, rname, l));
            } else {
                order.push((r, rname, l));
            }
        }
        for (obj, method, other) in order {
            if has_method(self.snap, obj, method) {
                match self.call_dunder(obj, method, vec![Some(other.clone())])? {
                    Some(v) if not_implemented(&v) => {}
                    other => return Ok(Some(other)),
                }
            }
        }
        Ok(None)
    }

    /// A module-level name as a value: a function, a class, or a builtin type.
    /// A name read in a module-level function or method that neither the
    /// module nor the builtins define, in a module that binds no names
    /// dynamically: Python raises `NameError`.
    /// A module name of `f`'s module bound by code the run does not cover,
    /// with the digest of that code (see `EnumIndex::module_bound`).
    fn bound_elsewhere(&self, f: &Frame<'s>, name: &str) -> Option<(String, String)> {
        if f.module_name.is_empty() {
            return None;
        }
        let full = format!("{}.{name}", f.module_name);
        let digest = self.snap.enums().module_bound.get(&full)?;
        Some((full, digest.clone()))
    }

    /// `name` from the one module outside the analyzed code that `f`'s
    /// module imports with `*`, when the module binds it nowhere else.
    fn star_name(&self, f: &Frame<'s>, name: &str) -> Option<String> {
        if PY_BUILTIN_NAMES.contains(&name) || f.locals.contains(name) {
            return None;
        }
        let [base] = self
            .snap
            .enums()
            .star_outside
            .get(&f.module_name)?
            .as_slice()
        else {
            return None;
        };
        let module = self.snap.parsed_module(&f.module_name)?;
        if module_binds(module, name) {
            return None;
        }
        Some(format!("{base}.{name}"))
    }

    fn undefined_global(&mut self, f: &Frame<'s>, name: &str) -> bool {
        // A name the function binds itself (an import inside the body,
        // `global`) is not an undefined module name.
        if PY_BUILTIN_NAMES.contains(&name)
            || name == "_"
            || (name.starts_with("__") && name.ends_with("__"))
            || f.locals.contains(name)
            || f.imports.contains_key(name)
        {
            return false;
        }
        // Only frames whose enclosing scope is the module: nested functions
        // also read their enclosing function's names.
        let Some(rest) = f
            .symbol
            .strip_prefix(f.module_name.as_str())
            .and_then(|r| r.strip_prefix('.'))
        else {
            return false;
        };
        let top_level = match rest.matches('.').count() {
            0 => true,
            1 => self.snap.is_method(&f.symbol),
            _ => false,
        };
        if !top_level || self.snap.function(&f.symbol).is_none() {
            return false;
        }
        self.bindings_of(f.module)
            .is_some_and(|n| !n.contains(name))
    }

    /// The names `module` binds (see `module_bindings`), found once for
    /// the runs on the snapshot.
    fn bindings_of(
        &mut self,
        module: &ParsedModule,
    ) -> Option<std::sync::Arc<std::collections::HashSet<String>>> {
        if let Some(n) = self.module_names.get(&module.path) {
            return n.clone();
        }
        let shared = self.snap.module_bindings();
        let found = shared.and_then(|s| {
            s.lock()
                .unwrap_or_else(|p| p.into_inner())
                .get(&module.path)
                .cloned()
        });
        let names = found.unwrap_or_else(|| {
            let n = module_bindings(module).map(std::sync::Arc::new);
            if let Some(s) = shared {
                s.lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .insert(module.path.clone(), n.clone());
            }
            n
        });
        self.module_names.insert(module.path.clone(), names.clone());
        names
    }

    fn name_value(&self, f: &Frame<'s>, name: &str) -> Val {
        if let Some(full) = self.resolve_in(f, &[name]) {
            if self.snap.function(&full).is_some() && !self.snap.is_method(&full) {
                return Some(Value::Func(std::rc::Rc::new(value::FuncVal {
                    symbol: full,
                    captured: Vec::new(),
                    bound: None,
                    raw: false,
                    lambda: None,
                    partial: Vec::new(),
                    partial_kwargs: Vec::new(),
                    attrs: Default::default(),
                })));
            }
            if self.snap.enums().records.contains_key(&full)
                || self.snap.enums().classes.contains_key(&full)
            {
                return Some(Value::Class(full.as_str().into()));
            }
            // `text_type = str`: a module-level alias of a builtin type.
            if let Some(text) = self.snap.enums().type_aliases.get(&full)
                && matches!(
                    text.as_str(),
                    "int"
                        | "float"
                        | "str"
                        | "bool"
                        | "list"
                        | "tuple"
                        | "dict"
                        | "bytes"
                        | "bytearray"
                        | "set"
                        | "frozenset"
                        | "type"
                        | "object"
                )
            {
                return Some(Value::Class(text.as_str().into()));
            }
            if abc_name(&full).is_some() {
                return Some(Value::Class(full.as_str().into()));
            }
            // `from collections import Counter`, `from json import dumps`.
            if COLLECTION_CALLS.contains(&full.as_str()) {
                return Some(Value::Class(full.as_str().into()));
            }
            if OPERATOR_CALLS.contains(&full.as_str()) || PURE_STDLIB_CALLS.contains(&full.as_str())
            {
                return Some(builtin_func(&full));
            }
            return None;
        }
        matches!(
            name,
            "int"
                | "float"
                | "str"
                | "bool"
                | "list"
                | "tuple"
                | "dict"
                | "bytes"
                | "slice"
                | "frozenset"
                | "type"
                | "object"
                | "set"
                | "NotImplemented"
                | "bytearray"
                | "complex"
                | "range"
                | "memoryview"
        )
        .then(|| Value::Class(name.into()))
        .or_else(|| is_known_exception(name).then(|| Value::Class(name.into())))
        .or_else(|| {
            BUILTIN_FUNCTION_VALUES
                .contains(&name)
                .then(|| builtin_func(name))
        })
        .or_else(|| {
            // `from operator import itemgetter`
            let full = self.snap.enums().resolve(&f.module_name, &[name])?;
            (OPERATOR_CALLS.contains(&full.as_str()) || PURE_STDLIB_CALLS.contains(&full.as_str()))
                .then(|| builtin_func(&full))
        })
    }

    /// Items of a list or tuple display; `*xs` spreads an iterable.
    fn display_items(
        &mut self,
        f: &mut Frame<'s>,
        elts: &[Expr],
        depth: usize,
    ) -> R<Option<Vec<Value>>> {
        // Only the display a `for` iterates, not the ones computed for
        // its items.
        let spread = std::mem::take(&mut self.loop_spread);
        let mut items = Vec::new();
        for e in elts {
            if let Expr::Starred(st) = e {
                let Some(it) = self.eval(f, &st.value, depth)? else {
                    return Ok(None);
                };
                // `[*rows]` of a value from outside: how many items is not
                // known (iteration follows it with at most one, and so
                // does a `for` over the display).
                if let Value::Object(o) = &it
                    && value::is_external(&o.class)
                    && !spread
                {
                    let label = value::placeholder_label(&o.class).to_owned();
                    self.unknown(format!(
                        "the number of items unpacked from a value from outside the analyzed code ({label}) is not known"
                    ));
                    return Ok(None);
                }
                match self.iterate(&it) {
                    Ok(more) => items.extend(more),
                    Err(e) => {
                        self.flow(e)?;
                        return Ok(None);
                    }
                }
                continue;
            }
            let Some(v) = self.eval(f, e, depth)? else {
                return Ok(None);
            };
            items.push(v);
        }
        if items.len() > value::MAX_ITEMS {
            return Ok(self
                .unknown("list grew beyond the item limit")
                .map(|_| Vec::new()));
        }
        Ok(Some(items))
    }

    /// `super().method(*args)` inside a method of a class of the analyzed
    /// code: the method of the nearest base class that defines it.
    fn call_super(
        &mut self,
        f: &Frame<'s>,
        method: &str,
        args: Vec<Val>,
        kwargs: Vec<(String, Val)>,
        depth: usize,
    ) -> R<Val> {
        let Some((owner, _)) = f.symbol.rsplit_once('.') else {
            return Ok(self.unknown("super() outside a method"));
        };
        let Some(record) = self.snap.enums().record_def(owner).cloned() else {
            return Ok(self.unknown(format!(
                "super() in {owner}, a class outside the simulation subset"
            )));
        };
        // `self` (or `cls`) is the method's first parameter.
        let Some((def, _, _)) = self.snap.function(&f.symbol) else {
            return Ok(self.unknown("super() outside a method"));
        };
        let p = &def.parameters;
        let Some(first) = p.posonlyargs.iter().chain(p.args.iter()).next() else {
            return Ok(self.unknown("super() in a method without parameters"));
        };
        let me = f
            .env
            .get(first.parameter.name.id.as_str())
            .cloned()
            .flatten();
        let single = !record.multiple_bases
            && record.bases.iter().all(|b| {
                self.snap
                    .enums()
                    .record_def(b)
                    .is_none_or(|r| !r.multiple_bases)
            });
        // The classes after `owner` in the method resolution order of the
        // receiver's class (with multiple inheritance, a base of `owner`
        // may come after a sibling class: `class C(Mixin, Base)`).
        let receiver_class = match &me {
            Some(Value::Object(o)) => Some(o.class.to_string()),
            Some(Value::Class(c)) => Some(c.to_string()),
            _ => None,
        };
        let from_receiver = receiver_class.and_then(|c| {
            let r = self.snap.enums().record_def(&c)?;
            if !r.mro {
                return None;
            }
            let mro: Vec<String> = std::iter::once(c.clone())
                .chain(r.bases.iter().cloned())
                .collect();
            let at = mro.iter().position(|x| x == owner)?;
            Some(mro[at + 1..].to_vec())
        });
        let after = match from_receiver {
            Some(after) => after,
            None if single => record.bases.clone(),
            None => {
                return Ok(self.unknown(format!(
                    "super().{method} in {owner}: the method resolution order of the object's class is not known"
                )));
            }
        };
        for (i, base) in after.iter().enumerate() {
            let Some(base_def) = self.snap.enums().record_def(base) else {
                // Where a class outside the analyzed code comes in the order
                // relative to the analyzed classes after it depends on its
                // own bases, which are not known.
                if after[i + 1..]
                    .iter()
                    .any(|b| self.snap.enums().record_def(b).is_some())
                {
                    return Ok(self.unknown(format!(
                        "super().{method} in {owner} reaches {base}, a base class outside the analyzed code, before other base classes"
                    )));
                }
                // A base class outside the analyzed code: its constructor
                // leaves the object as the analyzed code made it, another
                // method gives a value from outside.
                let Some(Value::Object(o)) = &me else {
                    return Ok(self.unknown(format!(
                        "super().{method} reaches {base}, a base class outside the analyzed code"
                    )));
                };
                if method == "__init__" {
                    return Ok(match self.outside_init(o, base, args, kwargs) {
                        Some(v) => Some(v),
                        None => self.unknown(format!(
                            "super().__init__ reaches {base}, a base class outside the analyzed code, with an argument that is not known"
                        )),
                    });
                }
                return Ok(match self.inherited_outside(o, method) {
                    Some(Value::Object(m)) => self.external_on(&m, "", &args, &kwargs),
                    _ => None,
                });
            };
            if let Some(kind) = base_def.methods.get(method).cloned() {
                let symbol = format!("{base}.{method}");
                let mut all = Vec::new();
                if kind != "staticmethod" {
                    all.push(me.clone());
                }
                all.extend(args);
                return self.invoke(&symbol, Binding::Call { args: all, kwargs }, depth + 1);
            }
        }
        // No base defines it: BaseException or object.
        if record.exception_base.is_some() && method == "__init__" && kwargs.is_empty() {
            if let Some(Value::Object(o)) = &me {
                o.set(
                    "args",
                    Value::tuple(args.into_iter().map(|a| a.unwrap_or(Value::None)).collect()),
                );
            }
            return Ok(Some(Value::None));
        }
        match method {
            "__init__" if args.is_empty() && kwargs.is_empty() => Ok(Some(Value::None)),
            "__init__" => Err(Abort::Raise {
                exc: "TypeError".into(),
                msg: "object.__init__() takes exactly one argument (the instance to initialize)"
                    .into(),
            }),
            _ => Ok(self.unknown(format!(
                "super().{method} reaches object, which is outside the simulation subset"
            ))),
        }
    }

    /// Whether `except <handler>` (source text in `f`) catches `raised`
    /// (a builtin name, or the symbol of a class of the analyzed code).
    /// Whether an exception of class `raised` is an instance of the class
    /// `handler` (both resolved names), as `except handler:` decides.
    fn exception_class_matches(&self, raised: &str, handler: &str) -> Option<bool> {
        let enums = self.snap.enums();
        if enums.records.contains_key(handler) {
            return match enums.record_def(raised) {
                Some(r) => Some(raised == handler || r.bases.iter().any(|b| b == handler)),
                None if is_known_exception(raised) => Some(false),
                None => None,
            };
        }
        match enums.record_def(raised) {
            Some(r) => match &r.exception_base {
                Some(base) => exception_matches(base, handler),
                None => None,
            },
            None => exception_matches(raised, handler),
        }
    }

    fn handler_matches(&self, f: &Frame<'s>, raised: &str, handler: &str) -> Option<bool> {
        let handler_full = super::nesting::parse_expression(handler)
            .and_then(|e| {
                dotted(e.expr()).map(|p| p.iter().map(|s| s.to_string()).collect::<Vec<_>>())
            })
            .and_then(|p| {
                let parts: Vec<&str> = p.iter().map(String::as_str).collect();
                self.resolve_in(f, &parts)
            })
            .filter(|full| self.snap.enums().records.contains_key(full));
        if let Some(record) = self.snap.enums().record_def(raised) {
            // A project exception: its own class, its record bases, then
            // the builtin exception it derives from.
            if let Some(h) = &handler_full {
                return Some(h == raised || record.bases.iter().any(|b| b == h));
            }
            return match &record.exception_base {
                Some(base) => exception_matches(base, handler),
                None => None,
            };
        }
        if handler_full.is_some() {
            // A builtin exception is never caught by a class of the code.
            return if is_known_exception(raised.rsplit('.').next().unwrap_or(raised)) {
                Some(false)
            } else {
                None
            };
        }
        exception_matches(raised, handler)
    }

    /// Call a function or class held in a value.
    fn call_value(
        &mut self,
        fv: &Value,
        args: Vec<Val>,
        kwargs: Vec<(String, Val)>,
        depth: usize,
    ) -> R<Val> {
        match fv {
            Value::Func(func) if func.lambda.is_some() => {
                self.call_lambda(func, args, kwargs, depth)
            }
            // A builtin function held in a value (`key=len`, `map(str.strip, xs)`).
            Value::Func(func) if func.symbol.starts_with("<builtin>.logging.Logger.") => {
                Ok(Some(Value::None))
            }
            Value::Func(func) if func.symbol.starts_with("<builtin>.") => {
                if args.iter().any(Option::is_none) {
                    return Ok(None);
                }
                if !kwargs.is_empty() {
                    return Ok(self.unknown(format!(
                        "keyword arguments to {}() held in a value are outside the subset",
                        func.symbol.trim_start_matches("<builtin>.")
                    )));
                }
                // Bound arguments first (`itemgetter(1)` holds its key).
                let known: Vec<Value> = func
                    .partial
                    .iter()
                    .cloned()
                    .chain(args)
                    .collect::<Option<Vec<Value>>>()
                    .unwrap_or_default();
                let name = func.symbol.trim_start_matches("<builtin>.");
                if let Some(method) = name.strip_prefix("str.") {
                    return match known.split_first() {
                        Some((Value::Str(s), rest)) => {
                            self.flow(value::str_method(s, method, rest))
                        }
                        Some((other, _)) => Err(Abort::Raise {
                            exc: "TypeError".into(),
                            msg: format!(
                                "descriptor '{method}' for 'str' objects doesn't apply to a '{}' object",
                                other.type_name()
                            ),
                        }),
                        None => Err(Abort::Raise {
                            exc: "TypeError".into(),
                            msg: format!("unbound method str.{method}() needs an argument"),
                        }),
                    };
                }
                if matches!(name, "str" | "repr")
                    && let [v] = known.as_slice()
                    && value::text_from_external(v)
                {
                    return Ok(self.external_text(name, vec![v.clone()]));
                }
                if name == "repr" && known.len() == 1 {
                    return Ok(self.str_of(&known[0], true)?.map(|s| Value::str(&s)));
                }
                self.builtin_known(name, known, depth)
            }
            Value::Func(func) => {
                let mut all = Vec::new();
                if let Some(b) = &func.bound {
                    all.push(Some(b.clone()));
                }
                all.extend(func.partial.iter().cloned());
                all.extend(args);
                let mut kwargs = kwargs;
                for (k, v) in &func.partial_kwargs {
                    if !kwargs.iter().any(|(n, _)| n == k) {
                        kwargs.push((k.clone(), v.clone()));
                    }
                }
                self.raw_next = func.raw;
                self.pending_capture = Some(func.captured.clone());
                self.invoke(&func.symbol, Binding::Call { args: all, kwargs }, depth + 1)
            }
            Value::Class(c) if self.snap.enums().records.contains_key(&**c) => {
                self.construct(c, args, kwargs, depth)
            }
            Value::Class(c) if self.snap.enums().classes.contains_key(&**c) => {
                let [Some(v)] = args.as_slice() else {
                    return Ok(None);
                };
                match self.snap.enums().by_value(c, v) {
                    Ok(m) => Ok(Some(m)),
                    Err(Some(msg)) => Err(Abort::Raise {
                        exc: "ValueError".into(),
                        msg,
                    }),
                    Err(None) => Ok(None),
                }
            }
            // A lock class reached as a value (`__import__("threading").Lock()`),
            // built as `threading.Lock()` is.
            Value::Class(c)
                if args.is_empty()
                    && kwargs.is_empty()
                    && matches!(
                        &**c,
                        "threading.Lock" | "threading.RLock" | "threading.local"
                    ) =>
            {
                Ok(opaque_stdlib_class(c).map(value::plain_object))
            }
            Value::Class(c) if COLLECTION_CALLS.contains(&&**c) => {
                if args.iter().any(Option::is_none) || kwargs.iter().any(|(_, v)| v.is_none()) {
                    return Ok(None);
                }
                let known = args.into_iter().flatten().collect();
                let kwargs = kwargs
                    .into_iter()
                    .map(|(k, v)| (k, v.unwrap_or(Value::None)))
                    .collect();
                self.collection_construct(c, known, kwargs, depth)
            }
            Value::Class(c) => {
                if args.iter().any(Option::is_none) || !kwargs.is_empty() {
                    return Ok(None);
                }
                let known: Vec<Value> = args.into_iter().flatten().collect();
                if let ("str" | "repr", [v]) = (&**c, known.as_slice())
                    && value::text_from_external(v)
                {
                    return Ok(self.external_text(c, vec![v.clone()]));
                }
                if let ("int" | "float", [v @ Value::Object(o)]) = (&**c, known.as_slice())
                    && value::is_external(&o.class)
                {
                    return Ok(self.external_text(c, vec![v.clone()]));
                }
                let flow = match (&**c, known.as_slice()) {
                    ("int", [v]) => value::to_int(v),
                    ("float", [v]) => value::to_float(v),
                    ("str", [v]) => match value::to_str(v) {
                        Some(s) => Flow::Value(Value::str(&s)),
                        None => {
                            Flow::Unknown(format!("str() of {v} is outside the simulation subset"))
                        }
                    },
                    ("bool", [v]) => Flow::Value(Value::Bool(v.truthy())),
                    ("list", []) => Flow::Value(Value::list(Vec::new())),
                    ("dict", []) => Flow::Value(Value::dict(Vec::new())),
                    ("tuple", []) => Flow::Value(Value::tuple(Vec::new())),
                    ("list" | "tuple", [v]) => match self.iterate(v) {
                        Ok(items) => Flow::Value(if &**c == "list" {
                            Value::list(items)
                        } else {
                            Value::tuple(items)
                        }),
                        Err(e) => e,
                    },
                    _ => Flow::Unknown(format!(
                        "calling {c}() this way is outside the simulation subset"
                    )),
                };
                self.flow(flow)
            }
            // An object whose class defines __call__.
            Value::Object(o)
                if self
                    .snap
                    .enums()
                    .find_method(&o.class, "__call__")
                    .is_some() =>
            {
                let Some((symbol, _)) = self.snap.enums().find_method(&o.class, "__call__") else {
                    return Ok(None);
                };
                let mut all = vec![Some(fv.clone())];
                all.extend(args);
                self.invoke(&symbol, Binding::Call { args: all, kwargs }, depth + 1)
            }
            Value::Object(o) if value::is_placeholder(&o.class) => {
                Ok(self.external_on(o, "", &args, &kwargs))
            }
            Value::Object(o) if o.unresolved => {
                Ok(self.unknown("calling an object whose class is not known"))
            }
            other => Err(Abort::Raise {
                exc: "TypeError".into(),
                msg: format!("'{}' object is not callable", other.type_name()),
            }),
        }
    }

    /// Call a lambda: bind its parameters and evaluate its body in the
    /// function that contains it.
    fn call_lambda(
        &mut self,
        func: &value::FuncVal,
        args: Vec<Val>,
        kwargs: Vec<(String, Val)>,
        depth: usize,
    ) -> R<Val> {
        let Some((owner, start, end)) = func.lambda.clone() else {
            return Ok(None);
        };
        let snap = self.snap;
        let Some((_, root, module)) = snap.function(&owner) else {
            return Ok(self.unknown("lambda without its function"));
        };
        let range = TextRange::new(start.into(), end.into());
        let Some(lambda) = find_lambda(root, range) else {
            return Ok(self.unknown("lambda not found"));
        };
        if depth >= self.limits.max_depth {
            return Err(Abort::Raise {
                exc: "RecursionError".into(),
                msg: "maximum recursion depth exceeded".into(),
            });
        }
        // The body's cells and call sites belong to the enclosing function.
        let mut frame = Frame {
            symbol: owner.clone(),
            root,
            module,
            module_name: snap.module_of(&owner).unwrap_or_default().to_owned(),
            locals: std::collections::HashSet::new(),
            imports: HashMap::new(),
            handling: None,
            env: func.captured.iter().cloned().collect(),
            blocked: None,
            current_stmt: None,
            globals: Default::default(),
            cells: func
                .captured
                .iter()
                .filter_map(|(k, v)| match (k.strip_prefix(CELL_KEY), v) {
                    (Some(name), Some(Value::Int(id))) => Some((name.to_owned(), *id as usize)),
                    _ => None,
                })
                .collect(),
            yields: None,
            watch: None,
            cm: None,
        };
        let mut all = func.partial.clone();
        all.extend(args);
        let (positional, kwonly, vararg, kwarg): (Vec<&ast::ParameterWithDefault>, Vec<_>, _, _) =
            match &lambda.parameters {
                Some(p) => (
                    p.posonlyargs.iter().chain(p.args.iter()).collect(),
                    p.kwonlyargs.iter().collect(),
                    p.vararg.as_ref().map(|a| a.name.id.to_string()),
                    p.kwarg.as_ref().map(|a| a.name.id.to_string()),
                ),
                None => (Vec::new(), Vec::new(), None, None),
            };
        if all.len() > positional.len() && vararg.is_none() {
            return Err(Abort::Raise {
                exc: "TypeError".into(),
                msg: "<lambda>() takes fewer positional arguments".into(),
            });
        }
        let named: Vec<(String, Val)> = kwargs
            .iter()
            .chain(func.partial_kwargs.iter())
            .cloned()
            .collect();
        let mut names = Vec::new();
        for (i, pd) in positional.iter().chain(kwonly.iter()).enumerate() {
            let name = pd.parameter.name.id.to_string();
            names.push(name.clone());
            frame.locals.insert(name.clone());
            let by_position = if i < positional.len() {
                all.get(i)
            } else {
                None
            };
            let v = if let Some(v) = by_position {
                v.clone()
            } else if let Some((_, v)) = named.iter().find(|(k, _)| *k == name) {
                v.clone()
            } else if let Some(d) = pd.default.as_deref() {
                let key = format!("{DEFAULT_KEY}{name}");
                match func.captured.iter().find(|(k, _)| *k == key) {
                    Some((_, v)) => v.clone(),
                    None => literal(d),
                }
            } else {
                return Err(Abort::Raise {
                    exc: "TypeError".into(),
                    msg: format!("<lambda>() missing 1 required positional argument: '{name}'"),
                });
            };
            frame.env.insert(name, v);
        }
        // `*args`: the other positional arguments; `**kwargs`: the other
        // keywords.
        if let Some(name) = vararg {
            let rest: Option<Vec<Value>> = all
                .get(positional.len()..)
                .unwrap_or(&[])
                .iter()
                .cloned()
                .collect();
            frame.locals.insert(name.clone());
            frame.env.insert(name, rest.map(Value::tuple));
        }
        if let Some(name) = kwarg {
            let rest: Option<Vec<(Value, Value)>> = named
                .iter()
                .filter(|(k, _)| !names.contains(k))
                .map(|(k, v)| v.clone().map(|v| (Value::str(k), v)))
                .collect();
            frame.locals.insert(name.clone());
            frame.env.insert(name, rest.map(Value::dict));
        }
        self.eval(&mut frame, &lambda.body, depth + 1)
    }

    /// Apply a decorator written at module or class level.
    fn decorate_static(&mut self, module: &str, expr: &Expr, func: Value, depth: usize) -> R<Val> {
        let (head, call) = match expr {
            Expr::Call(c) => (c.func.as_ref(), Some(c)),
            other => (other, None),
        };
        let full = dotted(head).and_then(|p| self.snap.enums().resolve(module, &p));
        if full
            .as_deref()
            .is_some_and(|f| is_identity_decorator(f) || self.registers_and_returns(f))
        {
            return Ok(Some(func));
        }
        let Some(full) = full else {
            return Ok(None);
        };
        let factory = if self.snap.function(&full).is_some() {
            Value::Func(std::rc::Rc::new(value::FuncVal {
                symbol: full,
                captured: Vec::new(),
                bound: None,
                raw: false,
                lambda: None,
                partial: Vec::new(),
                partial_kwargs: Vec::new(),
                attrs: Default::default(),
            }))
        } else if self.snap.enums().record_def(&full).is_some() {
            // A class used as a decorator (`@cached`, `@dispatch(...)`).
            Value::Class(full.as_str().into())
        } else {
            // A module-level object with `__call__` (`deprecated = Handler()`).
            match self.module_value(&full, depth)? {
                Some(Some(v @ Value::Object(_))) => v,
                _ => return Ok(None),
            }
        };
        let decorator = match call {
            None => factory,
            Some(c) => {
                // `@retry(3)`: arguments must be literals or module constants.
                let mut args = Vec::new();
                for a in c.arguments.args.iter() {
                    let v = literal(a).or_else(|| {
                        let parts = dotted(a)?;
                        let s = self.snap.enums().resolve(module, &parts)?;
                        self.snap.enums().constant(&s)
                    });
                    match v {
                        Some(v) => args.push(Some(v)),
                        None => return Ok(None),
                    }
                }
                let mut kwargs = Vec::new();
                for k in c.arguments.keywords.iter() {
                    match (&k.arg, literal(&k.value)) {
                        (Some(n), Some(v)) => kwargs.push((n.id.to_string(), Some(v))),
                        _ => return Ok(None),
                    }
                }
                match self.call_value(&factory, args, kwargs, depth)? {
                    Some(d) => d,
                    None => return Ok(None),
                }
            }
        };
        self.call_value(&decorator, vec![Some(func)], Vec::new(), depth)
    }

    /// `full` is a method of a module-level web, CLI or tool framework
    /// object (`app = FastAPI()`, then `@app.get("/")`) that registers the
    /// function and gives it back unchanged.
    fn registers_and_returns(&self, full: &str) -> bool {
        let Some((owner, method)) = full.rsplit_once('.') else {
            return false;
        };
        let Some((module, name)) = owner.rsplit_once('.') else {
            return false;
        };
        let Some(m) = self.snap.parsed_module(module) else {
            return false;
        };
        let value = super::effective_body(&m.ast.body)
            .into_iter()
            .find_map(|s| match s {
                Stmt::Assign(a)
                    if matches!(a.targets.as_slice(), [Expr::Name(n)] if n.id.as_str() == name) =>
                {
                    Some(a.value.as_ref())
                }
                Stmt::AnnAssign(a)
                    if matches!(a.target.as_ref(), Expr::Name(n) if n.id.as_str() == name) =>
                {
                    a.value.as_deref()
                }
                _ => None,
            });
        let Some(Expr::Call(c)) = value else {
            return false;
        };
        let Some(class) = dotted(&c.func).and_then(|p| self.snap.enums().resolve(module, &p))
        else {
            return false;
        };
        REGISTRARS
            .iter()
            .any(|(c, methods)| *c == class && methods.contains(&method))
    }

    /// Apply a decorator inside a function body (nested defs).
    fn decorate_in_frame(
        &mut self,
        f: &mut Frame<'s>,
        expr: &Expr,
        func: Value,
        depth: usize,
    ) -> R<Val> {
        let head = match expr {
            Expr::Call(c) => c.func.as_ref(),
            other => other,
        };
        let full = dotted(head)
            .filter(|p| !shadowed(f, p[0]))
            .and_then(|p| self.resolve_in(f, &p));
        // `@functools.wraps(fn)`: the wrapper takes fn's name and keeps it
        // as `__wrapped__`.
        if full.as_deref() == Some("functools.wraps")
            && let Expr::Call(c) = expr
            && let [target] = &c.arguments.args[..]
            && c.arguments.keywords.is_empty()
            && let Some(wrapped) = self.eval(f, target, depth)?
        {
            let (qualname, doc) = (self.qualname_of(&wrapped), self.doc_of(&wrapped));
            update_wrapper(&func, &wrapped, qualname, doc);
            return Ok(Some(func));
        }
        if full.as_deref().is_some_and(is_identity_decorator) {
            return Ok(Some(func));
        }
        let Some(decorator) = self.eval(f, expr, depth)? else {
            return Ok(None);
        };
        self.call_value(&decorator, vec![Some(func)], Vec::new(), depth)
    }

    /// `getattr(obj, name)`: `None` when absent, `Some(None)` when unknown.
    fn get_attribute(&mut self, obj: &Value, name: &str, depth: usize) -> R<Option<Val>> {
        match obj {
            Value::Object(o) => {
                if let Some(v) = o.get(name) {
                    if !value::is_placeholder(&o.class)
                        && let Some(held) = self.data_descriptor(&o.class, name, depth)?
                        && let Some(got) =
                            self.descriptor_get(&held, Some(obj), &o.class, name, depth)?
                    {
                        return Ok(Some(got));
                    }
                    return Ok(Some(Some(v)));
                }
                if let Some(why) = o.unknown_reason(name) {
                    return Ok(Some(self.unknown_attr(name, &why)));
                }
                if let Some(got) = stdlib::url_result_attr(o, name) {
                    return Ok(Some(match got? {
                        Ok(v) => Some(v),
                        Err(why) => self.unknown(why),
                    }));
                }
                if let Some(base) = self.outside_init_shadows(o, name) {
                    return Ok(Some(self.unknown(outside_init_set(name, &base))));
                }
                if let Some((symbol, kind)) = self
                    .snap
                    .enums()
                    .find_method(&o.class, name)
                    .map(|(s, k)| (s, k.to_owned()))
                {
                    if kind == "property" {
                        return Ok(Some(self.invoke(
                            &symbol,
                            Binding::Call {
                                args: vec![Some(obj.clone())],
                                kwargs: Vec::new(),
                            },
                            depth + 1,
                        )?));
                    }
                    if kind == "cached_property" {
                        return Ok(Some(self.cached_property(o, name, &symbol, obj, depth)?));
                    }
                    if kind == "decorated"
                        && let Some(v) =
                            self.decorated_descriptor(&symbol, Some(obj), &o.class, name, depth)?
                    {
                        return Ok(Some(v));
                    }
                    return Ok(Some(Some(Value::Func(std::rc::Rc::new(value::FuncVal {
                        symbol,
                        captured: Vec::new(),
                        bound: (kind != "staticmethod").then(|| obj.clone()),
                        raw: false,
                        lambda: None,
                        partial: Vec::new(),
                        partial_kwargs: Vec::new(),
                        attrs: Default::default(),
                    })))));
                }
                if let Some(v) = self.snap.enums().class_attr(&o.class, name) {
                    return Ok(Some(Some(v)));
                }
                if let Some(v) = self.class_expr_value(&o.class, name, true, depth)? {
                    if let Some(held) = &v
                        && let Some(got) =
                            self.descriptor_get(held, Some(obj), &o.class, name, depth)?
                    {
                        return Ok(Some(got));
                    }
                    return Ok(Some(v));
                }
                if name == "__class__" && !value::is_placeholder(&o.class) {
                    return Ok(Some(Some(Value::Class(o.class.as_str().into()))));
                }
                if self.snap.enums().class_binds(&o.class, name) {
                    return Ok(Some(self.unknown(format!(
                        "class attribute .{name} of {} is not a known constant",
                        o.class_name()
                    ))));
                }
                if name.starts_with("__") && name.ends_with("__") {
                    return Ok(Some(self.unknown(format!(
                        "attribute .{name} of an object is outside the simulation subset"
                    ))));
                }
                match self.getattr_hook(o, name) {
                    Some(got) => got.map(Some),
                    None => Ok(None),
                }
            }
            Value::Class(c) if !name.starts_with("__") => {
                // Found as `C.name` would find it; a missing one is not
                // modeled (bases outside the snapshot may have it).
                if let Some(v) = self.snap.enums().class_attr(c, name) {
                    return Ok(Some(Some(v)));
                }
                if let Some(v) = self.class_expr_value(c, name, false, depth)? {
                    return Ok(Some(v));
                }
                if let Some((symbol, kind)) = self
                    .snap
                    .enums()
                    .find_method(c, name)
                    .map(|(s, k)| (s, k.to_owned()))
                {
                    return Ok(Some(Some(Value::Func(std::rc::Rc::new(value::FuncVal {
                        symbol,
                        captured: Vec::new(),
                        bound: (kind == "classmethod").then(|| obj.clone()),
                        raw: false,
                        lambda: None,
                        partial: Vec::new(),
                        partial_kwargs: Vec::new(),
                        attrs: Default::default(),
                    })))));
                }
                if let Some(m) = self.snap.enums().member(c, name) {
                    return Ok(Some(Some(m)));
                }
                Ok(Some(self.unknown(format!(
                    "attribute .{name} of class {c} is outside the simulation subset"
                ))))
            }
            Value::Func(fv) if fv.attrs_unknown() || fv.attr(name).is_some() => {
                Ok(Some(self.func_attr(fv, name, depth)?.flatten()))
            }
            Value::Func(fv)
                if !name.starts_with("__") || matches!(name, "__name__" | "__qualname__") =>
            {
                Ok(Some(match (self.func_attr(fv, name, depth)?, name) {
                    (Some(v), _) => v,
                    (None, "__name__") => Some(Value::str(
                        fv.symbol.rsplit('.').next().unwrap_or(&fv.symbol),
                    )),
                    (None, "__qualname__") => match self.qualname_of(obj) {
                        Some(q) => Some(q),
                        None => self.unknown(
                            "__qualname__ of this function is outside the simulation subset",
                        ),
                    },
                    (None, _) => self.unknown(format!(
                        "attribute .{name} of a function is outside the simulation subset"
                    )),
                }))
            }
            Value::Enum(m) if name == "name" => Ok(Some(Some(Value::str(&m.name)))),
            Value::Enum(m) if name == "value" => Ok(Some(m.value.clone())),
            Value::Module(m) => {
                if name == "__name__" {
                    return Ok(Some(Some(Value::str(m))));
                }
                // Runs are a plain CPython on Linux, not a frozen
                // executable (`getattr(sys, "frozen", False)`, PyInstaller's
                // `sys._MEIPASS`).
                if &**m == "sys"
                    && matches!(
                        name,
                        "frozen"
                            | "_MEIPASS"
                            | "pypy_version_info"
                            | "getwindowsversion"
                            | "winver"
                            | "dllhandle"
                    )
                {
                    return Ok(None);
                }
                let full = format!("{m}.{name}");
                if let Some(v) = self.symbol_value(&full, true, depth)? {
                    return Ok(Some(v));
                }
                // A module of the analyzed code that binds no names
                // dynamically and has no `__getattr__` lacks a name it does
                // not bind (and that is no submodule).
                if !name.starts_with("__")
                    && !self.snap.enums().modules.contains(&full)
                    && let Some(module) = self.snap.parsed_module(m)
                {
                    let names = self.bindings_of(module);
                    if names
                        .as_ref()
                        .is_some_and(|n| !n.contains(name) && !n.contains("__getattr__"))
                    {
                        return Ok(None);
                    }
                }
                Ok(Some(self.unknown(format!(
                    "attribute .{name} of module {m} is outside the simulation subset"
                ))))
            }
            // A builtin value without that attribute: absent. One it has
            // (a method) is not modeled as a value.
            _ if builtin_attr_table(obj).is_some_and(|a| a.binary_search(&name).is_err()) => {
                Ok(None)
            }
            _ => Ok(Some(self.unknown(format!(
                "getattr on a {} is outside the simulation subset",
                obj.type_name()
            )))),
        }
    }

    /// Resolve a name chain with the function's own imports first.
    fn resolve_in(&self, f: &Frame<'s>, parts: &[&str]) -> Option<String> {
        if let Some(target) = f.imports.get(parts[0]) {
            let full = std::iter::once(target.as_str())
                .chain(parts[1..].iter().copied())
                .collect::<Vec<_>>()
                .join(".");
            return Some(self.resolve_dotted(full));
        }
        let base = self.snap.enums().alias(&f.module_name, parts[0])?;
        let full = std::iter::once(base)
            .chain(parts[1..].iter().copied())
            .collect::<Vec<_>>()
            .join(".");
        Some(self.resolve_dotted(full))
    }

    /// `EnumIndex::resolve_dotted`, kept for the next runs on the snapshot.
    fn resolve_dotted(&self, full: String) -> String {
        let Some(shared) = self.snap.lookups() else {
            return self.snap.enums().resolve_dotted(full);
        };
        if let Some(hit) = shared
            .names
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(&full)
        {
            return hit.clone();
        }
        let resolved = self.snap.enums().resolve_dotted(full.clone());
        shared
            .names
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(full, resolved.clone());
        resolved
    }

    /// Ordering of Enum members whose class defines comparison methods
    /// (directly or through `functools.total_ordering`). `None` when the
    /// default rules apply; `Some(None)` when the result is unknown.
    fn enum_order(
        &mut self,
        op: &ast::CmpOp,
        l: &Value,
        r: &Value,
        depth: usize,
    ) -> R<Option<Val>> {
        let Value::Enum(m) = l else { return Ok(None) };
        let Some(def) = self.snap.enums().classes.get(&m.class).cloned() else {
            return Ok(None);
        };
        let name = match op {
            ast::CmpOp::Lt => "__lt__",
            ast::CmpOp::LtE => "__le__",
            ast::CmpOp::Gt => "__gt__",
            ast::CmpOp::GtE => "__ge__",
            _ => return Ok(None),
        };
        let class = m.class.clone();
        let call = |me: &mut Self, method: &str| -> R<Val> {
            let symbol = format!("{class}.{method}");
            me.invoke(
                &symbol,
                Binding::Call {
                    args: vec![Some(l.clone()), Some(r.clone())],
                    kwargs: Vec::new(),
                },
                depth + 1,
            )
        };
        if def.methods.iter().any(|x| x == name) {
            return Ok(Some(call(self, name)?.map(|v| Value::Bool(v.truthy()))));
        }
        if !(def.total_ordering && def.methods.iter().any(|x| x == "__lt__")) {
            return Ok(None);
        }
        // functools.total_ordering derived from __lt__.
        let Some(lt) = call(self, "__lt__")? else {
            return Ok(Some(None));
        };
        let eq = match value::equals(l, r) {
            Ok(b) => b,
            Err(_) => return Ok(Some(None)),
        };
        let v = match name {
            "__gt__" => !lt.truthy() && !eq,
            "__le__" => lt.truthy() || eq,
            _ => !lt.truthy(),
        };
        Ok(Some(Some(Value::Bool(v))))
    }

    /// `o.name = v`; `Ok(false)` when a property setter's effect is unknown.
    fn set_attr(
        &mut self,
        o: &std::rc::Rc<value::Object>,
        name: &str,
        v: Value,
        depth: usize,
    ) -> R<bool> {
        if o.kind != value::ObjectKind::NamedTuple
            && let Some(setter) = self.snap.enums().property_setter(&o.class, name)
        {
            let Some(symbol) = setter else {
                return Err(Abort::Raise {
                    exc: "AttributeError".into(),
                    msg: format!(
                        "property '{name}' of '{}' object has no setter",
                        o.class_name()
                    ),
                });
            };
            let args = vec![Some(Value::Object(o.clone())), Some(v)];
            let r = self.invoke(
                &symbol,
                Binding::Call {
                    args,
                    kwargs: Vec::new(),
                },
                depth + 1,
            )?;
            return Ok(r.is_some());
        }
        // A class attribute that holds a descriptor with `__set__`
        // (`size = Header("size")`) takes the assignment.
        if o.kind != value::ObjectKind::NamedTuple
            && !value::is_placeholder(&o.class)
            && let Some(held @ Value::Object(_)) = self.class_call_attr(&o.class, name, depth)?
            && let Value::Object(d) = &held
        {
            if value::is_placeholder(&d.class) {
                self.external_note();
                self.notes.insert(
                    "assigning an attribute whose class holds a value from outside the analyzed code is assumed to store the value (a descriptor there is not modeled)"
                        .into(),
                );
            } else if let Some((set, _)) = self.snap.enums().find_method(&d.class, "__set__") {
                let args = vec![Some(held.clone()), Some(Value::Object(o.clone())), Some(v)];
                let kwargs = Vec::new();
                let r = self.invoke(&set, Binding::Call { args, kwargs }, depth + 1)?;
                return Ok(r.is_some());
            } else if self.outside_base(&d.class).is_some() {
                self.unknown(format!(
                    "class attribute .{name} holds an object whose base class is outside the analyzed code: it may be a descriptor that takes the assignment"
                ));
                return Ok(false);
            }
        }
        // So does a method whose decorators made such a descriptor of it.
        let decorated = self
            .snap
            .enums()
            .find_method(&o.class, name)
            .filter(|(_, kind)| *kind == "decorated")
            .map(|(symbol, _)| symbol);
        if !value::is_placeholder(&o.class)
            && let Some(symbol) = decorated
        {
            let saved = self.reason.clone();
            match self.decorated(&symbol, depth)? {
                Ok(held @ Value::Object(_)) => {
                    let Value::Object(d) = &held else {
                        unreachable!()
                    };
                    if let Some((set, _)) = self.snap.enums().find_method(&d.class, "__set__") {
                        let args =
                            vec![Some(held.clone()), Some(Value::Object(o.clone())), Some(v)];
                        let kwargs = Vec::new();
                        let r = self.invoke(&set, Binding::Call { args, kwargs }, depth + 1)?;
                        return Ok(r.is_some());
                    }
                    if self.outside_base(&d.class).is_some() {
                        self.unknown(format!(
                            "class attribute .{name} holds an object whose base class is outside the analyzed code: it may be a descriptor that takes the assignment"
                        ));
                        return Ok(false);
                    }
                }
                _ => self.reason = saved,
            }
        }
        match o.kind {
            value::ObjectKind::NamedTuple => Err(Abort::Raise {
                exc: "AttributeError".into(),
                msg: format!("can't set attribute '{name}'"),
            }),
            value::ObjectKind::Dataclass if o.frozen => Err(Abort::Raise {
                exc: "FrozenInstanceError".into(),
                msg: if self
                    .snap
                    .enums()
                    .record_def(&o.class)
                    .is_some_and(|d| d.attrs)
                {
                    "can't set attribute".into()
                } else {
                    format!("cannot assign to field '{name}'")
                },
            }),
            // A slotted attrs class has no other attributes; the error text
            // depends on the Python version.
            value::ObjectKind::Dataclass
                if self.snap.enums().record_def(&o.class).is_some_and(|d| {
                    d.attrs && d.slots && !d.fields.iter().any(|f| f.name == name)
                }) =>
            {
                Ok(false)
            }
            _ => {
                o.set(name, v);
                Ok(true)
            }
        }
    }

    /// `Class(args)` for a class of the snapshot.
    fn construct(
        &mut self,
        class: &str,
        args: Vec<Val>,
        kwargs: Vec<(String, Val)>,
        depth: usize,
    ) -> R<Val> {
        use super::enums::{FieldDefault, RecordKind};
        let Some(def) = self.snap.enums().record_def(class).cloned() else {
            return Ok(self.unknown(format!("class {class} is not defined")));
        };
        if let Some(why) = &def.opaque {
            return Ok(self.unknown(format!(
                "instances of {class} are outside the simulation subset ({why})"
            )));
        }
        let short = class.rsplit('.').next().unwrap_or(class).to_owned();
        let left = self.snap.enums().abstract_left(class);
        if !left.is_empty() {
            let names = left
                .iter()
                .map(|n| format!("'{n}'"))
                .collect::<Vec<_>>()
                .join(", ");
            let s = if left.len() == 1 { "" } else { "s" };
            return Err(Abort::Raise {
                exc: "TypeError".into(),
                msg: format!(
                    "Can't instantiate abstract class {short} without an implementation for abstract method{s} {names}"
                ),
            });
        }
        let kind = match def.kind {
            RecordKind::Dataclass => value::ObjectKind::Dataclass,
            RecordKind::NamedTuple => value::ObjectKind::NamedTuple,
            RecordKind::Plain => value::ObjectKind::Plain,
        };
        let obj = std::rc::Rc::new(value::Object {
            class: class.to_owned(),
            kind,
            frozen: def.frozen,
            eq: def.eq,
            order: def.order,
            fields: if def.kind == RecordKind::Plain {
                Vec::new()
            } else {
                def.fields.iter().map(|f| f.name.clone()).collect()
            },
            attrs: Tracked::new(Vec::new()),
            unresolved: false,
            unknown: Default::default(),
            // What a base class outside the analyzed code defines is not
            // known either: no value-level rule applies.
            custom: self.snap.enums().is_custom(class) || self.outside_base(class).is_some(),
        });
        if def.kind == RecordKind::Plain || def.own_init() {
            let init = self
                .snap
                .enums()
                .find_method(class, "__init__")
                .map(|(s, _)| s);
            match init {
                Some(symbol) => {
                    let mut all = vec![Some(Value::Object(obj.clone()))];
                    all.extend(args);
                    self.contained_unknown = false;
                    let r = self.invoke(&symbol, Binding::Call { args: all, kwargs }, depth + 1)?;
                    // A constructor that stopped although what it could
                    // still change is known: the attributes it may set from
                    // there on are unknown, the rest of the object is kept.
                    let contained = std::mem::take(&mut self.contained_unknown)
                        && std::mem::take(&mut self.init_kept);
                    if r.is_none() && !contained {
                        return Ok(None);
                    }
                }
                // BaseException.__init__ keeps the arguments in `args`.
                None if def.exception_base.is_some() && kwargs.is_empty() => {
                    obj.set(
                        "args",
                        Value::tuple(args.into_iter().map(|a| a.unwrap_or(Value::None)).collect()),
                    );
                }
                // The constructor comes from a base outside the analyzed code.
                None if self.outside_base(class).is_some() => {
                    let base = self.outside_base(class).unwrap_or_default();
                    let after = if args.is_empty() {
                        self.pydantic_fields(&obj, class, &kwargs)
                    } else {
                        None
                    };
                    if self.outside_init(&obj, &base, args, kwargs).is_none() {
                        return Ok(self.unknown(format!(
                            "{short}() is constructed by a base class outside the analyzed code, with an argument that is not known"
                        )));
                    }
                    for symbol in after.unwrap_or_default() {
                        let name = symbol.rsplit('.').next().unwrap_or(&symbol).to_owned();
                        // The method as written, without its decorator.
                        self.raw_next = true;
                        let r = self.invoke(
                            &symbol,
                            Binding::Call {
                                args: vec![Some(Value::Object(obj.clone()))],
                                kwargs: Vec::new(),
                            },
                            depth + 1,
                        );
                        self.raw_next = false;
                        match r {
                            Ok(Some(Value::Object(o))) if std::rc::Rc::ptr_eq(&o, &obj) => {}
                            Ok(Some(_)) => {
                                return Ok(self.unknown(format!(
                                    "the model validator {short}.{name} returned another value than the object"
                                )));
                            }
                            Ok(None) => return Ok(None),
                            // pydantic turns these into a ValidationError.
                            Err(Abort::Raise { exc, .. })
                                if self.exception_class_matches(&exc, "ValueError")
                                    == Some(true)
                                    || self.exception_class_matches(&exc, "AssertionError")
                                        == Some(true) =>
                            {
                                return Ok(self.unknown(format!(
                                    "the model validator {short}.{name} raised {exc}, which pydantic turns into a ValidationError, which is not modeled"
                                )));
                            }
                            Err(e) => return Err(e),
                        }
                    }
                }
                None if args.is_empty() && kwargs.is_empty() => {}
                None => {
                    return Err(Abort::Raise {
                        exc: "TypeError".into(),
                        msg: format!("{short}() takes no arguments"),
                    });
                }
            }
            return Ok(Some(Value::Object(obj)));
        }
        let what = if def.kind == RecordKind::NamedTuple {
            "__new__"
        } else {
            "__init__"
        };
        if args.len() > def.fields.len() {
            return Err(Abort::Raise {
                exc: "TypeError".into(),
                msg: format!(
                    "{short}.{what}() takes {} positional arguments but {} were given",
                    def.fields.len() + 1,
                    args.len() + 1
                ),
            });
        }
        let mut values: Vec<Option<Val>> = vec![None; def.fields.len()];
        for (i, a) in args.into_iter().enumerate() {
            values[i] = Some(a);
        }
        // attrs drops leading underscores from `__init__` parameters.
        let param = |f: &super::enums::FieldDef| -> String {
            if def.attrs {
                f.name.trim_start_matches('_').to_owned()
            } else {
                f.name.clone()
            }
        };
        for (name, v) in kwargs {
            let Some(i) = def.fields.iter().position(|f| param(f) == name) else {
                return Err(Abort::Raise {
                    exc: "TypeError".into(),
                    msg: format!("{short}.{what}() got an unexpected keyword argument '{name}'"),
                });
            };
            if values[i].is_some() {
                return Err(Abort::Raise {
                    exc: "TypeError".into(),
                    msg: format!("{short}.{what}() got multiple values for argument '{name}'"),
                });
            }
            values[i] = Some(v);
        }
        let mut attrs = Vec::new();
        for (fd, v) in def.fields.iter().zip(values) {
            let v = match (v, &fd.default) {
                (Some(v), _) => v,
                (None, FieldDefault::Literal(l)) => Some(Value::from_json_lit(l)),
                (None, FieldDefault::Factory(name)) => {
                    let Some(Some(factory)) = self.symbol_value(name, true, depth)? else {
                        return Ok(self.unknown(format!(
                            "the default factory {name} of {short}.{} is not known",
                            fd.name
                        )));
                    };
                    self.call_value(&factory, Vec::new(), Vec::new(), depth + 1)?
                }
                (
                    None,
                    FieldDefault::Lambda {
                        module: m,
                        start,
                        end,
                    },
                ) => {
                    let Some(v) = self.lambda_default(m, *start, *end, depth)? else {
                        return Ok(self.unknown(format!(
                            "the default factory of {short}.{} is not known ({})",
                            fd.name,
                            self.reason.clone().unwrap_or_default()
                        )));
                    };
                    Some(v)
                }
                (None, FieldDefault::Opaque) => {
                    return Ok(self.unknown(format!(
                        "the default of {short}.{} is not a literal",
                        fd.name
                    )));
                }
                (None, FieldDefault::Required) => {
                    return Err(Abort::Raise {
                        exc: "TypeError".into(),
                        msg: format!(
                            "{short}.{what}() missing 1 required positional argument: '{}'",
                            param(fd)
                        ),
                    });
                }
            };
            let Some(v) = v else {
                return Ok(self.unknown(format!("field '{}' of {short} is unknown", fd.name)));
            };
            attrs.push((fd.name.clone(), v));
        }
        *obj.attrs.borrow_mut() = attrs;
        if def.kind == RecordKind::Dataclass
            && let Some((symbol, "")) = self
                .snap
                .enums()
                .find_method(
                    class,
                    if def.attrs {
                        "__attrs_post_init__"
                    } else {
                        "__post_init__"
                    },
                )
                .map(|(s, k)| (s, k.to_owned()))
                .as_ref()
                .map(|(s, k)| (s.clone(), k.as_str()))
        {
            let r = self.invoke(
                &symbol,
                Binding::Call {
                    args: vec![Some(Value::Object(obj.clone()))],
                    kwargs: Vec::new(),
                },
                depth + 1,
            )?;
            if r.is_none() {
                return Ok(None);
            }
        }
        Ok(Some(Value::Object(obj)))
    }

    /// Calls that make or use an opaque standard-library object: `Some`
    /// with the result, `None` when the call is something else.
    /// `six.ensure_binary`, `ensure_str`, `ensure_text`, `iteritems`, ...
    fn six_call(&mut self, func: &str, args: Vec<Value>, kwargs: Vec<(String, Value)>) -> R<Val> {
        let not_expecting = |v: &Value| Abort::Raise {
            exc: "TypeError".into(),
            msg: format!("not expecting type '<class '{}'>'", v.type_name()),
        };
        let (first, rest) = match args.split_first() {
            Some((a, rest)) => (a.clone(), rest.to_vec()),
            None => return Ok(self.unknown(format!("six.{func}() without arguments"))),
        };
        match (func, &first) {
            ("ensure_binary", Value::Bytes(_)) => Ok(Some(first)),
            ("ensure_binary", Value::Str(s)) => self.flow(super::bytes::encode(s, &rest, &kwargs)),
            ("ensure_str" | "ensure_text", Value::Str(_)) => Ok(Some(first)),
            ("ensure_str" | "ensure_text", Value::Bytes(b)) => {
                self.flow(super::bytes::decode(b, &rest, &kwargs))
            }
            ("ensure_binary" | "ensure_str" | "ensure_text", other) => Err(not_expecting(other)),
            ("u", Value::Str(_)) if rest.is_empty() => Ok(Some(first)),
            ("b", Value::Str(s)) if rest.is_empty() => {
                self.flow(super::bytes::encode(s, &[Value::str("latin-1")], &[]))
            }
            ("iteritems" | "iterkeys" | "itervalues", Value::Dict(d))
                if rest.is_empty() && kwargs.is_empty() =>
            {
                // An iterator over a copy: a dict changed while iterated is
                // an error in Python, which the run would not see.
                let items: Vec<Value> = d
                    .borrow()
                    .iter()
                    .map(|(k, v)| match func {
                        "iteritems" => Value::tuple(vec![k.clone(), v.clone()]),
                        "iterkeys" => k.clone(),
                        _ => v.clone(),
                    })
                    .collect();
                let name = match func {
                    "iteritems" => "dict_itemiterator",
                    "iterkeys" => "dict_keyiterator",
                    _ => "dict_valueiterator",
                };
                Ok(Some(Value::generator(name, items, value::GenEnd::Done)))
            }
            _ => Ok(self.unknown(format!(
                "six.{func}() with these arguments is outside the simulation subset"
            ))),
        }
    }

    /// `io.StringIO` and `io.BytesIO`: an in-memory buffer and a position.
    fn io_buffer_call(
        &mut self,
        resolved: Option<&str>,
        receiver: &Option<(Val, String)>,
        args: &[Val],
        kwargs: &[(String, Val)],
    ) -> Option<R<Val>> {
        if let Some(class @ ("io.StringIO" | "io.BytesIO")) = resolved {
            let text = class == "io.StringIO";
            let initial = match (args, kwargs) {
                ([], []) => Some(if text {
                    Value::str("")
                } else {
                    Value::Bytes(std::rc::Rc::from(&[][..]))
                }),
                ([Some(v)], []) | ([], [(_, Some(v))])
                    if kwargs
                        .first()
                        .is_none_or(|(k, _)| k == "initial_value" || k == "initial_bytes") =>
                {
                    match v {
                        Value::Str(_) if text => Some(v.clone()),
                        Value::Bytes(_) if !text => Some(v.clone()),
                        Value::None if text => Some(Value::str("")),
                        _ => None,
                    }
                }
                _ => None,
            };
            let Some(initial) = initial else {
                return Some(Ok(self.unknown(format!(
                    "{class}() with these arguments is outside the simulation subset"
                ))));
            };
            let obj = value::plain_object(class);
            if let Value::Object(o) = &obj {
                o.set(iobuf::BUF, initial);
                o.set(iobuf::POS, Value::Int(0));
                o.set("closed", Value::Bool(false));
            }
            return Some(Ok(Some(obj)));
        }
        if let Some(class) = resolved.filter(|c| asyncprim::is_primitive(c)) {
            return Some(Ok(match asyncprim::construct(class, args, kwargs) {
                Some(v) => Some(v),
                None => self.unknown(format!(
                    "{class}() with these arguments is outside the simulation subset"
                )),
            }));
        }
        let Some((Some(Value::Object(o)), method)) = receiver else {
            return None;
        };
        if asyncprim::is_primitive(&o.class) {
            return asyncprim::call(o, method, args, kwargs);
        }
        if !matches!(o.class.as_str(), "io.StringIO" | "io.BytesIO") {
            return None;
        }
        let r = iobuf::call(o, method, args, kwargs)?;
        Some(match r {
            Ok(Some(v)) => Ok(Some(v)),
            Ok(None) => Ok(self.unknown(format!(
                "{}.{method}() with these arguments is outside the simulation subset",
                o.class
            ))),
            Err(e) => Err(e),
        })
    }

    fn opaque_stdlib_call(
        &mut self,
        resolved: Option<&str>,
        receiver: &Option<(Val, String)>,
        args: &[Val],
    ) -> Option<Val> {
        if resolved == Some("os.getenv") {
            // The environment: empty, plus what the run stored in os.environ.
            let set = |k: &Value| match self.module_state.get("os.environ") {
                Some(Some(Value::Dict(d))) => d
                    .borrow()
                    .iter()
                    .find(|(key, _)| key == k)
                    .map(|(_, v)| v.clone()),
                _ => None,
            };
            return Some(match args {
                [Some(k @ Value::Str(_))] => Some(set(k).unwrap_or(Value::None)),
                [Some(k @ Value::Str(_)), d] => set(k).map(Some).unwrap_or_else(|| d.clone()),
                _ => self
                    .unknown("os.getenv() with these arguments is outside the simulation subset"),
            });
        }
        // `with suppress(KeyError, OSError):` swallows those exceptions.
        if resolved == Some("contextlib.suppress") {
            let mut excs = Vec::new();
            for a in args {
                match a {
                    Some(v @ Value::Class(_)) => excs.push(v.clone()),
                    Some(Value::Tuple(items))
                        if items.iter().all(|i| matches!(i, Value::Class(_))) =>
                    {
                        excs.extend(items.iter().cloned())
                    }
                    Some(_) => {
                        return Some(self.unknown(
                            "contextlib.suppress() of these arguments is outside the simulation subset",
                        ));
                    }
                    None => return Some(None),
                }
            }
            let obj = value::plain_object("contextlib.suppress");
            if let Value::Object(o) = &obj {
                o.set("excs", Value::tuple(excs));
            }
            return Some(Some(obj));
        }
        if let Some(full) = resolved {
            let class = match full {
                "contextlib.nullcontext" => Some("contextlib.nullcontext"),
                other => opaque_stdlib_class(other),
            };
            if let Some(class) = class {
                let obj = value::plain_object(class);
                if class == "contextlib.nullcontext"
                    && let Value::Object(o) = &obj
                {
                    match args.first() {
                        Some(Some(v)) => o.set("enter_result", v.clone()),
                        Some(None) => return Some(None),
                        None => o.set("enter_result", Value::None),
                    }
                }
                return Some(Some(obj));
            }
        }
        let Some((Some(Value::Object(o)), method)) = receiver else {
            return None;
        };
        match (o.class.as_str(), method.as_str()) {
            ("logging.Logger", m) if LOGGER_NOOPS.contains(&m) => Some(Some(Value::None)),
            ("threading.Lock" | "threading.RLock", "acquire") => Some(Some(Value::Bool(true))),
            ("threading.Lock" | "threading.RLock", "release") => Some(Some(Value::None)),
            _ => None,
        }
    }

    /// `isinstance(x, T)` for builtin types and classes of the snapshot.
    fn isinstance(
        &mut self,
        f: &mut Frame<'s>,
        call: &ast::ExprCall,
        depth: usize,
    ) -> R<Option<Val>> {
        let [x, types] = &*call.arguments.args else {
            return Ok(None);
        };
        if !call.arguments.keywords.is_empty() {
            return Ok(None);
        }
        let exprs: Vec<&Expr> = match types {
            Expr::Tuple(t) => t.elts.iter().collect(),
            other => vec![other],
        };
        let mut names = Vec::new();
        let mut dynamic = false;
        for e in exprs {
            let Some(parts) = dotted(e).filter(|p| !shadowed(f, p[0])) else {
                dynamic = true;
                break;
            };
            if parts.len() == 1
                && !f.env.contains_key(parts[0])
                && !f.locals.contains(parts[0])
                && matches!(
                    parts[0],
                    "int"
                        | "float"
                        | "str"
                        | "bool"
                        | "list"
                        | "tuple"
                        | "dict"
                        | "set"
                        | "frozenset"
                        | "bytes"
                        | "bytearray"
                        | "memoryview"
                )
                && self.resolve_in(f, &parts).is_none()
            {
                names.push(parts[0].to_owned());
                continue;
            }
            match self.resolve_in(f, &parts) {
                Some(full)
                    if self.snap.enums().records.contains_key(&full)
                        || self.snap.enums().classes.contains_key(&full)
                        || abc_name(&full).is_some()
                        || matches!(
                            full.as_str(),
                            "datetime.date"
                                | "datetime.datetime"
                                | "datetime.time"
                                | "datetime.timedelta"
                                | "decimal.Decimal"
                                | "enum.Enum"
                                | "enum.IntEnum"
                                | "enum.StrEnum"
                                | "re.Pattern"
                                | "re.Match"
                        )
                        || foreign_stdlib_class(&full)
                        || numbers_level(&full).is_some() =>
                {
                    names.push(full)
                }
                _ => {
                    dynamic = true;
                    break;
                }
            }
        }
        let mut outside: Vec<String> = Vec::new();
        if dynamic {
            // `isinstance(x, cls)` with classes held in values.
            names.clear();
            let Some(tv) = self.eval(f, types, depth)? else {
                return Ok(Some(None));
            };
            // Nested tuples count as their members.
            let mut items = Vec::new();
            let mut stack = vec![tv];
            while let Some(t) = stack.pop() {
                match t {
                    Value::Tuple(inner) => stack.extend(inner.iter().rev().cloned()),
                    Value::Object(o) if o.class == value::UNION_CLASS => {
                        match value::union_members(&Value::Object(o.clone())) {
                            Some(members) => stack.extend(members.into_iter().rev()),
                            None => return Ok(Some(self.unknown("an unknown type union"))),
                        }
                    }
                    other => items.push(other),
                }
            }
            for it in items {
                match it {
                    Value::Class(c) => names.push(c.to_string()),
                    // A member of `int | None`.
                    Value::None => names.push("NoneType".to_owned()),
                    // A class from outside the analyzed code.
                    Value::Object(o) if value::is_external(&o.class) => {
                        outside.push(value::question_label(&o));
                    }
                    _ => {
                        return Ok(Some(self.unknown(format!(
                            "isinstance() with {} as a type is outside the simulation subset",
                            it.type_name()
                        ))));
                    }
                }
            }
        }
        let Some(v) = self.eval(f, x, depth)? else {
            return Ok(Some(None));
        };
        // The text of an external value is a str.
        if value::is_external_text(&v) && (outside.is_empty() || names.iter().any(|n| n == "str")) {
            let is = names.iter().any(|n| matches!(n.as_str(), "str" | "object"));
            return Ok(Some(Some(Value::Bool(is))));
        }
        // The real class of a synthesized input is not known.
        if let Value::Object(o) = &v
            && value::is_placeholder(&o.class)
        {
            // A question both answers of which can be followed.
            let mut classes = names.clone();
            classes.extend(outside.iter().cloned());
            let question = format!(
                "isinstance({}, {})",
                value::question_label(o),
                classes.join(" | ")
            );
            let about = [value::placeholder_label(&o.class).to_owned()];
            if let Some(answer) = self.decide(&about, &question) {
                return Ok(Some(Some(Value::Bool(answer))));
            }
            return Ok(Some(self.unknown(if value::is_external(&o.class) {
                format!(
                    "isinstance() of {} is not known: it comes from outside the analyzed code",
                    value::placeholder_label(&o.class)
                )
            } else {
                format!(
                    "isinstance() of a synthesized {} input is not known",
                    value::synthesized_label(&o.class)
                )
            })));
        }
        // A known value against a class from outside the analyzed code:
        // one answer for every value of that type.
        if !outside.is_empty() {
            // An object is an instance of the outside classes its own
            // class is built from.
            if let Value::Object(o) = &v
                && self
                    .outside_bases(&o.class)
                    .iter()
                    .any(|b| outside.contains(b))
            {
                return Ok(Some(Some(Value::Bool(true))));
            }
            if !names.is_empty() {
                return Ok(Some(self.unknown(
                    "isinstance() with classes of the analyzed code and outside it together",
                )));
            }
            let question = format!(
                "isinstance({} value, {})",
                v.type_name(),
                outside.join(" | ")
            );
            return Ok(Some(
                match self.decide(&[format!("{} value", v.type_name())], &question) {
                    Some(answer) => Some(Value::Bool(answer)),
                    None => self.unknown(unanswered(&question)),
                },
            ));
        }
        let is = |name: &str| -> bool {
            match (name, &v) {
                ("int", Value::Int(_) | Value::Bool(_)) => true,
                ("int", Value::Enum(m)) => m.kind == value::EnumKind::Int,
                ("str", Value::Str(_)) => true,
                ("str", Value::Enum(m)) => m.kind == value::EnumKind::Str,
                ("float", Value::Float(_))
                | ("bool", Value::Bool(_))
                | ("dict", Value::Dict(_)) => true,
                ("list", Value::List(l)) => l.kind == value::ListKind::Plain,
                ("collections.deque", Value::List(l)) => l.kind != value::ListKind::Plain,
                ("collections.Counter", Value::Dict(d)) => d.kind == value::DictKind::Counter,
                ("collections.OrderedDict", Value::Dict(d)) => d.kind == value::DictKind::Ordered,
                ("collections.defaultdict", Value::Dict(d)) => {
                    matches!(d.kind, value::DictKind::Default(_))
                }
                ("tuple", Value::Tuple(_)) | ("bytes", Value::Bytes(_)) => true,
                ("set", Value::Set(_, false)) | ("frozenset", Value::Set(_, true)) => true,
                ("object", _) => true,
                ("NoneType", Value::None) => true,
                ("slice", Value::Slice(_)) => true,
                ("datetime.timedelta", Value::TimeDelta(_))
                | ("decimal.Decimal", Value::Decimal(_)) => true,
                // datetime is a subclass of date.
                ("datetime.date", Value::Date(_) | Value::DateTime(_))
                | ("datetime.datetime", Value::DateTime(_)) => true,
                ("tuple", Value::Object(o)) => o.kind == value::ObjectKind::NamedTuple,
                (class, Value::Enum(m)) => m.class == class,
                // Exception objects against builtin exception classes.
                (class, Value::Object(o))
                    if is_known_exception(class)
                        && !self.snap.enums().records.contains_key(class) =>
                {
                    let raised = match o.class.strip_prefix(value::EXCEPTION_PREFIX) {
                        Some(short) => Some(short.to_owned()),
                        None => self
                            .snap
                            .enums()
                            .record_def(&o.class)
                            .and_then(|r| r.exception_base.clone()),
                    };
                    raised.is_some_and(|r| exception_matches(&r, class) == Some(true))
                }
                (class, Value::Object(o)) => {
                    o.class == class
                        || self
                            .snap
                            .enums()
                            .record_def(&o.class)
                            .is_some_and(|r| r.bases.iter().any(|b| b == class))
                }
                _ => false,
            }
        };
        // ABCs of `collections.abc`: decided for builtin values; objects
        // may register or implement the protocol, so they stay unknown.
        let mut any = false;
        // An object whose class has a base class outside the analyzed
        // code may be an instance of any class outside it.
        let outside_based = matches!(&v, Value::Object(o)
            if !value::is_placeholder(&o.class) && self.outside_base(&o.class).is_some());
        for n in &names {
            if outside_based && n != "object" && !self.snap.enums().records.contains_key(n.as_str())
            {
                if is(n) {
                    any = true;
                    break;
                }
                return Ok(Some(self.unknown(format!(
                    "isinstance() of an object whose class has a base class outside the analyzed code against {n} is not known"
                ))));
            }
            let special = match n.as_str() {
                // A builtin value is no instance of a standard-library class
                // outside its own hierarchy (`io.TextIOBase`, `pathlib.Path`).
                n if foreign_stdlib_class(n) && !is_special_stdlib(n) => {
                    if !builtin_value(&v) {
                        return Ok(Some(self.unknown(format!(
                            "isinstance() of a {} against {n} is not known",
                            v.type_name()
                        ))));
                    }
                    Some(false)
                }
                n if numbers_level(n).is_some() => {
                    let need = numbers_level(n).unwrap_or(0);
                    let have = match &v {
                        Value::Bool(_) | Value::Int(_) | Value::BigInt(_) => Some(4),
                        Value::Float(_) => Some(2),
                        Value::Decimal(_) => Some(0),
                        v if builtin_value(v) => None,
                        _ => {
                            return Ok(Some(self.unknown(format!(
                                "isinstance() of a {} against {n} is not known",
                                v.type_name()
                            ))));
                        }
                    };
                    Some(have.is_some_and(|h| h >= need))
                }
                "enum.Enum" => Some(matches!(v, Value::Enum(_))),
                // A member of a class built on `IntEnum` (`StrEnum`), not
                // one of `(int, Enum)`.
                "enum.IntEnum" | "enum.StrEnum" => Some(matches!(&v, Value::Enum(m)
                    if m.kind == if n == "enum.IntEnum" {
                        value::EnumKind::Int
                    } else {
                        value::EnumKind::Str
                    } && !self.snap.enums().classes.get(&m.class).is_some_and(|d| d.mixin))),
                "re.Pattern" => Some(matches!(v, Value::Pattern(_))),
                "re.Match" => Some(matches!(v, Value::Match(_))),
                _ => None,
            };
            if let Some(hit) = special {
                if hit {
                    any = true;
                    break;
                }
                continue;
            }
            let hit = match abc_name(n) {
                Some(abc) => match abc_isinstance(abc, &v) {
                    Some(b) => b,
                    None => {
                        return Ok(Some(self.unknown(format!(
                            "isinstance() of a {} against {abc} is not known",
                            v.type_name()
                        ))));
                    }
                },
                None => is(n),
            };
            if hit {
                any = true;
                break;
            }
        }
        Ok(Some(Some(Value::Bool(any))))
    }

    /// The text of a numpy-style index (`:, 0`, `..., None`): `None` when a
    /// part is not known, `Some(None)` when a part is not a plain value.
    fn numpy_index_text(
        &mut self,
        f: &mut Frame<'s>,
        t: &ast::ExprTuple,
        depth: usize,
    ) -> R<Option<Option<String>>> {
        let plain = |v: &Value| match v {
            Value::None => Some("None".to_owned()),
            Value::Int(i) => Some(i.to_string()),
            _ => None,
        };
        let mut parts = Vec::new();
        for e in &t.elts {
            let part = match e {
                Expr::EllipsisLiteral(_) => Some("...".to_owned()),
                Expr::Slice(sl) => {
                    let mut bounds = Vec::new();
                    for b in [&sl.lower, &sl.upper, &sl.step] {
                        bounds.push(match b {
                            None => Some(String::new()),
                            Some(b) => match self.eval(f, b, depth)? {
                                Some(v) => plain(&v).filter(|_| !matches!(v, Value::None)),
                                None => return Ok(None),
                            },
                        });
                    }
                    match bounds.as_slice() {
                        [Some(a), Some(b), Some(c)] if c.is_empty() => Some(format!("{a}:{b}")),
                        [Some(a), Some(b), Some(c)] => Some(format!("{a}:{b}:{c}")),
                        _ => None,
                    }
                }
                e => match self.eval(f, e, depth)? {
                    Some(v) => plain(&v),
                    None => return Ok(None),
                },
            };
            let Some(part) = part else {
                return Ok(Some(None));
            };
            parts.push(part);
        }
        Ok(Some(Some(parts.join(", "))))
    }

    /// `obj[key] = v` for lists and dicts.
    /// `o[key] = v` on a value from outside the analyzed code, `text` the
    /// text of the key: kept as an item of it, so that the versions'
    /// objects compare by what they wrote, as with an assigned attribute.
    /// What `o` gave for reads before may change, unless it is a dict.
    fn store_outside_item(
        &mut self,
        o: &value::Object,
        text: Option<String>,
        v: Value,
    ) -> Option<Ctl> {
        let Some(text) = text else {
            let why = "an item written into a value from outside the analyzed code under this key";
            self.unknown(why);
            return Some(Ctl::Blocked(why.into()));
        };
        if !value::is_outside_dict(o) {
            value::forget_reads(o);
        }
        o.set(&format!("[{text}]"), v);
        None
    }

    fn store_item(&mut self, obj: &Value, key: Value, v: Value) -> R<Option<Ctl>> {
        match obj {
            Value::Dict(d) => {
                self.dict_store(d, key, v)?;
                Ok(None)
            }
            Value::List(l) => {
                let len = l.borrow().len() as i64;
                let i = match key {
                    Value::Int(i) => i,
                    Value::Bool(b) => b as i64,
                    other => {
                        return Err(Abort::Raise {
                            exc: "TypeError".into(),
                            msg: format!(
                                "list indices must be integers or slices, not {}",
                                other.type_name()
                            ),
                        });
                    }
                };
                let j = if i < 0 { i + len } else { i };
                if !(0..len).contains(&j) {
                    return Err(Abort::Raise {
                        exc: "IndexError".into(),
                        msg: "list assignment index out of range".into(),
                    });
                }
                l.borrow_mut()[j as usize] = v;
                Ok(None)
            }
            Value::Object(o) if value::has_outside_items(&o.class) => {
                Ok(self.store_outside_item(o, external_key_text(&key), v))
            }
            other => Err(Abort::Raise {
                exc: "TypeError".into(),
                msg: format!(
                    "'{}' object does not support item assignment",
                    other.type_name()
                ),
            }),
        }
    }

    /// Evaluate comprehension generators from `idx`, collecting into `acc`
    /// (values, or key/value pairs). Names bound by the comprehension do not
    /// leak into the function.
    fn comprehension(
        &mut self,
        f: &mut Frame<'s>,
        gens: &[ast::Comprehension],
        idx: usize,
        kind: &CompKind<'_>,
        acc: &mut Vec<(Value, Value)>,
        depth: usize,
    ) -> R<CompEnd> {
        let Some(g) = gens.get(idx) else {
            match kind {
                CompKind::List(e) | CompKind::Unordered(e) => {
                    let Some(v) = self.eval(f, e, depth)? else {
                        return Ok(CompEnd::Unknown(
                            self.reason
                                .clone()
                                .unwrap_or_else(|| "unknown element".into()),
                        ));
                    };
                    acc.push((Value::None, v));
                }
                CompKind::Dict(k, v) => {
                    let (Some(k), Some(v)) = (self.eval(f, k, depth)?, self.eval(f, v, depth)?)
                    else {
                        return Ok(CompEnd::Unknown(
                            self.reason.clone().unwrap_or_else(|| "unknown item".into()),
                        ));
                    };
                    acc.push((k, v));
                }
                CompKind::AnyAll(e, all) => {
                    let Some(v) = self.eval(f, e, depth)? else {
                        return Ok(CompEnd::Unknown(
                            self.reason
                                .clone()
                                .unwrap_or_else(|| "unknown element".into()),
                        ));
                    };
                    if v.truthy() != *all {
                        return Ok(CompEnd::Decided(!*all));
                    }
                }
                CompKind::First(e) => {
                    let Some(v) = self.eval(f, e, depth)? else {
                        return Ok(CompEnd::Unknown(
                            self.reason
                                .clone()
                                .unwrap_or_else(|| "unknown element".into()),
                        ));
                    };
                    acc.push((Value::None, v));
                    return Ok(CompEnd::Decided(true));
                }
            }
            if acc.len() > value::MAX_ITEMS {
                return Ok(CompEnd::Unknown(
                    "comprehension produced too many items".into(),
                ));
            }
            return Ok(CompEnd::Done);
        };
        if g.is_async {
            return Ok(CompEnd::Unknown(
                "async comprehensions are outside the simulation subset".into(),
            ));
        }
        let Some(iterable) = self.eval(f, &g.iter, depth)? else {
            return Ok(CompEnd::Unknown(
                self.reason
                    .clone()
                    .unwrap_or_else(|| "unknown iterable".into()),
            ));
        };
        // A generator that ends normally is taken one item at a time, so
        // its position follows the comprehension (groups of a groupby).
        let stepped = match &iterable {
            Value::Gen(g) if g.borrow().end == value::GenEnd::Done => Some(g.clone()),
            _ => None,
        };
        let items = match matches!(kind, CompKind::Unordered(_)) {
            _ if let Some(g) = &stepped => Ok(g.borrow().rest().to_vec()),
            true => match &iterable {
                Value::Set(..) => value::iterate_unordered(&iterable),
                _ => self.iterate(&iterable),
            },
            false => self.iterate(&iterable),
        };
        let items = match items {
            Ok(items) => items,
            Err(e) => {
                self.flow(e)?;
                return Ok(CompEnd::Unknown(self.reason.clone().unwrap_or_default()));
            }
        };
        let mut names = Vec::new();
        collect_names(&g.target, &mut names);
        let saved: Vec<(String, Option<Val>)> = names
            .iter()
            .map(|n| (n.clone(), f.env.get(n).cloned()))
            .collect();
        // The comprehension's variables are its own: an outer cell of the
        // same name is set aside, and cells made for them (a lambda in the
        // comprehension) stay with those lambdas.
        let saved_cells: Vec<(String, Option<usize>)> = names
            .iter()
            .map(|n| (n.clone(), f.cells.remove(n)))
            .collect();
        let mut end = CompEnd::Done;
        'items: for item in items {
            if let Some(g) = &stepped {
                let mut g = g.borrow_mut();
                // Its remaining items were lost (`watch`).
                if g.pos >= g.items.len()
                    && let value::GenEnd::Unknown(r) = &g.end
                {
                    end = CompEnd::Unknown(r.clone());
                    break;
                }
                g.pos += 1;
            }
            self.step()?;
            if let Some(ctl) = self.assign(f, &g.target, Some(item), depth)? {
                end = CompEnd::Unknown(match ctl {
                    Ctl::Blocked(r) => r,
                    _ => "unsupported comprehension target".into(),
                });
                break;
            }
            for cond in &g.ifs {
                let c = self.eval(f, cond, depth)?;
                match self.truth_value(c)? {
                    Some(c) if c.truthy() => {}
                    Some(_) => continue 'items,
                    None => {
                        end = CompEnd::Unknown(
                            self.reason
                                .clone()
                                .unwrap_or_else(|| "unknown condition".into()),
                        );
                        break 'items;
                    }
                }
            }
            match self.comprehension(f, gens, idx + 1, kind, acc, depth)? {
                CompEnd::Done => {}
                other => {
                    end = other;
                    break;
                }
            }
        }
        if let Some(g) = &stepped
            && matches!(end, CompEnd::Done)
        {
            g.borrow_mut().past_end();
        }
        for (n, old) in saved {
            match old {
                Some(v) => {
                    f.env.insert(n, v);
                }
                None => {
                    f.env.remove(&n);
                }
            }
        }
        for (n, old) in saved_cells {
            match old {
                Some(id) => {
                    f.cells.insert(n, id);
                }
                None => {
                    f.cells.remove(&n);
                }
            }
        }
        Ok(end)
    }

    /// Items of a call's only argument when it is a generator expression.
    fn generator_items(
        &mut self,
        f: &mut Frame<'s>,
        g: &ast::ExprGenerator,
        depth: usize,
        unordered: bool,
    ) -> R<Option<Vec<Value>>> {
        let mut acc = Vec::new();
        let kind = if unordered {
            CompKind::Unordered(&g.elt)
        } else {
            CompKind::List(&g.elt)
        };
        match self.comprehension(f, &g.generators, 0, &kind, &mut acc, depth)? {
            CompEnd::Unknown(r) => {
                self.set_reason(r);
                Ok(None)
            }
            _ => Ok(Some(acc.into_iter().map(|(_, v)| v).collect())),
        }
    }

    /// Methods of lists and dicts; `None` when `obj` is neither.
    fn container_method(&mut self, obj: &Value, method: &str, args: &[Value]) -> Option<R<Val>> {
        let raise = |exc: &str, msg: String| {
            Some(Err(Abort::Raise {
                exc: exc.into(),
                msg,
            }))
        };
        match obj {
            Value::Set(items, frozen) => Some(self.set_method(items, *frozen, method, args)),
            Value::List(l) => Some(match (method, args) {
                ("append", [x]) => {
                    if l.borrow().len() >= value::MAX_ITEMS {
                        return Some(Ok(self.unknown("list grew beyond the item limit")));
                    }
                    l.borrow_mut().push(x.clone());
                    Ok(Some(Value::None))
                }
                ("extend", [x]) => match self.iterate(x) {
                    Ok(more) => {
                        if l.borrow().len() + more.len() > value::MAX_ITEMS {
                            return Some(Ok(self.unknown("list grew beyond the item limit")));
                        }
                        l.borrow_mut().extend(more);
                        Ok(Some(Value::None))
                    }
                    Err(e) => self.flow(e),
                },
                ("insert", [i, x]) => {
                    let Value::Int(i) = i else {
                        return Some(Ok(
                            self.unknown("list.insert with a non-int index is outside the subset")
                        ));
                    };
                    let len = l.borrow().len() as i64;
                    let j = if *i < 0 {
                        (i + len).max(0)
                    } else {
                        (*i).min(len)
                    };
                    l.borrow_mut().insert(j as usize, x.clone());
                    Ok(Some(Value::None))
                }
                ("pop", []) => match l.borrow_mut().pop() {
                    Some(v) => Ok(Some(v)),
                    None => return raise("IndexError", "pop from empty list".into()),
                },
                ("pop", [Value::Int(i)]) => {
                    let len = l.borrow().len() as i64;
                    let j = if *i < 0 { i + len } else { *i };
                    if !(0..len).contains(&j) {
                        return raise("IndexError", "pop index out of range".into());
                    }
                    Ok(Some(l.borrow_mut().remove(j as usize)))
                }
                ("index", [x]) => {
                    let items = l.borrow().clone();
                    for (i, item) in items.iter().enumerate() {
                        match self.equal_items(x, item) {
                            Ok(Some(true)) => return Some(Ok(Some(Value::Int(i as i64)))),
                            Ok(Some(false)) => {}
                            Ok(None) => return Some(Ok(None)),
                            Err(e) => return Some(Err(e)),
                        }
                    }
                    if is_custom_object(x) {
                        return Some(Ok(
                            self.unknown("the repr in this error message is outside the subset")
                        ));
                    }
                    return raise("ValueError", format!("{x} is not in list"));
                }
                ("count", [x]) => {
                    let items = l.borrow().clone();
                    let mut n = 0;
                    for item in &items {
                        match self.equal_items(x, item) {
                            Ok(Some(true)) => n += 1,
                            Ok(Some(false)) => {}
                            Ok(None) => return Some(Ok(None)),
                            Err(e) => return Some(Err(e)),
                        }
                    }
                    Ok(Some(Value::Int(n)))
                }
                ("copy", []) => Ok(Some(Value::list(l.borrow().clone()))),
                ("remove", [x]) => {
                    let items = l.borrow().clone();
                    for (i, item) in items.iter().enumerate() {
                        match value::equals(item, x) {
                            Ok(true) => {
                                l.borrow_mut().remove(i);
                                return Some(Ok(Some(Value::None)));
                            }
                            Ok(false) => {}
                            Err(e) => return Some(self.flow(e)),
                        }
                    }
                    return raise("ValueError", "list.remove(x): x not in list".into());
                }
                ("reverse", []) => {
                    l.borrow_mut().reverse();
                    Ok(Some(Value::None))
                }
                ("clear", []) => {
                    l.borrow_mut().clear();
                    Ok(Some(Value::None))
                }
                ("sort", []) => {
                    let items = l.borrow().clone();
                    match value::sorted(items) {
                        value::Flow::Value(Value::List(sorted)) => {
                            let sorted = sorted.borrow().clone();
                            *l.borrow_mut() = sorted;
                            Ok(Some(Value::None))
                        }
                        other => self.flow(other),
                    }
                }
                _ => Ok(self.unknown(format!(
                    "list.{method}() with these arguments is outside the simulation subset"
                ))),
            }),
            Value::Dict(d) => Some(match (method, args) {
                ("get", [k]) | ("get", [k, _]) => {
                    let found = match self.dict_find(d, k) {
                        Ok(found) => found,
                        Err(e) => return Some(self.flow(e)),
                    };
                    Ok(Some(match found {
                        Some(i) => d.borrow()[i].1.clone(),
                        None => args.get(1).cloned().unwrap_or(Value::None),
                    }))
                }
                ("keys", []) => Ok(Some(Value::View(
                    value::ViewKind::Keys,
                    d.borrow().iter().map(|(k, _)| k.clone()).collect(),
                ))),
                ("values", []) => Ok(Some(Value::View(
                    value::ViewKind::Values,
                    d.borrow().iter().map(|(_, v)| v.clone()).collect(),
                ))),
                ("items", []) => Ok(Some(Value::View(
                    value::ViewKind::Items,
                    d.borrow()
                        .iter()
                        .map(|(k, v)| Value::tuple(vec![k.clone(), v.clone()]))
                        .collect(),
                ))),
                ("pop", [k]) | ("pop", [k, _]) => {
                    let found = match self.dict_find(d, k) {
                        Ok(found) => found,
                        Err(e) => return Some(self.flow(e)),
                    };
                    match (found, args.get(1)) {
                        (Some(i), _) => Ok(Some(d.borrow_mut().remove(i).1)),
                        (None, Some(default)) => Ok(Some(default.clone())),
                        (None, None) => return raise("KeyError", k.to_string()),
                    }
                }
                ("setdefault", [k]) | ("setdefault", [k, _]) => {
                    let found = match self.dict_find(d, k) {
                        Ok(found) => found,
                        Err(e) => return Some(self.flow(e)),
                    };
                    match found {
                        Some(i) => Ok(Some(d.borrow()[i].1.clone())),
                        None => {
                            let v = args.get(1).cloned().unwrap_or(Value::None);
                            if let Err(e) = self.dict_store(d, k.clone(), v.clone()) {
                                return Some(Err(e));
                            }
                            Ok(Some(v))
                        }
                    }
                }
                ("update", [Value::Dict(other)]) => {
                    let pairs = other.borrow().clone();
                    for (k, v) in pairs {
                        if let Err(e) = self.dict_store(d, k, v) {
                            return Some(Err(e));
                        }
                    }
                    Ok(Some(Value::None))
                }
                ("copy", []) => Ok(Some(Value::dict(d.borrow().clone()))),
                ("popitem", []) => match d.borrow_mut().pop() {
                    Some((k, v)) => Ok(Some(Value::tuple(vec![k, v]))),
                    None => return raise("KeyError", "'popitem(): dictionary is empty'".into()),
                },
                ("clear", []) => {
                    d.borrow_mut().clear();
                    Ok(Some(Value::None))
                }
                _ => Ok(self.unknown(format!(
                    "dict.{method}() with these arguments is outside the simulation subset"
                ))),
            }),
            _ => None,
        }
    }

    /// A builtin function called with known positional arguments.
    fn builtin_known(&mut self, builtin: &str, known: Vec<Value>, depth: usize) -> R<Val> {
        if PURE_STDLIB_CALLS.contains(&builtin) {
            return self.pure_stdlib_call(builtin, known, Vec::new(), depth);
        }
        if COLLECTION_CALLS.contains(&builtin) {
            return self.collection_construct(builtin, known, Vec::new(), depth);
        }
        match (builtin, known.as_slice()) {
                ("min" | "max" | "sum" | "sorted" | "list" | "tuple", [one]) => {
                    let unordered = matches!(builtin, "min" | "max" | "sorted")
                        || (builtin == "sum"
                            && matches!(one, Value::Set(items, _) if items.borrow().iter().all(|x| matches!(x, Value::Int(_) | Value::Bool(_)))));
                    let items = match if unordered && matches!(one, Value::Set(..)) { value::iterate_unordered(one) } else { self.iterate(one) } {
                        Ok(items) => items,
                        Err(e) => return self.flow(e),
                    };
                    self.consume(builtin, &None, items)
                }
                ("sum", [it, start]) => match self.iterate(it) {
                    Ok(items) => self.sum_values(&items, start.clone()),
                    Err(e) => self.flow(e),
                },
                ("min", _) => self.extreme(true, &known),
                ("max", _) => self.extreme(false, &known),
                ("any" | "all", [one]) => match if matches!(one, Value::Set(..)) { value::iterate_unordered(one) } else { self.iterate(one) } {
                    Ok(items) => {
                        let all = builtin == "all";
                        Ok(Some(Value::Bool(if all { items.iter().all(Value::truthy) } else { items.iter().any(Value::truthy) })))
                    }
                    Err(e) => self.flow(e),
                },
                ("list", []) => Ok(Some(Value::list(Vec::new()))),
                ("tuple", []) => Ok(Some(Value::tuple(Vec::new()))),
                ("dict", []) => Ok(Some(Value::dict(Vec::new()))),
                ("range", _) => self.flow(value::make_range(&known)),
                ("enumerate", [it]) | ("enumerate", [it, _]) => {
                    let start = match known.get(1) {
                        None => 0,
                        Some(Value::Int(i)) => *i,
                        Some(_) => return Ok(self.unknown("enumerate with a non-int start is outside the subset")),
                    };
                    match self.iterate(it) {
                        Ok(items) => Ok(Some(Value::View(
                            value::ViewKind::Enumerate,
                            items
                                .into_iter()
                                .enumerate()
                                .map(|(i, v)| {
                                    // The count goes on past the 64-bit ints.
                                    let n = value::int_value(num_bigint::BigInt::from(start) + num_bigint::BigInt::from(i));
                                    Value::tuple(vec![n, v])
                                })
                                .collect(),
                        ))),
                        Err(e) => self.flow(e),
                    }
                }
                ("zip", []) => Ok(Some(Value::View(value::ViewKind::Zip, Vec::new().into()))),
                ("reversed", [v @ (Value::Int(_) | Value::Float(_) | Value::Bool(_) | Value::None)]) => Err(Abort::Raise {
                    exc: "TypeError".into(),
                    msg: format!("'{}' object is not reversible", v.type_name()),
                }),
                // Generators are read one item per round, as Python does
                // (an infinite one stops with the shortest input).
                ("zip", seqs) if seqs.iter().any(|s| matches!(s, Value::Gen(_))) => {
                    enum Src {
                        Items(Vec<Value>, usize),
                        Gen(std::rc::Rc<std::cell::RefCell<value::GenState>>),
                    }
                    let mut srcs = Vec::new();
                    for s in seqs {
                        srcs.push(match s {
                            Value::Gen(g) => Src::Gen(g.clone()),
                            other => match self.iterate(other) {
                                Ok(items) => Src::Items(items, 0),
                                Err(e) => return self.flow(e),
                            },
                        });
                    }
                    let mut out = Vec::new();
                    'rounds: loop {
                        self.step()?;
                        let mut row = Vec::new();
                        for src in &mut srcs {
                            let next = match src {
                                Src::Items(items, i) => {
                                    let v = items.get(*i).cloned();
                                    *i += 1;
                                    v
                                }
                                Src::Gen(g) => match g.borrow_mut().pull() {
                                    Ok(v) => v,
                                    Err(flow) => return self.flow(flow),
                                },
                            };
                            match next {
                                Some(v) => row.push(v),
                                None => break 'rounds,
                            }
                        }
                        out.push(Value::tuple(row));
                        if out.len() > value::MAX_ITEMS {
                            return Ok(self.unknown("too many items for the simulation subset"));
                        }
                    }
                    Ok(Some(Value::View(value::ViewKind::Zip, out.into())))
                }
                ("zip", seqs) if !seqs.is_empty() => {
                    let mut lists = Vec::new();
                    for s in seqs {
                        match self.iterate(s) {
                            Ok(items) => lists.push(items),
                            Err(e) => return self.flow(e),
                        }
                    }
                    let n = lists.iter().map(Vec::len).min().unwrap_or(0);
                    Ok(Some(Value::View(
                        value::ViewKind::Zip,
                        (0..n).map(|i| Value::tuple(lists.iter().map(|l| l[i].clone()).collect())).collect(),
                    )))
                }
                ("type", [v]) => Ok(Some(Value::Class(class_of(v).into()))),
                ("slice", [stop]) => Ok(Some(Value::Slice(std::rc::Rc::new([Value::None, stop.clone(), Value::None])))),
                ("slice", [a, b]) => Ok(Some(Value::Slice(std::rc::Rc::new([a.clone(), b.clone(), Value::None])))),
                ("slice", [a, b, c]) => Ok(Some(Value::Slice(std::rc::Rc::new([a.clone(), b.clone(), c.clone()])))),
                ("filter" | "map", [func, it]) => {
                    let items = match self.iterate(it) {
                        Ok(items) => items,
                        Err(e) => return self.flow(e),
                    };
                    let mut out = Vec::new();
                    for item in items {
                        let r = match func {
                            Value::None => Some(item.clone()),
                            fv => self.call_value(fv, vec![Some(item.clone())], Vec::new(), depth)?,
                        };
                        let Some(r) = r else { return Ok(None) };
                        if builtin == "map" {
                            out.push(r);
                        } else if self.truth_value(Some(r))?.is_some_and(|b| b.truthy()) {
                            out.push(item);
                        }
                    }
                    let kind = if builtin == "map" { value::ViewKind::Map } else { value::ViewKind::Filter };
                    Ok(Some(Value::View(kind, out.into())))
                }
                // `map(f, a, b)`: f of the items side by side, up to the shortest.
                ("map", [func, its @ ..]) if its.len() >= 2 && !matches!(func, Value::None) => {
                    let mut lists = Vec::new();
                    for it in its {
                        match self.iterate(it) {
                            Ok(items) => lists.push(items),
                            Err(e) => return self.flow(e),
                        }
                    }
                    let n = lists.iter().map(Vec::len).min().unwrap_or(0);
                    let mut out = Vec::new();
                    for i in 0..n {
                        let args = lists.iter().map(|l| Some(l[i].clone())).collect();
                        let Some(r) = self.call_value(func, args, Vec::new(), depth)? else {
                            return Ok(None);
                        };
                        out.push(r);
                    }
                    Ok(Some(Value::View(value::ViewKind::Map, out.into())))
                }
                // `__import__("threading")`: the module, as `import` binds it.
                ("__import__", [Value::Str(name)])
                    if !name.contains('.')
                        && super::stdlib_names::STDLIB_MODULES.contains(&&**name) =>
                {
                    Ok(Some(Value::Module(name.to_string().into())))
                }
                ("callable", [Value::Object(o)]) if value::is_placeholder(&o.class) => {
                    Ok(self.unknown("callable() of an object whose class is not known"))
                }
                ("callable", [Value::Object(o)])
                    if self.snap.enums().find_method(&o.class, "__call__").is_none()
                        && self.outside_base(&o.class).is_some() =>
                {
                    Ok(self.unknown(
                        "callable() of an object whose base class is outside the analyzed code",
                    ))
                }
                ("callable", [Value::Object(o)]) => Ok(Some(Value::Bool(
                    self.snap.enums().find_method(&o.class, "__call__").is_some(),
                ))),
                ("callable", [v]) => Ok(Some(Value::Bool(matches!(v, Value::Func(_) | Value::Class(_))))),
                ("hasattr", [Value::Object(o), Value::Str(name)])
                    if o.unknown_reason(name).is_some() =>
                {
                    Ok(Some(Value::Bool(true)))
                }
                ("hasattr", [obj, Value::Str(name)]) if builtin_attr_table(obj).is_some() => {
                    let attrs = builtin_attr_table(obj).unwrap_or_default();
                    Ok(Some(Value::Bool(attrs.binary_search(&name.as_ref()).is_ok())))
                }
                // An attribute named by a value from outside, of a value
                // from outside or a standard-library module (`getattr(logging,
                // args.level, logging.ERROR)`): an outside value; whether it
                // is there (`hasattr`) is a question.
                ("getattr" | "hasattr", [obj, n @ Value::Object(no)])
                | ("getattr", [obj, n @ Value::Object(no), _])
                    if value::is_external(&no.class)
                        && match obj {
                            Value::Module(_) => true,
                            Value::Object(o) => {
                                value::is_external(&o.class) && !value::is_external_text(obj)
                            }
                            _ => false,
                        } =>
                {
                    let mut about = vec![value::placeholder_label(&no.class).to_owned()];
                    let obj_label = match obj {
                        Value::Object(o) => {
                            about.push(value::placeholder_label(&o.class).to_owned());
                            value::question_label(o)
                        }
                        other => other.to_string(),
                    };
                    // `getattr` finds it, as `v.x` of a value from outside does.
                    let present = if builtin == "getattr" {
                        true
                    } else {
                        let question =
                            format!("hasattr({obj_label}, {})", value::question_label(no));
                        match self.decide(&about, &question) {
                            Some(answer) => answer,
                            None => return Ok(self.unknown(unanswered(&question))),
                        }
                    };
                    if builtin == "hasattr" {
                        return Ok(Some(Value::Bool(present)));
                    }
                    if !present {
                        return Ok(known.get(2).cloned());
                    }
                    Ok(self.external_text("getattr", vec![obj.clone(), n.clone()]))
                }
                // An attribute of a value from outside the analyzed code:
                // `getattr(v, "x")` and `getattr(v, "x", default)` read it
                // as `v.x` does, which takes it to be there; whether it is
                // (`hasattr`) is a question.
                ("getattr" | "hasattr", [obj @ Value::Object(o), Value::Str(name)])
                | ("getattr", [obj @ Value::Object(o), Value::Str(name), _])
                    if value::is_external(&o.class)
                        && !value::is_external_text(obj)
                        && !(name.starts_with("__") && name.ends_with("__"))
                        && o.get(name).is_none()
                        && o.unknown_reason(name).is_none() =>
                {
                    let present = if builtin == "getattr" {
                        true
                    } else {
                        let about = [value::placeholder_label(&o.class).to_owned()];
                        let question = format!(
                            "hasattr({}, {})",
                            value::question_label(o),
                            Value::Str(name.clone())
                        );
                        match self.decide(&about, &question) {
                            Some(answer) => answer,
                            None => return Ok(self.unknown(unanswered(&question))),
                        }
                    };
                    if builtin == "hasattr" {
                        return Ok(Some(Value::Bool(present)));
                    }
                    if !present {
                        return Ok(known.get(2).cloned());
                    }
                    Ok(match o.grow(name) {
                        Some(v) => {
                            self.external_seen(&v);
                            Some(v)
                        }
                        None => self.unknown(format!(
                            "attribute .{name} of {} is not known",
                            value::placeholder_label(&o.class)
                        )),
                    })
                }
                ("getattr" | "hasattr", [obj, Value::Str(name)]) | ("getattr", [obj, Value::Str(name), _]) => {
                    // `hasattr` and `getattr` with a default catch the
                    // `AttributeError` of a property or a `__getattr__`.
                    let found = match self.get_attribute(obj, name, depth) {
                        Err(Abort::Raise { exc, .. })
                            if (builtin == "hasattr" || known.len() == 3)
                                && self.exception_class_matches(&exc, "AttributeError")
                                    == Some(true) =>
                        {
                            None
                        }
                        r => r?,
                    };
                    // Not in the analyzed code: the base class outside it
                    // may have the attribute.
                    if found.is_none()
                        && let Value::Object(o) = obj
                        && let Some(base) = self.outside_base(&o.class)
                    {
                        return Ok(if builtin == "getattr" && known.len() == 2 {
                            self.inherited_outside(o, name)
                        } else {
                            self.unknown(format!(
                                "whether the object has an attribute '{name}' depends on {base}, a base class outside the analyzed code"
                            ))
                        });
                    }
                    match (builtin, found) {
                        ("hasattr", Some(Some(_))) => Ok(Some(Value::Bool(true))),
                        ("hasattr", Some(None)) => Ok(None),
                        ("hasattr", None) => Ok(Some(Value::Bool(false))),
                        (_, Some(v)) => Ok(v),
                        (_, None) => match known.get(2) {
                            Some(d) => Ok(Some(d.clone())),
                            None => Err(Abort::Raise {
                                exc: "AttributeError".into(),
                                msg: format!("'{}' object has no attribute '{name}'", obj.type_name()),
                            }),
                        },
                    }
                }
                // Of a value from outside the analyzed code: not known, but
                // the same whenever it is made from the same value.
                ("int" | "float" | "len" | "abs" | "round", [v @ Value::Object(o)]) if value::is_external(&o.class) => {
                    Ok(self.external_text(builtin, vec![v.clone()]))
                }
                ("round", [v @ Value::Object(o), Value::None]) if value::is_external(&o.class) => {
                    Ok(self.external_text("round", vec![v.clone()]))
                }
                ("round", [v @ Value::Object(o), n @ Value::Int(_)]) if value::is_external(&o.class) => {
                    Ok(self.external_text("round", vec![v.clone(), n.clone()]))
                }
                ("abs", [v @ Value::Object(_)]) if has_method(self.snap, v, "__abs__") => self.call_dunder(v, "__abs__", Vec::new()),
                ("abs", [Value::Float(x)]) => Ok(Some(Value::Float(x.abs()))),
                ("abs", [Value::Bool(b)]) => Ok(Some(Value::Int(*b as i64))),
                ("abs", [Value::Decimal(d)]) => self.flow(value::dec_flow(d.abs())),
                ("abs", [Value::TimeDelta(td)]) => self.flow(if td.days < 0 { value::negate(&known[0]) } else { value::Flow::Value(known[0].clone()) }),
                ("abs", [Value::Int(i)]) => Ok(Some(match i.checked_abs() {
                    Some(a) => Value::Int(a),
                    None => value::int_value(num_traits::Signed::abs(&num_bigint::BigInt::from(*i))),
                })),
                ("abs", [Value::BigInt(b)]) => Ok(Some(value::int_value(num_traits::Signed::abs(&**b)))),
                ("len", [v]) if has_method(self.snap, v, "__len__") => self.call_dunder(v, "__len__", Vec::new()),
                ("len", [v]) if self.enum_class(v) => {
                    Ok(Some(Value::Int(self.iterate(v).map_or(0, |m| m.len() as i64))))
                }
                ("len", [v]) => self.flow(value::length(v)),
                ("str" | "repr", [v]) if self.path_text(v).is_some() => {
                    Ok(self.str_of(v, builtin == "repr")?.map(|t| Value::str(&t)))
                }
                ("str" | "repr", [v]) if value::text_from_external(v) => {
                    Ok(self.external_text(builtin, vec![v.clone()]))
                }
                // The text of an input Explore made up for a class outside
                // the analyzed code (`str(task_id)` for `task_id: UUID`):
                // not known, but the same for the same input.
                ("str", [v @ Value::Object(o)]) if self.made_up_outside(o) => {
                    Ok(self.external_text("str", vec![v.clone()]))
                }
                ("str" | "repr", [v @ Value::Object(_)]) => match self.str_of(v, builtin == "repr")? {
                    Some(s) => Ok(Some(Value::str(&s))),
                    None => Ok(None),
                },
                ("repr", [v]) => Ok(self.str_of(v, true)?.map(|s| Value::str(&s))),
                ("setattr", [Value::Object(o), Value::Str(name), v]) if !value::is_synthesized(&o.class) => {
                    if self.set_attr(o, name, v.clone(), depth)? {
                        Ok(Some(Value::None))
                    } else {
                        Ok(None)
                    }
                }
                ("setattr", [Value::Func(fv), Value::Str(name), v]) => {
                    fv.set_attr(name, v.clone());
                    Ok(Some(Value::None))
                }
                ("setattr", [other, Value::Str(_), _]) if has_dict(other) => Ok(self.unknown(format!(
                    "setting an attribute of a {} is outside the simulation subset",
                    other.type_name()
                ))),
                ("setattr", [other, Value::Str(name), _]) if !matches!(other, Value::Object(_)) => Err(Abort::Raise {
                    exc: "AttributeError".into(),
                    msg: format!(
                        "'{}' object has no attribute '{name}' and no __dict__ for setting new attributes",
                        other.type_name()
                    ),
                }),
                ("bool", [v @ Value::Object(_)]) => self.truth_value(Some(v.clone())),
                ("int", [v]) => self.flow(value::to_int(v)),
                ("int", [Value::Str(s), Value::Int(base)]) => self.flow(value::int_with_base(s, *base)),
                ("format", [v]) => self.flow(value::format_value(v, "")),
                ("format", [v, Value::Str(spec)]) if !matches!(v, Value::Object(_)) => {
                    self.flow(value::format_value(v, spec))
                }
                ("divmod", [a, b]) => {
                    let q = self.flow(value::binop(value::BinOp::FloorDiv, a, b))?;
                    let r = self.flow(value::binop(value::BinOp::Mod, a, b))?;
                    match (q, r) {
                        (Some(q), Some(r)) => Ok(Some(Value::tuple(vec![q, r]))),
                        _ => Ok(None),
                    }
                }
                ("reversed", [v @ (Value::List(_) | Value::Tuple(_) | Value::Str(_) | Value::Range(..))]) => {
                    match self.iterate(v) {
                        Ok(mut items) => {
                            items.reverse();
                            Ok(Some(Value::View(value::ViewKind::Reversed, items.into())))
                        }
                        Err(e) => self.flow(e),
                    }
                }
                ("float", [v]) => self.flow(value::to_float(v)),
                ("bool", [v]) => Ok(Some(Value::Bool(v.truthy()))),
                ("round", [v]) => self.flow(value::round_value(v, None)),
                ("round", [v, n]) => self.flow(value::round_value(v, Some(n))),
                ("str", [v]) => match value::to_str(v) {
                    Some(s) => Ok(Some(Value::str(&s))),
                    None => Ok(self.unknown(format!("str() of {v} is outside the simulation subset"))),
                },
                ("str", [Value::Bytes(b), rest @ ..]) => self.flow(super::bytes::decode(b, rest, &[])),
                ("bytes", _) => self.flow(super::bytes::construct(&known, &[])),
                ("pow", [a, b]) => self.binop(Operator::Pow, Some(a.clone()), Some(b.clone())),
                ("pow", [Value::Int(a), Value::Int(b), Value::Int(m)]) => {
                    if *m == 0 {
                        return Err(Abort::Raise { exc: "ValueError".into(), msg: "pow() 3rd argument cannot be 0".into() });
                    }
                    if *b < 0 {
                        return Ok(self.unknown("pow() with a negative exponent and a modulus is outside the subset"));
                    }
                    let r = num_bigint::BigInt::from(*a).modpow(&num_bigint::BigInt::from(*b), &num_bigint::BigInt::from(*m));
                    // Python's result has the sign of the modulus.
                    let r = if r != num_bigint::BigInt::from(0) && (r < num_bigint::BigInt::from(0)) != (*m < 0) {
                        r + num_bigint::BigInt::from(*m)
                    } else {
                        r
                    };
                    Ok(Some(value::int_value(r)))
                }
                ("iter", [g @ Value::Gen(_)]) => Ok(Some(g.clone())),
                ("iter", [v @ Value::Object(_)]) if has_method(self.snap, v, "__iter__") => {
                    self.call_dunder(v, "__iter__", Vec::new())
                }
                ("iter", [v]) => match self.iterate(v) {
                    Ok(items) => Ok(Some(Value::generator("iterator", items, value::GenEnd::Done))),
                    Err(e) => self.flow(e),
                },
                ("next", [Value::Gen(g)] | [Value::Gen(g), _]) => {
                    let pulled = g.borrow_mut().pull();
                    match pulled {
                        Ok(Some(item)) => Ok(Some(item)),
                        Ok(None) => match known.get(1) {
                            Some(d) => Ok(Some(d.clone())),
                            None => Err(Abort::Raise { exc: "StopIteration".into(), msg: String::new() }),
                        },
                        Err(flow) => self.flow(flow),
                    }
                }
                ("next", [v @ Value::Object(_), rest @ ..]) if has_method(self.snap, v, "__next__") => {
                    match self.call_dunder(v, "__next__", Vec::new()) {
                        Err(Abort::Raise { exc, .. }) if exc == "StopIteration" && !rest.is_empty() => {
                            Ok(Some(rest[0].clone()))
                        }
                        r => r,
                    }
                }
                ("next", [other, ..]) => Err(Abort::Raise {
                    exc: "TypeError".into(),
                    msg: format!("'{}' object is not an iterator", other.type_name()),
                }),
                ("set" | "frozenset", []) => self.flow(value::make_set(Vec::new(), builtin == "frozenset")),
                ("set" | "frozenset", [it]) => match value::iterate_unordered(it) {
                    Ok(items) => self.flow(value::make_set(items, builtin == "frozenset")),
                    Err(e) => self.flow(e),
                },
                ("issubclass", [Value::Class(c), b]) => {
                    let targets: Vec<Value> = match b {
                        Value::Tuple(t) => t.to_vec(),
                        other => vec![other.clone()],
                    };
                    let mut any = false;
                    for t in &targets {
                        // A class of the analyzed code against one from
                        // outside it: true when it is built from it.
                        if let Value::Object(t) = t
                            && value::is_external(&t.class)
                        {
                            let label = value::question_label(t);
                            let bases = self.outside_bases(c);
                            if bases.contains(&label) {
                                any = true;
                                continue;
                            }
                            // Built from classes of the analyzed code alone:
                            // not one of an outside class, unless that class
                            // decides by the methods it has (an ABC).
                            let abstract_ = ["collections.abc.", "typing.", "abc.", "numbers.", "os.PathLike"]
                                .iter()
                                .any(|p| label.starts_with(p));
                            if bases.is_empty() && !abstract_ {
                                continue;
                            }
                            return Ok(self.unknown(format!(
                                "issubclass({c}, {label}) is not known: {label} comes from outside the analyzed code"
                            )));
                        }
                        let Value::Class(t) = t else {
                            return Err(Abort::Raise {
                                exc: "TypeError".into(),
                                msg: "issubclass() arg 2 must be a class, a tuple of classes, or a union".into(),
                            });
                        };
                        match self.is_subclass(c, t) {
                            Some(true) => any = true,
                            Some(false) => {}
                            None => return Ok(self.unknown(format!("issubclass({c}, {t}) is outside the simulation subset"))),
                        }
                    }
                    Ok(Some(Value::Bool(any)))
                }
                // A class from outside the analyzed code (`field.annotation`,
                // `type(obj)` of an outside value): a question both answers
                // of which can be followed.
                ("issubclass", [Value::Object(o), b]) if value::is_placeholder(&o.class) => {
                    let targets: Vec<Value> = match b {
                        Value::Tuple(t) => t.to_vec(),
                        other => vec![other.clone()],
                    };
                    let mut names = Vec::new();
                    for t in &targets {
                        match t {
                            Value::Class(c) => names.push(c.to_string()),
                            Value::Object(t) if value::is_external(&t.class) => {
                                names.push(value::question_label(t))
                            }
                            _ => {
                                return Err(Abort::Raise {
                                    exc: "TypeError".into(),
                                    msg: "issubclass() arg 2 must be a class, a tuple of classes, or a union".into(),
                                });
                            }
                        }
                    }
                    let question = format!(
                        "issubclass({}, {})",
                        value::question_label(o),
                        names.join(" | ")
                    );
                    let about = [value::placeholder_label(&o.class).to_owned()];
                    match self.decide(&about, &question) {
                        Some(answer) => Ok(Some(Value::Bool(answer))),
                        None => Ok(self.unknown(unanswered(&question))),
                    }
                }
                ("issubclass", [other, _]) => Err(Abort::Raise {
                    exc: "TypeError".into(),
                    msg: format!("issubclass() arg 1 must be a class, not {}", other.type_name()),
                }),
                (op, _) if op.starts_with("operator.") => {
                    self.operator_call(&op["operator.".len()..], &known, depth)
                }
                ("hex" | "oct" | "bin", [v @ (Value::Int(_) | Value::Bool(_) | Value::BigInt(_))]) => {
                    let spec = match builtin {
                        "hex" => "#x",
                        "oct" => "#o",
                        _ => "#b",
                    };
                    self.flow(value::format_value(v, spec))
                }
                ("hex" | "oct" | "bin", [v]) => Err(Abort::Raise {
                    exc: "TypeError".into(),
                    msg: format!("'{}' object cannot be interpreted as an integer", v.type_name()),
                }),
                ("ord", [Value::Str(s)]) => {
                    let mut chars = s.chars();
                    match (chars.next(), chars.next()) {
                        (Some(c), None) => Ok(Some(Value::Int(c as i64))),
                        _ => Err(Abort::Raise {
                            exc: "TypeError".into(),
                            msg: format!("ord() expected a character, but string of length {} found", s.chars().count()),
                        }),
                    }
                }
                ("chr", [Value::Int(i)]) => match u32::try_from(*i).ok().and_then(char::from_u32) {
                    Some(c) => Ok(Some(Value::str(&c.to_string()))),
                    None if (0..=0x10FFFF).contains(i) => Ok(self.unknown("chr() of a surrogate is outside the subset")),
                    None => Err(Abort::Raise {
                        exc: "ValueError".into(),
                        msg: "chr() arg not in range(0x110000)".into(),
                    }),
                },
                // A file is outside the analyzed code, as a network call
                // is: `open(path[, mode])` is a value from outside, read and
                // written through its methods.
                ("open", [_, rest @ ..])
                    if rest.len() <= 1 && rest.iter().all(|m| matches!(m, Value::Str(_))) =>
                {
                    let args: Vec<Val> = known.iter().cloned().map(Some).collect();
                    Ok(self.external_call("open", &args, &[]))
                }
                // `input(prompt)` reads a line from outside the analyzed
                // code: a value from outside, and text.
                ("input", [] | [Value::Str(_)]) => {
                    let args: Vec<Val> = known.iter().cloned().map(Some).collect();
                    match self.external_call("input", &args, &[]) {
                        Some(line) => Ok(self.external_text("str", vec![line])),
                        None => Ok(None),
                    }
                }
                ("id", [v]) => Ok(self.identity(v)),
                // A builtin exception made as a value (`return
                // NotImplementedError(m)`, `err = ValueError("bad", n)`).
                (name, args) if is_known_exception(name) => {
                    Ok(Some(value::exception_with_args(name, args.to_vec())))
                }
                _ => Ok(self.unknown(format!("builtin {builtin}() is outside the simulation subset; stub <builtin>.{builtin} to supply a value"))),
            }
    }

    /// Stable insertion sort of (key, item) pairs; reverse keeps equal
    /// items in order, as `sorted`.
    fn sort_keyed(
        &mut self,
        mut keyed: Vec<(Value, Value)>,
        reverse: bool,
    ) -> R<Option<Vec<Value>>> {
        for i in 1..keyed.len() {
            let mut j = i;
            while j > 0 {
                self.step()?;
                let (a, b) = if reverse {
                    (&keyed[j - 1].0, &keyed[j].0)
                } else {
                    (&keyed[j].0, &keyed[j - 1].0)
                };
                let lt = if is_custom_object(a) || is_custom_object(b) {
                    self.object_compare(&ast::CmpOp::Lt, a, b)?
                } else {
                    self.flow(value::compare(value::CmpOp::Lt, a, b))?
                };
                match lt {
                    Some(v) if v.truthy() => {
                        keyed.swap(j, j - 1);
                        j -= 1;
                    }
                    Some(_) => break,
                    None => return Ok(None),
                }
            }
        }
        Ok(Some(keyed.into_iter().map(|(_, v)| v).collect()))
    }

    /// Methods of set and frozenset.
    fn set_method(
        &mut self,
        items: &std::rc::Rc<crate::languages::python::watch::Tracked<Vec<Value>>>,
        frozen: bool,
        method: &str,
        args: &[Value],
    ) -> R<Val> {
        let raise = |exc: &str, msg: String| {
            Err(Abort::Raise {
                exc: exc.into(),
                msg,
            })
        };
        let mutating = matches!(
            method,
            "add"
                | "discard"
                | "remove"
                | "pop"
                | "clear"
                | "update"
                | "intersection_update"
                | "difference_update"
                | "symmetric_difference_update"
        );
        if frozen && mutating {
            return raise(
                "AttributeError",
                format!("'frozenset' object has no attribute '{method}'"),
            );
        }
        let others = |this: &mut Self| -> R<Option<Vec<Vec<Value>>>> {
            let mut out = Vec::new();
            for a in args {
                match value::iterate_unordered(a) {
                    Ok(xs) => out.push(xs),
                    Err(e) => {
                        this.flow(e)?;
                        return Ok(None);
                    }
                }
            }
            Ok(Some(out))
        };
        let current = items.borrow().clone();
        match (method, args) {
            ("add", [x]) => {
                match value::set_find(&current, x) {
                    Ok(Some(_)) => {}
                    Ok(None) if current.len() >= value::MAX_ITEMS => {
                        return Ok(self.unknown("set grew beyond the item limit"));
                    }
                    Ok(None) => items.borrow_mut().push(x.clone()),
                    Err(e) => return self.flow(e),
                }
                Ok(Some(Value::None))
            }
            ("discard" | "remove", [x]) => {
                match value::set_find(&current, x) {
                    Ok(Some(i)) => {
                        items.borrow_mut().remove(i);
                    }
                    Ok(None) if method == "remove" => {
                        return raise("KeyError", x.to_string());
                    }
                    Ok(None) => {}
                    Err(e) => return self.flow(e),
                }
                Ok(Some(Value::None))
            }
            ("clear", []) => {
                items.borrow_mut().clear();
                Ok(Some(Value::None))
            }
            ("pop", []) if current.is_empty() => {
                raise("KeyError", "'pop from an empty set'".into())
            }
            ("pop", []) if current.len() == 1 => Ok(items.borrow_mut().pop()),
            ("pop", []) => {
                Ok(self.unknown("set.pop() takes an item in hash order, which is not modeled"))
            }
            ("copy", []) => Ok(Some(Value::Set(
                std::rc::Rc::new(crate::languages::python::watch::Tracked::new(current)),
                frozen,
            ))),
            (
                "union"
                | "intersection"
                | "difference"
                | "symmetric_difference"
                | "update"
                | "intersection_update"
                | "difference_update"
                | "symmetric_difference_update",
                _,
            ) => {
                if method == "symmetric_difference" && args.len() != 1 {
                    return raise(
                        "TypeError",
                        format!(
                            "set.symmetric_difference() takes exactly one argument ({} given)",
                            args.len()
                        ),
                    );
                }
                let Some(others) = others(self)? else {
                    return Ok(None);
                };
                let op = match method {
                    "union" | "update" => "|",
                    "intersection" | "intersection_update" => "&",
                    "difference" | "difference_update" => "-",
                    _ => "^",
                };
                let mut acc = current;
                for o in &others {
                    match value::set_op(op, &acc, o, frozen) {
                        Flow::Value(Value::Set(r, _)) => acc = r.borrow().clone(),
                        other => return self.flow(other),
                    }
                }
                if method.ends_with("update") {
                    *items.borrow_mut() = acc;
                    Ok(Some(Value::None))
                } else {
                    Ok(Some(Value::Set(
                        std::rc::Rc::new(crate::languages::python::watch::Tracked::new(acc)),
                        frozen,
                    )))
                }
            }
            ("issubset" | "issuperset" | "isdisjoint", [other]) => {
                let other = match value::iterate_unordered(other) {
                    Ok(xs) => xs,
                    Err(e) => return self.flow(e),
                };
                let r = match method {
                    "issubset" => value::set_subset(&current, &other),
                    "issuperset" => value::set_subset(&other, &current),
                    _ => match value::set_op("&", &current, &other, true) {
                        Flow::Value(Value::Set(r, _)) => Ok(r.borrow().is_empty()),
                        other => return self.flow(other),
                    },
                };
                match r {
                    Ok(b) => Ok(Some(Value::Bool(b))),
                    Err(e) => self.flow(e),
                }
            }
            _ => Ok(self.unknown(format!(
                "set.{method}() with these arguments is outside the simulation subset"
            ))),
        }
    }

    /// Whether class `c` derives from class `t` (classes of the snapshot,
    /// builtin types and exceptions); `None` when that is not known.
    fn is_subclass(&self, c: &str, t: &str) -> Option<bool> {
        if c == t || t == "object" {
            return Some(true);
        }
        let e = self.snap.enums();
        if let Some(r) = e.record_def(c) {
            if r.bases.iter().any(|b| b == t) {
                return Some(true);
            }
            if r.opaque.is_some() {
                return None;
            }
            if let Some(base) = &r.exception_base
                && is_known_exception(t)
            {
                return Some(exception_matches(base, t) == Some(true));
            }
            return Some(false);
        }
        if e.classes.contains_key(c) {
            return Some(false);
        }
        if is_known_exception(c) {
            if is_known_exception(t) {
                return exception_matches(c, t);
            }
            return Some(false);
        }
        match (c, t) {
            ("bool", "int") => Some(true),
            (
                "int" | "float" | "str" | "bool" | "list" | "tuple" | "dict" | "set" | "frozenset"
                | "bytes" | "type",
                _,
            ) => Some(false),
            _ => None,
        }
    }

    /// Functions of the `operator` module, with Python's dunder rules.
    fn operator_call(&mut self, name: &str, args: &[Value], depth: usize) -> R<Val> {
        let arity = |n: usize| -> R<()> {
            if args.len() == n {
                Ok(())
            } else {
                Err(Abort::Raise {
                    exc: "TypeError".into(),
                    msg: format!("{name} expected {n} arguments, got {}", args.len()),
                })
            }
        };
        let binop = match name {
            "add" | "concat" => Some(Operator::Add),
            "sub" => Some(Operator::Sub),
            "mul" => Some(Operator::Mult),
            "truediv" => Some(Operator::Div),
            "floordiv" => Some(Operator::FloorDiv),
            "mod" => Some(Operator::Mod),
            "pow" => Some(Operator::Pow),
            _ => None,
        };
        if let Some(op) = binop {
            arity(2)?;
            return self.binop(op, Some(args[0].clone()), Some(args[1].clone()));
        }
        let cmp = match name {
            "eq" => Some((ast::CmpOp::Eq, CmpOp::Eq)),
            "ne" => Some((ast::CmpOp::NotEq, CmpOp::NotEq)),
            "lt" => Some((ast::CmpOp::Lt, CmpOp::Lt)),
            "le" => Some((ast::CmpOp::LtE, CmpOp::LtE)),
            "gt" => Some((ast::CmpOp::Gt, CmpOp::Gt)),
            "ge" => Some((ast::CmpOp::GtE, CmpOp::GtE)),
            _ => None,
        };
        if let Some((op, vop)) = cmp {
            arity(2)?;
            let (a, b) = (&args[0], &args[1]);
            if is_custom_object(a) || is_custom_object(b) {
                return self.object_compare(&op, a, b);
            }
            return self.flow(value::compare(vop, a, b));
        }
        match name {
            "and_" | "or_" | "xor" | "lshift" | "rshift" => {
                arity(2)?;
                let sym = match name {
                    "and_" => "&",
                    "or_" => "|",
                    "xor" => "^",
                    "lshift" => "<<",
                    _ => ">>",
                };
                self.flow(value::bitop(sym, &args[0], &args[1]))
            }
            "neg" => {
                arity(1)?;
                if has_method(self.snap, &args[0], "__neg__") {
                    return self.call_dunder(&args[0], "__neg__", Vec::new());
                }
                self.flow(value::negate(&args[0]))
            }
            "pos" => {
                arity(1)?;
                if has_method(self.snap, &args[0], "__pos__") {
                    return self.call_dunder(&args[0], "__pos__", Vec::new());
                }
                self.binop(Operator::Add, Some(Value::Int(0)), Some(args[0].clone()))
            }
            "invert" => {
                arity(1)?;
                if has_method(self.snap, &args[0], "__invert__") {
                    return self.call_dunder(&args[0], "__invert__", Vec::new());
                }
                self.flow(value::bitop("^", &args[0], &Value::Int(-1)))
            }
            "abs" => {
                arity(1)?;
                self.builtin_known("abs", args.to_vec(), depth)
            }
            "index" => {
                arity(1)?;
                match &args[0] {
                    v @ (Value::Int(_) | Value::BigInt(_)) => Ok(Some(v.clone())),
                    Value::Bool(b) => Ok(Some(Value::Int(*b as i64))),
                    other => Err(Abort::Raise {
                        exc: "TypeError".into(),
                        msg: format!(
                            "'{}' object cannot be interpreted as an integer",
                            other.type_name()
                        ),
                    }),
                }
            }
            "not_" | "truth" => {
                arity(1)?;
                let t = self.truth_value(Some(args[0].clone()))?;
                Ok(t.map(|b| Value::Bool(b.truthy() == (name == "truth"))))
            }
            "is_" | "is_not" => {
                arity(2)?;
                let same = matches!(
                    value::identical(&args[0], &args[1]),
                    Flow::Value(Value::Bool(true))
                );
                Ok(Some(Value::Bool(same == (name == "is_"))))
            }
            "contains" => {
                arity(2)?;
                if has_method(self.snap, &args[0], "__contains__") {
                    let r =
                        self.call_dunder(&args[0], "__contains__", vec![Some(args[1].clone())])?;
                    return Ok(r.map(|v| Value::Bool(v.truthy())));
                }
                self.flow(value::contains(&args[1], &args[0]))
            }
            "getitem" => {
                arity(2)?;
                if has_method(self.snap, &args[0], "__getitem__") {
                    return self.call_dunder(&args[0], "__getitem__", vec![Some(args[1].clone())]);
                }
                self.flow(value::index(&args[0], &args[1]))
            }
            // itemgetter(k...) / attrgetter(name...): callables that hold
            // their keys as bound arguments.
            "itemgetter" | "attrgetter" if !args.is_empty() => {
                let getter = if name == "itemgetter" {
                    "_itemgetter"
                } else {
                    "_attrgetter"
                };
                Ok(Some(Value::Func(std::rc::Rc::new(value::FuncVal {
                    symbol: format!("<builtin>.operator.{getter}"),
                    captured: Vec::new(),
                    bound: None,
                    raw: false,
                    lambda: None,
                    partial: args.iter().cloned().map(Some).collect(),
                    partial_kwargs: Vec::new(),
                    attrs: Default::default(),
                }))))
            }
            "_itemgetter" | "_attrgetter" if args.len() >= 2 => {
                let (obj, keys) = args.split_last().unwrap_or((&args[0], &[]));
                let mut out = Vec::new();
                for key in keys {
                    let v = if name == "_itemgetter" {
                        self.operator_call("getitem", &[obj.clone(), key.clone()], depth)?
                    } else {
                        let Value::Str(path) = key else {
                            return Err(Abort::Raise {
                                exc: "TypeError".into(),
                                msg: "attribute name must be a string".into(),
                            });
                        };
                        let mut cur = Some(obj.clone());
                        for part in path.split('.') {
                            let Some(c) = cur else { break };
                            cur = match self.get_attribute(&c, part, depth)? {
                                Some(v) => v,
                                None => {
                                    return Err(Abort::Raise {
                                        exc: "AttributeError".into(),
                                        msg: format!(
                                            "'{}' object has no attribute '{part}'",
                                            c.type_name()
                                        ),
                                    });
                                }
                            };
                        }
                        cur
                    };
                    let Some(v) = v else { return Ok(None) };
                    out.push(v);
                }
                Ok(Some(if out.len() == 1 {
                    out.remove(0)
                } else {
                    Value::tuple(out)
                }))
            }
            _ => Ok(self.unknown(format!(
                "operator.{name}() is outside the simulation subset"
            ))),
        }
    }

    /// `min`/`max` of items; objects compare with their own methods.
    fn extreme(&mut self, min: bool, items: &[Value]) -> R<Val> {
        // `min(loc.count(), limit)` with a value from outside the analyzed
        // code: each pair with it is a question (`?... < 8`), as `<` is.
        let outside = |v: &Value| matches!(v, Value::Object(o) if value::is_external(&o.class));
        if items.iter().any(outside) && items.len() <= 4 {
            let op = if min { ast::CmpOp::Lt } else { ast::CmpOp::Gt };
            let mut best = items[0].clone();
            for item in &items[1..] {
                if !outside(item) && !outside(&best) {
                    match value::min_max(min, &[best.clone(), item.clone()]) {
                        Flow::Value(v) => {
                            best = v;
                            continue;
                        }
                        other => return self.flow(other),
                    }
                }
                match self.external_compare(op, item, &best) {
                    Flow::Value(v) if v.truthy() => best = item.clone(),
                    Flow::Value(_) => {}
                    other => return self.flow(other),
                }
            }
            return Ok(Some(best));
        }
        if !items.iter().any(is_custom_object) {
            return self.flow(value::min_max(min, items));
        }
        let Some(first) = items.first() else {
            return self.flow(value::min_max(min, items));
        };
        let op = if min { ast::CmpOp::Lt } else { ast::CmpOp::Gt };
        let mut best = first.clone();
        for item in &items[1..] {
            match self.object_compare(&op, item, &best)? {
                Some(v) if v.truthy() => best = item.clone(),
                Some(_) => {}
                None => return Ok(None),
            }
        }
        Ok(Some(best))
    }

    /// `x == item` for membership, with custom `__eq__`.
    fn equal_items(&mut self, x: &Value, item: &Value) -> R<Option<bool>> {
        if let Flow::Value(Value::Bool(true)) = value::identical(x, item) {
            return Ok(Some(true));
        }
        if is_custom_object(x) || is_custom_object(item) {
            return Ok(self
                .object_compare(&ast::CmpOp::Eq, item, x)?
                .map(|v| v.truthy()));
        }
        match value::equals(x, item) {
            Ok(b) => Ok(Some(b)),
            Err(e) => {
                self.flow(e)?;
                Ok(None)
            }
        }
    }

    /// `sum()`; objects of the analyzed code add with their dunders.
    fn sum_values(&mut self, items: &[Value], start: Value) -> R<Val> {
        if !matches!(start, Value::Object(_))
            && !items.iter().any(|v| matches!(v, Value::Object(_)))
        {
            return self.flow(value::sum(items, &start));
        }
        if matches!(start, Value::Str(_)) {
            return Err(Abort::Raise {
                exc: "TypeError".into(),
                msg: "sum() can't sum strings [use ''.join(seq) instead]".into(),
            });
        }
        let mut acc = start;
        for item in items {
            self.step()?;
            match self.binop(Operator::Add, Some(acc), Some(item.clone()))? {
                Some(v) => acc = v,
                None => return Ok(None),
            }
        }
        Ok(Some(acc))
    }

    /// Builtins that consume a whole iterable.
    fn consume(
        &mut self,
        name: &str,
        receiver: &Option<(Val, String)>,
        items: Vec<Value>,
    ) -> R<Val> {
        match name {
            "sum" => self.sum_values(&items, Value::Int(0)),
            "min" | "max" => match items.len() {
                0 => Err(Abort::Raise {
                    exc: "ValueError".into(),
                    msg: format!("{name}() iterable argument is empty"),
                }),
                1 => Ok(items.into_iter().next()),
                _ => self.extreme(name == "min", &items),
            },
            "sorted" if items.iter().any(is_custom_object) => {
                let keyed = items.into_iter().map(|x| (x.clone(), x)).collect();
                Ok(self.sort_keyed(keyed, false)?.map(Value::list))
            }
            "sorted" => self.flow(value::sorted(items)),
            "list" => Ok(Some(Value::list(items))),
            "tuple" => Ok(Some(Value::tuple(items))),
            "join" => {
                let sep = receiver
                    .as_ref()
                    .and_then(|(o, _)| o.as_ref())
                    .and_then(as_str)
                    .unwrap_or_default()
                    .to_owned();
                let items = Value::list(items);
                if let Some(r) = self.joined_outside(&sep, &items) {
                    return Ok(r);
                }
                self.flow(value::join(&sep, &items.seq_items().unwrap_or_default()))
            }
            other => Ok(self.unknown(format!("{other}() is outside the simulation subset"))),
        }
    }

    /// f-strings whose fields have no conversion or `!s`/`!r` and a literal
    /// format spec of `d` or `.Nf`.
    fn fstring(&mut self, f: &mut Frame<'s>, fs: &ast::ExprFString, depth: usize) -> R<Val> {
        let mut out = String::new();
        // Values from outside the analyzed code, with the known text before
        // each: the result is their text (see `external_text`).
        let mut pieces: Vec<Value> = Vec::new();
        for part in fs.value.iter() {
            let elements = match part {
                ast::FStringPartRef::Literal(l) => {
                    out.push_str(l.value.as_ref());
                    continue;
                }
                ast::FStringPartRef::FString(x) => &x.elements,
            };
            for el in elements {
                match el {
                    ast::InterpolatedStringElement::Literal(l) => out.push_str(&l.value),
                    ast::InterpolatedStringElement::Interpolation(i) => {
                        // `{x=}` writes its text, then the repr (or the
                        // formatted value with a spec or conversion).
                        if let Some(debug) = &i.debug_text {
                            out.push_str(debug.as_str());
                        }
                        let mut spec = String::new();
                        if let Some(fsp) = &i.format_spec {
                            for e in &fsp.elements {
                                match e {
                                    ast::InterpolatedStringElement::Literal(l) => spec.push_str(&l.value),
                                    // `{x:{width}}`: a nested field formats with str().
                                    ast::InterpolatedStringElement::Interpolation(n)
                                        if n.format_spec.is_none()
                                            && n.debug_text.is_none()
                                            && n.conversion == ast::ConversionFlag::None =>
                                    {
                                        let Some(nv) = self.eval(f, &n.expression, depth)? else {
                                            return Ok(None);
                                        };
                                        match self.str_of(&nv, false)? {
                                            Some(t) => spec.push_str(&t),
                                            None => return Ok(None),
                                        }
                                    }
                                    _ => return Ok(self.unknown("nested f-string format specs are outside the simulation subset")),
                                }
                            }
                        }
                        let Some(v) = self.eval(f, &i.expression, depth)? else {
                            return Ok(None);
                        };
                        // `f"{path}"` and `f"{path!s}"`: its text (a format
                        // spec raises in CPython).
                        let v = match self.path_text(&v) {
                            Some(t)
                                if i.debug_text.is_none()
                                    && spec.is_empty()
                                    && matches!(
                                        i.conversion,
                                        ast::ConversionFlag::None | ast::ConversionFlag::Str
                                    ) =>
                            {
                                Value::str(&t)
                            }
                            _ => v,
                        };
                        if value::text_from_external(&v) {
                            if !out.is_empty() {
                                pieces.push(Value::str(&std::mem::take(&mut out)));
                            }
                            let how = match i.conversion {
                                ast::ConversionFlag::Repr => "!r",
                                ast::ConversionFlag::Ascii => "!a",
                                ast::ConversionFlag::Str => "!s",
                                ast::ConversionFlag::None
                                    if i.debug_text.is_some() && spec.is_empty() =>
                                {
                                    "!r"
                                }
                                ast::ConversionFlag::None => "",
                            };
                            let how = format!(
                                "{how}{}",
                                if spec.is_empty() {
                                    String::new()
                                } else {
                                    format!(":{spec}")
                                }
                            );
                            pieces.push(if how.is_empty() {
                                v
                            } else {
                                Value::tuple(vec![Value::str(&how), v])
                            });
                            continue;
                        }
                        let conversion = match i.conversion {
                            ast::ConversionFlag::None
                                if i.debug_text.is_some() && i.format_spec.is_none() =>
                            {
                                ast::ConversionFlag::Repr
                            }
                            c => c,
                        };
                        let (v, conversion) = match (&v, conversion) {
                            (Value::Object(_), ast::ConversionFlag::None) if spec.is_empty() => {
                                match self.str_of(&v, false)? {
                                    Some(s) => (Value::str(&s), ast::ConversionFlag::None),
                                    None => return Ok(None),
                                }
                            }
                            (
                                Value::Object(_)
                                | Value::Class(_)
                                | Value::List(_)
                                | Value::Tuple(_)
                                | Value::Dict(_),
                                ast::ConversionFlag::Str | ast::ConversionFlag::Repr,
                            ) if matches!(v, Value::Object(_)) || self.needs_deep_repr(&v, 0) => {
                                match self.str_of(&v, conversion == ast::ConversionFlag::Repr)? {
                                    Some(s) => (Value::str(&s), ast::ConversionFlag::None),
                                    None => return Ok(None),
                                }
                            }
                            _ => (v, conversion),
                        };
                        let v = match conversion {
                            ast::ConversionFlag::None => v,
                            ast::ConversionFlag::Str => match value::to_str(&v) {
                                Some(s) => Value::str(&s),
                                None => {
                                    return Ok(self.unknown(format!(
                                        "str() of {v} is outside the simulation subset"
                                    )));
                                }
                            },
                            ast::ConversionFlag::Repr => Value::str(&v.to_string()),
                            ast::ConversionFlag::Ascii => {
                                return Ok(self.unknown("!a is outside the simulation subset"));
                            }
                        };
                        match self.flow(value::format_value(&v, &spec))? {
                            Some(s) => out.push_str(value::as_str(&s).unwrap_or_default()),
                            None => return Ok(None),
                        }
                        if out.len() > value::MAX_STR_LEN {
                            return Ok(self.unknown(format!(
                                "strings longer than {} bytes are outside the subset",
                                value::MAX_STR_LEN
                            )));
                        }
                    }
                }
            }
        }
        if !pieces.is_empty() {
            if !out.is_empty() {
                pieces.push(Value::str(&out));
            }
            return Ok(self.external_text("str", pieces));
        }
        Ok(Some(Value::str(&out)))
    }

    fn call(
        &mut self,
        f: &mut Frame<'s>,
        expr: &Expr,
        call: &ast::ExprCall,
        depth: usize,
    ) -> R<Val> {
        let id = self.id(f, "call", expr.range(), b'c');
        let label = f.module.text[call.func.range()].to_owned();
        let whole = self.consumed_whole.take() == Some(expr.range());
        // `list(gen())`, `"".join(gen())`: the argument call's result is
        // read to its end before anything else runs.
        if let [Expr::Call(_)] = &call.arguments.args[..]
            && call.arguments.keywords.is_empty()
            && self.consumes_whole(f, &call.func)
        {
            self.consumed_whole = Some(call.arguments.args[0].range());
        }
        self.consume_stack.push(whole);
        let uncontained = self.uncontained_invokes;
        let v = self.call_inner(f, &id, call, depth);
        self.consume_stack.pop();
        self.consumed_whole = None;
        // `out.append(x)` with an unknown `x` (or an unmodeled mutation):
        // the receiver's contents are no longer known, so the function stops
        // at the next statement instead of reading stale contents.
        // When the receiver can be found without running code, its state
        // (and what it holds) is unknown instead, and the function stops
        // only where it reads it.
        if matches!(v, Ok(None))
            && let Expr::Attribute(a) = call.func.as_ref()
            && MUTATING_METHODS.contains(&a.attr.id.as_str())
            && f.blocked.is_none()
            // A method of the analyzed code (`box.add(x)`) said itself what
            // it may change.
            && !self.plain_receiver(f, &a.value).is_some_and(|r| {
                matches!(&r, Value::Object(o)
                    if self.snap.enums().find_method(&o.class, a.attr.as_str()).is_some())
            })
        {
            let why = format!(
                "{} changed a container with an unknown value; its contents are unknown",
                f.module.text[call.func.range()].to_owned()
            );
            // Not when a function it called may have changed other state.
            let poisoned = self.uncontained_invokes == uncontained
                && self
                    .plain_receiver(f, &a.value)
                    .is_some_and(|r| is_mutable(&r) && value::poison_all(&[r], &why));
            if poisoned {
                self.contained_unknown = true;
            } else {
                f.blocked = Some(why);
            }
        }
        let prov = if self.stub_calls.last().is_some_and(|s| s.callsite == id)
            && v.as_ref().is_ok_and(|x| x.is_some())
        {
            Provenance::Stub
        } else {
            Provenance::Computed
        };
        self.last_call_stubbed = matches!(prov, Provenance::Stub);
        self.record(f, id, NodeKind::Callsite, label, &v, prov);
        v
    }

    /// The object `e` names, found without running code: a local, or an
    /// attribute an object holds itself (no method or property of its
    /// class has that name).
    fn plain_receiver(&self, f: &Frame<'s>, e: &Expr) -> Option<Value> {
        match e {
            Expr::Name(n) if !f.cells.contains_key(n.id.as_str()) => {
                f.env.get(n.id.as_str()).cloned().flatten()
            }
            Expr::Attribute(a) => match self.plain_receiver(f, &a.value)? {
                Value::Object(o)
                    if o.kind == value::ObjectKind::Plain
                        && !self.snap.enums().is_custom(&o.class)
                        && self
                            .snap
                            .enums()
                            .find_method(&o.class, a.attr.as_str())
                            .is_none() =>
                {
                    let attrs = o.attrs.quiet();
                    attrs
                        .iter()
                        .find(|(k, _)| k == a.attr.as_str())
                        .map(|(_, v)| v.clone())
                }
                _ => None,
            },
            _ => None,
        }
    }

    /// Builtins that read an iterable to its end at once.
    fn consumes_whole(&self, f: &Frame<'s>, func: &Expr) -> bool {
        match func {
            Expr::Name(n) => {
                let name = n.id.as_str();
                matches!(
                    name,
                    "list"
                        | "tuple"
                        | "set"
                        | "frozenset"
                        | "sorted"
                        | "sum"
                        | "min"
                        | "max"
                        | "dict"
                ) && !shadowed(f, name)
                    && self
                        .resolve_in(f, &[name])
                        .is_none_or(|full| full.starts_with("<builtin>"))
            }
            Expr::Attribute(a) => {
                a.attr.id.as_str() == "join" && matches!(a.value.as_ref(), Expr::StringLiteral(_))
            }
            _ => false,
        }
    }

    /// The call targets that can run at this call, of several the call
    /// graph gives: test doubles left out of product code (`FakeClient.get`
    /// beside `Client.get`), callbacks tied to a method of another name,
    /// the definition that is in effect of a function defined more than
    /// once (`if PY2: def f... else: def f...`, or simply redefined), and
    /// the Python 3 module of a compatibility import (`urlparse` beside
    /// `urllib.parse.urlparse`).
    /// Definitions of one name in the branches of one module-level `if`
    /// whose test reads only the environment or the platform (`if
    /// os.getenv("DEBUG"): def log(...)` / `else: def log(...)`): the one
    /// the import binds on Linux with those variables unset, and a note
    /// that says so.
    fn import_choice(&self, targets: &[String]) -> Option<(String, String)> {
        let mut stmt: Option<&ast::StmtIf> = None;
        let mut placed: Vec<(usize, &String)> = Vec::new();
        for x in targets {
            let (def, _, m) = self.snap.function(x)?;
            let s = m.ast.body.iter().find_map(|st| match st {
                Stmt::If(s) if s.range.contains_range(def.range) => Some(s),
                _ => None,
            })?;
            if stmt.is_some_and(|prev| !std::ptr::eq(prev, s)) {
                return None;
            }
            stmt = Some(s);
            let direct = |body: &[Stmt]| {
                body.iter()
                    .any(|st| matches!(st, Stmt::FunctionDef(d) if std::ptr::eq(d, def)))
            };
            let clause = if direct(&s.body) {
                0
            } else {
                1 + s.elif_else_clauses.iter().position(|c| direct(&c.body))?
            };
            placed.push((clause, x));
        }
        let s = stmt?;
        let taken = if super::import_env_truth(&s.test)? {
            0
        } else {
            let mut taken = None;
            for (i, c) in s.elif_else_clauses.iter().enumerate() {
                let runs = match &c.test {
                    None => true,
                    Some(t) => super::import_env_truth(t)?,
                };
                if runs {
                    taken = Some(i + 1);
                    break;
                }
            }
            taken?
        };
        let (_, one) = placed.iter().find(|(c, _)| *c == taken)?;
        let note = format!(
            "{} is defined in the branches of an `if` that reads the environment or the platform at import: the definition for Linux with those environment variables unset is called",
            target_name(one)
        );
        Some(((*one).clone(), note))
    }

    fn narrow_targets(
        &self,
        f: &Frame<'s>,
        call: &ast::ExprCall,
        targets: Vec<String>,
    ) -> Vec<String> {
        let mut t = targets;
        let keep = |t: &mut Vec<String>, pred: &dyn Fn(&str) -> bool| {
            let kept: Vec<String> = t.iter().filter(|x| pred(x)).cloned().collect();
            if !kept.is_empty() && kept.len() < t.len() {
                *t = kept;
            }
        };
        let module_of = |symbol: &str| -> Option<String> {
            self.snap.module_of(symbol).map(str::to_owned).or_else(|| {
                let parts: Vec<&str> = symbol.split('.').collect();
                (1..parts.len())
                    .rev()
                    .map(|n| parts[..n].join("."))
                    .find(|m| self.snap.enums().modules.contains(m))
            })
        };
        if !super::enums::not_imported_by_product(&f.module_name) {
            keep(&mut t, &|x| {
                module_of(x).is_none_or(|m| !super::enums::not_imported_by_product(&m))
            });
        }
        if let Expr::Attribute(a) = call.func.as_ref() {
            let method = a.attr.as_str();
            keep(&mut t, &|x| target_name(x) == method);
        }
        // One function defined several times (`f`, `f#2`): the definition
        // that runs last at import.
        let base = |x: &str| x.rsplit_once('#').map_or(x, |(b, _)| b).to_owned();
        // A definition inside a statement the import may or may not run
        // (`if HAS_NUMPY:`, `try:`) leaves the question open.
        if t.len() > 1 && t.iter().all(|x| base(x) == base(&t[0])) {
            let mut effective: Vec<(u32, &String)> = Vec::new();
            let mut open = false;
            for x in &t {
                let Some((def, _, m)) = self.snap.function(x) else {
                    open = true;
                    break;
                };
                let body = super::effective_body(&m.ast.body);
                if body
                    .iter()
                    .any(|s| matches!(s, Stmt::FunctionDef(d) if std::ptr::eq(d, def)))
                {
                    effective.push((u32::from(def.range.start()), x));
                } else if body.iter().any(|s| {
                    !matches!(s, Stmt::FunctionDef(_) | Stmt::ClassDef(_))
                        && s.range().contains_range(def.range)
                }) {
                    open = true;
                }
            }
            if !open && let Some((_, x)) = effective.iter().max_by_key(|(at, _)| *at) {
                return vec![(*x).clone()];
            }
        }
        // Names outside the analyzed code, one of them in a Python 3
        // standard-library module.
        if t.iter()
            .all(|x| self.snap.function(x).is_none() && !x.starts_with("<builtin>."))
        {
            keep(&mut t, &|x| {
                x.contains('.')
                    && super::stdlib_names::STDLIB_MODULES
                        .contains(&x.split('.').next().unwrap_or_default())
            });
        }
        t
    }

    /// The result of a call with several possible targets, when each is a
    /// function of the analyzed code that changes neither its arguments
    /// nor module state, and all give the same value for these arguments
    /// without calling outside code. `None` when they do not.
    fn agreeing_targets(
        &mut self,
        targets: &[String],
        args: &[Val],
        kwargs: &[(String, Val)],
        depth: usize,
    ) -> R<Option<Value>> {
        const MAX_TARGETS: usize = 8;
        if targets.len() > MAX_TARGETS
            || args.iter().any(Option::is_none)
            || kwargs.iter().any(|(_, v)| v.is_none())
        {
            return Ok(None);
        }
        for t in targets {
            let plain = self.snap.function(t).is_some()
                && (!self.snap.is_method(t)
                    || t.rsplit_once('.').is_some_and(|(owner, name)| {
                        self.snap
                            .enums()
                            .record_def(owner)
                            .and_then(|r| r.methods.get(name))
                            .is_some_and(|k| k == "staticmethod")
                    }));
            if !plain
                || self.stubs.contains_key(t)
                || self.mutation.mutated_any(self.snap, t) != Some(false)
            {
                return Ok(None);
            }
        }
        let (logged, stubbed, reason) = (
            self.external_log.len(),
            self.stub_calls.len(),
            self.reason.clone(),
        );
        let mut agreed: Option<Value> = None;
        for t in targets {
            let a = args
                .iter()
                .map(|v| v.as_ref().map(Value::deep_copy))
                .collect();
            let k = kwargs
                .iter()
                .map(|(n, v)| (n.clone(), v.as_ref().map(Value::deep_copy)))
                .collect();
            let v = match self.invoke(t, Binding::Call { args: a, kwargs: k }, depth + 1) {
                Ok(Some(v)) => v,
                Ok(None) | Err(Abort::Raise { .. }) => {
                    self.reason = reason;
                    return Ok(None);
                }
                Err(e) => return Err(e),
            };
            if self.external_log.len() != logged
                || self.stub_calls.len() != stubbed
                || agreed.as_ref().is_some_and(|w| !w.same(&v))
            {
                self.reason = reason;
                return Ok(None);
            }
            agreed.get_or_insert(v);
        }
        Ok(agreed)
    }

    fn call_inner(
        &mut self,
        f: &mut Frame<'s>,
        id: &str,
        call: &ast::ExprCall,
        depth: usize,
    ) -> R<Val> {
        // `sys.exc_info()`: the exception this frame's `except` block handles.
        if call.arguments.is_empty()
            && dotted(&call.func)
                .filter(|p| !shadowed(f, p[0]))
                .and_then(|p| self.resolve_in(f, &p))
                .as_deref()
                == Some("sys.exc_info")
        {
            return Ok(match f.handling.clone() {
                Some((exc, msg)) => {
                    let short = exc.rsplit('.').next().unwrap_or(&exc).to_owned();
                    let ty = if is_known_exception(&short) || self.snap.enums().records.contains_key(&exc) {
                        Some(Value::Class(exc.as_str().into()))
                    } else {
                        None
                    };
                    match (ty, self.exception_value(&exc, &msg)) {
                        (Some(ty), Some(v)) => Some(Value::tuple(vec![ty, v, value::plain_object("traceback")])),
                        _ => self.unknown("sys.exc_info() of this exception is outside the simulation subset"),
                    }
                }
                // The entry is not called from an `except` block.
                None if depth == 0 => Some(Value::tuple(vec![Value::None, Value::None, Value::None])),
                None => self.unknown(
                    "sys.exc_info() outside an except block reads the caller's exception, which is not modeled",
                ),
            });
        }
        // The `six` compatibility package on Python 3.
        if let Some(func) = dotted(&call.func)
            .filter(|p| !shadowed(f, p[0]))
            .and_then(|p| self.resolve_in(f, &p))
            .and_then(|full| full.strip_prefix("six.").map(str::to_owned))
            .filter(|_| !self.snap.enums().modules.contains("six"))
            && SIX_CALLS.contains(&func.as_str())
        {
            let mut args = Vec::new();
            for a in call.arguments.args.iter() {
                if matches!(a, Expr::Starred(_)) {
                    return Ok(self.unknown("six with *args is outside the simulation subset"));
                }
                match self.eval(f, a, depth)? {
                    Some(v) => args.push(v),
                    None => return Ok(None),
                }
            }
            let mut kwargs = Vec::new();
            for k in call.arguments.keywords.iter() {
                let Some(name) = &k.arg else {
                    return Ok(self.unknown("six with **kwargs is outside the simulation subset"));
                };
                match self.eval(f, &k.value, depth)? {
                    Some(v) => kwargs.push((name.id.to_string(), v)),
                    None => return Ok(None),
                }
            }
            return self.six_call(&func, args, kwargs);
        }
        // Python evaluates the callee expression, then arguments left to right.
        // `Color(value)`: look up an Enum member by value.
        let enum_class = dotted(&call.func)
            .filter(|p| !shadowed(f, p[0]))
            .and_then(|p| self.resolve_in(f, &p))
            .filter(|full| self.snap.enums().classes.contains_key(full));
        let record_class = dotted(&call.func)
            .filter(|p| !shadowed(f, p[0]))
            .and_then(|p| self.resolve_in(f, &p))
            .filter(|full| self.snap.enums().records.contains_key(full));
        let stdlib_call = dotted(&call.func)
            .filter(|p| !shadowed(f, p[0]))
            .and_then(|p| self.resolve_in(f, &p))
            .filter(|full| {
                STDLIB_CALLS.contains(&full.as_str())
                    || CLOCK_CALLS.contains(&full.as_str())
                    || MATH_CALLS.contains(&full.as_str())
                    || OPERATOR_CALLS.contains(&full.as_str())
                    || PURE_STDLIB_CALLS.contains(&full.as_str())
                    || COLLECTION_CALLS.contains(&full.as_str())
                    || RE_CALLS.contains(&full.as_str())
            });
        // A callee that is a value: a local holding a function or class,
        // or an expression such as `make()(x)`.
        // A module-level name bound to a value, not a `def` or a class
        // (`bbrepr = recursive_repr()(_BBRepr().repr)`, `QUOTER = Quoter()`):
        // called as the value it holds when the call graph has no single
        // target for it, or only a method (called without its object).
        let module_value = match call.func.as_ref() {
            Expr::Name(n) if !shadowed(f, n.id.as_str()) => self
                .resolve_in(f, &[n.id.as_str()])
                .filter(|full| {
                    let e = self.snap.enums();
                    (e.module_exprs.contains_key(full) || e.module_objects.contains_key(full))
                        && self.snap.function(full).is_none()
                        && e.record_def(full).is_none()
                        && self.snap.call_targets(id).is_none_or(|t| {
                            t.len() != 1 || t.iter().any(|t| self.snap.is_method(t))
                        })
                })
                .is_some(),
            _ => false,
        };
        let callee_value = match call.func.as_ref() {
            Expr::Name(_) if module_value => Some(self.eval(f, &call.func, depth)?),
            Expr::Name(n) if shadowed(f, n.id.as_str()) => Some(self.eval(f, &call.func, depth)?),
            Expr::Call(_) | Expr::Subscript(_) => Some(self.eval(f, &call.func, depth)?),
            _ => None,
        };
        if let Some(None) = callee_value {
            return Ok(None);
        }
        if matches!(call.func.as_ref(), Expr::Name(n) if n.id.as_str() == "isinstance" && !f.env.contains_key("isinstance"))
            && let Some(r) = self.isinstance(f, call, depth)?
        {
            return Ok(r);
        }
        let mut receiver = None;
        // `super().method(...)` (or `super(Class, self)`): dispatched below
        // once the arguments are evaluated.
        let super_method = match call.func.as_ref() {
            Expr::Attribute(a)
                if matches!(a.value.as_ref(), Expr::Call(c)
                    if matches!(c.func.as_ref(), Expr::Name(n) if n.id.as_str() == "super" && !shadowed(f, "super"))
                        && c.arguments.keywords.is_empty()
                        && c.arguments.args.len() <= 2) =>
            {
                Some(a.attr.id.to_string())
            }
            _ => None,
        };
        if super_method.is_none()
            && enum_class.is_none()
            && record_class.is_none()
            && stdlib_call.is_none()
            && let Expr::Attribute(a) = call.func.as_ref()
        {
            // `os.path.exists(p)`: the receiver is a standard-library module,
            // which the call names itself when it is not modeled.
            let first = self.first_cause.clone();
            let value = self.eval(f, &a.value, depth)?;
            if value.is_none()
                && dotted(&a.value)
                    .filter(|p| !shadowed(f, p[0]))
                    .and_then(|p| self.resolve_in(f, &p))
                    .is_some_and(|full| is_stdlib_path(self.snap, &full))
            {
                self.first_cause = first;
            }
            receiver = Some((value, a.attr.id.to_string()));
        }
        if let [_, value_expr] = &*call.arguments.args
            && dotted(&call.func)
                .filter(|p| !shadowed(f, p[0]))
                .and_then(|p| self.resolve_in(f, &p))
                .as_deref()
                == Some("typing.cast")
        {
            return self.eval(f, value_expr, depth);
        }
        // `next(x for x in xs if p(x))`, `next((...), default)`: the first
        // item, read lazily.
        if let [Expr::Generator(g), rest @ ..] = &*call.arguments.args
            && rest.len() <= 1
            && call.arguments.keywords.is_empty()
            && receiver.is_none()
            && matches!(self.snap.call_targets(id).map(Vec::as_slice), Some([t]) if t == "<builtin>.next")
            && !self.stubs.contains_key("<builtin>.next")
        {
            let mut acc = Vec::new();
            return match self.comprehension(
                f,
                &g.generators,
                0,
                &CompKind::First(&g.elt),
                &mut acc,
                depth,
            )? {
                CompEnd::Decided(_) => Ok(acc.pop().map(|(_, v)| v)),
                CompEnd::Done => match rest.first() {
                    Some(default) => self.eval(f, default, depth),
                    None => Err(Abort::Raise {
                        exc: "StopIteration".into(),
                        msg: String::new(),
                    }),
                },
                CompEnd::Unknown(r) => Ok(self.unknown(r)),
            };
        }
        // A generator expression as the only argument of a builtin that
        // consumes it (any/all lazily, the others fully).
        if let [Expr::Generator(g)] = &*call.arguments.args
            && call.arguments.keywords.is_empty()
            && !matches!(
                self.snap.call_targets(id).map(Vec::as_slice),
                Some([t]) if matches!(t.as_str(), "<builtin>.dict" | "<builtin>.set" | "<builtin>.frozenset" | "<builtin>.enumerate")
            )
        {
            let builtin = match (&receiver, self.snap.call_targets(id).map(Vec::as_slice)) {
                (Some((Some(obj), m)), _) if m == "join" && as_str(obj).is_some() => {
                    Some("join".to_owned())
                }
                (None, Some([t])) => t.strip_prefix("<builtin>.").map(str::to_owned),
                _ => None,
            };
            match builtin.as_deref() {
                Some(name @ ("any" | "all"))
                    if !self.stubs.contains_key(&format!("<builtin>.{name}")) =>
                {
                    let mut acc = Vec::new();
                    let all = name == "all";
                    return match self.comprehension(
                        f,
                        &g.generators,
                        0,
                        &CompKind::AnyAll(&g.elt, all),
                        &mut acc,
                        depth,
                    )? {
                        CompEnd::Done => Ok(Some(Value::Bool(all))),
                        CompEnd::Decided(b) => Ok(Some(Value::Bool(b))),
                        CompEnd::Unknown(r) => Ok(self.unknown(r)),
                    };
                }
                Some(name @ ("sum" | "min" | "max" | "sorted" | "list" | "tuple" | "join")) => {
                    let unordered = matches!(name, "min" | "max" | "sorted");
                    let Some(items) = self.generator_items(f, g, depth, unordered)? else {
                        return Ok(None);
                    };
                    return self.consume(builtin.as_deref().unwrap_or_default(), &receiver, items);
                }
                // Another consumer: read ahead as a value below.
                _ => self.read_ahead = Some(g.range()),
            }
        }
        // A generator expression as the first argument of a builtin that
        // consumes it fully, with other arguments (`max(gen, default=0)`,
        // `sorted(gen, key=f)`, `dict(gen)`): materialized as a list.
        let mut materialized = None;
        if let Some(Expr::Generator(g)) = call.arguments.args.first()
            && receiver.is_none()
            && let Some([t]) = self.snap.call_targets(id).map(Vec::as_slice)
            && let Some(name) = t.strip_prefix("<builtin>.")
            && matches!(
                name,
                "sum"
                    | "min"
                    | "max"
                    | "sorted"
                    | "list"
                    | "tuple"
                    | "dict"
                    | "set"
                    | "frozenset"
                    | "enumerate"
            )
            && !self.stubs.contains_key(t)
        {
            let unordered = matches!(name, "min" | "max" | "sorted" | "set" | "frozenset");
            let Some(items) = self.generator_items(f, g, depth, unordered)? else {
                return Ok(None);
            };
            materialized = Some(Value::list(items));
        }
        let mut args = Vec::new();
        for (i, a) in call.arguments.args.iter().enumerate() {
            if i == 0
                && let Some(v) = materialized.take()
            {
                args.push(Some(v));
                continue;
            }
            if let Expr::Starred(st) = a {
                // f(*items): the items become positional arguments.
                let Some(it) = self.eval(f, &st.value, depth)? else {
                    return Ok(None);
                };
                // A value from outside the analyzed code makes a number of
                // arguments not known here: iteration follows it with at
                // most one item, too few for `zip(*np.where(m))`. `zip`
                // over it is another value from outside.
                if let Value::Object(o) = &it
                    && value::is_external(&o.class)
                {
                    let label = value::placeholder_label(&o.class).to_owned();
                    if call.arguments.args.len() == 1
                        && call.arguments.keywords.is_empty()
                        && receiver.is_none()
                        && matches!(
                            self.snap.call_targets(id).map(Vec::as_slice),
                            Some([t]) if t == "<builtin>.zip"
                        )
                        && !self.stubs.contains_key("<builtin>.zip")
                    {
                        return Ok(self.external(&format!("zip(*{label})")));
                    }
                    return Ok(self.unknown(format!(
                        "the number of arguments unpacked from a value from outside the analyzed code ({label}) is not known"
                    )));
                }
                match self.iterate(&it) {
                    Ok(items) => args.extend(items.into_iter().map(Some)),
                    Err(e) => return self.flow(e),
                }
                continue;
            }
            args.push(self.eval(f, a, depth)?);
        }
        let mut kwargs = Vec::new();
        for k in call.arguments.keywords.iter() {
            let Some(name) = &k.arg else {
                // f(**mapping): str keys become keyword arguments.
                let Some(m) = self.eval(f, &k.value, depth)? else {
                    return Ok(None);
                };
                let Value::Dict(d) = &m else {
                    return Err(Abort::Raise {
                        exc: "TypeError".into(),
                        msg: format!("argument after ** must be a mapping, not {}", m.type_name()),
                    });
                };
                for (key, v) in d.borrow().iter() {
                    let Some(key) = as_str(key) else {
                        return Err(Abort::Raise {
                            exc: "TypeError".into(),
                            msg: "keywords must be strings".into(),
                        });
                    };
                    if kwargs.iter().any(|(n, _): &(String, Val)| n == key) {
                        return Err(Abort::Raise {
                            exc: "TypeError".into(),
                            msg: format!("got multiple values for keyword argument '{key}'"),
                        });
                    }
                    kwargs.push((key.to_owned(), Some(v.clone())));
                }
                continue;
            };
            kwargs.push((name.id.to_string(), self.eval(f, &k.value, depth)?));
        }
        if let Some(Some(fv)) = callee_value {
            return self.call_value(&fv, args, kwargs, depth);
        }
        if let Some(class) = record_class {
            return self.construct(&class, args, kwargs, depth);
        }
        if let Some(method) = &super_method {
            return self.call_super(f, method, args, kwargs, depth);
        }
        // `token_module.add_token(t)` with a module held in a variable.
        if let Some((Some(Value::Module(m)), method)) = &receiver
            && dotted(&call.func)
                .filter(|p| !shadowed(f, p[0]))
                .and_then(|p| self.resolve_in(f, &p))
                .is_none()
        {
            let full = format!("{m}.{method}");
            return match self.symbol_value(&full, true, depth)? {
                Some(Some(v)) => self.call_value(&v, args, kwargs, depth),
                Some(None) => Ok(None),
                None => Ok(self.unknown(format!(
                    "attribute .{method} of module {m} is outside the simulation subset"
                ))),
            };
        }
        if let Some((Some(cv @ (Value::Class(_) | Value::Func(_))), method)) = &receiver {
            // `cls.create(...)`, `Version.parse(...)`, `func.attr(...)`.
            if let Value::Func(fv) = cv {
                if fv.attrs_unknown() {
                    return Ok(self.unknown(FUNC_ATTRS_WHY));
                }
                if let Some(callee) = fv.attr(method) {
                    return self.call_value(&callee, args, kwargs, depth);
                }
            }
            if let Value::Class(c) = cv {
                let found = self
                    .snap
                    .enums()
                    .find_method(c, method)
                    .map(|(s, k)| (s, k.to_owned()));
                if let Some((symbol, kind)) = found {
                    let mut all = Vec::new();
                    if kind == "classmethod" {
                        all.push(Some(cv.clone()));
                    }
                    all.extend(args);
                    return self.invoke(&symbol, Binding::Call { args: all, kwargs }, depth + 1);
                }
            }
            // bytes.fromhex(s).
            if matches!(&cv, Value::Class(c) if &**c == "bytes")
                && method == "fromhex"
                && kwargs.is_empty()
                && args.len() == 1
            {
                return match &args[0] {
                    None => Ok(None),
                    Some(Value::Str(s)) => self.flow(super::bytes::fromhex(s)),
                    Some(other) => Err(Abort::Raise {
                        exc: "TypeError".into(),
                        msg: format!("fromhex() argument must be str, not {}", other.type_name()),
                    }),
                };
            }
            // dict.fromkeys(iterable[, value]).
            if matches!(&cv, Value::Class(c) if &**c == "dict")
                && method == "fromkeys"
                && kwargs.is_empty()
                && (1..=2).contains(&args.len())
            {
                if args.iter().any(Option::is_none) {
                    return Ok(None);
                }
                let known: Vec<Value> = args.into_iter().flatten().collect();
                let keys = match self.iterate(&known[0]) {
                    Ok(keys) => keys,
                    Err(e) => return self.flow(e),
                };
                let fill = known.get(1).cloned().unwrap_or(Value::None);
                let out = Value::dict(Vec::new());
                let Value::Dict(cell) = &out else {
                    unreachable!()
                };
                for k in keys {
                    self.dict_store(cell, k, fill.clone())?;
                }
                return Ok(Some(out));
            }
            // `Path.home()`, `Path.cwd()`: a method of a standard-library
            // class gives a value from outside, like a call of the library.
            if let Value::Class(c) = cv
                && c.contains('.')
                && is_stdlib_path(self.snap, c)
                && !CLOCK_CALLS.contains(&format!("{c}.{method}").as_str())
                && !args
                    .iter()
                    .chain(kwargs.iter().map(|(_, v)| v))
                    .flatten()
                    .any(is_mutable_arg)
            {
                return Ok(self.external_call(&format!("{c}.{method}"), &args, &kwargs));
            }
            // A class method a class of the analyzed code inherits from a
            // base outside it (`EntityResponse.model_validate(data)` of a
            // pydantic model): a value from outside, as an inherited method
            // of an object is.
            if let Value::Class(c) = cv
                && let Some(base) = self.outside_base(c)
            {
                self.notes.insert(format!(
                    "a class method inherited from {base}, a base class outside the analyzed code, was called"
                ));
                return Ok(self.external_call(&format!("{c}.{method}"), &args, &kwargs));
            }
            return Ok(self.unknown(format!(
                "calling .{method} of {} is outside the simulation subset",
                cv.type_name()
            )));
        }
        let resolved_name = dotted(&call.func)
            .filter(|p| !shadowed(f, p[0]))
            .and_then(|p| self.resolve_in(f, &p));
        match resolved_name.as_deref() {
            Some("functools.partial") => {
                let mut it = args.into_iter();
                return match it.next().flatten() {
                    Some(Value::Func(func)) => {
                        let mut nf = value::FuncVal {
                            symbol: func.symbol.clone(),
                            captured: func.captured.clone(),
                            bound: func.bound.clone(),
                            raw: func.raw,
                            lambda: func.lambda.clone(),
                            partial: func.partial.clone(),
                            partial_kwargs: func.partial_kwargs.clone(),
                            attrs: Default::default(),
                        };
                        nf.partial.extend(it);
                        nf.partial_kwargs.extend(kwargs);
                        Ok(Some(Value::Func(std::rc::Rc::new(nf))))
                    }
                    _ => Ok(self.unknown(
                        "functools.partial of this callable is outside the simulation subset",
                    )),
                };
            }
            Some("operator.index") => {
                return match args.as_slice() {
                    [Some(v @ (Value::Int(_) | Value::BigInt(_)))] => Ok(Some(v.clone())),
                    [Some(Value::Bool(b))] => Ok(Some(Value::Int(*b as i64))),
                    [Some(other)] => Err(Abort::Raise {
                        exc: "TypeError".into(),
                        msg: format!(
                            "'{}' object cannot be interpreted as an integer",
                            other.type_name()
                        ),
                    }),
                    _ => Ok(None),
                };
            }
            _ => {}
        }
        // Objects of the standard library that only matter for side effects
        // the simulation does not model: loggers, locks, warning filters.
        if let Some(r) = self.io_buffer_call(resolved_name.as_deref(), &receiver, &args, &kwargs) {
            return r;
        }
        if let Some(r) = self.opaque_stdlib_call(resolved_name.as_deref(), &receiver, &args) {
            return Ok(r);
        }
        if let Some(name) = resolved_name
            .as_ref()
            .filter(|full| NOOP_CALLS.contains(&full.as_str()))
        {
            self.notes
                .insert(format!("{name}() calls are not modeled; they return None"));
            return Ok(Some(Value::None));
        }
        if let Some(name) = stdlib_call {
            if CLOCK_CALLS.contains(&name.as_str()) {
                return match self.stubs.get(&name) {
                    Some(v) => {
                        self.stub_used(StubCall {
                            callsite: id.to_owned(),
                            callee: name.clone(),
                            args: Vec::new(),
                        });
                        Ok(Some(v.deep_copy()))
                    }
                    None => Ok(self.unknown(format!(
                        "{name}() reads the clock; stub {name} to supply a value"
                    ))),
                };
            }
            if args.iter().any(Option::is_none) || kwargs.iter().any(|(_, v)| v.is_none()) {
                return Ok(None);
            }
            let args: Vec<Value> = args.into_iter().flatten().collect();
            // `os.path.join(path, "x")`: a path whose text is known is
            // that text there.
            let args: Vec<Value> = if name.starts_with("os.path.")
                || name.starts_with("posixpath.")
                || name == "os.fspath"
            {
                args.into_iter()
                    .map(|a| match self.path_text(&a) {
                        Some(t) => Value::str(&t),
                        None => a,
                    })
                    .collect()
            } else {
                args
            };
            // Paths and escapes of text from outside the analyzed code: a
            // value named by the call, like the text of such values.
            let outside = |v: &Value| matches!(v, Value::Object(o) if value::is_external(&o.class));
            if TEXT_CALLS.contains(&name.as_str())
                && kwargs.is_empty()
                && args.iter().any(outside)
                && args.iter().all(|a| outside(a) || as_str(a).is_some())
            {
                return Ok(self.external_text(&name, args));
            }
            // `os.path.abspath(p)`: a relative path joins the working
            // directory, a stub Explore varies (`os.getcwd`).
            if matches!(name.as_str(), "os.path.abspath" | "posixpath.abspath") {
                let ([Value::Str(p)], true) = (args.as_slice(), kwargs.is_empty()) else {
                    return Ok(self.unknown(format!(
                        "{name}() with these arguments is outside the simulation subset"
                    )));
                };
                let path = if p.starts_with('/') {
                    p.to_string()
                } else {
                    let cwd = match self.stubs.get("os.getcwd") {
                        Some(Value::Str(c)) => c.to_string(),
                        _ => {
                            return Ok(self.unknown(
                                "os.path.abspath of a relative path reads the working directory; stub os.getcwd to supply a value",
                            ));
                        }
                    };
                    self.stub_used(StubCall {
                        callsite: id.to_owned(),
                        callee: "os.getcwd".into(),
                        args: Vec::new(),
                    });
                    format!("{cwd}/{p}")
                };
                return stdlib::posix_path("normpath", &[Value::str(&path)]).map(Some);
            }
            if OPERATOR_CALLS.contains(&name.as_str()) {
                if !kwargs.is_empty() {
                    return Ok(self.unknown(format!(
                        "keyword arguments to {name}() are outside the subset"
                    )));
                }
                return self.builtin_known(&name, args, depth);
            }
            let kwargs: Vec<(String, Value)> = kwargs
                .into_iter()
                .map(|(k, v)| (k, v.unwrap_or(Value::None)))
                .collect();
            if RE_CALLS.contains(&name.as_str()) {
                return self.re_call(&name, args, kwargs, depth);
            }
            // A URL from outside the analyzed code: its parts are values
            // from outside too.
            if stdlib::URL_CALLS.contains(&name.as_str())
                && args
                    .iter()
                    .chain(kwargs.iter().map(|(_, v)| v))
                    .any(stdlib::url_arg_outside)
            {
                let args: Vec<Val> = args.into_iter().map(Some).collect();
                let kwargs: Vec<(String, Val)> =
                    kwargs.into_iter().map(|(k, v)| (k, Some(v))).collect();
                return Ok(self.external_call(&name, &args, &kwargs));
            }
            if PURE_STDLIB_CALLS.contains(&name.as_str()) {
                return self.pure_stdlib_call(&name, args, kwargs, depth);
            }
            if COLLECTION_CALLS.contains(&name.as_str()) {
                return self.collection_construct(&name, args, kwargs, depth);
            }
            // A date read from text outside the analyzed code: a value
            // named by the call.
            if name.ends_with(".fromisoformat") && args.iter().any(outside) {
                let args: Vec<Val> = args.into_iter().map(Some).collect();
                let kwargs: Vec<(String, Val)> =
                    kwargs.into_iter().map(|(k, v)| (k, Some(v))).collect();
                return Ok(self.external_call(&name, &args, &kwargs));
            }
            return self.flow(stdlib_construct(&name, &args, &kwargs));
        }
        if let Some((
            Some(
                obj @ (Value::Decimal(_)
                | Value::Date(_)
                | Value::DateTime(_)
                | Value::TimeDelta(_)),
            ),
            method,
        )) = &receiver
        {
            if args.iter().any(Option::is_none) || kwargs.iter().any(|(_, v)| v.is_none()) {
                return Ok(None);
            }
            // `dt.astimezone()` uses the time zone of the machine the code
            // runs on, `dt.astimezone(tz)` the time zone database: a value
            // from outside, named by how it was made.
            if let (Value::DateTime(_), "astimezone") = (obj, method.as_str()) {
                let mut all = vec![Some(obj.clone())];
                all.extend(args);
                return Ok(self.external_call("datetime.astimezone", &all, &kwargs));
            }
            let args: Vec<Value> = args.into_iter().flatten().collect();
            let kwargs: Vec<(String, Value)> = kwargs
                .into_iter()
                .map(|(k, v)| (k, v.unwrap_or(Value::None)))
                .collect();
            return self.flow(special_method(obj, method, &args, &kwargs));
        }
        if let Some((Some(obj @ (Value::Pattern(_) | Value::Match(_))), method)) = &receiver {
            if args.iter().any(Option::is_none) || kwargs.iter().any(|(_, v)| v.is_none()) {
                return Ok(None);
            }
            let args: Vec<Value> = args.into_iter().flatten().collect();
            let kwargs: Vec<(String, Value)> = kwargs
                .into_iter()
                .map(|(k, v)| (k, v.unwrap_or(Value::None)))
                .collect();
            return match obj {
                Value::Pattern(r) => self.pattern_method(r, method, args, kwargs, depth),
                Value::Match(m) => self.match_method(m, method, args, kwargs),
                _ => unreachable!(),
            };
        }
        // A method of a value from outside the analyzed code that has a stub
        // or a model under its statically resolved name is handled below.
        // So is one the call graph resolved into the analyzed code: that
        // method is not outside code, whatever the receiver is.
        // A value one outside call made from plain data is not an object
        // of the analyzed code: the call graph's guess is not what runs.
        // A target of the analyzed code with another name than the method
        // is a callback the call graph tied to it (`Process(target=work)`,
        // then `proc.start()`): not what this call runs.
        let modeled = |me: &Self, o: &value::Object, method: &str| {
            me.snap.call_targets(id).is_some_and(|targets| {
                !targets.is_empty()
                    && ((targets
                        .iter()
                        .any(|t| me.snap.function(t).is_some() && target_name(t) == method)
                        && !made_outside(o))
                        || targets.iter().all(|t| {
                            me.stubs.contains_key(t)
                                || gettext_kind(t).is_some()
                                || t.strip_prefix("logging.Logger.")
                                    .is_some_and(|m| LOGGER_NOOPS.contains(&m))
                        }))
            })
        };
        if let Some((Some(Value::Object(o)), method)) = &receiver
            && !(value::is_placeholder(&o.class)
                && o.get(method).is_none()
                && modeled(self, o, method))
        {
            if let Some(why) = o.unknown_reason(method) {
                return Ok(self.unknown_attr(method, &why));
            }
            if o.get(method).is_none()
                && let Some(base) = self.outside_init_shadows(o, method)
            {
                return Ok(self.unknown(outside_init_set(method, &base)));
            }
            let found = self
                .snap
                .enums()
                .find_method(&o.class, method)
                .map(|(s, k)| (s, k.to_owned()));
            // An instance attribute hides a method of the class (methods are
            // non-data descriptors); a property does not.
            if let Some(v) = o.get(method)
                && found.as_ref().is_none_or(|(_, k)| k != "property")
            {
                return self.call_value(&v, args, kwargs, depth);
            }
            if let Some((symbol, _)) = &found
                && let Some(v) = self.stubs.get(symbol)
            {
                let mut all_args = args.clone();
                all_args.extend(kwargs.iter().map(|(_, v)| v.clone()));
                self.stub_used(StubCall {
                    callsite: id.to_owned(),
                    callee: symbol.clone(),
                    args: all_args,
                });
                return Ok(Some(v.deep_copy()));
            }
            return match found {
                Some((symbol, kind)) if kind.is_empty() || kind == "decorated" => {
                    let mut all = vec![Some(Value::Object(o.clone()))];
                    all.extend(args);
                    self.invoke(&symbol, Binding::Call { args: all, kwargs }, depth + 1)
                }
                Some((symbol, kind)) if kind == "classmethod" => {
                    let mut all = vec![Some(Value::Class(o.class.as_str().into()))];
                    all.extend(args);
                    self.invoke(&symbol, Binding::Call { args: all, kwargs }, depth + 1)
                }
                Some((symbol, kind)) if kind == "staticmethod" => {
                    self.invoke(&symbol, Binding::Call { args, kwargs }, depth + 1)
                }
                Some((_, kind)) => Ok(self.unknown(format!(
                    "calling a {kind} method is outside the simulation subset"
                ))),
                None => match o.get(method) {
                    Some(v @ (Value::Func(_) | Value::Class(_))) => {
                        self.call_value(&v, args, kwargs, depth)
                    }
                    // An attribute holding a callable object, or a value
                    // that cannot be called.
                    Some(v) => self.call_value(&v, args, kwargs, depth),
                    // `loop.run_in_executor(executor, func, *args)` of the
                    // event loop: `func(*args)` runs when awaited.
                    None if method == "run_in_executor"
                        && ["asyncio.get_event_loop()", "asyncio.get_running_loop()"]
                            .iter()
                            .any(|l| value::placeholder_label(&o.class).starts_with(l))
                        && kwargs.is_empty()
                        && let [Some(_), rest @ ..] = args.as_slice()
                        && let Some(r) = thread_call("asyncio.to_thread", rest, &[]) =>
                    {
                        Ok(Some(r))
                    }
                    // A method of `str` that makes a `str` of outside
                    // text: text again, the same for the same arguments.
                    None if value::is_external_text(&Value::Object(o.clone()))
                        && kwargs.is_empty()
                        && TEXT_METHODS.contains(&method.as_str())
                        && args.iter().all(|a| {
                            matches!(a, Some(Value::Str(_) | Value::Int(_) | Value::None))
                                || a.as_ref().is_some_and(value::is_external_text)
                        }) =>
                    {
                        let shown = format!("{}.{method}", value::placeholder_label(&o.class));
                        let named = format!("{}.{method}", value::question_label(o));
                        let pieces = args.iter().flatten().cloned().collect();
                        Ok(self.external_text_as(&shown, &named, pieces))
                    }
                    None if value::is_placeholder(&o.class)
                        && let Some(r) = self.path_method(o, method, &args, &kwargs) =>
                    {
                        r
                    }
                    None if value::is_placeholder(&o.class) => {
                        // The names a stub can replace this call under.
                        for t in self.snap.call_targets(id).cloned().unwrap_or_default() {
                            if !self.external_origins.contains(&t) {
                                self.external_origins.push(t);
                            }
                        }
                        Ok(self.external_on(o, &format!(".{method}"), &args, &kwargs))
                    }
                    None if self.snap.enums().class_binds(&o.class, method) => {
                        Ok(self.unknown(format!(
                            "class attribute .{method} of {} is not a known constant",
                            o.class_name()
                        )))
                    }
                    None if stdlib::is_url_result(&o.class) && method == "geturl" => {
                        if !args.is_empty() || !kwargs.is_empty() {
                            return Err(Abort::Raise {
                                exc: "TypeError".into(),
                                msg: format!(
                                    "{}.geturl() takes 1 positional argument but {} were given",
                                    o.class_name(),
                                    args.len() + 1
                                ),
                            });
                        }
                        Ok(match stdlib::url_result_geturl(o) {
                            Some(u) => Some(u),
                            None => self.unknown(
                                "geturl() of a URL whose parts are not str values is outside the simulation subset",
                            ),
                        })
                    }
                    None if o.kind == value::ObjectKind::NamedTuple
                        && matches!(method.as_str(), "_replace" | "_asdict") =>
                    {
                        if !args.is_empty() || (method == "_asdict" && !kwargs.is_empty()) {
                            return Err(Abort::Raise {
                                exc: "TypeError".into(),
                                msg: format!(
                                    "{}.{method}() takes {} positional argument{} but {} were given",
                                    o.class_name(),
                                    1,
                                    "",
                                    args.len() + 1
                                ),
                            });
                        }
                        let attrs = o.attrs.borrow().clone();
                        if method == "_asdict" {
                            return Ok(Some(Value::dict(
                                o.fields
                                    .iter()
                                    .filter_map(|n| {
                                        attrs
                                            .iter()
                                            .find(|(k, _)| k == n)
                                            .map(|(k, v)| (Value::str(k), v.clone()))
                                    })
                                    .collect(),
                            )));
                        }
                        let unexpected: Vec<String> = kwargs
                            .iter()
                            .filter(|(k, _)| !o.fields.contains(k))
                            .map(|(k, _)| format!("'{k}'"))
                            .collect();
                        if !unexpected.is_empty() {
                            return Err(Abort::Raise {
                                exc: "ValueError".into(),
                                msg: format!(
                                    "Got unexpected field names: [{}]",
                                    unexpected.join(", ")
                                ),
                            });
                        }
                        let mut new_attrs = attrs;
                        for (k, v) in kwargs {
                            let Some(v) = v else { return Ok(None) };
                            if let Some(slot) = new_attrs.iter_mut().find(|(n, _)| *n == k) {
                                slot.1 = v;
                            }
                        }
                        Ok(Some(Value::Object(std::rc::Rc::new(value::Object {
                            class: o.class.clone(),
                            kind: o.kind,
                            frozen: o.frozen,
                            eq: o.eq,
                            order: o.order,
                            fields: o.fields.clone(),
                            attrs: Tracked::new(new_attrs),
                            unresolved: o.unresolved,
                            unknown: std::cell::RefCell::new(o.unknown_list()),
                            custom: o.custom,
                        }))))
                    }
                    // What the class's `__getattr__` gives for the name.
                    None if !value::is_placeholder(&o.class)
                        && self
                            .snap
                            .enums()
                            .find_method(&o.class, "__getattr__")
                            .is_some() =>
                    {
                        match self.getattr_hook(o, method) {
                            Some(Ok(Some(v))) => self.call_value(&v, args, kwargs, depth),
                            Some(Err(e)) => Err(e),
                            _ => Ok(None),
                        }
                    }
                    // A method of a base class outside the analyzed code.
                    None if self.outside_base(&o.class).is_some() => {
                        match self.inherited_outside(o, method) {
                            Some(Value::Object(m)) => {
                                self.notes.insert(
                                    "calls outside the analyzed code are assumed not to change the objects passed to them".into(),
                                );
                                Ok(self.external_on(&m, "", &args, &kwargs))
                            }
                            _ => Ok(None),
                        }
                    }
                    None => Err(Abort::Raise {
                        exc: "AttributeError".into(),
                        msg: format!("'{}' object has no attribute '{method}'", o.class_name()),
                    }),
                },
            };
        }
        if let Some(class) = enum_class {
            if !kwargs.is_empty() || args.len() != 1 {
                return Ok(
                    self.unknown("Enum class calls other than Class(value) are outside the subset")
                );
            }
            let Some(v) = args[0].clone() else {
                return Ok(None);
            };
            return match self.snap.enums().by_value(&class, &v) {
                Ok(m) => Ok(Some(m)),
                Err(Some(msg)) => Err(Abort::Raise {
                    exc: "ValueError".into(),
                    msg,
                }),
                Err(None) => {
                    Ok(self.unknown(format!("member values of {class} are not all literals")))
                }
            };
        }
        if let Some((Some(Value::Str(fmt)), method)) = &receiver
            && method == "format"
        {
            if args.iter().any(Option::is_none) || kwargs.iter().any(|(_, v)| v.is_none()) {
                return Ok(None);
            }
            let args: Vec<Value> = args.iter().flatten().cloned().collect();
            let kwargs: Vec<(String, Value)> = kwargs
                .iter()
                .map(|(k, v)| (k.clone(), v.clone().unwrap_or(Value::None)))
                .collect();
            return self.str_format(fmt, &args, &kwargs);
        }
        if let Some((Some(obj @ Value::Tuple(items)), method)) = &receiver
            && matches!(method.as_str(), "count" | "index")
            && (args.len() == 1 || (method == "index" && args.len() <= 3))
            && kwargs.is_empty()
        {
            let _ = obj;
            if args.iter().any(Option::is_none) {
                return Ok(None);
            }
            let Some(x) = args[0].clone() else {
                return Ok(None);
            };
            // tuple.index(x, start, stop): bounds as in a slice.
            let len = items.len() as i64;
            let bound = |v: Option<&Val>, default: i64| -> Option<i64> {
                match v {
                    None => Some(default),
                    Some(Some(Value::Int(i))) => Some(if *i < 0 {
                        (i + len).max(0)
                    } else {
                        (*i).min(len)
                    }),
                    Some(Some(Value::Bool(b))) => Some((*b as i64).min(len)),
                    _ => None,
                }
            };
            let (Some(lo), Some(hi)) = (bound(args.get(1), 0), bound(args.get(2), len)) else {
                return Err(Abort::Raise {
                    exc: "TypeError".into(),
                    msg: "slice indices must be integers or have an __index__ method".into(),
                });
            };
            let mut n = 0;
            for (i, item) in items.iter().enumerate() {
                if (i as i64) < lo || (i as i64) >= hi {
                    continue;
                }
                let eq = match value::equals(item, &x) {
                    Ok(b) => b,
                    Err(e) => return self.flow(e),
                };
                if eq {
                    if method == "index" {
                        return Ok(Some(Value::Int(i as i64)));
                    }
                    n += 1;
                }
            }
            return if method == "index" {
                Err(Abort::Raise {
                    exc: "ValueError".into(),
                    msg: "tuple.index(x): x not in tuple".into(),
                })
            } else {
                Ok(Some(Value::Int(n)))
            };
        }
        // Methods of int and float.
        if let Some((
            Some(obj @ (Value::Int(_) | Value::Bool(_) | Value::BigInt(_) | Value::Float(_))),
            method,
        )) = &receiver
            && kwargs.is_empty()
            && args.is_empty()
            && let Some(r) = number_method(obj, method)
        {
            return self.flow(r);
        }
        // A method these types do not have (`1 .split(".")`, `None.get(k)`):
        // Python raises before looking at the arguments.
        if let Some((Some(obj), method)) = &receiver
            && let Some(type_name) = match obj {
                Value::Int(_) | Value::BigInt(_) => Some("int"),
                Value::Bool(_) => Some("bool"),
                Value::Float(_) => Some("float"),
                Value::None => Some("NoneType"),
                _ => None,
            }
            && !method.starts_with("__")
            && !(type_name != "NoneType" && NUMBER_ATTRS.contains(&method.as_str()))
        {
            return Err(Abort::Raise {
                exc: "AttributeError".into(),
                msg: format!("'{type_name}' object has no attribute '{method}'"),
            });
        }
        // A method str, list, dict, tuple or set does not have at all
        // (`text.get(k)`): the same AttributeError.
        if let Some((Some(obj), method)) = &receiver
            && matches!(
                obj,
                Value::Str(_) | Value::List(_) | Value::Dict(_) | Value::Tuple(_) | Value::Set(..)
            )
            && let type_name = obj.type_name()
            && matches!(
                type_name,
                "str" | "list" | "dict" | "tuple" | "set" | "frozenset"
            )
            && let Some(attrs) = super::builtin_attrs::instance_attrs(type_name)
            && attrs.binary_search(&method.as_str()).is_err()
        {
            return Err(Abort::Raise {
                exc: "AttributeError".into(),
                msg: format!("'{type_name}' object has no attribute '{method}'"),
            });
        }
        if let Some((Some(obj), method)) = &receiver
            && (matches!(obj, Value::Bytes(_))
                || (method == "encode" && matches!(obj, Value::Str(_))))
        {
            if args.iter().any(Option::is_none) || kwargs.iter().any(|(_, v)| v.is_none()) {
                return Ok(None);
            }
            let args: Vec<Value> = args.iter().flatten().cloned().collect();
            let kwargs: Vec<(String, Value)> = kwargs
                .iter()
                .map(|(k, v)| (k.clone(), v.clone().unwrap_or(Value::None)))
                .collect();
            return match obj {
                Value::Str(s) => self.flow(super::bytes::encode(s, &args, &kwargs)),
                Value::Bytes(b) => {
                    match super::bytes::method(b, method, &args, &kwargs) {
                        Some(r) => self.flow(r),
                        None => Ok(self
                            .unknown(format!("bytes.{method}() is outside the simulation subset"))),
                    }
                }
                _ => unreachable!(),
            };
        }
        // A member of a `str` Enum is a `str`, but a method its class
        // defines is that method (`action.is_form()`).
        if let Some((obj, method)) = &receiver
            && obj.as_ref().is_some_and(|o| as_str(o).is_some())
            && !matches!(obj, Some(Value::Enum(m))
                if self.snap.function(&format!("{}.{method}", m.class)).is_some()
                    || self.snap.enums().find_method(&m.class, method).is_some())
        {
            let (Some(obj), true) = (
                obj,
                args.iter()
                    .chain(kwargs.iter().map(|(_, v)| v))
                    .all(Option::is_some),
            ) else {
                return Ok(None);
            };
            let mut known: Vec<Value> = args.iter().flatten().cloned().collect();
            if !kwargs.is_empty() {
                let named: Vec<(String, Value)> = kwargs
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone().unwrap_or(Value::None)))
                    .collect();
                match str_keywords(method, known, &named) {
                    Ok(positional) => known = positional,
                    Err(flow) => return self.flow(flow),
                }
            }
            let s = as_str(obj).unwrap_or_default().to_owned();
            if let ("join", [items]) = (method.as_str(), known.as_slice())
                && let Some(r) = self.joined_outside(&s, items)
            {
                return Ok(r);
            }
            return self.flow(value::str_method(&s, method, &known));
        }
        if let Some((Some(obj), method)) = &receiver
            && matches!(obj, Value::List(_) | Value::Dict(_) | Value::Set(..))
        {
            if let Some(r) = self.collection_method(obj, method, &args, &kwargs, depth) {
                return r;
            }
            // d.update(other, key=value): keywords become str keys.
            if let (Value::Dict(d), "update") = (obj, method.as_str())
                && args.len() <= 1
            {
                if args
                    .iter()
                    .chain(kwargs.iter().map(|(_, v)| v))
                    .any(Option::is_none)
                {
                    return Ok(None);
                }
                if let Some(Some(other)) = args.first() {
                    let pairs: Vec<(Value, Value)> = match other {
                        Value::Dict(o) => o.borrow().clone(),
                        it => match self.iterate(it) {
                            Ok(items) => {
                                let mut out = Vec::new();
                                for item in items {
                                    match item.seq_items().as_deref() {
                                        Some([k, v]) => out.push((k.clone(), v.clone())),
                                        _ => {
                                            return Ok(
                                                self.unknown("dict.update() needs key/value pairs")
                                            );
                                        }
                                    }
                                }
                                out
                            }
                            Err(e) => return self.flow(e),
                        },
                    };
                    for (k, v) in pairs {
                        self.dict_store(d, k, v)?;
                    }
                }
                for (k, v) in kwargs {
                    self.dict_store(d, Value::str(&k), v.unwrap_or(Value::None))?;
                }
                return Ok(Some(Value::None));
            }
            // list.sort(key=..., reverse=...).
            if method == "sort"
                && let Value::List(l) = obj
                && args.is_empty()
                && kwargs
                    .iter()
                    .all(|(k, _)| matches!(k.as_str(), "key" | "reverse"))
            {
                if kwargs.iter().any(|(_, v)| v.is_none()) {
                    return Ok(None);
                }
                let get = |n: &str| {
                    kwargs
                        .iter()
                        .find(|(k, _)| k == n)
                        .and_then(|(_, v)| v.clone())
                };
                let key = get("key").filter(|k| !matches!(k, Value::None));
                let items = l.borrow().clone();
                let mut keyed = Vec::new();
                for item in items {
                    let k = match &key {
                        Some(kf) => match self.call_value(
                            kf,
                            vec![Some(item.clone())],
                            Vec::new(),
                            depth,
                        )? {
                            Some(k) => k,
                            None => return Ok(None),
                        },
                        None => item.clone(),
                    };
                    keyed.push((k, item));
                }
                let reverse = get("reverse").is_some_and(|r| r.truthy());
                let Some(sorted) = self.sort_keyed(keyed, reverse)? else {
                    return Ok(None);
                };
                *l.borrow_mut() = sorted;
                return Ok(Some(Value::None));
            }
            if !kwargs.is_empty() {
                return Ok(
                    self.unknown("keyword arguments to list/dict methods are outside the subset")
                );
            }
            if args.iter().any(Option::is_none) {
                return Ok(None);
            }
            let known: Vec<Value> = args.iter().flatten().cloned().collect();
            if let Some(r) = self.container_method(obj, method, &known) {
                return r;
            }
        }
        let targets = self.snap.call_targets(id).cloned().unwrap_or_default();
        if !targets.is_empty()
            && targets.iter().all(|t| gettext_kind(t).is_some())
            && kwargs.is_empty()
            && !targets.iter().any(|t| self.stubs.contains_key(t))
        {
            if args.iter().any(Option::is_none) {
                return Ok(None);
            }
            let known: Vec<Value> = args.iter().flatten().cloned().collect();
            let kind = gettext_kind(&targets[0]).unwrap_or("gettext");
            let picked = match (kind, known.as_slice()) {
                ("gettext", [m]) | ("pgettext", [_, m]) => Some(m.clone()),
                ("ngettext", [s, p, n]) | ("npgettext", [_, s, p, n]) => {
                    match value::equals(n, &Value::Int(1)) {
                        Ok(true) => Some(s.clone()),
                        Ok(false) => Some(p.clone()),
                        Err(e) => return self.flow(e),
                    }
                }
                _ => None,
            };
            if let Some(v) = picked {
                self.notes.insert(
                    "gettext calls return the untranslated text (no locale is active); stub them to model a translation".into(),
                );
                return Ok(Some(v));
            }
        }
        // A name that resolves to a module-level function is called as
        // written (the call graph may point into a decorator's wrapper);
        // otherwise, when the call graph has no target, resolve the name.
        let fallback = dotted(&call.func)
            .filter(|p| !shadowed(f, p[0]))
            .and_then(|p| self.resolve_in(f, &p))
            .filter(|full| self.snap.function(full).is_some() && !self.snap.is_method(full));
        // A standard-library name the call graph did not record (a call
        // in a `default_factory` lambda of a class body): the name itself.
        let stdlib = || {
            dotted(&call.func)
                .filter(|p| !shadowed(f, p[0]))
                .and_then(|p| self.resolve_in(f, &p))
                .filter(|full| {
                    full.contains('.')
                        && super::stdlib_names::STDLIB_MODULES
                            .contains(&full.split('.').next().unwrap_or_default())
                })
        };
        let targets = match fallback {
            Some(full) => vec![full],
            None if targets.is_empty()
                && let Some(full) = stdlib() =>
            {
                vec![full]
            }
            // Several targets for a name the module imports in `try:` and
            // again in `except ImportError:` (`urllib.parse.urlparse` and
            // Python 2's `urlparse.urlparse`): the import that runs binds
            // one of them.
            None if targets.len() > 1
                && let Some(full) = dotted(&call.func)
                    .filter(|p| !shadowed(f, p[0]))
                    .and_then(|p| self.resolve_in(f, &p))
                && targets.contains(&full) =>
            {
                vec![full]
            }
            None if targets.is_empty() => match call.func.as_ref() {
                // A builtin the call graph did not record.
                Expr::Name(n)
                    if !shadowed(f, n.id.as_str())
                        && self.resolve_in(f, &[n.id.as_str()]).is_none() =>
                {
                    let b = format!("<builtin>.{}", n.id);
                    if SIMULATED_CALLS.contains(&b.as_str()) {
                        vec![b]
                    } else {
                        targets
                    }
                }
                _ => targets,
            },
            None => targets,
        };
        let targets = if targets.len() > 1 {
            self.narrow_targets(f, call, targets)
        } else {
            targets
        };
        let targets = if targets.len() > 1
            && let Some((one, note)) = self.import_choice(&targets)
        {
            self.notes.insert(note);
            vec![one]
        } else {
            targets
        };
        let callee = match targets.as_slice() {
            [] => {
                // Nothing in the analyzed code is called here: the result
                // is a value from outside it.
                let text: String = f.module.text[call.func.range()]
                    .split_whitespace()
                    .collect();
                // Only a name that is not a variable of the run: what an
                // unknown receiver's method returns says nothing about
                // which value it is.
                let origin = dotted(&call.func)
                    .filter(|p| !shadowed(f, p[0]))
                    .and_then(|p| match self.resolve_in(f, &p) {
                        Some(full) => self.outside_code(&full).then_some(full),
                        None => Some(p.join(".")),
                    });
                return Ok(match origin {
                    Some(origin) => self.external_call(&origin, &args, &kwargs),
                    None => self.unknown(format!("call target is unresolved ({text})")),
                });
            }
            [one] => one.clone(),
            many => {
                if let Some(v) = self.agreeing_targets(many, &args, &kwargs, depth)? {
                    return Ok(Some(v));
                }
                return Ok(self.unknown(format!(
                    "{} possible call targets ({})",
                    many.len(),
                    f.module.text[call.func.range()].to_owned()
                )));
            }
        };
        if let Some(v) = self.stubs.get(&callee) {
            let mut all_args = args.clone();
            all_args.extend(kwargs.iter().map(|(_, v)| v.clone()));
            self.stub_used(StubCall {
                callsite: id.to_owned(),
                callee: callee.clone(),
                args: all_args,
            });
            return Ok(Some(v.deep_copy()));
        }
        // `object()`: a fresh object known only by its identity (a local
        // sentinel, a lock token).
        if callee == "<builtin>.object" && args.is_empty() && kwargs.is_empty() {
            return Ok(Some(value::plain_object("object")));
        }
        if callee == "<builtin>.print" {
            // Output is not part of the compared behavior; print returns None.
            self.notes
                .insert("print() output is not modeled; it returns None".into());
            return Ok(Some(Value::None));
        }
        if callee == "<builtin>.dict" && args.len() <= 1 {
            // dict(), dict(mapping), dict(pairs), dict(key=value).
            if args
                .iter()
                .chain(kwargs.iter().map(|(_, v)| v))
                .any(Option::is_none)
            {
                return Ok(None);
            }
            // `dict(row)` of a value from outside the analyzed code (a
            // `sqlite3.Row`, `parse_qsl(query)`): not known, but the same
            // whenever it is made from the same value, as `int(v)` is.
            if let [Some(v @ Value::Object(o))] = args.as_slice()
                && kwargs.is_empty()
                && value::is_external(&o.class)
            {
                return Ok(self.external_text("dict", vec![v.clone()]));
            }
            let out = Value::dict(Vec::new());
            let Value::Dict(cell) = &out else {
                unreachable!()
            };
            if let Some(Some(src)) = args.first() {
                let pairs: Vec<(Value, Value)> = match src {
                    Value::Dict(o) => o.borrow().clone(),
                    it => match self.iterate(it) {
                        Ok(items) => {
                            let mut v = Vec::new();
                            for item in items {
                                match item.seq_items().as_deref() {
                                    Some([k, x]) => v.push((k.clone(), x.clone())),
                                    Some(other) => {
                                        return Err(Abort::Raise {
                                            exc: "ValueError".into(),
                                            msg: format!(
                                                "dictionary update sequence element #{} has length {}; 2 is required",
                                                v.len(),
                                                other.len()
                                            ),
                                        });
                                    }
                                    _ => return Ok(self.unknown("dict() needs key/value pairs")),
                                }
                            }
                            v
                        }
                        Err(e) => return self.flow(e),
                    },
                };
                for (k, v) in pairs {
                    self.dict_store(cell, k, v)?;
                }
            }
            for (k, v) in kwargs {
                self.dict_store(cell, Value::str(&k), v.unwrap_or(Value::None))?;
            }
            return Ok(Some(out));
        }
        if matches!(
            callee.as_str(),
            "<builtin>.sorted" | "<builtin>.min" | "<builtin>.max"
        ) && args.len() == 1
            && !kwargs.is_empty()
            && kwargs
                .iter()
                .all(|(k, _)| matches!(k.as_str(), "key" | "reverse" | "default"))
        {
            // sorted(xs, key=..., reverse=...), min/max(xs, key=..., default=...).
            if args
                .iter()
                .chain(kwargs.iter().map(|(_, v)| v))
                .any(Option::is_none)
            {
                return Ok(None);
            }
            // sorted/min/max: the result does not depend on the items' order.
            let source = args[0].as_ref().unwrap_or(&Value::None);
            let items = match if matches!(source, Value::Set(..)) {
                value::iterate_unordered(source)
            } else {
                self.iterate(source)
            } {
                Ok(items) => items,
                Err(e) => return self.flow(e),
            };
            let get = |n: &str| {
                kwargs
                    .iter()
                    .find(|(k, _)| k == n)
                    .and_then(|(_, v)| v.clone())
            };
            let key = get("key").filter(|k| !matches!(k, Value::None));
            let mut keyed = Vec::new();
            for item in items {
                let k = match &key {
                    Some(kf) => {
                        match self.call_value(kf, vec![Some(item.clone())], Vec::new(), depth)? {
                            Some(k) => k,
                            None => return Ok(None),
                        }
                    }
                    None => item.clone(),
                };
                keyed.push((k, item));
            }
            let builtin = callee.trim_start_matches("<builtin>.");
            if builtin != "sorted" {
                if keyed.is_empty() {
                    return match get("default") {
                        Some(d) => Ok(Some(d)),
                        None => Err(Abort::Raise {
                            exc: "ValueError".into(),
                            msg: format!("{builtin}() iterable argument is empty"),
                        }),
                    };
                }
                let mut best = 0;
                for i in 1..keyed.len() {
                    let op = if builtin == "min" {
                        value::CmpOp::Lt
                    } else {
                        value::CmpOp::Gt
                    };
                    match self.flow(value::compare(op, &keyed[i].0, &keyed[best].0))? {
                        Some(b) if b.truthy() => best = i,
                        Some(_) => {}
                        None => return Ok(None),
                    }
                }
                return Ok(Some(keyed.swap_remove(best).1));
            }
            let reverse = get("reverse").is_some_and(|r| r.truthy());
            return Ok(self.sort_keyed(keyed, reverse)?.map(Value::list));
        }
        if let Some(name) = callee.strip_prefix("<builtin>.")
            && PURE_STDLIB_CALLS.contains(&name)
        {
            if args.iter().any(Option::is_none) || kwargs.iter().any(|(_, v)| v.is_none()) {
                return Ok(None);
            }
            let known: Vec<Value> = args.iter().flatten().cloned().collect();
            let kwargs = kwargs
                .into_iter()
                .map(|(k, v)| (k, v.unwrap_or(Value::None)))
                .collect();
            return self.pure_stdlib_call(name, known, kwargs, depth);
        }
        if callee == "<builtin>.bytes" {
            if args.iter().any(Option::is_none) || kwargs.iter().any(|(_, v)| v.is_none()) {
                return Ok(None);
            }
            let known: Vec<Value> = args.iter().flatten().cloned().collect();
            let kwargs: Vec<(String, Value)> = kwargs
                .into_iter()
                .map(|(k, v)| (k, v.unwrap_or(Value::None)))
                .collect();
            return self.flow(super::bytes::construct(&known, &kwargs));
        }
        if let Some(builtin) = callee.strip_prefix("<builtin>.") {
            // `x.append(v)` on a receiver the run does not know: the
            // receiver's reason is the cause, not the method.
            if builtin.contains('.') && matches!(&receiver, Some((None, _))) {
                return Ok(None);
            }
            let mut args = args;
            let mut kwargs = kwargs;
            // Keywords that only name a positional argument or change
            // nothing the simulation models: `enumerate(xs, start=1)`,
            // `zip(a, b, strict=False)`, `open(p, encoding="utf-8")`.
            match builtin {
                "enumerate" if args.len() == 1 && kwargs.len() == 1 && kwargs[0].0 == "start" => {
                    args.push(kwargs.remove(0).1);
                }
                "zip" if kwargs.len() == 1 && kwargs[0].0 == "strict" => {
                    let Some(strict) = kwargs.remove(0).1 else {
                        return Ok(None);
                    };
                    if strict.truthy() {
                        let Some(known) = args.iter().cloned().collect::<Option<Vec<Value>>>()
                        else {
                            return Ok(None);
                        };
                        if known.iter().any(|a| matches!(a, Value::Gen(_))) {
                            return Ok(self.unknown(
                                "zip(strict=True) over a generator is outside the simulation subset",
                            ));
                        }
                        if let Some(e) = self.zip_strict(&known) {
                            return Err(e);
                        }
                    }
                }
                "open" => {
                    if let Some(i) = kwargs.iter().position(|(k, _)| k == "mode")
                        && args.len() == 1
                    {
                        args.push(kwargs.remove(i).1);
                    }
                    kwargs.retain(|(k, _)| {
                        !matches!(k.as_str(), "encoding" | "errors" | "newline" | "buffering")
                    });
                }
                _ => {}
            }
            if !kwargs.is_empty() {
                return Ok(self.unknown(format!(
                    "keyword arguments to {builtin}() are outside the simulation subset"
                )));
            }
            if args.iter().any(Option::is_none) {
                return Ok(None);
            }
            let known: Vec<Value> = args.iter().flatten().cloned().collect();
            return self.builtin_known(builtin, known, depth);
        }
        if self.snap.function(&callee).is_some() {
            if self.snap.is_method(&callee) {
                let owner = callee
                    .rsplit_once('.')
                    .map(|x| x.0.to_owned())
                    .unwrap_or_default();
                let kind = self.snap.enums().record_def(&owner).and_then(|r| {
                    r.methods
                        .get(callee.rsplit('.').next().unwrap_or(""))
                        .cloned()
                });
                match kind.as_deref() {
                    Some("staticmethod") => {
                        return self.invoke(&callee, Binding::Call { args, kwargs }, depth + 1);
                    }
                    Some("classmethod") => {
                        let mut all = vec![Some(Value::Class(owner.as_str().into()))];
                        all.extend(args);
                        return self.invoke(
                            &callee,
                            Binding::Call { args: all, kwargs },
                            depth + 1,
                        );
                    }
                    // A synthesized input named after a class whose
                    // method this is (`game: Game`, then `game.is_complete()`):
                    // the method runs on it, reading its attributes.
                    _ if let Some((Some(obj @ Value::Object(o)), method)) = &receiver
                        && value::is_synthesized(&o.class)
                        && self
                            .synthesized_method(value::synthesized_label(&o.class), method)
                            .as_deref()
                            == Some(callee.as_str()) =>
                    {
                        let mut all = vec![Some(obj.clone())];
                        all.extend(args);
                        let r =
                            self.invoke(&callee, Binding::Call { args: all, kwargs }, depth + 1);
                        // Not settled on this object: still a place a stub
                        // can fill, as when the method did not run.
                        if matches!(r, Ok(None) | Err(Abort::Budget(_)))
                            && !self.unknown_calls.contains(&callee)
                        {
                            self.unknown_calls.push(callee.clone());
                        }
                        return r;
                    }
                    // An attribute of such an input that its class
                    // declares as a class of the analyzed code
                    // (`request.origin_station.id_for("db")` with
                    // `origin_station: StationSelection | None`): the
                    // method of that class runs on it.
                    _ if let Some((Some(obj @ Value::Object(o)), method)) = &receiver
                        && value::is_external(&o.class)
                        && let Some(class) =
                            self.declared_class(value::placeholder_label(&o.class))
                        && self
                            .snap
                            .enums()
                            .find_method(&class, method)
                            .is_some_and(|(m, kind)| m == callee && kind.is_empty()) =>
                    {
                        let mut all = vec![Some(obj.clone())];
                        all.extend(args);
                        let r =
                            self.invoke(&callee, Binding::Call { args: all, kwargs }, depth + 1);
                        if matches!(r, Ok(None) | Err(Abort::Budget(_)))
                            && !self.unknown_calls.contains(&callee)
                        {
                            self.unknown_calls.push(callee.clone());
                        }
                        return r;
                    }
                    // Any other value from outside, or input Explore made
                    // up, whose method the call graph resolved to this one
                    // method alone (`cpu.mb.setitem(a, v)` with `cpu` an
                    // input Explore made up and `self.mb = mb` set from a
                    // `Motherboard`; `packer.make_can_msg(...)` with
                    // `packer` such an input): the method runs on it,
                    // reading its attributes from outside, as for a
                    // declared class.
                    Some("")
                        if let Some((Some(obj @ Value::Object(o)), method)) = &receiver
                            && ((value::is_external(&o.class) && !value::has_opaque_args(o))
                                || value::is_synthesized(&o.class))
                            && !self.placeholder_function(&callee)
                            && callee.rsplit('.').next() == Some(method.as_str())
                            && matches!(targets.as_slice(), [t] if *t == callee) =>
                    {
                        let mut all = vec![Some(obj.clone())];
                        all.extend(args);
                        let r =
                            self.invoke(&callee, Binding::Call { args: all, kwargs }, depth + 1);
                        if matches!(r, Ok(None) | Err(Abort::Budget(_)))
                            && !self.unknown_calls.contains(&callee)
                        {
                            self.unknown_calls.push(callee.clone());
                        }
                        return r;
                    }
                    _ => {
                        if !self.unknown_calls.contains(&callee) {
                            self.unknown_calls.push(callee.clone());
                        }
                        // The receiver is not known (`self` whose
                        // constructor stopped): why it is not is the cause.
                        if matches!(&receiver, Some((None, _))) && self.reason.is_some() {
                            return Ok(None);
                        }
                        return Ok(self.unknown(format!("method {callee} needs an object, which is outside the simulation subset; stub it to supply a value")));
                    }
                }
            }
            return self.invoke(&callee, Binding::Call { args, kwargs }, depth + 1);
        }
        // A `typing.NewType` is the identity at run time.
        if callee == "typing.NewType.__call__"
            && let ([Some(v)], true) = (args.as_slice(), kwargs.is_empty())
        {
            return Ok(Some(v.clone()));
        }
        // `sys.exit(code)` raises SystemExit.
        if callee == "sys.exit" && kwargs.is_empty() && args.len() <= 1 {
            let msg = match args.first() {
                None | Some(Some(Value::None)) => String::new(),
                Some(Some(v)) => match value::to_str(v) {
                    Some(m) => m,
                    None => return Ok(self.unknown("sys.exit() of this value")),
                },
                Some(None) => return Ok(None),
            };
            return Err(Abort::Raise {
                exc: "SystemExit".into(),
                msg,
            });
        }
        // `asyncio.to_thread(func, *args)` and the like: `func(*args)` runs
        // in a thread when the result is awaited.
        if let Some(r) = thread_call(&callee, &args, &kwargs) {
            return Ok(Some(r));
        }
        // A logger method PyCG resolved statically (`self.log.debug(...)`).
        if let Some(m) = callee.strip_prefix("logging.Logger.")
            && LOGGER_NOOPS.contains(&m)
        {
            return Ok(Some(Value::None));
        }
        // A call outside the analyzed code without a stub: its result is
        // not known, but it is a value of its own that the run can carry.
        if !self.external_origins.contains(&callee) {
            self.external_origins.push(callee.clone());
        }
        // The standard library often changes the containers it is given
        // (`heapq.heappush`, `random.shuffle`): no assumption there.
        if is_stdlib_path(self.snap, &callee)
            && !keeps_arguments(&callee)
            && args
                .iter()
                .chain(kwargs.iter().map(|(_, v)| v))
                .flatten()
                .any(is_mutable_arg)
        {
            return Ok(self.unknown(format!("boundary call to {callee} has no stub")));
        }
        Ok(self.external_call(&callee, &args, &kwargs))
    }
}

/// The methods of `str` that return a `str` made from it and their
/// arguments alone.
const TEXT_METHODS: &[&str] = &[
    "capitalize",
    "casefold",
    "center",
    "expandtabs",
    "ljust",
    "lower",
    "lstrip",
    "removeprefix",
    "removesuffix",
    "replace",
    "rjust",
    "rstrip",
    "strip",
    "swapcase",
    "title",
    "upper",
    "zfill",
];

/// `status.HTTP_404_NOT_FOUND` of Starlette (and FastAPI, which re-exports
/// it): each `HTTP_<code>_...` and `WS_<code>_...` constant is the number
/// its name starts with.
fn status_code(full: &str) -> Option<i64> {
    let name = full
        .strip_prefix("starlette.status.")
        .or_else(|| full.strip_prefix("fastapi.status."))?;
    let (digits, rest) = if let Some(r) = name.strip_prefix("HTTP_") {
        (3, r)
    } else {
        (4, name.strip_prefix("WS_")?)
    };
    let code = rest.get(..digits)?;
    let tail = &rest[digits..];
    (code.bytes().all(|b| b.is_ascii_digit())
        && tail.starts_with('_')
        && tail.len() > 1
        && tail[1..]
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_'))
    .then(|| code.parse().ok())
    .flatten()
}

/// The inputs of an entry, named by parameter, as the call Python makes
/// of them: positional parameters by position, the items of `*args` after
/// them and the items of `**kwargs` as keyword arguments of their own.
#[allow(clippy::type_complexity)]
fn named_call(
    def: &ast::StmtFunctionDef,
    values: Vec<(String, Val, Provenance, Option<String>)>,
) -> Option<(Vec<Val>, Vec<(String, Val)>)> {
    let p = &def.parameters;
    let star = p.vararg.as_ref().map(|a| a.name.id.as_str());
    let double_star = p.kwarg.as_ref().map(|a| a.name.id.as_str());
    let mut extra: Vec<Val> = Vec::new();
    let mut spread: Vec<(String, Val)> = Vec::new();
    let mut named: Vec<(String, Val)> = Vec::new();
    for (k, v, _, _) in values {
        if Some(k.as_str()) == star {
            let Some(Value::Tuple(items)) = v else {
                return None;
            };
            extra = items.iter().cloned().map(Some).collect();
        } else if Some(k.as_str()) == double_star {
            let Some(Value::Dict(d)) = v else {
                return None;
            };
            for (key, item) in d.borrow().iter() {
                let Value::Str(key) = key else {
                    return None;
                };
                spread.push((key.to_string(), Some(item.clone())));
            }
        } else {
            named.push((k, v));
        }
    }
    // Passed by position, as `obj.method(a, b)` passes them: the receiver
    // always is, and a decorator's `def wrapper(*args, **kwargs)` reads
    // `args[0]`.
    let mut args = Vec::new();
    for pd in p.posonlyargs.iter().chain(p.args.iter()) {
        match named
            .iter()
            .position(|(k, _)| k == pd.parameter.name.id.as_str())
        {
            Some(i) => args.push(named.remove(i).1),
            // A default before `*args` items cannot be left out.
            None if !extra.is_empty() => return None,
            None => break,
        }
    }
    args.extend(extra);
    named.extend(spread);
    Some((args, named))
}

enum Binding {
    Named(Vec<(String, Val, Provenance, Option<String>)>),
    Call {
        args: Vec<Val>,
        kwargs: Vec<(String, Val)>,
    },
}

/// `x in (a, b, ...)`: Python checks `is` then `==` element by element.
/// A plain value a question about a value from outside can mean.
fn lit_of(v: &Value) -> Option<crate::model::Lit> {
    use crate::model::Lit;
    Some(match v {
        Value::None => Lit::None,
        Value::Bool(b) => Lit::Bool(*b),
        Value::Int(i) => Lit::Int(*i),
        Value::Float(f) => Lit::Float(*f),
        Value::Str(s) => Lit::Str(s.to_string()),
        Value::Enum(m) => Lit::Enum(m.symbol()),
        _ => return None,
    })
}

fn member_of(x: &Value, items: &[Val]) -> Flow {
    for item in items {
        let Some(item) = item else {
            return value::unknown("an element of the container is unknown");
        };
        if let Flow::Value(Value::Bool(true)) = value::identical(x, item) {
            return Flow::Value(Value::Bool(true));
        }
        match value::equals(x, item) {
            Ok(true) => return Flow::Value(Value::Bool(true)),
            Ok(false) => {}
            Err(e) => return e,
        }
    }
    Flow::Value(Value::Bool(false))
}

/// Why a read of a function attribute is unknown after a decorator that
/// could not be followed.
const FUNC_ATTRS_WHY: &str = "the attributes of a function are not known after a decorator that gives back the function it is given and could not be followed";

/// Whether the function gives back its first parameter whatever else it
/// does: its last statement is `return p`, every other `return` of its
/// own is `return p`, it is no generator and nothing binds `p` again.
fn returns_first_parameter(def: &ast::StmtFunctionDef) -> bool {
    let p = &def.parameters;
    let Some(first) = p.posonlyargs.iter().chain(p.args.iter()).next() else {
        return false;
    };
    !def.is_async
        && def.decorator_list.is_empty()
        && returns_only(def, first.parameter.name.id.as_str(), 0)
}

/// Whether a class decorator gives back the class it is given and does
/// nothing to it: besides `return cls` the class is only read for an
/// attribute (`cls.__name__`), stored (`REGISTRY[k] = cls`) or appended
/// (`CLASSES.append(cls)`, `.add(cls)`).
pub(crate) fn keeps_class(def: &ast::StmtFunctionDef) -> bool {
    use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
    if !returns_first_parameter(def) {
        return false;
    }
    let p = &def.parameters;
    let Some(first) = p.posonlyargs.iter().chain(p.args.iter()).next() else {
        return false;
    };
    let name = first.parameter.name.id.as_str();
    let is_p = |e: &Expr| matches!(e, Expr::Name(n) if n.id.as_str() == name);
    struct V<'n, F: Fn(&Expr) -> bool> {
        is_p: &'n F,
        all: usize,
        allowed: usize,
    }
    impl<'a, F: Fn(&Expr) -> bool> Visitor<'a> for V<'_, F> {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            match stmt {
                Stmt::Return(r) if r.value.as_deref().is_some_and(self.is_p) => {
                    self.allowed += 1;
                }
                Stmt::Assign(a)
                    if (self.is_p)(&a.value)
                        && a.targets
                            .iter()
                            .all(|t| matches!(t, Expr::Subscript(_) | Expr::Attribute(_))) =>
                {
                    self.allowed += 1;
                }
                _ => {}
            }
            walk_stmt(self, stmt);
        }
        fn visit_expr(&mut self, expr: &'a Expr) {
            match expr {
                Expr::Name(_) if (self.is_p)(expr) => self.all += 1,
                Expr::Call(c) => {
                    if let Expr::Attribute(a) = c.func.as_ref() {
                        if (self.is_p)(&a.value) {
                            // `cls.method(...)` may change the class.
                            for arg in c.arguments.args.iter() {
                                self.visit_expr(arg);
                            }
                            for k in c.arguments.keywords.iter() {
                                self.visit_expr(&k.value);
                            }
                            self.all += 1;
                            return;
                        }
                        if matches!(a.attr.as_str(), "append" | "add")
                            && c.arguments.keywords.is_empty()
                            && matches!(&*c.arguments.args, [x] if (self.is_p)(x))
                        {
                            self.allowed += 1;
                        }
                    }
                }
                Expr::Attribute(a) if (self.is_p)(&a.value) && a.ctx.is_load() => {
                    self.allowed += 1;
                }
                _ => {}
            }
            walk_expr(self, expr);
        }
    }
    let mut v = V {
        is_p: &is_p,
        all: 0,
        allowed: 0,
    };
    for s in &def.body {
        v.visit_stmt(s);
    }
    v.all == v.allowed
}

/// `@register("name")` on a class: the function ends with `return inner`
/// for its one nested `def inner`, which keeps the class it is given.
pub(crate) fn returns_class_keeper(def: &ast::StmtFunctionDef) -> bool {
    if def.is_async || !def.decorator_list.is_empty() {
        return false;
    }
    let Some(Stmt::Return(r)) = def.body.last() else {
        return false;
    };
    let Some(Expr::Name(n)) = r.value.as_deref() else {
        return false;
    };
    let inner = def.body.iter().find_map(|s| match s {
        Stmt::FunctionDef(f) if f.name.id == n.id => Some(f),
        _ => None,
    });
    inner.is_some_and(keeps_class) && returns_only(def, n.id.as_str(), 1)
}

/// `@register("name")`: the function ends with `return inner` for its one
/// nested `def inner`, which gives back its first parameter.
fn returns_identity_decorator(def: &ast::StmtFunctionDef) -> bool {
    if def.is_async || !def.decorator_list.is_empty() {
        return false;
    }
    let Some(Stmt::Return(r)) = def.body.last() else {
        return false;
    };
    let Some(Expr::Name(n)) = r.value.as_deref() else {
        return false;
    };
    let inner = def.body.iter().find_map(|s| match s {
        Stmt::FunctionDef(f) if f.name.id == n.id => Some(f),
        _ => None,
    });
    inner.is_some_and(returns_first_parameter) && returns_only(def, n.id.as_str(), 1)
}

/// Whether every `return` of the function's own body is `return name`,
/// the body ends with one, the function is no generator, and `name` is
/// bound by exactly `defs` nested `def`s and nothing else in the body.
fn returns_only(def: &ast::StmtFunctionDef, name: &str, defs: usize) -> bool {
    use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
    struct V<'n> {
        name: &'n str,
        ok: bool,
        defs: usize,
        nested: usize,
    }
    impl<'a> Visitor<'a> for V<'_> {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            match stmt {
                Stmt::FunctionDef(f) => {
                    if self.nested == 0 && f.name.id.as_str() == self.name {
                        self.defs += 1;
                    }
                    self.nested += 1;
                    walk_stmt(self, stmt);
                    self.nested -= 1;
                }
                Stmt::ClassDef(c) => {
                    if self.nested == 0 && c.name.id.as_str() == self.name {
                        self.ok = false;
                    }
                    self.nested += 1;
                    walk_stmt(self, stmt);
                    self.nested -= 1;
                }
                Stmt::Return(r) if self.nested == 0 => {
                    if !matches!(r.value.as_deref(), Some(Expr::Name(n)) if n.id.as_str() == self.name)
                    {
                        self.ok = false;
                    }
                }
                Stmt::Global(g) => {
                    if g.names.iter().any(|n| n.id.as_str() == self.name) {
                        self.ok = false;
                    }
                }
                Stmt::Nonlocal(g) => {
                    if g.names.iter().any(|n| n.id.as_str() == self.name) {
                        self.ok = false;
                    }
                }
                Stmt::Import(i) if self.nested == 0 => {
                    if i.names.iter().any(|a| {
                        a.asname.as_ref().map_or_else(
                            || a.name.id.split('.').next() == Some(self.name),
                            |n| n.id.as_str() == self.name,
                        )
                    }) {
                        self.ok = false;
                    }
                }
                Stmt::ImportFrom(i) if self.nested == 0 => {
                    if i.names.iter().any(|a| {
                        a.asname.as_ref().unwrap_or(&a.name).id.as_str() == self.name
                            || a.name.id.as_str() == "*"
                    }) {
                        self.ok = false;
                    }
                }
                _ => walk_stmt(self, stmt),
            }
        }
        fn visit_pattern(&mut self, p: &'a ast::Pattern) {
            match p {
                ast::Pattern::MatchAs(ast::PatternMatchAs { name: Some(n), .. })
                | ast::Pattern::MatchStar(ast::PatternMatchStar { name: Some(n), .. })
                | ast::Pattern::MatchMapping(ast::PatternMatchMapping { rest: Some(n), .. })
                    if n.id.as_str() == self.name =>
                {
                    self.ok = false;
                }
                _ => {}
            }
            ruff_python_ast::visitor::walk_pattern(self, p);
        }
        fn visit_except_handler(&mut self, h: &'a ast::ExceptHandler) {
            let ast::ExceptHandler::ExceptHandler(e) = h;
            if e.name.as_ref().is_some_and(|n| n.id.as_str() == self.name) {
                self.ok = false;
            }
            ruff_python_ast::visitor::walk_except_handler(self, h);
        }
        fn visit_expr(&mut self, expr: &'a Expr) {
            match expr {
                Expr::Name(n) if n.id.as_str() == self.name && n.ctx != ast::ExprContext::Load => {
                    self.ok = false;
                }
                Expr::Yield(_) | Expr::YieldFrom(_) if self.nested == 0 => self.ok = false,
                Expr::Lambda(_) => {
                    self.nested += 1;
                    walk_expr(self, expr);
                    self.nested -= 1;
                }
                _ => walk_expr(self, expr),
            }
        }
    }
    if !matches!(def.body.last(), Some(Stmt::Return(r))
        if matches!(r.value.as_deref(), Some(Expr::Name(n)) if n.id.as_str() == name))
    {
        return false;
    }
    let mut v = V {
        name,
        ok: true,
        defs: 0,
        nested: 0,
    };
    v.visit_body(&def.body);
    v.ok && v.defs == defs
}

/// Parameters and names stored anywhere in a function body (not in nested
/// functions or classes).
fn local_names(def: &ast::StmtFunctionDef) -> std::collections::HashSet<String> {
    use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
    struct V(
        std::collections::HashSet<String>,
        std::collections::HashSet<String>,
    );
    impl<'a> Visitor<'a> for V {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            match stmt {
                Stmt::FunctionDef(f) => {
                    self.0.insert(f.name.id.to_string());
                }
                Stmt::ClassDef(c) => {
                    self.0.insert(c.name.id.to_string());
                }
                Stmt::Import(i) => {
                    for a in &i.names {
                        let local = a.asname.as_ref().map_or_else(
                            || a.name.id.split('.').next().unwrap_or("").to_owned(),
                            |n| n.id.to_string(),
                        );
                        self.0.insert(local);
                    }
                }
                Stmt::ImportFrom(f) => {
                    for a in &f.names {
                        self.0
                            .insert(a.asname.as_ref().unwrap_or(&a.name).id.to_string());
                    }
                }
                Stmt::Global(g) => {
                    // Declared global: reads go to the module, which may change it.
                    self.0.extend(g.names.iter().map(|n| n.id.to_string()));
                }
                Stmt::Nonlocal(n) => self.1.extend(n.names.iter().map(|n| n.id.to_string())),
                _ => walk_stmt(self, stmt),
            }
        }
        fn visit_pattern(&mut self, p: &'a ast::Pattern) {
            // Capture patterns of `match` bind locals.
            match p {
                ast::Pattern::MatchAs(ast::PatternMatchAs { name: Some(n), .. })
                | ast::Pattern::MatchStar(ast::PatternMatchStar { name: Some(n), .. })
                | ast::Pattern::MatchMapping(ast::PatternMatchMapping { rest: Some(n), .. }) => {
                    self.0.insert(n.id.to_string());
                }
                _ => {}
            }
            ruff_python_ast::visitor::walk_pattern(self, p);
        }
        fn visit_except_handler(&mut self, h: &'a ast::ExceptHandler) {
            let ast::ExceptHandler::ExceptHandler(e) = h;
            if let Some(n) = &e.name {
                self.0.insert(n.id.to_string());
            }
            ruff_python_ast::visitor::walk_except_handler(self, h);
        }
        fn visit_expr(&mut self, expr: &'a Expr) {
            match expr {
                Expr::Name(n) if n.ctx == ast::ExprContext::Store => {
                    self.0.insert(n.id.to_string());
                }
                Expr::Lambda(_) => {}
                // Comprehension variables belong to the comprehension; only
                // `:=` inside one binds in the function.
                Expr::ListComp(_) | Expr::SetComp(_) | Expr::DictComp(_) | Expr::Generator(_) => {
                    struct W<'b>(&'b mut std::collections::HashSet<String>);
                    impl<'a> Visitor<'a> for W<'_> {
                        fn visit_expr(&mut self, expr: &'a Expr) {
                            match expr {
                                Expr::Named(n) => {
                                    if let Expr::Name(t) = n.target.as_ref() {
                                        self.0.insert(t.id.to_string());
                                    }
                                    walk_expr(self, expr);
                                }
                                Expr::Lambda(_) => {}
                                _ => walk_expr(self, expr),
                            }
                        }
                    }
                    walk_expr(&mut W(&mut self.0), expr);
                }
                _ => walk_expr(self, expr),
            }
        }
    }
    let mut v = V(Default::default(), Default::default());
    let p = &def.parameters;
    for pd in p
        .posonlyargs
        .iter()
        .chain(p.args.iter())
        .chain(p.kwonlyargs.iter())
    {
        v.0.insert(pd.parameter.name.id.to_string());
    }
    for a in p.vararg.iter().chain(p.kwarg.iter()) {
        v.0.insert(a.name.id.to_string());
    }
    v.visit_body(&def.body);
    let V(mut names, nonlocal) = v;
    names.retain(|n| !nonlocal.contains(n));
    names
}

/// Every builtin name of CPython 3.8 to 3.13.
pub(crate) const PY_BUILTIN_NAMES: &[&str] = &[
    "ArithmeticError",
    "AssertionError",
    "AttributeError",
    "BaseException",
    "BaseExceptionGroup",
    "BlockingIOError",
    "BrokenPipeError",
    "BufferError",
    "BytesWarning",
    "ChildProcessError",
    "ConnectionAbortedError",
    "ConnectionError",
    "ConnectionRefusedError",
    "ConnectionResetError",
    "DeprecationWarning",
    "EOFError",
    "Ellipsis",
    "EncodingWarning",
    "EnvironmentError",
    "Exception",
    "ExceptionGroup",
    "False",
    "FileExistsError",
    "FileNotFoundError",
    "FloatingPointError",
    "FutureWarning",
    "GeneratorExit",
    "IOError",
    "ImportError",
    "ImportWarning",
    "IndentationError",
    "IndexError",
    "InterruptedError",
    "IsADirectoryError",
    "KeyError",
    "KeyboardInterrupt",
    "LookupError",
    "MemoryError",
    "ModuleNotFoundError",
    "NameError",
    "None",
    "NotADirectoryError",
    "NotImplemented",
    "NotImplementedError",
    "OSError",
    "OverflowError",
    "PendingDeprecationWarning",
    "PermissionError",
    "ProcessLookupError",
    "PythonFinalizationError",
    "RecursionError",
    "ReferenceError",
    "ResourceWarning",
    "RuntimeError",
    "RuntimeWarning",
    "StopAsyncIteration",
    "StopIteration",
    "SyntaxError",
    "SyntaxWarning",
    "SystemError",
    "SystemExit",
    "TabError",
    "TimeoutError",
    "True",
    "TypeError",
    "UnboundLocalError",
    "UnicodeDecodeError",
    "UnicodeEncodeError",
    "UnicodeError",
    "UnicodeTranslateError",
    "UnicodeWarning",
    "UserWarning",
    "ValueError",
    "Warning",
    "ZeroDivisionError",
    "abs",
    "aiter",
    "all",
    "anext",
    "any",
    "ascii",
    "bin",
    "bool",
    "breakpoint",
    "bytearray",
    "bytes",
    "callable",
    "chr",
    "classmethod",
    "compile",
    "complex",
    "copyright",
    "credits",
    "delattr",
    "dict",
    "dir",
    "divmod",
    "enumerate",
    "eval",
    "exec",
    "exit",
    "filter",
    "float",
    "format",
    "frozenset",
    "getattr",
    "globals",
    "hasattr",
    "hash",
    "help",
    "hex",
    "id",
    "input",
    "int",
    "isinstance",
    "issubclass",
    "iter",
    "len",
    "license",
    "list",
    "locals",
    "map",
    "max",
    "memoryview",
    "min",
    "next",
    "object",
    "oct",
    "open",
    "ord",
    "pow",
    "print",
    "property",
    "quit",
    "range",
    "repr",
    "reversed",
    "round",
    "set",
    "setattr",
    "slice",
    "sorted",
    "staticmethod",
    "str",
    "sum",
    "super",
    "tuple",
    "type",
    "vars",
    "zip",
];

/// Names a module binds at its top level (also inside its `if`, `try`,
/// `for` and `with` blocks), or None when it may bind names in ways the
/// source does not show (`import *`, `globals()`, `exec`, builtins edits).
fn module_bindings(module: &ParsedModule) -> Option<std::collections::HashSet<String>> {
    if binds_dynamically(module) {
        return None;
    }
    let (names, dynamic) = module_names(module);
    (!dynamic).then_some(names)
}

/// Whether the module may bind names in ways its statements do not show
/// (`globals()`, `exec`, builtins edits).
fn binds_dynamically(module: &ParsedModule) -> bool {
    [
        "globals()",
        "exec(",
        "__builtins__",
        "builtins",
        "setattr(sys.modules",
        "vars()",
        "locals()",
    ]
    .iter()
    .any(|t| module.text.contains(t))
}

/// Whether the module may bind `name` (see `module_names`).
fn module_binds(module: &ParsedModule, name: &str) -> bool {
    binds_dynamically(module) || module_names(module).0.contains(name)
}

/// Names a module binds by its statements, and whether it also has an
/// `import *`, a `match` or a `type` statement.
fn module_names(module: &ParsedModule) -> (std::collections::HashSet<String>, bool) {
    use ruff_python_ast::visitor::{Visitor, walk_except_handler, walk_expr, walk_stmt};
    struct V {
        names: std::collections::HashSet<String>,
        dynamic: bool,
    }
    struct Globals<'n>(&'n mut std::collections::HashSet<String>);
    impl<'a> Visitor<'a> for Globals<'_> {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            if let Stmt::Global(g) = stmt {
                self.0.extend(g.names.iter().map(|n| n.id.to_string()));
            }
            walk_stmt(self, stmt);
        }
    }
    impl<'a> Visitor<'a> for V {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            match stmt {
                Stmt::FunctionDef(f) => {
                    self.names.insert(f.name.id.to_string());
                    // `global x` in a function binds the module name `x`.
                    let mut g = Globals(&mut self.names);
                    for st in &f.body {
                        g.visit_stmt(st);
                    }
                }
                Stmt::ClassDef(c) => {
                    self.names.insert(c.name.id.to_string());
                    let mut g = Globals(&mut self.names);
                    for st in &c.body {
                        g.visit_stmt(st);
                    }
                }
                Stmt::Import(i) => {
                    for a in &i.names {
                        self.names.insert(a.asname.as_ref().map_or_else(
                            || a.name.id.split('.').next().unwrap_or("").to_owned(),
                            |n| n.id.to_string(),
                        ));
                    }
                }
                Stmt::ImportFrom(f) => {
                    for a in &f.names {
                        if a.name.id.as_str() == "*" {
                            self.dynamic = true;
                        }
                        self.names
                            .insert(a.asname.as_ref().unwrap_or(&a.name).id.to_string());
                    }
                }
                Stmt::Match(_) | Stmt::TypeAlias(_) => self.dynamic = true,
                _ => walk_stmt(self, stmt),
            }
        }
        fn visit_except_handler(&mut self, h: &'a ast::ExceptHandler) {
            let ast::ExceptHandler::ExceptHandler(e) = h;
            if let Some(n) = &e.name {
                self.names.insert(n.id.to_string());
            }
            walk_except_handler(self, h);
        }
        fn visit_expr(&mut self, expr: &'a Expr) {
            if let Expr::Name(n) = expr
                && n.ctx != ast::ExprContext::Load
            {
                self.names.insert(n.id.to_string());
            }
            walk_expr(self, expr);
        }
    }
    let mut v = V {
        names: Default::default(),
        dynamic: false,
    };
    v.visit_body(&module.ast.body);
    (v.names, v.dynamic)
}

/// Names bound by an assignment target.
fn collect_names(target: &Expr, out: &mut Vec<String>) {
    match target {
        Expr::Name(n) => out.push(n.id.to_string()),
        Expr::Tuple(t) => t.elts.iter().for_each(|e| collect_names(e, out)),
        Expr::List(t) => t.elts.iter().for_each(|e| collect_names(e, out)),
        Expr::Starred(s) => collect_names(&s.value, out),
        _ => {}
    }
}

/// Constructors from `decimal` and `datetime` the evaluator models.
pub const STDLIB_CALLS: &[&str] = &[
    "decimal.Decimal",
    "datetime.date",
    "datetime.datetime",
    "datetime.timedelta",
    "datetime.date.fromisoformat",
    "datetime.datetime.fromisoformat",
];

/// Methods of Decimal and datetime values the evaluator computes.
pub const STDLIB_METHODS: &[&str] = &[
    "decimal.Decimal.quantize",
    "decimal.Decimal.normalize",
    "decimal.Decimal.is_zero",
    "datetime.date.weekday",
    "datetime.date.isoweekday",
    "datetime.date.isoformat",
    "datetime.date.toordinal",
    "datetime.date.strftime",
    "datetime.date.replace",
    "datetime.datetime.date",
    "datetime.datetime.weekday",
    "datetime.datetime.isoweekday",
    "datetime.datetime.isoformat",
    "datetime.datetime.strftime",
    "datetime.datetime.replace",
    "datetime.timedelta.total_seconds",
];

/// Functions of the `operator` module the evaluator computes.
pub const OPERATOR_CALLS: &[&str] = &[
    "operator.add",
    "operator.sub",
    "operator.mul",
    "operator.truediv",
    "operator.floordiv",
    "operator.mod",
    "operator.pow",
    "operator.neg",
    "operator.pos",
    "operator.abs",
    "operator.not_",
    "operator.truth",
    "operator.index",
    "operator.invert",
    "operator.eq",
    "operator.ne",
    "operator.lt",
    "operator.le",
    "operator.gt",
    "operator.ge",
    "operator.contains",
    "operator.getitem",
    "operator.concat",
    "operator.is_",
    "operator.is_not",
    "operator.and_",
    "operator.or_",
    "operator.xor",
    "operator.lshift",
    "operator.rshift",
    "operator.itemgetter",
    "operator.attrgetter",
];

/// Functions of the `math` module the evaluator computes.
pub const MATH_CALLS: &[&str] = &[
    "math.ceil",
    "math.floor",
    "math.trunc",
    "math.isfinite",
    "math.isinf",
    "math.isnan",
    "math.fabs",
    "math.sqrt",
    "math.isclose",
    "math.log",
    "math.log10",
    "math.log2",
    "math.exp",
    "math.pow",
    "math.hypot",
    "math.copysign",
    "math.factorial",
    "math.prod",
    "math.comb",
    "math.perm",
    "math.fsum",
    "math.gcd",
    "math.degrees",
    "math.radians",
];

/// Pure calls on text that, given text from outside the analyzed code,
/// give a value named by the call (`Interp::external_text`).
const TEXT_CALLS: &[&str] = &[
    "os.path.join",
    "os.path.basename",
    "os.path.dirname",
    "os.path.split",
    "os.path.splitext",
    "os.path.normpath",
    "os.path.abspath",
    "os.path.expanduser",
    "os.path.isabs",
    "posixpath.join",
    "posixpath.basename",
    "posixpath.dirname",
    "posixpath.split",
    "posixpath.splitext",
    "posixpath.normpath",
    "posixpath.abspath",
    "posixpath.expanduser",
    "posixpath.isabs",
    "os.fspath",
    "re.escape",
];

/// Calls that read the clock: they need a stub with this name.
pub const CLOCK_CALLS: &[&str] = &[
    "datetime.date.today",
    "datetime.datetime.now",
    "datetime.datetime.today",
    "datetime.datetime.utcnow",
];

/// Calls that query the machine (the file system, the process, the time):
/// Explore tries a few values of the result's type as a stub, as for the
/// clock. One value stands for every call of that name in a case.
pub const ENVIRONMENT_CALLS: &[(&str, &str)] = &[
    ("os.path.exists", "bool"),
    ("os.path.isfile", "bool"),
    ("os.path.isdir", "bool"),
    ("os.path.islink", "bool"),
    ("os.path.lexists", "bool"),
    ("os.access", "bool"),
    ("os.isatty", "bool"),
    // `sys.stdout.isatty()` and the other standard streams.
    ("io.TextIOWrapper.isatty", "bool"),
    ("os.getcwd", "str"),
    // Read as a value, not called: the command line.
    ("sys.argv", "argv"),
    ("os.getpid", "int"),
    ("os.getppid", "int"),
    ("os.getuid", "int"),
    ("os.cpu_count", "int"),
    ("time.time", "float"),
    ("time.monotonic", "float"),
    ("time.perf_counter", "float"),
    ("time.process_time", "float"),
    ("time.time_ns", "int"),
    ("time.monotonic_ns", "int"),
    ("time.perf_counter_ns", "int"),
];

/// Values Explore tries for an environment call returning `ty`.
pub fn environment_values(name: &str, ty: &str) -> Vec<Value> {
    match ty {
        "bool" => vec![Value::Bool(false), Value::Bool(true)],
        "str" if name == "os.getcwd" => vec![Value::str("/home/user/project"), Value::str("/")],
        "int" if name.starts_with("time.") => vec![Value::Int(1_700_000_000_000_000_000)],
        "int" if name == "os.cpu_count" => vec![Value::Int(1), Value::Int(8)],
        "int" if name == "os.getuid" => vec![Value::Int(1000), Value::Int(0)],
        "int" => vec![Value::Int(4242)],
        "float" => vec![Value::Float(1_700_000_000.0), Value::Float(1_700_000_000.5)],
        "argv" => vec![
            Value::list(vec![Value::str("prog")]),
            Value::list(vec![Value::str("prog"), Value::str("input.txt")]),
        ],
        _ => Vec::new(),
    }
}

/// `decimal.ROUND_HALF_UP` and friends are plain strings.
/// Functions of the `six` package the evaluator computes.
const SIX_CALLS: &[&str] = &[
    "ensure_binary",
    "ensure_str",
    "ensure_text",
    "u",
    "b",
    "iteritems",
    "iterkeys",
    "itervalues",
];

/// Constants of the `six` package on Python 3.
fn six_constant(full: &str) -> Option<Value> {
    let class = |c: &str| Value::Class(c.into());
    Some(match full.strip_prefix("six.")? {
        "PY2" => Value::Bool(false),
        "PY3" | "PY34" => Value::Bool(true),
        "text_type" => class("str"),
        "binary_type" => class("bytes"),
        "string_types" => Value::tuple(vec![class("str")]),
        "integer_types" => Value::tuple(vec![class("int")]),
        "class_types" => Value::tuple(vec![class("type")]),
        "MAXSIZE" => Value::Int(i64::MAX),
        _ => return None,
    })
}

/// The `os.O_*` flags of CPython on Linux x86-64 (the platform the
/// simulation assumes, docs/SIMULATION.md).
const OS_OPEN_FLAGS: &[(&str, i64)] = &[
    ("O_RDONLY", 0),
    ("O_WRONLY", 1),
    ("O_RDWR", 2),
    ("O_ACCMODE", 3),
    ("O_CREAT", 64),
    ("O_EXCL", 128),
    ("O_NOCTTY", 256),
    ("O_TRUNC", 512),
    ("O_APPEND", 1024),
    ("O_NONBLOCK", 2048),
    ("O_NDELAY", 2048),
    ("O_DSYNC", 4096),
    ("O_ASYNC", 8192),
    ("O_DIRECT", 16384),
    ("O_LARGEFILE", 0),
    ("O_DIRECTORY", 65536),
    ("O_NOFOLLOW", 131072),
    ("O_NOATIME", 262144),
    ("O_CLOEXEC", 524288),
    ("O_SYNC", 1052672),
    ("O_FSYNC", 1052672),
    ("O_RSYNC", 1052672),
    ("O_PATH", 2097152),
    ("O_TMPFILE", 4259840),
];

/// The `errno` codes of CPython on Linux.
const ERRNO_CODES: &[(&str, i64)] = &[
    ("EPERM", 1),
    ("ENOENT", 2),
    ("ESRCH", 3),
    ("EINTR", 4),
    ("EIO", 5),
    ("ENXIO", 6),
    ("E2BIG", 7),
    ("ENOEXEC", 8),
    ("EBADF", 9),
    ("ECHILD", 10),
    ("EAGAIN", 11),
    ("EWOULDBLOCK", 11),
    ("ENOMEM", 12),
    ("EACCES", 13),
    ("EFAULT", 14),
    ("ENOTBLK", 15),
    ("EBUSY", 16),
    ("EEXIST", 17),
    ("EXDEV", 18),
    ("ENODEV", 19),
    ("ENOTDIR", 20),
    ("EISDIR", 21),
    ("EINVAL", 22),
    ("ENFILE", 23),
    ("EMFILE", 24),
    ("ENOTTY", 25),
    ("ETXTBSY", 26),
    ("EFBIG", 27),
    ("ENOSPC", 28),
    ("ESPIPE", 29),
    ("EROFS", 30),
    ("EMLINK", 31),
    ("EPIPE", 32),
    ("EDOM", 33),
    ("ERANGE", 34),
    ("EDEADLK", 35),
    ("EDEADLOCK", 35),
    ("ENAMETOOLONG", 36),
    ("ENOLCK", 37),
    ("ENOSYS", 38),
    ("ENOTEMPTY", 39),
    ("ELOOP", 40),
    ("ENOMSG", 42),
    ("EIDRM", 43),
    ("ENODATA", 61),
    ("ETIME", 62),
    ("ENOLINK", 67),
    ("EPROTO", 71),
    ("EBADMSG", 74),
    ("EOVERFLOW", 75),
    ("EILSEQ", 84),
    ("ENOTSOCK", 88),
    ("EDESTADDRREQ", 89),
    ("EMSGSIZE", 90),
    ("EPROTOTYPE", 91),
    ("ENOPROTOOPT", 92),
    ("EPROTONOSUPPORT", 93),
    ("ESOCKTNOSUPPORT", 94),
    ("ENOTSUP", 95),
    ("EOPNOTSUPP", 95),
    ("EPFNOSUPPORT", 96),
    ("EAFNOSUPPORT", 97),
    ("EADDRINUSE", 98),
    ("EADDRNOTAVAIL", 99),
    ("ENETDOWN", 100),
    ("ENETUNREACH", 101),
    ("ENETRESET", 102),
    ("ECONNABORTED", 103),
    ("ECONNRESET", 104),
    ("ENOBUFS", 105),
    ("EISCONN", 106),
    ("ENOTCONN", 107),
    ("ESHUTDOWN", 108),
    ("ETOOMANYREFS", 109),
    ("ETIMEDOUT", 110),
    ("ECONNREFUSED", 111),
    ("EHOSTDOWN", 112),
    ("EHOSTUNREACH", 113),
    ("EALREADY", 114),
    ("EINPROGRESS", 115),
    ("ESTALE", 116),
    ("EREMOTEIO", 121),
    ("EDQUOT", 122),
    ("ECANCELED", 125),
    ("EOWNERDEAD", 130),
    ("ENOTRECOVERABLE", 131),
];

pub(super) fn stdlib_constant(full: &str) -> Option<Value> {
    if let Some(v) = six_constant(full) {
        return Some(v);
    }
    if let Some(v) = re_calls::re_constant(full) {
        return Some(v);
    }
    if let Some(v) = signature::constant(full) {
        return Some(v);
    }
    if let Some(name) = full.strip_prefix("os.")
        && let Some((_, v)) = OS_OPEN_FLAGS.iter().find(|(n, _)| *n == name)
    {
        return Some(Value::Int(*v));
    }
    if let Some(name) = full.strip_prefix("errno.")
        && let Some((_, v)) = ERRNO_CODES.iter().find(|(n, _)| *n == name)
    {
        return Some(Value::Int(*v));
    }
    match full {
        "math.pi" => return Some(Value::Float(std::f64::consts::PI)),
        "math.e" => return Some(Value::Float(std::f64::consts::E)),
        "math.tau" => return Some(Value::Float(std::f64::consts::TAU)),
        "math.inf" => return Some(Value::Float(f64::INFINITY)),
        "math.nan" => return Some(Value::Float(f64::NAN)),
        // POSIX values, as `os.path` (docs/SIMULATION.md).
        "os.sep" | "os.path.sep" | "posixpath.sep" => return Some(Value::str("/")),
        "os.extsep" | "os.path.extsep" | "os.curdir" | "os.path.curdir" => {
            return Some(Value::str("."));
        }
        "os.pardir" | "os.path.pardir" => return Some(Value::str("..")),
        "os.altsep" | "os.path.altsep" => return Some(Value::None),
        "os.pathsep" | "os.path.pathsep" => return Some(Value::str(":")),
        "os.linesep" => return Some(Value::str("\n")),
        "os.devnull" | "os.path.devnull" => return Some(Value::str("/dev/null")),
        // The platform the simulation assumes (docs/SIMULATION.md).
        "os.name" => return Some(Value::str("posix")),
        "sys.platform" => return Some(Value::str("linux")),
        "sys.byteorder" => return Some(Value::str("little")),
        "sys.maxsize" => return Some(Value::Int(i64::MAX)),
        "sys.version_info.major" => return Some(Value::Int(3)),
        // Linux values of plain int and bytes constants (CPython 3.13).
        "os.SEEK_SET" | "io.SEEK_SET" => return Some(Value::Int(0)),
        "os.SEEK_CUR" | "io.SEEK_CUR" => return Some(Value::Int(1)),
        "os.SEEK_END" | "io.SEEK_END" => return Some(Value::Int(2)),
        "os.F_OK" => return Some(Value::Int(0)),
        "os.X_OK" => return Some(Value::Int(1)),
        "os.W_OK" => return Some(Value::Int(2)),
        "os.R_OK" => return Some(Value::Int(4)),
        // Levels of `logging` (plain ints in CPython).
        "logging.NOTSET" => return Some(Value::Int(0)),
        "logging.DEBUG" => return Some(Value::Int(10)),
        "logging.INFO" => return Some(Value::Int(20)),
        "logging.WARNING" | "logging.WARN" => return Some(Value::Int(30)),
        "logging.ERROR" => return Some(Value::Int(40)),
        "logging.CRITICAL" | "logging.FATAL" => return Some(Value::Int(50)),
        "subprocess.PIPE" => return Some(Value::Int(-1)),
        "subprocess.STDOUT" => return Some(Value::Int(-2)),
        "subprocess.DEVNULL" => return Some(Value::Int(-3)),
        "select.POLLIN" => return Some(Value::Int(1)),
        "select.POLLPRI" => return Some(Value::Int(2)),
        "select.POLLOUT" => return Some(Value::Int(4)),
        "select.POLLERR" => return Some(Value::Int(8)),
        "select.POLLHUP" => return Some(Value::Int(16)),
        "select.POLLNVAL" => return Some(Value::Int(32)),
        "codecs.BOM_UTF8" => return Some(super::bytes::value(b"\xef\xbb\xbf")),
        "codecs.BOM_UTF16_LE" | "codecs.BOM_UTF16" | "codecs.BOM" | "codecs.BOM_LE" => {
            return Some(super::bytes::value(b"\xff\xfe"));
        }
        "codecs.BOM_UTF16_BE" | "codecs.BOM_BE" => return Some(super::bytes::value(b"\xfe\xff")),
        "codecs.BOM_UTF32_LE" | "codecs.BOM_UTF32" => {
            return Some(super::bytes::value(b"\xff\xfe\x00\x00"));
        }
        "codecs.BOM_UTF32_BE" => return Some(super::bytes::value(b"\x00\x00\xfe\xff")),
        "string.ascii_lowercase" => return Some(Value::str("abcdefghijklmnopqrstuvwxyz")),
        "string.ascii_uppercase" => return Some(Value::str("ABCDEFGHIJKLMNOPQRSTUVWXYZ")),
        "urllib.parse.scheme_chars" => {
            return Some(Value::str(
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789+-.",
            ));
        }
        "string.ascii_letters" => {
            return Some(Value::str(
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ",
            ));
        }
        "string.digits" => return Some(Value::str("0123456789")),
        "string.hexdigits" => return Some(Value::str("0123456789abcdefABCDEF")),
        "string.octdigits" => return Some(Value::str("01234567")),
        "string.punctuation" => return Some(Value::str("!\"#$%&'()*+,-./:;<=>?@[\\]^_`{|}~")),
        "string.whitespace" => return Some(Value::str(" \t\n\r\x0b\x0c")),
        "string.printable" => {
            return Some(Value::str(
                "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ!\"#$%&'()*+,-./:;<=>?@[\\]^_`{|}~ \t\n\r\x0b\x0c",
            ));
        }
        _ => {}
    }
    let name = full.strip_prefix("decimal.")?;
    super::decimal::Rounding::from_name(name).map(|_| Value::str(name))
}

fn kw_ints(
    args: &[Value],
    kwargs: &[(String, Value)],
    names: &[&str],
) -> Result<Vec<Option<i64>>, Flow> {
    let mut out = vec![None; names.len()];
    if args.len() > names.len() {
        // `datetime(..., tzinfo)` and `fold` follow the int fields.
        return Err(value::unknown(
            "these date/time arguments (tzinfo, fold) are outside the simulation subset",
        ));
    }
    let as_int = |v: &Value| -> Result<i64, Flow> {
        match v {
            Value::Int(i) => Ok(*i),
            Value::Bool(b) => Ok(*b as i64),
            Value::Float(_) => Err(value::unknown(
                "float arguments here are outside the simulation subset",
            )),
            other => Err(value::raise(
                "TypeError",
                &format!(
                    "'{}' object cannot be interpreted as an integer",
                    other.type_name()
                ),
            )),
        }
    };
    for (i, a) in args.iter().enumerate() {
        out[i] = Some(as_int(a)?);
    }
    for (k, v) in kwargs {
        if k == "tzinfo" || k == "fold" {
            return Err(value::unknown(format!(
                "{k}= (aware datetimes) is outside the simulation subset"
            )));
        }
        let Some(i) = names.iter().position(|n| n == k) else {
            return Err(value::raise(
                "TypeError",
                &format!("'{k}' is an invalid keyword argument"),
            ));
        };
        if out[i].is_some() {
            return Err(value::raise(
                "TypeError",
                &format!("argument for function given by name ('{k}') and position"),
            ));
        }
        out[i] = Some(as_int(v)?);
    }
    Ok(out)
}

pub fn stdlib_construct(name: &str, args: &[Value], kwargs: &[(String, Value)]) -> Flow {
    use super::dates::{Date, DateTime, TimeDelta};
    use super::decimal::Dec;
    let bad = |msg: String| value::raise("ValueError", &msg);
    if let Some(func) = name.strip_prefix("math.") {
        return math_call(func, args, kwargs);
    }
    match name {
        "decimal.Decimal" => {
            if !kwargs.is_empty() {
                return value::unknown("Decimal(context=...) is outside the simulation subset");
            }
            match args {
                [] => value::dec_flow(Ok(Dec::zero())),
                [Value::Str(s)] => value::dec_flow(Dec::parse(s)),
                [Value::Int(i)] => value::dec_flow(Ok(Dec::from_i64(*i))),
                [Value::Bool(b)] => value::dec_flow(Ok(Dec::from_i64(*b as i64))),
                [Value::Float(x)] => value::dec_flow(Dec::from_f64(*x)),
                [d @ Value::Decimal(_)] => Flow::Value(d.clone()),
                [other] => value::raise(
                    "TypeError",
                    &format!(
                        "conversion from {} to Decimal is not supported",
                        other.type_name()
                    ),
                ),
                _ => value::raise("TypeError", "Decimal() takes at most 2 arguments"),
            }
        }
        "datetime.date" => match kw_ints(args, kwargs, &["year", "month", "day"]) {
            Ok(v) => match (v[0], v[1], v[2]) {
                (Some(y), Some(m), Some(d)) => match Date::new(y, m, d) {
                    Ok(d) => Flow::Value(Value::Date(d)),
                    Err(e) => bad(e),
                },
                _ => value::raise("TypeError", "date() missing required argument"),
            },
            Err(e) => e,
        },
        "datetime.datetime" => match kw_ints(
            args,
            kwargs,
            &[
                "year",
                "month",
                "day",
                "hour",
                "minute",
                "second",
                "microsecond",
            ],
        ) {
            Ok(v) => match (v[0], v[1], v[2]) {
                (Some(y), Some(m), Some(d)) => match Date::new(y, m, d).and_then(|date| {
                    DateTime::new(
                        date,
                        v[3].unwrap_or(0),
                        v[4].unwrap_or(0),
                        v[5].unwrap_or(0),
                        v[6].unwrap_or(0),
                    )
                }) {
                    Ok(d) => Flow::Value(Value::DateTime(d)),
                    Err(e) => bad(e),
                },
                _ => value::raise("TypeError", "datetime() missing required argument"),
            },
            Err(e) => e,
        },
        "datetime.timedelta" => match kw_ints(args, kwargs, &super::enums::TIMEDELTA_ARGS) {
            Ok(v) => {
                let vals: [i64; 7] = std::array::from_fn(|i| v[i].unwrap_or(0));
                match TimeDelta::from_us(super::enums::timedelta_us(&vals)) {
                    Some(td) => Flow::Value(Value::TimeDelta(td)),
                    None => value::raise(
                        "OverflowError",
                        "days=1000000000; must have magnitude <= 999999999",
                    ),
                }
            }
            Err(e) => e,
        },
        "datetime.date.fromisoformat" | "datetime.datetime.fromisoformat" => match args {
            [Value::Str(s)] if kwargs.is_empty() => {
                if name.ends_with("date.fromisoformat") {
                    match Date::parse(s) {
                        Ok(d) => Flow::Value(Value::Date(d)),
                        Err(e) => bad(e),
                    }
                } else {
                    match DateTime::parse(s) {
                        Ok(d) => Flow::Value(Value::DateTime(d)),
                        Err(e) => bad(e),
                    }
                }
            }
            _ => value::unknown(
                "fromisoformat with these arguments is outside the simulation subset",
            ),
        },
        _ => value::unknown(format!("{name}() is outside the simulation subset")),
    }
}

/// Whether a dotted name is in a standard-library module that the analyzed
/// code does not define itself.
/// Standard-library calls that read the containers they are given and do
/// not change them (`subprocess.run(cmd)`, `random.choice(items)`).
/// `asyncio.to_thread(func, *args, **kwargs)`, `anyio.to_thread.run_sync(
/// func, *args)` and `run_in_threadpool(func, *args, **kwargs)`: an
/// awaitable that calls `func` when awaited. `None` for other calls, for a
/// value that is not a function or a class, or for arguments not known.
fn thread_call(callee: &str, args: &[Val], kwargs: &[(String, Val)]) -> Option<Value> {
    let kwargs: Vec<(String, Val)> = match callee {
        "asyncio.to_thread"
        | "starlette.concurrency.run_in_threadpool"
        | "fastapi.concurrency.run_in_threadpool" => kwargs.to_vec(),
        // Its own options; the function gets no keyword arguments.
        "anyio.to_thread.run_sync" => {
            if kwargs.iter().any(|(k, _)| {
                !matches!(k.as_str(), "abandon_on_cancel" | "cancellable" | "limiter")
            }) {
                return None;
            }
            Vec::new()
        }
        _ => return None,
    };
    let [Some(func @ (Value::Func(_) | Value::Class(_))), rest @ ..] = args else {
        return None;
    };
    let rest: Vec<Value> = rest.iter().cloned().collect::<Option<_>>()?;
    let kwargs: Vec<(String, Value)> = kwargs
        .into_iter()
        .map(|(k, v)| v.map(|v| (k, v)))
        .collect::<Option<_>>()?;
    Some(asyncprim::deferred_call(func.clone(), rest, kwargs))
}

/// A value one call outside the analyzed code made from plain data
/// (`diskcache.Cache()#1`), or one a class of the standard library made
/// from anything (`threading.Thread(target=self._run)#1`): not an object
/// of the analyzed code, so the call graph's guess of a method of the
/// analyzed code for it is not what runs.
fn made_outside(o: &value::Object) -> bool {
    if !value::is_external(&o.class) {
        return false;
    }
    let label = value::placeholder_label(&o.class);
    let Some(open) = label.find('(') else {
        return false;
    };
    let (callee, rest) = label.split_at(open);
    if callee.is_empty()
        || !callee
            .split('.')
            .all(|p| !p.is_empty() && p.chars().all(|c| c == '_' || c.is_alphanumeric()))
        || (value::has_opaque_args(o) && !foreign_stdlib_class(callee))
    {
        return false;
    }
    let Some((call, n)) = rest.rsplit_once(")#") else {
        return false;
    };
    if n.is_empty() || !n.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    // The first parenthesis closes only at the end: one call, not a chain.
    let mut level = 0usize;
    for (i, c) in call.char_indices() {
        match c {
            '(' => level += 1,
            ')' => {
                level = level.saturating_sub(1);
                if level == 0 && i + 1 < call.len() {
                    return false;
                }
            }
            _ => {}
        }
    }
    level == 1
}

/// Standard-library calls that do not change the containers given to them
/// (they may read them or keep references to them).
fn keeps_arguments(callee: &str) -> bool {
    const CALLS: &[&str] = &[
        "subprocess.run",
        "subprocess.Popen",
        "subprocess.check_output",
        "subprocess.check_call",
        "subprocess.call",
        "random.choice",
        "random.choices",
        "random.sample",
        "inspect.getmembers",
        "sqlite3.connect",
        "pathlib.Path",
        "pathlib.PurePath",
        "pathlib.PurePosixPath",
        "threading.Event",
        "json.dumps",
        "json.dump",
        "json.load",
        "json.loads",
        "pickle.dump",
        "pickle.dumps",
        "pickle.load",
        "pickle.loads",
        "html.escape",
        "os.replace",
        "os.rename",
        "os.renames",
        "os.remove",
        "os.unlink",
        "os.rmdir",
        "os.mkdir",
        "os.makedirs",
        "os.stat",
        "os.lstat",
        "os.chmod",
        "os.chown",
        "os.utime",
        "os.symlink",
        "os.link",
        "os.listdir",
        "os.scandir",
        "os.walk",
        "os.execv",
        "os.execve",
        "os.execvp",
        "os.execvpe",
        "shutil.copy",
        "shutil.copy2",
        "shutil.copyfile",
        "shutil.copytree",
        "shutil.move",
        "shutil.rmtree",
        "shutil.which",
        "concurrent.futures.as_completed",
        "concurrent.futures.wait",
        "getopt.getopt",
        "getopt.gnu_getopt",
        "bisect.bisect",
        "bisect.bisect_left",
        "bisect.bisect_right",
        "select.select",
        "argparse.Namespace",
        "urllib.request.Request",
        "urllib.request.ProxyHandler",
        "logging.StreamHandler",
        "logging.FileHandler",
        "logging.LoggerAdapter",
        "weakref.ref",
        "weakref.proxy",
        "zipfile.ZipFile",
        "tarfile.open",
        "csv.reader",
        "csv.writer",
        "csv.DictReader",
        "csv.DictWriter",
        "copy.copy",
        "copy.deepcopy",
        "ast.literal_eval",
        "ast.parse",
        "ast.walk",
        "yaml.safe_load",
        "yaml.safe_load_all",
        "yaml.safe_dump",
        "yaml.dump",
    ];
    const MODULES: &[&str] = &[
        "urllib.parse.",
        "shlex.",
        "hashlib.",
        "base64.",
        "textwrap.",
        "os.path.",
        "itertools.",
        "difflib.",
        "struct.",
        "fnmatch.",
        "zlib.",
        "unicodedata.",
    ];
    CALLS.contains(&callee) || MODULES.iter().any(|m| callee.starts_with(m))
}

/// A module of the standard library available on Linux (not one of its
/// functions or classes).
fn is_stdlib_module(full: &str) -> bool {
    const SUBMODULES: &[&str] = &[
        "os.path",
        "urllib.parse",
        "urllib.request",
        "urllib.error",
        "concurrent.futures",
        "importlib.util",
        "importlib.metadata",
        "importlib.resources",
        "xml.etree.ElementTree",
        "logging.handlers",
        "logging.config",
        "email.utils",
        "http.client",
        "multiprocessing.pool",
        "collections.abc",
    ];
    const NOT_ON_LINUX: &[&str] = &["msvcrt", "winreg", "winsound", "_winapi", "nt"];
    (!full.contains('.') && !NOT_ON_LINUX.contains(&full)) || SUBMODULES.contains(&full)
}

fn is_stdlib_path(snap: &dyn SimEnv, full: &str) -> bool {
    let root = full.split('.').next().unwrap_or(full);
    super::stdlib_names::STDLIB_MODULES.contains(&root) && !snap.enums().has_module(root)
}

/// The attributes of a builtin value (not an object of a class), sorted;
/// `None` for other values.
fn builtin_attr_table(v: &Value) -> Option<&'static [&'static str]> {
    let name = match v {
        Value::None
        | Value::Bool(_)
        | Value::Int(_)
        | Value::BigInt(_)
        | Value::Float(_)
        | Value::Str(_)
        | Value::List(_)
        | Value::Tuple(_)
        | Value::Dict(_)
        | Value::Set(..)
        | Value::Range(..)
        | Value::Slice(_)
        | Value::Decimal(_)
        | Value::Date(_)
        | Value::DateTime(_)
        | Value::TimeDelta(_) => v.type_name(),
        _ => return None,
    };
    super::builtin_attrs::instance_attrs(name)
}

/// Builtin functions a name can hold as a value.
const BUILTIN_FUNCTION_VALUES: &[&str] = &[
    "len", "abs", "repr", "min", "max", "sum", "sorted", "round", "any", "all", "callable", "hex",
    "oct", "bin", "chr", "ord", "pow", "divmod", "iter", "next",
];

fn builtin_func(name: &str) -> Value {
    Value::Func(std::rc::Rc::new(value::FuncVal {
        symbol: format!("<builtin>.{name}"),
        captured: Vec::new(),
        bound: None,
        raw: false,
        lambda: None,
        partial: Vec::new(),
        partial_kwargs: Vec::new(),
        attrs: Default::default(),
    }))
}

/// Methods of int and float without arguments.
/// Public attributes of `int`, `bool` and `float` in any Python 3 version
/// the analyzed code may run on; any other name raises `AttributeError`.
const NUMBER_ATTRS: &[&str] = &[
    "as_integer_ratio",
    "bit_count",
    "bit_length",
    "conjugate",
    "denominator",
    "from_bytes",
    "from_number",
    "fromhex",
    "hex",
    "imag",
    "is_integer",
    "numerator",
    "real",
    "to_bytes",
];

fn number_method(v: &Value, method: &str) -> Option<Flow> {
    use num_bigint::BigInt;
    use num_traits::Signed;
    let int = match v {
        Value::Int(i) => Some(BigInt::from(*i)),
        Value::Bool(b) => Some(BigInt::from(*b as i64)),
        Value::BigInt(b) => Some((**b).clone()),
        _ => None,
    };
    Some(match (int, v, method) {
        (Some(i), _, "bit_length") => Flow::Value(Value::Int(i.abs().bits() as i64)),
        (Some(i), _, "bit_count") => Flow::Value(Value::Int(
            i.abs()
                .to_u64_digits()
                .1
                .iter()
                .map(|d| d.count_ones() as i64)
                .sum(),
        )),
        (Some(_), _, "is_integer") => Flow::Value(Value::Bool(true)),
        (Some(_), Value::Bool(b), "conjugate") => Flow::Value(Value::Int(*b as i64)),
        (Some(_), _, "conjugate") => Flow::Value(v.clone()),
        (None, Value::Float(f), "is_integer") => {
            Flow::Value(Value::Bool(f.is_finite() && f.fract() == 0.0))
        }
        (None, Value::Float(f), "conjugate") => Flow::Value(Value::Float(*f)),
        _ => return None,
    })
}

/// Messages of exceptions the evaluator raises itself that are verified to
/// match CPython's wording, so a handler can bind the exception object.
/// An object that stands for a value the run does not know (from outside
/// the analyzed code, or an input made up from the attributes read).
fn is_placeholder_value(v: &Value) -> bool {
    matches!(v, Value::Object(o) if value::is_placeholder(&o.class))
}

/// The standard phrase of an HTTP status code, where it is the same in
/// every Python version.
fn http_phrase(code: u16) -> Option<&'static str> {
    Some(match code {
        400 => "Bad Request",
        401 => "Unauthorized",
        402 => "Payment Required",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        406 => "Not Acceptable",
        408 => "Request Timeout",
        409 => "Conflict",
        410 => "Gone",
        415 => "Unsupported Media Type",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => return None,
    })
}

fn trusted_message(exc: &str, msg: &str) -> bool {
    matches!(
        (exc, msg),
        (
            "ZeroDivisionError",
            "division by zero"
                | "float division by zero"
                | "integer modulo by zero"
                | "float modulo by zero"
                | "float floor division by zero"
                | "integer division or modulo by zero"
        ) | (
            "IndexError",
            "list index out of range"
                | "tuple index out of range"
                | "string index out of range"
                | "pop from empty list"
                | "range object index out of range"
        ) | ("RuntimeError", "generator raised StopIteration")
    ) || (exc == "ValueError" && msg.starts_with("invalid literal for int() with base "))
        || (exc == "UnboundLocalError" && msg.starts_with("cannot access local variable '"))
        || (exc == "NameError" && msg.starts_with("name '") && msg.ends_with("' is not defined"))
        || (exc == "ValueError" && msg.starts_with("could not convert string to float: "))
        || (exc == "AttributeError"
            && msg.starts_with("'_thread._local' object has no attribute '"))
        // A method or attribute a builtin type lacks, as CPython words it
        // (`'int' object has no attribute 'get'`, a JSON body that is a
        // number); the suggestion CPython adds is part of the traceback,
        // not of the message.
        || (exc == "AttributeError" && {
            const BUILTIN: [&str; 11] = [
                "int", "float", "bool", "NoneType", "str", "bytes", "list", "dict", "tuple",
                "set", "frozenset",
            ];
            BUILTIN.iter().any(|t| {
                msg.strip_prefix(&format!("'{t}' object has no attribute '"))
                    .and_then(|rest| rest.strip_suffix('\''))
                    .is_some_and(|name| {
                        !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_')
                    })
            })
        })
        || super::bytes::trusted_message(exc, msg)
        || (exc == "ValueError"
            && matches!(
                msg,
                "I/O operation on closed file" | "I/O operation on closed file."
            ))
        || (exc == "ValueError"
            && (msg.starts_with("Negative seek position ")
                || msg.starts_with("Negative size value ")))
        || matches!(
            (exc, msg),
            ("RuntimeError", "Lock is not acquired.")
                | ("ValueError", "BoundedSemaphore released too many times")
        )
        || (exc == "TypeError" && msg.starts_with("not expecting type '<class '"))
        || (exc == "TypeError"
            && (msg.starts_with("string argument expected, got '")
                || msg.starts_with("a bytes-like object is required, not '")))
}

fn special_method(obj: &Value, method: &str, args: &[Value], kwargs: &[(String, Value)]) -> Flow {
    use super::dates::DateTime;
    use super::decimal::Rounding;
    let no_kwargs = kwargs.is_empty();
    match (obj, method, args) {
        (Value::Decimal(d), "quantize", [Value::Decimal(e)]) => {
            let mode = match kwargs {
                [] => Rounding::HalfEven,
                [(k, Value::Str(r))] if k == "rounding" => match Rounding::from_name(r) {
                    Some(m) => m,
                    None => {
                        return value::raise(
                            "TypeError",
                            "valid values for rounding are: [ROUND_CEILING, ROUND_FLOOR, ROUND_UP, ROUND_DOWN, ROUND_HALF_UP, ROUND_HALF_DOWN, ROUND_HALF_EVEN, ROUND_05UP]",
                        );
                    }
                },
                _ => {
                    return value::unknown(
                        "quantize arguments other than rounding= are outside the subset",
                    );
                }
            };
            value::dec_flow(d.quantize(e.exp, mode))
        }
        (Value::Decimal(d), "normalize", []) if no_kwargs => value::dec_flow(d.normalize()),
        (Value::Decimal(d), "is_zero", []) if no_kwargs => Flow::Value(Value::Bool(d.is_zero())),
        (Value::Date(d), "weekday", []) if no_kwargs => Flow::Value(Value::Int(d.weekday())),
        (Value::Date(d), "isoweekday", []) if no_kwargs => Flow::Value(Value::Int(d.weekday() + 1)),
        (Value::Date(d), "isoformat", []) if no_kwargs => Flow::Value(Value::str(&d.to_string())),
        (Value::Date(d), "toordinal", []) if no_kwargs => Flow::Value(Value::Int(d.ordinal())),
        (Value::DateTime(d), "date", []) if no_kwargs => Flow::Value(Value::Date(d.date)),
        (Value::DateTime(d), "weekday", []) if no_kwargs => {
            Flow::Value(Value::Int(d.date.weekday()))
        }
        (Value::DateTime(d), "isoweekday", []) if no_kwargs => {
            Flow::Value(Value::Int(d.date.weekday() + 1))
        }
        (Value::DateTime(d), "isoformat", []) if no_kwargs => {
            Flow::Value(Value::str(&d.to_string().replacen(' ', "T", 1)))
        }
        (Value::Date(_) | Value::DateTime(_), "strftime", [Value::Str(fmt)]) if no_kwargs => {
            let dt = match obj {
                Value::Date(d) => DateTime {
                    date: *d,
                    hour: 0,
                    minute: 0,
                    second: 0,
                    micro: 0,
                },
                Value::DateTime(d) => *d,
                _ => unreachable!(),
            };
            match super::dates::strftime(dt, fmt) {
                Some(s) => Flow::Value(Value::str(&s)),
                None => value::unknown(format!(
                    "strftime format {fmt:?} is outside the simulation subset"
                )),
            }
        }
        (Value::Date(d), "replace", []) => match kw_ints(&[], kwargs, &["year", "month", "day"]) {
            Ok(v) => match super::dates::Date::new(
                v[0].unwrap_or(d.year as i64),
                v[1].unwrap_or(d.month as i64),
                v[2].unwrap_or(d.day as i64),
            ) {
                Ok(n) => Flow::Value(Value::Date(n)),
                Err(e) => value::raise("ValueError", &e),
            },
            Err(e) => e,
        },
        (Value::DateTime(d), "replace", []) => {
            match kw_ints(
                &[],
                kwargs,
                &[
                    "year",
                    "month",
                    "day",
                    "hour",
                    "minute",
                    "second",
                    "microsecond",
                ],
            ) {
                Ok(v) => match super::dates::Date::new(
                    v[0].unwrap_or(d.date.year as i64),
                    v[1].unwrap_or(d.date.month as i64),
                    v[2].unwrap_or(d.date.day as i64),
                )
                .and_then(|date| {
                    DateTime::new(
                        date,
                        v[3].unwrap_or(d.hour as i64),
                        v[4].unwrap_or(d.minute as i64),
                        v[5].unwrap_or(d.second as i64),
                        v[6].unwrap_or(d.micro as i64),
                    )
                }) {
                    Ok(n) => Flow::Value(Value::DateTime(n)),
                    Err(e) => value::raise("ValueError", &e),
                },
                Err(e) => e,
            }
        }
        (Value::TimeDelta(td), "total_seconds", []) if no_kwargs => {
            let us = td.total_us();
            if us.abs() < (1 << 53) {
                Flow::Value(Value::Float(us as f64 / 1e6))
            } else {
                value::unknown("total_seconds() beyond exact float division")
            }
        }
        _ => value::unknown(format!(
            "{}.{method}() with these arguments is outside the simulation subset",
            obj.type_name()
        )),
    }
}

/// Whether a name is bound to a value in the frame (so it is not a module
/// or class reference).
fn shadowed(f: &Frame<'_>, name: &str) -> bool {
    f.env.contains_key(name) || (f.locals.contains(name) && !f.imports.contains_key(name))
}

/// gettext functions and methods that, with no locale active, return the
/// source text.
fn gettext_kind(target: &str) -> Option<&'static str> {
    let method = target
        .strip_prefix("gettext.NullTranslations.")
        .or_else(|| target.strip_prefix("gettext.GNUTranslations."))
        .or_else(|| target.strip_prefix("gettext."))?;
    match method {
        "gettext" => Some("gettext"),
        "ngettext" => Some("ngettext"),
        "pgettext" => Some("pgettext"),
        "npgettext" => Some("npgettext"),
        _ => None,
    }
}

/// Parents of builtin exceptions (CPython's hierarchy) and of the library
/// exceptions the evaluator raises.
fn exception_parents(name: &str) -> &'static [&'static str] {
    match name {
        "ZeroDivisionError" | "OverflowError" | "FloatingPointError" => &["ArithmeticError"],
        "KeyError" | "IndexError" => &["LookupError"],
        "UnicodeError" => &["ValueError"],
        "UnicodeDecodeError" | "UnicodeEncodeError" | "UnicodeTranslateError" => &["UnicodeError"],
        "RecursionError" | "NotImplementedError" | "PythonFinalizationError" => &["RuntimeError"],
        "UnboundLocalError" => &["NameError"],
        "ModuleNotFoundError" => &["ImportError"],
        "IndentationError" => &["SyntaxError"],
        "TabError" => &["IndentationError"],
        "BlockingIOError" | "ChildProcessError" | "ConnectionError" | "FileExistsError"
        | "FileNotFoundError" | "InterruptedError" | "IsADirectoryError" | "NotADirectoryError"
        | "PermissionError" | "ProcessLookupError" | "TimeoutError" => &["OSError"],
        "BrokenPipeError"
        | "ConnectionAbortedError"
        | "ConnectionRefusedError"
        | "ConnectionResetError" => &["ConnectionError"],
        "DeprecationWarning"
        | "PendingDeprecationWarning"
        | "RuntimeWarning"
        | "SyntaxWarning"
        | "UserWarning"
        | "FutureWarning"
        | "ImportWarning"
        | "UnicodeWarning"
        | "BytesWarning"
        | "ResourceWarning"
        | "EncodingWarning" => &["Warning"],
        "FrozenInstanceError" => &["AttributeError"],
        "DivisionByZero" => &["DecimalException", "ZeroDivisionError"],
        "InvalidOperation" => &["DecimalException"],
        "DecimalException" => &["ArithmeticError"],
        "ExceptionGroup" => &["BaseExceptionGroup", "Exception"],
        "ArithmeticError" | "LookupError" | "ValueError" | "TypeError" | "AttributeError"
        | "RuntimeError" | "ImportError" | "OSError" | "NameError" | "AssertionError"
        | "StopIteration" | "StopAsyncIteration" | "BufferError" | "EOFError" | "MemoryError"
        | "ReferenceError" | "SyntaxError" | "SystemError" | "Warning" => &["Exception"],
        "Exception" | "GeneratorExit" | "KeyboardInterrupt" | "SystemExit"
        | "BaseExceptionGroup" => &["BaseException"],
        _ => &[],
    }
}

/// A builtin exception class name (for class bases).
pub(crate) fn is_builtin_exception(name: &str) -> bool {
    is_known_exception(name)
}

fn is_known_exception(name: &str) -> bool {
    !exception_parents(name).is_empty() || matches!(name, "Exception" | "BaseException")
}

/// Whether an exception named `raised` is caught by `except handler`;
/// `None` when the hierarchy of a user-defined exception decides it.
fn exception_matches(raised: &str, handler: &str) -> Option<bool> {
    // Old names of OSError.
    let handler = match handler {
        "IOError" | "EnvironmentError" | "socket.error" | "select.error" | "os.error" => "OSError",
        h => h,
    };
    let raised = raised.rsplit('.').next().unwrap_or(raised);
    let handler = handler.rsplit('.').next().unwrap_or(handler);
    if raised == handler || handler == "BaseException" {
        return Some(true);
    }
    if !is_known_exception(raised) {
        // A user-defined exception: caught by Exception, otherwise unknown.
        return if handler == "Exception" {
            Some(true)
        } else {
            None
        };
    }
    let mut todo = vec![raised];
    while let Some(e) = todo.pop() {
        for p in exception_parents(e) {
            if *p == handler {
                return Some(true);
            }
            todo.push(p);
        }
    }
    // A builtin exception is caught only by builtin ancestors: a class of
    // the analyzed code (even `class MyError(ValueError)`) never catches it.
    Some(false)
}

/// gettext calls modeled without a locale (for the report's stub list).
pub const GETTEXT_CALLS: &[&str] = &[
    "gettext.gettext",
    "gettext.ngettext",
    "gettext.pgettext",
    "gettext.npgettext",
    "gettext.NullTranslations.gettext",
    "gettext.NullTranslations.ngettext",
    "gettext.NullTranslations.pgettext",
    "gettext.NullTranslations.npgettext",
    "gettext.GNUTranslations.gettext",
    "gettext.GNUTranslations.ngettext",
    "gettext.GNUTranslations.pgettext",
    "gettext.GNUTranslations.npgettext",
];

/// Whether a call target is a gettext function modeled without a locale.
pub fn is_gettext(target: &str) -> bool {
    gettext_kind(target).is_some()
}

/// A float argument of a `math` function (int and bool convert exactly).
fn math_float(v: &Value) -> Result<f64, Flow> {
    match v {
        Value::Float(f) => Ok(*f),
        Value::Int(i) if i.unsigned_abs() <= 1 << 53 => Ok(*i as f64),
        Value::Bool(b) => Ok(*b as i64 as f64),
        Value::Int(_) | Value::BigInt(_) => {
            Err(value::unknown("int too large for exact float conversion"))
        }
        other => Err(value::raise(
            "TypeError",
            &format!("must be real number, not {}", other.type_name()),
        )),
    }
}

/// An integer argument of a `math` function.
fn math_int(v: &Value) -> Result<i64, Flow> {
    match v {
        Value::Int(i) => Ok(*i),
        Value::Bool(b) => Ok(*b as i64),
        Value::BigInt(_) => Err(value::unknown("integer argument beyond i64")),
        other => Err(value::raise(
            "TypeError",
            &format!(
                "'{}' object cannot be interpreted as an integer",
                other.type_name()
            ),
        )),
    }
}

/// A float result of a `math` function: CPython raises on overflow.
fn math_result(f: f64, inputs_finite: bool) -> Flow {
    if f.is_infinite() && inputs_finite {
        value::raise("OverflowError", "math range error")
    } else if f.is_nan() && inputs_finite {
        value::raise("ValueError", "math domain error")
    } else {
        Flow::Value(Value::Float(f))
    }
}

/// Exact sum of floats (Shewchuk), as `math.fsum`.
fn fsum(items: &[f64]) -> f64 {
    let mut partials: Vec<f64> = Vec::new();
    for &x in items {
        let mut x = x;
        let mut i = 0;
        for j in 0..partials.len() {
            let mut y = partials[j];
            if x.abs() < y.abs() {
                std::mem::swap(&mut x, &mut y);
            }
            let hi = x + y;
            let lo = y - (hi - x);
            if lo != 0.0 {
                partials[i] = lo;
                i += 1;
            }
            x = hi;
        }
        partials.truncate(i);
        partials.push(x);
    }
    // Round-half-even correction of the final sum, as CPython.
    let mut n = partials.len();
    if n == 0 {
        return 0.0;
    }
    n -= 1;
    let mut hi = partials[n];
    let mut lo = 0.0;
    while n > 0 {
        let x = hi;
        n -= 1;
        let y = partials[n];
        hi = x + y;
        let yr = hi - x;
        lo = y - yr;
        if lo != 0.0 {
            break;
        }
    }
    if n > 0 && ((lo < 0.0 && partials[n - 1] < 0.0) || (lo > 0.0 && partials[n - 1] > 0.0)) {
        let y = lo * 2.0;
        let x = hi + y;
        let yr = x - hi;
        if y == yr {
            hi = x;
        }
    }
    hi
}

/// Keyword arguments of str methods, moved to their positions.
///
/// Only the methods whose parameters have names in CPython accept them;
/// the others raise `TypeError` like CPython.
fn str_keywords(
    method: &str,
    mut args: Vec<Value>,
    kwargs: &[(String, Value)],
) -> Result<Vec<Value>, Flow> {
    let (names, defaults): (&[&str], Vec<Value>) = match method {
        "split" | "rsplit" => (&["sep", "maxsplit"], vec![Value::None, Value::Int(-1)]),
        "splitlines" => (&["keepends"], vec![Value::Bool(false)]),
        "expandtabs" => (&["tabsize"], vec![Value::Int(8)]),
        "replace" => (&["old", "new", "count"], vec![Value::Int(-1)]),
        _ if value::is_str_method(method) => {
            return Err(value::raise(
                "TypeError",
                &format!("str.{method}() takes no keyword arguments"),
            ));
        }
        _ => {
            return Err(Flow::Unknown(format!(
                "str.{method}() is outside the simulation subset"
            )));
        }
    };
    // `replace` takes `old` and `new` by position only.
    let first_named = if method == "replace" { 2 } else { 0 };
    let mut slots: Vec<Option<Value>> = args.drain(..).map(Some).collect();
    if slots.len() > names.len() {
        return Err(Flow::Unknown(format!(
            "str.{method}() with these arguments is outside the subset"
        )));
    }
    slots.resize(names.len(), None);
    for (key, v) in kwargs {
        let Some(i) = names
            .iter()
            .position(|n| n == key)
            .filter(|&i| i >= first_named)
        else {
            return Err(value::raise(
                "TypeError",
                &format!("{method}() got an unexpected keyword argument '{key}'"),
            ));
        };
        if slots[i].is_some() {
            return Err(value::raise(
                "TypeError",
                &format!(
                    "argument for {method}() given by name ('{key}') and position ({})",
                    i + 1
                ),
            ));
        }
        slots[i] = Some(v.clone());
    }
    let required = names.len() - defaults.len();
    let mut out = Vec::new();
    for (i, slot) in slots.into_iter().enumerate() {
        match slot {
            Some(v) => out.push(v),
            None if i >= required => out.push(defaults[i - required].clone()),
            None => {
                return Err(Flow::Unknown(format!(
                    "str.{method}() with these arguments is outside the subset"
                )));
            }
        }
    }
    Ok(out)
}

/// `math` functions with several arguments, keywords or iterables.
fn math_multi(func: &str, args: &[Value], kwargs: &[(String, Value)]) -> Option<Flow> {
    let flow = (|| -> Result<Flow, Flow> {
        let no_kwargs = || {
            if kwargs.is_empty() {
                Ok(())
            } else {
                Err(value::raise(
                    "TypeError",
                    &format!("math.{func}() takes no keyword arguments"),
                ))
            }
        };
        let arity = |n: usize| {
            if args.len() == n {
                Ok(())
            } else {
                Err(value::unknown(format!(
                    "math.{func}() with {} arguments",
                    args.len()
                )))
            }
        };
        Ok(match func {
            "isclose" => {
                arity(2)?;
                let (a, b) = (math_float(&args[0])?, math_float(&args[1])?);
                let (mut rel, mut abs) = (1e-9, 0.0);
                for (k, v) in kwargs {
                    match k.as_str() {
                        "rel_tol" => rel = math_float(v)?,
                        "abs_tol" => abs = math_float(v)?,
                        _ => return Err(value::unknown(format!("math.isclose({k}=...)"))),
                    }
                }
                if rel < 0.0 || abs < 0.0 {
                    return Err(value::raise(
                        "ValueError",
                        "tolerances must be non-negative",
                    ));
                }
                let close = a == b
                    || (!a.is_infinite()
                        && !b.is_infinite()
                        && ((b - a).abs() <= (rel * b).abs()
                            || (b - a).abs() <= (rel * a).abs()
                            || (b - a).abs() <= abs));
                Flow::Value(Value::Bool(close))
            }
            "log" => {
                no_kwargs()?;
                let ln = |v: &Value| -> Result<f64, Flow> {
                    let x = math_float(v)?;
                    if x <= 0.0 || x.is_nan() {
                        return Err(value::raise("ValueError", "math domain error"));
                    }
                    Ok(x.ln())
                };
                match args {
                    [x] => Flow::Value(Value::Float(ln(x)?)),
                    [x, base] => {
                        let (n, d) = (ln(x)?, ln(base)?);
                        if d == 0.0 {
                            return Err(value::raise(
                                "ZeroDivisionError",
                                "float division by zero",
                            ));
                        }
                        Flow::Value(Value::Float(n / d))
                    }
                    _ => return Err(value::unknown("math.log() arguments")),
                }
            }
            "log10" | "log2" => {
                no_kwargs()?;
                arity(1)?;
                let x = math_float(&args[0])?;
                if x <= 0.0 || x.is_nan() {
                    return Err(value::raise("ValueError", "math domain error"));
                }
                Flow::Value(Value::Float(if func == "log10" {
                    x.log10()
                } else {
                    x.log2()
                }))
            }
            "exp" => {
                no_kwargs()?;
                arity(1)?;
                let x = math_float(&args[0])?;
                math_result(x.exp(), x.is_finite())
            }
            "degrees" | "radians" => {
                no_kwargs()?;
                arity(1)?;
                let x = math_float(&args[0])?;
                let factor = if func == "degrees" {
                    180.0 / std::f64::consts::PI
                } else {
                    std::f64::consts::PI / 180.0
                };
                Flow::Value(Value::Float(x * factor))
            }
            "pow" => {
                no_kwargs()?;
                arity(2)?;
                let (x, y) = (math_float(&args[0])?, math_float(&args[1])?);
                if x == 0.0 && y < 0.0 {
                    return Err(value::raise("ValueError", "math domain error"));
                }
                if x < 0.0 && y.fract() != 0.0 && y.is_finite() {
                    return Err(value::raise("ValueError", "math domain error"));
                }
                math_result(x.powf(y), x.is_finite() && y.is_finite())
            }
            "copysign" => {
                no_kwargs()?;
                arity(2)?;
                Flow::Value(Value::Float(
                    math_float(&args[0])?.copysign(math_float(&args[1])?),
                ))
            }
            "hypot" => {
                no_kwargs()?;
                match args {
                    [] => Flow::Value(Value::Float(0.0)),
                    [x] => Flow::Value(Value::Float(math_float(x)?.abs())),
                    [x, y] => Flow::Value(Value::Float(math_float(x)?.hypot(math_float(y)?))),
                    _ => {
                        return Err(value::unknown(
                            "math.hypot() with more than two coordinates",
                        ));
                    }
                }
            }
            "fsum" => {
                no_kwargs()?;
                arity(1)?;
                let items = value::iterate(&args[0])?;
                let floats = items
                    .iter()
                    .map(math_float)
                    .collect::<Result<Vec<_>, _>>()?;
                let total = fsum(&floats);
                math_result(total, floats.iter().all(|f| f.is_finite()))
            }
            "gcd" => {
                no_kwargs()?;
                let mut g: i64 = 0;
                for a in args {
                    let mut a = math_int(a)?.unsigned_abs();
                    let mut b = g.unsigned_abs();
                    while b != 0 {
                        (a, b) = (b, a % b);
                    }
                    g = i64::try_from(a).map_err(|_| value::unknown("gcd beyond i64"))?;
                }
                Flow::Value(Value::Int(g))
            }
            "factorial" => {
                no_kwargs()?;
                arity(1)?;
                if let Value::Float(_) = &args[0] {
                    return Err(value::raise(
                        "TypeError",
                        "'float' object cannot be interpreted as an integer",
                    ));
                }
                let n = math_int(&args[0])?;
                if n < 0 {
                    return Err(value::raise(
                        "ValueError",
                        "factorial() not defined for negative values",
                    ));
                }
                if n > 1000 {
                    return Err(value::unknown("math.factorial() beyond 1000"));
                }
                let mut acc = Value::Int(1);
                for i in 2..=n {
                    acc = flow_value(value::binop(BinOp::Mul, &acc, &Value::Int(i)))?;
                }
                Flow::Value(acc)
            }
            "comb" | "perm" => {
                no_kwargs()?;
                let n = math_int(args.first().ok_or_else(|| value::unknown("math.comb()"))?)?;
                let k = match args.get(1) {
                    Some(k) => math_int(k)?,
                    None if func == "perm" => n,
                    None => return Err(value::unknown("math.comb() arguments")),
                };
                if args.len() > 2 {
                    return Err(value::unknown("math.comb() arguments"));
                }
                if n < 0 {
                    return Err(value::raise(
                        "ValueError",
                        "n must be a non-negative integer",
                    ));
                }
                if k < 0 {
                    return Err(value::raise(
                        "ValueError",
                        "k must be a non-negative integer",
                    ));
                }
                if k > n {
                    return Ok(Flow::Value(Value::Int(0)));
                }
                if k > 1000 {
                    return Err(value::unknown(format!("math.{func}() with k beyond 1000")));
                }
                let k = if func == "comb" { k.min(n - k) } else { k };
                let mut acc = Value::Int(1);
                for i in 0..k {
                    acc = flow_value(value::binop(BinOp::Mul, &acc, &Value::Int(n - i)))?;
                    if func == "comb" {
                        acc = flow_value(value::binop(BinOp::FloorDiv, &acc, &Value::Int(i + 1)))?;
                    }
                }
                Flow::Value(acc)
            }
            "prod" => {
                arity(1)?;
                let mut acc = Value::Int(1);
                for (k, v) in kwargs {
                    match k.as_str() {
                        "start" => acc = v.clone(),
                        _ => return Err(value::unknown(format!("math.prod({k}=...)"))),
                    }
                }
                for item in value::iterate(&args[0])? {
                    acc = flow_value(value::binop(BinOp::Mul, &acc, &item))?;
                }
                Flow::Value(acc)
            }
            _ => return Ok(Flow::Unknown(String::new())),
        })
    })();
    match flow {
        Ok(Flow::Unknown(r)) if r.is_empty() => None,
        Ok(f) | Err(f) => Some(f),
    }
}

fn flow_value(flow: Flow) -> Result<Value, Flow> {
    match flow {
        Flow::Value(v) => Ok(v),
        other => Err(other),
    }
}

fn math_call(func: &str, args: &[Value], kwargs: &[(String, Value)]) -> Flow {
    if let Some(flow) = math_multi(func, args, kwargs) {
        return flow;
    }
    let [x] = args else {
        return value::raise(
            "TypeError",
            &format!(
                "math.{func}() takes exactly one argument ({} given)",
                args.len()
            ),
        );
    };
    if !kwargs.is_empty() {
        return value::raise(
            "TypeError",
            &format!("math.{func}() takes no keyword arguments"),
        );
    }
    if let (Value::Int(_) | Value::Bool(_), "ceil" | "floor" | "trunc") = (x, func) {
        return value::to_int(x);
    }
    let f = match x {
        Value::Float(f) => *f,
        Value::Int(i) if i.unsigned_abs() <= 1 << 53 => *i as f64,
        Value::Bool(b) => *b as i64 as f64,
        Value::Int(_) => return value::unknown("int too large for exact float conversion"),
        other => {
            return value::raise(
                "TypeError",
                &format!("must be real number, not {}", other.type_name()),
            );
        }
    };
    let to_int = |f: f64| -> Flow {
        if f.is_nan() {
            value::raise("ValueError", "cannot convert float NaN to integer")
        } else if f.is_infinite() {
            value::raise("OverflowError", "cannot convert float infinity to integer")
        } else if f.abs() < 9.2e18 {
            Flow::Value(Value::Int(f as i64))
        } else {
            value::unknown("integer overflow beyond i64 (CPython has arbitrary precision)")
        }
    };
    match func {
        "ceil" => to_int(f.ceil()),
        "floor" => to_int(f.floor()),
        "trunc" => to_int(f.trunc()),
        "isfinite" => Flow::Value(Value::Bool(f.is_finite())),
        "isinf" => Flow::Value(Value::Bool(f.is_infinite())),
        "isnan" => Flow::Value(Value::Bool(f.is_nan())),
        "fabs" => Flow::Value(Value::Float(f.abs())),
        "sqrt" if f < 0.0 => value::raise("ValueError", "math domain error"),
        "sqrt" => Flow::Value(Value::Float(f.sqrt())),
        _ => value::unknown(format!("math.{func}() is outside the simulation subset")),
    }
}

/// Decorators that only choose the kind of a method.
fn is_method_kind_decorator(expr: &Expr) -> bool {
    matches!(
        dotted(expr).as_deref(),
        Some(["property" | "staticmethod" | "classmethod"])
            | Some([.., "setter" | "getter" | "deleter"])
    )
}

/// Decorators that return the function unchanged for the evaluator.
/// Captured-variable key prefix for defaults evaluated when a nested `def` ran.
const DEFAULT_KEY: &str = "\u{0}default:";

/// Reasons that only report a consequence of an earlier unknown value.
/// FNV-1a: the same digest on every platform and in the browser.
fn fnv(text: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        hash = (hash ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn is_derived_reason(reason: &str) -> bool {
    reason.starts_with("unknown predicate")
        || reason.starts_with("unknown iterable")
        || reason.starts_with("unknown operand")
        || reason.starts_with("unknown loop condition")
        || reason.starts_with("unknown assertion")
        || reason.starts_with("unknown test in")
        || reason.starts_with("attribute assignment with an unknown")
        || reason.starts_with("item assignment with an unknown")
        || reason.starts_with("augmented assignment to an attribute of an unknown")
        || reason.contains(" is unknown")
        || reason.starts_with("not reached")
        || reason.contains("stopped before finishing")
        || reason.starts_with("no value for parameter")
}

/// Methods that change their receiver.
const MUTATING_METHODS: &[&str] = &[
    "append",
    "extend",
    "insert",
    "remove",
    "pop",
    "popitem",
    "clear",
    "update",
    "setdefault",
    "add",
    "discard",
    "sort",
    "reverse",
    "appendleft",
    "extendleft",
    "popleft",
    "rotate",
    "move_to_end",
    "subtract",
    "__setitem__",
    "__delitem__",
    "difference_update",
    "intersection_update",
    "symmetric_difference_update",
];

/// A value whose contents a callee can change.
/// `v` is referenced only by the entries of `held` (the arguments of a call
/// that returned) and the record of stub calls it was passed to: no other
/// value, frame or closure can reach it.
fn unreachable_after(v: &Value, held: &[(Option<String>, Value)], stubs: &[StubCall]) -> bool {
    let same = |w: &Value| match (v, w) {
        (Value::List(a), Value::List(b)) => std::rc::Rc::ptr_eq(a, b),
        (Value::Dict(a), Value::Dict(b)) => std::rc::Rc::ptr_eq(a, b),
        (Value::Object(a), Value::Object(b)) => std::rc::Rc::ptr_eq(a, b),
        _ => false,
    };
    let count = match v {
        Value::List(a) => std::rc::Rc::strong_count(a),
        Value::Dict(a) => std::rc::Rc::strong_count(a),
        Value::Object(a) => std::rc::Rc::strong_count(a),
        _ => return false,
    };
    let recorded = stubs
        .iter()
        .flat_map(|c| c.args.iter().flatten())
        .filter(|w| same(w))
        .count();
    count == held.iter().filter(|(_, w)| same(w)).count() + recorded
}

/// A list, dict or object of the analyzed code (not an external value).
/// The dotted origin of `name` when a module-level `try` block imports it
/// (`try: from redis import Redis` / `except ImportError: Redis = None`).
fn imported_in_try(body: &[Stmt], name: &str) -> Option<String> {
    fn imported(body: &[Stmt], name: &str) -> Option<String> {
        body.iter().find_map(|stmt| match stmt {
            Stmt::Import(i) => i.names.iter().find_map(|a| match &a.asname {
                Some(alias) => (alias.as_str() == name).then(|| a.name.to_string()),
                None => (a.name.as_str().split('.').next() == Some(name)).then(|| name.to_owned()),
            }),
            Stmt::ImportFrom(i) if i.level == 0 => {
                let module = i.module.as_ref()?;
                i.names.iter().find_map(|a| {
                    let bound = a.asname.as_ref().unwrap_or(&a.name);
                    (bound.as_str() == name).then(|| format!("{module}.{}", a.name))
                })
            }
            // `try: if sys.version_info >= (3, 11): import tomllib`.
            Stmt::If(i) => imported(&i.body, name).or_else(|| {
                i.elif_else_clauses
                    .iter()
                    .find_map(|c| imported(&c.body, name))
            }),
            _ => None,
        })
    }
    body.iter().find_map(|stmt| match stmt {
        Stmt::Try(t) => imported(&t.body, name),
        Stmt::If(i) => imported_in_try(&i.body, name).or_else(|| {
            i.elif_else_clauses
                .iter()
                .find_map(|c| imported_in_try(&c.body, name))
        }),
        _ => None,
    })
}

/// The reason for a question about an external value that no stub answers.
fn unanswered(question: &str) -> String {
    format!(
        "{question} is not known: it depends on a value from outside the analyzed code (a stub named '?{question}' with true or false answers it)"
    )
}

fn is_mutable_arg(v: &Value) -> bool {
    match v {
        Value::Object(o) => !o.frozen && !value::is_external(&o.class),
        other => is_mutable(other),
    }
}

fn is_mutable(v: &Value) -> bool {
    match v {
        Value::List(_) | Value::Dict(_) => true,
        Value::Object(o) => !o.frozen,
        _ => false,
    }
}

/// Steps a generator body may take when it is created.
const GENERATOR_STEPS: u64 = 200_000;

/// The function body yields (not in nested functions): a generator.
pub(super) fn is_generator(body: &[Stmt]) -> bool {
    use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
    struct V(bool);
    impl Visitor<'_> for V {
        fn visit_stmt(&mut self, stmt: &Stmt) {
            match stmt {
                Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {}
                _ => walk_stmt(self, stmt),
            }
        }
        fn visit_expr(&mut self, e: &Expr) {
            match e {
                Expr::Yield(_) | Expr::YieldFrom(_) => self.0 = true,
                Expr::Lambda(_) => {}
                _ => walk_expr(self, e),
            }
        }
    }
    let mut v = V(false);
    v.visit_body(body);
    v.0
}

/// Captured-variable key prefix for closure cells shared with the enclosing call.
const CELL_KEY: &str = "\u{0}cell:";

/// Names declared `nonlocal` in a function body (not in nested functions).
fn declared_nonlocals(body: &[Stmt]) -> std::collections::HashSet<String> {
    use ruff_python_ast::visitor::{Visitor, walk_stmt};
    struct V(std::collections::HashSet<String>);
    impl Visitor<'_> for V {
        fn visit_stmt(&mut self, stmt: &Stmt) {
            match stmt {
                Stmt::Nonlocal(g) => self.0.extend(g.names.iter().map(|n| n.id.to_string())),
                Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {}
                _ => walk_stmt(self, stmt),
            }
        }
    }
    let mut v = V(Default::default());
    v.visit_body(body);
    v.0
}

/// Names a nested function body reads or declares `nonlocal`, at any depth
/// (an over-approximation of its free variables).
fn free_names_stmts(body: &[Stmt]) -> std::collections::HashSet<String> {
    use ruff_python_ast::visitor::{Visitor, walk_stmt};
    struct V(std::collections::HashSet<String>);
    impl Visitor<'_> for V {
        fn visit_stmt(&mut self, stmt: &Stmt) {
            if let Stmt::Nonlocal(g) = stmt {
                self.0.extend(g.names.iter().map(|n| n.id.to_string()));
            }
            walk_stmt(self, stmt);
        }
        fn visit_expr(&mut self, e: &Expr) {
            collect_loads(e, &mut self.0);
        }
    }
    let mut v = V(Default::default());
    v.visit_body(body);
    v.0
}

/// Names read in an expression (lambdas and comprehensions included).
fn collect_loads(e: &Expr, out: &mut std::collections::HashSet<String>) {
    use ruff_python_ast::visitor::{Visitor, walk_expr};
    struct V<'o>(&'o mut std::collections::HashSet<String>);
    impl Visitor<'_> for V<'_> {
        fn visit_expr(&mut self, e: &Expr) {
            if let Expr::Name(n) = e
                && n.ctx == ast::ExprContext::Load
            {
                self.0.insert(n.id.to_string());
            }
            walk_expr(self, e);
        }
    }
    V(out).visit_expr(e);
}

/// Names declared `global` in a function body (not in nested functions).
fn declared_globals(body: &[Stmt]) -> std::collections::HashSet<String> {
    use ruff_python_ast::visitor::{Visitor, walk_stmt};
    struct V(std::collections::HashSet<String>);
    impl Visitor<'_> for V {
        fn visit_stmt(&mut self, stmt: &Stmt) {
            match stmt {
                Stmt::Global(g) => self.0.extend(g.names.iter().map(|n| n.id.to_string())),
                Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {}
                _ => walk_stmt(self, stmt),
            }
        }
    }
    let mut v = V(Default::default());
    v.visit_body(body);
    v.0
}

/// A call's arguments or callee contain another call.
fn has_call_in_args(c: &ast::ExprCall) -> bool {
    has_call(&c.func)
        || c.arguments.args.iter().any(has_call)
        || c.arguments.keywords.iter().any(|k| has_call(&k.value))
}

/// The expression contains a call (or a `yield`/`await`).
fn has_call(e: &Expr) -> bool {
    use ruff_python_ast::visitor::{Visitor, walk_expr};
    struct Calls(bool);
    impl Visitor<'_> for Calls {
        fn visit_expr(&mut self, e: &Expr) {
            match e {
                Expr::Call(_) | Expr::Yield(_) | Expr::YieldFrom(_) | Expr::Await(_) => {
                    self.0 = true
                }
                Expr::Lambda(_) => {}
                _ => walk_expr(self, e),
            }
        }
    }
    let mut c = Calls(false);
    c.visit_expr(e);
    c.0
}

/// `functools.update_wrapper(wrapper, wrapped)` on function values: the
/// name and attributes of `wrapped` move to `wrapper`, which keeps it as
/// `__wrapped__`.
pub(super) fn update_wrapper(
    wrapper: &Value,
    wrapped: &Value,
    qualname: Option<Value>,
    doc: Option<Value>,
) {
    let name = match wrapped {
        Value::Func(fv) => Some(
            fv.attr("__name__")
                .unwrap_or_else(|| Value::str(fv.symbol.rsplit('.').next().unwrap_or(&fv.symbol))),
        ),
        Value::Class(c) => Some(Value::str(c.rsplit('.').next().unwrap_or(c))),
        _ => None,
    };
    let mut attrs = match wrapped {
        Value::Func(fv) => fv.attrs.borrow().clone(),
        _ => Vec::new(),
    };
    attrs.retain(|(k, _)| {
        !matches!(
            k.as_str(),
            "__wrapped__" | "__qualname__" | "__name__" | "__doc__"
        )
    });
    if let Some(doc) = doc {
        attrs.push(("__doc__".to_owned(), doc));
    }
    if let Some(name) = name {
        attrs.push(("__name__".to_owned(), name));
    }
    if let Some(q) = qualname {
        attrs.push(("__qualname__".to_owned(), q));
    }
    attrs.push(("__wrapped__".to_owned(), wrapped.clone()));
    match wrapper {
        Value::Func(w) => {
            for (k, v) in attrs {
                w.set_attr(&k, v);
            }
        }
        // An object that stands for the function (`update_wrapper(self,
        // func)` in a decorator class).
        Value::Object(o) => {
            for (k, v) in attrs {
                o.set(&k, v);
            }
        }
        _ => {}
    }
}

/// Classes of web, CLI and tool frameworks, with their methods that
/// register a function and return it unchanged (`return func` in the
/// framework's decorator).
const REGISTRARS: &[(&str, &[&str])] = &[
    ("fastapi.FastAPI", FASTAPI_ROUTES),
    ("fastapi.applications.FastAPI", FASTAPI_ROUTES),
    ("fastapi.APIRouter", FASTAPI_ROUTES),
    ("fastapi.routing.APIRouter", FASTAPI_ROUTES),
    ("flask.Flask", FLASK_ROUTES),
    ("flask.Blueprint", FLASK_ROUTES),
    ("typer.Typer", &["command", "callback"]),
    (
        "mcp.server.fastmcp.FastMCP",
        &["tool", "resource", "prompt"],
    ),
    (
        "mcp.server.fastmcp.server.FastMCP",
        &["tool", "resource", "prompt"],
    ),
    // The `fastmcp` package (3.x and later: the decorators give the
    // function back; 2.x gave a `FunctionTool`, which code that calls the
    // function cannot have used).
    ("fastmcp.FastMCP", &["tool", "resource", "prompt"]),
    ("fastmcp.server.FastMCP", &["tool", "resource", "prompt"]),
    (
        "fastmcp.server.server.FastMCP",
        &["tool", "resource", "prompt"],
    ),
    // FastMCP's later name in the MCP SDK.
    (
        "mcp.server.mcpserver.MCPServer",
        &["tool", "resource", "prompt", "completion"],
    ),
    (
        "mcp.server.mcpserver.server.MCPServer",
        &["tool", "resource", "prompt", "completion"],
    ),
];

const FASTAPI_ROUTES: &[&str] = &[
    "get",
    "post",
    "put",
    "delete",
    "patch",
    "options",
    "head",
    "trace",
    "api_route",
    "websocket",
    "on_event",
    "middleware",
    "exception_handler",
];

const FLASK_ROUTES: &[&str] = &[
    "route",
    "get",
    "post",
    "put",
    "delete",
    "patch",
    "before_request",
    "after_request",
    "teardown_request",
    "errorhandler",
    "context_processor",
    "before_app_request",
    "app_errorhandler",
];

/// Decorators that leave what calling the function gives unchanged: they
/// return it, or a wrapper that calls it with the same arguments (`torch`
/// gradient modes, `numba` compilation; an int beyond i64, where numba
/// would wrap, is unknown to the evaluator anyway).
fn is_identity_decorator(full: &str) -> bool {
    matches!(
        full,
        "torch.no_grad"
            | "torch.inference_mode"
            | "torch.enable_grad"
            | "numba.njit"
            | "numba.jit"
            | "functools.wraps"
            | "functools.lru_cache"
            | "functools.cache"
            | "abc.abstractmethod"
            | "typing.overload"
            | "typing.final"
            | "typing.override"
            | "typing_extensions.override"
            | "typing_extensions.final"
            | "typing.no_type_check"
    )
}

/// `type(v)` as a class name.
fn class_of(v: &Value) -> String {
    match v {
        Value::Object(o) => o.class.clone(),
        Value::Enum(m) => m.class.clone(),
        Value::Decimal(_) => "decimal.Decimal".into(),
        Value::Date(_) => "datetime.date".into(),
        Value::DateTime(_) => "datetime.datetime".into(),
        Value::TimeDelta(_) => "datetime.timedelta".into(),
        Value::None => "NoneType".into(),
        Value::List(l) if l.kind != value::ListKind::Plain => "collections.deque".into(),
        Value::Dict(d) if d.kind != value::DictKind::Plain => {
            format!("collections.{}", v.type_name())
        }
        other => other.type_name().to_owned(),
    }
}

/// An object whose class defines a method `name` (own or inherited).
/// Whether CPython lets code set attributes on a value that is not an
/// object of the analyzed code (functions, classes, enum members and
/// generators of the simulation are such values).
/// `sys.version_info` or a part of it (`[0]`, `[:2]`, `.major`).
fn mentions_version_info(e: &Expr) -> bool {
    match e {
        Expr::Attribute(a) => {
            a.attr.as_str() == "version_info"
                && matches!(&*a.value, Expr::Name(n) if n.id.as_str() == "sys")
                || mentions_version_info(&a.value)
        }
        Expr::Subscript(s) => mentions_version_info(&s.value),
        _ => false,
    }
}

fn has_dict(v: &Value) -> bool {
    matches!(
        v,
        Value::Func(_)
            | Value::Class(_)
            | Value::Enum(_)
            | Value::New(_)
            | Value::Coro(_)
            | Value::Gen(_)
            | Value::Module(_)
    )
}

fn has_method(snap: &dyn SimEnv, v: &Value, name: &str) -> bool {
    match v {
        Value::Object(o) => snap.enums().find_method(&o.class, name).is_some(),
        _ => false,
    }
}

fn is_custom_object(v: &Value) -> bool {
    matches!(v, Value::Object(o) if o.custom)
}

/// Why attribute `attr` is not known: the constructor of `base`, outside
/// the analyzed code, got it as a keyword and sets it (a pydantic model
/// validates and may convert it), whatever the class body says.
fn outside_init_set(attr: &str, base: &str) -> String {
    format!(
        "attribute .{attr} is set by the constructor of {base}, which is outside the analyzed code"
    )
}

/// The number `id()` gives the `i`-th object asked about: like a CPython
/// address, a multiple of 16.
fn object_id(i: usize) -> i64 {
    0x7f00_0000_1000 + 16 * i as i64
}

/// How the key of `o[key]` names the item of an external value `o`;
/// `None` for a key whose text does not say what it is.
/// A tuple index with a slice or `...` (`a[:, 0]`, `a[..., None]`).
fn is_numpy_index(t: &ast::ExprTuple) -> bool {
    t.elts
        .iter()
        .any(|e| matches!(e, Expr::Slice(_) | Expr::EllipsisLiteral(_)))
}

fn external_key_text(key: &Value) -> Option<String> {
    match key {
        Value::None | Value::Bool(_) | Value::Int(_) | Value::Float(_) => Some(key.to_string()),
        Value::Str(k) if k.len() <= 40 => Some(key.to_string()),
        // A longer key: its start and a hash of all of it.
        Value::Str(k) => {
            let start: String = k.chars().take(30).collect();
            let mut h = std::collections::hash_map::DefaultHasher::new();
            std::hash::Hash::hash(&**k, &mut h);
            let h = std::hash::Hasher::finish(&h) as u32;
            Some(format!("{}...#{h:08x}", Value::str(&start)))
        }
        Value::Enum(m) => Some(m.symbol()),
        Value::Tuple(items)
            if items.len() <= 6
                && items.iter().all(|x| {
                    matches!(x, Value::None | Value::Bool(_) | Value::Int(_))
                        || matches!(x, Value::Str(s) if s.len() <= 20)
                }) =>
        {
            Some(key.to_string())
        }
        _ => None,
    }
}

/// An input Explore made up for a class it could not build.
fn is_made_up_input(v: &Value) -> bool {
    matches!(v, Value::Object(o) if value::is_synthesized(&o.class))
}

/// The lambda expression at `range` inside a function.
fn find_lambda(root: AnyNodeRef<'_>, range: TextRange) -> Option<&ast::ExprLambda> {
    use ruff_python_ast::visitor::source_order::{SourceOrderVisitor, TraversalSignal};
    struct Finder<'a> {
        range: TextRange,
        found: Option<&'a ast::ExprLambda>,
    }
    impl<'a> SourceOrderVisitor<'a> for Finder<'a> {
        fn enter_node(&mut self, node: AnyNodeRef<'a>) -> TraversalSignal {
            if self.found.is_some() || !node.range().contains_range(self.range) {
                return TraversalSignal::Skip;
            }
            if let AnyNodeRef::ExprLambda(l) = node
                && l.range == self.range
            {
                self.found = Some(l);
                return TraversalSignal::Skip;
            }
            TraversalSignal::Traverse
        }
    }
    let mut f = Finder { range, found: None };
    root.visit_source_order(&mut f);
    f.found
}

/// The ABC a symbol names: `collections.abc.Mapping` (also through
/// `typing`).
/// A class of the standard library that builtin values (str, int, list,
/// bytes, ...) are never instances of: not in `typing`, `numbers`, `abc`,
/// `types`, `enum`, `collections.abc` (registrations and subclass hooks
/// decide those), nor a builtin. A name written as a constant
/// (`os.O_DIRECTORY`, `errno.ELOOP`, `socket.AF_INET`) is not a class,
/// except the few classes named that way (`uuid.UUID`, `smtplib.SMTP`).
fn foreign_stdlib_class(full: &str) -> bool {
    let Some((module, name)) = full.rsplit_once('.') else {
        return false;
    };
    let top = module.split('.').next().unwrap_or(module);
    let constant = name
        .bytes()
        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        && !matches!(
            name,
            "UUID"
                | "HMAC"
                | "CDLL"
                | "SMTP"
                | "SMTP_SSL"
                | "LMTP"
                | "FTP"
                | "FTP_TLS"
                | "POP3"
                | "POP3_SSL"
                | "IMAP4"
                | "IMAP4_SSL"
                | "NNTP"
                | "NNTP_SSL"
        );
    name.chars().next().is_some_and(|c| c.is_ascii_uppercase())
        && !constant
        && super::stdlib_names::STDLIB_MODULES.contains(&top)
        && !matches!(
            top,
            "typing" | "typing_extensions" | "numbers" | "abc" | "builtins" | "types" | "enum"
        )
        && !module.starts_with("collections.abc")
        && !module.starts_with("_collections_abc")
}

/// The level of a `numbers` ABC: Number 0, Complex 1, Real 2, Rational 3,
/// Integral 4.
fn numbers_level(full: &str) -> Option<u8> {
    Some(match full {
        "numbers.Number" => 0,
        "numbers.Complex" => 1,
        "numbers.Real" => 2,
        "numbers.Rational" => 3,
        "numbers.Integral" => 4,
        _ => return None,
    })
}

/// Standard-library classes the evaluator models itself.
fn is_special_stdlib(full: &str) -> bool {
    matches!(
        full,
        "datetime.date"
            | "datetime.datetime"
            | "datetime.timedelta"
            | "decimal.Decimal"
            | "re.Pattern"
            | "re.Match"
            | "collections.deque"
            | "collections.Counter"
            | "collections.OrderedDict"
            | "collections.defaultdict"
    )
}

/// A value of a builtin type the evaluator models whole.
fn builtin_value(v: &Value) -> bool {
    matches!(
        v,
        Value::None
            | Value::Bool(_)
            | Value::Int(_)
            | Value::BigInt(_)
            | Value::Float(_)
            | Value::Str(_)
            | Value::Bytes(_)
            | Value::List(_)
            | Value::Tuple(_)
            | Value::Dict(_)
            | Value::Set(..)
            | Value::Range(..)
            | Value::Slice(_)
            | Value::Decimal(_)
            | Value::Date(_)
            | Value::DateTime(_)
            | Value::TimeDelta(_)
    )
}

fn abc_name(full: &str) -> Option<&str> {
    let short = full
        .strip_prefix("collections.abc.")
        .or_else(|| full.strip_prefix("typing."))?;
    ABCS.contains(&short).then_some(short)
}

const ABCS: &[&str] = &[
    "Mapping",
    "MutableMapping",
    "Sequence",
    "MutableSequence",
    "Set",
    "MutableSet",
    "Iterable",
    "Iterator",
    "Generator",
    "Collection",
    "Container",
    "Sized",
    "Reversible",
    "Hashable",
    "Callable",
    "Awaitable",
    "Coroutine",
];

/// `isinstance(v, abc)` for builtin values (None: not known, e.g. objects).
fn abc_isinstance(abc: &str, v: &Value) -> Option<bool> {
    use value::ObjectKind;
    let named_tuple = matches!(v, Value::Object(o) if o.kind == ObjectKind::NamedTuple);
    let sequence = matches!(
        v,
        Value::Str(_) | Value::Tuple(_) | Value::Range(..) | Value::List(_)
    ) || named_tuple;
    let collection = sequence || matches!(v, Value::Dict(_) | Value::Set(..));
    let scalar = matches!(
        v,
        Value::None
            | Value::Bool(_)
            | Value::Int(_)
            | Value::BigInt(_)
            | Value::Float(_)
            | Value::Decimal(_)
            | Value::Date(_)
            | Value::DateTime(_)
            | Value::TimeDelta(_)
    );
    let coroutine = matches!(v, Value::Coro(_));
    if !(collection
        || scalar
        || coroutine
        || matches!(v, Value::Gen(_) | Value::Func(_) | Value::Class(_)))
    {
        return None;
    }
    let generator = matches!(v, Value::Gen(_));
    Some(match abc {
        "Mapping" | "MutableMapping" => matches!(v, Value::Dict(_)),
        "Sequence" => sequence,
        "MutableSequence" => matches!(v, Value::List(_)),
        "Set" => matches!(v, Value::Set(..)),
        "MutableSet" => matches!(v, Value::Set(_, false)),
        "Iterable" => collection || generator,
        "Iterator" | "Generator" => generator,
        "Collection" | "Container" | "Sized" => collection,
        "Reversible" => sequence || matches!(v, Value::Dict(_)),
        "Hashable" => match v {
            Value::List(_) | Value::Dict(_) => false,
            Value::Set(_, frozen) => *frozen,
            _ => true,
        },
        "Callable" => matches!(v, Value::Func(_) | Value::Class(_)),
        // A coroutine object of an `async def`.
        "Awaitable" | "Coroutine" => coroutine,
        _ => return None,
    })
}

/// Calls whose only effect is outside the simulation (warnings, logging
/// configuration and messages): they return None.
pub(crate) const NOOP_CALLS: &[&str] = &[
    // Waiting changes no value.
    "time.sleep",
    "warnings.warn",
    "warnings.simplefilter",
    "warnings.filterwarnings",
    "logging.debug",
    "logging.info",
    "logging.warning",
    "logging.error",
    "logging.exception",
    "logging.critical",
    "logging.log",
    "logging.basicConfig",
    "logging.captureWarnings",
    "logging.addLevelName",
    "warnings.warn_explicit",
];

/// What `with` binds for a standard-library context manager the
/// simulation treats as having no effect (`None`: not one).
fn opaque_enter(cm: &Value) -> Option<Val> {
    let Value::Object(o) = cm else { return None };
    match o.class.as_str() {
        "threading.Lock" | "threading.RLock" => Some(Some(Value::Bool(true))),
        "contextlib.nullcontext" => Some(o.get("enter_result")),
        "contextlib.suppress" => Some(Some(Value::None)),
        "io.StringIO" | "io.BytesIO" => Some(Some(cm.clone())),
        // `catch_warnings(record=True)` binds a list of warnings: not
        // modeled, so unknown.
        "warnings.catch_warnings" => Some(None),
        _ => None,
    }
}

/// Logger methods with no effect on values.
pub(crate) const LOGGER_NOOPS: &[&str] = &[
    "debug",
    "info",
    "warning",
    "warn",
    "error",
    "exception",
    "critical",
    "fatal",
    "log",
    "setLevel",
    "addHandler",
    "removeHandler",
    "addFilter",
    "removeFilter",
];

/// The opaque object a standard-library constructor makes.
fn opaque_stdlib_class(constructor: &str) -> Option<&'static str> {
    Some(match constructor {
        "logging.getLogger" => "logging.Logger",
        "threading.Lock" => "threading.Lock",
        "threading.RLock" => "threading.RLock",
        "warnings.catch_warnings" => "warnings.catch_warnings",
        "threading.local" => "_thread._local",
        _ => return None,
    })
}

/// Objects `opaque_stdlib_class` builds, whose other attributes are not
/// modeled.
fn is_opaque_stdlib_object(class: &str) -> bool {
    matches!(
        class,
        "logging.Logger"
            | "threading.Lock"
            | "threading.RLock"
            | "warnings.catch_warnings"
            | "contextlib.nullcontext"
            | "contextlib.suppress"
            | "asyncio.Lock"
            | "asyncio.Event"
            | "asyncio.Semaphore"
            | "asyncio.BoundedSemaphore"
            | "io.StringIO"
            | "io.BytesIO"
            | asyncprim::AWAITABLE
            | "traceback"
    )
}

/// The value of the assignment whose value has `range`, at module level or
/// in a class body.
fn assigned_value(body: Vec<&Stmt>, range: TextRange) -> Option<&Expr> {
    body.into_iter().find_map(|stmt| match stmt {
        Stmt::Assign(a) if a.value.range() == range => Some(a.value.as_ref()),
        Stmt::AnnAssign(a) => a.value.as_deref().filter(|v| v.range() == range),
        Stmt::ClassDef(c) if c.range().contains_range(range) => {
            assigned_value(c.body.iter().collect(), range)
        }
        _ => None,
    })
}

/// A value an operator with a value from outside the analyzed code may
/// take as the other operand: a scalar, an external value or a tuple or
/// set of these (not a list, dict or object of the analyzed code, whose
/// own methods may apply).
/// A `pathlib` path the run made (`Path(p)`, `p / "x"`, `p.parent`): a
/// value from outside the analyzed code, so that what reads the file
/// system stays a question, with the text of the path when it is known.
#[derive(Clone)]
struct PathInfo {
    text: Option<String>,
    /// `PurePosixPath` rather than `PosixPath`.
    pure: bool,
}

impl PathInfo {
    fn class_name(&self) -> &'static str {
        if self.pure {
            "PurePosixPath"
        } else {
            "PosixPath"
        }
    }
}

fn plain_operand(v: &Value) -> bool {
    match v {
        Value::None
        | Value::Bool(_)
        | Value::Int(_)
        | Value::Float(_)
        | Value::Str(_)
        | Value::BigInt(_)
        | Value::Decimal(_) => true,
        Value::Object(o) => value::is_external(&o.class),
        Value::Tuple(items) => items.iter().all(plain_operand),
        // `stale & data.keys()` with a set of plain values.
        Value::Set(items, _) => items.borrow().iter().all(plain_operand),
        _ => false,
    }
}

fn operator_symbol(op: Operator) -> Option<&'static str> {
    Some(match op {
        Operator::Add => "+",
        Operator::Sub => "-",
        Operator::Mult => "*",
        Operator::Div => "/",
        Operator::FloorDiv => "//",
        Operator::Mod => "%",
        Operator::Pow => "**",
        Operator::MatMult => "@",
        Operator::BitAnd => "&",
        Operator::BitOr => "|",
        Operator::BitXor => "^",
        Operator::LShift => "<<",
        Operator::RShift => ">>",
    })
}

/// The name a call target is defined under, without the number a second
/// definition of the same name gets (`pkg.mod.f#2` is `f`).
fn target_name(target: &str) -> &str {
    let name = target.rsplit('.').next().unwrap_or(target);
    name.split('#').next().unwrap_or(name)
}
