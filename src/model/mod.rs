//! Public report model (`analysis.json`), schema version 1.0.
//!
//! Language-neutral and serialized independently of internal indexes
//! (SDD §8). All collections are sorted before serialization so identical
//! inputs give byte-identical output (N01). The JSON Schema lives in
//! `docs/schema/analysis.schema.json`; `docs/INTERFACE.md` says what stays
//! the same in every 1.x version.

use crate::fast::Id;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub const SCHEMA_VERSION: &str = "1.0";

#[derive(Serialize, Debug)]
pub struct AnalysisReport {
    pub schema_version: &'static str,
    pub tool: Tool,
    pub comparison: Comparison,
    pub snapshots: Snapshots,
    pub matches: Vec<Match>,
    pub changed_symbols: Vec<ChangedSymbol>,
    pub impacts: Vec<Impact>,
    pub value_impacts: Vec<ValueImpact>,
    pub node_matches: Vec<NodeMatch>,
    pub call_changes: Vec<CallChange>,
    /// Results of scenarios passed with `--scenario`; empty otherwise.
    pub scenario_runs: Vec<ScenarioRun>,
    /// Independent groups of changes (overlapping impact scopes); one page each in report.html.
    pub change_sets: Vec<ChangeSet>,
    /// Automatic exploration results (`--explore`); empty otherwise.
    pub explorations: Vec<Exploration>,
    /// Errors of the new version that no input explains.
    pub likely_errors: Vec<LikelyError>,
    /// Possible secrets on lines the change adds, redacted.
    pub secrets: Vec<SecretFinding>,
    /// Deployment configuration the change makes different in YAML files.
    pub config_changes: Vec<ConfigChange>,
    pub diagnostics: Vec<Diagnostic>,
    pub completeness: Completeness,
}

/// An error Python raises in the new version alone whatever the input: a call
/// that does not fit the function it calls, or a name or an attribute that
/// nothing defines.
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub struct LikelyError {
    /// The exception as Python shows it.
    pub error: String,
    /// The function that is stopped by it, with the file and the 1-based
    /// line of the statement, in the new version.
    pub function: String,
    pub path: String,
    pub line: u32,
    /// How many cases of Explore end with it, and the functions they ran.
    pub cases: u32,
    pub entries: Vec<String>,
}

/// Where Python itself, no `raise` of the analyzed code, raised the exception
/// a run ended with.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct RaisedAt {
    pub function: String,
    /// The statement of its module, by offsets.
    pub statement: [u32; 2],
    /// The function of the analyzed code the arguments of a call there do
    /// not fit.
    pub callee: Option<String>,
}

/// A possible secret on a line the change adds. The value is not kept:
/// `redacted` shows its first characters and its length.
#[derive(Serialize, Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct SecretFinding {
    pub path: String,
    /// 1-based line in the new version of the file.
    pub line: u32,
    /// What it looks like: `aws-access-key-id`, `github-token`,
    /// `private-key`, `password-in-url`, `assigned-secret`, ...
    pub kind: String,
    /// `high` for a format a service gives its keys, `medium` for a random
    /// value assigned to a name like `password` or `api_key`, `low` for
    /// either in tests, documentation and examples.
    pub confidence: String,
    pub redacted: String,
}

/// What a configuration value sets.
#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum ConfigCategory {
    /// CPU, memory and other resource requests and limits.
    Resources,
    /// Replicas, autoscaling, rollout surge and disruption budgets.
    Replicas,
    /// Liveness, readiness and startup probes; Compose health checks.
    Probes,
    /// Timeouts, deadlines, grace periods, retries, intervals.
    Timeouts,
    /// Environment variables (values of secret-sounding names hidden).
    Env,
    /// Container images and their tags.
    Image,
}

/// One configuration value the change makes different.
#[derive(Serialize, Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ConfigChange {
    /// The YAML file.
    pub path: String,
    /// `Kind/name` of a manifest, else the file name (and document number).
    pub resource: String,
    /// Where in the document: `spec.template.spec.containers[app].resources.limits.memory`
    /// (list items named by their `name`).
    pub key: String,
    pub category: ConfigCategory,
    pub before: Option<String>,
    pub after: Option<String>,
    /// `added`, `removed`, `increased`, `decreased` (for numbers,
    /// quantities and durations) or `changed`.
    pub change: String,
}

#[derive(Serialize, Debug)]
pub struct Tool {
    pub name: &'static str,
    pub version: &'static str,
    pub analyzers: Vec<Analyzer>,
}

#[derive(Serialize, Debug)]
pub struct Analyzer {
    pub name: &'static str,
    pub version: &'static str,
}

#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum ComparisonMode {
    MergeBase,
    Direct,
}

#[derive(Serialize, Debug)]
pub struct Comparison {
    pub mode: ComparisonMode,
    pub requested_base: String,
    pub requested_head: String,
    /// The commit analyzed as "before": the merge-base in merge-base mode.
    pub base_sha: String,
    pub head_sha: String,
    /// The resolved `--base` commit, which differs from `base_sha` in merge-base mode.
    pub requested_base_sha: String,
    /// With `--patch`: the patch file, applied to `base_sha`. `head_sha` is
    /// then a digest of the base commit and the patch, not a commit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub patch: Option<String>,
}

#[derive(Serialize, Debug)]
pub struct Snapshots {
    pub before: SnapshotGraph,
    pub after: SnapshotGraph,
}

