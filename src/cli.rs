//! The `ripplediff` command line (feature `cli`).

use std::path::PathBuf;

use anyhow::Result;
use clap::{Parser, Subcommand, ValueEnum};

use crate::fast::HashMap;
use std::collections::{BTreeMap, BTreeSet};

use crate::analysis::value;
use crate::languages::python::level::{self, Levels};
use crate::languages::python::{self, ANALYSIS_STACK_BYTES, Side, flow};
use crate::model::{self};
use crate::model::{
    AnalysisReport, Analyzer, ChangeStatus, Comparison, ComparisonMode, Completeness, Diagnostic,
    EdgeKind, ImpactKind, Severity, Snapshots, StaticStatus, Tool, ValueFlow, ValueImpact,
    ValueNode,
};
use crate::{analysis, diff, git, report, scan, simulation};

mod completeness;

pub const EXIT_OK: i32 = 0;
pub const EXIT_INPUT: i32 = 2;
pub const EXIT_ANALYSIS: i32 = 3;
pub const EXIT_REPORT: i32 = 4;
/// `--strict` only: reports were written, but the analysis is partial.
pub const EXIT_PARTIAL: i32 = 5;

/// `println!` for a reader that may leave early (`ripplediff … | head`): the
/// reports are files, so a line nobody reads ends nothing.
macro_rules! say {
    ($($text:tt)*) => {{
        use std::io::Write;
        let _ = writeln!(std::io::stdout(), $($text)*);
    }};
}

/// The same for messages.
macro_rules! warn {
    ($($text:tt)*) => {{
        use std::io::Write;
        let _ = writeln!(std::io::stderr(), $($text)*);
    }};
}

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
    /// Write a scenario skeleton for an entry function (inputs and boundary
    /// stubs to fill in) to stdout or a file.
    ScenarioTemplate(TemplateArgs),
}

#[derive(clap::Args, Debug)]
pub struct TemplateArgs {
    #[arg(long, default_value = ".")]
    pub repo: PathBuf,
    #[arg(long)]
    pub base: String,
    #[arg(long, default_value = "HEAD")]
    pub head: String,
    #[arg(long, value_enum, default_value_t = ModeArg::MergeBase)]
    pub comparison: ModeArg,
    #[arg(long, default_value = ".")]
    pub source_root: String,
    /// Canonical symbol of the entry function (for example shop.api.checkout).
    #[arg(long)]
    pub entry: String,
    /// Write to this file instead of stdout (refuses to overwrite).
    #[arg(long)]
    pub out: Option<PathBuf>,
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
    /// Analyze a patch (`git diff`, `git format-patch` or `diff -u`
    /// output) applied to `--base` instead of a head commit. The patch is
    /// applied in memory; nothing is checked out or run. Compares `--base`
    /// with the patch applied, directly.
    #[arg(long, conflicts_with = "head")]
    pub patch: Option<PathBuf>,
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
    /// Run this scenario file in both versions (repeatable). Simulation
    /// evaluates the supported subset on the syntax tree; it never runs the
    /// analyzed code.
    #[arg(long = "scenario")]
    pub scenarios: Vec<PathBuf>,
    /// `scope`: only changed symbols, their callers, functions the value
    /// reaches and their direct callees. `full`: the whole call graph.
    #[arg(long, value_enum, default_value_t = GraphArg::Scope)]
    pub graph: GraphArg,
    /// Do not write report.html.
    #[arg(long)]
    pub no_html: bool,
    /// Link to the uploaded report artifact, added to summary.md (https only).
    #[arg(long)]
    pub artifact_url: Option<String>,
    /// Exit with code 5 when the analysis is partial (after writing the reports).
    #[arg(long)]
    pub strict: bool,
    /// Generate scenarios automatically for every function in the change sets
    /// and run them in both versions (values from annotations and code constants).
    #[arg(long)]
    pub explore: bool,
    /// Most generated cases per function with --explore.
    #[arg(long, default_value_t = simulation::explore::DEFAULT_MAX_CASES)]
    pub explore_cases: usize,
    /// Most functions explored with --explore (changed functions first,
    /// then the nearest callers and callees). Functions skipped for an
    /// unsupported parameter or class do not count.
    #[arg(long, default_value_t = DEFAULT_EXPLORED_FUNCTIONS)]
    pub explore_functions: usize,
    /// The work done exploring with --explore: about that of so many
    /// seconds of one core, and the same on every machine. Exploration
    /// stops after twice the time at the latest; functions left then are
    /// listed as skipped (0: no limit).
    #[arg(long, default_value_t = DEFAULT_EXPLORE_SECONDS)]
    pub explore_seconds: u64,
    /// Threads Explore runs on (default: the cores, at most 4). Functions
    /// that pass inputs to each other are explored on one thread, in order;
    /// 1 explores every function on one thread.
    #[arg(long)]
    pub explore_threads: Option<usize>,
    /// Most objects PyCG keeps for one value before it gives up on it
    /// (calls through it are unresolved): a number, or `auto` for 1000, or
    /// 100 when a commit has more than 20 MB of Python.
    #[arg(long, default_value = "auto", value_parser = parse_pycg_cap)]
    pub pycg_cap: PycgCap,
    /// Keep the call graph of each analyzed commit in this directory and
    /// reuse it when the same Python files are analyzed again (the base of
    /// a pull request at each push). Entries are never removed.
    #[arg(long)]
    pub cache_dir: Option<PathBuf>,
}

/// PyCG's object cap (`--pycg-cap`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PycgCap {
    Auto,
    Objects(u32),
}

fn parse_pycg_cap(s: &str) -> std::result::Result<PycgCap, String> {
    if s == "auto" {
        return Ok(PycgCap::Auto);
    }
    match s.parse::<u32>() {
        Ok(n) if n > 0 => Ok(PycgCap::Objects(n)),
        _ => Err(format!("expected `auto` or a positive number, not `{s}`")),
    }
}

/// PyCG's own default object cap.
const PYCG_CAP: u32 = pycg_analysis::CAP_DEFAULT_OBJECTS;
/// `--pycg-cap auto` on a commit with more Python than this.
const LARGE_PYTHON_BYTES: u64 = 20_000_000;

/// Largest snapshot (bytes of Python) whose two commits are analyzed at
/// the same time: each call graph analysis of a larger one may take
/// gigabytes. Up to this size the value flow, which both commits have at
/// once anyway, takes more.
const PARALLEL_STATIC_BYTES: u64 = 40_000_000;
const LARGE_PYCG_CAP: u32 = 100;

/// See [`AnalyzeArgs::explore_seconds`].
const DEFAULT_EXPLORE_SECONDS: u64 = 60;

/// How a function Explore may run is tied to the change.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Tie {
    Changed,
    /// It calls a changed function, or reads a value the change sets at
    /// import, over as many steps.
    Uses(u32),
    /// It holds what a call of a changed function gave at import.
    HoldsResult(u32),
    /// A changed value gets to it only through an object or a container
    /// that holds it.
    ThroughObjects(u32),
    /// A changed function calls it.
    Called,
}

impl Tie {
    /// How far from the change it is: Explore runs the nearest functions
    /// first. On 57 pilot commits 10% of the changed functions it ran gave
    /// another result, 8%, 4% and 2% of those one, two and three steps
    /// away, a fifth of those one or two steps away through an object, one
    /// in 250 of those farther away and none of what changed functions call.
    fn rank(self) -> (u32, Tie) {
        let far = match self {
            Tie::Changed => 0,
            Tie::Uses(steps) => steps.max(1),
            Tie::HoldsResult(steps) | Tie::ThroughObjects(steps) => steps.saturating_add(2),
            Tie::Called => NEAR + 3,
        };
        (far, self)
    }
}

/// Explore runs the functions at most this far from the change before all
/// others, whoever calls whom.
const NEAR: u32 = 3;

/// Most functions explored with --explore.
const DEFAULT_EXPLORED_FUNCTIONS: usize = 100;
/// The work (see [`simulation::work`]) handed out to the functions for each
/// second of --explore-seconds.
const WORK_PER_SECOND: u64 = 250_000;
/// Functions take more than their share (its first cases run however long
/// they take): at this many times the work handed out, those not explored
/// yet are left out.
const MOST_WORK: u64 = 2;
/// The least work the rounds of a function get, by how far from the change
/// it is (see [`Tie::rank`]): what a changed one does is what the report is
/// for.
fn least_share(far: u32) -> u64 {
    match far {
        0 => 300_000,
        1 => 150_000,
        _ => 50_000,
    }
}
/// Evaluation steps all explorations of one run may spend together.
const MAX_RUN_EXPLORE_STEPS: u64 = 150_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum GraphArg {
    Scope,
    Full,
}

/// A built report plus the slice bundles the HTML report embeds.
pub struct Built {
    pub report: AnalysisReport,
    pub bundles: (python::bundle::BundleData, python::bundle::BundleData),
}

/// Keep nodes owned by `symbols`, the direct CALLS targets of those nodes,
/// and the edges between kept nodes.
fn prune(graph: &mut model::SnapshotGraph, symbols: &BTreeSet<String>) {
    let mut keep: BTreeSet<String> = graph
        .nodes
        .iter()
        .filter(|n| symbols.contains(&n.symbol))
        .map(|n| n.id.clone())
        .collect();
    let targets: Vec<String> = graph
        .edges
        .iter()
        .filter(|e| e.kind == EdgeKind::Calls && keep.contains(&e.from))
        .map(|e| e.to.clone())
        .collect();
    keep.extend(targets);
    graph.nodes.retain(|n| keep.contains(&n.id));
    graph
        .edges
        .retain(|e| keep.contains(&e.from) && keep.contains(&e.to));
    graph.unresolved_calls.retain(|u| keep.contains(&u.caller));
}

/// Run the CLI and return the process exit code.
pub fn run(cli: Cli) -> i32 {
    let spawned = std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("analysis".into())
            .stack_size(ANALYSIS_STACK_BYTES)
            .spawn_scoped(scope, || run_on_this_thread(&cli))
            .map(|thread| thread.join())
    });
    match spawned {
        Ok(Ok(code)) => code,
        Ok(Err(panic)) => std::panic::resume_unwind(panic),
        // No address space for the stack (for example under `ulimit -v`).
        Err(_) => run_on_this_thread(&cli),
    }
}

fn run_on_this_thread(cli: &Cli) -> i32 {
    let outcome = match &cli.command {
        Command::Analyze(args) => analyze(args),
        Command::ScenarioTemplate(args) => scenario_template(args),
    };
    {
        match outcome {
            Ok(code) => code,
            Err(e) => {
                let code = if e.downcast_ref::<git::InputError>().is_some() {
                    EXIT_INPUT
                } else if e.downcast_ref::<ReportError>().is_some() {
                    EXIT_REPORT
                } else {
                    EXIT_ANALYSIS
                };
                warn!("error: {e:#}");
                code
            }
        }
    }
}

