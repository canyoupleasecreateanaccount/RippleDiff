//! RippleDiff: change impact across two Git commits.
//!
//! v0.1 scope: immutable snapshots, changed callables, call graph with
//! source evidence, direct and transitive callers, `analysis.json`.
//! Static analysis never imports or executes the analyzed code.

pub mod analysis;
pub mod diff;
pub mod git;
pub mod languages;
pub mod model;
pub mod report;

use std::path::PathBuf;

use anyhow::Result;
use clap::{Parser, Subcommand, ValueEnum};

use languages::python::{self, Side};
use model::{
    AnalysisReport, Analyzer, ChangeStatus, Comparison, ComparisonMode, Completeness, Diagnostic,
    ImpactKind, Severity, Snapshots, StaticStatus, Tool,
};

pub const EXIT_OK: i32 = 0;
pub const EXIT_INPUT: i32 = 2;
pub const EXIT_ANALYSIS: i32 = 3;
pub const EXIT_REPORT: i32 = 4;

#[derive(Parser, Debug)]
#[command(
    name = "ripplediff",
    version,
    about = "Change impact across two Git commits. Static analysis never runs the analyzed code."
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Analyze the change between two commits and write analysis.json.
    Analyze(AnalyzeArgs),
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum ModeArg {
    /// Compare head with merge-base(base, head): the contribution of a PR.
    MergeBase,
    /// Compare the two commits as given.
    Direct,
}

#[derive(clap::Args, Debug)]
pub struct AnalyzeArgs {
    /// Path to the Git repository.
    #[arg(long, default_value = ".")]
    pub repo: PathBuf,
    /// Base ref (for example origin/main).
    #[arg(long)]
    pub base: String,
    /// Head ref.
    #[arg(long, default_value = "HEAD")]
    pub head: String,
    #[arg(long, value_enum, default_value_t = ModeArg::MergeBase)]
    pub comparison: ModeArg,
    /// Output directory (created if missing; must not contain unrelated files).
    #[arg(long, default_value = "ripplediff-report")]
    pub out: PathBuf,
    /// Only report impact for this changed symbol (canonical dotted name).
    #[arg(long)]
    pub symbol: Option<String>,
    /// Directory, relative to the repository root, that Python imports resolve from.
    #[arg(long, default_value = ".")]
    pub source_root: String,
    /// Stop each caller traversal after this many nodes and mark it truncated.
    #[arg(long, default_value_t = 100_000)]
    pub max_nodes: usize,
}

/// Run the CLI and return the process exit code.
pub fn run(cli: Cli) -> i32 {
    match cli.command {
        Command::Analyze(args) => match analyze(&args) {
            Ok(code) => code,
            Err(e) => {
                let code = if e.downcast_ref::<git::InputError>().is_some() {
                    EXIT_INPUT
                } else if e.downcast_ref::<ReportError>().is_some() {
                    EXIT_REPORT
                } else {
                    EXIT_ANALYSIS
                };
                eprintln!("error: {e:#}");
                code
            }
        },
    }
}

#[derive(Debug)]
struct ReportError(String);

impl std::fmt::Display for ReportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ReportError {}

fn short(sha: &str) -> &str {
    &sha[..sha.len().min(12)]
}