#[derive(Clone, Serialize, Debug, Default)]
pub struct SnapshotGraph {
    pub sha: String,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    pub unresolved_calls: Vec<UnresolvedCall>,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum NodeKind {
    Module,
    Class,
    Function,
    External,
    Parameter,
    Expression,
    Condition,
    Return,
    Callsite,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum EdgeKind {
    /// Caller to callee, with callsite evidence.
    Calls,
    /// Value producer to consuming expression.
    DefUse,
    /// Predicate to a node it guards.
    ControlDep,
    /// Call node to the parameter its argument binds to.
    ArgToParam,
    /// Return in the callee to the call node receiving the value.
    ReturnToCall,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Resolution {
    Resolved,
    Possible,
    Unresolved,
}

/// Repository-relative UTF-8 path; lines from 1; columns from 1 in UTF-8
/// bytes; end exclusive (SDD §8.1, ADR 0003).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Span {
    pub path: Id,
    pub start_line: u64,
    pub start_column: u64,
    pub end_line: u64,
    pub end_column: u64,
}

#[derive(Serialize, Debug, Clone)]
pub struct Node {
    pub id: Id,
    pub kind: NodeKind,
    pub language: &'static str,
    pub symbol: Id,
    /// `None` for external nodes (no source in the snapshot).
    pub source: Option<Span>,
    /// Flow nodes only: id of the owning function.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub function: Option<Id>,
    /// Flow nodes only: assigned name, `return`, `if`, callee text, parameter name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<Id>,
    /// Flow nodes only: whitespace-collapsed source text (truncated).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expression: Option<Id>,
}

#[derive(Serialize, Debug, Clone)]
pub struct Callsite {
    pub id: Id,
    pub source: Option<Span>,
    /// `call` for a call expression, `decorator`, or `implicit:<role>` for
    /// calls the interpreter makes without a call expression.
    pub construct: Id,
}

/// Its id is made of the others (see `Edge::id`): in a large repository the
/// ids of all calls would take most of the memory of the call graph.
#[derive(Debug, Clone)]
pub struct Edge {
    pub kind: EdgeKind,
    pub from: Id,
    pub to: Id,
    pub resolution: Resolution,
    /// CALLS edges only.
    pub callsite: Option<Callsite>,
    /// DEF_USE into a call node and ARG_TO_PARAM: the argument
    /// (`args[0]`, `kw:name`, `receiver`, `args[*]`, `kw:*`, `func`).
    pub slot: Option<Id>,
}

impl Edge {
    /// The parts its id is made of.
    fn id_parts(&self) -> [&str; 7] {
        if let Some(site) = &self.callsite {
            return [&site.id, "->", &self.to, "", "", "", ""];
        }
        let tag = match self.kind {
            EdgeKind::DefUse => "def_use",
            EdgeKind::ControlDep => "control_dep",
            EdgeKind::ArgToParam => "arg_to_param",
            EdgeKind::ReturnToCall => "return_to_call",
            EdgeKind::Calls => "calls",
        };
        let (number, slot) = match &self.slot {
            Some(slot) => ("#", slot.as_str()),
            None => ("", ""),
        };
        [tag, ":", &self.from, "->", &self.to, number, slot]
    }

    pub fn id(&self) -> String {
        self.id_parts().concat()
    }

    /// Orders edges by their ids.
    pub fn by_id(&self, other: &Edge) -> std::cmp::Ordering {
        if let (Some(a), Some(b)) = (&self.callsite, &other.callsite)
            && a.id == b.id
        {
            return self.to.cmp(&other.to);
        }
        fn bytes<'e>(parts: [&'e str; 7]) -> impl Iterator<Item = u8> + 'e {
            parts.into_iter().flat_map(str::bytes)
        }
        bytes(self.id_parts()).cmp(bytes(other.id_parts()))
    }
}

impl Serialize for Edge {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let fields = 5 + usize::from(self.callsite.is_some()) + usize::from(self.slot.is_some());
        let mut out = serializer.serialize_struct("Edge", fields)?;
        out.serialize_field("id", &self.id())?;
        out.serialize_field("kind", &self.kind)?;
        out.serialize_field("from", &self.from)?;
        out.serialize_field("to", &self.to)?;
        out.serialize_field("resolution", &self.resolution)?;
        if let Some(site) = &self.callsite {
            out.serialize_field("callsite", site)?;
        }
        if let Some(slot) = &self.slot {
            out.serialize_field("slot", slot)?;
        }
        out.end()
    }
}

#[derive(Serialize, Debug, Clone)]
pub struct UnresolvedCall {
    pub caller: Id,
    pub callsite: Callsite,
    pub cause: Id,
    /// The name the call uses (`predict` in `self.model.predict(x)`), when
    /// it ends in one; used to tell which unresolved calls may reach a
    /// changed function.
    #[serde(skip)]
    pub name: Option<Id>,
}

#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ChangeStatus {
    Added,
    Removed,
    Modified,
    Unchanged,
}

#[derive(Serialize, Debug, Clone)]
pub struct Match {
    pub symbol: String,
    pub before_id: Option<String>,
    pub after_id: Option<String>,
    pub status: ChangeStatus,
    pub method: &'static str,
    /// Source text differs but the syntax tree is the same (whitespace,
    /// comments, formatting).
    pub formatting_only: bool,
}

#[derive(Serialize, Debug, Clone)]
pub struct ChangedSymbol {
    pub symbol: String,
    pub kind: NodeKind,
    pub status: ChangeStatus,
    pub before_id: Option<String>,
    pub after_id: Option<String>,
    /// Only a docstring or an annotation differs, and none of the analyzed
    /// code reads those: what runs is the same in both versions.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub same_code: bool,
}

#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ImpactKind {
    Direct,
    Transitive,
}

#[derive(Serialize, Debug, Clone)]
pub struct Caller {
    pub symbol: String,
    pub kind: ImpactKind,
    /// Shortest number of call edges to the changed symbol.
    pub distance: u32,
    /// Weakest resolution along the shortest path.
    pub resolution: Resolution,
    /// Snapshots in which this caller reaches the changed symbol.
    pub snapshots: Vec<&'static str>,
    /// One shortest path of node ids from this caller to the changed symbol,
    /// in the first snapshot listed. One of more than ten calls ends at a
    /// caller whose own `path` goes on from there.
    pub path: Vec<Id>,
    /// Whether the changed symbol's returned value reaches this caller's
    /// code: PROVEN (a value or control dependency was found), NONE (the
    /// caller's flow is fully modeled and the value is not used, which does
    /// not exclude side effects), UNKNOWN (flow not fully modeled).
    pub value_flow: ValueFlow,
}

#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ValueFlow {
    Proven,
    None,
    Unknown,
}

#[derive(Serialize, Debug, Clone)]
pub struct ValueNode {
    pub id: String,
    pub kind: NodeKind,
    /// Symbol of the function that contains the node.
    pub function: String,
    pub label: String,
    /// Edges from the nearest seed (a return of the changed function).
    pub distance: u32,
    /// Weakest resolution along the shortest path.
    pub resolution: Resolution,
    /// A call whose callee is outside the modeled code, reached through an
    /// argument: its result is assumed to possibly depend on the value.
    pub boundary: bool,
}

#[derive(Serialize, Debug, Clone)]
pub struct ValueImpact {
    pub changed_symbol: String,
    pub before: Vec<ValueNode>,
    pub after: Vec<ValueNode>,
    pub truncated: bool,
}

#[derive(Serialize, Debug, Clone)]
pub struct NodeMatch {
    pub function: String,
    pub kind: NodeKind,
    pub before_id: Option<String>,
    pub after_id: Option<String>,
    pub status: ChangeStatus,
    /// `syntax` (same syntax and order), `path` (same position, different
    /// syntax) or `none` (added or removed).
    pub method: &'static str,
}

#[derive(Serialize, Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct CallChange {
    pub caller: String,
    pub callee: String,
    pub status: ChangeStatus,
}

#[derive(Serialize, Debug, Clone)]
pub struct Impact {
    pub changed_symbol: String,
    pub callers: Vec<Caller>,
    /// Functions the changed symbol calls directly, and whether a changed
    /// value reaches them (through arguments).
    pub callees: Vec<Callee>,
    /// True when the traversal stopped at `max_nodes`.
    pub truncated: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
    Info,
}