struct Loaded {
    mode: ComparisonMode,
    requested_base_sha: String,
    base_sha: String,
    head_sha: String,
    before_snap: git::Snapshot,
    after_snap: git::Snapshot,
    before: python::PythonSnapshot,
    after: python::PythonSnapshot,
    /// Why PyCG ran with a lower object cap than its default.
    cap_note: Option<String>,
    /// With a patch: the files it changes, of every kind (read from Git
    /// otherwise).
    patched: Option<git::ChangedFiles>,
    /// Packages named as the code imports them.
    layout: python::layout::Layout,
}

/// Bytes of the files a snapshot exported.
fn snapshot_bytes(snap: &git::Snapshot) -> u64 {
    snap.files
        .iter()
        .filter_map(|f| std::fs::metadata(snap.dir.path().join(f)).ok())
        .map(|m| m.len())
        .sum()
}

/// A patch file larger than this is refused.
const MAX_PATCH_BYTES: u64 = 64 * 1024 * 1024;

fn load(
    repo: &std::path::Path,
    base: &str,
    head: &str,
    comparison: ModeArg,
    source_root: &str,
    cap: PycgCap,
    cache_dir: Option<&std::path::Path>,
) -> Result<Loaded> {
    let mut l = load_from(
        repo,
        base,
        head,
        None,
        comparison,
        source_root,
        cap,
        cache_dir,
    )?;
    at_once(|| l.before.link(), || l.after.link())?;
    Ok(l)
}

/// What the values of a changed function reach in one version.
#[derive(Default)]
struct Reach {
    nodes: Vec<ValueNode>,
    functions: BTreeSet<String>,
    /// Those of `functions` where the value was found in code (see
    /// `value::Reached::via_value`).
    proven: BTreeSet<String>,
    truncated: bool,
}

impl Reach {
    /// Of each function by its `seeds`; nothing for one the version has not.
    fn of<'s>(
        flow: &value::FlowGraph,
        seeds: impl Iterator<Item = Option<&'s [String]>>,
        max_nodes: usize,
    ) -> Vec<Reach> {
        let mut walker = value::Walker::new(flow);
        let mut reach = |seeds: &[String]| {
            let t = walker.walk(seeds, max_nodes, &mut |_| None);
            let (mut functions, mut proven) = (BTreeSet::new(), BTreeSet::new());
            let found = t.reached.into_iter().filter_map(|(id, r)| {
                let n = flow.nodes.get(&id)?;
                functions.insert(n.function.as_str());
                if r.via_value {
                    proven.insert(n.function.as_str());
                }
                Some(ValueNode {
                    id,
                    kind: n.kind,
                    function: n.function.clone(),
                    label: n.label.clone(),
                    distance: r.distance,
                    resolution: r.resolution,
                    boundary: r.boundary,
                })
            });
            let mut nodes: Vec<ValueNode> = found.collect();
            nodes.sort_by(|a, b| a.distance.cmp(&b.distance).then(a.id.cmp(&b.id)));
            let names = |all: BTreeSet<&str>| all.into_iter().map(str::to_owned).collect();
            Reach {
                nodes,
                functions: names(functions),
                proven: names(proven),
                truncated: t.truncated,
            }
        };
        seeds
            .map(|s| s.map(&mut reach).unwrap_or_default())
            .collect()
    }
}

/// Values made at import from calls that read other such values.
const MAX_IMPORT_STEPS: u32 = 4;

/// The functions the changed symbol `c` reaches through values made at
/// import: those that read one, with their callers.
fn reached_at_import(
    levels: &Levels,
    c: &model::ChangedSymbol,
    impact: &model::Impact,
    snaps: [(&python::PythonSnapshot, &analysis::Calls); 2],
    max_nodes: usize,
) -> level::Reached {
    if c.same_code || simulation::explore::in_tests(snaps.map(|(s, _)| &s.modules), &c.symbol) {
        return level::Reached::default();
    }
    let mut found = levels.reached(c, impact);
    let callers = |of: &BTreeMap<String, u32>| {
        let mut callers: BTreeMap<String, u32> = BTreeMap::new();
        for (snap, calls) in snaps {
            let ids: Vec<&str> = of
                .keys()
                .filter_map(|f| Some(snap.callables.get(f)?.id.as_str()))
                .collect();
            for (f, distance) in analysis::callers_of(calls, &ids, max_nodes) {
                if !simulation::explore::in_tests([&snap.modules], &f) {
                    let at = callers.entry(f).or_insert(distance + 1);
                    *at = (distance + 1).min(*at);
                }
            }
        }
        callers
    };
    for (f, steps) in callers(&found.readers) {
        found.readers.entry(f).or_insert(steps);
    }
    // The import may run any of these for another value
    // (`manager = build()`, where `build` reads the constant).
    let mut new = found.readers.clone();
    let mut made = found.of_calls.clone();
    for round in 1..=MAX_IMPORT_STEPS {
        made.extend(levels.made_by_calls(new.keys().map(String::as_str)));
        made.retain(|f, _| !new.contains_key(f));
        for (f, steps) in callers(&made) {
            made.entry(f).or_insert(steps);
        }
        new = std::mem::take(&mut made);
        if round > 1 {
            new.retain(|f, _| !found.of_calls.contains_key(f));
        }
        new.retain(|f, _| !found.readers.contains_key(f));
        if new.is_empty() {
            break;
        }
        for (f, steps) in &new {
            found.of_calls.entry(f.clone()).or_insert(steps + round);
        }
    }
    found
}

/// Both at the same time, `before` on a thread of its own.
fn at_once<B: Send, A>(
    before: impl FnOnce() -> B + Send,
    after: impl FnOnce() -> A,
) -> Result<(B, A)> {
    std::thread::scope(|scope| {
        let before = std::thread::Builder::new()
            .stack_size(ANALYSIS_STACK_BYTES)
            .spawn_scoped(scope, before)?;
        let after = after();
        let before = before
            .join()
            .unwrap_or_else(|p| std::panic::resume_unwind(p));
        Ok((before, after))
    })
}

/// `head` is a commit, or with `patch` the patch applied to `base`.
#[allow(clippy::too_many_arguments)]
fn load_from(
    repo: &std::path::Path,
    base: &str,
    head: &str,
    patch: Option<&std::path::Path>,
    comparison: ModeArg,
    source_root: &str,
    cap: PycgCap,
    cache_dir: Option<&std::path::Path>,
) -> Result<Loaded> {
    git::check_repository(repo)?;
    let requested_base_sha = git::resolve_commit(repo, base)?;
    let (mode, base_sha, head_sha, before_snap, after_snap, patched) = match patch {
        Some(file) => {
            let unreadable = |e: std::io::Error| {
                git::InputError(format!("cannot read the patch {}: {e}", file.display()))
            };
            let size = std::fs::metadata(file).map_err(unreadable)?.len();
            if size > MAX_PATCH_BYTES {
                return Err(git::InputError(format!(
                    "the patch {} is larger than {MAX_PATCH_BYTES} bytes",
                    file.display()
                ))
                .into());
            }
            let bytes = std::fs::read(file).map_err(unreadable)?;
            let files = git::patch::parse(&String::from_utf8_lossy(&bytes))?;
            let before_snap = git::export_python(repo, &requested_base_sha, source_root)?;
            let id = git::digest(&[requested_base_sha.as_bytes(), &bytes]);
            let (after_snap, changed) = git::apply_patch(repo, &before_snap, &files, &id)?;
            (
                ComparisonMode::Direct,
                requested_base_sha.clone(),
                id,
                before_snap,
                after_snap,
                Some(changed),
            )
        }
        None => {
            let head_sha = git::resolve_commit(repo, head)?;
            let (mode, base_sha) = match comparison {
                ModeArg::MergeBase => (
                    ComparisonMode::MergeBase,
                    git::merge_base(repo, &requested_base_sha, &head_sha)?,
                ),
                ModeArg::Direct => (ComparisonMode::Direct, requested_base_sha.clone()),
            };
            let before_snap = git::export_python(repo, &base_sha, source_root)?;
            let after_snap = git::export_python(repo, &head_sha, source_root)?;
            (mode, base_sha, head_sha, before_snap, after_snap, None)
        }
    };
    // PyCG's memory and time grow with its object cap on large code bases
    // (8 GB and over two minutes per commit for 50 MB of Python at 1000).
    // Both commits use the same cap, so their call graphs compare.
    let largest = snapshot_bytes(&before_snap).max(snapshot_bytes(&after_snap));
    let (objects, cap_note) = match cap {
        PycgCap::Objects(n) => (n, None),
        PycgCap::Auto if largest > LARGE_PYTHON_BYTES => (
            LARGE_PYCG_CAP,
            Some(format!(
                "a large commit ({} MB of Python): PyCG keeps at most {LARGE_PYCG_CAP} objects per value instead of {PYCG_CAP}, so more calls are unresolved and some callers may be missing (--pycg-cap {PYCG_CAP} restores the default at the cost of memory and time)",
                largest / 1_000_000
            )),
        ),
        PycgCap::Auto => (PYCG_CAP, None),
    };
    let layout = python::layout::Layout::of(
        (before_snap.dir.path(), &before_snap.files),
        (after_snap.dir.path(), &after_snap.files),
        source_root,
    );
    let stage = |snap: &git::Snapshot, side: Side| {
        python::stage(
            snap.dir.path(),
            &snap.files,
            source_root,
            match side {
                Side::Before => &layout.before,
                Side::After => &layout.after,
            },
            side,
            objects,
            cache_dir,
        )
    };
    // The two commits are analyzed at once, unless they are large enough
    // for the memory of two call graph analyses to matter.
    let (mut before, mut after) = if largest <= PARALLEL_STATIC_BYTES {
        let (before, after) = at_once(
            || stage(&before_snap, Side::Before),
            || stage(&after_snap, Side::After),
        )?;
        (before?.finish(), after?.finish())
    } else {
        let before = stage(&before_snap, Side::Before)?;
        let after = stage(&after_snap, Side::After)?;
        (before.finish(), after.finish())
    };
    before.without_modules_of(&after);
    after.without_modules_of(&before);
    Ok(Loaded {
        mode,
        requested_base_sha,
        base_sha,
        head_sha,
        before_snap,
        after_snap,
        before,
        after,
        cap_note,
        patched,
        layout,
    })
}