pub fn build_report(args: &AnalyzeArgs) -> Result<AnalysisReport> {
    git::check_repository(&args.repo)?;
    let requested_base_sha = git::resolve_commit(&args.repo, &args.base)?;
    let head_sha = git::resolve_commit(&args.repo, &args.head)?;
    let (mode, base_sha) = match args.comparison {
        ModeArg::MergeBase => (
            ComparisonMode::MergeBase,
            git::merge_base(&args.repo, &requested_base_sha, &head_sha)?,
        ),
        ModeArg::Direct => (ComparisonMode::Direct, requested_base_sha.clone()),
    };

    let before_snap = git::export_python(&args.repo, &base_sha)?;
    let after_snap = git::export_python(&args.repo, &head_sha)?;
    let before = python::analyze(
        before_snap.dir.path(),
        &before_snap.files,
        &args.source_root,
        Side::Before,
    )?;
    let after = python::analyze(
        after_snap.dir.path(),
        &after_snap.files,
        &args.source_root,
        Side::After,
    )?;

    let mut diagnostics: Vec<Diagnostic> = before
        .diagnostics
        .iter()
        .chain(&after.diagnostics)
        .cloned()
        .collect();
    let mut before_counts = before.counts.clone();
    let mut after_counts = after.counts.clone();
    for (snap, side, counts) in [
        (&before_snap, Side::Before, &mut before_counts),
        (&after_snap, Side::After, &mut after_counts),
    ] {
        counts.skipped_files = snap.stats.skipped.len() as u64;
        for (path, reason) in &snap.stats.skipped {
            diagnostics.push(Diagnostic {
                code: "RD001",
                severity: Severity::Warning,
                message: format!("skipped: {reason}"),
                snapshot: Some(side.name()),
                path: Some(path.clone()),
            });
        }
    }

    let (matches, mut changed) = diff::compare(&before, &after);
    if let Some(symbol) = &args.symbol {
        if !changed.iter().any(|c| &c.symbol == symbol) {
            return Err(git::InputError(format!(
                "--symbol {symbol} is not a changed symbol in this comparison"
            ))
            .into());
        }
        changed.retain(|c| &c.symbol == symbol);
    }
    let mut impacts = Vec::new();
    for c in &changed {
        let b = c.before_id.as_deref().map(|id| (&before.graph, id));
        let a = c.after_id.as_deref().map(|id| (&after.graph, id));
        impacts.push(analysis::impact(&c.symbol, b, a, args.max_nodes));
    }

    let mut reasons = Vec::new();
    let failures = before_counts.parse_failures + after_counts.parse_failures;
    if failures > 0 {
        reasons.push(format!("{failures} Python file(s) could not be parsed"));
    }
    let skipped = before_counts.skipped_files + after_counts.skipped_files;
    if skipped > 0 {
        reasons.push(format!(
            "{skipped} Python file(s) skipped (symlink, submodule, size or path)"
        ));
    }
    let unresolved = before_counts.unresolved_calls + after_counts.unresolved_calls;
    if unresolved > 0 {
        reasons.push(format!("{unresolved} call site(s) with unresolved targets"));
    }
    if impacts.iter().any(|i| i.truncated) {
        reasons.push(format!(
            "caller traversal truncated at {} nodes",
            args.max_nodes
        ));
    }
    if diagnostics.iter().any(|d| d.code == "RD302") {
        reasons.push("some call sites could not be mapped to source".into());
    }
    diagnostics.sort();
    diagnostics.dedup();

    let mut before_graph = before.graph;
    before_graph.sha = base_sha.clone();
    let mut after_graph = after.graph;
    after_graph.sha = head_sha.clone();
    Ok(AnalysisReport {
        schema_version: model::SCHEMA_VERSION,
        tool: Tool {
            name: "ripplediff",
            version: env!("CARGO_PKG_VERSION"),
            analyzers: vec![
                Analyzer {
                    name: "pycg",
                    version: "2.0.0@b9c8fdfc6ce1b62ed2c3c46a4b6d93b321edcd1f",
                },
                Analyzer {
                    name: "ruff_python_parser",
                    version: "0.0.22",
                },
            ],
        },
        comparison: Comparison {
            mode,
            requested_base: args.base.clone(),
            requested_head: args.head.clone(),
            base_sha,
            head_sha,
            requested_base_sha,
        },
        snapshots: Snapshots {
            before: before_graph,
            after: after_graph,
        },
        matches,
        changed_symbols: changed,
        impacts,
        completeness: Completeness {
            static_status: if reasons.is_empty() {
                StaticStatus::Complete
            } else {
                StaticStatus::Partial
            },
            reasons,
            before: before_counts,
            after: after_counts,
        },
        diagnostics,
    })
}

fn analyze(args: &AnalyzeArgs) -> Result<i32> {
    report::prepare_output(&args.out)?;
    let report = build_report(args)?;
    let path = report::write_json(&args.out, &report).map_err(|e| ReportError(format!("{e:#}")))?;

    let c = &report.comparison;
    println!(
        "RippleDiff {}: before {} -> after {} ({})",
        env!("CARGO_PKG_VERSION"),
        short(&c.base_sha),
        short(&c.head_sha),
        match c.mode {
            ComparisonMode::MergeBase => "merge-base",
            ComparisonMode::Direct => "direct",
        }
    );
    let callables: Vec<_> = report
        .changed_symbols
        .iter()
        .filter(|s| s.kind != model::NodeKind::Module)
        .collect();
    println!("Changed callables: {}", callables.len());
    for s in &report.changed_symbols {
        let status = match s.status {
            ChangeStatus::Added => "added",
            ChangeStatus::Removed => "removed",
            ChangeStatus::Modified => "modified",
            ChangeStatus::Unchanged => "unchanged",
        };
        let impact = report.impacts.iter().find(|i| i.changed_symbol == s.symbol);
        let (direct, transitive) = impact.map_or((0, 0), |i| {
            (
                i.callers
                    .iter()
                    .filter(|c| c.kind == ImpactKind::Direct)
                    .count(),
                i.callers
                    .iter()
                    .filter(|c| c.kind == ImpactKind::Transitive)
                    .count(),
            )
        });
        println!(
            "  {} [{status}]: {direct} direct, {transitive} transitive caller(s)",
            s.symbol
        );
    }
    match report.completeness.static_status {
        StaticStatus::Complete => println!("Analysis: complete for the supported static model"),
        StaticStatus::Partial => println!(
            "Analysis: partial ({})",
            report.completeness.reasons.join("; ")
        ),
    }
    println!("Report: {}", path.display());
    println!("Static impact is not a verification of runtime behavior.");
    Ok(EXIT_OK)
}