#[derive(Serialize, Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Diagnostic {
    pub code: &'static str,
    pub severity: Severity,
    pub message: String,
    pub snapshot: Option<&'static str>,
    pub path: Option<String>,
}

#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum StaticStatus {
    Complete,
    Partial,
}

#[derive(Serialize, Debug, Default, Clone)]
pub struct Counts {
    pub python_files: u64,
    pub parse_failures: u64,
    pub skipped_files: u64,
    pub callables: u64,
    pub call_edges: u64,
    pub unresolved_calls: u64,
    pub flow_functions: u64,
    pub flow_incomplete_functions: u64,
    /// PyCG stopped on an internal error: no call relations are known
    /// (reported as a completeness reason, not serialized).
    #[serde(skip)]
    pub call_graph_failed: bool,
}

#[derive(Serialize, Debug)]
pub struct Completeness {
    pub static_status: StaticStatus,
    /// What can make the analysis of this change incomplete.
    pub reasons: Vec<String>,
    /// Gaps elsewhere in the repository that cannot reach the change.
    pub notes: Vec<String>,
    /// How much of the changed flow the analysis follows.
    pub flow: FlowFollowed,
    pub before: Counts,
    pub after: Counts,
}

/// The functions of the analyzed code (not tests, examples, docs or
/// benchmarks) that are changed or that the changed values reach, and how
/// many of them the value flow follows fully: no write of a changed value
/// it stops at and no construct it does not model. A partial report with
/// one function of many not followed differs from one with most of them.
#[derive(Serialize, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct FlowFollowed {
    pub functions: u64,
    pub followed: u64,
}

/// `", the flow follows N of M function(s) fully"` for a partial status
/// when some functions are followed; empty otherwise.
pub fn followed_text(flow: &FlowFollowed) -> String {
    if flow.functions == 0 || flow.followed == flow.functions {
        return String::new();
    }
    format!(
        ", the value flow follows {} of the {} function(s) the change concerns fully",
        flow.followed, flow.functions
    )
}

/// A Python value as reported: type name and `repr` (a string, so large or
/// special numbers never lose precision in JavaScript).
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub struct TypedValue {
    #[serde(rename = "type")]
    pub ty: &'static str,
    pub repr: String,
    /// The characters of a `str` value (`repr` adds quotes and escapes), or
    /// `str()` of a Decimal, date, datetime or timedelta.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// The member symbol of an `enum` value, e.g. `shop.models.Color.RED`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    /// A `list`, `tuple`, `dict`, object or class as scenario JSON text (text
    /// keeps `1.0` apart from `1`, which a parsed JSON number would not).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub json: Option<String>,
}

impl TypedValue {
    pub fn of(v: &crate::languages::python::value::Value) -> TypedValue {
        use crate::languages::python::value::Value;
        TypedValue {
            ty: v.type_tag(),
            repr: match v {
                Value::Gen(g) => gen_repr(v, &g.borrow()),
                _ => v.to_string(),
            },
            text: match v {
                Value::Str(s) => Some(s.to_string()),
                Value::Decimal(_) | Value::Date(_) | Value::DateTime(_) | Value::TimeDelta(_) => {
                    crate::languages::python::value::to_str(v)
                }
                _ => None,
            },
            symbol: match v {
                Value::Enum(m) => Some(m.symbol()),
                Value::Object(o) => Some(o.class.clone()),
                Value::New(n) => Some(n.class.clone()),
                // The `def` a function value runs (not a lambda or builtin).
                Value::Func(f) if f.lambda.is_none() && !f.symbol.starts_with("<builtin>.") => {
                    Some(f.symbol.clone())
                }
                _ => None,
            },
            json: match v {
                Value::List(_)
                | Value::Tuple(_)
                | Value::Dict(_)
                | Value::Object(_)
                | Value::New(_)
                | Value::Decimal(_)
                | Value::Date(_)
                | Value::DateTime(_)
                | Value::Bytes(_)
                | Value::Class(_)
                | Value::TimeDelta(_) => crate::simulation::representable(v)
                    .then(|| crate::simulation::to_json(v).to_string()),
                _ => None,
            },
        }
    }
}

#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum RunStatus {
    /// The entry returned a value.
    Value,
    /// The entry raised an exception.
    Error,
    /// The result depends on something unknown (missing input or stub,
    /// unsupported construct, budget).
    Unknown,
    /// The entry does not exist in this version.
    Absent,
}

#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum CellStatus {
    Value,
    Unknown,
    Error,
    NotExecuted,
}

#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Provenance {
    Input,
    Default,
    Stub,
    Computed,
}

#[derive(Serialize, Debug, Clone)]
pub struct ParamBinding {
    pub parameter: String,
    pub value: Option<TypedValue>,
    pub provenance: Provenance,
}

#[derive(Serialize, Debug, Clone)]
pub struct Cell {
    pub id: String,
    pub function: String,
    pub kind: NodeKind,
    pub label: String,
    pub status: CellStatus,
    pub value: Option<TypedValue>,
    pub reason: Option<String>,
    /// `None` for nodes that produced no value.
    pub provenance: Option<Provenance>,
    /// 1-based occurrence in the run; 0 for nodes that produced no value.
    pub occurrence: u32,
}

#[derive(Serialize, Debug, Clone)]
pub struct StubCallRecord {
    pub callsite: String,
    pub callee: String,
    pub args: Vec<Option<TypedValue>>,
}