fn scenario_template(args: &TemplateArgs) -> Result<i32> {
    if let Some(out) = &args.out
        && out.exists()
    {
        return Err(git::InputError(format!(
            "{} already exists; choose a new file",
            out.display()
        ))
        .into());
    }
    let l = load(
        &args.repo,
        &args.base,
        &args.head,
        args.comparison,
        &args.source_root,
        PycgCap::Auto,
        None,
    )?;
    let spec = simulation::template(&l.layout.symbol(&args.entry), &l.before, &l.after)?;
    let text = serde_json::to_string_pretty(&spec)? + "\n";
    match &args.out {
        Some(path) => {
            // Create the file: the check above passes for a symbolic link
            // to a missing file, which a plain write would follow.
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
                .and_then(|mut file| std::io::Write::write_all(&mut file, text.as_bytes()))
                .map_err(|e| ReportError(format!("cannot write {}: {e}", path.display())))?;
            warn!(
                "wrote {}; replace every FILL_ME before running it with --scenario",
                path.display()
            );
        }
        // Here the text is the result: only a reader that left is no error.
        None => {
            use std::io::Write;
            let mut stdout = std::io::stdout();
            match stdout
                .write_all(text.as_bytes())
                .and_then(|()| stdout.flush())
            {
                Err(e) if e.kind() != std::io::ErrorKind::BrokenPipe => {
                    return Err(ReportError(format!("cannot write the template: {e}")).into());
                }
                _ => {}
            }
        }
    }
    Ok(EXIT_OK)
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

/// The function whose body defines the class of the method `symbol`
/// (`def serve(): class Handler: def do_get(self): ...`).
fn around_class(env: &python::PythonSnapshot, symbol: &str) -> Option<String> {
    use python::eval::SimEnv;
    let (class, _) = symbol.rsplit_once('.')?;
    let (outer, _) = class.rsplit_once('.')?;
    let known = env.function(symbol).is_some() && env.function(outer).is_some();
    (known && env.function(class).is_none() && env.module_of(outer) == env.module_of(symbol))
        .then(|| outer.to_owned())
}

pub fn build_report(args: &AnalyzeArgs) -> Result<Built> {
    let mut specs = args
        .scenarios
        .iter()
        .map(|p| simulation::load(p))
        .collect::<Result<Vec<_>>>()?;
    let Loaded {
        mode,
        requested_base_sha,
        base_sha,
        head_sha,
        before_snap,
        after_snap,
        mut before,
        mut after,
        cap_note,
        patched,
        layout,
    } = load_from(
        &args.repo,
        &args.base,
        &args.head,
        args.patch.as_deref(),
        args.comparison,
        &args.source_root,
        args.pycg_cap,
        args.cache_dir.as_deref(),
    )?;

    let mut diagnostics: Vec<Diagnostic> = before
        .diagnostics
        .iter()
        .chain(&after.diagnostics)
        .cloned()
        .collect();
    if let Some(note) = cap_note {
        diagnostics.push(Diagnostic {
            code: "RD304",
            severity: Severity::Info,
            message: note,
            snapshot: None,
            path: None,
        });
    }
    for m in &layout.missed {
        diagnostics.push(Diagnostic {
            code: "RD106",
            severity: Severity::Warning,
            message: m.message(),
            snapshot: None,
            path: None,
        });
    }
    if let Some(message) = layout.message() {
        diagnostics.push(Diagnostic {
            code: "RD107",
            severity: Severity::Info,
            message,
            snapshot: None,
            path: None,
        });
    }
    let (secrets, config_changes) =
        scan_changed_files(&args.repo, &base_sha, &head_sha, patched, &mut diagnostics);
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
        for (dir, files) in &snap.stats.installed {
            diagnostics.push(Diagnostic {
                code: "RD002",
                severity: Severity::Info,
                message: format!(
                    "installed packages, not analyzed ({} Python file(s)); name a directory in it with --source-root to analyze it",
                    files.len()
                ),
                snapshot: Some(side.name()),
                path: Some(dir.clone()),
            });
        }
    }

    let (matches, mut changed) = diff::compare(&before, &after);
    if let Some(symbol) = &args.symbol {
        let symbol = &*layout.symbol(symbol);
        if !changed.iter().any(|c| c.symbol == symbol) {
            return Err(git::InputError(format!(
                "--symbol {symbol} is not a changed symbol in this comparison"
            ))
            .into());
        }
        changed.retain(|c| c.symbol == symbol);
    }
    simulation::mark_same_code(&mut changed, &before, &after);
    let changed = changed;
    let ids = |side: fn(&crate::model::ChangedSymbol) -> &Option<String>| -> Vec<String> {
        changed.iter().filter_map(|c| side(c).clone()).collect()
    };
    let (of_before, of_after) = (ids(|c| &c.before_id), ids(|c| &c.after_id));
    let find_callers = |snap: &mut python::PythonSnapshot, of: &[String]| {
        let open = completeness::OpenCalls::default();
        let fits = &completeness::fits;
        snap.find_callers(of, fits, &|s, caller, u, to| open.counts(s, caller, u, to));
    };
    at_once(
        || find_callers(&mut before, &of_before),
        || find_callers(&mut after, &of_after),
    )?;
    // Both versions run a function that is the same alike.
    python::share_call_targets(&mut before, &mut after);
    for (counts, snap) in [(&mut before_counts, &before), (&mut after_counts, &after)] {
        counts.call_edges = snap.counts.call_edges;
        counts.unresolved_calls = snap.counts.unresolved_calls;
        counts.flow_functions = snap.counts.flow_functions;
        counts.flow_incomplete_functions = snap.counts.flow_incomplete_functions;
    }
    for spec in &mut specs {
        spec.entry = layout.symbol(&spec.entry);
    }
    // They need the value flow for the nodes a run did not reach.
    let mut scenario_runs = Vec::new();
    for spec in &specs {
        scenario_runs.push(simulation::run(spec, &before, &after)?);
    }
    let calls = [&before, &after].map(|s| analysis::Calls::of(&s.graph));
    let mut impacts = Vec::new();
    for c in &changed {
        let b = c.before_id.as_deref().map(|id| (&calls[0], id));
        let a = c.after_id.as_deref().map(|id| (&calls[1], id));
        impacts.push(analysis::impact(&c.symbol, b, a, args.max_nodes));
    }
    drop(calls);

    // Value and control impact (v0.2).
    let mut value_impacts = Vec::new();
    let mut scope_before: BTreeSet<String> = BTreeSet::new();
    // Functions and value nodes the changed values reach, per snapshot.
    let mut reached_before: BTreeSet<String> = BTreeSet::new();
    let mut reached_after: BTreeSet<String> = BTreeSet::new();
    let mut reached_nodes: BTreeSet<String> = BTreeSet::new();
    let mut scope_after: BTreeSet<String> = BTreeSet::new();
    let mut flow_truncated = false;
    // Seeds (SDD §7.3 step 1): the returns of the changed function plus every
    // node of it that changed, so a changed value passed on to a callee is
    // followed too, not only what the function returns.
    let seeds: Vec<[Option<Vec<String>>; 2]> = changed
        .iter()
        .map(|c| {
            let aligned = if c.before_id.is_some() && c.after_id.is_some() {
                diff::align_flow(&c.symbol, &before.flow, &after.flow)
            } else {
                Vec::new()
            };
            let of = |snap: &python::PythonSnapshot, present: bool, side: Side| {
                present.then(|| {
                    // A new docstring changes no value.
                    if c.same_code {
                        return Vec::new();
                    }
                    let mut seeds = snap.flow.returns_of(&c.symbol);
                    seeds.extend(
                        aligned
                            .iter()
                            .filter(|m| m.status != ChangeStatus::Unchanged)
                            .filter_map(|m| match side {
                                Side::Before => m.before_id.clone(),
                                Side::After => m.after_id.clone(),
                            }),
                    );
                    seeds.sort();
                    seeds.dedup();
                    seeds
                })
            };
            [
                of(&before, c.before_id.is_some(), Side::Before),
                of(&after, c.after_id.is_some(), Side::After),
            ]
        })
        .collect();
    let [all_before, all_after] = [0, 1].map(|i| -> Vec<String> {
        seeds
            .iter()
            .flat_map(|s| s[i].iter().flatten())
            .cloned()
            .collect()
    });
    at_once(
        || before.follow_values(&all_before, args.max_nodes, &completeness::fits),
        || after.follow_values(&all_after, args.max_nodes, &completeness::fits),
    )?;
    let of = |side: usize| seeds.iter().map(move |s| s[side].as_deref());
    let (reach_before, reach_after) = at_once(
        || Reach::of(&before.flow, of(0), args.max_nodes),
        || Reach::of(&after.flow, of(1), args.max_nodes),
    )?;
    let reach = reach_before.into_iter().zip(reach_after);
    for ((c, impact), (tb, ta)) in changed.iter().zip(impacts.iter_mut()).zip(reach) {
        let truncated = tb.truncated || ta.truncated;
        flow_truncated |= truncated;
        let (proven_b, proven_a) = (tb.proven, ta.proven);
        for caller in &mut impact.callers {
            let flow = if caller.snapshots.contains(&"after") {
                &after.flow
            } else {
                &before.flow
            };
            caller.value_flow =
                if proven_a.contains(&caller.symbol) || proven_b.contains(&caller.symbol) {
                    ValueFlow::Proven
                } else if !flow.functions.contains(&caller.symbol)
                    || flow.incomplete.contains_key(&caller.symbol)
                {
                    ValueFlow::Unknown
                } else {
                    ValueFlow::None
                };
            if caller.snapshots.contains(&"before") {
                scope_before.insert(caller.symbol.clone());
            }
            if caller.snapshots.contains(&"after") {
                scope_after.insert(caller.symbol.clone());
            }
        }
        // Callees of the changed function: does the changed value reach them?
        let (snap, own, proven) = if c.after_id.is_some() {
            (&after, c.after_id.clone(), &proven_a)
        } else {
            (&before, c.before_id.clone(), &proven_b)
        };
        if let Some(own) = own {
            let symbol_of: crate::fast::HashMap<&str, (&str, model::NodeKind)> = snap
                .graph
                .nodes
                .iter()
                .map(|n| (n.id.as_str(), (n.symbol.as_str(), n.kind)))
                .collect();
            let mut callees: BTreeSet<String> = BTreeSet::new();
            for e in snap
                .graph
                .edges
                .iter()
                .filter(|e| e.kind == EdgeKind::Calls && e.from == own)
            {
                if let Some((s, model::NodeKind::Function)) = symbol_of.get(e.to.as_str()) {
                    callees.insert((*s).to_owned());
                }
            }
            impact.callees = callees
                .into_iter()
                .filter(|s| s != &c.symbol)
                .map(|s| {
                    let value_flow = if proven.contains(&s) {
                        ValueFlow::Proven
                    } else if !snap.flow.functions.contains(&s)
                        || snap.flow.incomplete.contains_key(&s)
                    {
                        ValueFlow::Unknown
                    } else {
                        ValueFlow::None
                    };
                    model::Callee {
                        symbol: s,
                        value_flow,
                    }
                })
                .collect();
        }
        if c.before_id.is_some() {
            scope_before.insert(c.symbol.clone());
        }
        if c.after_id.is_some() {
            scope_after.insert(c.symbol.clone());
        }
        scope_before.extend(tb.functions.iter().cloned());
        scope_after.extend(ta.functions.iter().cloned());
        reached_before.extend(tb.functions);
        reached_after.extend(ta.functions);
        for n in tb.nodes.iter().chain(&ta.nodes) {
            if !reached_nodes.contains(&n.id) {
                reached_nodes.insert(n.id.clone());
            }
        }
        value_impacts.push(ValueImpact {
            changed_symbol: c.symbol.clone(),
            before: tb.nodes,
            after: ta.nodes,
            truncated,
        });
    }
    let mut node_matches = Vec::new();
    for function in scope_before.union(&scope_after) {
        if before.flow.functions.contains(function) && after.flow.functions.contains(function) {
            node_matches.extend(diff::align_flow(function, &before.flow, &after.flow));
        }
    }
    let call_changes = diff::call_changes(&before.graph, &after.graph);
    let changed_symbols: BTreeSet<String> = changed.iter().map(|c| c.symbol.clone()).collect();
    // Without those that run the same code: nothing goes out from them.
    let (live, live_impacts): (Vec<model::ChangedSymbol>, Vec<model::Impact>) = changed
        .iter()
        .zip(&impacts)
        .filter(|(c, _)| !c.same_code)
        .map(|(c, i)| (c.clone(), i.clone()))
        .unzip();
    let live_symbols: BTreeSet<&str> = live.iter().map(|c| c.symbol.as_str()).collect();
    // Value flow that is not fully modeled matters where the changed values
    // go: a construct the flow does not model (a loop without a fixpoint, an
    // unsupported statement or target) in a changed function or one the
    // changed values reach, and a write of a changed value into an attribute,
    // an item or a `global` or `nonlocal` name.
    // Approximated comprehensions only add flow, and writes of other values
    // and `del` of items hide nothing about the change: those, and
    // everything elsewhere in the scope, are only noted.
    let mut flow_affecting: BTreeSet<&str> = BTreeSet::new();
    let mut flow_elsewhere: BTreeSet<&str> = BTreeSet::new();
    for (side, snap, scope, reached) in [
        (Side::Before, &before, &scope_before, &reached_before),
        (Side::After, &after, &scope_after, &reached_after),
    ] {
        for function in scope {
            if let Some(reasons) = snap.flow.incomplete.get(function) {
                let gap = reasons.iter().any(|r| {
                    ![
                        flow::ATTRIBUTE_WRITE,
                        flow::GLOBAL_WRITE,
                        flow::APPROXIMATED,
                        flow::DELETE,
                    ]
                    .contains(&r.as_str())
                });
                if gap
                    && !simulation::explore::in_tests([&snap.modules], function)
                    && (live_symbols.contains(function.as_str()) || reached.contains(function))
                {
                    flow_affecting.insert(function);
                } else {
                    flow_elsewhere.insert(function);
                }
                diagnostics.push(Diagnostic {
                    code: "RD401",
                    severity: Severity::Info,
                    message: format!(
                        "value flow not fully modeled in {function}: {}",
                        reasons.iter().cloned().collect::<Vec<_>>().join("; ")
                    ),
                    snapshot: Some(side.name()),
                    path: None,
                });
            }
        }
    }
    flow_elsewhere.retain(|f| !flow_affecting.contains(f));
    // Tests, examples, docs and benchmarks are outside the scope: what the
    // changed values do there is only noted.
    let mut written_in: BTreeSet<&str> = BTreeSet::new();
    let mut written = 0usize;
    let mut written_out_of_scope = 0usize;
    // Why the flow does not follow them, with the number of places.
    let mut gaps: BTreeMap<value::WriteGap, usize> = BTreeMap::new();
    // Followed by an attribute's name, and through references to the object.
    let mut by_name = 0usize;
    let mut by_reference = 0usize;
    let mut raised = 0usize;
    // A place both versions have counts once.
    let after_of: BTreeMap<&str, &str> = node_matches
        .iter()
        .filter_map(|m| Some((m.before_id.as_deref()?, m.after_id.as_deref()?)))
        .collect();
    let mut counted: BTreeSet<&str> = BTreeSet::new();
    let mut counted_followed: BTreeSet<&str> = BTreeSet::new();
    for (snap, side) in [(&after, Side::After), (&before, Side::Before)] {
        let prefix = format!("{}:", side.prefix());
        for (followed, count) in [
            (&snap.flow.by_name, &mut by_name),
            (&snap.flow.by_reference, &mut by_reference),
            (&snap.flow.raised, &mut raised),
        ] {
            for id in reached_nodes
                .iter()
                .filter(|id| id.starts_with(&prefix) && followed.contains(*id))
            {
                if after_of
                    .get(id.as_str())
                    .is_some_and(|a| counted_followed.contains(a))
                {
                    continue;
                }
                counted_followed.insert(id.as_str());
                if snap
                    .flow
                    .nodes
                    .get(id)
                    .is_none_or(|n| !simulation::explore::in_tests([&snap.modules], &n.function))
                {
                    *count += 1;
                }
            }
        }
        for id in reached_nodes
            .iter()
            .filter(|id| id.starts_with(&prefix) && snap.flow.escapes.contains(*id))
        {
            if after_of
                .get(id.as_str())
                .is_some_and(|a| counted.contains(a))
            {
                continue;
            }
            counted.insert(id.as_str());
            match snap.flow.nodes.get(id) {
                Some(n) if simulation::explore::in_tests([&snap.modules], &n.function) => {
                    written_out_of_scope += 1;
                }
                Some(n) => {
                    written += 1;
                    written_in.insert(n.function.as_str());
                    let kind = snap.flow.escape_kinds.get(id).copied();
                    *gaps
                        .entry(kind.unwrap_or(value::WriteGap::OtherObject))
                        .or_default() += 1;
                }
                None => written += 1,
            }
        }
    }
    let in_tests = |f: &str| simulation::explore::in_tests([&before.modules, &after.modules], f);
    // How many of the functions the change concerns the flow follows fully.
    let flow_followed = {
        let is_function =
            |f: &str| before.flow.functions.contains(f) || after.flow.functions.contains(f);
        let reach: BTreeSet<&str> = reached_before
            .iter()
            .chain(&reached_after)
            .map(String::as_str)
            .chain(live_symbols.iter().copied())
            .chain(written_in.iter().copied())
            .chain(flow_affecting.iter().copied())
            .filter(|f| is_function(f) && !in_tests(f))
            .collect();
        let stopped = reach
            .iter()
            .filter(|f| written_in.contains(*f) || flow_affecting.contains(*f))
            .count();
        model::FlowFollowed {
            functions: reach.len() as u64,
            followed: (reach.len() - stopped) as u64,
        }
    };
    let coverage = completeness::Coverage::new(
        &live,
        &live_impacts,
        (&before, &before_snap),
        (&after, &after_snap),
        &diagnostics,
    );

    let mut reasons = coverage.reasons.clone();
    let mut notes = coverage.notes.clone();
    // Imports of the modules that hold them may be calls nothing shows.
    for m in &layout.missed {
        let callers = live_impacts.iter().flat_map(|i| &i.callers);
        let mut concerned = live
            .iter()
            .map(|c| &c.symbol)
            .chain(callers.map(|c| &c.symbol));
        match concerned.any(|symbol| m.concerns(symbol)) {
            true => reasons.push(m.message()),
            false => notes.push(m.message()),
        }
    }
    if written > 0 {
        let names: Vec<&str> = written_in.iter().take(5).copied().collect();
        // Most places first.
        let mut kinds: Vec<(value::WriteGap, usize)> = gaps.into_iter().collect();
        kinds.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        let kinds: Vec<String> = kinds
            .iter()
            .map(|(k, n)| format!("{n} {}", k.describe()))
            .collect();
        reasons.push(format!(
            "changed values are written to an attribute, an item or a global name at {written} place(s) in {} function(s) ({}{}), and the flow does not follow them from there: {}",
            written_in.len(),
            names.join(", "),
            if written_in.len() > 5 { ", ..." } else { "" },
            kinds.join(", ")
        ));
    }
    if by_name > 0 {
        notes.push(format!(
            "changed values are written to an attribute at {by_name} place(s) of an object whose class is not known or may be read by code outside the analyzed code (a base class from elsewhere, a dataclass); they are followed to every read of an attribute of that name in the analyzed code"
        ));
    }
    if by_reference > 0 {
        notes.push(format!(
            "changed values are written into objects at {by_reference} place(s) where other code may hold the same object; they are followed to the reads of the object through every reference the analyzed code has to it, and what code outside the analyzed code does with the object is not known"
        ));
    }
    if raised > 0 {
        notes.push(format!(
            "changed values are part of the exceptions raised at {raised} place(s); the code that catches them is not followed"
        ));
    }
    let calls_missing: BTreeSet<String> = [&before, &after]
        .iter()
        .flat_map(|s| &s.flow.calls_missing)
        .filter(|f| !in_tests(f))
        .cloned()
        .collect();
    if by_reference > 0 && !calls_missing.is_empty() {
        notes.push(format!(
            "the analyzed code hands {} function(s) or class(es) around as values ({}) and not every call of them could be found; reads of the written objects such a call leads to may be missing",
            calls_missing.len(),
            completeness::listed(&calls_missing)
        ));
    }
    if written_out_of_scope > 0 {
        notes.push(format!(
            "changed values are written to an attribute, an item or a global name at {written_out_of_scope} place(s) in tests, examples, docs or benchmarks; these are outside the analysis scope"
        ));
    }
    if !flow_affecting.is_empty() {
        reasons.push(format!(
            "value flow not modeled (a loop without a fixpoint, an unsupported statement or assignment target) in {} function(s) the changed values reach (see RD401)",
            flow_affecting.len()
        ));
    }
    if !flow_elsewhere.is_empty() {
        notes.push(format!(
            "value flow approximated or not fully modeled in {} function(s) in scope, where it does not hide where the changed values go (see RD401)",
            flow_elsewhere.len()
        ));
    }
    if flow_truncated {
        reasons.push(format!(
            "value traversal truncated at {} nodes",
            args.max_nodes
        ));
    }
    if impacts.iter().any(|i| i.truncated) {
        reasons.push(format!(
            "caller traversal truncated at {} nodes",
            args.max_nodes
        ));
    }
    let failed: Vec<&str> = [
        ("before", before_counts.call_graph_failed),
        ("after", after_counts.call_graph_failed),
    ]
    .iter()
    .filter(|(_, f)| *f)
    .map(|(n, _)| *n)
    .collect();
    if !failed.is_empty() {
        reasons.push(format!(
            "call graph analysis stopped on an internal PyCG error ({}): call relations are not known (see RD303)",
            failed.join(", ")
        ));
    }
    if diagnostics.iter().any(|d| d.code == "RD302") {
        reasons.push("some call sites could not be mapped to source".into());
    }
    diagnostics.sort();
    diagnostics.dedup();

    let levels = Levels::new(&before, &after);
    let calls = [&before, &after].map(|s| (s, analysis::Calls::of(&s.graph)));
    let snaps = [0, 1].map(|i| (calls[i].0, &calls[i].1));
    let at_import: Vec<level::Reached> = changed
        .iter()
        .zip(&impacts)
        .map(|(c, i)| reached_at_import(&levels, c, i, snaps, args.max_nodes))
        .collect();
    drop(calls);
    let change_sets = analysis::change_sets::group(
        &changed,
        &impacts,
        &value_impacts,
        &at_import,
        &scenario_runs,
    );
    let mut explorations = Vec::new();
    let mut explore_samples = simulation::explore::samples::Samples::new();
    if args.explore {
        // Stub values from saved scenarios are kept fixed.
        let fixed = fixed_stubs(&specs);
        // Give the budget first to changed functions, then to the functions
        // nearest to them. Callees that receive changed values use any
        // remaining slots.
        let mut relevant = BTreeMap::new();
        let mut include = |symbol: &str, tie: Tie| {
            let current = relevant.entry(symbol.to_owned()).or_insert(tie.rank());
            *current = (*current).min(tie.rank());
        };
        let changed_functions: BTreeSet<&str> = changed
            .iter()
            .filter(|c| c.kind == model::NodeKind::Function)
            .map(|c| c.symbol.as_str())
            .collect();
        for &symbol in &changed_functions {
            include(symbol, Tie::Changed);
        }
        for set in &change_sets {
            for i in live_impacts
                .iter()
                .filter(|i| set.changed_symbols.contains(&i.changed_symbol))
            {
                for c in &i.callees {
                    if set.scope_functions.contains(&c.symbol) {
                        include(&c.symbol, Tie::Called);
                    }
                }
                for c in &i.callers {
                    if set.scope_functions.contains(&c.symbol) {
                        include(&c.symbol, Tie::Uses(c.distance));
                    }
                }
            }
        }
        // The functions that read a value the change sets at import are as
        // near as the callers of a changed function.
        for r in &at_import {
            for (f, steps) in &r.readers {
                include(f, Tie::Uses(*steps));
            }
            for (f, steps) in &r.of_calls {
                include(f, Tie::HoldsResult(*steps));
            }
        }
        // The other functions a changed value gets to, through an object or
        // a container that holds it.
        for v in &value_impacts {
            for n in v.before.iter().chain(&v.after) {
                include(&n.function, Tie::ThroughObjects(n.distance));
            }
        }
        // A nested function runs only inside its enclosing call: explore the
        // outermost enclosing function instead (same priority).
        let nested_owner = |symbol: &str| -> Option<String> {
            // A route or tool registered inside a factory runs on its own.
            if simulation::explore::runs_inside_factory(&after, symbol)
                || (after.function(symbol).is_none()
                    && simulation::explore::runs_inside_factory(&before, symbol))
            {
                return None;
            }
            let parent = |s: &str| {
                python::eval::enclosing_function(&after, s)
                    .or_else(|| python::eval::enclosing_function(&before, s))
                    .or_else(|| around_class(&after, s))
                    .or_else(|| around_class(&before, s))
            };
            let mut owner = parent(symbol)?;
            while let Some(next) = parent(&owner) {
                owner = next;
            }
            Some(owner)
        };
        let nested: Vec<(String, (u32, Tie), String)> = relevant
            .iter()
            .filter_map(|(s, p)| nested_owner(s).map(|o| (s.clone(), *p, o)))
            .collect();
        for (symbol, priority, owner) in nested {
            relevant.remove(&symbol);
            let what = match around_class(&after, &symbol).or(around_class(&before, &symbol)) {
                Some(_) => "a method of a class defined in a function",
                None => "a nested function",
            };
            explorations.push(model::Exploration::skipped(
                &symbol,
                format!("{what}: explored through {owner}"),
            ));
            let current = relevant.entry(owner).or_insert(priority);
            *current = (*current).min(priority);
        }
        let changed_here = |s: &str| changed_functions.contains(s);
        let mut entries = Vec::new();
        for (entry, priority) in relevant {
            let is_changed = changed_functions.contains(entry.as_str());
            let has_flow =
                before.flow.functions.contains(&entry) || after.flow.functions.contains(&entry);
            if !has_flow && !is_changed {
                continue;
            }
            let non_product = in_tests(&entry);
            if non_product && !is_changed {
                continue;
            }
            let skipped = if non_product {
                Some(
                    "tests, examples, docs and benchmarks are outside the exploration scope".into(),
                )
            } else if !has_flow {
                Some("the function has no modeled body".into())
            } else if (before.is_method(&entry) || after.is_method(&entry))
                && simulation::explore::method_kind(&after, &entry).is_none()
                && simulation::explore::method_kind(&before, &entry).is_none()
            {
                Some(simulation::explore::method_skip_reason(
                    &before, &after, &entry,
                ))
            } else {
                None
            };
            if let Some(reason) = skipped {
                let mut skipped = model::Exploration::skipped(&entry, reason);
                if non_product {
                    skipped.notes = levels.test_notes(&entry, &changed_here);
                }
                explorations.push(skipped);
            } else {
                entries.push((entry, priority));
            }
        }
        entries.sort_by(|(left, p), (right, q)| p.cmp(q).then_with(|| left.cmp(right)));
        let late = entries.partition_point(|(_, (far, _))| *far <= NEAR);
        let least: HashMap<String, u64> = (entries.iter())
            .map(|(entry, (far, _))| (entry.clone(), least_share(*far)))
            .collect();
        let entries: Vec<_> = entries.into_iter().map(|(entry, _)| entry).collect();
        let replay = simulation::explore::Replay::new(&before, &after, &entries);
        let members = simulation::changed_members(&changed, &impacts, &before, &after);
        // Inputs the repository itself passes (tests, call sites). The mining
        // parses files itself, also outside the source root: give it only
        // files within the nesting limit.
        explore_samples = simulation::explore::samples::mine(
            after_snap.dir.path(),
            &python::parseable_files(after_snap.dir.path(), &after_snap.files, &args.source_root),
            &entries,
            &after,
            &|rel, ast| layout.after.read(rel, &args.source_root, ast),
        );
        let order = replay.order(&entries, late);
        let threads = args
            .explore_threads
            .unwrap_or_else(default_explore_threads)
            .max(1);
        let Explored {
            explorations: done,
            explored,
            omitted,
        } = explore_entries(
            &before,
            &after,
            replay,
            order,
            &least,
            &fixed,
            &specs,
            &explore_samples,
            &members,
            args,
            threads,
        )?;
        explorations.extend(done);
        // Explore runs functions: say why a changed class or module body
        // (attributes, bases, module-level code) has no exploration of its own.
        for (c, reached) in changed
            .iter()
            .zip(&at_import)
            .filter(|(c, _)| matches!(c.kind, model::NodeKind::Class | model::NodeKind::Module))
        {
            let prefix = format!("{}.", c.symbol);
            let through = explorations
                .iter()
                .filter(|e| e.skipped.is_none())
                .filter(|e| e.entry.starts_with(&prefix) || reached.readers.contains_key(&e.entry))
                .count();
            let what = if c.kind == model::NodeKind::Class {
                "class"
            } else {
                "module"
            };
            let reason = if through > 0 {
                format!(
                    "a {what}-level change: explored through {through} function(s) defined in it or reading what it changed"
                )
            } else {
                format!(
                    "a {what}-level change: Explore runs functions, and no explorable function in scope uses it"
                )
            };
            let mut skipped = model::Exploration::skipped(&c.symbol, reason);
            skipped.notes = levels.notes(&c.symbol, c.kind);
            explorations.push(skipped);
        }
        if omitted > 0 {
            diagnostics.push(Diagnostic {
                code: "RD501",
                severity: Severity::Info,
                message: format!("explored {explored} functions; {omitted} more were left out by the exploration budget"),
                snapshot: None,
                path: None,
            });
        }
        explorations.sort_by(|a, b| a.entry.cmp(&b.entry));
        diagnostics.sort();
        diagnostics.dedup();
    }
    let keep_before: BTreeSet<String> = scope_before.union(&changed_symbols).cloned().collect();
    let keep_after: BTreeSet<String> = scope_after.union(&changed_symbols).cloned().collect();
    // The report carries the flow nodes of the functions nearest to the
    // change only: a change called from thousands of functions (tests
    // included) gave a report of gigabytes. The analysis itself used them all.
    let detail_before = nearest_functions(&scope_before, &changed_symbols, &impacts, "before");
    let detail_after = nearest_functions(&scope_after, &changed_symbols, &impacts, "after");
    let left_out =
        (scope_before.len() - detail_before.len()).max(scope_after.len() - detail_after.len());
    if left_out > 0 {
        for v in &mut value_impacts {
            let (b, a) = (v.before.len(), v.after.len());
            v.before.retain(|n| detail_before.contains(&n.function));
            v.after.retain(|n| detail_after.contains(&n.function));
            v.truncated |= v.before.len() < b || v.after.len() < a;
        }
        diagnostics.push(Diagnostic {
            code: "RD402",
            severity: Severity::Info,
            message: format!(
                "the report keeps value-flow detail for the {MAX_FLOW_FUNCTIONS} functions in scope nearest to the change; {left_out} more are listed without it"
            ),
            snapshot: None,
            path: None,
        });
        diagnostics.sort();
    }
    // The report's simulator gets the functions with flow detail, the
    // changed ones and the explored entries (and what they call).
    let explored: BTreeSet<String> = explorations
        .iter()
        .filter(|e| e.skipped.is_none())
        .map(|e| e.entry.clone())
        .collect();
    let bundle_keep = |detail: &BTreeSet<String>| -> BTreeSet<String> {
        detail
            .iter()
            .chain(&changed_symbols)
            .chain(&explored)
            .cloned()
            .collect()
    };
    let likely_errors = simulation::explore::broken::likely_errors(&explorations, &after);
    let classes: BTreeSet<String> = (explorations.iter())
        .flat_map(|e| &e.dimensions)
        .flat_map(|d| &d.values)
        .flat_map(simulation::classes_in)
        .collect();
    let mut bundles = (
        before.bundle(&bundle_keep(&detail_before), &classes),
        after.bundle(&bundle_keep(&detail_after), &classes),
    );
    bundles.1.samples = simulation::explore::samples::to_source(&explore_samples);
    let mut before_graph = before.graph;
    before_graph.sha = base_sha.clone();
    add_flow(
        &mut before_graph,
        &before.flow,
        &detail_before,
        &before.callables,
    );
    let mut after_graph = after.graph;
    after_graph.sha = head_sha.clone();
    add_flow(
        &mut after_graph,
        &after.flow,
        &detail_after,
        &after.callables,
    );
    if args.graph == GraphArg::Scope {
        prune(&mut before_graph, &keep_before);
        prune(&mut after_graph, &keep_after);
    }
    let report = AnalysisReport {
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
            requested_head: match &args.patch {
                Some(p) => p.display().to_string(),
                None => args.head.clone(),
            },
            base_sha,
            head_sha,
            requested_base_sha,
            patch: args.patch.as_ref().map(|p| p.display().to_string()),
        },
        snapshots: Snapshots {
            before: before_graph,
            after: after_graph,
        },
        matches,
        changed_symbols: changed,
        impacts,
        value_impacts,
        node_matches,
        call_changes,
        change_sets,
        explorations,
        scenario_runs,
        likely_errors,
        secrets,
        config_changes,
        completeness: Completeness {
            static_status: if reasons.is_empty() {
                StaticStatus::Complete
            } else {
                StaticStatus::Partial
            },
            reasons,
            notes,
            flow: flow_followed,
            before: before_counts,
            after: after_counts,
        },
        diagnostics,
    };
    Ok(Built { report, bundles })
}

