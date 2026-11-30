//! Public report model (`analysis.json`), schema version 0.1.
//!
//! Language-neutral and serialized independently of internal indexes
//! (SDD §8). All collections are sorted before serialization so identical
//! inputs give byte-identical output (N01). The JSON Schema lives in
//! `docs/schema/analysis.schema.json`; it is unstable before 1.0.

use serde::Serialize;

pub const SCHEMA_VERSION: &str = "0.1";

#[derive(Serialize, Debug)]
pub struct AnalysisReport {
    pub schema_version: &'static str,
    pub tool: Tool,
    pub comparison: Comparison,
    pub snapshots: Snapshots,
    pub matches: Vec<Match>,
    pub changed_symbols: Vec<ChangedSymbol>,
    pub impacts: Vec<Impact>,
    pub diagnostics: Vec<Diagnostic>,
    pub completeness: Completeness,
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
}

#[derive(Serialize, Debug)]
pub struct Snapshots {
    pub before: SnapshotGraph,
    pub after: SnapshotGraph,
}

#[derive(Serialize, Debug, Default)]
pub struct SnapshotGraph {
    pub sha: String,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    pub unresolved_calls: Vec<UnresolvedCall>,
}

#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum NodeKind {
    Module,
    Class,
    Function,
    External,
}

#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Resolution {
    Resolved,
    Possible,
    Unresolved,
}

/// Repository-relative UTF-8 path; lines from 1; columns from 1 in UTF-8
/// bytes; end exclusive (SDD §8.1, ADR 0003).
#[derive(Serialize, Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Span {
    pub path: String,
    pub start_line: u64,
    pub start_column: u64,
    pub end_line: u64,
    pub end_column: u64,
}

#[derive(Serialize, Debug, Clone)]
pub struct Node {
    pub id: String,
    pub kind: NodeKind,
    pub language: &'static str,
    pub symbol: String,
    /// `None` for external nodes (no source in the snapshot).
    pub source: Option<Span>,
}

#[derive(Serialize, Debug, Clone)]
pub struct Callsite {
    pub id: String,
    pub source: Option<Span>,
    /// `call` for a call expression, `decorator`, or `implicit:<role>` for
    /// calls the interpreter makes without a call expression.
    pub construct: String,
}

#[derive(Serialize, Debug, Clone)]
pub struct Edge {
    pub id: String,
    pub kind: &'static str,
    pub from: String,
    pub to: String,
    pub resolution: Resolution,
    pub callsite: Callsite,
}

#[derive(Serialize, Debug, Clone)]
pub struct UnresolvedCall {
    pub caller: String,
    pub callsite: Callsite,
    pub cause: String,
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
    /// in the first snapshot listed.
    pub path: Vec<String>,
}

#[derive(Serialize, Debug, Clone)]
pub struct Impact {
    pub changed_symbol: String,
    pub callers: Vec<Caller>,
    /// True when the traversal stopped at `max_nodes`.
    pub truncated: bool,
}

#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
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
}

#[derive(Serialize, Debug)]
pub struct Completeness {
    pub static_status: StaticStatus,
    pub reasons: Vec<String>,
    pub before: Counts,
    pub after: Counts,
}