#[derive(Serialize, Debug, Clone)]
pub struct SideRun {
    pub status: RunStatus,
    pub result: Option<TypedValue>,
    pub reason: Option<String>,
    pub bindings: Vec<ParamBinding>,
    pub cells: Vec<Cell>,
    pub stub_calls: Vec<StubCallRecord>,
    pub diagnostics: Vec<String>,
    /// Functions whose call produced an unknown result (for exploration).
    #[serde(skip)]
    pub unknown_calls: Vec<String>,
    /// Evaluation steps (for exploration budgets).
    #[serde(skip)]
    pub steps: u64,
    /// Questions about values from outside the analyzed code that the run
    /// answered from its stubs, each with the origins (calls with their
    /// arguments) of the values it is about.
    #[serde(skip)]
    pub questions: Vec<(String, Vec<String>)>,
    /// The answers the run made up for questions no stub answers (only
    /// when exploration asks for them).
    #[serde(skip)]
    pub made_answers: Vec<(String, bool)>,
    /// What the answered questions mean, where it is plain (`x == 200`,
    /// `x is None`, `bool(x)`), so exploration can tell whether the
    /// answers of both versions fit one value.
    #[serde(skip)]
    pub facts: Vec<QuestionFact>,
    /// The conditions the run decided, in order, before it took any value
    /// given for something outside the analyzed code (a stub's value or a
    /// question's answer): each node (without the snapshot prefix of its
    /// id) and its truth value. They follow from the inputs and the code
    /// alone.
    #[serde(skip)]
    pub known_conditions: Vec<(String, bool)>,
    /// How many of them the constructors of the inputs decided, before the
    /// run of the entry.
    #[serde(skip)]
    pub built_conditions: usize,
    /// The run took no value given for something outside the analyzed
    /// code: its outcome follows from the inputs and the code alone.
    #[serde(skip)]
    pub assumes_nothing: bool,
    /// The exception the run ended with was made by a `raise` of the
    /// analyzed code, outside any `except` block.
    #[serde(skip)]
    pub own_raise: bool,
    /// With the answers of this run a module of the analyzed code cannot be
    /// imported: there is no such run.
    #[serde(skip)]
    pub impossible: bool,
    /// Plain values the run looked up in a container or compared with
    /// another one (only the first few).
    #[serde(skip)]
    pub lookups: Vec<Lookup>,
    /// The attribute or name of a module that held the `None` the run
    /// failed on.
    #[serde(skip)]
    pub none_place: Option<String>,
    /// The changed statements the run came to, by their numbers in
    /// `changed_code::ChangedCode`.
    #[serde(skip)]
    pub changed_ran: std::collections::BTreeSet<u32>,
    #[serde(skip)]
    pub raised_at: Option<RaisedAt>,
    /// How far the run came on the way to a statement Explore looks for.
    #[serde(skip)]
    pub on_way: crate::languages::python::way::Progress,
    /// Outside calls made where a changed `except` clause catches what they
    /// raise, as the questions that make them raise it
    /// (`?requests.get()#1 raises requests.Timeout`), in the order of the
    /// calls.
    #[serde(skip)]
    pub may_raise: Vec<String>,
    /// Stubs of the loops without an end the run interrupted (only when
    /// exploration asks for it).
    #[serde(skip)]
    pub interrupted: std::collections::BTreeSet<String>,
    /// Variables of the environment the run read and did not find.
    #[serde(skip)]
    pub not_set: Vec<String>,
    /// Whether a question about one value from outside took the answer of
    /// the same question about another one (`get(b).ok` that of
    /// `get(a).ok`).
    #[serde(skip)]
    pub followed: bool,
}

/// A plain value looked up in a container (`HANDLERS[kind]`, `kind in
/// KINDS`), or compared with another one.
#[derive(Debug, Clone)]
pub struct Lookup {
    pub key: crate::languages::python::value::Value,
    pub found: bool,
    /// The plain values that are there.
    pub keys: Vec<crate::languages::python::value::Value>,
}

/// A plain value that a question compares a value from outside with.
#[derive(Debug, Clone, PartialEq)]
pub enum Lit {
    None,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    /// An Enum member, by symbol.
    Enum(String),
}

impl Lit {
    /// Python's `==` between two such values, where it is certain.
    pub fn equals(&self, other: &Lit) -> Option<bool> {
        use Lit::*;
        let number = |l: &Lit| match l {
            Bool(b) => Some(f64::from(u8::from(*b))),
            Int(i) => Some(*i as f64),
            Float(f) => Some(*f),
            _ => Option::None,
        };
        Some(match (self, other) {
            (None, None) => true,
            (None, _) | (_, None) => false,
            (Str(a), Str(b)) => a == b,
            (Int(a), Int(b)) => a == b,
            (Bool(a), Bool(b)) => a == b,
            // Two names of one Enum value are equal: only the same member
            // is certain. An IntEnum member may equal a number.
            (Enum(a), Enum(b)) if a == b => true,
            (Enum(_), _) | (_, Enum(_)) => return Option::None,
            (Str(_), _) | (_, Str(_)) => false,
            (Int(i), Float(f)) | (Float(f), Int(i)) => {
                f.fract() == 0.0 && (*i as f64) == *f && (*f as i64) == *i
            }
            (a, b) => number(a)? == number(b)?,
        })
    }

    /// Where this value stands to another number or text; `None` for
    /// values Python does not order.
    fn order(&self, other: &Lit) -> Option<std::cmp::Ordering> {
        use Lit::*;
        let whole = |l: &Lit| match l {
            Bool(b) => Some(i64::from(*b)),
            Int(i) => Some(*i),
            _ => Option::None,
        };
        let number = |l: &Lit| match l {
            Float(f) => Some(*f),
            l => whole(l).map(|i| i as f64),
        };
        if let (Str(a), Str(b)) = (self, other) {
            return Some(a.cmp(b));
        }
        if let (Some(a), Some(b)) = (whole(self), whole(other)) {
            return Some(a.cmp(&b));
        }
        number(self)?.partial_cmp(&number(other)?)
    }

    /// Python's truth value, where it is certain.
    pub fn truthy(&self) -> Option<bool> {
        match self {
            Lit::None => Some(false),
            Lit::Bool(b) => Some(*b),
            Lit::Int(i) => Some(*i != 0),
            Lit::Float(f) => Some(*f != 0.0),
            Lit::Str(s) => Some(!s.is_empty()),
            Lit::Enum(_) => None,
        }
    }
}

/// `<`, `<=`, `>` and `>=`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    Lt,
    Le,
    Gt,
    Ge,
}

impl Order {
    /// `a < b` as `b > a`.
    pub fn turned(self) -> Order {
        match self {
            Order::Lt => Order::Gt,
            Order::Le => Order::Ge,
            Order::Gt => Order::Lt,
            Order::Ge => Order::Le,
        }
    }

    fn holds(self, of: std::cmp::Ordering) -> bool {
        match self {
            Order::Lt => of.is_lt(),
            Order::Le => of.is_le(),
            Order::Gt => of.is_gt(),
            Order::Ge => of.is_ge(),
        }
    }
}

/// What a question asks about a value from outside.
#[derive(Debug, Clone, PartialEq)]
pub enum Fact {
    /// `x == lit`; `x is None` is `Eq(Lit::None)`.
    Eq(Lit),
    /// `bool(x)`.
    Truthy,
    /// `x < lit` and the like, with a number or a text.
    Order(Order, Lit),
    /// `x < y` and the like, `None` for `x == y`, of two values from
    /// outside; the fact is about the pair.
    Than(Option<Order>),
}

/// An answered question with its meaning and answer.
#[derive(Debug, Clone)]
pub struct QuestionFact {
    pub key: String,
    /// The origin of the value it is about (the call with its arguments).
    pub about: String,
    pub fact: Fact,
    pub answer: bool,
}