/// Most functions in scope whose value-flow nodes go into the report, per
/// snapshot.
const MAX_FLOW_FUNCTIONS: usize = 400;

/// The functions in `scope` nearest to the change: changed functions
/// first, then callers by call distance (then by name), at most
/// `MAX_FLOW_FUNCTIONS`.
fn nearest_functions(
    scope: &BTreeSet<String>,
    changed: &BTreeSet<String>,
    impacts: &[model::Impact],
    side: &str,
) -> BTreeSet<String> {
    if scope.len() <= MAX_FLOW_FUNCTIONS {
        return scope.clone();
    }
    let mut distance: BTreeMap<&str, u32> = scope
        .iter()
        .map(|s| (s.as_str(), if changed.contains(s) { 0 } else { u32::MAX }))
        .collect();
    for c in impacts.iter().flat_map(|i| &i.callers) {
        if c.snapshots.contains(&side)
            && let Some(d) = distance.get_mut(c.symbol.as_str())
        {
            *d = (*d).min(c.distance);
        }
    }
    let mut order: Vec<(&str, u32)> = distance.into_iter().collect();
    order.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(b.0)));
    order
        .into_iter()
        .take(MAX_FLOW_FUNCTIONS)
        .map(|(s, _)| s.to_owned())
        .collect()
}