/// Whether some value answers all `facts` (about one value) as they were
/// answered: `Some(false)` when they contradict each other (`x == 1` and
/// `x == 2`, `x == 0` and `bool(x)`, `x > 3` and `x < 2`), `None` when it is
/// not certain. A value that was ordered against numbers is taken to be a
/// number, one ordered against texts a text; NaN is left out.
pub fn facts_fit(facts: &[&QuestionFact]) -> Option<bool> {
    if facts.iter().any(|f| matches!(f.fact, Fact::Than(_))) {
        use std::cmp::Ordering::{Equal, Greater, Less};
        // Two values that can be ordered are less, equal or greater.
        return Some([Less, Equal, Greater].into_iter().any(|of| {
            facts.iter().all(|f| match f.fact {
                Fact::Than(Some(op)) => op.holds(of) == f.answer,
                Fact::Than(None) => of.is_eq() == f.answer,
                _ => true,
            })
        }));
    }
    let equal = facts.iter().find_map(|f| match &f.fact {
        Fact::Eq(lit) if f.answer => Some(lit),
        _ => None,
    });
    if let Some(v) = equal {
        return answers_hold(v, facts);
    }
    let whole = facts.first().is_some_and(|f| is_whole(&f.about));
    let ordered = facts.iter().find_map(|f| match &f.fact {
        Fact::Order(_, lit) => Some(lit),
        _ => None,
    });
    let falsy = facts
        .iter()
        .any(|f| matches!(f.fact, Fact::Truthy) && !f.answer);
    if whole || ordered.is_some() {
        let text = matches!(ordered, Some(Lit::Str(_)));
        if falsy {
            let zero = match text {
                true => Lit::Str(String::new()),
                false => Lit::Int(0),
            };
            return answers_hold(&zero, facts);
        }
        return within_bounds(facts, whole, text);
    }
    // Without an equality that holds, some other value fits: equal to none
    // of the literals, with either truth value. A false value that is not
    // a false literal it was compared with (`not x` but `x != ""`) needs
    // another type than the literal (`0`, `None`, `[]`), which the outside
    // code may never return: not certain.
    let unequal_falsy = facts
        .iter()
        .any(|f| matches!(&f.fact, Fact::Eq(lit) if !f.answer && lit.truthy() == Some(false)));
    if falsy && unequal_falsy {
        None
    } else {
        Some(true)
    }
}

/// Whether the value named so is a whole number from zero up: `len(x)`.
fn is_whole(about: &str) -> bool {
    about.starts_with("len(") && about.ends_with(')')
}

/// Whether `v` answers all `facts` as they were answered.
fn answers_hold(v: &Lit, facts: &[&QuestionFact]) -> Option<bool> {
    for f in facts {
        let holds = match &f.fact {
            Fact::Eq(lit) => v.equals(lit)?,
            Fact::Truthy => v.truthy()?,
            Fact::Order(_, Lit::Enum(_)) | Fact::Than(_) => return None,
            Fact::Order(op, lit) => match (v, v.order(lit)) {
                (Lit::Enum(_), _) => return None,
                (_, Some(of)) => op.holds(of),
                // `None < 5` raises: neither answer is one.
                (_, None) => return Some(false),
            },
        };
        if holds != f.answer {
            return Some(false);
        }
    }
    Some(true)
}

/// The same for a number (`whole`: one like `len(x)`) or a text that equals
/// none of the literals and is not false: whether the answers about its
/// order leave room for one.
fn within_bounds(facts: &[&QuestionFact], whole: bool, text: bool) -> Option<bool> {
    // The bounds, and whether the bound itself is left out.
    let mut low: Option<(&Lit, bool)> = None;
    let mut high: Option<(&Lit, bool)> = None;
    let mut out: Vec<&Lit> = Vec::new();
    let zero = Lit::Int(0);
    if whole {
        low = Some((&zero, false));
    }
    for f in facts {
        let (op, lit) = match &f.fact {
            Fact::Order(op, lit) => (*op, lit),
            Fact::Eq(lit) => {
                out.push(lit);
                continue;
            }
            Fact::Truthy => {
                out.push(&zero);
                continue;
            }
            Fact::Than(_) => return None,
        };
        if matches!(lit, Lit::Str(_)) != text || lit.order(lit).is_none() {
            return None;
        }
        // `not x < 5` is `x >= 5`.
        let (up, open) = match (op, f.answer) {
            (Order::Lt, true) | (Order::Ge, false) => (true, true),
            (Order::Le, true) | (Order::Gt, false) => (true, false),
            (Order::Gt, true) | (Order::Le, false) => (false, true),
            (Order::Ge, true) | (Order::Lt, false) => (false, false),
        };
        let bound = if up { &mut high } else { &mut low };
        let tighter = bound.is_none_or(|(old, old_open)| {
            let of = lit.order(old);
            let of = if up { of.map(|o| o.reverse()) } else { of };
            of.is_some_and(|o| o.is_gt() || (o.is_eq() && open && !old_open))
        });
        if tighter {
            *bound = Some((lit, open));
        }
    }
    let excluded = |v: &Lit| {
        out.iter()
            .any(|lit| lit.equals(v) == Some(true) || (**lit == zero && v.truthy() == Some(false)))
    };
    if let (Some((l, l_open)), Some((h, h_open))) = (low, high) {
        let of = l.order(h)?;
        if of.is_gt() || (of.is_eq() && (l_open || h_open || excluded(l))) {
            return Some(false);
        }
        if of.is_eq() || text {
            return Some(true);
        }
    }
    if text {
        return Some(true);
    }
    // Between two whole numbers (`x > 3`, `x < 4`) only a fraction fits,
    // which the outside code may never return.
    let nearest = |(v, open): (&Lit, bool), up: bool| -> Option<i64> {
        let step = |i: i64| {
            if up {
                i.checked_sub(1)
            } else {
                i.checked_add(1)
            }
        };
        match v {
            Lit::Int(i) if open => step(*i),
            Lit::Int(i) => Some(*i),
            Lit::Bool(b) if open => step(i64::from(*b)),
            Lit::Bool(b) => Some(i64::from(*b)),
            Lit::Float(f) if f.abs() < 1e15 => {
                let near = if up { f.floor() } else { f.ceil() } as i64;
                if open && near as f64 == *f {
                    step(near)
                } else {
                    Some(near)
                }
            }
            _ => None,
        }
    };
    let (Some(l), Some(h)) = (low, high) else {
        return Some(true);
    };
    let (Some(first), Some(last)) = (nearest(l, false), nearest(h, true)) else {
        return None;
    };
    const FEW: i64 = 64;
    let none_left =
        last < first || (last - first < FEW && (first..=last).all(|i| excluded(&Lit::Int(i))));
    match none_left {
        true if whole => Some(false),
        true if matches!(l.0, Lit::Float(_)) || matches!(h.0, Lit::Float(_)) => Some(true),
        true => None,
        false => Some(true),
    }
}

#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Comparison3 {
    Same,
    Different,
    NotComparable,
}

#[derive(Serialize, Debug, Clone)]
pub struct CellState {
    pub status: CellStatus,
    pub value: Option<TypedValue>,
}

#[derive(Serialize, Debug, Clone)]
pub struct CellComparison {
    pub function: String,
    pub kind: NodeKind,
    pub label: String,
    pub before_id: Option<String>,
    pub after_id: Option<String>,
    pub occurrence: u32,
    pub before: Option<CellState>,
    pub after: Option<CellState>,
    pub comparison: Comparison3,
    /// Execution status differs (for example VALUE vs NOT_EXECUTED).
    pub status_changed: bool,
}