/// Serialize the flow nodes of functions in scope, and the flow edges
/// between serialized nodes, into a snapshot graph.
fn add_flow(
    graph: &mut model::SnapshotGraph,
    flow: &value::FlowGraph,
    scope: &BTreeSet<String>,
    callables: &std::collections::BTreeMap<String, python::Callable>,
) {
    let mut included = BTreeSet::new();
    for (id, n) in &flow.nodes {
        if !scope.contains(&n.function) {
            continue;
        }
        included.insert(id.clone());
        graph.nodes.push(model::Node {
            id: id.clone(),
            kind: n.kind,
            language: "python",
            symbol: n.function.clone(),
            source: Some(n.span.clone()),
            function: callables.get(&n.function).map(|c| c.id.clone()),
            label: Some(n.label.clone()),
            expression: Some(n.expression.clone()),
        });
    }
    for l in &flow.links {
        if !(included.contains(&l.from) && included.contains(&l.to)) {
            continue;
        }
        let tag = match l.kind {
            EdgeKind::DefUse => "def_use",
            EdgeKind::ControlDep => "control_dep",
            EdgeKind::ArgToParam => "arg_to_param",
            EdgeKind::ReturnToCall => "return_to_call",
            EdgeKind::Calls => "calls",
        };
        let slot = l.slot.as_ref().map(|s| format!("#{s}")).unwrap_or_default();
        graph.edges.push(model::Edge {
            id: format!("{tag}:{}->{}{slot}", l.from, l.to),
            kind: l.kind,
            from: l.from.clone(),
            to: l.to.clone(),
            resolution: l.resolution,
            callsite: None,
            slot: l.slot.clone(),
        });
    }
    graph.nodes.sort_by(|a, b| a.id.cmp(&b.id));
    graph.edges.sort_by(|a, b| a.id.cmp(&b.id));
    graph.edges.dedup_by(|a, b| a.id == b.id);
}

/// Threads Explore uses unless `--explore-threads` says: the cores, at
/// most four.
fn default_explore_threads() -> usize {
    std::thread::available_parallelism()
        .map_or(1, std::num::NonZeroUsize::get)
        .min(4)
}

/// What exploring the entry points gave.
struct Explored {
    explorations: Vec<model::Exploration>,
    /// Functions explored (not skipped).
    explored: usize,
    /// Functions the budget left out.
    omitted: usize,
}

/// Explore `order` (callees before their callers, see `Replay::order`)
/// within the budgets of `args`. With more than one thread, the entries
/// are split into the groups that pass inputs to each other (see
/// `Replay::groups`), each explored in order on one thread. The budgets of
/// functions and steps go to the entries in `order`, as with one thread:
/// an entry is explored while those before it that are done have not
/// used them up, and what was explored past them is left out at the end,
/// so the result does not depend on which thread was quicker.
#[allow(clippy::too_many_arguments)]
fn explore_entries(
    before: &python::PythonSnapshot,
    after: &python::PythonSnapshot,
    replay: simulation::explore::Replay,
    order: Vec<String>,
    least: &HashMap<String, u64>,
    fixed: &std::collections::BTreeMap<String, python::value::Value>,
    specs: &[simulation::ScenarioSpec],
    samples: &simulation::explore::samples::Samples,
    changed: &simulation::ChangedMembers,
    args: &AnalyzeArgs,
    threads: usize,
) -> Result<Explored> {
    use std::sync::Mutex;
    /// What happened to one entry.
    enum Done {
        /// Explored, with the steps and the work it took.
        Ran(Box<model::Exploration>, u64, u64),
        /// Left out; `true` when the time was up.
        Left(bool),
    }
    let total = order.len();
    let index: HashMap<&str, usize> = order
        .iter()
        .enumerate()
        .map(|(i, e)| (e.as_str(), i))
        .collect();
    let most_time = (args.explore_seconds > 0)
        .then(|| std::time::Duration::from_secs(args.explore_seconds.saturating_mul(2)));
    let max_functions = args.explore_functions.max(1);
    let planned = args.explore_seconds.saturating_mul(WORK_PER_SECOND);
    let most_work = match most_time {
        Some(_) => planned.saturating_mul(MOST_WORK),
        None => u64::MAX,
    };
    let within = |functions: usize, steps: u64, work: u64| {
        functions < max_functions && steps < MAX_RUN_EXPLORE_STEPS && work < most_work
    };
    let cases = args.explore_cases.min(simulation::explore::HARD_MAX_CASES);
    let done: Mutex<Vec<Option<Done>>> = Mutex::new((0..total).map(|_| None).collect());
    // Whether the entries before `i` that are done used up the budgets.
    let used_up = |i: usize| -> bool {
        let done = done.lock().unwrap_or_else(|p| p.into_inner());
        let (mut functions, mut steps, mut work) = (0usize, 0u64, 0u64);
        for d in done[..i].iter().flatten() {
            if let Done::Ran(e, s, w) = d {
                functions += usize::from(e.skipped.is_none());
                steps += s;
                work += w;
            }
        }
        !within(functions, steps, work)
    };
    let groups = replay.groups(&order);
    let threads = threads.min(groups.len());
    // Each function's stub rounds get twice its share of the work a group
    // has left, so that one leaves some for the others; what quick ones
    // leave goes to those after them in the group. Groups do not share: which
    // of them ends first depends on the threads. Functions that will only
    // be listed (their code is the same) have no share, nor do those after
    // the most that will be run.
    let mut to_run = 0usize;
    let runs: Vec<bool> = order
        .iter()
        .map(|e| {
            let runs =
                to_run < max_functions && simulation::explore::may_run(before, after, e, changed);
            to_run += usize::from(runs);
            runs
        })
        .collect();
    let each = planned / u64::try_from(to_run.max(1)).unwrap_or(u64::MAX);
    let group_of: HashMap<&str, usize> = groups
        .iter()
        .enumerate()
        .flat_map(|(g, names)| names.iter().map(move |n| (n.as_str(), g)))
        .collect();
    let mut sizes = vec![0u64; groups.len()];
    for (e, runs) in order.iter().zip(&runs) {
        if let Some(size) = group_of.get(e.as_str()).and_then(|g| sizes.get_mut(*g)) {
            *size += u64::from(*runs);
        }
    }
    // Explore one group's entries in order, with its own replay.
    let work = |group: &[String],
                replay: &mut simulation::explore::Replay,
                fixed: &std::collections::BTreeMap<String, python::value::Value>,
                samples: &simulation::explore::samples::Samples|
     -> Result<()> {
        // The functions of each group done so far, and the work they took.
        let mut taken: HashMap<usize, (u64, u64)> = HashMap::default();
        for entry in group {
            let Some(&i) = index.get(entry.as_str()) else {
                continue;
            };
            let out_of_time = simulation::explore::past_deadline();
            let of_group = group_of.get(entry.as_str()).copied().unwrap_or_default();
            let (done_before, spent_before) = taken.entry(of_group).or_default();
            let size = sizes.get(of_group).copied().unwrap_or(1);
            let left = each.saturating_mul(size).saturating_sub(*spent_before);
            let share = left * 2 / size.saturating_sub(*done_before).max(1);
            let share = share.max(least.get(entry).copied().unwrap_or_default());
            simulation::explore::set_share(most_time.map(|_| share));
            let began = simulation::work();
            let outcome = if out_of_time || used_up(i) {
                Done::Left(out_of_time)
            } else {
                let exploration = simulation::explore::explore_with_inputs(
                    before,
                    after,
                    entry,
                    fixed,
                    cases,
                    replay.inputs_for(entry),
                    samples.get(entry),
                    Some(changed),
                )?;
                let spent = simulation::explore::spent_steps();
                replay.observe(&exploration);
                Done::Ran(Box::new(exploration), spent, simulation::work() - began)
            };
            *done_before += u64::from(runs[i]);
            *spent_before += simulation::work() - began;
            done.lock().unwrap_or_else(|p| p.into_inner())[i] = Some(outcome);
        }
        Ok(())
    };
    let deadline = most_time.and_then(|most| std::time::Instant::now().checked_add(most));
    if threads <= 1 {
        let mut replay = replay;
        simulation::explore::set_deadline(deadline);
        let outcome = work(&order, &mut replay, fixed, samples);
        simulation::explore::set_deadline(None);
        simulation::explore::set_share(None);
        outcome?;
    } else {
        // Values are not shared between threads: each one makes its own
        // fixed stubs and samples (from their source), and replays the
        // calls of its groups.
        let samples_source = simulation::explore::samples::to_source(samples);
        let queue: Mutex<std::collections::VecDeque<_>> =
            Mutex::new(groups.iter().map(|g| (g, replay.calls_among(g))).collect());
        std::thread::scope(|scope| -> Result<()> {
            let mut handles = Vec::new();
            for _ in 0..threads {
                let handle = std::thread::Builder::new()
                    .stack_size(ANALYSIS_STACK_BYTES)
                    .spawn_scoped(scope, || -> Result<()> {
                        simulation::explore::set_deadline(deadline);
                        let fixed = fixed_stubs(specs);
                        let samples = simulation::explore::samples::from_source(&samples_source);
                        let mut outcome = Ok(());
                        loop {
                            let next = queue.lock().unwrap_or_else(|p| p.into_inner()).pop_front();
                            let Some((group, calls)) = next else { break };
                            let mut replay = simulation::explore::Replay::from_calls(calls);
                            outcome = work(group, &mut replay, &fixed, &samples);
                            if outcome.is_err() {
                                break;
                            }
                        }
                        simulation::explore::set_deadline(None);
                        simulation::explore::set_share(None);
                        outcome
                    })?;
                handles.push(handle);
            }
            for h in handles {
                h.join().unwrap_or_else(|p| std::panic::resume_unwind(p))?;
            }
            Ok(())
        })?;
    }
    // Give the budgets to the entries in order: what was explored past
    // them (by another thread, before it knew) is left out.
    let (mut explored, mut steps, mut work, mut omitted) = (0usize, 0u64, 0u64, 0usize);
    let mut explorations = Vec::new();
    for (entry, d) in order
        .iter()
        .zip(done.into_inner().unwrap_or_else(|p| p.into_inner()))
    {
        let out_of_time = match d {
            Some(Done::Ran(e, s, w)) if within(explored, steps, work) => {
                explored += usize::from(e.skipped.is_none());
                steps += s;
                work += w;
                explorations.push(*e);
                continue;
            }
            Some(Done::Left(true)) => true,
            _ => false,
        };
        omitted += 1;
        let reason = if explored >= max_functions {
            format!(
                "the {max_functions}-function exploration budget was exhausted (--explore-functions)"
            )
        } else if out_of_time {
            format!(
                "the {} seconds exploration may take were over (--explore-seconds)",
                args.explore_seconds.saturating_mul(2)
            )
        } else {
            "the run's exploration step budget was exhausted".into()
        };
        explorations.push(model::Exploration::skipped(entry, reason));
    }
    Ok(Explored {
        explorations,
        explored,
        omitted,
    })
}