#[derive(Serialize, Debug, Clone)]
pub struct ResultComparison {
    pub comparison: Comparison3,
    pub status_changed: bool,
    /// Why two returned values could not be compared (not serialized; an
    /// exploration case reports it as its `unknown_reason`).
    #[serde(skip)]
    pub not_comparable: Option<String>,
    /// How the versions surely use code outside the repository differently,
    /// where that is why the values could not be compared (not serialized,
    /// see `ExploreCase::outside_changed`).
    #[serde(skip)]
    pub outside_change: Option<String>,
    /// What the versions did differently outside the repository although
    /// they gave the same (not serialized, see `ExploreCase::outside_changed`).
    #[serde(skip)]
    pub other_deeds: Option<String>,
    /// Both raise the same type of exception by a statement of the code
    /// (not serialized): `comparison` is of what they left behind.
    #[serde(skip)]
    pub raised_alike: bool,
    /// Whether the exceptions both runs end with are of different classes.
    #[serde(skip)]
    pub raised_apart: Option<bool>,
    /// How those exceptions differ in what they hold.
    #[serde(skip)]
    pub exception_values: Option<String>,
}

#[derive(Serialize, Debug, Clone)]
pub struct ScenarioRun {
    pub scenario_id: String,
    pub entry: String,
    /// FNV-1a 64 of the canonical scenario JSON.
    pub input_digest: String,
    pub before: SideRun,
    pub after: SideRun,
    pub result: ResultComparison,
    pub comparisons: Vec<CellComparison>,
    /// What the results rely on: stubs, defaults, differing stub calls.
    pub assumptions: Vec<String>,
    /// The versions differ in one order of a set and not in another one.
    #[serde(skip)]
    pub by_set_order: bool,
    /// Only one version raises, and the other called no outside code that
    /// this one had not called too.
    #[serde(skip)]
    pub shared_calls: bool,
    /// Else the first one only it called, as shown to a reader.
    #[serde(skip)]
    pub lone_call: Option<String>,
    /// The questions the comparison of the results took answers to: is what
    /// one version got from outside the plain value the other gives.
    #[serde(skip)]
    pub settled_by: Vec<String>,
}

/// Changed symbols whose impact scopes overlap, reviewed together.
#[derive(Serialize, Debug, Clone)]
pub struct ChangeSet {
    /// Stable id: the primary changed symbol (a changed function with the most callers).
    pub id: String,
    pub title: String,
    pub changed_symbols: Vec<String>,
    /// Changed symbols, their callers and the functions their values reach.
    pub scope_functions: Vec<String>,
    pub direct_callers: u32,
    pub transitive_callers: u32,
    /// Callers by value flow (strongest over the set's changed symbols).
    pub proven: u32,
    pub none: u32,
    pub unknown: u32,
    /// Conditions the changed values reach.
    pub conditions: u32,
    /// Scenario runs whose entry is in this set's scope.
    pub scenarios: Vec<String>,
}

#[derive(Serialize, Debug, Clone)]
pub struct Callee {
    pub symbol: String,
    pub value_flow: ValueFlow,
}

/// One input or stub explored automatically, with the values tried.
#[derive(Serialize, Debug, Clone)]
pub struct ExploreDimension {
    pub name: String,
    /// `input` (a parameter of the entry), `field` (`param.field` of a record
    /// parameter) or `stub` (a call that cannot be simulated).
    pub kind: &'static str,
    pub values: Vec<TypedValue>,
}

#[derive(Serialize, Debug, Clone)]
pub struct CaseResult {
    pub status: RunStatus,
    pub result: Option<TypedValue>,
    pub reason: Option<String>,
}

#[derive(Serialize, Debug, Clone)]
pub struct ExploreCase {
    pub inputs: BTreeMap<String, TypedValue>,
    /// What the entry returned was called with these inputs, then what
    /// that returned with the next ones: `before` and `after` are what the
    /// last call gave (a factory or decorator and the function it makes).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub then_call: Vec<BTreeMap<String, TypedValue>>,
    /// The scenario the case ran, for Explore's own use.
    #[serde(skip)]
    pub scenario: Option<Box<CaseScenario>>,
    /// Values of `field` dimensions (`order.status`), also part of `inputs`.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub fields: BTreeMap<String, TypedValue>,
    pub stubs: BTreeMap<String, TypedValue>,
    pub before: CaseResult,
    pub after: CaseResult,
    /// Both versions returned values and those values differ.
    pub output_changed: bool,
    pub branch_changed: bool,
    /// An exception in only one version, or different exceptions.
    pub error_changed: bool,
    /// Both versions raised the same exception type.
    pub same_error: bool,
    /// One side is missing, evaluation stopped, or the returned values cannot be compared.
    pub unknown: bool,
    /// Why the case is unknown when neither version's own reason says it:
    /// the rule that set `unknown` (stub values that fit only one version,
    /// returned values that cannot be compared, and so on).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unknown_reason: Option<String>,
    /// The compared outcome relies on code outside the analyzed repository:
    /// a call there gave a placeholder value, or a question about such a
    /// value was answered by a generated stub. The outcome holds only
    /// under the assumptions listed in docs/SIMULATION.md.
    pub external: bool,
    /// Both versions ran to the end and use code outside the analyzed
    /// repository, or a function whose result a stub gives, differently:
    /// another call, other arguments, or a decision about another outside
    /// value (`difference` says which). What they give or do there depends
    /// on that code, so nothing else is said about the case.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub outside_changed: bool,
    /// What differs when the returned values are equal but the case still
    /// counts as an output change (an argument the function leaves
    /// different, such as `self` after `__init__`), or how the versions use
    /// outside code differently (`outside_changed`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub difference: Option<String>,
    /// The same outcome, after the versions did something else outside: the
    /// case becomes `outside_changed` once the rounds are over.
    #[serde(skip)]
    pub other_deeds: Option<String>,
    /// Functions the change reaches that a stub stood in for.
    #[serde(skip)]
    pub hidden: Vec<String>,
    /// The changed statements each version came to (see
    /// [`SideRun::changed_ran`]).
    #[serde(skip)]
    pub changed_ran: [std::collections::BTreeSet<u32>; 2],
    /// [`SideRun::raised_at`] of the new version.
    #[serde(skip)]
    pub raised_at: Option<RaisedAt>,
    /// [`SideRun::may_raise`] of both versions.
    #[serde(skip)]
    pub may_raise: Vec<String>,
    /// [`SideRun::not_set`] of both versions.
    #[serde(skip)]
    pub not_set: Vec<String>,
    /// [`SideRun::followed`] of either version.
    #[serde(skip)]
    pub followed: bool,
    /// The questions about values from outside that only one version asked.
    #[serde(skip)]
    pub asked_by_one: Vec<String>,
    /// How far a changed output or error can be trusted, for cases that
    /// have one (docs/SIMULATION.md, "Confidence of a finding").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confidence: Option<Confidence>,
    /// Why the case has its confidence.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confidence_reason: Option<String>,
}

/// The scenario an Explore case ran, as scenario JSON values.
#[derive(Debug, Clone, Default)]
pub struct CaseScenario {
    pub entry: String,
    pub inputs: BTreeMap<String, serde_json::Value>,
    pub stubs: BTreeMap<String, serde_json::Value>,
    pub then_call: Vec<BTreeMap<String, serde_json::Value>>,
}

/// How far a changed output or error of an Explore case can be trusted.
/// Of 120 findings of the pilot checked by hand, all high ones, 80% of the
/// medium ones and 39% of the low ones were real (docs/PILOT.md).
#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Confidence {
    /// A made-up value of the wrong kind may have caused it, or only an
    /// error changed past code outside the repository.
    Low,
    Medium,
    /// No inputs were made up, or the returned value changed without
    /// relying on code outside the repository.
    High,
}

#[derive(Serialize, Debug, Clone, Default)]
pub struct ExploreCounts {
    /// Cases with equal returned values and no change in branch.
    pub same: u32,
    pub same_error: u32,
    pub output_changed: u32,
    pub branch_changed: u32,
    pub error_changed: u32,
    pub unknown: u32,
    /// Cases in which the versions use code outside the analyzed
    /// repository differently (`outside_changed` of a case).
    pub outside_changed: u32,
    /// Cases that are not unknown and rely on code outside the analyzed
    /// repository (`external` of a case).
    pub external: u32,
}

/// Which combination of values a case ran on, whether a question held it up
/// and whether it counts as `same`.
#[derive(Debug, Clone, Copy)]
pub struct RanCase {
    pub combination: usize,
    pub open: bool,
    pub same: bool,
}

/// How much of the changed code the cases of an entry ran: of its own
/// changed statements or, when only what it calls changed, of those of the
/// functions it calls. Cases with an unknown outcome do not count.
#[derive(Serialize, Debug, Clone, Default, PartialEq, Eq)]
pub struct ChangedLines {
    /// Statements that differ, in both versions together.
    pub statements: u32,
    /// Those at least one case ran.
    pub ran: u32,
    /// Where the others are, the first of them.
    pub not_run: Vec<LinesNotRun>,
}

/// Lines with changed statements that no case ran.
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub struct LinesNotRun {
    /// The function they are in.
    pub function: String,
    /// The version they are lines of: `before` or `after`.
    pub version: &'static str,
    pub start: u32,
    pub end: u32,
}

/// Automatically generated scenarios for one entry function.
#[derive(Serialize, Debug, Clone)]
pub struct Exploration {
    pub entry: String,
    /// Why the entry was not explored (for example a parameter of an unsupported type).
    pub skipped: Option<String>,
    /// Skipped because everything a call of the entry runs is the same code
    /// in both versions: no input can tell them apart.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub same_code: bool,
    /// The entry is new in this change: each case runs the new version
    /// alone, since there is no old one, so nothing is compared. `same`
    /// counts the cases that return a value and `same_error` those that
    /// raise.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub new_code: bool,
    /// A question about a value from outside the analyzed code held up a
    /// case.
    #[serde(skip)]
    pub open_questions: bool,
    /// The first cases all stopped on values a next round can give, so the
    /// others were not run.
    #[serde(skip)]
    pub cut_short: bool,
    /// How each of `cases` came about, while the rounds of the entry run:
    /// the round that answers the open questions takes the other cases
    /// over as they are.
    #[serde(skip)]
    pub ran: Vec<RanCase>,
    /// What is known about the entry besides its cases: what new code
    /// raises, the old and new values of names a module- or class-level
    /// change sets and the functions that read them, what a changed test
    /// checks differently, why Explore stopped before the case limit.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// How much of the changed code the cases with a known outcome ran.
    /// Absent when the entry and what it calls have no changed statement.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changed_lines: Option<ChangedLines>,
    /// What `AnalysisReport::likely_errors` is made of, with the number of
    /// cases.
    #[serde(skip)]
    pub suspects: Vec<(crate::simulation::explore::broken::Suspect, u32)>,
    pub dimensions: Vec<ExploreDimension>,
    /// Number of value combinations; only `cases.len()` of them were run.
    pub combinations: u64,
    pub counts: ExploreCounts,
    pub cases: Vec<ExploreCase>,
}

impl Exploration {
    pub(crate) fn skipped(entry: &str, reason: String) -> Self {
        Self {
            entry: entry.to_owned(),
            skipped: Some(reason),
            same_code: false,
            new_code: false,
            open_questions: false,
            cut_short: false,
            ran: Vec::new(),
            notes: Vec::new(),
            changed_lines: None,
            suspects: Vec::new(),
            dimensions: Vec::new(),
            combinations: 0,
            counts: ExploreCounts::default(),
            cases: Vec::new(),
        }
    }
}

/// A generator's repr with what is left of it (items and end), so two
/// results that differ only there do not read the same in the report.
fn gen_repr(
    v: &crate::languages::python::value::Value,
    g: &crate::languages::python::value::GenState,
) -> String {
    use crate::languages::python::value::GenEnd;
    let head = v.to_string();
    if g.lazy.is_some() {
        return head;
    }
    let rest = &g.items[g.pos.min(g.items.len())..];
    let mut out = head;
    if !rest.is_empty() {
        let shown: Vec<String> = rest.iter().take(5).map(|x| x.to_string()).collect();
        out.push_str(&format!(
            " yielding {}{}",
            shown.join(", "),
            if rest.len() > 5 {
                format!(" (+{} more)", rest.len() - 5)
            } else {
                String::new()
            }
        ));
    }
    let then = if rest.is_empty() { " " } else { ", then " };
    match &g.end {
        GenEnd::Done => match &g.returned {
            None | Some(crate::languages::python::value::Value::None) => {}
            Some(v) => out.push_str(&format!("{then}returning {v}")),
        },
        GenEnd::Raise(ty, msg) if msg.is_empty() => out.push_str(&format!("{then}raising {ty}")),
        GenEnd::Raise(ty, msg) => out.push_str(&format!("{then}raising {ty}: {msg}")),
        GenEnd::Unknown(_) => out.push_str(&format!("{then}unknown")),
    }
    out
}

#[cfg(test)]
mod fact_tests {
    use super::*;

    fn fact(fact: Fact, answer: bool) -> QuestionFact {
        QuestionFact {
            key: String::new(),
            about: "x".into(),
            fact,
            answer,
        }
    }