/// Secrets added and configuration changed in the files of every kind the
/// comparison changes (`patched` with a patch, read from Git otherwise).
/// What could not be scanned is a diagnostic, not an error.
fn scan_changed_files(
    repo: &std::path::Path,
    base_sha: &str,
    head_sha: &str,
    patched: Option<git::ChangedFiles>,
    diagnostics: &mut Vec<Diagnostic>,
) -> (Vec<model::SecretFinding>, Vec<model::ConfigChange>) {
    let info = |code: &'static str, message: String, path: Option<String>| Diagnostic {
        code,
        severity: Severity::Info,
        message,
        snapshot: None,
        path,
    };
    let changed = match patched {
        Some(c) => c,
        None => match git::changed_files(repo, base_sha, head_sha) {
            Ok(c) => c,
            Err(e) => {
                diagnostics.push(info(
                    "RD603",
                    format!("changed files were not scanned for secrets and configuration: {e:#}"),
                    None,
                ));
                return (Vec::new(), Vec::new());
            }
        },
    };
    let past_limit = changed
        .skipped
        .iter()
        .filter(|(_, r)| r.starts_with("more than"))
        .count();
    if past_limit > 0 {
        diagnostics.push(info(
            "RD603",
            format!(
                "{past_limit} changed file(s) past the first {} were not scanned for secrets and configuration",
                git::MAX_SCANNED_FILES
            ),
            None,
        ));
    }
    for (path, reason) in changed
        .skipped
        .iter()
        .filter(|(_, r)| r.contains("does not apply"))
    {
        diagnostics.push(info(
            "RD603",
            format!("not scanned: {reason}"),
            Some(path.clone()),
        ));
    }
    let (secrets, more_secrets) = scan::secrets::scan(&changed.files);
    if !secrets.is_empty() {
        let low = secrets.iter().filter(|f| f.confidence == "low").count();
        let more = if more_secrets > 0 {
            format!(
                ", {more_secrets} past the first {} not listed",
                scan::secrets::MAX_FINDINGS
            )
        } else {
            String::new()
        };
        let (severity, message) = if low == secrets.len() {
            (
                Severity::Info,
                format!(
                    "{} possible secret(s) on lines the change adds to tests, documentation or examples (see `secrets`; values redacted){more}",
                    low + more_secrets
                ),
            )
        } else {
            (
                Severity::Warning,
                format!(
                    "{} possible secret(s) on lines the change adds (see `secrets`; values redacted){}{more}",
                    secrets.len() - low,
                    if low > 0 {
                        format!(", and {low} in tests, documentation or examples")
                    } else {
                        String::new()
                    }
                ),
            )
        };
        diagnostics.push(Diagnostic {
            code: "RD601",
            severity,
            message,
            snapshot: None,
            path: None,
        });
    }
    let (config, notes, more_config) = scan::config::scan(&changed.files);
    for (path, why) in notes {
        diagnostics.push(info(
            "RD602",
            format!("configuration not compared: {why}"),
            Some(path),
        ));
    }
    if more_config > 0 {
        diagnostics.push(info(
            "RD602",
            format!(
                "{more_config} more configuration change(s) past the first {} are not listed",
                scan::config::MAX_CHANGES
            ),
            None,
        ));
    }
    (secrets, config)
}

/// Stub values from saved scenarios, kept fixed during exploration.
fn fixed_stubs(
    specs: &[simulation::ScenarioSpec],
) -> std::collections::BTreeMap<String, python::value::Value> {
    let mut fixed = std::collections::BTreeMap::new();
    for spec in specs {
        for (k, v) in spec.stubs.iter() {
            if let Ok(val) = simulation::value_of(v) {
                fixed.insert(k.clone(), val);
            }
        }
    }
    fixed
}