    #[test]
    fn literals_compare_as_python_does() {
        assert_eq!(Lit::Int(1).equals(&Lit::Float(1.0)), Some(true));
        assert_eq!(Lit::Bool(true).equals(&Lit::Int(1)), Some(true));
        assert_eq!(Lit::Int(0).equals(&Lit::None), Some(false));
        assert_eq!(Lit::Str("1".into()).equals(&Lit::Int(1)), Some(false));
        assert_eq!(
            Lit::Float(f64::NAN).equals(&Lit::Float(f64::NAN)),
            Some(false)
        );
        // An IntEnum member may equal a number; two names may be one member.
        assert_eq!(Lit::Enum("m.C.A".into()).equals(&Lit::Int(1)), None);
        assert_eq!(
            Lit::Enum("m.C.A".into()).equals(&Lit::Enum("m.C.B".into())),
            None
        );
        assert_eq!(Lit::Str(String::new()).truthy(), Some(false));
        assert_eq!(Lit::Enum("m.C.A".into()).truthy(), None);
    }

    #[test]
    fn answers_fit_one_value_or_not() {
        let eq = |v: Lit, a: bool| fact(Fact::Eq(v), a);
        let fit = |facts: &[QuestionFact]| facts_fit(&facts.iter().collect::<Vec<_>>());
        assert_eq!(
            fit(&[eq(Lit::Int(200), true), eq(Lit::Int(204), false)]),
            Some(true)
        );
        assert_eq!(
            fit(&[eq(Lit::Int(200), true), eq(Lit::Int(204), true)]),
            Some(false)
        );
        assert_eq!(
            fit(&[eq(Lit::Str("dev".into()), true), fact(Fact::Truthy, false)]),
            Some(false)
        );
        assert_eq!(
            fit(&[eq(Lit::None, true), fact(Fact::Truthy, false)]),
            Some(true)
        );
        // No equality holds: some other value fits (`[0]`).
        assert_eq!(
            fit(&[
                eq(Lit::Int(0), false),
                eq(Lit::None, false),
                fact(Fact::Truthy, true)
            ]),
            Some(true)
        );
        // False but not `""`: only a value of another type (`0`, `None`).
        assert_eq!(
            fit(&[
                eq(Lit::Str(String::new()), false),
                fact(Fact::Truthy, false)
            ]),
            None
        );
        assert_eq!(
            fit(&[eq(Lit::Str("a".into()), false), fact(Fact::Truthy, false)]),
            Some(true)
        );
        assert_eq!(
            fit(&[eq(Lit::Enum("m.C.A".into()), true), eq(Lit::Int(1), false)]),
            None
        );
    }

    #[test]
    fn answers_about_the_order_fit_one_number_or_text() {
        let eq = |v: i64, a: bool| fact(Fact::Eq(Lit::Int(v)), a);
        let is = |op: Order, v: i64, a: bool| fact(Fact::Order(op, Lit::Int(v)), a);
        let fit = |facts: &[QuestionFact]| facts_fit(&facts.iter().collect::<Vec<_>>());
        use Order::*;
        // `x >= 400` and not `x > 400`: 400. The other way round: nothing.
        assert_eq!(fit(&[is(Ge, 400, true), is(Gt, 400, false)]), Some(true));
        assert_eq!(fit(&[is(Ge, 400, false), is(Gt, 400, true)]), Some(false));
        assert_eq!(
            fit(&[is(Ge, 400, true), is(Gt, 400, false), eq(400, false)]),
            Some(false)
        );
        assert_eq!(fit(&[is(Gt, 3, true), is(Lt, 9, true)]), Some(true));
        assert_eq!(fit(&[is(Gt, 9, true), is(Lt, 3, true)]), Some(false));
        // Only a fraction is above 3 and below 4.
        assert_eq!(fit(&[is(Gt, 3, true), is(Lt, 4, true)]), None);
        assert_eq!(
            fit(&[
                is(Gt, 3, true),
                fact(Fact::Order(Lt, Lit::Float(3.5)), true)
            ]),
            Some(true)
        );
        assert_eq!(fit(&[is(Gt, 3, true), eq(5, true)]), Some(true));
        assert_eq!(fit(&[is(Gt, 3, true), eq(2, true)]), Some(false));
        // `None > 3` raises.
        assert_eq!(
            fit(&[is(Gt, 3, false), fact(Fact::Eq(Lit::None), true)]),
            Some(false)
        );
        assert_eq!(
            fit(&[is(Gt, 3, true), fact(Fact::Truthy, false)]),
            Some(false)
        );
        assert_eq!(
            fit(&[is(Lt, 3, true), fact(Fact::Truthy, false)]),
            Some(true)
        );
        let text = |op: Order, v: &str, a: bool| fact(Fact::Order(op, Lit::Str(v.into())), a);
        assert_eq!(fit(&[text(Lt, "b", true), text(Gt, "a", true)]), Some(true));
        assert_eq!(
            fit(&[text(Lt, "a", true), text(Gt, "b", true)]),
            Some(false)
        );
        // Compared with a number and a text.
        assert_eq!(fit(&[text(Lt, "a", true), is(Gt, 1, true)]), None);
    }

    #[test]
    fn two_values_are_less_equal_or_greater() {
        let than = |op: Option<Order>, a: bool| fact(Fact::Than(op), a);
        let fit = |facts: &[QuestionFact]| facts_fit(&facts.iter().collect::<Vec<_>>());
        let (lt, gt, le) = (Some(Order::Lt), Some(Order::Gt), Some(Order::Le));
        assert_eq!(fit(&[than(lt, true), than(gt, true)]), Some(false));
        assert_eq!(fit(&[than(lt, true), than(None, true)]), Some(false));
        assert_eq!(fit(&[than(lt, false), than(gt, false)]), Some(true));
        assert_eq!(
            fit(&[than(lt, false), than(gt, false), than(None, false)]),
            Some(false)
        );
        assert_eq!(fit(&[than(le, true), than(None, false)]), Some(true));
        assert_eq!(
            fit(&[than(le, true), than(None, false), than(lt, false)]),
            Some(false)
        );
    }

    #[test]
    fn a_length_is_a_whole_number_from_zero() {
        let len = |f: Fact, a: bool| QuestionFact {
            about: "len(load()#1)".into(),
            ..fact(f, a)
        };
        let is = |op: Order, v: i64, a: bool| len(Fact::Order(op, Lit::Int(v)), a);
        let fit = |facts: &[QuestionFact]| facts_fit(&facts.iter().collect::<Vec<_>>());
        assert_eq!(
            fit(&[is(Order::Gt, 0, true), is(Order::Ge, 1, false)]),
            Some(false)
        );
        assert_eq!(fit(&[is(Order::Lt, 0, true)]), Some(false));
        assert_eq!(
            fit(&[is(Order::Lt, 1, true), len(Fact::Truthy, true)]),
            Some(false)
        );
        assert_eq!(
            fit(&[len(Fact::Eq(Lit::Int(0)), false), len(Fact::Truthy, false)]),
            Some(false)
        );
        assert_eq!(
            fit(&[
                len(Fact::Eq(Lit::Int(0)), false),
                len(Fact::Eq(Lit::Int(1)), false),
                is(Order::Lt, 2, true)
            ]),
            Some(false)
        );
    }
}