fn analyze(args: &AnalyzeArgs) -> Result<i32> {
    if let Some(url) = &args.artifact_url
        && !report::markdown::valid_artifact_url(url)
    {
        return Err(git::InputError(format!(
            "--artifact-url must be a plain https:// URL, got {url:?}"
        ))
        .into());
    }
    report::prepare_output(&args.out)?;
    let Built { report, bundles } = build_report(args)?;
    let path = report::write_json(&args.out, &report).map_err(|e| ReportError(format!("{e:#}")))?;
    let prompt_text = report::prompt::render(&report, &bundles.0, &bundles.1);
    let html = if args.no_html {
        None
    } else {
        Some(
            report::html::write(&args.out, &report, &bundles.0, &bundles.1, &prompt_text)
                .map_err(|e| ReportError(format!("{e:#}")))?,
        )
    };
    let summary = report::write_summary(&args.out, &report, args.artifact_url.as_deref())
        .map_err(|e| ReportError(format!("{e:#}")))?;
    let prompt =
        report::write_prompt(&args.out, &prompt_text).map_err(|e| ReportError(format!("{e:#}")))?;

    let c = &report.comparison;
    say!(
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
    say!("Changed callables: {}", callables.len());
    if report.change_sets.len() > 1 {
        say!(
            "Change sets: {} independent ({})",
            report.change_sets.len(),
            report
                .change_sets
                .iter()
                .map(|s| s.title.as_str())
                .collect::<Vec<_>>()
                .join("; ")
        );
    }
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
        say!(
            "  {} [{status}]: {direct} direct, {transitive} transitive caller(s)",
            s.symbol
        );
        if let Some(i) = impact {
            let count = |f: ValueFlow| i.callers.iter().filter(|c| c.value_flow == f).count();
            say!(
                "    callers using the returned value: {} proven, {} none, {} unknown",
                count(ValueFlow::Proven),
                count(ValueFlow::None),
                count(ValueFlow::Unknown)
            );
        }
        if let Some(v) = report
            .value_impacts
            .iter()
            .find(|v| v.changed_symbol == s.symbol)
        {
            let list = if v.after.is_empty() {
                &v.before
            } else {
                &v.after
            };
            let functions: BTreeSet<&str> = list.iter().map(|n| n.function.as_str()).collect();
            let conditions = list
                .iter()
                .filter(|n| n.kind == model::NodeKind::Condition)
                .count();
            say!(
                "    value flow: {} node(s) in {} function(s), {} condition(s)",
                list.len(),
                functions.len(),
                conditions
            );
        }
    }
    match report.completeness.static_status {
        StaticStatus::Complete => say!("Analysis: complete for the supported static model"),
        StaticStatus::Partial => say!(
            "Analysis: partial{} ({})",
            model::followed_text(&report.completeness.flow),
            report.completeness.reasons.join("; ")
        ),
    }
    let errors = &report.likely_errors;
    if !errors.is_empty() {
        say!("Likely errors in the new version: {}", errors.len());
        for e in errors.iter().take(5) {
            say!("  {}:{} {}", e.path, e.line, e.error);
        }
        if errors.len() > 5 {
            say!("  {} more in summary.md", errors.len() - 5);
        }
    }
    let explored: Vec<&model::Exploration> = report
        .explorations
        .iter()
        .filter(|e| e.skipped.is_none())
        .collect();
    if !explored.is_empty() {
        let cases: Vec<&model::ExploreCase> = explored.iter().flat_map(|e| &e.cases).collect();
        let level = |l: model::Confidence| cases.iter().filter(|c| c.confidence == Some(l)).count();
        say!(
            "Explore: {} function(s), {} case(s); changed output or error: {} high, {} medium, {} low confidence",
            explored.len(),
            cases.len(),
            level(model::Confidence::High),
            level(model::Confidence::Medium),
            level(model::Confidence::Low)
        );
        let mut found: Vec<(&model::Exploration, model::Confidence)> = explored
            .iter()
            .filter_map(|e| Some((*e, report::prompt::best_confidence(&e.cases)?)))
            .filter(|(_, c)| *c > model::Confidence::Low)
            .collect();
        found.sort_by_key(|(_, c)| std::cmp::Reverse(*c));
        for (e, _) in found.iter().take(5) {
            say!(
                "  {}: {}",
                e.entry,
                report::prompt::confidence_counts(&e.cases)
            );
        }
        if found.len() > 5 {
            say!("  {} more in summary.md", found.len() - 5);
        }
        let not_run = (explored.iter())
            .filter(|e| simulation::explore::ran::not_run_note(e).is_some())
            .count();
        if not_run > 0 {
            say!(
                "  in {not_run} function(s) no case ran a changed line: the cases do not show what the change does there (see summary.md)"
            );
        }
    }
    for s in &report.scenario_runs {
        let show = |r: &model::SideRun| match (&r.status, &r.result) {
            (model::RunStatus::Value, Some(v)) => v.repr.clone(),
            (status, _) => format!("{status:?}").to_uppercase(),
        };
        let differ = s
            .comparisons
            .iter()
            .filter(|c| c.comparison == model::Comparison3::Different)
            .count();
        let changed_status = s.comparisons.iter().filter(|c| c.status_changed).count();
        let not_comparable = s
            .comparisons
            .iter()
            .filter(|c| c.comparison == model::Comparison3::NotComparable)
            .count();
        say!(
            "Scenario {}: before {} -> after {} (result {:?}); {differ} value(s) differ, {changed_status} execution status change(s), {not_comparable} not comparable",
            s.scenario_id,
            show(&s.before),
            show(&s.after),
            s.result.comparison
        );
    }
    if !report.config_changes.is_empty() {
        let mut by: BTreeMap<String, usize> = BTreeMap::new();
        for c in &report.config_changes {
            *by.entry(format!("{:?}", c.category).to_lowercase())
                .or_default() += 1;
        }
        let parts: Vec<String> = by.iter().map(|(k, n)| format!("{n} {k}")).collect();
        say!("Configuration changes: {}", parts.join(", "));
    }
    if !report.secrets.is_empty() {
        let low = report
            .secrets
            .iter()
            .filter(|f| f.confidence == "low")
            .count();
        let high = report.secrets.len() - low;
        if high > 0 {
            say!(
                "Possible secrets added: {high} (redacted; see summary.md){}",
                if low > 0 {
                    format!(", and {low} in tests, documentation or examples")
                } else {
                    String::new()
                }
            );
        } else {
            say!(
                "Possible secrets added in tests, documentation or examples: {low} (redacted; see summary.md)"
            );
        }
        for f in report.secrets.iter().take(5) {
            say!("  {}:{} {} ({})", f.path, f.line, f.kind, f.redacted);
        }
    }
    say!("Report: {}", path.display());
    if let Some(h) = &html {
        say!("Interactive report: {}", h.display());
        let bytes = std::fs::metadata(h).map_or(0, |m| m.len());
        if let Some(warning) = report::html::size_warning(bytes) {
            say!("  {warning}");
        }
    }
    say!("Summary: {}", summary.display());
    say!(
        "Prompt to check the findings with an LLM: {}",
        prompt.display()
    );
    say!("Static impact is not a verification of runtime behavior.");
    if args.strict && report.completeness.static_status == StaticStatus::Partial {
        warn!("strict: the analysis is partial; exiting with code {EXIT_PARTIAL}");
        return Ok(EXIT_PARTIAL);
    }
    Ok(EXIT_OK)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::languages::python::bundle::{BundleData, SimBundle};

    #[test]
    fn explore_runs_the_functions_nearest_to_the_change_first() {
        let order = [
            Tie::Changed,
            Tie::Uses(1),
            Tie::Uses(2),
            Tie::Uses(3),
            Tie::ThroughObjects(1),
            Tie::Uses(4),
            Tie::ThroughObjects(2),
            Tie::Called,
        ];
        assert!(order.windows(2).all(|w| w[0].rank() < w[1].rank()));
        assert!(Tie::Uses(NEAR).rank().0 <= NEAR);
        assert!(Tie::Called.rank().0 > NEAR);
    }

    /// Simulation on a JSON round-tripped slice bundle (as embedded in
    /// report.html) must equal simulation on the full snapshot.
    #[test]
    fn bundle_simulation_equals_snapshot_simulation() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        let status = std::process::Command::new(root.join("fixtures/checkout/make_repo.sh"))
            .arg(&repo)
            .output()
            .unwrap();
        assert!(status.status.success());
        let l = load(
            &repo,
            "HEAD~1",
            "HEAD",
            ModeArg::Direct,
            ".",
            PycgCap::Auto,
            None,
        )
        .unwrap();
        let entry: BTreeSet<String> = ["shop.api.checkout".to_owned()].into();
        let roundtrip = |b: BundleData| {
            SimBundle::from_data(serde_json::from_str(&serde_json::to_string(&b).unwrap()).unwrap())
                .unwrap()
        };
        let bb = roundtrip(l.before.bundle(&entry, &BTreeSet::new()));
        let ba = roundtrip(l.after.bundle(&entry, &BTreeSet::new()));
        for d in ["10", "25", "30", "40"] {
            let spec = simulation::load(
                &root.join(format!("fixtures/checkout/scenarios/discount-{d}.json")),
            )
            .unwrap();
            let native =
                serde_json::to_value(simulation::run(&spec, &l.before, &l.after).unwrap()).unwrap();
            let bundled = serde_json::to_value(simulation::run(&spec, &bb, &ba).unwrap()).unwrap();
            assert_eq!(native, bundled, "discount {d}");
        }
        // The bundle carries only the slice: the unrelated module is not included.
        let data = l.after.bundle(&entry, &BTreeSet::new());
        assert!(
            data.modules
                .iter()
                .all(|m| m.name != "shop.other" && m.name != "shop.audit"),
            "{:?}",
            data.modules.iter().map(|m| &m.name).collect::<Vec<_>>()
        );
    }

    /// Module names computed from their expressions (a factory call, an
    /// instance of a class) in another module: the bundle carries that
    /// module and simulates as the snapshot does.
    #[test]
    fn bundle_carries_module_expressions() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        let pkg = repo.join("pkg");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(pkg.join("__init__.py"), "").unwrap();
        std::fs::write(
            pkg.join("tables.py"),
            "class Flag:\n    def __init__(self, v):\n        self.v = v\n\n\ndef build(n):\n    return {i: i * i for i in range(n)}\n\n\nTABLE = build(5)\nON = Flag(True)\nFLAGS = {True: ON, False: Flag(False)}\n",
        )
        .unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
        };
        let api = |op: &str| {
            format!(
                "from pkg import tables\nfrom pkg.tables import TABLE, FLAGS\n\n\ndef lookup(n, b):\n    mod = tables\n    return TABLE.get(n) {op} 1, FLAGS[b].v, mod.build(3)[2], mod.__name__\n"
            )
        };
        std::fs::write(pkg.join("api.py"), api("+")).unwrap();
        git(&["init", "-q"]);
        git(&["add", "-A"]);
        git(&["commit", "-qm", "base"]);
        std::fs::write(pkg.join("api.py"), api("-")).unwrap();
        git(&["commit", "-qam", "head"]);
        let l = load(
            &repo,
            "HEAD~1",
            "HEAD",
            ModeArg::Direct,
            ".",
            PycgCap::Auto,
            None,
        )
        .unwrap();
        let entry: BTreeSet<String> = ["pkg.api.lookup".to_owned()].into();
        let roundtrip = |b: BundleData| {
            SimBundle::from_data(serde_json::from_str(&serde_json::to_string(&b).unwrap()).unwrap())
                .unwrap()
        };
        let bb = roundtrip(l.before.bundle(&entry, &BTreeSet::new()));
        let ba = roundtrip(l.after.bundle(&entry, &BTreeSet::new()));
        let spec = simulation::parse(
            r#"{"scenario_version": "0.1", "id": "t", "entry": "pkg.api.lookup", "inputs": {"n": 3, "b": false}}"#,
            "test",
        )
        .unwrap();
        let native =
            serde_json::to_value(simulation::run(&spec, &l.before, &l.after).unwrap()).unwrap();
        let bundled = serde_json::to_value(simulation::run(&spec, &bb, &ba).unwrap()).unwrap();
        assert_eq!(native, bundled);
        let text = native.to_string();
        assert!(
            text.contains("(10, False, 4, 'pkg.tables')")
                && text.contains("(8, False, 4, 'pkg.tables')"),
            "{text}"
        );
    }

    /// Classes only the explored inputs name (`type[Shape]` gives the
    /// classes other modules derive from it) are in the bundle.
    #[test]
    fn bundle_carries_the_classes_of_inputs() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let write = |name: &str, text: &str| std::fs::write(repo.join(name), text).unwrap();
        write(
            "shapes.py",
            "import enum\n\n\nclass Shape:\n    sides = 3\n\n    def area(self):\n        return 1\n\n\nclass Kind(enum.Enum):\n    FLAT = 1\n",
        );
        write(
            "boxes.py",
            "from shapes import Shape\n\nEDGE = 5\n\n\nclass Box(Shape):\n    sides = 4\n\n    def area(self):\n        return self.sides * EDGE\n",
        );
        let api = |n: u8| {
            format!(
                "from shapes import Shape\n\n\ndef area(kind: type[Shape], more=None):\n    return kind().area() + {n}, more\n"
            )
        };
        write("api.py", &api(1));
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
        };
        git(&["init", "-q"]);
        git(&["add", "-A"]);
        git(&["commit", "-qm", "base"]);
        write("api.py", &api(2));
        git(&["commit", "-qam", "head"]);
        let (mode, cap) = (ModeArg::Direct, PycgCap::Auto);
        let l = load(&repo, "HEAD~1", "HEAD", mode, ".", cap, None).unwrap();
        let spec = simulation::parse(
            r#"{"scenario_version": "0.1", "id": "t", "entry": "api.area",
                "inputs": {"kind": {"class": "boxes.Box"}, "more": [{"enum": "shapes.Kind.FLAT"}]}}"#,
            "test",
        )
        .unwrap();
        let native = simulation::run(&spec, &l.before, &l.after).unwrap();
        let shown = |r: &crate::model::ScenarioRun| {
            let result = r.after.result.as_ref().map(|v| v.repr.clone());
            result.unwrap_or_else(|| r.after.reason.clone().unwrap_or_default())
        };
        assert_eq!(shown(&native), "(22, [<Kind.FLAT: 1>])");
        let classes: BTreeSet<String> = (native.before.bindings.iter())
            .filter_map(|b| b.value.as_ref())
            .flat_map(simulation::classes_in)
            .collect();
        let named: Vec<&str> = classes.iter().map(String::as_str).collect();
        assert_eq!(named, ["boxes.Box", "shapes.Kind"]);
        let entry: BTreeSet<String> = ["api.area".to_owned()].into();
        let bundled = [&l.before, &l.after].map(|s| {
            let text = serde_json::to_string(&s.bundle(&entry, &classes)).unwrap();
            SimBundle::from_data(serde_json::from_str(&text).unwrap()).unwrap()
        });
        let bundled = simulation::run(&spec, &bundled[0], &bundled[1]).unwrap();
        assert_eq!(
            serde_json::to_value(&native).unwrap(),
            serde_json::to_value(&bundled).unwrap()
        );
    }
}
